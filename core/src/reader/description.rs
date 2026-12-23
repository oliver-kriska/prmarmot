//! A pull request's description, read on demand: a short preview in Details
//! and the whole of it on the PR overview. Separate from the board: the
//! board query never carries it (60 bodies would cost GitHub's server time),
//! so one bounded request per pull request is sent only when someone looks
//! at that one pull request. Read-only.
//!
//! The body goes through the comment parser ([`super::comment`]) as typed;
//! what that parser does not draw yet stays the text it was typed as.

use std::collections::VecDeque;
use std::sync::Arc;

use serde_json::Value;

use super::comment::{self, Block};
use crate::github::diff::{valid_repo, ReaderError};
use crate::github::review_threads::{missing, Graphql};
use crate::github::GhError;

/// The most of a description kept: GitHub allows 65,536 characters, which
/// is at most 256 KiB of UTF-8, so only a body that grew past GitHub's own
/// limit is cut, and the overview says so.
pub const MAX_DESCRIPTION_BYTES: usize = 256 * 1024;
/// The ceiling on the whole answer: the body with JSON's escapes, and the
/// few fields around it.
pub const MAX_DESCRIPTION_RESPONSE_BYTES: usize = 4 * MAX_DESCRIPTION_BYTES;
/// How long a selection must rest before Details asks for its description,
/// so arrowing through rows asks for none of the rows passed over.
pub const SETTLE_MS: u64 = 400;
/// Descriptions kept in memory, oldest out first; nothing is kept on disk.
pub const MAX_CACHED_DESCRIPTIONS: usize = 64;
/// The most bytes of descriptions kept in memory, oldest out first.
pub const MAX_CACHED_BYTES: usize = 8 * 1024 * 1024;
/// Requests for descriptions running at once: one; a newer selection waits
/// for it and then asks only if it is still selected.
pub const MAX_IN_FLIGHT: usize = 1;
/// At most this many description requests a minute while someone steps
/// through rows (1,200 points an hour, a quarter of GitHub's 5,000)...
pub const PER_MINUTE: u64 = 20;
/// ...after a first few at once.
pub const BURST: u64 = 5;
/// Failed reads remembered, so Details shows the failure instead of asking
/// again by itself; Try again asks.
pub const MAX_FAILED: usize = 16;
/// Rendered lines of the preview in Details.
pub const PREVIEW_LINES: usize = 4;
/// The shortest and longest pause after a rate-limited answer, as for every
/// other request (`rate_limit::backoff_secs`).
pub const MIN_PAUSE_MS: u64 = 60_000;
pub const MAX_PAUSE_MS: u64 = 900_000;

pub const LOADING: &str = "Loading description…";
pub const EMPTY: &str = "No description provided.";
pub const FAILED: &str = "Couldn't load description.";
/// Above a description kept while its newer version could not be read,
/// with Try again beside it.
pub const REFRESH_FAILED: &str =
    "Couldn’t refresh the description. Showing the last loaded version.";
/// Above a kept description while its newer version is read: at once for
/// Try again, after [`UPDATING_AFTER_MS`] for a background read.
pub const UPDATING: &str = "Updating description…";
/// A background read of a newer version says [`UPDATING`] only once it has
/// taken this long; a fast answer says nothing.
pub const UPDATING_AFTER_MS: u64 = 1_000;
pub const TRY_AGAIN: &str = "Try again";
/// The preview of a description that opens with nothing but a picture.
pub fn image_named(alt: &str) -> String {
    match alt.trim() {
        "" => "Image attachment".to_owned(),
        alt => format!("Image: {alt}"),
    }
}
pub const READ_OVERVIEW: &str = "Read overview";
pub const DESCRIPTION: &str = "Description";
pub const CONVERSATION: &str = "Conversation";
pub const JUMP_TO_CONVERSATION: &str = "Jump to conversation";

/// The overview's disclosure of the facts Details shows: "PR facts".
pub fn facts_label(noun: &str) -> String {
    format!("{noun} facts")
}

/// The overview's conversation link until the conversation is drawn here.
pub fn open_conversation_on(provider: &str) -> String {
    format!("Open conversation on {provider}")
}

/// The conversation's sentence when the provider's server is older than
/// its request needs ([`Failure::TooOld`]); no Try again goes with it.
/// Provisional wording.
pub fn conversation_too_old(provider: &str) -> String {
    format!("This {provider} server is too old to show the conversation here.")
}

/// The overview's line under the title: "Open · mira" (a draft says so).
/// The board holds open requests only.
pub fn state_line(draft: bool, author: Option<&str>) -> String {
    let state = if draft { "Draft" } else { "Open" };
    match author {
        Some(author) if !author.is_empty() => format!("{state} \u{b7} {author}"),
        _ => state.to_owned(),
    }
}

/// Said while a rate-limited answer stops these requests: the board's own
/// "{provider} rate limited", and when Try again can ask, since nothing here
/// retries by itself.
pub fn paused_line(provider: &str, left_ms: u64) -> String {
    format!(
        "{provider} rate limited \u{2014} try again in {}",
        crate::status::human_duration(left_ms.div_ceil(1000))
    )
}

/// The line standing in for a description not shown: loading (once a
/// request went out), failed or paused. `None` for [`Shown::Ready`] and for
/// [`Shown::Idle`], whose reserved space says nothing while the selection
/// settles. A request GitHub gave up on adds the query-timeout sentence,
/// which is about GitHub's own limit, so no other provider's line has it.
pub fn standing_line(shown: &Shown, provider: &str) -> Option<String> {
    match shown {
        Shown::Idle | Shown::Ready(_) => None,
        Shown::Outdated { .. } => Some(REFRESH_FAILED.to_owned()),
        Shown::Updating { .. } => Some(UPDATING.to_owned()),
        Shown::Loading => Some(LOADING.to_owned()),
        Shown::Failed {
            why: Failure::GaveUp,
        } if provider == crate::provider::GITHUB_NAME => {
            Some(format!("{FAILED} {}", crate::status::query_timeout_text()))
        }
        Shown::Failed { .. } => Some(FAILED.to_owned()),
        Shown::Paused { left_ms } => Some(paused_line(provider, *left_ms)),
    }
}

/// Said under a description that was cut at [`MAX_DESCRIPTION_BYTES`].
pub fn cut_note(provider: &str) -> String {
    format!("This description is longer than PR Marmot shows. The rest is on {provider}.")
}

/// The request: the body and when the pull request last changed. The
/// number is inlined, as in the reader's other pull-request queries.
pub fn query(number: u64) -> String {
    format!(
        "query($owner:String!,$name:String!){{\n  rateLimit {{ limit cost remaining resetAt }}\n  repository(owner:$owner, name:$name){{ pullRequest(number:{number}){{ body updatedAt }} }}\n}}"
    )
}

/// A pull request's description as GitHub gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    /// The body as typed (markdown), cut at [`MAX_DESCRIPTION_BYTES`].
    pub body: String,
    /// The body was longer than that and was cut.
    pub truncated: bool,
    pub updated_at: Option<String>,
    /// The body parsed once, when it arrived: drawing a frame (a scrolled
    /// overview draws one per wheel step) never parses it again.
    blocks: Vec<Block>,
}

impl Description {
    pub fn new(body: String, truncated: bool, updated_at: Option<String>) -> Self {
        Self::parsed(
            comment::parse(&body, truncated),
            body,
            truncated,
            updated_at,
        )
    }

    /// A body whose forge leaves some addresses relative to `place`.
    pub fn at(
        place: &dyn comment::Place,
        body: String,
        truncated: bool,
        updated_at: Option<String>,
    ) -> Self {
        let blocks = comment::parse_at(&body, truncated, place);
        Self::parsed(blocks, body, truncated, updated_at)
    }

    fn parsed(
        blocks: Vec<Block>,
        body: String,
        truncated: bool,
        updated_at: Option<String>,
    ) -> Self {
        Self {
            body,
            truncated,
            updated_at,
            blocks,
        }
    }

    /// The body as the renderer draws it.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// What it holds in memory, near enough: the body, and the parsed
    /// blocks' text and nodes. The cache is bounded by this.
    pub fn held_bytes(&self) -> usize {
        self.body.len() + blocks_bytes(&self.blocks)
    }
}

fn blocks_bytes(blocks: &[Block]) -> usize {
    blocks.iter().map(block_bytes).sum()
}

fn inlines_bytes(inlines: &[comment::Inline]) -> usize {
    inlines.iter().map(inline_bytes).sum()
}

fn cells_bytes(cells: &[Vec<comment::Inline>]) -> usize {
    cells
        .iter()
        .map(|cell| std::mem::size_of::<Vec<comment::Inline>>() + inlines_bytes(cell))
        .sum()
}

/// A media address's heap: its address, words and who serves it.
fn media_bytes(media: &crate::reader::media::MediaRef) -> usize {
    use crate::reader::media::MediaOrigin;
    media.url.len()
        + media.alt.len()
        + match &media.origin {
            MediaOrigin::GithubAttachment { uuid } => uuid.len(),
            MediaOrigin::External { host } => host.len(),
            _ => 0,
        }
        + media
            .upload
            .as_ref()
            .map_or(0, |upload| upload.held_bytes())
}

fn block_bytes(block: &Block) -> usize {
    std::mem::size_of::<Block>()
        + match block {
            Block::Paragraph(inlines) | Block::Heading(inlines) => inlines_bytes(inlines),
            Block::Quote(blocks) => blocks_bytes(blocks),
            Block::List { items, .. } => items
                .iter()
                .map(|item| std::mem::size_of::<Vec<Block>>() + blocks_bytes(item))
                .sum(),
            Block::Code(text) | Block::Suggestion { text, .. } => text.len(),
            Block::Rule => 0,
            Block::Media { media, .. } => media_bytes(media),
            Block::Details { summary, blocks } => inlines_bytes(summary) + blocks_bytes(blocks),
            Block::Table {
                align,
                header,
                rows,
                ..
            } => {
                std::mem::size_of_val(align.as_slice())
                    + cells_bytes(header)
                    + rows
                        .iter()
                        .map(|row| {
                            std::mem::size_of::<Vec<Vec<comment::Inline>>>() + cells_bytes(row)
                        })
                        .sum::<usize>()
            }
        }
}

fn inline_bytes(inline: &comment::Inline) -> usize {
    use comment::Inline;
    std::mem::size_of::<Inline>()
        + match inline {
            Inline::Text(text) | Inline::Code(text) => text.len(),
            Inline::Emphasis(inlines) | Inline::Strong(inlines) => inlines_bytes(inlines),
            Inline::Link { label, url } => inlines_bytes(label) + url.len(),
            Inline::Image { alt, src } => alt.len() + src.as_ref().map_or(0, media_bytes),
            Inline::Break | Inline::Task { .. } => 0,
        }
}

/// Fetch one pull request's description.
pub fn fetch(graphql: Graphql, repo: &str, number: u64) -> Result<Description, GhError> {
    let Some((owner, name)) = repo.split_once('/').filter(|_| valid_repo(repo)) else {
        return Err(GhError::Parse(format!("not a repository: {repo}")));
    };
    let Some(body) = graphql(&query(number), &[("owner", owner), ("name", name)])? else {
        return Err(GhError::Parse(
            "description: the answer was too large".into(),
        ));
    };
    parse_answer(&body)
}

/// Read GitHub's answer to [`query`].
pub fn parse_answer(answer: &Value) -> Result<Description, GhError> {
    let pull = answer
        .pointer("/data/repository/pullRequest")
        .filter(|v| !v.is_null())
        .ok_or_else(
            || match missing(answer, "no pull request in the response") {
                ReaderError::Gh(e) => e,
                // Never `{:?}`: a derived Debug would link every error's
                // name, other providers' included, into the iPad library.
                _ => GhError::Parse("description: no pull request in the response".into()),
            },
        )?;
    let body = pull
        .get("body")
        .map(|b| b.as_str().unwrap_or_default())
        .ok_or_else(|| GhError::Parse("description: no body".into()))?;
    let (body, truncated) = bounded(body);
    Ok(Description::new(
        body,
        truncated,
        pull.get("updatedAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
    ))
}

/// `body` cut at [`MAX_DESCRIPTION_BYTES`], and whether it was.
pub(crate) fn bounded(body: &str) -> (String, bool) {
    if body.len() <= MAX_DESCRIPTION_BYTES {
        return (body.to_owned(), false);
    }
    let mut end = MAX_DESCRIPTION_BYTES;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    (body[..end].to_owned(), true)
}

/// What Details previews: the first block that says something. Leading
/// headings and rules, blank blocks (a lone `<br>`) and pictures (a logo, a
/// row of badges) are passed over while words follow, so a template's
/// "## Summary" gives way to the paragraph under it (a template's HTML
/// comments are the parser's to drop). A body that is only a checklist,
/// code or an image shows that; only headings, the first of them. `None`
/// for nothing visible.
pub fn preview(blocks: &[Block]) -> Option<&Block> {
    let says = |b: &&Block| {
        !matches!(b, Block::Heading(_) | Block::Rule)
            && !comment::plain_text(std::slice::from_ref(*b))
                .trim()
                .is_empty()
    };
    blocks
        .iter()
        .find(|b| says(b) && !only_pictures(b))
        .or_else(|| blocks.iter().find(says))
        .or_else(|| {
            blocks.iter().find(|b| {
                !comment::plain_text(std::slice::from_ref(*b))
                    .trim()
                    .is_empty()
            })
        })
        .or_else(|| blocks.first())
}

/// A paragraph of nothing but images (and the spaces and breaks between
/// them), linked or not, or a media block (an image, a video, an
/// attachment standing on its own).
fn only_pictures(block: &Block) -> bool {
    fn pictures(inlines: &[comment::Inline]) -> bool {
        use comment::Inline;
        inlines.iter().all(|inline| match inline {
            Inline::Image { .. } | Inline::Break => true,
            Inline::Text(text) => text.trim().is_empty(),
            Inline::Link { label, .. } => pictures(label),
            _ => false,
        })
    }
    match block {
        Block::Paragraph(inlines) => pictures(inlines),
        Block::Media { .. } => true,
        _ => false,
    }
}

/// The alt text of a paragraph's first picture, linked or not.
fn first_alt(block: &Block) -> Option<String> {
    fn find(inlines: &[comment::Inline]) -> Option<String> {
        use comment::Inline;
        inlines.iter().find_map(|inline| match inline {
            Inline::Image { alt, .. } => Some(alt.clone()),
            Inline::Link { label, .. } => find(label),
            _ => None,
        })
    }
    match block {
        Block::Paragraph(inlines) => find(inlines),
        // An image on its own: its words. A video or an attachment reads
        // as its link.
        Block::Media {
            media,
            kind: super::media::MediaKind::Image,
            ..
        } => Some(media.alt.clone()),
        _ => None,
    }
}

/// The preview as Details draws it: the [`preview`] block as plain text, a
/// list's items each on their own line after their marker, a description
/// that is only pictures as its first one, named ([`image_named`]): the
/// preview stays text, and never says a picture failed. `code` when the
/// block is code, drawn in the code face. Details clamps it to [`PREVIEW_LINES`] lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub text: String,
    pub code: bool,
}

pub fn preview_text(blocks: &[Block]) -> Option<Preview> {
    let block = preview(blocks)?;
    let text = match block {
        Block::List { start, items } => items
            .iter()
            .enumerate()
            .map(|(n, item)| {
                // An unordered task's box is its marker, as drawn.
                let (marker, item) = super::comment_view::list_item(*start, n, item);
                let item = comment::plain_text(&item).replace('\n', " ");
                format!("{marker} {item}")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ if only_pictures(block) && first_alt(block).is_some() => {
            image_named(&first_alt(block).unwrap_or_default())
        }
        // A folded block previews as it is drawn: its summary only.
        Block::Details { summary, .. } => comment::plain_text(&[Block::Paragraph(summary.clone())]),
        other => comment::plain_text(std::slice::from_ref(other)),
    };
    let text = text.trim_end().to_owned();
    (!text.trim().is_empty()).then_some(Preview {
        text,
        code: matches!(block, Block::Code(_)),
    })
}

/// Which description, for whom, as of when: the account and host it was
/// read with, the pull request, and the row's last change, so a pull request
/// edited since is read again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub account: String,
    pub host: String,
    pub repo: String,
    pub number: u64,
    pub updated_at: Option<String>,
}

impl Key {
    pub(crate) fn same_pull(&self, other: &Key) -> bool {
        self.account == other.account
            && self.host == other.host
            && self.repo == other.repo
            && self.number == other.number
    }
}

/// Why a request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Refused or unreadable: "Couldn't load description."
    Refused,
    /// GitHub stopped answering in time: the query-timeout sentence too.
    GaveUp,
    /// Rate limited: every request here waits for the reset ([`Pause`]).
    RateLimited,
    /// The server does not know a field or type the request names: it is
    /// older than the request needs, so asking again cannot help and no
    /// Try again is offered ([`crate::provider::Provider::too_old_for`]).
    TooOld,
}

/// After a rate-limited answer no description or conversation request is
/// sent until the reset, clamped to [`MIN_PAUSE_MS`]..[`MAX_PAUSE_MS`].
/// Milliseconds on the front end's monotonic clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pause {
    until: Option<u64>,
}

impl Pause {
    /// A rate-limited answer: wait `wait_ms` (the provider's reset or
    /// retry-after) from `now`, clamped; a longer pause already set stays.
    pub fn hit(&mut self, now: u64, wait_ms: u64) {
        let until = now.saturating_add(wait_ms.clamp(MIN_PAUSE_MS, MAX_PAUSE_MS));
        self.until = Some(self.until.map_or(until, |old| old.max(until)));
    }

    /// How long the pause still lasts, or `None` when requests may go.
    pub fn left(&self, now: u64) -> Option<u64> {
        self.until
            .filter(|&until| now < until)
            .map(|until| until - now)
    }
}

/// What to show for the current pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Nothing asked yet: the space stays reserved and says nothing.
    Idle,
    /// The request has started.
    Loading,
    Ready(Arc<Description>),
    /// An older version of this pull request's description, kept while the
    /// newer one could not be read: drawn as it was, with [`REFRESH_FAILED`].
    Outdated {
        found: Arc<Description>,
        why: Failure,
    },
    /// An older version of this pull request's description, kept while the
    /// newer one is read and the read is said ([`UPDATING`]): Try again
    /// asked for it, or it has run [`UPDATING_AFTER_MS`].
    /// `asked`: Try again asked, so its button stays where focus was.
    Updating {
        found: Arc<Description>,
        asked: bool,
    },
    /// The last request failed, and why.
    Failed {
        why: Failure,
    },
    /// Not read, and requests wait for a rate limit's reset for `left_ms`
    /// ([`paused_line`]).
    Paused {
        left_ms: u64,
    },
}

/// What the front end does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Wait `after_ms`, then call [`Loads::due`] with this generation: the
    /// selection's rest ([`SETTLE_MS`]), or the time until the request
    /// budget has room again.
    Wait {
        generation: u64,
        after_ms: u64,
    },
    /// Send this request now, off the main thread, and report it with
    /// [`Loads::arrived`].
    Fetch(Key),
}

/// The load rule for descriptions: one pull request at a time is current;
/// a resting selection asks after [`SETTLE_MS`], an explicit open at once,
/// a cached one never; one request at a time, and at most [`PER_MINUTE`] a
/// minute after a [`BURST`]; a moved selection drops the queued ask; an
/// answer for another pull request is kept but not shown; a failure is
/// never kept as an empty description and is not asked again by itself.
/// Times are milliseconds on the front end's monotonic clock.
#[derive(Debug, Default)]
pub struct Loads {
    cache: VecDeque<(Key, Arc<Description>)>,
    cached_bytes: usize,
    current: Option<Key>,
    generation: u64,
    in_flight: Vec<Key>,
    /// A newer version read over a kept one: since when, and whether Try
    /// again asked for it.
    updating: Option<(Key, u64, bool)>,
    retrying: bool,
    waiting: Option<Key>,
    failed: VecDeque<(Key, Failure)>,
    /// Shared with the conversation's requests: one rate limit stops both.
    pub pause: Pause,
    /// When the budget would be back to empty (a generic cell rate):
    /// a request may go while this is within the burst of now.
    budget_at: u64,
}

pub(crate) const INTERVAL_MS: u64 = 60_000 / PER_MINUTE;

impl Loads {
    /// Spend one request of the budget for another background read (a
    /// conversation read again after a refresh): `false`, and nothing
    /// spent, when it has no room now. Never waits.
    pub fn take_budget(&mut self, now: u64) -> bool {
        if now < self.budget_at.saturating_sub((BURST - 1) * INTERVAL_MS) {
            return false;
        }
        self.take(now);
        true
    }

    fn take(&mut self, now: u64) {
        self.budget_at = self.budget_at.max(now) + INTERVAL_MS;
    }

    /// The selection changed: `key` is the one pull request Details shows
    /// (`None` with Details closed, nothing or several selected). `explicit`
    /// for opening Details or the overview, which asks at once.
    pub fn select(&mut self, key: Option<Key>, explicit: bool, now: u64) -> Step {
        self.generation += 1;
        self.waiting = None;
        self.current = key.clone();
        let Some(key) = key else {
            return Step::Nothing;
        };
        if self.cached(&key).is_some() || self.in_flight.contains(&key) {
            return Step::Nothing;
        }
        if self.failure(&key).is_some() && !explicit {
            return Step::Nothing;
        }
        if explicit {
            return self.start(key, now);
        }
        Step::Wait {
            generation: self.generation,
            after_ms: SETTLE_MS,
        }
    }

    /// The wait for `generation` is over: ask, if the selection rested.
    pub fn due(&mut self, generation: u64, now: u64) -> Step {
        if generation != self.generation {
            return Step::Nothing;
        }
        match self.current.clone() {
            // A failed one is asked only when someone asked for it (an
            // explicit open or Try again) and it waited for the budget or a
            // pause: never by itself.
            Some(key)
                if self.cached(&key).is_none()
                    && !self.in_flight.contains(&key)
                    && (self.failure(&key).is_none() || self.waiting.as_ref() == Some(&key)) =>
            {
                self.start(key, now)
            }
            _ => Step::Nothing,
        }
    }

    /// Try again, for the current pull request. During a rate limit's pause
    /// it asks once the pause is over (a [`Step::Wait`] until then).
    pub fn retry(&mut self, now: u64) -> Step {
        match self.current.clone() {
            Some(key) if !self.in_flight.contains(&key) && self.cached(&key).is_none() => {
                self.failed.retain(|(k, _)| k != &key);
                self.retrying = true;
                let step = self.start(key, now);
                self.retrying = false;
                step
            }
            _ => Step::Nothing,
        }
    }

    /// An answer for `key`: kept (also for a pull request no longer
    /// current), or remembered as failed (`Err(why)`), never as empty. For
    /// a rate-limited answer the front end calls [`Pause::hit`] first.
    /// Returns the next request, when the current one was waiting for it.
    pub fn arrived(&mut self, key: &Key, answer: Result<Description, Failure>, now: u64) -> Step {
        self.in_flight.retain(|k| k != key);
        if self.updating.as_ref().is_some_and(|(k, _, _)| k == key) {
            self.updating = None;
        }
        match answer {
            Ok(description) => {
                self.failed.retain(|(k, _)| k != key);
                self.forget_pull(key);
                self.cached_bytes += description.held_bytes();
                self.cache.push_back((key.clone(), Arc::new(description)));
                while self.cache.len() > MAX_CACHED_DESCRIPTIONS
                    || (self.cached_bytes > MAX_CACHED_BYTES && self.cache.len() > 1)
                {
                    if let Some((_, gone)) = self.cache.pop_front() {
                        self.cached_bytes -= gone.held_bytes();
                    }
                }
            }
            Err(why) => {
                self.failed.retain(|(k, _)| k != key);
                self.failed.push_back((key.clone(), why));
                while self.failed.len() > MAX_FAILED {
                    self.failed.pop_front();
                }
            }
        }
        match self.waiting.take() {
            Some(next)
                if self.current.as_ref() == Some(&next)
                    && self.cached(&next).is_none()
                    && !self.in_flight.contains(&next) =>
            {
                self.start(next, now)
            }
            _ => Step::Nothing,
        }
    }

    /// What to show for the current pull request.
    pub fn shown(&self) -> Shown {
        match &self.current {
            Some(key) => self.shown_for(key),
            None => Shown::Idle,
        }
    }

    /// What to show for `key`, current or not (the overview's pull request).
    /// While a newer version of a pull request is settling, loading, paused
    /// or refused, the version already read stays as it was: an active pull
    /// request changes on every comment, and its page must not blank.
    pub fn shown_for(&self, key: &Key) -> Shown {
        if let Some(found) = self.cached(key) {
            return Shown::Ready(found);
        }
        let older = self
            .cache
            .iter()
            .rev()
            .find(|(k, _)| k.same_pull(key))
            .map(|(_, d)| Arc::clone(d));
        match (older, self.in_flight.contains(key), self.failure(key)) {
            (Some(found), false, Some(why)) => Shown::Outdated { found, why },
            (Some(found), _, _) => Shown::Ready(found),
            (None, true, _) => Shown::Loading,
            (None, false, Some(why)) => Shown::Failed { why },
            (None, false, None) => Shown::Idle,
        }
    }

    /// [`Loads::shown`] at `now`: a pull request not read yet, or not read
    /// because of the rate limit, says the pause while it lasts.
    pub fn shown_at(&self, now: u64) -> Shown {
        match &self.current {
            Some(key) => self.shown_for_at(key, now),
            None => Shown::Idle,
        }
    }

    /// [`Loads::shown_for`] at `now`, the pause said as in [`Loads::shown_at`].
    pub fn shown_for_at(&self, key: &Key, now: u64) -> Shown {
        let shown = self.shown_for(key);
        match (shown, self.pause.left(now)) {
            (Shown::Idle | Shown::Failed { .. }, Some(left_ms)) => Shown::Paused { left_ms },
            (Shown::Ready(found), _) if self.updating_at(key).is_some_and(|at| now >= at) => {
                Shown::Updating {
                    found,
                    asked: self.updating.as_ref().is_some_and(|(_, _, asked)| *asked),
                }
            }
            (shown, _) => shown,
        }
    }

    /// When a kept description starts saying [`UPDATING`] while its newer
    /// version is read, so the front end can draw again then (a view keeps
    /// its last frame until told): at once for Try again,
    /// [`UPDATING_AFTER_MS`] after a background read went out. `None` when
    /// no newer version of `key`'s pull request is being read over a kept
    /// one.
    pub fn updating_at(&self, key: &Key) -> Option<u64> {
        let (k, since, asked) = self.updating.as_ref()?;
        (k == key && self.in_flight.contains(key) && self.cached(key).is_none()).then_some(
            if *asked {
                *since
            } else {
                since + UPDATING_AFTER_MS
            },
        )
    }

    pub fn current(&self) -> Option<&Key> {
        self.current.as_ref()
    }

    fn start(&mut self, key: Key, now: u64) -> Step {
        // Rate limited: nothing goes until the reset; the current pull
        // request is looked at again then ([`Loads::due`]).
        if let Some(left) = self.pause.left(now) {
            self.waiting = Some(key);
            return Step::Wait {
                generation: self.generation,
                after_ms: left,
            };
        }
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            self.waiting = Some(key);
            return Step::Nothing;
        }
        let allowed_from = self.budget_at.saturating_sub((BURST - 1) * INTERVAL_MS);
        if now < allowed_from {
            self.waiting = Some(key);
            return Step::Wait {
                generation: self.generation,
                after_ms: allowed_from - now,
            };
        }
        self.take(now);
        // Asked now: no longer waiting for the budget or the one slot.
        if self.waiting.as_ref() == Some(&key) {
            self.waiting = None;
        }
        self.failed.retain(|(k, _)| k != &key);
        if self.cache.iter().any(|(k, _)| k.same_pull(&key)) {
            self.updating = Some((key.clone(), now, self.retrying));
        }
        self.in_flight.push(key.clone());
        Step::Fetch(key)
    }

    fn forget_pull(&mut self, key: &Key) {
        let mut freed = 0;
        self.cache.retain(|(k, d)| {
            let same = k.same_pull(key);
            if same {
                freed += d.held_bytes();
            }
            !same
        });
        self.cached_bytes -= freed;
    }

    fn cached(&self, key: &Key) -> Option<Arc<Description>> {
        self.cache
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, d)| d.clone())
    }

    fn failure(&self, key: &Key) -> Option<Failure> {
        self.failed
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, why)| *why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(number: u64) -> Key {
        Key {
            account: "github.com/octo".into(),
            host: "github.com".into(),
            repo: "demo-labs/atlas".into(),
            number,
            updated_at: Some("2026-12-11T09:00:00Z".into()),
        }
    }

    fn described(body: &str) -> Description {
        Description::new(body.into(), false, None)
    }

    fn text(block: Option<&Block>) -> String {
        comment::plain_text(block.map(std::slice::from_ref).unwrap_or_default())
    }

    #[test]
    fn the_preview_is_the_first_paragraph_or_list_after_a_heading() {
        let blocks = described("## Summary\n\nDownloaded maps used to disappear.\n\n- one\n")
            .blocks()
            .to_vec();
        assert_eq!(text(preview(&blocks)), "Downloaded maps used to disappear.");
        // Headings with nothing under them give way to the next block, here
        // a list.
        let blocks = described("## What\n\n## Why\n\n- because\n")
            .blocks()
            .to_vec();
        assert!(
            matches!(preview(&blocks), Some(Block::List { .. })),
            "{blocks:?}"
        );
        assert_eq!(text(preview(&blocks)), "because");
    }

    #[test]
    fn a_body_that_is_only_a_checklist_code_or_an_image_shows_that() {
        let list = described("- [ ] tests\n- [x] docs\n").blocks().to_vec();
        assert_eq!(
            text(preview(&list)),
            format!(
                "{} tests\n{} docs",
                crate::reader::comment::TASK_OPEN,
                crate::reader::comment::TASK_DONE
            )
        );
        let code = described("```\ncargo test\n```\n").blocks().to_vec();
        assert!(matches!(preview(&code), Some(Block::Code(_))));
        let image = described("![Offline trail map](https://example.com/a.png)")
            .blocks()
            .to_vec();
        match preview(&image) {
            Some(Block::Media { media, kind, .. }) => {
                assert_eq!(media.alt, "Offline trail map");
                assert_eq!(*kind, crate::reader::media::MediaKind::Image);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            text(preview(described("## Only a heading").blocks())),
            "Only a heading"
        );
        assert_eq!(preview(described("").blocks()), None);
    }

    #[test]
    fn the_preview_text_marks_list_items_and_names_images() {
        let got = |body: &str| preview_text(described(body).blocks());
        assert_eq!(
            got("## Summary\n\n- Restore the last download.\n- Keep the saved map.\n"),
            Some(Preview {
                text: "\u{2022} Restore the last download.\n\u{2022} Keep the saved map.".into(),
                code: false
            })
        );
        assert_eq!(got("3. three\n4. four").unwrap().text, "3. three\n4. four");
        assert_eq!(
            got("- [ ] Unit tests\n- [x] Tried offline\n\n")
                .unwrap()
                .text,
            "\u{2610} Unit tests\n\u{2611} Tried offline"
        );
        assert_eq!(got("1. [x] Docs").unwrap().text, "1. \u{2611} Docs");
        assert_eq!(
            got("![Offline trail map](x.png)").unwrap().text,
            "Image: Offline trail map"
        );
        assert_eq!(
            got("Uses **bold** and `code` and [a link](https://example.com).").unwrap(),
            Preview {
                text: "Uses bold and code and a link.".into(),
                code: false
            }
        );
        assert!(got("```\ncargo test\n```").unwrap().code);
        assert_eq!(got("   \n\n"), None);
    }

    #[test]
    fn the_state_line_names_draft_and_author() {
        assert_eq!(state_line(false, Some("mira")), "Open \u{b7} mira");
        assert_eq!(state_line(true, Some("mira")), "Draft \u{b7} mira");
        assert_eq!(state_line(false, None), "Open");
        assert_eq!(facts_label("MR"), "MR facts");
    }

    #[test]
    fn a_body_past_the_ceiling_is_cut_on_a_character_and_said_to_be() {
        let long = "é".repeat(MAX_DESCRIPTION_BYTES);
        let answer = serde_json::json!({ "data": { "repository": { "pullRequest": {
            "body": long, "updatedAt": "2026-12-11T09:00:00Z" } } } });
        let got = parse_answer(&answer).unwrap();
        assert!(got.truncated);
        assert!(got.body.len() <= MAX_DESCRIPTION_BYTES);
        assert_eq!(got.updated_at.as_deref(), Some("2026-12-11T09:00:00Z"));
        let empty = serde_json::json!({ "data": { "repository": { "pullRequest": {
            "body": "", "updatedAt": null } } } });
        assert_eq!(parse_answer(&empty).unwrap(), described(""));
        let gone = serde_json::json!({ "data": { "repository": { "pullRequest": null } },
            "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve" }] });
        assert!(parse_answer(&gone).is_err());
    }

    #[test]
    fn the_request_names_one_pull_request_and_sends_its_repository_as_variables() {
        let sent = std::cell::RefCell::new(Vec::new());
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            sent.borrow_mut().push((
                query.to_owned(),
                vars.iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect::<Vec<_>>(),
            ));
            Ok(Some(
                serde_json::json!({ "data": { "repository": { "pullRequest": {
                "body": "Hello", "updatedAt": "2026-12-11T09:00:00Z" } } } }),
            ))
        };
        let got = fetch(&graphql, "demo-labs/atlas", 284).unwrap();
        assert_eq!(got.body, "Hello");
        let sent = sent.borrow().clone();
        assert_eq!(sent.len(), 1);
        assert!(sent[0]
            .0
            .contains("pullRequest(number:284){ body updatedAt }"));
        assert!(!sent[0].0.contains("mutation"));
        assert_eq!(
            sent[0].1,
            vec![
                ("owner".to_owned(), "demo-labs".to_owned()),
                ("name".to_owned(), "atlas".to_owned())
            ]
        );
        assert!(fetch(&graphql, "not a repo", 1).is_err());
        let too_large = |_: &str, _: &[(&str, &str)]| Ok(None);
        assert!(fetch(&too_large, "demo-labs/atlas", 1).is_err());
    }

    /// Answers every bounded read with one description and counts them.
    #[derive(Default)]
    struct Counted(std::sync::Mutex<Vec<(String, usize)>>);

    impl crate::github::GithubTransport for Counted {
        fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
            panic!("a description is read bounded")
        }

        fn graphql_bounded(
            &self,
            query: &str,
            _: &[(&str, &str)],
            max_bytes: usize,
        ) -> Result<Option<Value>, GhError> {
            self.0.lock().unwrap().push((query.to_owned(), max_bytes));
            Ok(Some(
                serde_json::json!({ "data": { "repository": { "pullRequest": {
                "body": "Restores maps.", "updatedAt": "2026-12-11T09:00:00Z" } } } }),
            ))
        }
    }

    impl crate::github::RestTransport for Counted {
        fn rest_get(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
            panic!("no REST for a description")
        }
    }

    #[test]
    fn github_reads_a_description_with_one_bounded_request_and_pushin_reads_none() {
        use crate::provider::Provider;
        let transport = Arc::new(Counted::default());
        let github = crate::github::provider::GithubProvider::new(transport.clone(), None);
        assert!(github.reads_descriptions());
        let got = github.description("demo-labs/atlas", 284).unwrap();
        assert_eq!(got.body, "Restores maps.");
        let sent = transport.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1, MAX_DESCRIPTION_RESPONSE_BYTES);
        let pushin = crate::pushin::PushinProvider::new(Arc::new(Counted::default()));
        assert!(!pushin.reads_descriptions());
    }

    const REST: Step = Step::Nothing;

    fn waits(step: Step) -> u64 {
        match step {
            Step::Wait {
                generation,
                after_ms,
            } => {
                assert_eq!(after_ms, SETTLE_MS);
                generation
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_resting_selection_asks_once_and_passing_rows_ask_nothing() {
        let mut loads = Loads::default();
        // Arrowing through 20 rows: each selection replaces the last wait.
        let mut generations = Vec::new();
        for n in 1..=20 {
            generations.push(waits(loads.select(Some(key(n)), false, n * 40)));
        }
        // Every wait but the last is over for nothing.
        for generation in &generations[..19] {
            assert_eq!(loads.due(*generation, 2_000), REST);
        }
        assert_eq!(loads.shown(), Shown::Idle);
        assert_eq!(loads.due(generations[19], 2_000), Step::Fetch(key(20)));
        assert_eq!(loads.shown(), Shown::Loading);
        // Asking again while it runs sends nothing.
        assert_eq!(loads.select(Some(key(20)), true, 2_100), REST);
        assert_eq!(loads.arrived(&key(20), Ok(described("x")), 2_200), REST);
        assert!(matches!(loads.shown(), Shown::Ready(_)));
        // Back to a cached row: shown at once, nothing sent.
        waits(loads.select(Some(key(3)), false, 2_300));
        assert_eq!(loads.select(Some(key(20)), false, 2_340), REST);
        assert!(matches!(loads.shown(), Shown::Ready(_)));
    }

    #[test]
    fn an_explicit_open_asks_at_once_and_closed_details_ask_nothing() {
        let mut loads = Loads::default();
        assert_eq!(loads.select(Some(key(1)), true, 0), Step::Fetch(key(1)));
        let mut loads = Loads::default();
        let generation = waits(loads.select(Some(key(1)), false, 0));
        // Details closed (or several rows selected) before the wait ended.
        assert_eq!(loads.select(None, false, 100), REST);
        assert_eq!(loads.due(generation, 400), REST);
        assert_eq!(loads.shown(), Shown::Idle);
    }

    #[test]
    fn one_request_at_a_time_and_a_newer_selection_waits_for_it() {
        let mut loads = Loads::default();
        assert_eq!(loads.select(Some(key(1)), true, 0), Step::Fetch(key(1)));
        let generation = waits(loads.select(Some(key(2)), false, 100));
        // 2 rested, but 1 is still out: 2 waits for it.
        assert_eq!(loads.due(generation, 500), REST);
        assert_eq!(loads.shown(), Shown::Idle);
        assert_eq!(
            loads.arrived(&key(1), Ok(described("one")), 900),
            Step::Fetch(key(2))
        );
        // A waiting ask for a row no longer selected is dropped.
        let mut loads = Loads::default();
        loads.select(Some(key(1)), true, 0);
        loads.select(Some(key(2)), true, 10);
        loads.select(Some(key(3)), false, 20);
        assert_eq!(loads.arrived(&key(1), Ok(described("a")), 30), REST);
    }

    #[test]
    fn reversing_during_a_slow_request_shows_the_right_pull_request() {
        let mut loads = Loads::default();
        assert_eq!(loads.select(Some(key(1)), true, 0), Step::Fetch(key(1)));
        let generation = waits(loads.select(Some(key(2)), false, 100));
        assert_eq!(loads.due(generation, 500), REST);
        // Back to 1 while its request runs: no second request for 1.
        assert_eq!(loads.select(Some(key(1)), false, 600), REST);
        assert_eq!(loads.shown(), Shown::Loading);
        // 1 answers; 2 is no longer selected, so it is not asked for.
        assert_eq!(loads.arrived(&key(1), Ok(described("one")), 2_000), REST);
        match loads.shown() {
            Shown::Ready(d) => assert_eq!(d.body, "one"),
            other => panic!("{other:?}"),
        }
        assert_eq!(loads.shown_for(&key(2)), Shown::Idle);
    }

    #[test]
    fn at_most_twenty_requests_a_minute_after_a_burst_of_five() {
        let mut loads = Loads::default();
        let mut now = 0;
        let mut sent = 0;
        let mut n = 0;
        // Someone stepping through rows for a minute, resting on each just
        // long enough: every answer comes back at once.
        while now < 60_000 {
            n += 1;
            let step = match loads.select(Some(key(n)), true, now) {
                Step::Wait {
                    generation,
                    after_ms,
                } => {
                    assert!(after_ms <= INTERVAL_MS, "{after_ms}");
                    now += after_ms;
                    loads.due(generation, now)
                }
                step => step,
            };
            if let Step::Fetch(k) = step {
                sent += 1;
                // A request that waited for the budget is asked once.
                assert_eq!(loads.arrived(&k, Ok(described("x")), now), Step::Nothing);
            }
            now += 100;
        }
        assert!((20..=BURST + 20).contains(&sent), "{sent}");
        // The burst: five at once, the sixth waits about three seconds.
        let mut loads = Loads::default();
        for n in 1..=5 {
            assert_eq!(loads.select(Some(key(n)), true, 0), Step::Fetch(key(n)));
            loads.arrived(&key(n), Ok(described("x")), 0);
        }
        match loads.select(Some(key(6)), true, 0) {
            Step::Wait {
                after_ms,
                generation,
            } => {
                assert_eq!(after_ms, INTERVAL_MS);
                assert_eq!(loads.due(generation, INTERVAL_MS), Step::Fetch(key(6)));
                assert_eq!(
                    loads.arrived(&key(6), Ok(described("x")), INTERVAL_MS),
                    Step::Nothing,
                    "its answer does not ask again"
                );
                assert!(matches!(loads.shown(), Shown::Ready(_)));
            }
            other => panic!("{other:?}"),
        }
        // One that waited for the budget and failed is not asked again by
        // itself (only Try again asks).
        let now = INTERVAL_MS;
        match loads.select(Some(key(7)), true, now) {
            Step::Wait {
                generation,
                after_ms,
            } => {
                let now = now + after_ms;
                assert_eq!(loads.due(generation, now), Step::Fetch(key(7)));
                assert_eq!(
                    loads.arrived(&key(7), Err(Failure::Refused), now),
                    Step::Nothing
                );
                assert_eq!(
                    loads.shown(),
                    Shown::Failed {
                        why: Failure::Refused
                    }
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failure_is_shown_never_kept_as_empty_and_asked_again_only_on_try_again() {
        let mut loads = Loads::default();
        loads.select(Some(key(1)), true, 0);
        assert_eq!(loads.arrived(&key(1), Err(Failure::GaveUp), 100), REST);
        assert_eq!(
            loads.shown(),
            Shown::Failed {
                why: Failure::GaveUp
            }
        );
        assert!(loads.cache.is_empty());
        // Selecting it again does not ask by itself.
        loads.select(Some(key(2)), false, 200);
        assert_eq!(loads.select(Some(key(1)), false, 300), REST);
        assert_eq!(
            loads.shown(),
            Shown::Failed {
                why: Failure::GaveUp
            }
        );
        assert_eq!(loads.retry(400), Step::Fetch(key(1)));
        assert_eq!(loads.shown(), Shown::Loading);
        loads.arrived(&key(1), Ok(described("ok")), 500);
        assert!(matches!(loads.shown(), Shown::Ready(_)));
    }

    #[test]
    fn nothing_is_said_until_a_request_goes_out() {
        assert_eq!(standing_line(&Shown::Idle, "GitHub"), None);
        assert_eq!(
            standing_line(&Shown::Loading, "GitHub").as_deref(),
            Some(LOADING)
        );
        assert_eq!(
            standing_line(
                &Shown::Failed {
                    why: Failure::Refused
                },
                "GitHub"
            )
            .as_deref(),
            Some(FAILED)
        );
        let gave_up = Shown::Failed {
            why: Failure::GaveUp,
        };
        assert_eq!(
            standing_line(&gave_up, "GitHub").as_deref(),
            Some(
                "Couldn't load description. GitHub gave up on this request before it finished \
                 \u{2014} it stops answering after about 10 seconds. Try again in a moment."
            )
        );
        assert_eq!(standing_line(&gave_up, "Other").as_deref(), Some(FAILED));
        assert_eq!(
            standing_line(&Shown::Paused { left_ms: 240_000 }, "GitHub").as_deref(),
            Some("GitHub rate limited \u{2014} try again in 4m")
        );
    }

    #[test]
    fn a_rate_limited_answer_reads_as_a_rate_limit() {
        let answer = serde_json::json!({"data": null, "errors": [{
            "type": "RATE_LIMITED", "message": "API rate limit exceeded for user ID 1."}]});
        assert!(
            matches!(parse_answer(&answer), Err(GhError::RateLimited { .. })),
            "{:?}",
            parse_answer(&answer)
        );
    }

    #[test]
    fn a_rate_limit_stops_every_request_until_the_reset_and_says_so() {
        let mut loads = Loads::default();
        assert_eq!(loads.select(Some(key(1)), true, 0), Step::Fetch(key(1)));
        loads.pause.hit(0, 120_000);
        assert_eq!(
            loads.arrived(&key(1), Err(Failure::RateLimited), 0),
            Step::Nothing
        );
        assert_eq!(loads.shown_at(1_000), Shown::Paused { left_ms: 119_000 });
        assert_eq!(
            paused_line("GitHub", 119_000),
            "GitHub rate limited \u{2014} try again in 1m"
        );
        // A resting selection, an explicit open and Try again all wait for
        // the reset; none is sent before it.
        let Step::Wait { generation, .. } = loads.select(Some(key(2)), false, 1_000) else {
            panic!("rest");
        };
        assert_eq!(
            loads.due(generation, 1_400),
            Step::Wait {
                generation,
                after_ms: 118_600
            }
        );
        assert_eq!(loads.shown_at(1_400), Shown::Paused { left_ms: 118_600 });
        assert!(matches!(
            loads.select(Some(key(3)), true, 2_000),
            Step::Wait {
                after_ms: 118_000,
                ..
            }
        ));
        loads.select(Some(key(1)), true, 3_000);
        assert!(matches!(
            loads.retry(3_000),
            Step::Wait {
                after_ms: 117_000,
                ..
            }
        ));
        // At the reset the row still selected is asked for.
        let Step::Wait { generation, .. } = loads.select(Some(key(2)), false, 4_000) else {
            panic!("rest");
        };
        assert_eq!(loads.due(generation, 120_000), Step::Fetch(key(2)));
        // The rate-limited row, after the reset: its failure, Try again asks.
        loads.arrived(&key(2), Ok(described("two")), 120_000);
        let mut loads2 = Loads::default();
        loads2.select(Some(key(1)), true, 0);
        loads2.pause.hit(0, 60_000);
        loads2.arrived(&key(1), Err(Failure::RateLimited), 0);
        assert_eq!(
            loads2.shown_at(60_000),
            Shown::Failed {
                why: Failure::RateLimited
            }
        );
        assert_eq!(loads2.select(Some(key(1)), false, 60_000), Step::Nothing);
        assert_eq!(loads2.retry(60_000), Step::Fetch(key(1)));
        // Clamped to one to fifteen minutes, as every other wait.
        let mut pause = Pause::default();
        pause.hit(0, 5_000);
        assert_eq!(pause.left(0), Some(MIN_PAUSE_MS));
        pause.hit(0, 10_000_000);
        assert_eq!(pause.left(0), Some(MAX_PAUSE_MS));
        pause.hit(0, 1);
        assert_eq!(pause.left(0), Some(MAX_PAUSE_MS), "a longer pause stays");
    }

    #[test]
    fn the_cache_is_bounded_by_count_and_bytes_and_an_edited_pull_request_is_read_again() {
        let mut loads = Loads::default();
        let mut now = 0;
        let mut fill = |loads: &mut Loads, k: Key, body: &str| {
            now += INTERVAL_MS * BURST;
            assert_eq!(
                loads.select(Some(k.clone()), true, now),
                Step::Fetch(k.clone())
            );
            loads.arrived(&k, Ok(described(body)), now);
        };
        for n in 0..(MAX_CACHED_DESCRIPTIONS as u64 + 5) {
            fill(&mut loads, key(n), "x");
        }
        assert_eq!(loads.cache.len(), MAX_CACHED_DESCRIPTIONS);
        // The oldest went first.
        assert_eq!(loads.shown_for(&key(0)), Shown::Idle);
        let last = MAX_CACHED_DESCRIPTIONS as u64 + 4;
        assert!(matches!(loads.shown_for(&key(last)), Shown::Ready(_)));
        // The same pull request, changed since: not the kept one, and the
        // old copy goes.
        let edited = Key {
            updated_at: Some("2026-12-11T10:00:00Z".into()),
            ..key(last)
        };
        fill(&mut loads, edited, "new");
        assert_eq!(loads.cache.len(), MAX_CACHED_DESCRIPTIONS);
        assert!(loads.cached(&key(last)).is_none());
        // Bytes: 40 bodies of 256 KiB are 10 MiB, more than kept.
        let big = "b".repeat(MAX_DESCRIPTION_BYTES);
        for n in 500..540 {
            fill(&mut loads, key(n), &big);
        }
        assert!(
            loads.cached_bytes <= MAX_CACHED_BYTES,
            "{}",
            loads.cached_bytes
        );
        assert_eq!(
            loads.cached_bytes,
            loads
                .cache
                .iter()
                .map(|(_, d)| d.held_bytes())
                .sum::<usize>()
        );
        assert!(matches!(loads.shown_for(&key(539)), Shown::Ready(_)));
        assert_eq!(loads.shown_for(&key(500)), Shown::Idle);
        for n in 0..(MAX_FAILED as u64 + 3) {
            now += INTERVAL_MS * BURST;
            loads.select(Some(key(1000 + n)), true, now);
            loads.arrived(&key(1000 + n), Err(Failure::Refused), now);
        }
        assert_eq!(loads.failed.len(), MAX_FAILED);
    }

    /// A description that opens with a details block previews its summary
    /// only, as the block is drawn folded.
    #[test]
    fn a_details_block_first_previews_its_summary_only() {
        let body = "<details>\n<summary>Why a steady connection</summary>\n\n\
                    A dropped link mid-sync left half a map.\n\n</details>\n\nAfter.";
        let preview = preview_text(described(body).blocks()).expect("a preview");
        assert_eq!(preview.text, "Why a steady connection");
        assert!(!preview.code);
    }

    /// Second-author read, 1: a blank block or a row of pictures first
    /// gives way to the words after it; a body of only a picture shows it.
    #[test]
    fn a_blank_block_or_a_picture_first_gives_way_to_the_words_after_it() {
        let previewed = |body: &str| {
            preview_text(described(body).blocks())
                .map(|p| p.text)
                .unwrap_or_else(|| EMPTY.to_owned())
        };
        assert_eq!(previewed("<br>\n\nReal text"), "Real text");
        assert_eq!(
            previewed("<!-- hint -->\n\n<br>\n\n## Summary\n\nReal text"),
            "Real text"
        );
        assert_eq!(
            previewed("![logo](https://e.org/l.png)\n\nReal text"),
            "Real text"
        );
        assert_eq!(
            previewed(
                "[![ci](https://e.org/ci.svg)](https://e.org/ci) ![v](https://e.org/v.svg)\n\nReal text"
            ),
            "Real text"
        );
        // Only pictures: the first one, named (design answer on media).
        assert_eq!(previewed("![logo](https://e.org/l.png)"), "Image: logo");
        assert_eq!(previewed("![](https://e.org/l.png)\n"), "Image attachment");
        assert_eq!(
            previewed("[![ci](https://e.org/ci.svg)](https://e.org/ci) ![v](https://e.org/v.svg)"),
            "Image: ci"
        );
        assert_eq!(previewed("<br>"), EMPTY);
        assert_eq!(previewed("## Only\n\n## Headings"), "Only");
        // An attachment or a video standing on its own is passed over too.
        let upload =
            "https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";
        assert_eq!(previewed(&format!("{upload}\n\nReal text")), "Real text");
        assert_eq!(
            previewed(&format!("<video src=\"{upload}\"></video>\n\nReal text")),
            "Real text"
        );
    }

    fn newer(number: u64) -> Key {
        Key {
            updated_at: Some("2026-12-11T10:00:00Z".into()),
            ..key(number)
        }
    }

    /// Second-author read, 2: a refresh that moves the open pull request's
    /// `updated_at` keeps the version already read on screen while the new
    /// one settles and loads, replaces it when it comes, and keeps it with
    /// a quiet line when the new one is refused.
    #[test]
    fn a_newer_version_keeps_the_one_already_read_until_it_comes() {
        let mut loads = Loads::default();
        assert_eq!(loads.select(Some(key(1)), true, 0), Step::Fetch(key(1)));
        loads.arrived(&key(1), Ok(described("old")), 0);
        let body = |shown: Shown| match shown {
            Shown::Ready(found) => format!("ready {}", found.body),
            Shown::Outdated { found, .. } => format!("outdated {}", found.body),
            Shown::Updating { found, asked } => format!("updating {} {asked}", found.body),
            other => format!("{other:?}"),
        };
        // Settling: the old body, no sentence.
        let Step::Wait { generation, .. } = loads.select(Some(newer(1)), false, 100) else {
            panic!("a resting selection waits")
        };
        assert_eq!(body(loads.shown_at(100)), "ready old");
        assert_eq!(standing_line(&loads.shown_at(100), "GitHub"), None);
        // Loading: still the old body.
        assert_eq!(loads.due(generation, 600), Step::Fetch(newer(1)));
        assert_eq!(body(loads.shown_at(600)), "ready old");
        // Refused: the old body and one quiet line; Try again asks.
        loads.arrived(&newer(1), Err(Failure::Refused), 700);
        assert_eq!(body(loads.shown_at(700)), "outdated old");
        assert_eq!(
            standing_line(&loads.shown_at(700), "GitHub").as_deref(),
            Some(REFRESH_FAILED)
        );
        // Rate limited: the old body stays, the pause does not replace it.
        loads.pause.hit(700, 60_000);
        assert_eq!(body(loads.shown_at(800)), "outdated old");
        assert!(matches!(loads.retry(70_000), Step::Fetch(_)));
        assert_eq!(
            body(loads.shown_at(70_000)),
            "updating old true",
            "Try again says it at once"
        );
        assert_eq!(
            standing_line(&loads.shown_at(70_000), "GitHub").as_deref(),
            Some(UPDATING)
        );
        // Arrived: replaced in place.
        loads.arrived(&newer(1), Ok(described("new")), 70_100);
        assert_eq!(body(loads.shown_at(70_100)), "ready new");
        // Another pull request never shows it.
        assert_eq!(loads.shown_for(&key(2)), Shown::Idle);
        let other_account = Key {
            account: "github.com/other".into(),
            ..newer(1)
        };
        assert_eq!(loads.shown_for(&other_account), Shown::Idle);
    }

    /// Design (kept-description line): a background read of a newer version
    /// says nothing for a fast answer and [`UPDATING`] once it has run a
    /// second, and the front end learns when to draw that; with no version
    /// kept it is the ordinary loading line.
    #[test]
    fn a_slow_background_read_says_it_is_updating_after_a_second() {
        let mut loads = Loads::default();
        loads.select(Some(key(1)), true, 0);
        loads.arrived(&key(1), Ok(described("old")), 0);
        assert_eq!(
            loads.select(Some(newer(1)), true, 10_000),
            Step::Fetch(newer(1))
        );
        assert_eq!(
            loads.updating_at(&newer(1)),
            Some(10_000 + UPDATING_AFTER_MS)
        );
        for now in [10_000, 10_999] {
            assert!(matches!(loads.shown_at(now), Shown::Ready(_)), "{now}");
            assert_eq!(standing_line(&loads.shown_at(now), "GitHub"), None);
        }
        assert!(matches!(loads.shown_at(11_000), Shown::Updating { .. }));
        assert_eq!(
            standing_line(&loads.shown_at(11_000), "GitHub").as_deref(),
            Some(UPDATING)
        );
        loads.arrived(&newer(1), Ok(described("new")), 11_500);
        assert_eq!(loads.updating_at(&newer(1)), None);
        assert!(matches!(loads.shown_at(11_500), Shown::Ready(found) if found.body == "new"));

        // Nothing kept: the ordinary loading line, never "Updating".
        assert_eq!(
            loads.select(Some(key(2)), true, 30_000),
            Step::Fetch(key(2))
        );
        assert_eq!(loads.updating_at(&key(2)), None);
        assert_eq!(loads.shown_at(40_000), Shown::Loading);
    }

    /// Second-author read, 3: an explicit open of a pull request whose
    /// last read failed asks once the budget allows (or a pause ends), as
    /// Try again does.
    #[test]
    fn an_explicit_open_of_a_failed_pull_request_asks_once_the_budget_allows() {
        let mut loads = Loads::default();
        for n in 1..=BURST {
            assert_eq!(loads.select(Some(key(n)), true, 0), Step::Fetch(key(n)));
            loads.arrived(&key(n), Ok(described("x")), 0);
        }
        // #9 failed earlier (its request is not counted here).
        loads.failed.push_back((key(9), Failure::Refused));
        let Step::Wait {
            generation,
            after_ms,
        } = loads.select(Some(key(9)), true, 0)
        else {
            panic!("the budget is spent")
        };
        assert_eq!(loads.due(generation, after_ms), Step::Fetch(key(9)));
        loads.arrived(&key(9), Ok(described("read")), after_ms);
        assert!(matches!(loads.shown(), Shown::Ready(_)));
        // The same through a rate limit's pause.
        let now = after_ms + 1;
        loads.failed.push_back((key(10), Failure::Refused));
        loads.pause.hit(now, 60_000);
        let Step::Wait {
            generation,
            after_ms,
        } = loads.select(Some(key(10)), true, now)
        else {
            panic!("paused")
        };
        assert_eq!(loads.due(generation, now + after_ms), Step::Fetch(key(10)));
        // A resting selection of a failed one still never asks by itself.
        loads.arrived(&key(10), Err(Failure::Refused), now + after_ms);
        let later = now + after_ms + 10 * INTERVAL_MS;
        loads.select(Some(key(1)), false, later);
        assert_eq!(loads.select(Some(key(10)), false, later), Step::Nothing);
    }

    /// Second-author read, 5: a description is parsed once, when it
    /// arrives, and what the parse holds counts against the cache's byte
    /// bound, also for a body of many tiny marks (its nodes outweigh its
    /// text).
    #[test]
    fn the_parse_is_kept_and_counted_against_the_byte_bound() {
        let marks = "*a* ".repeat(MAX_DESCRIPTION_BYTES / 4);
        let found = described(&marks);
        assert!(std::ptr::eq(found.blocks(), found.blocks()), "parsed once");
        assert!(
            found.held_bytes() > 2 * found.body.len(),
            "{} held for a {}-byte body",
            found.held_bytes(),
            found.body.len()
        );
        let mut loads = Loads::default();
        let mut now = 0;
        for n in 0..40 {
            now += INTERVAL_MS * BURST;
            assert_eq!(loads.select(Some(key(n)), true, now), Step::Fetch(key(n)));
            loads.arrived(&key(n), Ok(described(&marks)), now);
        }
        assert!(
            loads.cached_bytes <= MAX_CACHED_BYTES,
            "{}",
            loads.cached_bytes
        );
        assert_eq!(
            loads.cached_bytes,
            loads
                .cache
                .iter()
                .map(|(_, d)| d.held_bytes())
                .sum::<usize>()
        );
    }
}
