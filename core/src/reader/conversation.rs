//! A pull request's conversation on the PR overview: its comments and its
//! reviews' summaries, oldest to newest, read on demand for the one
//! overview that is open. Read-only; nothing here answers or reacts.
//!
//! One request reads the newest [`PAGE_SIZE`] entries; "Load earlier" reads
//! the page before, one request per click, prepended. Pages are kept in
//! memory only and bounded ([`MAX_PAGES`], [`MAX_HELD_BYTES`]); the total
//! count is never asked for or shown. A rate-limited answer pauses these
//! requests and the description's alike (the description's [`Pause`]).

use std::collections::VecDeque;
use std::sync::Arc;

use serde_json::Value;

use super::comment::{self, Block};
use super::copy;
use super::description::{Failure, Key, Pause};
use crate::board::ReviewVerdict;
use crate::github::diff::{valid_repo, ReaderError};
use crate::github::review_threads::{missing, Graphql};
use crate::github::GhError;

/// Entries asked for per request.
pub const PAGE_SIZE: usize = 30;
/// The smaller page asked for once when [`PAGE_SIZE`] entries were too
/// large for [`MAX_RESPONSE_BYTES`].
pub const SMALL_PAGE_SIZE: usize = 10;
/// The ceiling on one answer: 30 bodies of GitHub's longest comment would
/// pass it, which [`SMALL_PAGE_SIZE`] then answers.
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// The most of one comment kept: GitHub allows 65,536 characters, at most
/// 256 KiB of UTF-8.
pub const MAX_ENTRY_BYTES: usize = 256 * 1024;
/// Pages of one conversation kept; reading one more drops none of the
/// newest, it is refused (the rest is on GitHub).
pub const MAX_PAGES: usize = 10;
/// The most entries of one conversation kept: [`MAX_PAGES`] of GitHub's
/// pages, and the bound for a provider whose pages are longer.
pub const MAX_ENTRIES: usize = MAX_PAGES * PAGE_SIZE;
/// The most bytes of one conversation kept (bodies and their parse).
pub const MAX_HELD_BYTES: usize = 8 * 1024 * 1024;
/// Conversations kept in memory, oldest out first: the overview's, and a
/// few just left.
pub const MAX_CONVERSATIONS: usize = 4;

/// The request: the newest page, or the page before `$before`. The number
/// is inlined, as in the reader's other pull-request queries.
pub fn query(number: u64, earlier: bool, size: usize) -> String {
    let (var, arg) = if earlier {
        (",$before:String!", ", before:$before")
    } else {
        ("", "")
    };
    format!(
        "query($owner:String!,$name:String!{var}){{\n  rateLimit {{ limit cost remaining resetAt }}\n  repository(owner:$owner, name:$name){{ pullRequest(number:{number}){{ timelineItems(last:{size}{arg}, itemTypes:[ISSUE_COMMENT, PULL_REQUEST_REVIEW]){{ pageInfo{{ hasPreviousPage startCursor }} nodes{{ __typename ... on IssueComment{{ id author{{ __typename login }} createdAt lastEditedAt body isMinimized minimizedReason url }} ... on PullRequestReview{{ id author{{ __typename login }} state submittedAt lastEditedAt body url comments(first:1){{ nodes{{ id }} }} }} }} }} }} }}\n}}"
    )
}

/// Who wrote an entry. `bot` when GitHub says so (`Bot`); a configured
/// agent login is the front end's to match, never guessed from the name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Author {
    pub login: Option<String>,
    pub bot: bool,
    /// GitHub gave `author: null`, which it does for a deleted account.
    pub deleted: bool,
}

impl Author {
    /// The name shown: the login; [`copy::DELETED_USER`] when GitHub gave
    /// no author (it returns null for a deleted account); the reader's
    /// [`copy::AUTHOR_UNAVAILABLE`] when an author came without a login.
    pub fn name(&self) -> &str {
        match (&self.login, self.deleted) {
            (Some(login), _) => login,
            (None, true) => copy::DELETED_USER,
            (None, false) => copy::AUTHOR_UNAVAILABLE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A comment on the conversation; `hidden` is GitHub's word for why it
    /// was minimized ("outdated", "off-topic", …), when it was.
    Comment { hidden: Option<String> },
    /// A review's summary: its decision, and the id of its first inline
    /// comment when it has one (for View inline thread).
    Review {
        state: ReviewVerdict,
        first_inline: Option<String>,
    },
}

/// One comment or review, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub author: Author,
    /// When it was written (RFC 3339), as GitHub gave it.
    pub at: Option<String>,
    pub edited: bool,
    /// The body as typed, cut at [`MAX_ENTRY_BYTES`].
    pub body: String,
    pub truncated: bool,
    pub url: String,
    pub kind: Kind,
    /// The body parsed once, as drawn.
    blocks: Vec<Block>,
}

impl Entry {
    /// An entry with `body` cut and parsed as every body here is, read
    /// against `place` when its provider leaves some addresses relative.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read(
        id: String,
        author: Author,
        at: Option<String>,
        edited: bool,
        body: &str,
        url: String,
        kind: Kind,
        place: Option<&dyn comment::Place>,
    ) -> Self {
        let (body, truncated) = bounded(body);
        let blocks = match place {
            Some(place) => comment::parse_at(&body, truncated, place),
            None => comment::parse(&body, truncated),
        };
        Entry {
            id,
            author,
            at,
            edited,
            body,
            truncated,
            url,
            kind,
            blocks,
        }
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    fn held_bytes(&self) -> usize {
        // The body twice over stands in for its parse and the fields.
        2 * self.body.len() + self.id.len() + self.url.len() + 64
    }

    /// The review's decision in words, where there is one worth showing.
    pub fn decision(&self) -> Option<Decision> {
        match &self.kind {
            Kind::Review { state, .. } => Decision::of(state),
            Kind::Comment { .. } => None,
        }
    }

    /// Whether the conversation shows it: a review with nothing to read
    /// and no decision (an inline-only "commented" review, a pending one)
    /// is left out.
    pub fn shown(&self) -> bool {
        match &self.kind {
            Kind::Comment { .. } => true,
            Kind::Review { state, .. } => {
                *state != ReviewVerdict::Pending
                    && (!self.body.trim().is_empty()
                        || matches!(
                            state,
                            ReviewVerdict::Approved
                                | ReviewVerdict::ChangesRequested
                                | ReviewVerdict::Dismissed
                        ))
            }
        }
    }

    /// Why it starts folded, if it does: a bot's post (GitHub's `Bot`, or
    /// `agent` for a login the configured agent authors name) or a hidden
    /// comment. A review's decision and a person's reply never fold.
    pub fn fold(&self, agent: bool) -> Option<Fold> {
        match &self.kind {
            Kind::Review { .. } => None,
            Kind::Comment {
                hidden: Some(reason),
            } => Some(Fold::Hidden(reason.clone())),
            Kind::Comment { hidden: None } if self.author.bot || agent => Some(Fold::Bot),
            Kind::Comment { hidden: None } => None,
        }
    }

    /// A folded entry's one line, drawn and read out alike: who and the
    /// fold's words, and for a bot's post its first words too. A comment
    /// GitHub hid says who and why only: none of its words are shown
    /// until it is opened.
    pub fn folded_line(&self, fold: &Fold) -> String {
        match fold {
            Fold::Bot => format!(
                "{} · {} · {}",
                self.author.name(),
                fold.words(),
                self.first_line()
            ),
            Fold::Hidden(_) => format!("{} · {}", self.author.name(), fold.words()),
        }
    }

    /// The folded line's text: the first line that says something.
    pub fn first_line(&self) -> String {
        let text = comment::plain_text(&self.blocks);
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default();
        let mut cut: String = line.chars().take(FIRST_LINE_CHARS).collect();
        if line.chars().count() > FIRST_LINE_CHARS {
            cut.push('…');
        }
        cut
    }
}

/// The longest folded line, in characters.
pub const FIRST_LINE_CHARS: usize = 120;

/// Why an entry starts folded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fold {
    Bot,
    /// Hidden on GitHub, and GitHub's reason.
    Hidden(String),
}

impl Fold {
    /// What the folded line says after who: "bot", or why GitHub hid it.
    pub fn words(&self) -> String {
        match self {
            Fold::Bot => copy::BOT.to_owned(),
            Fold::Hidden(reason) if reason.trim().is_empty() => copy::HIDDEN_ON_GITHUB.to_owned(),
            Fold::Hidden(reason) => format!("{} {}", copy::HIDDEN_AS, hidden_words(reason)),
        }
    }
}

/// GitHub's minimized reason ("OUTDATED", "off-topic", "RESOLVED") in its
/// own words, lowercase.
pub fn hidden_words(reason: &str) -> String {
    reason.trim().to_lowercase().replace('_', "-")
}

/// A review's decision, said as dot and words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approved,
    RequestedChanges,
    Commented,
    Dismissed,
}

impl Decision {
    pub fn of(state: &ReviewVerdict) -> Option<Self> {
        match state {
            ReviewVerdict::Approved => Some(Self::Approved),
            ReviewVerdict::ChangesRequested => Some(Self::RequestedChanges),
            ReviewVerdict::Commented => Some(Self::Commented),
            ReviewVerdict::Dismissed => Some(Self::Dismissed),
            _ => None,
        }
    }

    /// The decision in core's review words ("changes requested").
    pub fn words(self) -> String {
        crate::detail::review_state_words(&match self {
            Self::Approved => ReviewVerdict::Approved,
            Self::RequestedChanges => ReviewVerdict::ChangesRequested,
            Self::Commented => ReviewVerdict::Commented,
            Self::Dismissed => ReviewVerdict::Dismissed,
        })
    }

    /// The decision's tone, the board's reviewer glyph's: approved is
    /// good news, changes requested a blocker, the rest quiet.
    pub fn tone(self) -> crate::cells::Tone {
        use crate::cells::Tone;
        match self {
            Self::Approved => Tone::Success,
            Self::RequestedChanges => Tone::Danger,
            Self::Commented | Self::Dismissed => Tone::Muted,
        }
    }

    /// What VoiceOver reads for a review: "Sol Reed. Review status:
    /// dismissed." Never "Sol Reed dismissed".
    pub fn spoken(self, author: &str) -> String {
        format!("{author}. {}: {}.", copy::REVIEW_STATUS, self.words())
    }
}

/// One page as read: its entries oldest to newest, and the cursor of the
/// page before it when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub earlier: Option<String>,
    /// The answer did not say whether there is a page before this one
    /// (no `hasPreviousPage`, or no cursor with it).
    pub unknown_earlier: bool,
}

/// Read one page: the newest (`before` = `None`) or the one before a
/// cursor. A page too large at [`PAGE_SIZE`] is asked once at
/// [`SMALL_PAGE_SIZE`].
pub fn fetch(
    graphql: Graphql,
    repo: &str,
    number: u64,
    before: Option<&str>,
) -> Result<Page, GhError> {
    let Some((owner, name)) = repo.split_once('/').filter(|_| valid_repo(repo)) else {
        return Err(GhError::Parse(format!("not a repository: {repo}")));
    };
    let mut vars = vec![("owner", owner), ("name", name)];
    if let Some(cursor) = before {
        vars.push(("before", cursor));
    }
    for size in [PAGE_SIZE, SMALL_PAGE_SIZE] {
        if let Some(answer) = graphql(&query(number, before.is_some(), size), &vars)? {
            return parse_answer(&answer);
        }
    }
    Err(GhError::Parse(
        "conversation: the answer was too large".into(),
    ))
}

/// Read GitHub's answer to [`query`].
pub fn parse_answer(answer: &Value) -> Result<Page, GhError> {
    let items = answer
        .pointer("/data/repository/pullRequest/timelineItems")
        .filter(|v| !v.is_null())
        .ok_or_else(
            || match missing(answer, "no pull request in the response") {
                ReaderError::Gh(e) => e,
                _ => GhError::Parse("conversation: no pull request in the response".into()),
            },
        )?;
    let cursor = items
        .pointer("/pageInfo/startCursor")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let (earlier, unknown_earlier) = match items
        .pointer("/pageInfo/hasPreviousPage")
        .and_then(Value::as_bool)
    {
        Some(true) => (cursor.clone(), cursor.is_none()),
        Some(false) => (None, false),
        None => (None, true),
    };
    let entries = items
        .get("nodes")
        .and_then(Value::as_array)
        .map(|nodes| nodes.iter().filter_map(entry).collect())
        .unwrap_or_default();
    Ok(Page {
        entries,
        earlier,
        unknown_earlier,
    })
}

fn text(node: &Value, field: &str) -> Option<String> {
    node.get(field).and_then(Value::as_str).map(str::to_owned)
}

fn entry(node: &Value) -> Option<Entry> {
    let id = text(node, "id")?;
    let author = node
        .get("author")
        .filter(|a| !a.is_null())
        .map(|a| Author {
            login: text(a, "login"),
            bot: a.get("__typename").and_then(Value::as_str) == Some("Bot"),
            deleted: false,
        })
        .unwrap_or(Author {
            login: None,
            bot: false,
            deleted: true,
        });
    let body = node.get("body").and_then(Value::as_str).unwrap_or("");
    let edited = node.get("lastEditedAt").is_some_and(|v| !v.is_null());
    let url = text(node, "url").unwrap_or_default();
    let (at, kind) = match node.get("__typename").and_then(Value::as_str)? {
        "IssueComment" => (
            text(node, "createdAt"),
            Kind::Comment {
                hidden: node
                    .get("isMinimized")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    .then(|| text(node, "minimizedReason").unwrap_or_default()),
            },
        ),
        "PullRequestReview" => (
            text(node, "submittedAt"),
            Kind::Review {
                state: ReviewVerdict::from(text(node, "state").unwrap_or_default()),
                first_inline: node
                    .pointer("/comments/nodes/0/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
        ),
        _ => return None,
    };
    Some(Entry::read(id, author, at, edited, body, url, kind, None))
}

fn bounded(body: &str) -> (String, bool) {
    if body.len() <= MAX_ENTRY_BYTES {
        return (body.to_owned(), false);
    }
    let mut end = MAX_ENTRY_BYTES;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    (body[..end].to_owned(), true)
}

/// One pull request's conversation as read so far: its pages, oldest
/// first, and whether there is more before them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conversation {
    pub entries: Vec<Entry>,
    /// The cursor for "Load earlier"; `None` when the first entry is the
    /// conversation's first, or when the kept pages reached their bound.
    pub earlier: Option<String>,
    /// The kept pages reached [`MAX_PAGES`], [`MAX_ENTRIES`] or
    /// [`MAX_HELD_BYTES`]: what
    /// stands in Load earlier's place ([`Conversation::notice`]).
    pub capped: bool,
    /// The last page read did not say whether older entries exist.
    pub unknown_earlier: bool,
    /// Bumped when a newer version replaced what was read and its newest
    /// page could not be joined to it: the front end goes to the first card
    /// of the new page instead of a place that is gone.
    pub restarted: u64,
    pages: usize,
    held: usize,
}

impl Conversation {
    fn from_newest(page: Page) -> Self {
        let mut conversation = Self::default();
        conversation.prepend(page);
        conversation
    }

    fn prepend(&mut self, page: Page) {
        self.pages += 1;
        self.held += page.entries.iter().map(Entry::held_bytes).sum::<usize>();
        let mut entries = page.entries;
        entries.append(&mut self.entries);
        self.entries = entries;
        let full = self.pages >= MAX_PAGES
            || self.held >= MAX_HELD_BYTES
            || self.entries.len() >= MAX_ENTRIES;
        self.capped = full && page.earlier.is_some();
        self.unknown_earlier = page.unknown_earlier;
        self.earlier = page.earlier.filter(|_| !full);
    }

    /// A newer version's newest page over the one already read: the old
    /// entries before the new page's oldest one stay, with their cursor and
    /// pages; the tail from that entry on is the new page. When the new
    /// page's oldest entry is not among the old ones (more than a page came
    /// in), it replaces them, and [`Conversation::restarted`] moves.
    fn joined(&self, page: Page) -> Self {
        let start = page
            .entries
            .first()
            .and_then(|first| self.entries.iter().position(|e| e.id == first.id));
        let Some(start) = start else {
            let mut fresh = Self::from_newest(page);
            fresh.restarted = self.restarted + 1;
            return fresh;
        };
        let kept: Vec<Entry> = self.entries[..start].to_vec();
        let held = kept.iter().map(Entry::held_bytes).sum::<usize>()
            + page.entries.iter().map(Entry::held_bytes).sum::<usize>();
        let mut entries = kept;
        entries.extend(page.entries);
        Self {
            entries,
            earlier: self.earlier.clone(),
            capped: self.capped,
            unknown_earlier: self.unknown_earlier,
            restarted: self.restarted,
            pages: self.pages,
            held,
        }
    }

    /// The sentence in Load earlier's place, if any: at the bound with
    /// older entries known to exist, [`copy::EARLIER_NOT_SHOWN`]; at the
    /// bound or after a page that did not say,
    /// [`copy::HISTORY_MAY_BE_INCOMPLETE`]; nothing when the history is
    /// complete or Load earlier can still ask.
    pub fn notice(&self) -> Option<&'static str> {
        if self.earlier.is_some() {
            None
        } else if self.unknown_earlier {
            Some(copy::HISTORY_MAY_BE_INCOMPLETE)
        } else if self.capped {
            Some(copy::EARLIER_NOT_SHOWN)
        } else {
            None
        }
    }

    /// The entries the conversation shows.
    pub fn shown(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|entry| entry.shown())
    }
}

/// What the overview's conversation shows now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Nothing asked yet.
    Idle,
    /// The newest page was asked for and nothing is in yet.
    Loading,
    /// The newest page could not be read, and why.
    Failed { why: Failure },
    /// Not read, and requests wait for a rate limit's reset.
    Paused { left_ms: u64 },
    /// What was read. `earlier` is how the page before it stands.
    Ready {
        conversation: Arc<Conversation>,
        earlier: Earlier,
    },
}

/// How "Load earlier" stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Earlier {
    /// Nothing before the first entry, or the bound was reached.
    None,
    /// There is more: "Load earlier" asks.
    Offered,
    Loading,
    /// The last "Load earlier" failed; what was read stays, with Try again.
    Failed(Failure),
    /// Requests wait for a rate limit's reset.
    Paused {
        left_ms: u64,
    },
}

/// What the front end does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Wait `after_ms` (a rate limit's pause), then call [`Loads::due`].
    Wait {
        generation: u64,
        after_ms: u64,
    },
    /// Send this request (the newest page, or the one before the cursor),
    /// off the main thread, and report it with [`Loads::arrived`].
    Fetch {
        key: Key,
        before: Option<String>,
    },
}

/// The load rule for conversations: only the open overview's is asked
/// for, once when it opens and once per "Load earlier"; one request at a
/// time; a failure is shown, kept with what was read, and asked again only
/// on Try again; a rate limit's pause (shared with descriptions) holds
/// every request. While a newer version of the same pull request is read,
/// the version already read stays on screen.
#[derive(Debug, Default)]
pub struct Loads {
    kept: VecDeque<(Key, Arc<Conversation>)>,
    current: Option<Key>,
    generation: u64,
    in_flight: Option<(Key, Option<String>)>,
    failed: Option<(Key, bool, Failure)>,
    /// A request held by the pause: the key and its cursor.
    held: Option<(Key, Option<String>)>,
}

impl Loads {
    /// The overview opened on `key`, or closed (`None`).
    pub fn open(&mut self, key: Option<Key>, pause: &Pause, now: u64) -> Step {
        self.generation += 1;
        self.held = None;
        self.current = key.clone();
        let Some(key) = key else {
            return Step::Nothing;
        };
        if self.find(&key).is_some() {
            return Step::Nothing;
        }
        if matches!(&self.failed, Some((k, false, _)) if *k == key) {
            return Step::Nothing;
        }
        self.start(key, None, pause, now)
    }

    /// "Load earlier": one request for the page before what is shown.
    pub fn earlier(&mut self, pause: &Pause, now: u64) -> Step {
        let Some(key) = self.current.clone() else {
            return Step::Nothing;
        };
        let Some(cursor) = self.find(&key).and_then(|c| c.earlier.clone()) else {
            return Step::Nothing;
        };
        if self.failed.as_ref().is_some_and(|(k, _, _)| *k == key) {
            self.failed = None;
        }
        self.start(key, Some(cursor), pause, now)
    }

    /// Try again, after a failed read of the newest page or of an earlier
    /// one.
    pub fn retry(&mut self, pause: &Pause, now: u64) -> Step {
        match self.failed.take() {
            Some((key, true, _)) if self.current.as_ref() == Some(&key) => self.earlier(pause, now),
            Some((key, false, _)) if self.current.as_ref() == Some(&key) => {
                self.start(key, None, pause, now)
            }
            other => {
                self.failed = other;
                Step::Nothing
            }
        }
    }

    /// A refresh moved the open pull request's last change to `key`: read
    /// its newest page again, in the background. Only for the conversation
    /// on screen, at most once per version, never while a request runs or a
    /// pause holds, and only when `budget` (the description's request
    /// budget) has room; otherwise the version already read stays, and the
    /// next refresh tries again.
    pub fn reread(
        &mut self,
        key: Key,
        pause: &Pause,
        budget: &mut super::description::Loads,
        now: u64,
    ) -> Step {
        let on_screen = self.current.as_ref().is_some_and(|c| c.same_pull(&key));
        if !on_screen
            || self.find(&key).is_some()
            || self.in_flight.is_some()
            || pause.left(now).is_some()
            || self.failed.as_ref().is_some_and(|(k, _, _)| *k == key)
            || self.older(&key).is_none()
            || !budget.take_budget(now)
        {
            return Step::Nothing;
        }
        self.current = Some(key.clone());
        self.in_flight = Some((key.clone(), None));
        Step::Fetch { key, before: None }
    }

    /// A pause's wait for `generation` is over.
    pub fn due(&mut self, generation: u64, pause: &Pause, now: u64) -> Step {
        if generation != self.generation {
            return Step::Nothing;
        }
        match self.held.take() {
            Some((key, before)) if self.current.as_ref() == Some(&key) => {
                self.start(key, before, pause, now)
            }
            _ => Step::Nothing,
        }
    }

    /// An answer for `key` (the page before `before`, or the newest). A
    /// newest page replaces what was kept for the pull request; an earlier
    /// one is prepended. For a rate-limited answer the front end calls
    /// [`Pause::hit`] first.
    pub fn arrived(&mut self, key: &Key, before: Option<String>, answer: Result<Page, Failure>) {
        if self.in_flight.as_ref() == Some(&(key.clone(), before.clone())) {
            self.in_flight = None;
        }
        match answer {
            Ok(page) => {
                let conversation = match (&before, self.find(key)) {
                    (Some(cursor), Some(kept)) if kept.earlier.as_deref() == Some(cursor) => {
                        let mut conversation = (*kept).clone();
                        conversation.prepend(page);
                        conversation
                    }
                    // An earlier page for a version no longer kept.
                    (Some(_), _) => return,
                    (None, _) => match self.older(key) {
                        Some(old) => old.joined(page),
                        None => Conversation::from_newest(page),
                    },
                };
                if self.failed.as_ref().is_some_and(|(k, _, _)| k == key) {
                    self.failed = None;
                }
                self.kept.retain(|(k, _)| !k.same_pull(key));
                self.kept.push_back((key.clone(), Arc::new(conversation)));
                while self.kept.len() > MAX_CONVERSATIONS {
                    self.kept.pop_front();
                }
            }
            Err(why) => self.failed = Some((key.clone(), before.is_some(), why)),
        }
    }

    /// Whether Load earlier is offered for the conversation on screen.
    pub fn earlier_offered(&self) -> bool {
        self.current
            .as_ref()
            .and_then(|key| self.find(key).or_else(|| self.older(key)))
            .is_some_and(|conversation| conversation.earlier.is_some())
    }

    /// After an answer: ask for the conversation on screen when it has
    /// nothing yet and nothing is out (it was opened while another page
    /// was being read). A failure waits for Try again.
    pub fn resume(&mut self, pause: &Pause, now: u64) -> Step {
        let Some(key) = self.current.clone() else {
            return Step::Nothing;
        };
        if self.in_flight.is_some()
            || self.held.is_some()
            || self.find(&key).is_some()
            || self.failed.as_ref().is_some_and(|(k, _, _)| *k == key)
        {
            return Step::Nothing;
        }
        self.start(key, None, pause, now)
    }

    /// What the overview shows for `key` at `now`.
    pub fn shown_for_at(&self, key: &Key, pause: &Pause, now: u64) -> Shown {
        let paused = pause.left(now);
        let failed = self
            .failed
            .as_ref()
            .filter(|(k, _, _)| k == key)
            .map(|(_, earlier, why)| (*earlier, *why));
        let asking = self.in_flight.as_ref().filter(|(k, _)| k == key);
        match self.find(key).or_else(|| self.older(key)) {
            Some(conversation) => {
                let earlier = if asking.is_some_and(|(_, before)| before.is_some()) {
                    Earlier::Loading
                } else if let Some((true, why)) = failed {
                    match paused {
                        Some(left_ms) if why == Failure::RateLimited => Earlier::Paused { left_ms },
                        _ => Earlier::Failed(why),
                    }
                } else if conversation.earlier.is_some() {
                    match (paused, &self.held) {
                        (Some(left_ms), Some((k, Some(_)))) if k == key => {
                            Earlier::Paused { left_ms }
                        }
                        _ => Earlier::Offered,
                    }
                } else {
                    Earlier::None
                };
                Shown::Ready {
                    conversation,
                    earlier,
                }
            }
            None if asking.is_some() => Shown::Loading,
            None => match (failed, paused) {
                (Some(_) | None, Some(left_ms))
                    if failed.is_none_or(|(_, why)| why == Failure::RateLimited)
                        && (failed.is_some() || self.held.is_some()) =>
                {
                    Shown::Paused { left_ms }
                }
                (Some((_, why)), _) => Shown::Failed { why },
                _ => Shown::Idle,
            },
        }
    }

    fn find(&self, key: &Key) -> Option<Arc<Conversation>> {
        self.kept
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, c)| Arc::clone(c))
    }

    /// An older version of the same pull request's conversation.
    fn older(&self, key: &Key) -> Option<Arc<Conversation>> {
        self.kept
            .iter()
            .rev()
            .find(|(k, _)| k.same_pull(key))
            .map(|(_, c)| Arc::clone(c))
    }

    fn start(&mut self, key: Key, before: Option<String>, pause: &Pause, now: u64) -> Step {
        if self.in_flight.is_some() {
            return Step::Nothing;
        }
        if let Some(left) = pause.left(now) {
            self.held = Some((key, before));
            return Step::Wait {
                generation: self.generation,
                after_ms: left,
            };
        }
        if self.failed.as_ref().is_some_and(|(k, _, _)| *k == key) {
            self.failed = None;
        }
        self.in_flight = Some((key.clone(), before.clone()));
        Step::Fetch { key, before }
    }
}

#[cfg(test)]
mod tests;
