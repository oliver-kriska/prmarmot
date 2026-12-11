//! The board search grammar: free words plus `label:`, `author:`, `repo:`,
//! `is:`, `state:` and `ci:`, matched against rows already loaded. Words,
//! labels and `is:` must all match; several authors, repositories, review
//! states or CI states match any one of them — a PR has one of each, and
//! GitHub's search reads authors the same way, which All open relies on when
//! it sends them there.
//!
//! It lives in core, not in a front end, because otherwise the desktop app and
//! the iPad would drift on what `label:"help wanted"` means. Drawing the chips
//! stays in each front end; deciding what they match is here.
//!
//! Nothing in this module reads the clock: `is:stale` takes a [`StaleRule`]
//! carrying `now`, the same rule `pickup` follows, which is what lets the
//! goldens pin the behaviour and lets iOS pass its own clock.

use chrono::{DateTime, Utc};

use crate::attention::Marks;
use crate::board::{effective_review_state, BoardRow, Ci, ReviewState};
use crate::pickup::is_stale;
use crate::provider::{Capabilities, RequestNoun};

/// A `key:value` search term. Each matches one field whole and ignoring
/// case; a new one is added here and in [`Qualifier::matches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qualifier {
    Label,
    Author,
    Repo,
    /// `is:stale`: waited `stale_after_days` or longer for a reviewer;
    /// `is:agent` / `is:human`: whether a coding agent or bot opened the PR;
    /// `is:draft`: a draft; `is:conflict`: GitHub reports a merge conflict
    /// (not a PR whose mergeability GitHub has not worked out yet).
    Is,
    /// `state:approved`, `changes`, `commented`, `waiting` or `none`: the
    /// PR's review state, your own standing verdict included
    /// ([`effective_review_state`]).
    State,
    /// `ci:pass`, `fail`, `running`, `none` or `hidden`: what the CI column
    /// shows for the PR.
    Ci,
}

/// When the table is filtered, and how long a wait makes a PR stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaleRule {
    pub now: DateTime<Utc>,
    pub after_days: u64,
}

impl StaleRule {
    pub fn is_stale(self, row: &BoardRow) -> bool {
        is_stale(row, self.now, self.after_days)
    }
}

impl Qualifier {
    const ALL: [Qualifier; 6] = [
        Qualifier::Label,
        Qualifier::Author,
        Qualifier::Repo,
        Qualifier::Is,
        Qualifier::State,
        Qualifier::Ci,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Qualifier::Label => "label",
            Qualifier::Author => "author",
            Qualifier::Repo => "repo",
            Qualifier::Is => "is",
            Qualifier::State => "state",
            Qualifier::Ci => "ci",
        }
    }

    /// `label:bug`, or `label:"help wanted"` when the value needs quotes.
    fn term(self, value: &str) -> String {
        if value.is_empty() || value.chars().any(char::is_whitespace) {
            format!("{}:\"{value}\"", self.key())
        } else {
            format!("{}:{value}", self.key())
        }
    }

    /// Whether `row`'s field is `value`, whole and ignoring case.
    fn matches(self, row: &BoardRow, value: &str, stale: StaleRule) -> bool {
        match self {
            Qualifier::Label => has_label(row, value),
            Qualifier::Author => row
                .author
                .as_deref()
                .is_some_and(|author| same_text(author, value)),
            Qualifier::Repo => same_text(&row.repo, value),
            Qualifier::Is => {
                (same_text(value, "stale") && stale.is_stale(row))
                    || (same_text(value, "agent") && row.agent)
                    || (same_text(value, "human") && row.capabilities.bot_identity && !row.agent)
                    || (same_text(value, "draft") && row.draft)
                    || (same_text(value, "conflict") && row.conflict && !unchecked_conflict(row))
            }
            Qualifier::State => {
                state_value(value).is_some_and(|state| effective_review_state(row) == state)
            }
            Qualifier::Ci => ci_value(value) == Some(row.ci),
        }
    }
}

/// What a `state:` value names. `changes_requested` is GitHub's spelling of
/// `changes`, and `requested` is the Review column's word for `waiting`; any
/// other value matches no PR, as an unknown label does.
fn state_value(value: &str) -> Option<ReviewState> {
    match value.to_ascii_lowercase().as_str() {
        "approved" => Some(ReviewState::Approved),
        "changes" | "changes_requested" | "changes-requested" => Some(ReviewState::Changes),
        "commented" => Some(ReviewState::Commented),
        "waiting" | "requested" => Some(ReviewState::Waiting),
        "none" => Some(ReviewState::None),
        _ => None,
    }
}

/// What a `ci:` value names: the CI column's words, plus `passing`,
/// `failing` and `pending`, which mean the same. Any other value matches no
/// PR.
fn ci_value(value: &str) -> Option<Ci> {
    match value.to_ascii_lowercase().as_str() {
        "pass" | "passing" => Some(Ci::Pass),
        "fail" | "failing" => Some(Ci::Fail),
        "running" | "pending" => Some(Ci::Running),
        "none" => Some(Ci::None),
        "hidden" => Some(Ci::Hidden),
        _ => None,
    }
}

/// A GitLab row whose mergeability GitLab hasn't worked out yet. Only GitLab
/// row ids can qualify, so without the `providers` feature (the iPad, which
/// holds GitHub rows only) no row is unchecked, which is what every GitHub
/// row already got, and the GitLab id check stays out of that binary.
#[cfg(feature = "providers")]
fn unchecked_conflict(row: &BoardRow) -> bool {
    use crate::gitlab::ConflictStatus;
    ConflictStatus::for_row(row) == Some(ConflictStatus::Unknown)
}

#[cfg(not(feature = "providers"))]
fn unchecked_conflict(_row: &BoardRow) -> bool {
    false
}

/// The sign a row's number is searched with: `!7` on a GitLab row, as
/// GitLab writes a merge request, `#7` elsewhere. A `#7` typed on GitLab
/// stays ordinary text ("Fixes #7" in a title), and a bare `7` matches
/// either way. Without `providers` every row is GitHub's: `#`.
#[cfg(feature = "providers")]
fn request_sign(row: &BoardRow) -> char {
    if crate::gitlab::is_merge_request_id(&row.id) {
        '!'
    } else {
        '#'
    }
}

#[cfg(not(feature = "providers"))]
fn request_sign(_row: &BoardRow) -> char {
    '#'
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// A finished qualifier term: a chip in the search box, or what a click on a
/// label, author, or repository adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterChip {
    pub qualifier: Qualifier,
    pub value: String,
}

impl FilterChip {
    pub fn new(qualifier: Qualifier, value: impl Into<String>) -> Self {
        Self {
            qualifier,
            value: value.into(),
        }
    }

    /// The term as a user would type it.
    pub fn term(&self) -> String {
        self.qualifier.term(&self.value)
    }

    pub fn matches(&self, row: &BoardRow, stale: StaleRule) -> bool {
        self.qualifier.matches(row, &self.value, stale)
    }

    /// The same filter, ignoring case.
    pub fn same_as(&self, other: &FilterChip) -> bool {
        self.qualifier == other.qualifier && same_text(&self.value, &other.value)
    }
}

/// One search term: a free word or a qualifier, with its byte range in the
/// query so a pill can remove exactly the text it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterTerm {
    pub qualifier: Option<Qualifier>,
    /// The word, or the qualifier's value, without quotes.
    pub value: String,
    pub span: std::ops::Range<usize>,
}

/// Split a search at whitespace outside double quotes. Quotes group words
/// (`label:"help wanted"`, `"two words"`) and are dropped from the value; an
/// unclosed quote runs to the end. A term is a qualifier only when its key
/// comes before any quote.
pub fn filter_terms(query: &str) -> Vec<FilterTerm> {
    let mut terms = Vec::new();
    let mut chars = query.char_indices().peekable();
    while let Some(&(start, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let (mut end, mut value, mut quoted) = (start, String::new(), false);
        while let Some(&(ix, ch)) = chars.peek() {
            if ch.is_whitespace() && !quoted {
                break;
            }
            chars.next();
            end = ix + ch.len_utf8();
            if ch == '"' {
                quoted = !quoted;
            } else {
                value.push(ch);
            }
        }
        let text = &query[start..end];
        let qualifier = Qualifier::ALL.into_iter().find(|qualifier| {
            let key = qualifier.key();
            text.as_bytes().get(key.len()) == Some(&b':')
                && text
                    .get(..key.len())
                    .is_some_and(|k| k.eq_ignore_ascii_case(key))
        });
        if let Some(qualifier) = qualifier {
            // The key and colon are ASCII and precede any quote.
            value.drain(..=qualifier.key().len());
        }
        terms.push(FilterTerm {
            qualifier,
            value,
            span: start..end,
        });
    }
    terms
}

/// Whether the PR carries `label`, compared whole and case-insensitively.
pub fn has_label(row: &BoardRow, label: &str) -> bool {
    row.labels.iter().any(|name| same_text(name, label))
}

/// `query` with `chip`'s term appended, unless it has the same one.
pub fn with_filter(query: &str, chip: &FilterChip) -> String {
    if filter_terms(query).iter().any(|term| {
        term.qualifier
            .is_some_and(|q| chip.same_as(&FilterChip::new(q, term.value.as_str())))
    }) {
        return query.to_owned();
    }
    let term = chip.term();
    match query.trim_end() {
        "" => term,
        rest => format!("{rest} {term}"),
    }
}

/// Finished qualifier terms taken out of typed search text, for the search
/// box's chips, and the text left behind. `all` (Enter) takes every one;
/// while typing, only a term just ended by a space, so nothing is taken
/// mid-word or from the middle of the text.
pub fn take_filter_chips(text: &str, all: bool) -> (Vec<FilterChip>, String) {
    let terms = filter_terms(text);
    let finished = |term: &&FilterTerm| term.qualifier.is_some() && !term.value.is_empty();
    let taken: Vec<&FilterTerm> = if all {
        terms.iter().filter(finished).collect()
    } else {
        // An unclosed quote swallows the trailing space into the term.
        terms
            .last()
            .filter(finished)
            .filter(|term| term.span.end < text.len())
            .into_iter()
            .collect()
    };
    if taken.is_empty() {
        return (Vec::new(), text.to_owned());
    }
    let mut rest = text.to_owned();
    // Back to front, so earlier spans still point at the same text.
    for term in taken.iter().rev() {
        let before = rest[..term.span.start].trim_end();
        let after = rest[term.span.end..].trim_start();
        rest = if before.is_empty() || after.is_empty() {
            format!("{before}{after}")
        } else {
            format!("{before} {after}")
        };
    }
    // Typing goes on after the space that finished the term.
    if !all && !rest.is_empty() {
        rest.push(' ');
    }
    let chips = taken
        .iter()
        .filter_map(|term| {
            term.qualifier
                .map(|q| FilterChip::new(q, term.value.as_str()))
        })
        .collect();
    (chips, rest)
}

/// The search grammar's help, as (what it does, what to type) pairs in the
/// order the desktop's shortcut list shows them, on GitHub.
pub const SEARCH_HELP: [(&str, &str); 6] = RequestNoun::Pull.search_help();

impl RequestNoun {
    /// The search grammar's help with this provider's noun: (what it does,
    /// what to type). One list, so the desktop's shortcut list and the iPad
    /// never teach two different grammars.
    pub const fn search_help(self) -> [(&'static str, &'static str); 6] {
        [
            (
                self.choose(
                    "Search one label, author, or repo",
                    "Filter by label, author, or project",
                ),
                "label: author: repo:",
            ),
            (
                self.choose(
                    "Search PRs waiting too long for a reviewer",
                    "Search MRs waiting too long for a reviewer",
                ),
                "is:stale",
            ),
            (
                self.choose(
                    "Search PRs a coding agent or bot opened, or a person",
                    "Search MRs a coding agent or bot opened, or a person",
                ),
                "is:agent is:human",
            ),
            (
                self.choose(
                    "Search PRs by review state, your own review included",
                    "Search MRs by review state, your own review included",
                ),
                "state:approved",
            ),
            (
                self.choose("Search PRs by CI state", "Search MRs by CI state"),
                "ci:fail",
            ),
            (
                self.choose(
                    "Search drafts, or PRs with a merge conflict",
                    "Search drafts, or MRs with a merge conflict",
                ),
                "is:draft is:conflict",
            ),
        ]
    }
}

/// At most this many labels, and this many authors, are sent to GitHub. The
/// search box holds fewer chips than that; the bound keeps the query short
/// whatever a front end allows.
pub const MAX_REMOTE_TERMS: usize = 8;

/// The part of a filter that GitHub's search answers exactly: labels and
/// authors. All open loads a page of a repository that may hold a thousand
/// open PRs, so filtering only the loaded rows would state a confident wrong
/// answer; these go into the search itself, and the count and Load more then
/// cover the whole repository.
///
/// What GitHub does with them (measured 2026-09-21): qualifiers ignore case;
/// several `label:` must all match; several `author:` match any of them; an
/// unknown label or author matches nothing, with no error. An app's PRs carry
/// its bare login (`dependabot`) yet match only `author:app/dependabot`, so each
/// author is sent in both forms. The loaded rows are still filtered locally by
/// every chip, so the result means exactly what the chips say.
///
/// Free words, `repo:`, `is:`, `state:` and `ci:` stay local: GitHub cannot
/// answer them the same way (`is:stale` is PR Marmot's own rule, and GitHub's
/// `review:approved` follows the merge rules, measured 2026-11-25: it left out
/// a PR whose approval stood and that a ruleset still held at REVIEW_REQUIRED).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct RemoteFilter {
    labels: Vec<String>,
    authors: Vec<String>,
}

impl RemoteFilter {
    /// The chips GitHub can answer, lowercased, deduplicated, and sorted, so
    /// the same filter in another order or case is the same search.
    pub fn from_chips(chips: &[FilterChip]) -> Self {
        let mut labels: Vec<String> = chips
            .iter()
            .filter(|chip| chip.qualifier == Qualifier::Label)
            .filter_map(|chip| remote_label(&chip.value))
            .collect();
        let mut authors: Vec<String> = chips
            .iter()
            .filter(|chip| chip.qualifier == Qualifier::Author)
            .filter_map(|chip| remote_author(&chip.value))
            .collect();
        for values in [&mut labels, &mut authors] {
            values.sort();
            values.dedup();
            values.truncate(MAX_REMOTE_TERMS);
        }
        Self { labels, authors }
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty() && self.authors.is_empty()
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    pub fn authors(&self) -> &[String] {
        &self.authors
    }

    /// The qualifiers to append to a search, each with a leading space, or
    /// nothing. Labels are always quoted; authors are logins and never need it.
    pub fn qualifiers(&self) -> String {
        let mut out = String::new();
        for label in &self.labels {
            out.push_str(&format!(" label:\"{label}\""));
        }
        for author in &self.authors {
            out.push_str(&format!(" author:{author} author:app/{author}"));
        }
        out
    }

    /// Whether GitHub answers `chip`, rather than only the loaded rows.
    pub fn sends(&self, chip: &FilterChip) -> bool {
        match chip.qualifier {
            Qualifier::Label => {
                remote_label(&chip.value).is_some_and(|label| self.labels.contains(&label))
            }
            Qualifier::Author => {
                remote_author(&chip.value).is_some_and(|author| self.authors.contains(&author))
            }
            Qualifier::Repo | Qualifier::Is | Qualifier::State | Qualifier::Ci => false,
        }
    }
}

/// A label GitHub can be asked for inside quotes: at most 50 characters (the
/// longest label GitHub allows), no quote or backslash, no control character.
fn remote_label(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.chars().count() <= 50
        && !value
            .chars()
            .any(|c| c == '"' || c == '\\' || c.is_control()))
    .then(|| value.to_lowercase())
}

/// A GitHub login: 1–39 letters, digits, or hyphens, not starting with one.
fn remote_author(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= 39
        && !value.starts_with('-')
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    .then(|| value.to_lowercase())
}

/// The active search terms that filter only the rows already loaded, as the
/// reader typed them: free words, and the chips GitHub does not answer. When
/// a view is truncated these can hide a match that is not loaded yet, and the
/// front end says so.
pub fn local_only_terms(text: &str, chips: &[FilterChip], remote: &RemoteFilter) -> Vec<String> {
    let mut terms: Vec<String> = chips
        .iter()
        .filter(|chip| !chip.value.is_empty() && !remote.sends(chip))
        .map(FilterChip::term)
        .collect();
    terms.extend(filter_terms(text).into_iter().filter_map(|term| {
        let chip = term
            .qualifier
            .map(|q| FilterChip::new(q, term.value.as_str()));
        match chip {
            // `label:` still being typed filters nothing yet.
            _ if term.value.is_empty() => None,
            Some(chip) if remote.sends(&chip) => None,
            Some(chip) => Some(chip.term()),
            None => Some(format!("“{}”", term.value)),
        }
    }));
    terms
}

/// Case-insensitive search across the fields users scan in the board: every
/// free word must appear somewhere, every `label:` and `is:stale` must match
/// its field exactly, and of several `author:` (or `repo:`, `state:`, `ci:`) terms one must
/// match. Filtering is local; it must not trigger GitHub requests on each
/// keystroke.
pub fn matches_filter(row: &BoardRow, query: &str, stale: StaleRule) -> bool {
    Search::query(query).matches(row, stale)
}

/// [`matches_filter`] over the search box as a whole: its chips and the words
/// still typed, read as one search.
pub fn matches_search(row: &BoardRow, text: &str, chips: &[FilterChip], stale: StaleRule) -> bool {
    Search::new(text, chips).matches(row, stale)
}

/// A search read once and matched against many rows, so filtering a long
/// board parses the box once per keystroke rather than once per row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    /// Every term with a value (`label:` alone is still being typed and
    /// filters nothing yet); free words lowercased.
    terms: Vec<(Option<Qualifier>, String)>,
}

impl Search {
    /// The search box: its chips and the words still typed.
    pub fn new(text: &str, chips: &[FilterChip]) -> Self {
        let typed = filter_terms(text);
        Self::from_terms(
            chips
                .iter()
                .map(|chip| (Some(chip.qualifier), chip.value.as_str()))
                .chain(
                    typed
                        .iter()
                        .map(|term| (term.qualifier, term.value.as_str())),
                ),
        )
    }

    /// A query as typed, chips and words together.
    pub fn query(query: &str) -> Self {
        let terms = filter_terms(query);
        Self::from_terms(
            terms
                .iter()
                .map(|term| (term.qualifier, term.value.as_str())),
        )
    }

    fn from_terms<'a>(terms: impl Iterator<Item = (Option<Qualifier>, &'a str)>) -> Self {
        Self {
            terms: terms
                .filter(|(_, value)| !value.is_empty())
                .map(|(qualifier, value)| match qualifier {
                    None => (None, value.to_lowercase()),
                    Some(_) => (qualifier, value.to_owned()),
                })
                .collect(),
        }
    }

    /// True when it filters nothing.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Loaded PRs that cannot satisfy `is:conflict` because GitLab has not
    /// established a verdict. They may also be excluded by another term.
    pub fn excluded_unknown_conflicts(&self, rows: &[BoardRow]) -> usize {
        if self
            .terms
            .iter()
            .any(|(q, v)| *q == Some(Qualifier::Is) && same_text(v, "conflict"))
        {
            rows.iter().filter(|row| unchecked_conflict(row)).count()
        } else {
            0
        }
    }

    /// [`Search::unavailable_terms`] where `agent_patterns` says whether
    /// `agent_authors` names anyone: then `is:agent` is served by those
    /// patterns alone, even where the provider cannot tell a bot.
    pub fn unavailable_terms_for(
        &self,
        capabilities: Capabilities,
        agent_patterns: bool,
    ) -> Vec<&'static str> {
        let mut terms = self.unavailable_terms(capabilities);
        if agent_patterns {
            terms.retain(|term| *term != "is:agent");
        }
        terms
    }

    /// Active predicates whose facts the provider cannot supply. Separate
    /// detail requests still supply submitted reviews and CI on Pushin.
    pub fn unavailable_terms(&self, capabilities: Capabilities) -> Vec<&'static str> {
        let mut terms = Vec::new();
        for (qualifier, value) in &self.terms {
            let term = match qualifier {
                Some(Qualifier::Is) => match value.to_ascii_lowercase().as_str() {
                    "conflict" if !capabilities.mergeability => "is:conflict",
                    "stale" if !capabilities.review_request_times => "is:stale",
                    "agent" if !capabilities.bot_identity => "is:agent",
                    "human" if !capabilities.bot_identity => "is:human",
                    _ => continue,
                },
                Some(Qualifier::State) if !capabilities.reviewer_requests => {
                    match value.to_ascii_lowercase().as_str() {
                        "waiting" => "state:waiting",
                        "requested" => "state:requested",
                        _ => continue,
                    }
                }
                _ => continue,
            };
            if !terms.contains(&term) {
                terms.push(term);
            }
        }
        terms
    }

    /// Case-insensitive search across the fields users scan in the board:
    /// every free word must appear somewhere, every `label:` and `is:stale`
    /// must match its field exactly, and of several `author:` (or `repo:`, `state:`, `ci:`)
    /// terms one must match.
    pub fn matches(&self, row: &BoardRow, stale: StaleRule) -> bool {
        if self.terms.is_empty() {
            return true;
        }
        let any_of = |qualifier: Qualifier| {
            let mut values = self
                .terms
                .iter()
                .filter(|(q, _)| *q == Some(qualifier))
                .peekable();
            values.peek().is_none() || values.any(|(_, value)| qualifier.matches(row, value, stale))
        };
        if [
            Qualifier::Author,
            Qualifier::Repo,
            Qualifier::State,
            Qualifier::Ci,
        ]
        .into_iter()
        .any(|qualifier| !any_of(qualifier))
        {
            return false;
        }
        // Built only when a free word needs it.
        let mut text: Option<String> = None;
        self.terms.iter().all(|(qualifier, value)| match qualifier {
            None => text
                .get_or_insert_with(|| {
                    format!(
                        "{}{} {} {} {} {} {} {}",
                        request_sign(row),
                        row.number,
                        row.repo,
                        row.title,
                        row.author.as_deref().unwrap_or_default(),
                        row.labels.join(" "),
                        row.issue.as_deref().unwrap_or_default(),
                        row.note
                    )
                    .to_lowercase()
                })
                .contains(value.as_str()),
            Some(Qualifier::Author | Qualifier::Repo | Qualifier::State | Qualifier::Ci) => true,
            Some(qualifier) => qualifier.matches(row, value, stale),
        })
    }
}

/// What the person narrowed the board to: the search box and the quick
/// filters.
#[derive(Debug, Clone, Copy)]
pub struct BoardQuery<'a> {
    pub search: &'a Search,
    pub stale: StaleRule,
    /// Changed since you looked, only.
    pub changed_only: bool,
    /// The rows the header counts as "need you", only.
    pub needs_you_only: bool,
}

/// The quick filters' numbers, each over every loaded row whatever the
/// search: a pill's number is what its filter would show on its own, and
/// Needs you's is the header's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuickCounts {
    pub changed: usize,
    pub snoozed: usize,
    pub stale: usize,
    /// Rows opened by a coding agent or bot (`is:agent`).
    pub agent: usize,
    /// Rows whose review state is approved (`state:approved`), your own
    /// standing approval included.
    pub approved: usize,
    /// Watched or snoozed.
    pub followed: usize,
    /// The header's "need you": [`crate::status::need_you_count`].
    pub needs_you: usize,
}

/// The rows the board shows, in their loaded order, and the quick filters'
/// counts. Pure, so the rules a front end draws its table and pills from are
/// tested here rather than through a window.
pub fn query_board<'r>(
    rows: &'r [BoardRow],
    query: &BoardQuery<'_>,
    marks: &Marks<'_>,
) -> (Vec<&'r BoardRow>, QuickCounts) {
    let mut counts = QuickCounts {
        needs_you: crate::status::need_you_count(rows, |row| marks.is_snoozed(&row.id)),
        ..QuickCounts::default()
    };
    for row in rows {
        counts.changed += usize::from(marks.is_changed(&row.id));
        counts.snoozed += usize::from(marks.is_snoozed(&row.id));
        counts.stale += usize::from(query.stale.is_stale(row));
        counts.agent += usize::from(row.agent);
        counts.approved += usize::from(effective_review_state(row) == ReviewState::Approved);
        counts.followed += usize::from(marks.is_followed(&row.id));
    }
    let shown = rows
        .iter()
        .filter(|row| query.search.matches(row, query.stale))
        .filter(|row| !query.changed_only || marks.is_changed(&row.id))
        .filter(|row| {
            !query.needs_you_only
                || (crate::status::row_needs_you(row) && !marks.is_snoozed(&row.id))
        })
        .collect();
    (shown, counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_authors_serve_is_agent_where_the_provider_cannot_tell_a_bot() {
        let both = Search::new("is:agent is:human", &[]);
        let pushin = Capabilities::PUSHIN;
        assert_eq!(
            both.unavailable_terms_for(pushin, false),
            ["is:agent", "is:human"]
        );
        // Patterns name agents; nobody is a confirmed person.
        assert_eq!(both.unavailable_terms_for(pushin, true), ["is:human"]);
        for patterns in [false, true] {
            assert!(both
                .unavailable_terms_for(Capabilities::GITHUB, patterns)
                .is_empty());
        }
        assert_eq!(
            both.unavailable_terms_for(pushin, false),
            both.unavailable_terms(pushin)
        );
    }

    #[test]
    fn search_help_is_the_desktop_shortcut_list() {
        assert_eq!(
            SEARCH_HELP,
            [
                ("Search one label, author, or repo", "label: author: repo:"),
                ("Search PRs waiting too long for a reviewer", "is:stale"),
                (
                    "Search PRs a coding agent or bot opened, or a person",
                    "is:agent is:human"
                ),
                (
                    "Search PRs by review state, your own review included",
                    "state:approved"
                ),
                ("Search PRs by CI state", "ci:fail"),
                (
                    "Search drafts, or PRs with a merge conflict",
                    "is:draft is:conflict"
                ),
            ]
        );
        for ((pull, pull_syntax), (merge, merge_syntax)) in SEARCH_HELP
            .iter()
            .zip(RequestNoun::Merge.search_help().iter())
        {
            assert_eq!(pull_syntax, merge_syntax);
            // GitLab's first line names a project; the syntax stays `repo:`.
            // Without `providers` (the iPad) GitLab's help is the shared one.
            let expected = if !cfg!(feature = "providers") {
                (*pull).to_owned()
            } else {
                match *pull {
                    "Search one label, author, or repo" => {
                        "Filter by label, author, or project".into()
                    }
                    pull => pull.replace("PRs", "MRs"),
                }
            };
            assert_eq!(expected, *merge);
        }
        // Every syntax line is grammar this module reads.
        for (_, syntax) in SEARCH_HELP {
            for term in syntax.split_whitespace() {
                assert!(term.contains(':'), "{term}");
            }
        }
    }
    use crate::board::{Category, Ci, ReviewState, ReviewSummary, ReviewVerdict};

    /// A minimal row; every test sets the fields it cares about.
    fn row(number: u64, category: Category) -> BoardRow {
        BoardRow {
            id: format!("PR_{number}"),
            repo: "acme/widgets".into(),
            number,
            url: format!("https://github.com/acme/widgets/pull/{number}"),
            title: format!("Change number {number}"),
            author: Some("alice".into()),
            draft: category == Category::Draft,
            category,
            ci: Ci::Pass,
            review_state: ReviewState::Waiting,
            created_at: "2026-09-01T10:00:00Z".into(),
            note: "waiting on bob".into(),
            ..Default::default()
        }
    }

    /// A fixed "now" so `is:stale` is deterministic.
    fn rule() -> StaleRule {
        StaleRule {
            now: DateTime::parse_from_rfc3339("2026-09-15T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            after_days: 3,
        }
    }

    fn filtered(row: &BoardRow, query: &str) -> bool {
        matches_filter(row, query, rule())
    }

    #[test]
    fn filter_matches_all_words_across_loaded_fields() {
        let mut r = row(42, Category::Action);
        r.title = "Improve mobile settings".into();
        r.author = Some("Alice".into());
        r.labels = vec!["mobile-dev".into()];
        r.issue = Some("APP-123".into());
        assert!(filtered(&r, "  ALICE mobile-dev app-123 #42 "));
        assert!(filtered(&r, ""));
        assert!(!filtered(&r, "alice desktop"));
    }

    #[test]
    fn label_terms_match_whole_label_names() {
        let mut r = row(42, Category::Action);
        r.title = "Fix login".into();
        r.labels = vec!["bugfix".into(), "Help Wanted".into()];
        // Free words still match inside labels; `label:` only whole names.
        assert!(filtered(&r, "bug"));
        assert!(!filtered(&r, "label:bug"));
        assert!(filtered(&r, "label:BUGFIX"));
        assert!(filtered(&r, "LABEL:bugfix"));
        assert!(!filtered(&r, "label:help"));
        assert!(filtered(&r, "label:\"help wanted\""));
        assert!(
            filtered(&r, "label:\"help wanted"),
            "an unclosed quote runs to the end"
        );
        // Several qualifiers must all hold, alongside free words.
        assert!(filtered(&r, "login label:bugfix label:\"Help Wanted\""));
        assert!(!filtered(&r, "login label:bugfix label:docs"));
        assert!(!filtered(&r, "logout label:bugfix"));
        // A quoted free phrase, and a key that is not a qualifier.
        assert!(filtered(&r, "\"fix login\""));
        assert!(!filtered(&r, "\"login fix\""));
        assert!(!filtered(&r, "\"label:bugfix\""));
        assert!(!filtered(&r, "reviewer:alice"));
        // `label:` alone is still being typed.
        assert!(filtered(&r, "label:"));
        assert!(filtered(&r, "login label:"));
        r.labels.clear();
        assert!(!filtered(&r, "label:bugfix"));
    }

    #[test]
    fn filter_terms_keep_spans_and_values() {
        let query = "  fix label:\"help wanted\" é Label:bug";
        let terms = filter_terms(query);
        let values: Vec<_> = terms
            .iter()
            .map(|term| {
                (
                    term.qualifier,
                    term.value.as_str(),
                    &query[term.span.clone()],
                )
            })
            .collect();
        assert_eq!(
            values,
            [
                (None, "fix", "fix"),
                (
                    Some(Qualifier::Label),
                    "help wanted",
                    "label:\"help wanted\""
                ),
                (None, "é", "é"),
                (Some(Qualifier::Label), "bug", "Label:bug"),
            ]
        );
    }

    #[test]
    fn author_and_repo_terms_match_whole_values() {
        let mut r = row(7, Category::Await);
        r.title = "Fix login".into();
        r.author = Some("Alice".into());
        r.labels = vec!["alice".into()];
        assert!(filtered(&r, "author:alice"));
        assert!(filtered(&r, "AUTHOR:\"ALICE\""));
        assert!(!filtered(&r, "author:ali"));
        assert!(filtered(&r, "repo:ACME/Widgets"));
        assert!(!filtered(&r, "repo:widgets"));
        assert!(filtered(&r, "login author:alice repo:acme/widgets"));
        assert!(!filtered(&r, "author:alice repo:acme/gadgets"));
        // Each key checks its own field only.
        assert!(filtered(&r, "label:alice"));
        r.labels.clear();
        assert!(!filtered(&r, "label:alice"));
        assert!(filtered(&r, "author:"), "still being typed");
        r.author = None;
        assert!(!filtered(&r, "author:alice"));
    }

    #[test]
    fn filter_terms_render_once_and_quote_when_needed() {
        let label = |value: &str| FilterChip::new(Qualifier::Label, value);
        let author = |value: &str| FilterChip::new(Qualifier::Author, value);
        assert_eq!(with_filter("", &label("bug")), "label:bug");
        assert_eq!(with_filter("login  ", &label("bug")), "login label:bug");
        assert_eq!(
            with_filter("login label:Bug", &label("bug")),
            "login label:Bug"
        );
        assert_eq!(
            with_filter("login", &label("help wanted")),
            "login label:\"help wanted\""
        );
        // The same value under another key is another filter.
        assert_eq!(
            with_filter("label:alice", &author("alice")),
            "label:alice author:alice"
        );
        assert_eq!(
            with_filter("AUTHOR:Alice", &author("alice")),
            "AUTHOR:Alice"
        );
        assert_eq!(
            FilterChip::new(Qualifier::Repo, "acme/widgets").term(),
            "repo:acme/widgets"
        );
        assert!(author("Alice").same_as(&author("alice")));
        assert!(!author("alice").same_as(&label("alice")));
        let mut r = row(1, Category::Await);
        r.labels = vec!["Help Wanted".into()];
        assert!(has_label(&r, "help wanted"));
        assert!(!has_label(&r, "help"));
    }

    #[test]
    fn typed_filter_terms_become_chips_once_finished() {
        let label = |value: &str| FilterChip::new(Qualifier::Label, value);
        // Still typing: nothing is taken.
        for text in [
            "label",
            "label:",
            "label:bu",
            "fix label:bug",
            "label:\"help ",
        ] {
            assert_eq!(
                take_filter_chips(text, false),
                (vec![], text.to_owned()),
                "{text}"
            );
        }
        // A space finishes the last term; the rest keeps its trailing space.
        assert_eq!(
            take_filter_chips("fix label:bug ", false),
            (vec![label("bug")], "fix ".to_owned())
        );
        assert_eq!(
            take_filter_chips("label:\"help wanted\" ", false),
            (vec![label("help wanted")], String::new())
        );
        assert_eq!(
            take_filter_chips("label:area:gpui ", false),
            (vec![label("area:gpui")], String::new())
        );
        // Only the last term, never one in the middle of the text.
        assert_eq!(
            take_filter_chips("label:docs fix ", false),
            (vec![], "label:docs fix ".to_owned())
        );
        // Enter takes them all, an unclosed quote included.
        assert_eq!(
            take_filter_chips("label:docs fix label: LABEL:\"help wanted", true),
            (
                vec![label("docs"), label("help wanted")],
                "fix label:".to_owned()
            )
        );
        // Every key becomes a chip the same way.
        assert_eq!(
            take_filter_chips("fix author:alice ", false),
            (
                vec![FilterChip::new(Qualifier::Author, "alice")],
                "fix ".to_owned()
            )
        );
        assert_eq!(
            take_filter_chips("repo:acme/widgets author:\"bob\" fix", true),
            (
                vec![
                    FilterChip::new(Qualifier::Repo, "acme/widgets"),
                    FilterChip::new(Qualifier::Author, "bob"),
                ],
                "fix".to_owned()
            )
        );
        assert_eq!(take_filter_chips("fix", true), (vec![], "fix".to_owned()));
    }

    #[test]
    fn is_stale_keeps_prs_that_waited_the_configured_days() {
        let mut r = row(8, Category::Todo);
        r.title = "Fix login".into();
        assert!(!filtered(&r, "is:stale"), "not waiting");
        r.waiting_since = Some("2026-09-12T12:00:01Z".into());
        assert!(!filtered(&r, "is:stale"));
        r.waiting_since = Some("2026-09-12T12:00:00Z".into());
        assert!(filtered(&r, "IS:Stale login"));
        assert!(!filtered(&r, "is:fresh"));
        assert!(filtered(&r, "is:"), "still being typed");
        let week = StaleRule {
            after_days: 7,
            ..rule()
        };
        assert!(!matches_filter(&r, "is:stale", week));
        let chip = FilterChip::new(Qualifier::Is, "stale");
        assert_eq!(chip.term(), "is:stale");
        assert!(chip.matches(&r, rule()) && !chip.matches(&r, week));
        assert_eq!(
            take_filter_chips("is:stale ", false),
            (vec![chip], String::new())
        );
    }

    fn review(login: &str, state: ReviewVerdict) -> ReviewSummary {
        ReviewSummary {
            login: Some(login.into()),
            state,
            submitted_at: Some("2026-09-10T10:00:00Z".into()),
            bot: false,
        }
    }

    #[test]
    fn state_terms_match_one_review_state_per_pr_with_your_own_verdict_counted() {
        // A review-queue row: `review_state` stays `None` there, so the
        // filter reads the reviews themselves.
        let mut r = row(11, Category::Todo);
        r.review_state = ReviewState::None;
        r.requested = vec!["oliver".into()];
        assert!(filtered(&r, "state:waiting"));
        assert!(filtered(&r, "state:requested"), "the column's word");
        assert!(!filtered(&r, "state:none"));

        r.reviews = vec![review("bob", ReviewVerdict::Approved)];
        assert!(filtered(&r, "STATE:Approved"));
        assert!(!filtered(&r, "state:waiting"), "one state per PR");

        // A change request outweighs approvals, the viewer's included.
        r.my_review = Some(ReviewVerdict::ChangesRequested);
        assert!(filtered(&r, "state:changes"));
        assert!(filtered(&r, "state:changes_requested"), "GitHub's spelling");
        assert!(!filtered(&r, "state:approved"));

        // Nobody else reviewed and nobody is asked: your approval makes it
        // approved, and it is no longer none or waiting.
        r.reviews.clear();
        r.requested.clear();
        r.my_review = Some(ReviewVerdict::Approved);
        assert!(filtered(&r, "state:approved"));
        assert!(!filtered(&r, "state:none"));
        assert!(!filtered(&r, "state:waiting"));
        assert_eq!(r.review_state, ReviewState::None, "the column is unchanged");

        // Your comment alone changes nothing.
        r.my_review = Some(ReviewVerdict::Commented);
        assert!(filtered(&r, "state:none"));
        r.reviews = vec![review("carol", ReviewVerdict::Commented)];
        assert!(filtered(&r, "state:commented"));
        // A bot's comment is not a reviewer's response.
        r.reviews[0].bot = true;
        assert!(filtered(&r, "state:none"));

        // Several state: terms match any one; an unknown value matches none.
        assert!(filtered(&r, "state:approved state:none"));
        assert!(!filtered(&r, "state:approved state:changes"));
        assert!(!filtered(&r, "state:lgtm"));
        assert!(filtered(&r, "state:none change number"));

        let chip = FilterChip::new(Qualifier::State, "approved");
        assert_eq!(chip.term(), "state:approved");
        let (chips, rest) = take_filter_chips("state:approved ", false);
        assert_eq!((chips, rest.as_str()), (vec![chip.clone()], ""));
        let remote = RemoteFilter::from_chips(std::slice::from_ref(&chip));
        assert!(remote.is_empty() && !remote.sends(&chip), "checked locally");
        assert_eq!(local_only_terms("", &[chip], &remote), ["state:approved"]);
    }

    #[test]
    fn review_is_not_a_second_name_for_state() {
        let terms = filter_terms("review:approved");
        assert_eq!(terms[0].qualifier, None, "a free word, not a qualifier");
    }

    #[test]
    fn ci_terms_match_the_ci_column_one_value_per_pr() {
        let mut r = row(12, Category::Action);
        for (ci, value) in [
            (Ci::Pass, "pass"),
            (Ci::Fail, "fail"),
            (Ci::Running, "running"),
            (Ci::None, "none"),
            (Ci::Hidden, "hidden"),
        ] {
            r.ci = ci;
            assert_eq!(ci.as_str(), value, "the column's word");
            let matching: Vec<&str> = ["pass", "fail", "running", "none", "hidden"]
                .into_iter()
                .filter(|other| filtered(&r, &format!("ci:{other}")))
                .collect();
            assert_eq!(matching, [value], "exactly one value matches");
        }
        r.ci = Ci::Fail;
        assert!(filtered(&r, "CI:Failing"));
        assert!(filtered(&r, "ci:pass ci:fail"), "several ci: match any one");
        assert!(!filtered(&r, "ci:green"));
        r.ci = Ci::Running;
        assert!(filtered(&r, "ci:pending"));
        r.ci = Ci::Pass;
        assert!(filtered(&r, "ci:passing"));
        // ci: and state: are separate qualifiers, so both must hold.
        r.my_review = Some(ReviewVerdict::Approved);
        assert!(filtered(&r, "state:approved ci:pass"));
        assert!(!filtered(&r, "state:approved ci:fail"));

        let chip = FilterChip::new(Qualifier::Ci, "fail");
        assert_eq!(chip.term(), "ci:fail");
        let remote = RemoteFilter::from_chips(std::slice::from_ref(&chip));
        assert!(!remote.sends(&chip), "checked locally");
        assert_eq!(local_only_terms("", &[chip], &remote), ["ci:fail"]);
    }

    /// On GitLab the row's number is searched as `!7`; `#7` is not the
    /// merge request, only text that says it ("Fixes #7"); a bare `7`
    /// matches as before. GitHub and Pushin rows keep `#7`.
    #[test]
    fn a_gitlab_rows_number_is_searched_with_its_sign() {
        let mut r = row(7, Category::Action);
        r.title = "Group the board".into();
        assert!(filtered(&r, "#7") && filtered(&r, "7") && !filtered(&r, "!7"));
        r.id = "pushin:acme/widgets#7".into();
        assert!(filtered(&r, "#7") && !filtered(&r, "!7"));

        // GitLab rows exist only with `providers`; the iPad's core has none.
        #[cfg(feature = "providers")]
        {
            r.id = "gid://gitlab/MergeRequest/700".into();
            assert!(filtered(&r, "!7"));
            assert!(filtered(&r, "7"));
            assert!(!filtered(&r, "#7"));
            assert!(!filtered(&r, "!8"));
            r.title = "Fixes #7".into();
            assert!(filtered(&r, "#7"), "literal text still matches");
        }
    }

    #[test]
    fn is_draft_and_is_conflict_follow_the_board() {
        let mut r = row(13, Category::Action);
        assert!(!filtered(&r, "is:draft") && !filtered(&r, "is:conflict"));
        r.draft = true;
        assert!(filtered(&r, "is:draft"));
        r.conflict = true;
        assert!(filtered(&r, "is:draft is:conflict"), "is: terms all hold");
        r.draft = false;
        assert!(!filtered(&r, "is:draft is:conflict"));
        // GitHub not having worked mergeability out yet is not a conflict.
        r.conflict = false;
        r.mergeable_unknown = true;
        assert!(!filtered(&r, "is:conflict"));
        // A prior snapshot can carry a conflict over during a recheck. Keep
        // GitHub's established behavior; GitLab filters on the current fetch.
        r.conflict = true;
        assert!(filtered(&r, "is:conflict"));
        // GitLab rows exist only with `providers`; the iPad's core has none.
        #[cfg(feature = "providers")]
        {
            r.id = "gid://gitlab/MergeRequest/13".into();
            assert!(!filtered(&r, "is:conflict"));
        }
    }

    #[test]
    fn is_agent_and_is_human_split_the_rows_by_who_opened_them() {
        let mut r = row(9, Category::Todo);
        r.title = "Bump deps".into();
        assert!(!filtered(&r, "is:agent"));
        assert!(filtered(&r, "is:human deps"));
        r.agent = true;
        assert!(filtered(&r, "IS:Agent"));
        assert!(!filtered(&r, "is:human"));
        assert!(!filtered(&r, "is:agent is:human"), "both can't hold");
        let chip = FilterChip::new(Qualifier::Is, "agent");
        assert_eq!(chip.term(), "is:agent");
        assert!(chip.matches(&r, rule()));
        assert!(!RemoteFilter::from_chips(&[chip]).sends(&FilterChip::new(Qualifier::Is, "agent")));
    }

    #[test]
    fn all_open_sends_labels_quoted_and_authors_as_user_or_app() {
        let chips = [
            FilterChip::new(Qualifier::Label, "Help Wanted"),
            FilterChip::new(Qualifier::Label, "help wanted"),
            FilterChip::new(Qualifier::Author, "Dependabot"),
            FilterChip::new(Qualifier::Label, r#"has "quotes""#),
            FilterChip::new(Qualifier::Author, "not a login"),
            FilterChip::new(Qualifier::Repo, "acme/widgets"),
            FilterChip::new(Qualifier::Is, "stale"),
        ];
        let remote = RemoteFilter::from_chips(&chips);
        // A bot's login is `dependabot`, and GitHub finds its PRs only as
        // `app/dependabot`, so each author goes both ways.
        assert_eq!(
            remote.qualifiers(),
            r#" label:"help wanted" author:dependabot author:app/dependabot"#
        );
        assert_eq!(
            remote,
            RemoteFilter::from_chips(&[chips[2].clone(), chips[1].clone()]),
            "the same filter in another order or case is the same search"
        );
        assert_eq!(
            local_only_terms("login fix", &chips, &remote),
            [
                r#"label:"has "quotes"""#,
                r#"author:"not a login""#,
                "repo:acme/widgets",
                "is:stale",
                "“login”",
                "“fix”",
            ]
        );
        assert!(RemoteFilter::from_chips(&chips[5..]).is_empty());
    }

    #[test]
    fn all_open_sends_a_bounded_number_of_labels_and_says_which_stayed_local() {
        let chips: Vec<FilterChip> = (0..MAX_REMOTE_TERMS + 2)
            .map(|n| FilterChip::new(Qualifier::Label, format!("area-{n:02}")))
            .collect();
        let remote = RemoteFilter::from_chips(&chips);
        assert_eq!(
            remote.qualifiers().matches("label:").count(),
            MAX_REMOTE_TERMS
        );
        assert_eq!(
            local_only_terms("", &chips, &remote),
            [r#"label:area-08"#, r#"label:area-09"#]
        );
    }

    /// The board shows what the search and the quick filters let through;
    /// each pill counts every loaded row whatever the search, and Needs you's
    /// number leaves out snoozed rows, as the header's does.
    #[test]
    fn query_board_filters_and_counts_every_loaded_row() {
        let mut mine = row(1, Category::Action);
        mine.blockers = vec![crate::board::Blocker::CiFailing];
        mine.title = "Fix login".into();
        let mut asked = row(2, Category::Todo);
        asked.agent = true;
        asked.my_review = Some(ReviewVerdict::Approved);
        let mut snoozed = row(3, Category::Todo);
        snoozed.title = "Fix logout".into();
        let waiting = row(4, Category::Await);
        let rows = [mine, asked, snoozed, waiting];
        let marks = Marks {
            changed: ["PR_1", "PR_4"].into_iter().collect(),
            watched: ["PR_2"].into_iter().collect(),
            snoozed: ["PR_3"].into_iter().collect(),
        };
        let numbers = |shown: Vec<&BoardRow>| shown.iter().map(|r| r.number).collect::<Vec<_>>();
        let everything = Search::default();
        let all = BoardQuery {
            search: &everything,
            stale: rule(),
            changed_only: false,
            needs_you_only: false,
        };
        let (shown, counts) = query_board(&rows, &all, &marks);
        assert_eq!(numbers(shown), [1, 2, 3, 4]);
        assert_eq!(
            counts,
            QuickCounts {
                changed: 2,
                snoozed: 1,
                stale: 0,
                agent: 1,
                approved: 1,
                followed: 2,
                needs_you: 2,
            }
        );

        let fix = Search::query("fix");
        let (shown, searched) = query_board(
            &rows,
            &BoardQuery {
                search: &fix,
                ..all
            },
            &marks,
        );
        assert_eq!(numbers(shown), [1, 3]);
        assert_eq!(searched, counts, "the pills count every loaded row");

        let changed = BoardQuery {
            changed_only: true,
            ..all
        };
        assert_eq!(numbers(query_board(&rows, &changed, &marks).0), [1, 4]);
        let needs_you = BoardQuery {
            needs_you_only: true,
            ..all
        };
        assert_eq!(numbers(query_board(&rows, &needs_you, &marks).0), [1, 2]);
    }
}
