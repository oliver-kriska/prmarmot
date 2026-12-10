//! The pure half of the boundary: everything that is a function of rows.
//!
//! These are the parts the iPad must not reimplement in Swift. Section order,
//! what `label:"help wanted"` means, how long a PR has been waiting, what goes
//! on the pasteboard — each one already has a golden test in `prmarmot-core`,
//! and a second implementation would drift from it within a release.

use std::collections::HashSet;

use prmarmot_core::cells as core_cells;
use prmarmot_core::detail as core_detail;
use prmarmot_core::layout as core_layout;
use prmarmot_core::pickup;
use prmarmot_core::search as core_search;
use prmarmot_core::share as core_share;
use prmarmot_core::size as core_size;
use prmarmot_core::stack_order as core_stack_order;
use prmarmot_core::status as core_status;

use crate::error::FfiError;
use crate::types::{
    instant, into_rows, BoardItem, ChangeSize, Ci, CiCell, FilterChip, FilterQualifier, Mode,
    NotePresentation, PullRequest, RateLimit, ReviewCell, ReviewState, SectionKind, ShareFormat,
    SharePayload, SizeBand, Sort, StackOrder, StackRef, Tone,
};

/// Lay out a board: section headers in their fixed order, stack sub-groups,
/// the Approved split, and the trailing Snoozed group.
///
/// Rows are referenced by their index in `rows`, so the caller keeps whatever
/// it already had (a `SwiftUI` identity, a cell, a selection) instead of
/// receiving copies back. `snoozed` is the PR ids to move into the Snoozed
/// group, and `show_snoozed` shows those rows rather than only counting them.
#[uniffi::export]
pub fn layout(
    rows: Vec<PullRequest>,
    mode: Mode,
    all_repos: bool,
    snoozed: Vec<String>,
    show_snoozed: bool,
    sort: Sort,
) -> Vec<BoardItem> {
    let rows = into_rows(rows);
    let snoozed: HashSet<String> = snoozed.into_iter().collect();
    core_layout::layout(
        &rows,
        mode.into(),
        all_repos,
        &snoozed,
        show_snoozed,
        sort.into(),
    )
    .into_iter()
    .map(BoardItem::from)
    .collect()
}

/// [`layout`] with the sections in a person's order: `section_order` holds
/// the JSON section keys (`"available"`, `"await"` …), as the desktop's
/// `section_order` in config.toml does. Sections it leaves out follow in their
/// default order, and a key it cannot use is skipped (see
/// [`parse_section_order`] for what was skipped).
#[uniffi::export]
pub fn layout_ordered(
    rows: Vec<PullRequest>,
    mode: Mode,
    all_repos: bool,
    snoozed: Vec<String>,
    show_snoozed: bool,
    sort: Sort,
    section_order: Vec<String>,
) -> Vec<BoardItem> {
    let rows = into_rows(rows);
    let snoozed: HashSet<String> = snoozed.into_iter().collect();
    core_layout::layout_ordered(
        &rows,
        mode.into(),
        all_repos,
        &snoozed,
        show_snoozed,
        sort.into(),
        &core_layout::SectionOrder::from_keys(&section_order).0,
    )
    .into_iter()
    .map(BoardItem::from)
    .collect()
}

/// [`layout_ordered`] where each section in `collapsed` keeps its header and
/// members but shows no rows: a person's collapsed sections, Snoozed among
/// them when it is collapsed. A section not in `collapsed` shows its rows,
/// Snoozed too. Stack sub-headers never collapse.
#[uniffi::export]
pub fn layout_collapsible(
    rows: Vec<PullRequest>,
    mode: Mode,
    all_repos: bool,
    snoozed: Vec<String>,
    collapsed: Vec<SectionKind>,
    sort: Sort,
    section_order: Vec<String>,
) -> Vec<BoardItem> {
    let rows = into_rows(rows);
    let snoozed: HashSet<String> = snoozed.into_iter().collect();
    let collapsed: Vec<core_layout::SectionKind> = collapsed.into_iter().map(Into::into).collect();
    core_layout::layout_collapsible(
        &rows,
        mode.into(),
        all_repos,
        &snoozed,
        &collapsed,
        sort.into(),
        &core_layout::SectionOrder::from_keys(&section_order).0,
    )
    .into_iter()
    .map(BoardItem::from)
    .collect()
}

/// What a collapsed section holds, in at most two facts ("2 failing CI ·
/// 1 merge conflict", "longest wait 4d · 3 small"), for its header. `rows`
/// are the section's members; `None` when none of its facts apply.
#[uniffi::export]
pub fn section_summary(
    mode: Mode,
    kind: SectionKind,
    rows: Vec<PullRequest>,
    now_epoch: i64,
) -> Result<Option<String>, FfiError> {
    let rows = into_rows(rows);
    Ok(core_layout::section_summary(
        mode.into(),
        kind.into(),
        &rows,
        instant(now_epoch)?,
    ))
}

/// A section order as stored keys: every section, each once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SectionOrderChoice {
    /// Every orderable section's key, first to last: what to store.
    pub keys: Vec<String>,
    /// What of the input was skipped, one sentence each.
    pub ignored: Vec<String>,
}

/// Read a stored or typed section order: the sections it names first, then
/// the rest in their default order, and what it could not use.
#[uniffi::export]
pub fn parse_section_order(keys: Vec<String>) -> SectionOrderChoice {
    let (order, ignored) = core_layout::SectionOrder::from_keys(&keys);
    SectionOrderChoice {
        keys: order.keys().into_iter().map(str::to_owned).collect(),
        ignored,
    }
}

/// The default section order, as keys: Settings' "Reset to default".
#[uniffi::export]
pub fn default_section_order() -> Vec<String> {
    core_layout::SectionOrder::default()
        .keys()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// `key` one place earlier or later in `keys`, a Settings list's up and down
/// buttons; at either end nothing moves. Returns the whole order, normalized.
#[uniffi::export]
pub fn move_section(keys: Vec<String>, key: String, earlier: bool) -> Vec<String> {
    let order = core_layout::SectionOrder::from_keys(&keys).0;
    let moved = match core_layout::ORDERABLE_SECTIONS
        .iter()
        .find(|kind| kind.key().eq_ignore_ascii_case(key.trim()))
    {
        Some(kind) => order.moved(*kind, earlier),
        None => order,
    };
    moved.keys().into_iter().map(str::to_owned).collect()
}

/// One line of a Settings section-order list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SectionOrderEntry {
    pub key: String,
    pub kind: SectionKind,
    /// "Awaiting review": the same in every view.
    pub name: String,
    /// Where it shows, e.g. "My PRs, Involving me, All open".
    pub views: String,
}

/// The rows of a Settings section-order list for `keys`, first to last, with
/// the words the desktop's list uses.
#[uniffi::export]
pub fn section_order_entries(keys: Vec<String>) -> Vec<SectionOrderEntry> {
    core_layout::SectionOrder::from_keys(&keys)
        .0
        .kinds()
        .iter()
        .map(|kind| SectionOrderEntry {
            key: kind.key().to_owned(),
            kind: (*kind).into(),
            name: core_layout::section_name(*kind).to_owned(),
            views: core_layout::section_views(*kind).to_owned(),
        })
        .collect()
}

/// The indices of the rows that match a search query, in the order given.
///
/// The grammar is the desktop search box's: bare words match the number,
/// repository, title, author, labels, linked issue and Note; `label:NAME`,
/// `author:LOGIN`, `repo:OWNER/NAME`, `is:stale`, `is:agent`, `is:human`,
/// `is:draft`, `is:conflict`, `state:STATE` and `ci:STATE` match a whole
/// field; values with spaces are quoted; every term must match, except that
/// one of several `author:`, `repo:`, `state:` or `ci:` terms is enough, and
/// case is ignored.
#[uniffi::export]
pub fn search(
    rows: Vec<PullRequest>,
    query: String,
    now_epoch: i64,
    stale_after_days: u64,
) -> Result<Vec<u32>, FfiError> {
    let rule = core_search::StaleRule {
        now: instant(now_epoch)?,
        after_days: stale_after_days,
    };
    let rows = into_rows(rows);
    let search = core_search::Search::query(&query);
    Ok(rows
        .iter()
        .enumerate()
        .filter(|(_, row)| search.matches(row, rule))
        .map(|(index, _)| index as u32)
        .collect())
}

/// What a search field holds: chips, and the text still being typed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilterChips {
    pub chips: Vec<FilterChip>,
    /// What remains in the field after the chips are taken out.
    pub rest: String,
}

/// Split a query into chips and leftover text, the way the desktop field does
/// when you press Return (`finished`) or type (`finished == false`, which
/// leaves a half-typed last term alone).
#[uniffi::export]
pub fn take_filter_chips(query: String, finished: bool) -> FilterChips {
    let (chips, rest) = core_search::take_filter_chips(&query, finished);
    FilterChips {
        chips: chips.iter().map(FilterChip::from).collect(),
        rest,
    }
}

/// One line of the search grammar's help.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchHelpLine {
    /// What the search does, e.g. "Search PRs by CI state".
    pub description: String,
    /// What to type, e.g. "ci:fail". Grammar to type, not keys to press.
    pub syntax: String,
}

/// The search grammar's help, in the order the desktop's shortcut list
/// shows it: `label:`/`author:`/`repo:`, `is:stale`, `is:agent is:human`,
/// `state:approved`, `ci:fail`, `is:draft is:conflict`.
#[uniffi::export]
pub fn search_help() -> Vec<SearchHelpLine> {
    core_search::SEARCH_HELP
        .iter()
        .map(|(description, syntax)| SearchHelpLine {
            description: (*description).into(),
            syntax: (*syntax).into(),
        })
        .collect()
}

/// Add one term to a query, as tapping a label or an author does. Already
/// present, and the query comes back unchanged.
#[uniffi::export]
pub fn with_filter(query: String, qualifier: FilterQualifier, value: String) -> String {
    let chip = core_search::FilterChip::new(qualifier.into(), value);
    core_search::with_filter(&query, &chip)
}

/// What puts a PR in a section, in one sentence: the desktop's hover on a
/// section header, for the iPad's long-press. `None` for a stack sub-header.
#[uniffi::export]
pub fn section_explanation(mode: Mode, kind: SectionKind, all_repos: bool) -> Option<String> {
    core_layout::section_explanation(mode.into(), kind.into(), all_repos)
}

/// Seconds this PR has been waiting for a reviewer, or `None` when it is not
/// waiting on anyone.
#[uniffi::export]
pub fn waiting_secs(row: PullRequest, now_epoch: i64) -> Result<Option<u64>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(pickup::waiting_secs(&row.into_row(), now))
}

/// A wait in the app's words: "<1h", "6h", "3d".
#[uniffi::export]
pub fn wait_label(secs: u64) -> String {
    pickup::wait_label(secs)
}

/// The size band of a change.
#[uniffi::export]
pub fn size_band(size: ChangeSize) -> SizeBand {
    core_size::ChangeSize::from(size).band().into()
}

/// "Small", "Medium", "Large": the band's name as the desktop shows it.
#[uniffi::export]
pub fn size_band_label(band: SizeBand) -> String {
    core_size::SizeBand::from(band).label().into()
}

/// "2 unresolved": open review threads as a short fact.
#[uniffi::export]
pub fn unresolved_label(count: u32) -> String {
    core_cells::unresolved_label(count as usize)
}

/// "5+ unresolved" when `capped` (the PR's `unresolved_capped`: more review
/// threads than the newest 100 that were read), otherwise as
/// [`unresolved_label`].
#[uniffi::export]
pub fn unresolved_fact(count: u32, capped: bool) -> String {
    core_cells::unresolved_fact(count as usize, capped)
}

/// "42 changed lines in 3 files".
#[uniffi::export]
pub fn size_lines_and_files(size: ChangeSize) -> String {
    core_size::ChangeSize::from(size).lines_and_files()
}

/// Render one group for sharing — the same text the desktop's Copy group puts
/// on the clipboard. `title` is the group's heading, e.g. "Awaiting review".
#[uniffi::export]
pub fn share_group(
    title: String,
    rows: Vec<PullRequest>,
    mode: Mode,
    format: ShareFormat,
) -> SharePayload {
    let rows = into_rows(rows);
    core_share::share_group(&title, &rows, mode.into(), format.into()).into()
}

/// A Note with its leading status emoji removed.
///
/// Core's Note strings carry a glyph (`🔴`, `🟡`, `🟢`) because the shell
/// prototype did and the goldens pin it. Every graphical front end draws its
/// own dot instead, so it strips the glyph first — with this function, not
/// with a hand-written character check that will miss one.
#[uniffi::export]
pub fn strip_note_glyphs(note: String) -> String {
    prmarmot_core::board::strip_note_glyphs(&note)
}

/// The numbers the header sentence is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct HeaderCounts {
    pub loaded: u32,
    /// GitHub has more than this page.
    pub truncated: bool,
    pub mode: Mode,
    pub all_repos: bool,
    /// Rows of this view that need you (`row_needs_you`), snoozed ones
    /// excluded.
    pub need_you: u32,
    /// Across My PRs and the review queue: your PRs that need action plus
    /// reviews requested from you, snoozed ones excluded. This is the icon
    /// badge; All open adds nothing to it.
    pub badge: u32,
    /// Both views have loaded, so `badge` is the whole count.
    pub badge_complete: bool,
    /// Of every PR you watch or snoozed, in any view, how many the last
    /// refresh checked (up to 50 at a time) and how many there are. Only the
    /// explanation says these.
    pub tracked_loaded: u32,
    pub tracked_total: u32,
    /// `Board.total`: how many PRs GitHub's search found. All open's line
    /// reads "60 of 759 open" from it; the other views ignore it.
    #[uniffi(default = None)]
    pub total: Option<u64>,
    /// A `label:` or `author:` chip went to GitHub with All open's search, so
    /// `total` counts matches: "12 match".
    #[uniffi(default = false)]
    pub filtered: bool,
    /// Rows of this view you watch or snoozed: the line's "3 watched/snoozed".
    #[uniffi(default = 0)]
    pub followed: u32,
}

/// The header sentence and the explanation behind it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HeaderSummary {
    /// "56 loaded · partial results · 3 need you · 2 watched/snoozed".
    pub line: String,
    /// The paragraph behind the info button, with the badge named for iOS.
    pub explanation: String,
}

/// The header sentence, in the desktop's words with the iPad's badge name.
#[uniffi::export]
pub fn header_summary(counts: HeaderCounts) -> HeaderSummary {
    let (line, explanation) = core_status::header_counts(
        &core_status::HeaderCounts {
            loaded: counts.loaded as usize,
            truncated: counts.truncated,
            mode: counts.mode.into(),
            all_repos: counts.all_repos,
            need_you: counts.need_you as usize,
            badge: counts.badge as usize,
            badge_complete: counts.badge_complete,
            followed: counts.followed as usize,
            tracked_loaded: counts.tracked_loaded as usize,
            tracked_total: counts.tracked_total as usize,
            total: counts.total,
            filtered: counts.filtered,
        },
        core_status::BadgeName::AppIcon,
    );
    HeaderSummary { line, explanation }
}

/// Whether a row of this category can count toward "need you", from the
/// category alone. Needs action in Involving me and All open also holds other
/// people's PRs, so count rows with `row_needs_you`.
#[uniffi::export]
pub fn needs_you_here(mode: Mode, category: crate::types::Category) -> bool {
    core_status::needs_you_here(mode.into(), category.into())
}

/// Whether this row counts toward "need you": the icon badge's rule in every
/// view. Requested from you plus your own PRs under Needs action; never a
/// teammate's, and never Available to review. `mode` no longer changes the
/// answer; it stays so the Swift call site keeps compiling.
#[uniffi::export]
pub fn row_needs_you(mode: Mode, row: PullRequest) -> bool {
    let _ = mode;
    core_status::row_needs_you(&row.into_row())
}

/// What Load more added, said once it lands: its rows join their sections
/// rather than the bottom of the list.
#[uniffi::export]
pub fn loaded_more_text(added: u32) -> String {
    core_status::loaded_more_text(added as usize)
}

/// What the Changed toggle says it will do.
#[uniffi::export]
pub fn changed_toggle_text(on: bool, count: u32) -> String {
    core_status::changed_toggle_tooltip(on, count as usize)
}

/// What the Snoozed toggle says it will do.
#[uniffi::export]
pub fn snoozed_toggle_text(on: bool, count: u32) -> String {
    core_status::snoozed_toggle_tooltip(on, count as usize)
}

/// What the header's "API remaining/limit" readout means, on a long press
/// or hover: the hourly budget, what a refresh costs, where refreshing
/// pauses.
#[uniffi::export]
pub fn api_budget_text(remaining: u32, limit: u32) -> String {
    core_status::api_budget_tooltip(remaining, limit)
}

/// The Needs you quick filter's label.
#[uniffi::export]
pub fn needs_you_toggle_label() -> String {
    core_status::NEEDS_YOU_TOGGLE_LABEL.into()
}

/// What the Needs you quick filter says it will do. `count` is the header's
/// "need you" (see `row_needs_you`, snoozed rows excluded).
#[uniffi::export]
pub fn needs_you_toggle_text(on: bool, count: u32) -> String {
    core_status::needs_you_toggle_tooltip(on, count as usize)
}

/// The Stale quick filter's label; it adds or removes the `is:stale` chip.
#[uniffi::export]
pub fn stale_toggle_label() -> String {
    core_status::STALE_TOGGLE_LABEL.into()
}

/// What the Stale quick filter says it will do, for the configured
/// `stale_after_days`.
#[uniffi::export]
pub fn stale_toggle_text(on: bool, count: u32, stale_after_days: u64) -> String {
    core_status::stale_toggle_tooltip(on, count as usize, stale_after_days)
}

/// The Agents quick filter's label; it adds or removes the `is:agent` chip.
#[uniffi::export]
pub fn agent_toggle_label() -> String {
    core_status::AGENT_TOGGLE_LABEL.into()
}

/// What the Agents quick filter says it will do.
#[uniffi::export]
pub fn agent_toggle_text(on: bool, count: u32) -> String {
    core_status::agent_toggle_tooltip(on, count as usize)
}

/// The Approved quick filter's label; it adds or removes the
/// `state:approved` chip.
#[uniffi::export]
pub fn approved_toggle_label() -> String {
    core_status::APPROVED_TOGGLE_LABEL.into()
}

/// What the Approved quick filter says it will do. `count` is how many
/// loaded rows `effective_review_state` calls approved.
#[uniffi::export]
pub fn approved_toggle_text(on: bool, count: u32) -> String {
    core_status::approved_toggle_tooltip(on, count as usize)
}

/// The Recent first toggle's label: it lists the most recently updated PRs
/// first in each section, and sections and stacks keep their order.
#[uniffi::export]
pub fn recent_first_toggle_label() -> String {
    core_status::RECENT_FIRST_TOGGLE_LABEL.into()
}

/// What the Recent first toggle says it will do, on or off. It reorders
/// rather than filters, so unlike the quick filters it takes no count.
#[uniffi::export]
pub fn recent_first_toggle_text(on: bool) -> String {
    core_status::recent_first_toggle_tooltip(on).into()
}

/// The review state the `state:` filter reads: a change request wins,
/// then an approval, whoever gave it (you included); otherwise the Review
/// column's state. Count the rows where it is `Approved` for the Approved
/// quick filter's number. `review_state` on the row stays the column's.
#[uniffi::export]
pub fn effective_review_state(pr: PullRequest) -> ReviewState {
    prmarmot_core::board::effective_review_state(&pr.into_row()).into()
}

/// "3 new commits since your review", "20+ new commits since your review";
/// `nil` when the row does not know the count.
#[uniffi::export]
pub fn commits_since_review_text(pr: PullRequest) -> Option<String> {
    prmarmot_core::board::commits_since_review_text(&pr.into_row())
}

/// "CI failing"'s evidence: the failing checks' names joined ("build,
/// lint"), or `nil` when the row names none.
#[uniffi::export]
pub fn failed_checks_text(pr: PullRequest) -> Option<String> {
    prmarmot_core::board::failed_checks_text(&pr.into_row())
}

/// "changes requested", naming who asked when the row knows ("changes
/// requested by bob").
#[uniffi::export]
pub fn changes_requested_text(pr: PullRequest) -> String {
    prmarmot_core::board::changes_requested_text(&pr.into_row())
}

/// The open threads as a count and the files they are on ("2 in src/app.rs,
/// README.md"), as the Details line says it.
#[uniffi::export]
pub fn unresolved_text(pr: PullRequest) -> String {
    core_detail::unresolved_text(&pr.into_row())
}

/// The Note's state for an agent-authored PR nobody has reviewed and nothing
/// blocks, for a front end that wants to draw it apart.
#[uniffi::export]
pub fn no_human_looked_note() -> String {
    prmarmot_core::board::NO_HUMAN_LOOKED_NOTE.into()
}

/// The sync status's hover text, after the status itself.
#[uniffi::export]
pub fn sync_status_note() -> String {
    core_status::SYNC_STATUS_NOTE.into()
}

/// What refreshing does to rows fetched with Load more.
#[uniffi::export]
pub fn refresh_note() -> String {
    core_status::REFRESH_NOTE.into()
}

/// The blue marker's explanation: what changed, and how to clear it.
#[uniffi::export]
pub fn changed_marker_text(changes: Vec<String>) -> String {
    core_status::changed_marker_tooltip(&changes)
}

/// "just now", "3m ago", "2h 15m ago".
#[uniffi::export]
pub fn relative_time(secs_ago: i64) -> String {
    core_status::relative(secs_ago)
}

/// "45s", "10m", "1h 5m" — a wait ahead.
#[uniffi::export]
pub fn human_duration(secs: u64) -> String {
    core_status::human_duration(secs)
}

/// The queue's status line, keeping "synced Xm ago" visible while refreshing.
#[uniffi::export]
pub fn queue_sync_text(
    mode: Mode,
    all_repos: bool,
    syncing: bool,
    synced_secs_ago: Option<i64>,
) -> String {
    core_status::queue_sync_text(mode.into(), all_repos, syncing, synced_secs_ago)
}

/// The status while a fetch runs, once a [`crate::FetchObserver`] has been
/// told its step: what it loads and for how many seconds ("Loading review
/// requests (1 of 2)… 4 s"). `retry` is the step's own flag; a board already
/// on screen passes its `synced_secs_ago` to keep the "synced" anchor.
#[uniffi::export]
pub fn fetch_progress_text(
    mode: Mode,
    all_repos: bool,
    step: crate::types::FetchStep,
    retry: bool,
    elapsed_secs: u64,
    synced_secs_ago: Option<i64>,
) -> String {
    core_status::fetch_progress_text(
        mode.into(),
        all_repos,
        step.into(),
        retry,
        elapsed_secs,
        synced_secs_ago,
    )
}

/// What to show before a queue's first rows ever arrive.
#[uniffi::export]
pub fn queue_loading_text(mode: Mode, all_repos: bool) -> String {
    core_status::queue_loading_text(mode.into(), all_repos).to_owned()
}

/// What to show when a queue has loaded and holds nothing.
#[uniffi::export]
pub fn queue_empty_text(mode: Mode, all_repos: bool) -> String {
    core_status::queue_empty_text(mode.into(), all_repos).to_owned()
}

/// What an empty board offers to do about being empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EmptyAction {
    /// One repository's review queue is empty; another may be asking.
    ShowAllRepositories,
    /// Only part of GitHub's answer is loaded.
    LoadMore,
}

impl From<core_status::EmptyAction> for EmptyAction {
    fn from(action: core_status::EmptyAction) -> Self {
        match action {
            core_status::EmptyAction::ShowAllRepositories => Self::ShowAllRepositories,
            core_status::EmptyAction::LoadMore => Self::LoadMore,
        }
    }
}

impl From<EmptyAction> for core_status::EmptyAction {
    fn from(action: EmptyAction) -> Self {
        match action {
            EmptyAction::ShowAllRepositories => Self::ShowAllRepositories,
            EmptyAction::LoadMore => Self::LoadMore,
        }
    }
}

/// An empty queue's body: what it says and the one thing it offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueEmpty {
    pub text: String,
    pub action: Option<EmptyAction>,
}

/// [`queue_empty_text`] with the button that goes with it. `can_load_more`
/// is GitHub having another page for this view: one page of the review
/// queue's candidates can all have reviewers while the next does not.
#[uniffi::export]
pub fn queue_empty(mode: Mode, all_repos: bool, can_load_more: bool) -> QueueEmpty {
    let empty = core_status::queue_empty(mode.into(), all_repos, can_load_more);
    QueueEmpty {
        text: empty.text.to_owned(),
        action: empty.action.map(EmptyAction::from),
    }
}

/// The empty board's button label: "Show all repositories", "Load more".
#[uniffi::export]
pub fn empty_action_label(action: EmptyAction) -> String {
    core_status::EmptyAction::from(action).label().to_owned()
}

/// The empty body when a search matched none of the loaded PRs and GitHub
/// may have more. `filter` is the search as shown.
#[uniffi::export]
pub fn no_loaded_match_text(filter: String) -> String {
    core_status::no_loaded_match_text(&filter)
}

/// [`no_loaded_match_text`], suggesting loading more only when `more`:
/// there is another page to load. Otherwise it ends at clearing the search,
/// as the desktop says it.
#[uniffi::export]
pub fn no_loaded_match_text_paged(filter: String, more: bool) -> String {
    core_status::no_loaded_match_text_paged(&filter, more)
}

/// The view's name: "My PRs", "Involving me" (My PRs across all
/// repositories), "Review queue", "All open". `authored_only` is the CLI's
/// `--authored`; the iPad passes `false`.
#[uniffi::export]
pub fn view_title(mode: Mode, all_repos: bool, authored_only: bool) -> String {
    core_status::view_title(mode.into(), all_repos, authored_only).to_owned()
}

/// Why fetching waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PauseReason {
    /// GitHub refused a request as rate limited.
    RateLimited,
    /// The hourly budget is down to the reserve; `remaining` points left.
    BudgetLow { remaining: u32 },
}

/// The paused line, with how long is left: "GitHub rate limited — retrying
/// in 4m". Pass the time left on each redraw so it counts down.
#[uniffi::export]
pub fn paused_text(reason: PauseReason, retry_in_secs: u64) -> String {
    let reason = match reason {
        PauseReason::RateLimited => core_status::PauseReason::RateLimited,
        PauseReason::BudgetLow { remaining } => core_status::PauseReason::BudgetLow { remaining },
    };
    core_status::paused_text(reason, retry_in_secs)
}

/// The older-data notice's title, "Showing older data · last synced 5m ago",
/// once the board shown is at least one refresh interval old; `nil` before
/// that, and before the first sync. It stays up while a refresh fails or
/// pauses, and on an empty board too. The desktop shows it above the table
/// from the same function.
#[uniffi::export]
pub fn stale_board_notice(
    synced_secs_ago: Option<i64>,
    refresh_interval_secs: u64,
) -> Option<String> {
    core_status::stale_board_notice(synced_secs_ago, refresh_interval_secs)
}

/// The line under the older-data notice's title: where the next refresh
/// stands, then "PRs may have changed or merged." Checked in this order, as
/// the desktop does: `syncing`, then `paused` (pass `paused_text`'s line),
/// then `failed` (with `retry_in_secs` while an automatic retry is
/// scheduled), otherwise it asks for a refresh.
#[uniffi::export]
pub fn stale_board_detail(
    syncing: bool,
    paused: Option<String>,
    failed: bool,
    retry_in_secs: Option<u64>,
) -> String {
    let progress = if syncing {
        core_status::RefreshProgress::Syncing
    } else if let Some(paused) = paused.as_deref() {
        core_status::RefreshProgress::Paused(paused)
    } else if failed {
        core_status::RefreshProgress::Failed { retry_in_secs }
    } else {
        core_status::RefreshProgress::Idle
    };
    core_status::stale_board_detail(progress)
}

/// The older-data notice's button, "Refresh now". The desktop offers it
/// only while nothing is syncing and refreshing is not paused.
#[uniffi::export]
pub fn refresh_now_label() -> String {
    core_status::REFRESH_NOW_LABEL.into()
}

/// The footer while several rows are selected: "3 selected".
#[uniffi::export]
pub fn selected_count_text(count: u64) -> String {
    core_status::selected_count_text(count as usize)
}

/// The heading a copied selection goes under ("Pull requests (3) ·
/// acme/widgets"): pass it as `share_group`'s title.
#[uniffi::export]
pub fn selection_title() -> String {
    prmarmot_core::share::SELECTION_TITLE.to_owned()
}

/// Open together on GitHub at most this many of a selection.
#[uniffi::export]
pub fn max_open_together() -> u64 {
    core_status::MAX_OPEN_TOGETHER as u64
}

/// What an action over a selection did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SelectionDone {
    /// `opened` of `selected` PRs went to the browser.
    Opened {
        opened: u64,
        selected: u64,
    },
    UrlsCopied {
        count: u64,
    },
    Watching {
        count: u64,
    },
    Unwatched {
        count: u64,
    },
    Snoozed {
        count: u64,
    },
    SnoozesCancelled {
        count: u64,
    },
}

/// The footer after an action over a selection: "Opened 3 PRs on GitHub",
/// "Opened the first 10 of 23 PRs on GitHub", "4 PR URLs copied".
#[uniffi::export]
pub fn selection_done_text(done: SelectionDone) -> String {
    let done = match done {
        SelectionDone::Opened { opened, selected } => core_status::SelectionDone::Opened {
            opened: opened as usize,
            selected: selected as usize,
        },
        SelectionDone::UrlsCopied { count } => {
            core_status::SelectionDone::UrlsCopied(count as usize)
        }
        SelectionDone::Watching { count } => core_status::SelectionDone::Watching(count as usize),
        SelectionDone::Unwatched { count } => core_status::SelectionDone::Unwatched(count as usize),
        SelectionDone::Snoozed { count } => core_status::SelectionDone::Snoozed(count as usize),
        SelectionDone::SnoozesCancelled { count } => {
            core_status::SelectionDone::SnoozesCancelled(count as usize)
        }
    };
    core_status::selection_done_text(done)
}

/// Why All open is unavailable with all repositories selected — for the
/// disabled tab and the error alike.
#[uniffi::export]
pub fn all_open_needs_repository() -> String {
    core_status::all_open_needs_repository().to_owned()
}

/// All open's empty body when GitHub answered the whole filter (or every
/// open PR is loaded) and nothing matched. `filter` is the search as shown.
#[uniffi::export]
pub fn all_open_no_match_text(filter: String) -> String {
    core_status::all_open_no_match_text(&filter)
}

/// The terms of a search that All open checks only against the loaded rows —
/// free words (in quotes) and the chips GitHub is not sent — as the reader
/// would recognise them.
#[uniffi::export]
pub fn local_only_terms(query: String, chips: Vec<FilterChip>) -> Vec<String> {
    let chips: Vec<core_search::FilterChip> = chips
        .iter()
        .map(|chip| core_search::FilterChip::new(chip.qualifier.into(), &chip.value))
        .collect();
    let remote = core_search::RemoteFilter::from_chips(&chips);
    core_search::local_only_terms(&query, &chips, &remote)
}

/// The line under All open's filter when part of it only looked at the
/// loaded PRs and GitHub has more. `None` when nothing needs saying.
#[uniffi::export]
pub fn all_open_local_filter_notice(
    local_terms: Vec<String>,
    loaded: u32,
    total: Option<u64>,
    can_load_more: bool,
) -> Option<String> {
    core_status::all_open_local_filter_notice(&local_terms, loaded as usize, total, can_load_more)
}

/// One entry of the Details panel's Copy menu.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CopyItem {
    /// What the menu says, e.g. "Copy PR reference".
    pub label: String,
    /// What goes on the pasteboard.
    pub text: String,
}

/// Every line of the Details panel, in the order it is shown.
///
/// The desktop draws the same list from the same function: "the same facts in
/// the same words" is a property of this call, not of two hand-kept copies.
/// `tz_offset_secs` is the reader's offset from UTC at `row.waiting_since`,
/// not at `now_epoch` — only the "(since …)" timestamp uses it. Resolve the
/// offset at that historical instant to account for daylight-saving changes.
#[uniffi::export]
pub fn detail_lines(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
) -> Result<Vec<String>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(core_detail::detail_lines(
        &row.into_row(),
        mode.into(),
        now,
        tz_offset_secs,
    ))
}

/// What a line of the Details panel is (`detail_items`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DetailKind {
    Note,
    Facts,
    Checks,
    RequestedReviewers,
    Reviews,
    YourReview,
    Waiting,
    Size,
    Labels,
    Issue,
    Stack,
}

impl From<core_detail::DetailKind> for DetailKind {
    fn from(kind: core_detail::DetailKind) -> Self {
        use core_detail::DetailKind as Core;
        match kind {
            Core::Note => Self::Note,
            Core::Facts => Self::Facts,
            Core::Checks => Self::Checks,
            Core::RequestedReviewers => Self::RequestedReviewers,
            Core::Reviews => Self::Reviews,
            Core::YourReview => Self::YourReview,
            Core::Waiting => Self::Waiting,
            Core::Size => Self::Size,
            Core::Labels => Self::Labels,
            Core::Issue => Self::Issue,
            Core::Stack => Self::Stack,
        }
    }
}

/// A page a Details line can open: a failed check's run, named as the
/// line names it, so the name can be a link.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DetailLink {
    /// The words of the line the page belongs to (the check's name).
    pub text: String,
    /// A web address.
    pub url: String,
}

impl From<core_detail::DetailLink> for DetailLink {
    fn from(link: core_detail::DetailLink) -> Self {
        Self {
            text: link.text,
            url: link.url,
        }
    }
}

/// One line of the Details panel and what it is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DetailLine {
    pub kind: DetailKind,
    pub text: String,
    /// The failed checks with a run page, in the line's order: on the
    /// Checks line, each one as the line names it; empty elsewhere.
    #[uniffi(default = [])]
    pub links: Vec<DetailLink>,
}

/// [`detail_lines`], each with what it is, so the labels can be chips and
/// the closing line muted without the front end matching on the words.
#[uniffi::export]
pub fn detail_items(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
) -> Result<Vec<DetailLine>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(
        core_detail::detail_items(&row.into_row(), mode.into(), now, tz_offset_secs)
            .into_iter()
            .map(|item| DetailLine {
                kind: item.kind.into(),
                text: item.text,
                links: item.links.into_iter().map(Into::into).collect(),
            })
            .collect(),
    )
}

/// One fact of the Details panel as a label and a value, for a two-column
/// inspector. The Note and the closing snapshot line have no label.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DetailField {
    pub kind: DetailKind,
    pub label: Option<String>,
    pub value: String,
    /// The pages the value names that can be opened: on the Checks line,
    /// each failed check with a run page, in the value's order.
    #[uniffi(default = [])]
    pub links: Vec<DetailLink>,
}

/// The same facts as [`detail_items`], as label and value: the desktop's
/// right-hand panel lays them out this way.
#[uniffi::export]
pub fn detail_fields(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
) -> Result<Vec<DetailField>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(
        core_detail::detail_fields(&row.into_row(), mode.into(), now, tz_offset_secs)
            .into_iter()
            .map(|field| DetailField {
                kind: field.kind.into(),
                label: field.label.map(str::to_owned),
                value: field.value,
                links: field.links.into_iter().map(Into::into).collect(),
            })
            .collect(),
    )
}

/// Every row's place in its stack, index for index with `rows`: which
/// requested review to read first, and the open loaded PR each builds on.
/// `rows` must be every loaded row of the view, before display filters;
/// `snoozed` holds the snoozed PR ids. Call it again after a refresh, Load
/// more and a snooze change. Changes no category, count or Note.
#[uniffi::export]
pub fn stack_orders(rows: Vec<PullRequest>, mode: Mode, snoozed: Vec<String>) -> Vec<StackOrder> {
    let rows = into_rows(rows);
    let snoozed: HashSet<String> = snoozed.into_iter().collect();
    core_stack_order::stack_orders(&rows, mode.into(), |row| snoozed.contains(&row.id))
        .into_iter()
        .map(Into::into)
        .collect()
}

/// "Review first": the quiet text after a row's layer prefix when its order
/// says so (`StackOrder::review_before` is not empty).
#[uniffi::export]
pub fn review_first_label() -> String {
    core_stack_order::REVIEW_FIRST.to_owned()
}

/// The Details sentence and VoiceOver description behind "Review first":
/// "Review this before #43." or "Other requested reviews build on this one."
#[uniffi::export]
pub fn review_first_detail(order: StackOrder) -> Option<String> {
    core_stack_order::review_first_detail(&order.into())
}

/// The neutral fact beside the Note of an approved PR that builds on an
/// open loaded PR: "Lower layer #41 is open" or "Targets #41's branch".
/// `None` outside the Approved band.
#[uniffi::export]
pub fn builds_on_fact(row: PullRequest, mode: Mode, order: StackOrder) -> Option<String> {
    core_stack_order::builds_on_fact(mode.into(), &row.into_row(), &order.into())
}

/// [`detail_lines`] with the row's `StackOrder` from [`stack_orders`].
#[uniffi::export]
pub fn detail_lines_ordered(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
    order: StackOrder,
) -> Result<Vec<String>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(
        prmarmot_core::provider::RequestNoun::Pull.detail_lines_ordered(
            &row.into_row(),
            mode.into(),
            now,
            tz_offset_secs,
            &order.into(),
        ),
    )
}

/// [`detail_items`] with the row's `StackOrder` from [`stack_orders`].
#[uniffi::export]
pub fn detail_items_ordered(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
    order: StackOrder,
) -> Result<Vec<DetailLine>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(prmarmot_core::provider::RequestNoun::Pull
        .detail_items_ordered(
            &row.into_row(),
            mode.into(),
            now,
            tz_offset_secs,
            &order.into(),
        )
        .into_iter()
        .map(|item| DetailLine {
            kind: item.kind.into(),
            text: item.text,
            links: item.links.into_iter().map(Into::into).collect(),
        })
        .collect())
}

/// [`detail_fields`] with the row's `StackOrder` from [`stack_orders`].
#[uniffi::export]
pub fn detail_fields_ordered(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
    order: StackOrder,
) -> Result<Vec<DetailField>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(prmarmot_core::provider::RequestNoun::Pull
        .detail_fields_ordered(
            &row.into_row(),
            mode.into(),
            now,
            tz_offset_secs,
            &order.into(),
        )
        .into_iter()
        .map(|field| DetailField {
            kind: field.kind.into(),
            label: field.label.map(str::to_owned),
            value: field.value,
            links: field.links.into_iter().map(Into::into).collect(),
        })
        .collect())
}

/// "Attention: changed · watched", the Details panel's line under core's.
#[uniffi::export]
pub fn attention_line(changed: bool, watched: bool) -> String {
    core_detail::attention_line(changed, watched)
}

/// The Details panel's Copy menu, in the desktop's order and wording.
/// `tz_offset_secs` is the offset at `row.waiting_since`, as in [`detail_lines`].
#[uniffi::export]
pub fn copy_items(
    row: PullRequest,
    mode: Mode,
    now_epoch: i64,
    tz_offset_secs: i32,
) -> Result<Vec<CopyItem>, FfiError> {
    let now = instant(now_epoch)?;
    Ok(
        core_detail::copy_items(&row.into_row(), mode.into(), now, tz_offset_secs)
            .into_iter()
            .map(|(label, text)| CopyItem {
                label: label.to_owned(),
                text,
            })
            .collect(),
    )
}

/// How long to wait after GitHub says the budget is spent, in seconds.
///
/// The clamp is core's and the reason is the PRFlow post-mortem: a far-future
/// or garbage reset time must not freeze the refresh loop, and a reset ten
/// seconds away must not turn into a poll every ten seconds. Always between a
/// minute and fifteen.
#[uniffi::export]
pub fn backoff_secs(reset_epoch: Option<u64>, now_epoch: u64) -> u64 {
    prmarmot_core::github::rate_limit::backoff_secs(reset_epoch, now_epoch)
}

/// How long to wait after a request failed with `FfiError::RateLimited`, in
/// seconds: `retry_after_secs` when GitHub sent it, otherwise until
/// `reset_epoch`, between a minute and fifteen. The desktop waits by the same
/// function. A clock before 1970 reads as 1970.
#[uniffi::export]
pub fn rate_limited_wait_secs(
    reset_epoch: Option<u64>,
    retry_after_secs: Option<u64>,
    now_epoch: i64,
) -> u64 {
    prmarmot_core::github::rate_limit::rate_limited_wait_secs(
        reset_epoch,
        retry_after_secs,
        u64::try_from(now_epoch).unwrap_or(0),
    )
}

/// Whether to stop fetching to leave GitHub's budget for the person's own
/// tools, and until when: the epoch second to wait until, or `None` to fetch.
///
/// The desktop calls the same core function, so both products pause on the
/// same numbers. It pauses when fewer than [`rate_limit_reserve`] points remain
/// and the budget has not refilled yet, for between one and fifteen minutes.
/// A reset of 0 or less is unknown (see `RateLimit::reset_epoch`), and an
/// unknown or past reset never pauses: the next fetch brings a fresh budget.
/// Pass the `RateLimit` of the last board and the caller's clock.
#[uniffi::export]
pub fn reserve_pause_until(rate: RateLimit, now_epoch: i64) -> Option<i64> {
    let reset = u64::try_from(rate.reset_epoch)
        .ok()
        .filter(|&reset| reset > 0);
    let now = u64::try_from(now_epoch).unwrap_or(0);
    prmarmot_core::github::rate_limit::reserve_pause_until(rate.remaining, reset, now)
        .map(|until| i64::try_from(until).unwrap_or(i64::MAX))
}

/// How long to wait before trying a failed refresh again by itself, in
/// seconds, for the automatic retry numbered `attempt` (from zero): 15, 30,
/// then 60. `nil` once those three are spent; the next try is then the
/// refresh timer's or the person's. The desktop waits by the same list, and
/// starts again from zero once a refresh succeeds.
#[uniffi::export]
pub fn refresh_retry_wait_secs(attempt: u32) -> Option<u64> {
    prmarmot_core::github::rate_limit::refresh_retry_wait_secs(attempt as usize)
}

/// A failed refresh with its automatic retry counted down after it:
/// "<message> — retrying in 30s". `message` is the error line as shown;
/// pass the time left on each redraw so it counts down. Without a
/// scheduled retry, show the message alone, as the desktop does.
#[uniffi::export]
pub fn retrying_text(message: String, retry_in_secs: u64) -> String {
    core_status::retrying_text(&message, retry_in_secs)
}

/// How many points of GitHub's hourly budget PR Marmot leaves for the
/// person's own `gh` and git: fetching pauses below this.
#[uniffi::export]
pub fn rate_limit_reserve() -> u32 {
    prmarmot_core::github::rate_limit::RATE_LIMIT_RESERVE
}

/// Whether the budget readout should be drawn as a warning: less than a tenth
/// of the hourly budget is left. The desktop colours "API n/limit" with its
/// warning colour then; fetching still goes on until [`rate_limit_reserve`].
#[uniffi::export]
pub fn rate_budget_is_low(rate: RateLimit) -> bool {
    prmarmot_core::github::rate_limit::budget_is_low(rate.remaining, rate.limit)
}

/// The label a section header shows for a category, e.g. "Needs action".
#[uniffi::export]
pub fn group_label(mode: Mode, category: crate::types::Category, all_repos: bool) -> String {
    core_layout::group_label(mode.into(), category.into(), all_repos).to_owned()
}

/// The Note cell for one row: which phrase is emphasised, which facts trail it
/// muted, and how alarming the whole thing is.
///
/// The iPad must not decide this for itself. Whether a merge conflict outranks
/// three unresolved comments, and whether that is red or amber, is the same
/// judgement on both products or they are two products.
#[uniffi::export]
pub fn note_presentation(row: PullRequest) -> NotePresentation {
    core_cells::note_presentation(&row.into_row()).into()
}

/// The Review cell for one row: who reviewed and with what mark, or who was
/// asked, or that nobody was.
#[uniffi::export]
pub fn review_cell(row: PullRequest) -> ReviewCell {
    core_cells::review_cell(&row.into_row()).into()
}

/// The CI cell: the word and its tone. `None` is an em dash, never an empty
/// cell, because "no checks" and "not loaded" must not look the same.
#[uniffi::export]
pub fn ci_cell(ci: Ci) -> CiCell {
    let (text, tone) = core_cells::ci_cell(ci.into());
    CiCell {
        text: text.to_owned(),
        tone: tone.into(),
    }
}

/// All open only: the labels more than half of the rows on screen carry (at
/// least ten rows), which a row's chips draw last. Other views pass none.
#[uniffi::export]
pub fn common_labels(rows: Vec<PullRequest>) -> Vec<String> {
    core_cells::common_labels(&into_rows(rows))
}

/// The order a row's label chips are drawn in: `bug` first, then the rest as
/// GitHub lists them, then the `common` ones, so the chips that fit say the
/// most.
#[uniffi::export]
pub fn label_order(labels: Vec<String>, common: Vec<String>) -> Vec<String> {
    core_cells::label_order(&labels, &common)
}

/// How alarming a section is, so that a front end can decorate its heading
/// without deciding for itself that "needs action" outranks "awaiting review".
#[uniffi::export]
pub fn section_tone(kind: SectionKind) -> Tone {
    core_cells::section_tone(&kind.into()).into()
}

/// The branch prefix drawn before a stacked row's title: `└─ 3/3` for the last
/// layer shown in its group, `├─ 2/3` for one with more below it.
#[uniffi::export]
pub fn stack_branch(position: Option<u64>, size: u64, last_in_group: bool) -> String {
    core_cells::stack_branch(position, size, last_in_group)
}

/// Title prefix for either a native stack or a branch-target tree.
#[uniffi::export]
pub fn stack_prefix(stack: StackRef, last_in_group: bool) -> String {
    core_cells::stack_prefix(&stack.into(), last_in_group)
}

/// Explains the relationship and the loaded-only limit of branch trees.
#[uniffi::export]
pub fn stack_hover(stack: StackRef) -> String {
    core_cells::stack_hover(&stack.into())
}

/// Why a stack may look incomplete: the layers that do not match the current
/// view are in other sections, not missing.
#[uniffi::export]
pub fn stack_layer_hover(
    number: u64,
    position: Option<u64>,
    size: u64,
    base_ref: String,
) -> String {
    core_cells::stack_layer_hover(number, position, size, &base_ref)
}

/// What to show when GitHub gave up on a request before it finished: core's
/// sentence, the one the desktop and the CLI show. A fetch that failed this
/// way already carries it as its `Network` message; this is for a screen
/// that explains the state on its own.
#[uniffi::export]
pub fn query_timeout_text() -> String {
    prmarmot_core::status::query_timeout_text().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paged sentence is core's either way, and the older export still
    /// offers loading more.
    #[test]
    fn the_no_match_sentences_are_cores() {
        for more in [true, false] {
            assert_eq!(
                no_loaded_match_text_paged("label:bug".into(), more),
                core_status::no_loaded_match_text_paged("label:bug", more)
            );
        }
        assert_eq!(
            no_loaded_match_text_paged("label:bug".into(), false),
            "No loaded PRs match label:bug \u{2014} clear the search."
        );
        assert_eq!(
            no_loaded_match_text_paged("label:bug".into(), true),
            no_loaded_match_text("label:bug".into())
        );
        assert!(no_loaded_match_text("x".into()).ends_with("or load more."));
    }
}
