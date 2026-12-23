//! Root view: header (repo, counts, sync + rate-limit status) over the board
//! table, the auto-refresh loop, and the keyboard/mouse actions.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::state::QueueKey;
use chrono::{Duration as ChronoDuration, Local, Utc};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Window,
};
use gpui_base::SelectableText;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::searchable_list::SearchableListDelegate as _;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::table::{Column, DataTable, TableEvent, TableState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, Sizable, TitleBar, WindowExt};
use prmarmot_core::board::{BoardRow, BoardScope, Mode};
use prmarmot_core::layout::{SectionKind, SectionOrder, Sort, COLLAPSIBLE_SECTIONS};
use prmarmot_core::provider::RequestNoun;
use prmarmot_core::search::{
    local_only_terms, query_board, BoardQuery, QuickCounts, RemoteFilter, Search,
};
use prmarmot_core::status::unavailable_filter_text;
use prmarmot_local::config::{collapse_view, DetailsPosition, DEFAULT_COLLAPSED};
use repo_list::{PickerWords, RepoAction, RepoList, RepoListInput};

use crate::design::type_size;
use crate::state::{AppState, SetupStatus};
use crate::table::{
    columns_for, label_chip, take_filter_chips, with_filter, BoardTableDelegate, ClickIntent,
    FilterChip, Qualifier, RowAttention, StaleRule, TableWidthClass,
};
use crate::theme::ThemePref;
use crate::updates::{AutomaticCheck, CheckResult, InstallChannel, StableVersion};

pub(crate) mod chrome;
pub(crate) mod conversation;
mod details;
mod disconnect;
pub(crate) mod links;
pub(crate) mod open_pr;
pub(crate) mod overview;
mod pump;
pub(crate) mod repo_list;
pub(crate) mod saved_filters;
mod setup;
#[cfg(all(test, feature = "shots"))]
pub(crate) use setup::{between_words, SHOTS_RETRY, SHOTS_TITLE, SHOTS_WORDS};
mod updates;

// `FocusSearch` (⌘F / Ctrl-F, Edit → Find), `OpenSettings` (⌘, / Ctrl-,,
// PR Marmot → Settings…) and the menu bar's commands are bound in `main`.
gpui::actions!(
    prmarmot,
    [
        CloseDetails,
        FocusSearch,
        OpenSettings,
        ShowAbout,
        CheckForUpdates,
        ShowFirstView,
        ShowReviewQueue,
        ShowAllOpen,
        RefreshBoard,
        MinimizeWindow,
        ZoomWindow,
        ShowShortcuts,
        OpenWebsite,
        OpenReleaseNotes,
        ReportProblem,
        ContinueReading,
        OpenPr,
        ReadChanges,
        ReadChangesKey,
        ReadOverview,
        ClearReadingHistory,
        ToggleIncludeResolved,
        ExpandAllComments,
        CollapseAllComments,
        HideAllComments,
    ]
);

/// View → Recent reads: open the saved place at this position, newest
/// first (spec §4 menus; the menu bar is the keyboard and VoiceOver route).
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = prmarmot, no_json)]
pub struct OpenRecentRead {
    pub index: usize,
}

/// View → Recent reads → Forget reading position and viewed marks: forget
/// the one at this position.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = prmarmot, no_json)]
pub struct ForgetRecentRead {
    pub index: usize,
}

/// Whether Open PR… is offered: the provider opens links, and on GitLab or
/// Pushin only once that provider's connection is ready. Until then the
/// transport is boot's GitHub placeholder, and a sheet keeps the provider it
/// opened with, so it would read and fetch through the wrong one. GitHub
/// keeps today's behaviour: the placeholder is GitHub on the configured host.
pub(crate) fn open_pr_offered(
    opens_links: bool,
    configured: prmarmot_local::config::ProviderKind,
    setup: &SetupStatus,
) -> bool {
    opens_links
        && (configured == prmarmot_local::config::ProviderKind::Github
            || *setup == SetupStatus::Ready)
}

fn search_placeholder(mode: Mode, noun: RequestNoun) -> &'static str {
    match mode {
        Mode::AllOpen => noun.choose("Filter open PRs…", "Filter open MRs…"),
        Mode::Authored | Mode::Review => noun.choose("Filter loaded PRs…", "Filter loaded MRs…"),
    }
}
/// Chips (`label:`, `author:`, `repo:`, `is:`) the search box holds at most.
const MAX_FILTER_CHIPS: usize = 8;

fn scope_label(scope: &BoardScope, words: PickerWords) -> String {
    match scope {
        BoardScope::AllRepositories => words.all.to_owned(),
        BoardScope::Repository(repo) => repo.clone(),
    }
}

fn scope_from_label(label: &str) -> BoardScope {
    if PickerWords::is_all(label) {
        BoardScope::AllRepositories
    } else {
        BoardScope::Repository(label.to_owned())
    }
}

/// Startup decisions resolved in `main` (CLI + env + config file).
pub struct Launch {
    pub theme: ThemePref,
    pub refresh: Duration,
    /// Repo-picker entries; the active repo is always among them.
    pub repos: Vec<String>,
    pub pinned_repos: Vec<String>,
    pub automatic_update_checks: bool,
    pub update_paths: crate::config::UpdatePaths,
    pub update_failure: Option<String>,
    /// What the settings ignored: the whole file, or single values.
    pub config_warnings: crate::config::ConfigWarnings,
    /// `section_order` from the file.
    pub section_order: SectionOrder,
    /// `[[saved_filters]]` from the file, in order.
    pub saved_filters: Vec<prmarmot_core::saved_filter::SavedFilter>,
    /// `[collapsed_sections]` from the file, per view.
    pub collapsed: CollapsedSections,
    /// `[sort]` from the file, per view.
    pub sorts: ViewSorts,
    /// `details_position` from the file.
    pub details_position: DetailsPosition,
    /// `reader_layout = "split"` from the file.
    pub reader_split: bool,
    /// Settings → Reading changes: colouring, resolved threads, comments.
    pub reader_syntax: bool,
    pub reader_resolved: bool,
    pub reader_comments: prmarmot_local::config::ReaderComments,
}

/// Settings' comments choice as the reader's own mode.
pub(crate) fn comments_from(
    choice: prmarmot_local::config::ReaderComments,
) -> crate::reader::Comments {
    use prmarmot_local::config::ReaderComments;
    match choice {
        ReaderComments::Expanded => crate::reader::Comments::Expanded,
        ReaderComments::Collapsed => crate::reader::Comments::Collapsed,
        ReaderComments::Hidden => crate::reader::Comments::Hidden,
    }
}

/// The right-hand Details panel's width (the iPad's inspector is 360–400 pt).
pub(crate) const DETAILS_PANEL_WIDTH: f32 = 360.;
/// The label column of its rows: "Requested reviewers" on one line.
const DETAILS_LABEL_WIDTH: f32 = 124.;

/// Which sections each view shows collapsed, keyed by the
/// `[collapsed_sections]` view names; bounded by the four views.
pub type CollapsedSections = HashMap<&'static str, Vec<SectionKind>>;

/// Every view's collapsed sections as the file says.
pub fn collapsed_from(file: &prmarmot_local::config::FileConfig) -> CollapsedSections {
    prmarmot_local::config::COLLAPSE_VIEWS
        .into_iter()
        .map(|view| (view, prmarmot_local::config::collapsed_sections(file, view)))
        .collect()
}

/// The order inside each section, per `[collapsed_sections]` view name; a
/// view left out lists the longest wait first. Bounded by the four views.
pub type ViewSorts = HashMap<&'static str, Sort>;

/// Every view's `[sort]` as the file says.
pub fn sorts_from(file: &prmarmot_local::config::FileConfig) -> ViewSorts {
    prmarmot_local::config::COLLAPSE_VIEWS
        .into_iter()
        .map(|view| (view, prmarmot_local::config::view_sort(file, view)))
        .collect()
}

/// Persist the current window size so the next launch opens the same way.
/// Only the plain-windowed size — maximized/fullscreen store their restore
/// size, which is what we'd want back anyway.
pub(crate) fn save_window_size(window: &Window) {
    let (gpui::WindowBounds::Windowed(bounds)
    | gpui::WindowBounds::Maximized(bounds)
    | gpui::WindowBounds::Fullscreen(bounds)) = window.window_bounds();
    crate::config::persist_window(bounds.size.width.into(), bounds.size.height.into());
}

/// One choice of the open snooze dialog: the condition it sets on each row,
/// or the cancel.
enum SnoozePick {
    Set(
        std::rc::Rc<
            dyn Fn(&prmarmot_core::board::BoardRow) -> crate::attention_state::SnoozeCondition,
        >,
    ),
    Cancel,
}

impl SnoozePick {
    fn set(
        condition: impl Fn(&prmarmot_core::board::BoardRow) -> crate::attention_state::SnoozeCondition
            + 'static,
    ) -> Self {
        Self::Set(std::rc::Rc::new(condition))
    }
}

/// The snooze dialog's choices for `rows`, in core's order
/// ([`crate::attention_state::snooze_offers`], which the iPad offers by too),
/// then Cancel snooze when `cancel`. `waiting` is one row's "Waiting on …"
/// label and condition, when the author is someone else.
fn snooze_picks(
    rows: &[prmarmot_core::board::BoardRow],
    waiting: Option<(String, crate::attention_state::SnoozeCondition)>,
    cancel: bool,
) -> Vec<(String, SnoozePick)> {
    use crate::attention_state::{
        snooze_offers, until_tomorrow_local, AttentionState, SnoozeCondition, SnoozeOffer,
        SNOOZE_CANCEL, SNOOZE_ONE_HOUR, SNOOZE_REVIEW_AGAIN, SNOOZE_UNTIL_TOMORROW,
        SNOOZE_WAITING_CI,
    };
    let mut waiting = waiting;
    let mut picks: Vec<(String, SnoozePick)> = snooze_offers(rows, waiting.is_some())
        .into_iter()
        .filter_map(|offer| {
            Some(match offer {
                SnoozeOffer::OneHour => (
                    SNOOZE_ONE_HOUR.into(),
                    SnoozePick::set(|_| SnoozeCondition::Until {
                        deadline: Utc::now() + ChronoDuration::hours(1),
                    }),
                ),
                SnoozeOffer::UntilTomorrow => (
                    SNOOZE_UNTIL_TOMORROW.into(),
                    SnoozePick::set(|_| SnoozeCondition::Until {
                        deadline: until_tomorrow_local(Utc::now()),
                    }),
                ),
                SnoozeOffer::WaitingCi => (
                    SNOOZE_WAITING_CI.into(),
                    SnoozePick::set(AttentionState::waiting_ci),
                ),
                SnoozeOffer::ReviewAgain => (
                    SNOOZE_REVIEW_AGAIN.into(),
                    SnoozePick::set(AttentionState::review_again),
                ),
                SnoozeOffer::WaitingOnAuthor => {
                    let (label, condition) = waiting.take()?;
                    (label, SnoozePick::set(move |_| condition.clone()))
                }
            })
        })
        .collect();
    if cancel {
        picks.push((SNOOZE_CANCEL.into(), SnoozePick::Cancel));
    }
    picks
}

/// The open snooze dialog: its rows and its choices, in button order, so a
/// digit key picks one as its button would.
struct SnoozeDialog {
    rows: Vec<prmarmot_core::board::BoardRow>,
    picks: Vec<(String, SnoozePick)>,
}

/// What the board's provider can serve, which decides what the filter row,
/// its menus, the sheet, Settings and the picker offer: the connection's
/// own (`connected`), or before the first connection, when the transport
/// is still a GitHub placeholder, the configured provider's.
fn board_capabilities(
    connected: Option<prmarmot_core::provider::Capabilities>,
    configured: prmarmot_local::config::ProviderKind,
) -> prmarmot_core::provider::Capabilities {
    use prmarmot_core::provider::Capabilities;
    use prmarmot_local::config::ProviderKind;
    connected.unwrap_or(match configured {
        ProviderKind::Gitlab => Capabilities::GITLAB,
        ProviderKind::Pushin => Capabilities::PUSHIN,
        ProviderKind::Github | ProviderKind::Unsupported => Capabilities::GITHUB,
    })
}

/// Whether the board reads descriptions (the overview, `i`): the
/// connection's answer once connected; before that the transport is a
/// GitHub placeholder, so the configured provider's: GitHub and GitLab read
/// them, Pushin does not (an unsupported provider never connects).
fn board_reads_descriptions(
    connected: Option<bool>,
    configured: prmarmot_local::config::ProviderKind,
) -> bool {
    use prmarmot_local::config::ProviderKind;
    connected.unwrap_or(matches!(
        configured,
        ProviderKind::Github | ProviderKind::Gitlab
    ))
}

/// Whether the board reads changes, for the shortcut sheet: the
/// connection's answer once connected; before that the configured
/// provider's (GitHub and GitLab have a reader, Pushin none; an unsupported
/// provider never connects), not the GitHub placeholder's.
fn board_reads_changes(
    connected: Option<bool>,
    configured: prmarmot_local::config::ProviderKind,
) -> bool {
    use prmarmot_local::config::ProviderKind;
    connected.unwrap_or(matches!(
        configured,
        ProviderKind::Github | ProviderKind::Gitlab
    ))
}

/// A Settings draft survives moving between its dialog and the board preview.
/// Cancel restores the live look and appearance captured when Settings opened.
struct SettingsSession {
    view: Entity<crate::settings::SettingsView>,
    look: crate::skin::Look,
    theme: ThemePref,
    return_focus: Option<FocusHandle>,
}

type Reader = (Entity<crate::reader::ReaderView>, gpui::Subscription);

pub struct RootView {
    /// The open diff reader, shown in place of the board; `None` on the
    /// board. Dropping it releases everything the reader held.
    reader: Option<Reader>,
    links: links::Links,
    /// The reader's modal belongs to the diff, not to one connection's loads.
    reader_description: Option<(gpui_component::dialog::DialogId, gpui::ScrollHandle)>,
    /// The board row the open reader came from, by stable ID.
    reader_row: Option<String>,
    /// The open PR overview, shown in place of the board (under an open
    /// reader); `None` on the board.
    overview: Option<overview::OverviewPage>,
    /// Descriptions read for Details and the overview, and their load rule.
    descriptions: overview::Descriptions,
    /// Pictures shared by the Overview and the reader's Description sheet.
    media: Entity<crate::reader::media::MediaCache>,
    conversations: conversation::Conversations,
    /// The description's and the overview's own controls, for the keyboard
    /// (each a tab stop) and for the scenes that drive it.
    overview_keys: overview::Keys,
    /// The account the open reader was opened under: its place is saved
    /// there or nowhere (R46).
    reader_account: Option<prmarmot_core::attention::SnapshotNamespace>,
    /// Unified or Split, kept for the next reader this run.
    reader_mode: gpui_component::diff::DiffMode,
    /// Settings → Reading changes, for the next reader (syntax also for the
    /// open one).
    reader_syntax: bool,
    reader_resolved: bool,
    reader_comments: crate::reader::Comments,
    state: Entity<AppState>,
    table: Entity<TableState<BoardTableDelegate>>,
    repo_select: Entity<SelectState<RepoList>>,
    /// The board's own picker while it waits for a repository to be
    /// chosen; built the first time it does.
    choose_select: Option<Entity<SelectState<RepoList>>>,
    /// Whether the pickers' lists were last built with the All row.
    picker_all: bool,
    /// The repositories the picker lists after All repositories:
    /// configured, discovered and current, in its order.
    repo_names: Vec<String>,
    /// The picker action chosen (Refresh repositories), taken when the
    /// picker confirms.
    repo_action: Rc<Cell<Option<RepoAction>>>,
    /// Why the last discovery failed, for the footer's Retry repositories.
    repo_error: Option<String>,
    configured_repos: Vec<String>,
    pinned_repos: Vec<String>,
    search_open: bool,
    discovering_repos: bool,
    /// Discovery has run once (or is running); later runs are the picker's
    /// Refresh repositories and the footer's Retry repositories.
    repos_discovered: bool,
    repo_status: String,
    /// "N repositories" after discovery: the heading over the picker's
    /// Refresh repositories, and what the footer's status text is skipped
    /// for when it says the same.
    repo_count: String,
    search: Entity<InputState>,
    /// The view the search box's placeholder was last written for.
    placeholder_mode: Mode,
    /// The (view, all repositories) the menu bar was last built for.
    menus_for: Option<MenuKey>,
    /// The words typed in the search box.
    filter_text: String,
    /// The search box's chips, ANDed with the typed words.
    filter_chips: Vec<FilterChip>,
    visible_count: usize,
    excluded_unknown_conflicts: usize,
    details_open: bool,
    /// Details' scroll, read to say when its fields go on below the pane.
    details_scroll: gpui::ScrollHandle,
    /// The snooze dialog while it is open; `None` otherwise.
    snooze_dialog: Option<SnoozeDialog>,
    settings: Option<SettingsSession>,
    focus_handle: FocusHandle,
    seen_generation: u64,
    theme_pref: ThemePref,
    refresh: Duration,
    refresh_task: Option<gpui::Task<()>>,
    feedback: Option<SharedString>,
    feedback_task: Option<gpui::Task<()>>,
    /// After Done reading: what left Continue and Recent reads, with its
    /// Undo, until it is used, dismissed or replaced, or a reader opens.
    done_notice: Option<DoneNotice>,
    /// Selected PR per queue, keyed by stable identity (URL), restored on
    /// switch-back so a queue keeps its place (critique #1). Stored by URL —
    /// NOT display index — so a background refresh that inserts/removes/reorders
    /// rows can never silently reselect a different PR or a header. Bounded by
    /// the number of modes.
    selections: HashMap<QueueKey, String>,
    /// Set on a queue switch (a view or a repository) and consumed by the
    /// generation observer once the switched rows land, so selection restore
    /// happens after the rows exist.
    pending_restore: Option<QueueKey>,
    /// Last real (non-header) selected row, so header bounces know which way
    /// the caret was travelling. Reset on any queue/repo switch.
    last_selected: usize,
    /// Where a ⇧-click or ⇧↑/↓ range starts: the row of the last plain or
    /// ⌘ select. Reset with the selection.
    selection_anchor: Option<usize>,
    /// The current responsive width bucket, updated on window resize.
    width_class: TableWidthClass,
    /// Last-seen viewport width (px), the basis for the elastic Title/Note split.
    viewport_width: f32,
    /// The header count slot's width with the picker at full width, as the
    /// last layout found it (`chrome::fit_header`).
    header_room: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    /// The last page drawn and the actual top of its table, including any
    /// extra status line or stale-data notice above it.
    table_top: Rc<Cell<Option<(u64, Pixels)>>>,
    /// Whether the filter row was compact when last drawn (it comes back
    /// wide only with room to spare).
    tools_compact: Cell<bool>,
    /// The saved filters' labels as the wide filter row last fitted them,
    /// shortened to fit (`saved_filters::fit_labels`); `None` when the row
    /// went compact.
    saved_labels: std::cell::RefCell<Option<Vec<String>>>,
    /// Whether the wide row's Save filter… shows its text; it gives it up
    /// before a saved name is shortened.
    save_labelled: Cell<bool>,
    /// The bottom Details bar's title slot, as the last layout found it.
    detail_bar_room: Rc<Cell<Option<f32>>>,
    /// Whether the bottom Details bar has room for the heading and its label
    /// chips whole; otherwise the chips are a row of the pane (Amp, hub 1562
    /// 2a). Worked out each frame before the pane is drawn.
    detail_chips_in_bar: bool,
    /// Whether the bottom bar's heading fits whole; when it must elide it is
    /// plain text, not selectable (Amp, hub 1562 2b).
    detail_title_whole: bool,
    /// Manually-resized column widths, remembered per (queue, width class) so a
    /// background refresh or a same-class window resize can't reset a layout the
    /// user dragged. Bounded by construction: 3 views × 4 classes × 2 scopes
    /// = 24 entries.
    col_overrides: HashMap<(Mode, TableWidthClass, bool), Vec<Pixels>>,
    /// Measured Title, Note and number widths of the shown rows, with the display
    /// version they were measured at; `None` until measured or after a look
    /// change (the weight they are measured at changes with the skin).
    content_need: Option<(u64, crate::table::ContentNeed, f32)>,
    /// Whether a row the header's "need you" counts carries the danger tone,
    /// for the Glacier badge's colour.
    needs_you_danger: bool,
    changed_only: bool,
    /// The Needs you quick filter: only the rows the header counts as "need
    /// you". Like Changed, it holds across views.
    needs_you_only: bool,
    /// Which sections each view shows collapsed (`[collapsed_sections]`).
    collapsed: CollapsedSections,
    /// Where Details opens (`details_position`, Settings).
    details_position: DetailsPosition,
    /// The order inside each section, per view (`[sort]`): Recent first in
    /// every view, Smallest first in the Review queue, one at a time.
    sorts: ViewSorts,
    /// The order sections come in, in every view (`section_order`, Settings).
    section_order: SectionOrder,
    /// Saved filters, as the file holds them: buttons after Approved.
    saved_filters: Vec<prmarmot_core::saved_filter::SavedFilter>,
    /// The quick filters' and the header's numbers over the loaded rows,
    /// counted in `sync_table`, not per frame.
    counts: QuickCounts,
    suppress_ack_for: Option<String>,
    /// The update check and the update it may offer (`app/updates.rs`).
    updates: updates::Updates,
    config_warnings: crate::config::ConfigWarnings,
    notification_help_shown: bool,
    /// Delivered notifications whose click is awaited, oldest first, at most
    /// [`crate::platform::MAX_NOTIFICATION_WAITERS`]: dropping a wait cancels
    /// it and leaves the notification in Notification Center.
    #[cfg(target_os = "macos")]
    notification_clicks: std::collections::VecDeque<gpui::Task<()>>,
    /// The sign-in screen shown when neither a stored token nor `gh` works.
    onboarding: Entity<crate::onboarding::OnboardingView>,
}

/// A dialog's way back: the root view, asked at close where focus belongs.
#[derive(Clone)]
pub(crate) struct ReturnFocus(gpui::WeakEntity<RootView>);

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The window and the Open PR… sheet it last opened, for the headless
    /// shots.
    pub(crate) static SHOTS_OPEN_PR: std::cell::RefCell<
        Option<(gpui::WeakEntity<RootView>, gpui::WeakEntity<open_pr::OpenPrSheet>)>,
    > = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// Laid-out bounds of the elements a probe marks, by name, from the last
    /// frame (headless shots: layout state, not pixels).
    pub(crate) static SHOTS_BOUNDS: std::cell::RefCell<
        std::collections::HashMap<&'static str, gpui::Bounds<gpui::Pixels>>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The font size each Overview paragraph was laid out with, by its id
    /// (headless shots: what the text inherits, not what was asked for).
    pub(crate) static SHOTS_TEXT_SIZE: std::cell::RefCell<
        std::collections::HashMap<String, f32>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// In the headless shots, a child that records the font size its parent's
/// text is drawn at under `key`, for the Overview's description only.
#[allow(unused_variables)]
pub(crate) fn shots_text_size(key: &str) -> Option<AnyElement> {
    #[cfg(all(test, feature = "shots"))]
    {
        if !key.starts_with("overview-md-") {
            return None;
        }
        let key = key.to_owned();
        Some(
            gpui::canvas(
                move |_, window, _| {
                    let size =
                        f32::from(window.text_style().font_size.to_pixels(window.rem_size()));
                    SHOTS_TEXT_SIZE.with(|map| map.borrow_mut().insert(key, size));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }
    #[cfg(not(all(test, feature = "shots")))]
    {
        None
    }
}

/// In the headless shots, a child that records its parent's laid-out
/// bounds under `key` (the parent must be `relative`); nothing elsewhere.
#[allow(unused_variables)]
pub(crate) fn shots_probe(key: &'static str) -> Option<AnyElement> {
    #[cfg(all(test, feature = "shots"))]
    {
        Some(
            gpui::canvas(
                move |bounds, _, _| {
                    SHOTS_BOUNDS.with(|map| map.borrow_mut().insert(key, bounds));
                },
                |_, _, _, _| {},
            )
            // At the border box's corner, not after the padding.
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }
    #[cfg(not(all(test, feature = "shots")))]
    {
        None
    }
}

/// Note that the control `key` was drawn this frame, for the headless
/// shots; nothing in other builds.
pub(crate) fn shots_drawn(key: &'static str) {
    #[cfg(all(test, feature = "shots"))]
    SHOTS_DRAWN.with(|drawn| {
        drawn.borrow_mut().insert(key);
    });
    #[cfg(not(all(test, feature = "shots")))]
    let _ = key;
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    pub(crate) static SHOTS_LOADING: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The controls drawn since the set was last cleared.
    pub(crate) static SHOTS_DRAWN: std::cell::RefCell<std::collections::BTreeSet<&'static str>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
    /// The Details facts last drawn: label and value.
    pub(crate) static SHOTS_DETAIL: std::cell::RefCell<Vec<(Option<&'static str>, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The shortcut sheet last opened: each line under its heading.
    pub(crate) static SHOTS_SHEET: std::cell::RefCell<Vec<(Option<&'static str>, String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The board window's view, for the headless shots.
    pub(crate) static SHOTS_ROOT: std::cell::RefCell<Option<gpui::WeakEntity<RootView>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, feature = "shots"))]
impl RootView {
    /// A row's menu entry, chosen as its row does.
    pub(crate) fn shots_row_action(
        &mut self,
        pr_id: &str,
        action: crate::table::RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_action(pr_id, action, window, cx);
    }

    /// Switch the board to `scope`, as the repository picker does.
    pub(crate) fn shots_select_scope(
        &mut self,
        scope: prmarmot_core::board::BoardScope,
        cx: &mut Context<Self>,
    ) {
        self.select_scope(scope, cx);
    }

    /// The board's Done reading notice, if one is up.
    pub(crate) fn shots_done_notice(&self) -> Option<String> {
        self.done_notice
            .as_ref()
            .map(|notice| notice.text.to_string())
    }

    /// The notice's Undo, as its button does.
    pub(crate) fn shots_undo_done(&mut self, cx: &mut Context<Self>) {
        self.undo_done_reading(cx);
    }

    /// What a Disconnect does once the files are gone, at once: requests
    /// already asked for are still out.
    pub(crate) fn shots_forget_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.shots_forget_account();
            cx.notify();
        });
        self.forget_account(window, cx);
    }

    pub(crate) fn shots_show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_config(window, cx);
    }

    /// The open Settings dialog's view.
    pub(crate) fn shots_settings_view(&self) -> Option<Entity<crate::settings::SettingsView>> {
        self.settings.as_ref().map(|session| session.view.clone())
    }

    /// The value the header's repository picker holds.
    pub(crate) fn shots_picker_value(&self, cx: &App) -> Option<String> {
        self.repo_select.read(cx).selected_value().cloned()
    }

    /// Point the board at another forge's configuration, as a config with
    /// that provider does: its noun and words follow.
    pub(crate) fn shots_set_provider(
        &mut self,
        provider: prmarmot_local::config::ProviderKind,
        cx: &mut Context<Self>,
    ) {
        self.onboarding
            .update(cx, |onboarding, _| onboarding.shots_set_provider(provider));
    }

    /// [`Self::shots_set_provider`], then the words a board built for that
    /// provider starts with, which the app sets once at boot: the picker's
    /// name for the scope and the search field's placeholder. In the app the
    /// provider never changes after boot, so nothing else redraws them.
    pub(crate) fn shots_boot_as(
        &mut self,
        provider: prmarmot_local::config::ProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shots_set_provider(provider, cx);
        self.sync_repo_list(window, cx);
        let (mode, noun) = (self.placeholder_mode, self.noun(cx));
        self.search.update(cx, |input, cx| {
            input.set_placeholder(search_placeholder(mode, noun), window, cx)
        });
        cx.notify();
    }

    /// Whether the menu bar was last built with Open PR… enabled: the
    /// value `set_app_menus` received, since a headless run draws no menu.
    pub(crate) fn shots_menu_offers_open(&self) -> Option<bool> {
        self.menus_for.as_ref().map(|menus| menus.4 .1)
    }

    /// Whether the menu bar was last built with Read Selected PR's Overview
    /// enabled.
    pub(crate) fn shots_menu_offers_overview(&self) -> Option<bool> {
        self.menus_for.as_ref().map(|menus| menus.4 .2)
    }

    /// Whether Details is open.
    pub(crate) fn shots_details_open(&self) -> bool {
        self.details_open
    }

    /// The selected real row's id; none for a header or nothing.
    pub(crate) fn shots_selected_id(&self, cx: &App) -> Option<String> {
        self.selected_row(cx).map(|row| row.id)
    }

    /// Whether Open PR… is offered now, at every entry point.
    pub(crate) fn shots_opens_links(&self, cx: &App) -> bool {
        self.opens_links(cx)
    }

    /// Open Details beside or below the board, as Space does.
    pub(crate) fn shots_open_details(&mut self, cx: &mut Context<Self>) {
        self.set_details_open(true, cx);
        cx.notify();
    }

    /// Close Details, as Esc does.
    pub(crate) fn shots_close_details(&mut self, cx: &mut Context<Self>) {
        self.set_details_open(false, cx);
        cx.notify();
    }

    /// Read overview, as Details' link does.
    pub(crate) fn shots_open_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_overview(window, cx);
    }

    /// Back to board, as the overview's button and Esc do.
    pub(crate) fn shots_close_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overview(window, cx);
    }

    /// The board row the open reader came from.
    pub(crate) fn shots_reader_row(&self) -> Option<String> {
        self.reader.as_ref().and(self.reader_row.clone())
    }

    pub(crate) fn shots_overview_open(&self) -> Option<String> {
        self.overview.as_ref().map(|page| page.row_id.clone())
    }

    /// Where the keyboard is, by name: the board's table, the overview page,
    /// one of the description's or the overview's controls, or "elsewhere".
    pub(crate) fn shots_focused(&self, window: &Window, cx: &App) -> &'static str {
        let keys = &self.overview_keys;
        if keys.read_overview.is_focused(window) {
            "read-overview"
        } else if keys.facts.is_focused(window) {
            "facts"
        } else if keys.conversation.is_focused(window) {
            "conversation"
        } else if keys.retry.is_focused(window) {
            "retry"
        } else if keys.kept_retry.is_focused(window) {
            "kept-retry"
        } else if keys.jump.is_focused(window) {
            "jump"
        } else if keys.load_earlier.is_focused(window) {
            "load-earlier"
        } else if keys.conversation_retry.is_focused(window) {
            "conversation-retry"
        } else if keys.earlier_retry.is_focused(window) {
            "earlier-retry"
        } else if keys.arrived_entry.is_focused(window) {
            "arrived-entry"
        } else if self.table.focus_handle(cx).is_focused(window) {
            "table"
        } else if crate::reader::media::SHOTS_FOCUS.with(|pictures| {
            pictures
                .borrow()
                .values()
                .any(|handle| handle.is_focused(window))
        }) {
            "picture"
        } else if self
            .overview
            .as_ref()
            .is_some_and(|page| page.focus.is_focused(window))
        {
            "overview"
        } else {
            "elsewhere"
        }
    }

    /// Give the board's table the keyboard, as a click on a row does.
    pub(crate) fn shots_focus_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.table.focus_handle(cx).focus(window, cx);
    }

    /// Whether the overview's facts are open.
    /// This window's pictures.
    pub(crate) fn shots_media(&self) -> Entity<crate::reader::media::MediaCache> {
        self.media.clone()
    }

    /// How far down the overview page is scrolled, in points.
    pub(crate) fn shots_overview_scroll(&self) -> Option<f32> {
        self.overview
            .as_ref()
            .map(|page| -f32::from(page.scroll.offset().y))
    }

    /// Scroll the overview page `down` points, as the wheel does.
    pub(crate) fn shots_scroll_overview(&mut self, down: f32, cx: &mut Context<Self>) {
        if let Some(page) = self.overview.as_ref() {
            page.scroll.set_offset(gpui::point(px(0.), px(-down)));
        }
        cx.notify();
    }

    pub(crate) fn shots_overview_facts_open(&self) -> Option<bool> {
        self.overview.as_ref().map(|page| page.facts_open)
    }

    /// Open or close the overview's facts, as their disclosure does.
    pub(crate) fn shots_overview_facts(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(page) = self.overview.as_mut() {
            page.facts_open = open;
        }
        cx.notify();
    }

    /// What Details or the overview shows for the description of `row_id`.
    pub(crate) fn shots_description(
        &self,
        row_id: &str,
        cx: &App,
    ) -> prmarmot_core::reader::description::Shown {
        let state = self.state.read(cx);
        match state.rows.iter().find(|row| row.id == row_id) {
            // What the person sees: the pause said while it lasts.
            Some(row) => self.description_shown(row, cx),
            None => prmarmot_core::reader::description::Shown::Idle,
        }
    }

    /// Try again, as the failed description's link does.
    pub(crate) fn shots_retry_description(&mut self, cx: &mut Context<Self>) {
        self.retry_description(cx);
    }

    /// Turn Filters' choices on, as their menu does.
    pub(crate) fn shots_quick_filters(
        &mut self,
        filters: &[QuickFilter],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for filter in filters {
            self.toggle_quick_filter(*filter, window, cx);
        }
        cx.notify();
    }

    /// Choose an order, as Sort's menu does.
    pub(crate) fn shots_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.set_sort(sort, cx);
        cx.notify();
    }

    /// The Agents pill's tooltip as the filter row draws it.
    pub(crate) fn shots_agent_tooltip(&self, cx: &App) -> String {
        self.agent_tooltip(self.offers(cx), self.noun(cx))
    }

    /// The search terms the board calls unavailable on this provider.
    pub(crate) fn shots_unavailable_terms(&self, cx: &App) -> Vec<&'static str> {
        self.unavailable_filter_terms(cx)
    }

    /// How many of Filters' choices are on.
    pub(crate) fn shots_filters_on(&self) -> usize {
        quick_filters_on(&self.filter_chips)
    }

    /// Whether the bottom Details bar drew the label chips beside the
    /// heading.
    pub(crate) fn shots_detail_chips_in_bar(&self) -> (bool, bool) {
        (self.detail_chips_in_bar, self.detail_title_whole)
    }

    /// Discovery failed with `err`, as a refused `user/repos` does.
    pub(crate) fn shots_discovery_failed(&mut self, err: &str, cx: &mut Context<Self>) {
        self.discovery_failed(err.to_owned(), cx);
        cx.notify();
    }

    /// The repository picker's rows, by section heading.
    /// Choose one of the picker's actions, as its row does.
    pub(crate) fn shots_repo_action(
        &mut self,
        action: RepoAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_repo_action(action, window, cx);
        cx.notify();
    }

    /// Whether discovery is running, and why it last failed.
    pub(crate) fn shots_discovery(&self) -> (bool, Option<String>) {
        (self.discovering_repos, self.repo_error.clone())
    }

    /// The picker's status line as the footer draws it.
    pub(crate) fn shots_repo_status(&self) -> String {
        self.repo_status.to_string()
    }

    pub(crate) fn shots_repo_outline(&self, cx: &App) -> Vec<(Option<String>, Vec<String>)> {
        self.repo_list(cx).outline()
    }

    /// Scroll Details to its last line, as the pane's own scrolling does.
    pub(crate) fn shots_details_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.details_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Open board Search and type `text` into it, as a person would.
    pub(crate) fn shots_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx);
        // As the field's own Enter does: finished filters become chips.
        let (chips, rest) = take_filter_chips(text, true);
        for chip in chips {
            self.add_filter_chip(chip, cx);
        }
        self.search
            .update(cx, |search, cx| search.set_value(rest.clone(), window, cx));
        self.filter_text = rest;
        self.sync_table(cx);
        cx.notify();
    }

    /// Whether the filter row was compact when last drawn.
    pub(crate) fn shots_tools_compact(&self) -> bool {
        self.tools_compact.get()
    }

    /// Whether the wide row's Save filter… showed its text when last drawn.
    pub(crate) fn shots_save_labelled(&self) -> bool {
        self.save_labelled.get()
    }

    /// The compact Filters menu's quick and saved entries, as written, and
    /// whether each is checked.
    pub(crate) fn shots_filters_menu(&self, cx: &App) -> Vec<(String, bool)> {
        self.filters_menu_entries(cx)
            .into_iter()
            .filter_map(|entry| match entry {
                chrome::FiltersEntry::Quick { text, checked, .. }
                | chrome::FiltersEntry::Saved { text, checked, .. } => Some((text, checked)),
                chrome::FiltersEntry::Group(_) => None,
            })
            .collect()
    }

    /// The compact Filters menu's saved-filter entries, as written.
    pub(crate) fn shots_saved_menu(&self, cx: &App) -> Vec<String> {
        self.filters_menu_entries(cx)
            .into_iter()
            .filter_map(|entry| match entry {
                chrome::FiltersEntry::Saved { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// The row's quick filters as they stand: Stale, Agents, Approved,
    /// Snoozed shown, Recent first.
    pub(crate) fn shots_quick_state(&self, cx: &App) -> [bool; 5] {
        let state = self.state.read(cx);
        [
            self.stale_filtering(),
            self.agent_filtering(),
            self.approved_filtering(),
            !self.collapsed_here(state).contains(&SectionKind::Snoozed),
            self.sort_here(state) == Sort::Updated,
        ]
    }

    /// Lay the window out `width` pt wide, as a resize would: a headless
    /// window cannot be resized, so the width the app fits to is set.
    pub(crate) fn shots_fit_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.viewport_width = width;
        cx.notify();
    }

    /// The empty board's sentence when the search matches nothing.
    pub(crate) fn shots_no_match_text(&self, cx: &App) -> String {
        self.no_match_text(cx)
    }

    /// Remove search chip `index`, as its own × does.
    pub(crate) fn shots_remove_chip(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_filter_chip(index, window, cx);
        cx.notify();
    }

    /// Search as the person left it: whether the field has the keyboard,
    /// its text, the caret's offset and the chips.
    pub(crate) fn shots_search_state(
        &self,
        window: &Window,
        cx: &App,
    ) -> (bool, String, usize, usize) {
        let field = self.search.read(cx);
        (
            self.search.focus_handle(cx).is_focused(window),
            field.value().to_string(),
            field.cursor(),
            self.filter_chips.len(),
        )
    }

    /// Type `text` into board Search, then take its Open PR… route.
    pub(crate) fn shots_route(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_value(text.to_owned(), window, cx)
        });
        self.open_pr_route(window, cx);
    }

    /// The open reader itself.
    pub(crate) fn shots_reader(&self) -> Option<Entity<crate::reader::ReaderView>> {
        self.reader.as_ref().map(|(reader, _)| reader.clone())
    }

    /// The open reader's PR and the board row it returns to.
    pub(crate) fn shots_reading(
        &self,
        cx: &App,
    ) -> Option<(String, u64, Option<String>, Option<&'static str>)> {
        let (reader, _) = self.reader.as_ref()?;
        let reader = reader.read(cx);
        let target = reader.target();
        Some((
            target.repo.clone(),
            target.number,
            self.reader_row.clone(),
            reader.shots_pull_state(),
        ))
    }
}

impl ReturnFocus {
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        let view = self.0.clone();
        // Deferred: a dialog can close from inside the root view's own update,
        // where reading it would panic.
        window.defer(cx, move |window, cx| {
            if let Some(view) = view.upgrade() {
                let target = view.read(cx).focus_target(cx);
                target.focus(window, cx);
            }
        });
    }
}

impl RootView {
    pub fn new(
        state: Entity<AppState>,
        launch: Launch,
        auth: prmarmot_local::config::AuthSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Ordinary quit flushes the open reader's place (R38).
        cx.on_app_quit(|this: &mut Self, cx| {
            this.media.update(cx, |media, cx| media.stop_video(cx));
            this.leave_reading(true, cx);
            async {}
        })
        .detach();
        // Override the table's Escape-to-clear-selection only while details is open.
        cx.bind_keys([KeyBinding::new(
            "escape",
            CloseDetails,
            Some("PrmarmotDetails > DataTable"),
        )]);
        let mode = state.read(cx).mode;
        let all_repos = state.read(cx).scope.is_all();
        let noun = auth.provider.noun();
        // Size the columns to the window the moment we open, so the first frame
        // is already responsive (no default-width flash).
        let initial_width: f32 = window.viewport_size().width.into();
        let initial_class = TableWidthClass::from_width(initial_width);
        let table = Self::build_table(
            mode,
            all_repos,
            noun,
            initial_class,
            initial_width,
            window,
            cx,
        );
        let repo_action: Rc<Cell<Option<RepoAction>>> = Rc::default();
        let repo_names = launch.repos.clone();
        let repo_select = Self::build_repo_select(
            &state,
            PickerWords::for_provider(auth.provider),
            &repo_names,
            repo_action.clone(),
            window,
            cx,
        );
        let search = Self::build_search(mode, noun, window, cx);

        // Theme: apply the configured preference, and while in System mode
        // follow macOS appearance changes live.
        let theme_pref = launch.theme;
        theme_pref.apply(window, cx);
        let this_handle = cx.entity().downgrade();
        window
            .observe_window_appearance(move |window, cx| {
                if let Some(view) = this_handle.upgrade() {
                    if view.read(cx).theme_pref == ThemePref::System {
                        ThemePref::System.apply(window, cx);
                    }
                }
            })
            .detach();

        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                gpui_base::apply_system_reduce_motion(cx);
                crate::skin::Chrome::sync(window, cx);
                cx.notify();
            }
        })
        .detach();

        Self::observe_state(&state, window, cx);

        cx.subscribe(&table, |this, _table, event: &TableEvent, cx| match event {
            TableEvent::DoubleClickedRow(row_ix) => this.open_row(*row_ix, cx),
            TableEvent::SelectRow(row_ix) => {
                this.table
                    .update(cx, |table, _| table.delegate_mut().set_caret(Some(*row_ix)));
                this.on_select_row(*row_ix, cx);
                // View → Read Selected PR's Overview follows the selection.
                this.sync_menus(cx);
            }
            TableEvent::ClearSelection => {
                this.table
                    .update(cx, |table, _| table.delegate_mut().set_caret(None));
                this.clear_multi_selection(cx);
                this.sync_menus(cx);
            }
            TableEvent::ColumnWidthsChanged(widths) => {
                this.on_column_widths_changed(widths.clone(), cx)
            }
            _ => {}
        })
        .detach();

        // Rebuild columns when the window is resized (class change, or a
        // material change in the elastic Title/Note widths). Event-driven — no
        // timer, nothing animates.
        cx.observe_window_bounds(window, |this, window, cx| this.relayout(window, cx))
            .detach();

        // Arrow keys belong to the table's own key context.
        table.focus_handle(cx).focus(window, cx);

        #[cfg(feature = "perf")]
        crate::perf::start(window, cx);

        // The board is the app: closing its window (red traffic light, ⌘W)
        // quits, the same as `q`. Left running with no window, the refresh
        // ticker would die with the window and a Dock click would reopen
        // nothing (the app registers no reopen handler), leaving a live
        // process that does nothing until Quit from the Dock menu.
        window.on_window_should_close(cx, |window, cx| {
            save_window_size(window);
            cx.quit();
            true
        });

        Self::start_ticker(window, cx);
        Self::start_event_pump(state.read(cx).platform_event_signal(), window, cx);

        let onboarding = cx.new(|cx| crate::onboarding::OnboardingView::new(auth, window, cx));
        // A completed sign-in re-runs the setup check, which picks up the new
        // token and swaps the transport. A host typed in the Enterprise field
        // becomes the one the app connects to, now and after a restart.
        cx.subscribe(
            &onboarding,
            |this: &mut Self, _, signed_in: &crate::onboarding::SignedIn, cx| {
                this.state.update(cx, |state, cx| {
                    if state.connector().use_host(&signed_in.host) {
                        crate::config::persist_auth_host(&signed_in.host);
                    }
                    state.validate_setup(cx)
                });
            },
        )
        .detach();
        // The host alone, as soon as it is typed: a `gh auth login` for it
        // happens outside the app, and Retry then re-runs the setup check
        // for the host the app is pointed at — so point it there first.
        cx.subscribe(
            &onboarding,
            |this: &mut Self, _, chosen: &crate::onboarding::HostChosen, cx| {
                this.state.update(cx, |state, _| {
                    if state.connector().use_host(&chosen.host) {
                        crate::config::persist_auth_host(&chosen.host);
                    }
                });
            },
        )
        .detach();

        let mut this = Self {
            state,
            table,
            repo_select,
            choose_select: None,
            picker_all: true,
            repo_names,
            repo_action,
            repo_error: None,
            configured_repos: launch.repos,
            pinned_repos: launch.pinned_repos,
            search_open: false,
            placeholder_mode: mode,
            menus_for: None,
            discovering_repos: false,
            repos_discovered: false,
            repo_status: String::new(),
            repo_count: String::new(),
            search,
            filter_text: String::new(),
            filter_chips: Vec::new(),
            visible_count: 0,
            excluded_unknown_conflicts: 0,
            details_open: false,
            details_scroll: gpui::ScrollHandle::new(),
            snooze_dialog: None,
            settings: None,
            focus_handle: cx.focus_handle(),
            seen_generation: 0,
            theme_pref,
            refresh: launch.refresh,
            refresh_task: None,
            feedback: None,
            feedback_task: None,
            done_notice: None,
            selections: HashMap::new(),
            pending_restore: None,
            last_selected: 0,
            selection_anchor: None,
            width_class: initial_class,
            viewport_width: initial_width,
            header_room: Default::default(),
            table_top: Default::default(),
            tools_compact: Cell::new(false),
            saved_labels: Default::default(),
            save_labelled: Cell::new(true),
            detail_bar_room: Default::default(),
            detail_chips_in_bar: true,
            detail_title_whole: true,
            col_overrides: HashMap::new(),
            content_need: None,
            needs_you_danger: false,
            changed_only: false,
            needs_you_only: false,
            collapsed: launch.collapsed,
            details_position: launch.details_position,
            sorts: launch.sorts,
            section_order: launch.section_order,
            saved_filters: launch.saved_filters,
            counts: QuickCounts::default(),
            suppress_ack_for: None,
            updates: updates::Updates {
                automatic: launch.automatic_update_checks,
                paths: launch.update_paths,
                available: None,
                error: launch.update_failure,
                check_pending: false,
                check_task: None,
                manual: None,
            },
            config_warnings: launch.config_warnings,
            notification_help_shown: false,
            #[cfg(target_os = "macos")]
            notification_clicks: std::collections::VecDeque::new(),
            onboarding,
            reader: None,
            links: links::Links::default(),
            reader_description: None,
            reader_row: None,
            overview: None,
            descriptions: overview::Descriptions::default(),
            media: cx.new(|cx| crate::reader::media::MediaCache::new(cx)),
            conversations: conversation::Conversations::default(),
            overview_keys: overview::Keys::new(cx),
            reader_account: None,
            reader_syntax: launch.reader_syntax,
            reader_resolved: launch.reader_resolved,
            reader_comments: comments_from(launch.reader_comments),
            reader_mode: if launch.reader_split {
                gpui_component::diff::DiffMode::Split
            } else {
                gpui_component::diff::DiffMode::Unified
            },
        };
        if this.state.read(cx).attention_preferences.notifications {
            this.state.read(cx).check_notification_permission();
        }
        this.state.update(cx, |state, cx| state.validate_setup(cx));
        this.start_refresh_loop(cx);
        this.check_for_updates(cx);
        this.start_update_check_loop(cx);
        // The Overview draws the pictures this window's cache holds.
        cx.observe(&this.media, |_, _, cx| cx.notify()).detach();
        this
    }

    fn noun(&self, cx: &App) -> RequestNoun {
        // The transport starts as a GitHub placeholder until sign-in resolves.
        self.onboarding.read(cx).provider().noun()
    }

    /// Whether Open PR… is offered now, at every entry point (see
    /// [`open_pr_offered`]).
    pub(super) fn opens_links(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        open_pr_offered(
            state.offers_links(),
            self.onboarding.read(cx).provider(),
            &state.setup,
        )
    }

    /// Open the search bar with its text selected, so typing replaces it.
    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    /// Clear the words and chips and close the search box.
    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `set_value` emits no change event; update the filter here.
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.filter_text.clear();
        self.filter_chips.clear();
        self.search_open = false;
        self.sync_table(cx);
        self.table.focus_handle(cx).focus(window, cx);
    }

    /// Whether the board is filtered by the search box.
    fn filtering(&self) -> bool {
        !self.filter_text.trim().is_empty() || !self.filter_chips.is_empty()
    }

    /// The search as one line, chips first, for messages.
    fn filter_summary(&self) -> String {
        let chips = self
            .filter_chips
            .iter()
            .fold(String::new(), |query, chip| with_filter(&query, chip));
        format!("{chips} {}", self.filter_text.trim())
            .trim()
            .to_owned()
    }

    fn add_filter_chip(&mut self, chip: FilterChip, cx: &mut Context<Self>) {
        if self.filter_chips.iter().any(|held| held.same_as(&chip)) {
            return;
        }
        if self.filter_chips.len() >= MAX_FILTER_CHIPS {
            self.show_feedback(
                format!("Search holds at most {MAX_FILTER_CHIPS} filters"),
                cx,
            );
            return;
        }
        self.filter_chips.push(chip);
    }

    fn remove_filter_chip(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.filter_chips.len() {
            self.filter_chips.remove(index);
            // Unless you're typing, the keyboard goes back to the board, and
            // with nothing left the empty box goes away.
            if !self.search.focus_handle(cx).is_focused(window) {
                if !self.filtering() {
                    self.search_open = false;
                }
                self.table.focus_handle(cx).focus(window, cx);
            }
            self.sync_table(cx);
        }
    }

    /// The sections the view on screen shows collapsed.
    fn collapsed_here(&self, state: &AppState) -> &[SectionKind] {
        let view = collapse_view(state.mode, state.scope.is_all());
        self.collapsed
            .get(view)
            .map(Vec::as_slice)
            .unwrap_or(&DEFAULT_COLLAPSED)
    }

    /// The order inside each section of the view on screen: its saved sort
    /// when the view offers it, else the longest wait first.
    pub(super) fn sort_here(&self, state: &AppState) -> Sort {
        let view = collapse_view(state.mode, state.scope.is_all());
        self.sorts
            .get(view)
            .copied()
            .filter(|sort| sort.applies_to(state.mode))
            // A saved Smallest first reads as the default order where the
            // provider knows no size; the preference itself is kept.
            .filter(|sort| *sort != Sort::Smallest || state.transport.capabilities().change_size)
            .unwrap_or_default()
    }

    /// Turn `sort` on for the view on screen, or off (back to the longest
    /// wait) when it is already on, and remember it in `[sort]`. One sort is
    /// on at a time, so Recent first and Smallest first turn each other off.
    /// Sort's choice (Amp, hub 1562 3c): `sort` for the view on screen,
    /// remembered; choosing the order already in force does nothing.
    pub(super) fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if self.sort_here(state) == sort {
            return;
        }
        let view = collapse_view(state.mode, state.scope.is_all());
        self.sorts.insert(view, sort);
        crate::config::persist_sort(view, sort);
        self.sync_table(cx);
    }

    /// One of Filters' choices, as its pill would.
    pub(super) fn toggle_quick_filter(
        &mut self,
        filter: QuickFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match filter {
            QuickFilter::Stale => self.toggle_stale_filter(window, cx),
            QuickFilter::Agent => self.toggle_agent_filter(window, cx),
            QuickFilter::Approved => self.toggle_approved_filter(window, cx),
        }
    }

    pub(super) fn toggle_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let view = collapse_view(state.mode, state.scope.is_all());
        let next = if self.sort_here(state) == sort {
            Sort::Wait
        } else {
            sort
        };
        self.sorts.insert(view, next);
        crate::config::persist_sort(view, next);
        self.sync_table(cx);
    }

    /// Collapse or expand one section of the view on screen, from its
    /// header's chevron or (for Snoozed) the tools-bar pill, and remember it.
    /// A selected PR that collapses away hands the selection to the next PR
    /// still shown, and the scroll stays where it is.
    fn toggle_section(&mut self, kind: SectionKind, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let view = collapse_view(state.mode, state.scope.is_all());
        let kinds = self
            .collapsed
            .entry(view)
            .or_insert_with(|| DEFAULT_COLLAPSED.to_vec());
        if let Some(ix) = kinds.iter().position(|k| *k == kind) {
            kinds.remove(ix);
        } else {
            kinds.push(kind);
        }
        crate::config::persist_collapsed(view, kinds);
        let had_selection = self.table.read(cx).selected_row().is_some();
        self.sync_table(cx);
        // A selection inside the section it folded now rests on the folded
        // header; one on the header it unfolded moves to the section's first
        // PR. Either way `c` again undoes it.
        let lost = had_selection
            && self
                .table
                .read(cx)
                .selected_row()
                .is_none_or(|ix| !self.table.read(cx).delegate().is_selectable(ix));
        if lost {
            let next = {
                let delegate = self.table.read(cx).delegate();
                delegate.header_index(kind).and_then(|header| {
                    let len = delegate.display_len();
                    (header..len)
                        .chain((0..header).rev())
                        .find(|&ix| delegate.is_selectable(ix))
                })
            };
            if let Some(ix) = next {
                self.last_selected = ix;
                self.table.update(cx, |table, cx| {
                    table.delegate().set_click_intent(ix, ClickIntent::Keep);
                    table.set_selected_row(ix, cx);
                    table.scroll_to_row(ix, cx);
                });
            }
        }
        cx.notify();
    }

    /// `c`: fold the selected PR's section, or unfold the selected folded
    /// section.
    fn toggle_selected_section(&mut self, cx: &mut Context<Self>) {
        let kind = {
            let table = self.table.read(cx);
            table.selected_row().and_then(|ix| {
                let delegate = table.delegate();
                delegate
                    .folded_section_at(ix)
                    .or_else(|| delegate.section_at(ix))
            })
        };
        if let Some(kind) = kind.filter(|kind| COLLAPSIBLE_SECTIONS.contains(kind)) {
            self.toggle_section(kind, cx);
        }
    }

    /// Whether the search holds the `is:stale` chip: the Stale pill is on.
    fn stale_filtering(&self) -> bool {
        let chip = stale_chip();
        self.filter_chips.iter().any(|held| held.same_as(&chip))
    }

    /// The Stale pill adds the `is:stale` chip, or removes it, as if typed.
    fn toggle_stale_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chip = stale_chip();
        if let Some(index) = self
            .filter_chips
            .iter()
            .position(|held| held.same_as(&chip))
        {
            self.remove_filter_chip(index, window, cx);
        } else {
            self.filter_by(chip, window, cx);
        }
    }

    /// Whether the search holds the `is:agent` chip: the Agents pill is on.
    fn agent_filtering(&self) -> bool {
        let chip = agent_chip();
        self.filter_chips.iter().any(|held| held.same_as(&chip))
    }

    /// The Agents pill adds the `is:agent` chip, or removes it, as if typed.
    fn toggle_agent_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chip = agent_chip();
        if let Some(index) = self
            .filter_chips
            .iter()
            .position(|held| held.same_as(&chip))
        {
            self.remove_filter_chip(index, window, cx);
        } else {
            self.filter_by(chip, window, cx);
        }
    }

    /// Whether the search holds the `state:approved` chip: the Approved pill
    /// is on.
    fn approved_filtering(&self) -> bool {
        let chip = approved_chip();
        self.filter_chips.iter().any(|held| held.same_as(&chip))
    }

    /// The Approved pill adds the `state:approved` chip, or removes it, as if
    /// typed.
    fn toggle_approved_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chip = approved_chip();
        if let Some(index) = self
            .filter_chips
            .iter()
            .position(|held| held.same_as(&chip))
        {
            self.remove_filter_chip(index, window, cx);
        } else {
            self.filter_by(chip, window, cx);
        }
    }

    /// A label, author, or repository was clicked: filter by it, show the
    /// search box, and keep the keyboard on the board.
    fn filter_by(&mut self, chip: FilterChip, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.add_filter_chip(chip, cx);
        self.sync_table(cx);
        self.table.focus_handle(cx).focus(window, cx);
    }

    fn sync_table(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "perf")]
        let _timer = crate::perf::RebuildTimer::start();
        // All open asks GitHub for the label and author chips. Only chips
        // count, and they change on a click or a finished term, never on a
        // keystroke; unchanged chips cost nothing here.
        let remote = RemoteFilter::from_chips(&self.filter_chips);
        self.state
            .update(cx, |state, cx| state.set_remote_filter(remote, cx));
        let state = self.state.read(cx);
        let stale = StaleRule {
            // The board's clock: pinned in the headless pictures.
            now: crate::table::board_now(),
            after_days: state.config.stale_after_days,
        };
        // The stores are scanned once here, not once per row.
        let marks = state.marks();
        let search = Search::new(&self.filter_text, &self.filter_chips);
        self.excluded_unknown_conflicts = search.excluded_unknown_conflicts(&state.rows);
        // The rows and the pills' numbers by core's rules (`query_board`).
        let query = BoardQuery {
            search: &search,
            stale,
            changed_only: self.changed_only,
            needs_you_only: self.needs_you_only,
        };
        let (shown, counts) = query_board(&state.rows, &query, &marks);
        self.counts = counts;
        let provider = state.transport.display_name();
        let noun = self.noun(cx);
        self.needs_you_danger = state.rows.iter().any(|row| {
            prmarmot_core::status::row_needs_you(row)
                && !marks.is_snoozed(&row.id)
                && noun.note_presentation(row).tone == prmarmot_core::cells::Tone::Danger
        });
        let rows: Vec<BoardRow> = shown.into_iter().cloned().collect();
        // A stack's reading order is read over every loaded row, before the
        // filters and after the turns follow-up. A refresh, Load more, the
        // turns and a snooze all land here.
        let mut attention = RowAttention {
            collapsed: self.collapsed_here(state).to_vec(),
            orders: crate::table::shown_orders(&state.rows, &rows, state.mode, |row| {
                marks.is_snoozed(&row.id)
            }),
            ..RowAttention::default()
        };
        for row in &rows {
            if marks.is_changed(&row.id) {
                let summary = state.change_summary(&row.id);
                attention.changed.insert(
                    row.id.clone(),
                    noun.changed_marker_tooltip_for(&summary, provider).into(),
                );
            }
            if marks.is_watched(&row.id) {
                attention.watched.insert(row.id.clone());
            }
            if marks.is_snoozed(&row.id) {
                attention.snoozed.insert(row.id.clone());
            }
            if state.place(&row.id).is_some() {
                attention.reading.insert(row.id.clone());
            }
        }
        self.visible_count = rows.len();
        let sort = self.sort_here(state);
        let empty = noun.queue_empty_for(
            state.mode,
            state.scope.is_all(),
            state.pagination_can_load_more(),
            state.transport.capabilities(),
            self.onboarding.read(cx).provider() == prmarmot_local::config::ProviderKind::Gitlab,
        );
        let switching = self.pending_restore.take();
        let incoming = switching.is_none() && state.page_generation > self.seen_generation;
        let target_url = match &switching {
            Some(key) => self.selections.get(key).cloned(),
            None if incoming => None,
            None => self.selected_row_url(cx),
        };
        // A selected folded header stays selected while it stays folded.
        let target_header = match switching {
            Some(_) => None,
            None => {
                let table = self.table.read(cx);
                table
                    .selected_row()
                    .and_then(|ix| table.delegate().folded_section_at(ix))
            }
        };
        let reads_changes = self.state.read(cx).transport.reads_changes();
        let reads_descriptions = self.state.read(cx).transport.reads_descriptions();
        self.table.update(cx, |table, cx| {
            let anchors = incoming.then(|| {
                crate::table::PageAnchors::capture(
                    table.delegate(),
                    table.selected_row(),
                    self.selection_anchor,
                    table.visible_range().rows().clone(),
                )
            });
            table.delegate_mut().provider = provider;
            table.delegate_mut().noun = noun;
            table.delegate_mut().reads_changes = reads_changes;
            table.delegate_mut().reads_descriptions = reads_descriptions;
            table.delegate_mut().set_stale_after_days(stale.after_days);
            table.delegate_mut().set_sort(sort);
            table
                .delegate_mut()
                .set_section_order(self.section_order.clone());
            table.delegate_mut().empty = empty;
            table
                .delegate_mut()
                .set_loaded_repos(&self.state.read(cx).rows);
            table.delegate_mut().set_rows_and_attention(rows, attention);
            table.refresh(cx);
            let target = if let Some(anchors) = anchors {
                let position = anchors.resolve(table.delegate());
                self.selection_anchor = position.range_start;
                // Keep the fraction of the top row already scrolled away.
                if position.scroll_rows != 0 {
                    let scroll = table.vertical_scroll_handle.0.borrow();
                    let mut offset = scroll.base_handle.offset();
                    offset.y -= self.width_class.row_size().table_row_height()
                        * position.scroll_rows as f32;
                    scroll.base_handle.set_offset(offset);
                }
                position.caret
            } else {
                target_url.and_then(|u| table.delegate().display_index_of_url(&u))
            };
            if let Some(ix) = target {
                self.suppress_ack_for = table.delegate().row(ix).map(|row| row.id.clone());
                table.delegate().set_click_intent(ix, ClickIntent::Keep);
                table.set_selected_row(ix, cx);
                if switching.is_some() {
                    table.scroll_to_row(ix, cx);
                }
            } else if let Some(ix) = target_header
                .and_then(|kind| table.delegate().header_index(kind))
                .filter(|&ix| table.delegate().is_selectable(ix))
            {
                table.delegate().set_click_intent(ix, ClickIntent::Keep);
                table.set_selected_row(ix, cx);
            } else {
                table.clear_selection(cx);
            }
        });
        if self.table.read(cx).selected_row().is_none() {
            self.set_details_open(false, cx);
        }
        self.update_overview_row(cx);
        self.media.update(cx, |media, cx| media.clear_failures(cx));
        self.refresh_description(false, cx);
        self.reread_conversation(cx);
        cx.notify();
    }

    /// Switch the repository, keeping the queue being left's selection the
    /// way a view switch does, so coming back to a pin lands on the same PR.
    fn select_scope(&mut self, scope: BoardScope, cx: &mut Context<Self>) {
        let (current_scope, current_mode) = {
            let state = self.state.read(cx);
            (state.scope.clone(), state.mode)
        };
        if current_scope == scope {
            return;
        }
        crate::config::persist_scope(&scope);
        self.remember_selection((current_scope, current_mode), cx);
        self.last_selected = 0;
        self.clear_multi_selection(cx);
        let all_repos = scope.is_all();
        self.state
            .update(cx, |s, cx| s.switch_scope(scope.clone(), cx));
        // All repositories has no All open; the state fell back to My PRs.
        let mode = self.state.read(cx).mode;
        self.pending_restore = Some((scope, mode));
        let cols = self.columns_for_current(mode, cx);
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_scope(all_repos);
            table.delegate_mut().set_mode(mode);
            table.delegate_mut().set_columns(self.width_class, cols);
            table.refresh(cx);
        });
    }

    /// The picker's Pin or Unpin current repository: as the toolbar's
    /// toggle, and at the pin limit it says so rather than doing nothing.
    fn pin_from_picker(&mut self, cx: &mut Context<Self>) {
        let pinned = self.state.read(cx).scope.repository().is_some_and(|repo| {
            self.pinned_repos
                .iter()
                .any(|pin| pin.eq_ignore_ascii_case(repo))
        });
        if !pinned && self.pinned_repos.len() >= crate::config::MAX_PINNED_REPOS {
            self.show_feedback_owned(self.picker_words(cx).pin_limit(), cx);
            return;
        }
        self.toggle_pin(cx);
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.state.read(cx).scope.repository().map(str::to_owned) else {
            return;
        };
        if let Some(ix) = self
            .pinned_repos
            .iter()
            .position(|pin| pin.eq_ignore_ascii_case(&repo))
        {
            self.pinned_repos.remove(ix);
        } else if self.pinned_repos.len() < crate::config::MAX_PINNED_REPOS {
            self.pinned_repos.push(repo);
        }
        crate::config::persist_pins(&self.pinned_repos);
        cx.notify();
    }

    fn show_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &self.settings {
            let capabilities = self.capabilities(cx);
            let reads_changes = self.state.read(cx).transport.reads_changes();
            session.view.update(cx, |settings, cx| {
                settings.previewing = false;
                settings.capabilities = capabilities;
                settings.reads_changes = reads_changes;
                cx.notify();
            });
            self.open_settings_dialog(window, cx);
            return;
        }
        let live = {
            let state = self.state.read(cx);
            state.signed_in_via.zip(state.me.clone())
        };
        let can_preview = self.reader.is_none();
        let capabilities = self.capabilities(cx);
        let reads_changes = self.state.read(cx).transport.reads_changes();
        let connected = self.state.read(cx).connected_account();
        let settings = cx.new(|cx| {
            let mut view = crate::settings::SettingsView::new(live, self.theme_pref, window, cx);
            view.can_preview = can_preview;
            view.connected = connected;
            view.capabilities = capabilities;
            view.reads_changes = reads_changes;
            view
        });
        self.settings = Some(SettingsSession {
            view: settings.clone(),
            look: crate::skin::look(cx).clone(),
            theme: self.theme_pref,
            return_focus: window.focused(cx),
        });
        cx.subscribe_in(
            &settings,
            window,
            |this, settings, event: &crate::settings::SettingsEvent, window, cx| {
                use crate::settings::SettingsEvent;
                match event {
                    SettingsEvent::LookChanged => {
                        let (look, theme) = settings.read(cx).preview();
                        this.apply_look(look, theme, window, cx);
                        return;
                    }
                    SettingsEvent::Preview => {
                        window.close_dialog(cx);
                        settings.focus_handle(cx).focus(window, cx);
                        cx.notify();
                        return;
                    }
                    SettingsEvent::Back => {
                        this.open_settings_dialog(window, cx);
                        return;
                    }
                    SettingsEvent::Cancel => {
                        this.cancel_settings(window, cx);
                        return;
                    }
                    SettingsEvent::Disconnect => {
                        this.disconnect_account(settings, window, cx);
                        return;
                    }
                    SettingsEvent::Saved => {}
                }
                // Settings refuses to save into a file it can't read, so a
                // save means the file reads now; its values are checked again.
                let (file, config_warnings) = crate::config::ConfigWarnings::load();
                this.config_warnings = config_warnings;
                let was_enabled = this.updates.automatic;
                this.updates.automatic = file.automatic_update_checks;
                // The look is read again with the appearance: a theme file
                // dropped into the themes folder shows up on the next save.
                this.apply_look(
                    crate::skin::Look::from_file(&file),
                    ThemePref::resolve(file.theme.as_deref()),
                    window,
                    cx,
                );
                // The order is the window's alone, so a change to it redraws
                // the rows already here rather than waiting for a fetch.
                let sections = prmarmot_local::config::section_order(&file);
                let collapsed = collapsed_from(&file);
                let sorts = sorts_from(&file);
                if this.section_order != sections
                    || this.collapsed != collapsed
                    || this.sorts != sorts
                {
                    this.section_order = sections;
                    this.collapsed = collapsed;
                    this.sorts = sorts;
                    this.sync_table(cx);
                }
                // Renamed, moved or removed in Settings. A search the board
                // holds stays as it is, even when its button went.
                this.saved_filters = prmarmot_local::config::saved_filters(&file);
                // Reading changes: the next reader starts from these; the
                // open one takes the colouring now.
                this.reader_mode = if prmarmot_local::config::reader_split(&file) {
                    gpui_component::diff::DiffMode::Split
                } else {
                    gpui_component::diff::DiffMode::Unified
                };
                this.reader_syntax = prmarmot_local::config::reader_syntax(&file);
                this.reader_resolved = prmarmot_local::config::reader_resolved(&file);
                this.reader_comments =
                    comments_from(prmarmot_local::config::reader_comments(&file));
                if let Some((reader, _)) = this.reader.as_ref() {
                    let syntax = this.reader_syntax;
                    reader.update(cx, |reader, cx| reader.set_syntax(syntax, cx));
                }
                let position = prmarmot_local::config::details_position(&file);
                if this.details_position != position {
                    this.details_position = position;
                    this.fit_columns(cx);
                }
                let refresh = crate::state::refresh_interval(file.refresh_secs);
                if this.refresh != refresh {
                    this.refresh = refresh;
                    this.start_refresh_loop(cx);
                }
                this.state.update(cx, |state, cx| {
                    state.apply_attention_preferences(
                        crate::state::AttentionPreferences::from_file(&file),
                    );
                    state.apply_config(crate::board_config(&file), cx)
                });
                let session = this.settings.take();
                window.close_dialog(cx);
                if let Some(focus) = session.and_then(|session| session.return_focus) {
                    focus.focus(window, cx);
                } else {
                    this.table.focus_handle(cx).focus(window, cx);
                }
                this.show_feedback("Settings saved", cx);
                if file.notifications {
                    this.notification_help_shown = false;
                    this.state.read(cx).check_notification_permission();
                }
                if !was_enabled && this.updates.automatic {
                    // The checker owns the persisted daily gate. Re-enabling
                    // evaluates it immediately without bypassing that limit.
                    this.check_for_updates(cx);
                }
            },
        )
        .detach();
        self.open_settings_dialog(window, cx);
    }

    fn open_settings_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.settings else {
            return;
        };
        let settings = session.view.clone();
        let owner = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let owner = owner.clone();
            dialog
                .title("Settings")
                .w(px(560.))
                .close_button(false)
                .on_close(move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        // Moving the existing draft to the board isn't Cancel.
                        if this
                            .settings
                            .as_ref()
                            .is_some_and(|session| !session.view.read(cx).previewing)
                        {
                            this.cancel_settings(window, cx);
                        }
                    });
                })
                .child(settings.clone())
        });
    }

    fn apply_look(
        &mut self,
        look: crate::skin::Look,
        theme: ThemePref,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.set_global(look);
        self.theme_pref = theme;
        theme.apply(window, cx);
        // Re-measure styling, not data: keep the table, rows and selection.
        self.table.update(cx, |table, cx| {
            table.delegate_mut().clear_fits();
            table.refresh(cx);
        });
        self.content_need = None;
        self.fit_columns(cx);
        cx.notify();
    }

    fn cancel_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.settings.take() else {
            return;
        };
        self.apply_look(session.look, session.theme, window, cx);
        window.close_dialog(cx);
        if let Some(focus) = session.return_focus {
            focus.focus(window, cx);
        } else {
            self.table.focus_handle(cx).focus(window, cx);
        }
    }

    /// One replaceable confirmation, with no queue or continuous animation.
    fn show_feedback(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.feedback = Some(message.into());
        self.feedback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The empty board's button.
    fn empty_action(
        &mut self,
        action: prmarmot_core::status::EmptyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            prmarmot_core::status::EmptyAction::ShowAllRepositories => {
                self.select_scope(BoardScope::AllRepositories, cx);
                self.repo_select.update(cx, |select, cx| {
                    let all = self.picker_words(cx).all.to_owned();
                    select.set_selected_value(&all, window, cx);
                });
            }
            prmarmot_core::status::EmptyAction::LoadMore => {
                self.state.update(cx, |state, cx| state.load_more(cx));
            }
        }
        self.table.focus_handle(cx).focus(window, cx);
    }

    /// The empty body when the search matched nothing. All open's is exact
    /// when GitHub answered all of it for these rows, or when nothing is left
    /// to load.
    fn no_match_text(&self, cx: &App) -> String {
        let noun = self.noun(cx);
        if let Some(text) = unavailable_filter_text(&self.unavailable_filter_terms(cx)) {
            return text;
        }
        if self.excluded_unknown_conflicts > 0 {
            return noun.no_confirmed_conflict_text().into();
        }
        let s = self.state.read(cx);
        if s.showing_preview() {
            return "No matches in the partial results. Refresh to retry.".into();
        }
        let exact = s.mode == Mode::AllOpen
            && (!s.truncated
                || local_only_terms(&self.filter_text, &self.filter_chips, &s.rows_filter)
                    .is_empty());
        if exact {
            noun.all_open_no_match_text(&self.filter_summary())
        } else {
            // "or load more" only while GitHub has another page.
            noun.no_loaded_match_text_paged(
                &self.filter_summary(),
                s.truncated && s.pagination_can_load_more(),
            )
        }
    }

    /// What this board's provider can serve (see [`board_capabilities`]).
    pub(crate) fn capabilities(&self, cx: &App) -> prmarmot_core::provider::Capabilities {
        let state = self.state.read(cx);
        board_capabilities(
            state.me.is_some().then(|| state.transport.capabilities()),
            self.onboarding.read(cx).provider(),
        )
    }

    /// Whether this board's provider reads descriptions, before a
    /// connection too.
    pub(crate) fn reads_descriptions(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        board_reads_descriptions(
            state
                .me
                .is_some()
                .then(|| state.transport.reads_descriptions()),
            self.onboarding.read(cx).provider(),
        )
    }

    /// Whether this board's provider reads changes, before a connection
    /// too (the shortcut sheet).
    pub(crate) fn sheet_reads_changes(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        board_reads_changes(
            state.me.is_some().then(|| state.transport.reads_changes()),
            self.onboarding.read(cx).provider(),
        )
    }

    /// What the filter row and the sheet offer on this board's provider.
    pub(crate) fn offers(&self, cx: &App) -> chrome::Offers {
        chrome::Offers::for_capabilities(
            self.capabilities(cx),
            !self.state.read(cx).config.agent_authors.is_empty(),
        )
    }

    fn unavailable_filter_terms(&self, cx: &App) -> Vec<&'static str> {
        let capabilities = self.capabilities(cx);
        if !self.filtering() || capabilities == prmarmot_core::provider::Capabilities::GITHUB {
            return Vec::new();
        }
        let agent_patterns = !self.state.read(cx).config.agent_authors.is_empty();
        Search::new(&self.filter_text, &self.filter_chips)
            .unavailable_terms_for(capabilities, agent_patterns)
    }

    /// The picker's words for this run's provider.
    pub(crate) fn picker_words(&self, cx: &App) -> PickerWords {
        PickerWords::for_provider(self.onboarding.read(cx).provider())
    }

    fn discovery_can_run(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        // After a Disconnect it would sign in by itself, through a login
        // still on this computer, and list that account's repositories.
        state.signed_out.is_none()
            && repo_list::discovery_can_run(
                self.onboarding.read(cx).provider(),
                state
                    .signed_in_via
                    .filter(|_| state.setup == SetupStatus::Ready),
            )
    }

    fn discover_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.discovering_repos {
            return;
        }
        if !self.discovery_can_run(cx) {
            // Not marked as run: the first board after sign-in runs it.
            return;
        }
        self.repos_discovered = true;
        self.discovering_repos = true;
        self.repo_error = None;
        self.repo_status = self.picker_words(cx).finding.into();
        cx.notify();
        let connector = self.state.read(cx).connector();
        let connection = self.state.read(cx).connection;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { connector.list_repos() })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.discovering_repos = false;
                if this.state.read(cx).connection != connection {
                    // Another sign-in's repositories, or a disconnected
                    // account's. Look again for whoever is connected now;
                    // with nobody, the first board after a sign-in does.
                    this.repos_discovered = false;
                    this.repo_status = String::new();
                    this.discover_repos(window, cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(discovery) => {
                        let words = this.picker_words(cx);
                        let current = scope_label(&this.state.read(cx).scope, words);
                        let mut repos = this.configured_repos.clone();
                        repos.extend(discovery.repos);
                        if !PickerWords::is_all(&current) {
                            repos.push(current.clone());
                        }
                        repos.sort_unstable_by_key(|r| r.to_lowercase());
                        repos.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                        this.repo_count = words.count(repos.len(), discovery.truncated);
                        this.repo_status = this.repo_count.clone();
                        this.repo_names = repos;
                    }
                    Err(err) => {
                        let err =
                            err.message_for(this.onboarding.read(cx).provider().display_name());
                        this.discovery_failed(err, cx);
                    }
                }
                this.sync_repo_list(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// One of the picker's actions, chosen.
    fn run_repo_action(&mut self, action: RepoAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            RepoAction::Refresh => self.discover_repos(window, cx),
            RepoAction::TogglePin => self.pin_from_picker(cx),
        }
    }

    /// A failed discovery: the footer says so and offers Retry repositories,
    /// the whole reason on hover; configured, pinned and current
    /// repositories stay in the picker.
    fn discovery_failed(&mut self, err: String, cx: &App) {
        self.repo_status = format!("{}: {err}", self.picker_words(cx).failed);
        self.repo_error = Some(err);
    }

    /// What the repository picker lists now (Amp, hub 1562 4b).
    fn repo_list(&self, cx: &App) -> RepoList {
        RepoList::new(
            &RepoListInput {
                words: self.picker_words(cx),
                pinned: &self.pinned_repos,
                repos: &self.repo_names,
                all: self.capabilities(cx).all_repositories,
                count: &self.repo_count,
                discovery: self.discovery_can_run(cx),
                current: self.state.read(cx).scope.repository().map(|repo| {
                    let pinned = self
                        .pinned_repos
                        .iter()
                        .any(|pin| pin.eq_ignore_ascii_case(repo));
                    (repo, pinned)
                }),
            },
            self.repo_action.clone(),
        )
    }

    /// Puts [`Self::repo_list`] in the picker, which keeps naming the
    /// board's scope.
    fn sync_repo_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = scope_label(&self.state.read(cx).scope, self.picker_words(cx));
        for select in std::iter::once(self.repo_select.clone()).chain(self.choose_select.clone()) {
            let list = self.repo_list(cx);
            select.update(cx, |select, cx| {
                select.set_items(list, window, cx);
                select.set_selected_value(&current, window, cx);
                cx.notify();
            });
        }
    }

    fn start_refresh_loop(&mut self, cx: &mut Context<Self>) {
        let interval = self.refresh;
        let state = self.state.downgrade();
        // Replacing the task cancels the old timer, leaving exactly one loop.
        // It sleeps until the open view's last refresh is `interval` old, so
        // a view switch or a manual refresh moves the next one back.
        self.refresh_task = Some(cx.spawn(async move |_this, cx| loop {
            let Ok(wait) = state.read_with(cx, |s, _| s.refresh_wait(interval)) else {
                break; // app is shutting down
            };
            cx.background_executor().timer(wait).await;
            // Rate-limit gating and in-flight dedup live inside refresh().
            if state
                .update(cx, |s, cx| s.refresh_if_due(interval, cx))
                .is_err()
            {
                break;
            }
        }));
    }

    fn selected_row_url(&self, cx: &App) -> Option<String> {
        let table = self.table.read(cx);
        let row_ix = table.selected_row()?;
        table.delegate().row(row_ix).map(|r| r.url.clone())
    }

    fn selected_row_id(&self, cx: &App) -> Option<String> {
        let table = self.table.read(cx);
        table
            .selected_row()
            .and_then(|row_ix| table.delegate().row(row_ix))
            .map(|row| row.id.clone())
    }

    fn open_row(&self, row_ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.table.read(cx).delegate().row(row_ix) {
            crate::open::open_web_url(cx, &row.url);
        }
    }

    /// Remember the PR under the cursor by URL (stable across the refresh
    /// the target queue will run) for the queue being left. Bounded like the
    /// state's queue cache; past that, some other queue forgets its PR.
    fn remember_selection(&mut self, key: QueueKey, cx: &Context<Self>) {
        let url = {
            let table = self.table.read(cx);
            table
                .selected_row()
                .and_then(|ix| table.delegate().row(ix).map(|row| row.url.clone()))
        };
        let Some(url) = url else {
            return;
        };
        if self.selections.len() >= crate::state::MAX_CACHED_QUEUES
            && !self.selections.contains_key(&key)
        {
            if let Some(victim) = self.selections.keys().next().cloned() {
                self.selections.remove(&victim);
            }
        }
        self.selections.insert(key, url);
    }

    /// Switch the visible queue from either mouse or keyboard, keeping the
    /// data query, column set, and persisted preference in lockstep. The
    /// outgoing queue's selection is remembered and the incoming queue's is
    /// restored by the generation observer once its rows land.
    /// `r` and View → Refresh: fetch again, or retry sign-in when it failed.
    fn refresh_board(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if s.setup == SetupStatus::Ready {
                s.refresh(cx)
            } else {
                s.validate_setup(cx)
            }
        });
    }

    /// A view's button pressed (headless shots).
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_select_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.select_mode(mode, cx);
    }

    fn select_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let current = self.state.read(cx).mode;
        if current == mode {
            return;
        }
        if mode == Mode::AllOpen && self.state.read(cx).scope.is_all() {
            self.show_feedback(self.noun(cx).all_open_needs_repository(), cx);
            return;
        }
        let scope = self.state.read(cx).scope.clone();
        self.remember_selection((scope.clone(), current), cx);
        self.last_selected = 0;
        self.clear_multi_selection(cx);
        self.pending_restore = Some((scope, mode));
        self.state.update(cx, |s, cx| s.set_mode(mode, cx));
        // The delegate no longer owns column widths (they track the live window
        // width); rebuild them here for the new queue, honoring any manual
        // override stored for this (queue, width class).
        let cols = self.columns_for_current(mode, cx);
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_mode(mode);
            table.delegate_mut().set_columns(self.width_class, cols);
            table.refresh(cx);
        });
        crate::config::persist_str(
            "view",
            match mode {
                Mode::Authored => "authored",
                Mode::Review => "review",
                Mode::AllOpen => "all",
            },
        );
    }

    /// The columns for `mode` at the current width class: a stored manual
    /// override if one is present (and still matches the column count), else the
    /// responsive default for this window width.
    fn columns_for_current(&self, mode: Mode, cx: &App) -> Vec<Column> {
        let all_repos = self.state.read(cx).scope.is_all();
        let mut cols = columns_for(mode, self.width_class, self.table_width(cx), all_repos);
        if let Some((_, need, number)) = self.content_need {
            if self.width_class == TableWidthClass::TwoLine {
                let extra = (px(number) - cols[0].width).max(px(0.));
                cols[0].width += extra;
                cols[1].width -= extra;
            } else if self.width_class == TableWidthClass::Compact {
                crate::table::fit_compact(&mut cols, need, number);
            } else if crate::skin::glacier(cx) {
                crate::table::fit_to_content(&mut cols, need, all_repos);
            }
        }
        if let Some(widths) = self.col_overrides.get(&(mode, self.width_class, all_repos)) {
            if widths.len() == cols.len() {
                for (col, w) in cols.iter_mut().zip(widths) {
                    col.width = *w;
                }
            }
        }
        cols
    }

    /// Measure the widest Title and Note once per set of shown rows
    /// and fit the two elastic columns to them (`table::fit_to_content`), so a
    /// title is not cut short beside a Note column with room to spare. Runs
    /// from `render`, where the window's text system is at hand; a repeat
    /// render with the same rows does nothing.
    fn fit_to_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = self.table.read(cx).delegate().display_version();
        if self.content_need.is_some_and(|(seen, ..)| seen == version) {
            return;
        }
        let (need, number) = self.table.read(cx).delegate().content_need(window, cx);
        self.content_need = Some((version, need, number));
        self.fit_columns(cx);
    }

    /// Recompute the responsive layout on a window resize. A manual layout is
    /// respected while the width class is unchanged; crossing into a different
    /// class applies that class's stored override or its responsive default. A
    /// no-op rebuild (the quantized widths didn't move) is skipped so a resize
    /// drag doesn't thrash the table.
    fn relayout(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.viewport_width = window.viewport_size().width.into();
        self.fit_columns(cx);
    }

    /// Open or close Details. A right-hand panel takes its width from the
    /// table, so the columns are laid out again.
    fn set_details_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.details_open != open {
            self.details_open = open;
            self.fit_columns(cx);
            // Opening Details asks for the row's description at once.
            self.refresh_description(open, cx);
        }
    }

    /// Whether Details sits on the right: always for `right`, never for
    /// `bottom`, and for `auto` when the table keeps a Medium or Wide layout
    /// beside it.
    fn details_on_right(&self, cx: &App) -> bool {
        match self.details_position {
            DetailsPosition::Right => true,
            DetailsPosition::Bottom => false,
            DetailsPosition::Auto => {
                self.viewport_width - self.sheet_inset(cx) - DETAILS_PANEL_WIDTH
                    >= crate::table::COMPACT_MAX
            }
        }
    }

    /// What the window's width loses to the sheet: Glacier's gutters,
    /// boundary and padding; nothing in Classic.
    fn sheet_inset(&self, cx: &App) -> f32 {
        if crate::skin::glacier(cx) {
            crate::skin::SHEET_INSET
        } else {
            0.
        }
    }

    /// The width the table has: the window's, less an open right-hand panel,
    /// and in Glacier less the sheet's gutters, boundary and padding.
    fn table_width(&self, cx: &App) -> f32 {
        let inset = self.sheet_inset(cx);
        if self.details_open && self.details_on_right(cx) {
            (self.viewport_width - DETAILS_PANEL_WIDTH - inset).max(0.)
        } else {
            (self.viewport_width - inset).max(0.)
        }
    }

    /// Lay the columns out for the table's width: its width class, and the
    /// flexible Title and Note, follow the table rather than the window.
    fn fit_columns(&mut self, cx: &mut Context<Self>) {
        let width = self.table_width(cx);
        let new_class = TableWidthClass::from_width(width);
        let old_height = self.width_class.row_size().table_row_height();
        let new_height = new_class.row_size().table_row_height();
        let class_changed = new_class != self.width_class;
        if class_changed {
            self.content_need = None;
        }
        self.width_class = new_class;
        let mode = self.state.read(cx).mode;
        let all_repos = self.state.read(cx).scope.is_all();
        if !class_changed
            && self
                .col_overrides
                .contains_key(&(mode, new_class, all_repos))
        {
            return; // manual layout stands within its width class
        }
        let cols = self.columns_for_current(mode, cx);
        let next_widths: Vec<Pixels> = cols.iter().map(|c| c.width).collect();
        self.table.update(cx, |table, cx| {
            if !class_changed && table.delegate().column_widths() == next_widths {
                return;
            }
            table.delegate_mut().set_columns(new_class, cols);
            table.refresh(cx);
            if old_height != new_height {
                // Each section and PR still occupies one list slot. Keep the
                // same top slot and fraction as the slots change height.
                let scroll = table.vertical_scroll_handle.0.borrow();
                let mut offset = scroll.base_handle.offset();
                offset.y = new_height * (offset.y / old_height);
                scroll.base_handle.set_offset(offset);
            }
        });
    }

    /// A manual column drag finished: write the widths through to the delegate
    /// (so the next fetch's `refresh` preserves them, fixing the reset-on-fetch
    /// bug) and remember them for this (queue, width class). A width vector that
    /// doesn't match the active columns — a mode-switch race — is ignored.
    fn on_column_widths_changed(&mut self, widths: Vec<Pixels>, cx: &mut Context<Self>) {
        let mode = self.state.read(cx).mode;
        let applied = self.table.update(cx, |table, _cx| {
            table.delegate_mut().set_column_widths(&widths)
        });
        if applied {
            let all_repos = self.state.read(cx).scope.is_all();
            self.col_overrides
                .insert((mode, self.width_class, all_repos), widths);
        }
    }

    /// Keep keyboard/mouse selection off the section-header pseudo-rows (a
    /// folded section's header excepted, so `c` can unfold it): when one gets
    /// selected, bounce to the nearest selectable row in the direction of
    /// travel (`set_selected_row` re-emits `SelectRow`, but the bounced-to row
    /// is a real PR, so it settles in one hop).
    fn on_select_row(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        let skipped = |i: usize, this: &Self, cx: &Context<Self>| {
            !this.table.read(cx).delegate().is_selectable(i)
        };
        if !skipped(row_ix, self, cx) {
            let intent = self.table.read(cx).delegate().take_click_intent(row_ix);
            let previous = self.last_selected;
            self.last_selected = row_ix;
            self.apply_select_intent(intent, row_ix, previous, cx);
            if let Some(pr_id) = self
                .table
                .read(cx)
                .delegate()
                .row(row_ix)
                .map(|row| row.id.clone())
            {
                if self.suppress_ack_for.as_deref() == Some(&pr_id) {
                    self.suppress_ack_for = None;
                } else {
                    self.state
                        .update(cx, |state, cx| state.acknowledge(&pr_id, cx));
                }
            } else {
                // A folded section header: there is no PR to show.
                self.set_details_open(false, cx);
            }
            self.refresh_description(false, cx);
            cx.notify();
            return;
        }
        let len = self.table.read(cx).delegate().display_len();
        let going_down = row_ix >= self.last_selected;
        let down = (row_ix + 1..len).find(|&i| !skipped(i, self, cx));
        let up = (0..row_ix).rev().find(|&i| !skipped(i, self, cx));
        let target = if going_down { down.or(up) } else { up.or(down) };
        if let Some(t) = target {
            self.last_selected = t;
            self.table.update(cx, |table, cx| {
                table.delegate().set_click_intent(t, ClickIntent::Keep);
                table.set_selected_row(t, cx)
            });
        }
    }

    /// What a select does to the rows already selected: a plain select
    /// leaves one row selected, ⌘ toggles the clicked row, ⇧ selects from
    /// the anchor to it. `previous` is the caret row before this select.
    fn apply_select_intent(
        &mut self,
        intent: ClickIntent,
        row_ix: usize,
        previous: usize,
        cx: &mut Context<Self>,
    ) {
        match intent {
            ClickIntent::Keep => return,
            ClickIntent::Plain => {
                self.selection_anchor = Some(row_ix);
                self.table.update(cx, |table, _| {
                    table.delegate_mut().clear_multi();
                });
            }
            ClickIntent::Range => {
                let anchor = self.selection_anchor.unwrap_or(row_ix);
                self.table.update(cx, |table, _| {
                    let ids = table.delegate().ids_between(anchor, row_ix);
                    table.delegate_mut().set_multi(ids);
                });
            }
            ClickIntent::Toggle => {
                self.selection_anchor = Some(row_ix);
                let still_selected = self.table.update(cx, |table, cx| {
                    let Some(clicked) = table.delegate().row(row_ix).map(|row| row.id.clone())
                    else {
                        return true;
                    };
                    let caret = (previous != row_ix)
                        .then(|| table.delegate().row(previous).map(|row| row.id.clone()))
                        .flatten();
                    if table
                        .delegate_mut()
                        .toggle_multi(&clicked, caret.as_deref())
                    {
                        return true;
                    }
                    // The caret sits on a row that is no longer selected:
                    // park it on the nearest one that is.
                    match table.delegate().nearest_multi_index(row_ix) {
                        Some(ix) => {
                            if table.delegate().multi_len() == 1 {
                                table.delegate_mut().clear_multi();
                            }
                            table.delegate().set_click_intent(ix, ClickIntent::Keep);
                            table.set_selected_row(ix, cx);
                            true
                        }
                        None => {
                            table.clear_selection(cx);
                            false
                        }
                    }
                });
                if !still_selected {
                    self.set_details_open(false, cx);
                }
            }
        }
        cx.notify();
    }

    /// ⇧↑ / ⇧↓: grow the selection by one PR from the caret, from the
    /// anchor, which the first extension sets at the caret.
    fn extend_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let (caret, target) = {
            let table = self.table.read(cx);
            let delegate = table.delegate();
            let Some(caret) = table.selected_row() else {
                return;
            };
            let target = if down {
                (caret + 1..delegate.display_len()).find(|&i| delegate.row(i).is_some())
            } else {
                (0..caret).rev().find(|&i| delegate.row(i).is_some())
            };
            (caret, target)
        };
        let Some(target) = target else {
            return;
        };
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(caret);
        }
        self.table.update(cx, |table, cx| {
            table
                .delegate()
                .set_click_intent(target, ClickIntent::Range);
            table.set_selected_row(target, cx);
        });
    }

    /// ⌘A (Ctrl+A): every PR on screen; folded sections stay folded and
    /// out of it.
    fn select_all_rows(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let ids = table.delegate().visible_pr_ids();
            table.delegate_mut().set_multi(ids);
            let caret_on_pr = table
                .selected_row()
                .is_some_and(|ix| table.delegate().row(ix).is_some());
            if !caret_on_pr {
                if let Some(ix) = table.delegate().nearest_multi_index(0) {
                    table.delegate().set_click_intent(ix, ClickIntent::Keep);
                    table.set_selected_row(ix, cx);
                }
            }
        });
        self.sync_menus(cx);
        cx.notify();
    }

    /// Back to the caret row alone. True when there was more.
    fn clear_multi_selection(&mut self, cx: &mut Context<Self>) -> bool {
        self.selection_anchor = None;
        let cleared = self
            .table
            .update(cx, |table, _| table.delegate_mut().clear_multi());
        if cleared {
            self.sync_menus(cx);
            cx.notify();
        }
        cleared
    }

    fn multi_selection_active(&self, cx: &App) -> bool {
        self.table.read(cx).delegate().multi_active()
    }

    /// One action over the whole selection, from its menu or a key.
    fn selection_action(
        &mut self,
        action: crate::table::SelectionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::table::SelectionAction;
        use prmarmot_core::status::{SelectionDone, MAX_OPEN_TOGETHER};
        // From the footer's "N selected" menu too: the keyboard goes back to
        // the board (a snooze dialog returns it there when it closes).
        self.table.focus_handle(cx).focus(window, cx);
        let rows = self.table.read(cx).delegate().multi_rows();
        if rows.is_empty() {
            return;
        }
        let done = match action {
            SelectionAction::Open => {
                let opened = rows.len().min(MAX_OPEN_TOGETHER);
                for row in &rows[..opened] {
                    crate::open::open_web_url(cx, &row.url);
                }
                SelectionDone::Opened {
                    opened,
                    selected: rows.len(),
                }
            }
            SelectionAction::Copy(format) => {
                if let Some(copy) = self.table.read(cx).delegate().selection_copy(format) {
                    self.copy_group(copy, cx);
                }
                return;
            }
            SelectionAction::Watch => SelectionDone::Watching(self.watch_rows(&rows, true, cx)),
            SelectionAction::Unwatch => SelectionDone::Unwatched(self.watch_rows(&rows, false, cx)),
            SelectionAction::Snooze => {
                self.snooze_rows(rows, window, cx);
                return;
            }
            SelectionAction::CancelSnooze => {
                let cancelled = self.state.update(cx, |state, cx| {
                    let mut cancelled = 0;
                    for row in &rows {
                        if state.snooze_description(&row.id).is_some() {
                            state.cancel_snooze(&row.id, cx);
                            cancelled += 1;
                        }
                    }
                    cancelled
                });
                SelectionDone::SnoozesCancelled(cancelled)
            }
        };
        self.show_feedback(
            self.noun(cx)
                .selection_done_text_for(done, self.state.read(cx).transport.display_name()),
            cx,
        );
    }

    /// Watch (or unwatch) the rows not already so. How many changed.
    fn watch_rows(
        &mut self,
        rows: &[prmarmot_core::board::BoardRow],
        watch: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        self.state.update(cx, |state, cx| {
            let mut changed = 0;
            for row in rows {
                if state.is_watched(&row.id) != watch {
                    state.toggle_watch(row, cx);
                    changed += 1;
                }
            }
            changed
        })
    }

    /// `w` over a selection: watch the ones not watched, or when every one
    /// is, unwatch them all.
    fn toggle_watch_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let any_unwatched = {
            let rows = self.table.read(cx).delegate().multi_rows();
            let state = self.state.read(cx);
            rows.iter().any(|row| !state.is_watched(&row.id))
        };
        let action = if any_unwatched {
            crate::table::SelectionAction::Watch
        } else {
            crate::table::SelectionAction::Unwatch
        };
        self.selection_action(action, window, cx);
    }

    /// The snooze dialog for several PRs: the same choices as one PR's,
    /// each applied to every row (a condition's baseline is the row's own).
    /// "Waiting on" is one person's, so it is not offered here.
    fn snooze_rows(
        &mut self,
        rows: Vec<prmarmot_core::board::BoardRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let any_snoozed = {
            let state = self.state.read(cx);
            rows.iter()
                .any(|row| state.snooze_description(&row.id).is_some())
        };
        let picks = snooze_picks(&rows, None, any_snoozed);
        let title = format!("Snooze {} {}s", rows.len(), self.noun(cx).short());
        self.open_snooze_dialog(title, rows, picks, window, cx);
    }

    /// The snooze dialog: one button per choice, each with the digit that
    /// picks it from the keyboard (critique 2026-10-21). The choices stay
    /// on the view while the dialog is open, for [`Self::handle_key_down`].
    fn open_snooze_dialog(
        &mut self,
        title: String,
        rows: Vec<prmarmot_core::board::BoardRow>,
        picks: Vec<(String, SnoozePick)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let labels: Vec<String> = picks.iter().map(|(label, _)| label.clone()).collect();
        self.snooze_dialog = Some(SnoozeDialog { rows, picks });
        let view = cx.entity().downgrade();
        let focus = self.return_focus(cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let mut options = v_flex().gap_2();
            for (index, label) in labels.iter().enumerate() {
                let view = view.clone();
                options = options.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(chrome::keycap((index + 1).to_string(), cx).flex_shrink_0())
                        .child(
                            crate::skin::quiet(Button::new(("snooze-choice", index)), cx)
                                .label(label.clone())
                                .on_click(move |_, window, cx| {
                                    let _ = view
                                        .update(cx, |this, cx| this.pick_snooze(index, window, cx));
                                }),
                        ),
                );
            }
            let focus = focus.clone();
            let view = view.clone();
            dialog
                .title(title.clone())
                .w(px(360.))
                .close_button(true)
                .child(options)
                .on_close(move |_, window, cx| {
                    // Deferred: a pick closes the dialog from inside the
                    // view's own update, where a second update would panic.
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |this, _| this.snooze_dialog = None);
                    });
                    focus.focus(window, cx)
                })
        });
    }

    /// The open snooze dialog's `index`th choice, from its button or its
    /// digit: the snooze set (or cancelled) on every row, then the dialog
    /// closed.
    fn pick_snooze(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.snooze_dialog.take() else {
            return;
        };
        let Some((_, pick)) = dialog.picks.get(index) else {
            return;
        };
        let count = dialog.rows.len();
        match pick {
            SnoozePick::Set(condition) => {
                self.state.update(cx, |state, cx| {
                    for row in &dialog.rows {
                        state.set_snooze(row, condition(row), cx);
                    }
                });
                if count > 1 {
                    self.show_feedback(
                        self.noun(cx).selection_done_text_for(
                            prmarmot_core::status::SelectionDone::Snoozed(count),
                            self.state.read(cx).transport.display_name(),
                        ),
                        cx,
                    );
                }
            }
            SnoozePick::Cancel => self.state.update(cx, |state, cx| {
                for row in &dialog.rows {
                    state.cancel_snooze(&row.id, cx);
                }
            }),
        }
        window.close_dialog(cx);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            // The snooze dialog's choices answer to their digits.
            if let Some(dialog) = &self.snooze_dialog {
                let picked = event
                    .keystroke
                    .key
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=dialog.picks.len()).contains(n));
                if let Some(n) = picked {
                    self.pick_snooze(n - 1, window, cx);
                    cx.stop_propagation();
                }
            }
            return;
        }
        if self.settings.is_some() {
            if event.keystroke.key == "escape" {
                self.cancel_settings(window, cx);
                cx.stop_propagation();
            }
            // A preview control owns typing, not the board's letter shortcuts.
            return;
        }
        if event.keystroke.key == "escape" {
            // A selection of several rows goes first; Details next.
            if self.clear_multi_selection(cx) {
                return;
            }
            self.set_details_open(false, cx);
            self.table.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        // Text inputs own character keys; toolbar buttons do not. The select's
        // dynamic focus handle includes its searchable popup.
        let in_text_input = self.search.focus_handle(cx).contains_focused(window, cx)
            || self
                .repo_select
                .focus_handle(cx)
                .contains_focused(window, cx);
        let table_focused = self.table.focus_handle(cx).contains_focused(window, cx);
        let modifiers = event.keystroke.modifiers;
        // ⌘A (Ctrl+A on Linux) over the table: every PR on screen.
        if !in_text_input && table_focused && modifiers.secondary(cx) && event.keystroke.key == "a"
        {
            self.select_all_rows(cx);
            cx.stop_propagation();
            return;
        }
        if in_text_input || modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let key = event.keystroke.key.as_str();
        let platform = modifiers.platform;
        // With several rows selected, the row keys act on all of them.
        let multi = self.multi_selection_active(cx);
        match key {
            "down" | "up" if table_focused && modifiers.shift => {
                self.extend_selection(key == "down", cx);
                cx.stop_propagation();
            }
            "enter" if table_focused && multi => {
                self.selection_action(crate::table::SelectionAction::Open, window, cx)
            }
            "o" if multi => self.selection_action(crate::table::SelectionAction::Open, window, cx),
            "y" if !platform && modifiers.shift && multi => self.selection_action(
                crate::table::SelectionAction::Copy(prmarmot_core::share::ShareFormat::List),
                window,
                cx,
            ),
            "y" if !platform && multi => self.selection_action(
                crate::table::SelectionAction::Copy(prmarmot_core::share::ShareFormat::Urls),
                window,
                cx,
            ),
            "w" if !platform && table_focused && multi => self.toggle_watch_selection(window, cx),
            "s" if !platform && table_focused && multi => {
                self.selection_action(crate::table::SelectionAction::Snooze, window, cx)
            }
            "/" if !platform => {
                self.open_search(window, cx);
                cx.stop_propagation();
            }
            "space" if table_focused => self.toggle_details(window, cx),
            // Measurement only: trackpad-like scrolling over the table.
            #[cfg(feature = "perf")]
            "=" if !platform => crate::perf::wheel(window, 240, 12., 0.4),
            "r" => self.refresh_board(cx),
            "v" if !platform => {
                let state = self.state.read(cx);
                let mode = match state.mode {
                    Mode::Authored => Mode::Review,
                    // All open is skipped where it cannot load.
                    Mode::Review if state.scope.is_all() => Mode::Authored,
                    Mode::Review => Mode::AllOpen,
                    Mode::AllOpen => Mode::Authored,
                };
                self.select_mode(mode, cx);
            }
            "1" if !platform => self.select_mode(Mode::Authored, cx),
            "2" if !platform => self.select_mode(Mode::Review, cx),
            "3" if !platform => self.select_mode(Mode::AllOpen, cx),
            "t" if !platform => {
                self.theme_pref = self.theme_pref.next();
                self.theme_pref.apply(window, cx);
                crate::config::persist_str("theme", self.theme_pref.label());
                cx.notify();
            }
            "enter" if table_focused => {
                if let Some(url) = self.selected_row_url(cx) {
                    crate::open::open_web_url(cx, &url);
                }
            }
            "o" => {
                if let Some(url) = self.selected_row_url(cx) {
                    crate::open::open_web_url(cx, &url);
                }
            }
            "y" if !platform && event.keystroke.modifiers.shift => self.copy_selected_group(cx),
            "y" if !platform => {
                if let Some(url) = self.selected_row_url(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    self.show_feedback(self.noun(cx).choose("PR URL copied", "MR URL copied"), cx);
                }
            }
            "w" if !platform && table_focused => self.toggle_watch(cx),
            "s" if !platform && table_focused => self.show_snooze_menu(window, cx),
            "c" if !platform && table_focused => self.toggle_selected_section(cx),
            "d" if !platform && table_focused && !multi && !modifiers.shift => {
                self.open_reader(window, cx);
                cx.stop_propagation();
            }
            // The selected row's overview (design, 2026-12-11), Details
            // open or not; Back returns to the board as it was.
            "i" if !platform && table_focused && !modifiers.shift => {
                self.read_overview(window, cx);
                cx.stop_propagation();
            }
            // Continue: the last deliberately visited place of this account,
            // whatever the queue, selection or filters (R35).
            "d" if !platform && modifiers.shift && !modifiers.alt && !modifiers.control => {
                let last = self.state.read(cx).recent_places().into_iter().next();
                if let Some(place) = last {
                    self.open_place(place, window, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    /// Read changes for the one focused real row (spec R1). Headers, empty
    /// and multiple selections have no reader, and neither do providers that
    /// cannot read changes.
    pub(super) fn open_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_reader_at(false, window, cx);
    }

    /// View → Expand / Collapse All Comments, Hide Comments: the open
    /// reader's cards.
    fn set_reader_comments(
        &mut self,
        mode: crate::reader::Comments,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((reader, _)) = self.reader.as_ref() {
            reader.update(cx, |reader, cx| reader.set_comments(mode, window, cx));
        }
    }

    /// View → Read Selected PR's Changes: the selected row's changes, on the board only,
    /// never for several rows. It has no key of its own (S2).
    fn read_changes_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_changes_from(false, window, cx);
    }

    /// Mod-Enter: the same, and only with focus in the board's table (Q12,
    /// S2); the binding's context says so too.
    fn read_changes_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_changes_from(true, window, cx);
    }

    fn read_changes_from(&mut self, key: bool, window: &mut Window, cx: &mut Context<Self>) {
        if key && !self.table.focus_handle(cx).contains_focused(window, cx) {
            return;
        }
        let on_board = self.reader.is_none()
            && self.settings.is_none()
            && self.snooze_dialog.is_none()
            && !window.has_active_dialog(cx);
        let typing = self.search.focus_handle(cx).contains_focused(window, cx)
            || self
                .repo_select
                .focus_handle(cx)
                .contains_focused(window, cx);
        if mod_enter_reads_changes(on_board, typing, self.multi_selection_active(cx)) {
            self.open_reader(window, cx);
        }
    }

    /// Read threads (R2): the same reader, opened at the first thread.
    pub(super) fn open_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_reader_at(true, window, cx);
    }

    fn open_reader_at(&mut self, threads: bool, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row(cx);
        self.open_reader_for(row, threads, window, cx);
    }

    /// Read changes for `row`: the selected one, or the row whose inline
    /// action was clicked (hub 1241 #5: that row's identity, whatever the
    /// caret or a refresh did meanwhile; Back returns to it).
    fn open_reader_for(
        &mut self,
        row: Option<BoardRow>,
        threads: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let provider = self.state.read(cx).transport.clone();
        let me = self.state.read(cx).me.clone();
        let reads = provider.reads_changes();
        let target = if threads {
            threads_target(row.as_ref(), reads, me.as_deref())
        } else {
            reader_target(row.as_ref(), reads, me.as_deref())
        };
        let Some(target) = target else {
            return;
        };
        let Some(row) = row else {
            return;
        };
        // `d` reads or resumes the selected row (spec §4); Read threads
        // lands on its threads instead but keeps the saved place and its
        // cutoff (R39, R31, P4).
        let mut target = target;
        target.resume = self.state.read(cx).kept_place(&row.id).cloned();
        self.reader_row = Some(row.id.clone());
        self.show_reader(target, window, cx);
    }

    /// Continue (Shift+D) or a Recent reads entry: reopen a saved place,
    /// with or without its board row (R35, R36).
    pub(super) fn open_place(
        &mut self,
        place: prmarmot_core::reader::place::Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let provider = state.transport.clone();
        if !provider.reads_changes() {
            return;
        }
        let me = state.me.clone();
        let host = web_host(state);
        let row = self
            .table
            .read(cx)
            .delegate()
            .row_by_id(&place.pr_id)
            .cloned();
        let mut target = match row.as_ref() {
            Some(row) => match reader_target(Some(row), true, me.as_deref()) {
                Some(target) => target,
                None => return,
            },
            None => crate::reader::ReaderTarget {
                repo: place.repo.clone(),
                number: place.number,
                title: String::new(),
                url: prmarmot_core::reader::open::PullRef {
                    repo: place.repo.clone(),
                    number: place.number,
                }
                .url_for(provider.noun(), &host),
                me,
                author: None,
                threads: false,
                resume: None,
                layers: None,
                came_from: None,
                known: None,
                thread_comment: None,
            },
        };
        target.resume = Some(place);
        self.reader_row = row.map(|row| row.id);
        self.show_reader(target, window, cx);
    }

    /// View → Open PR… (⌘O / Ctrl+O), the board Search's route and the
    /// reader's More (hub 1411, Task 4): a sheet for one pull request named by
    /// a link or a reference. Only where the provider reads changes (GitHub).
    /// `prefill` is board Search's text when it already names a PR; nothing
    /// reads the clipboard.
    pub(super) fn open_pr_sheet(
        &mut self,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.present_open_pr(prefill, false, window, cx);
    }

    fn present_open_pr(
        &mut self,
        prefill: Option<String>,
        follow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) && !(follow && self.reader_description.is_some()) {
            return;
        }
        if !self.opens_links(cx) {
            return;
        }
        let state = self.state.read(cx);
        let provider = state.transport.clone();
        let noun = provider.noun();
        let host = web_host(state);
        let connection = state.connection;
        let source = window.focused(cx);
        let previous = source.clone();
        // `#123` means the repository on screen: the reader's PR, or the
        // board's one repository; never a highlighted row.
        let here = match &self.reader {
            Some((reader, _)) => Some(reader.read(cx).target().repo.clone()),
            None => state.scope.repository().map(str::to_owned),
        };
        let view = cx.entity().downgrade();
        let opened: open_pr::Opened = std::rc::Rc::new(move |pull, window, cx| {
            let view = view.clone();
            let source = source.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if follow {
                        let Some((_, id)) = this.links.opening.take() else {
                            return;
                        };
                        window.close_dialog_by_id(id, cx);
                        if !this.can_follow(connection, cx) {
                            return;
                        }
                        this.follow_pull(pull, source, window, cx);
                    } else {
                        window.close_dialog(cx);
                        this.open_pulled(pull, window, cx);
                    }
                });
            });
        });
        let view = cx.entity().downgrade();
        let check: open_pr::CheckSignIn = std::rc::Rc::new(move |window, cx| {
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                window.close_dialog(cx);
                let _ = view.update(cx, |this, cx| this.show_config(window, cx));
            });
        });
        let sheet = cx.new(|cx| {
            open_pr::OpenPrSheet::new(host, here, prefill, provider, opened, check, window, cx)
        });
        #[cfg(all(test, feature = "shots"))]
        SHOTS_OPEN_PR
            .with(|slot| *slot.borrow_mut() = Some((cx.entity().downgrade(), sheet.downgrade())));
        let focus = self.return_focus(cx);
        let content = sheet.clone();
        let id = window.open_dialog(cx, move |dialog, _, _| {
            let focus = focus.clone();
            let previous = previous.clone();
            dialog
                .title(prmarmot_core::reader::copy::open_request(noun))
                .w(px(468.))
                .close_button(true)
                .child(content.clone())
                .on_close(move |_, window, cx| match &previous {
                    Some(handle) if follow => handle.focus(window, cx),
                    _ => focus.focus(window, cx),
                })
        });
        if follow {
            self.links.opening = Some((connection, id));
            sheet.update(cx, |sheet, cx| sheet.open(window, cx));
        } else {
            sheet.update(cx, |sheet, cx| sheet.focus(window, cx));
        }
    }

    /// Board Search's route to Open PR…: the sheet, prefilled with what
    /// Search holds when that already names one PR.
    pub(super) fn open_pr_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefill = self.search_reference(cx);
        self.open_pr_sheet(prefill, window, cx);
    }

    /// Board Search's text, when it already names one pull request, to
    /// prefill Open PR…; never a guess from a highlighted row.
    fn search_reference(&self, cx: &App) -> Option<String> {
        let text = self.search.read(cx).value().trim().to_owned();
        let state = self.state.read(cx);
        let host = web_host(state);
        state
            .transport
            .open_reference(&text, &host, state.scope.repository())
            .is_ok()
            .then_some(text)
    }

    /// Open PR… answered: read `pull` in the reader without touching the
    /// board. A row for it on the board lends its Note-free reader target;
    /// otherwise the identity names it. A reader already open is left like
    /// any other (its place saved) and keeps its board return point.
    fn open_pulled(
        &mut self,
        pull: prmarmot_core::reader::comparison::PullIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let me = state.me.clone();
        let row = state
            .rows
            .iter()
            .find(|row| row.repo == pull.repo && row.number == pull.number)
            .cloned();
        let mut target = match row
            .as_ref()
            .and_then(|row| reader_target(Some(row), true, me.as_deref()))
        {
            Some(target) => target,
            None => crate::reader::ReaderTarget {
                repo: pull.repo.clone(),
                number: pull.number,
                title: pull.title.clone(),
                url: pull.html_url.clone(),
                me,
                author: pull.author.clone(),
                threads: false,
                resume: None,
                layers: None,
                came_from: None,
                known: None,
                thread_comment: None,
            },
        };
        // Open PR… knows the stable ID even off the board. Finished reads
        // are absent from Recent reads but still carry their Viewed marks.
        target.resume = state.kept_place(&pull.node_id).cloned();
        target.known = Some(pull);
        if self.reader.is_none() {
            self.reader_row = row.map(|row| row.id);
        }
        self.show_reader(target, window, cx);
    }

    /// The stack or branch tree around a PR, from every loaded row
    /// (R47, R48), not only the rows a filter shows.
    fn layers_for(
        &self,
        repo: &str,
        number: u64,
        cx: &App,
    ) -> Option<prmarmot_core::reader::layers::Layers> {
        let rows = &self.state.read(cx).rows;
        let row = rows
            .iter()
            .find(|row| row.repo == repo && row.number == number)?;
        prmarmot_core::reader::layers::Layers::of_for(
            self.state.read(cx).transport.noun(),
            row,
            rows,
        )
    }

    /// A layer switch (R49): save this reader's place, release it, and
    /// open the other PR at its own place and comparison. The board-return
    /// context stays the row the reading started from.
    fn open_layer(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((reader, _)) = self.reader.as_ref() else {
            return;
        };
        let (repo, from, url) = {
            let target = reader.read(cx).target();
            (target.repo.clone(), target.number, target.url.clone())
        };
        let state = self.state.read(cx);
        let me = state.me.clone();
        let row = state
            .rows
            .iter()
            .find(|row| row.repo == repo && row.number == number)
            .cloned();
        let mut target = match row
            .as_ref()
            .and_then(|row| reader_target(Some(row), true, me.as_deref()))
        {
            Some(target) => target,
            // Gone from the board since: open it by number all the same.
            None => crate::reader::ReaderTarget {
                repo: repo.clone(),
                number,
                title: String::new(),
                url: layer_address(
                    &url,
                    from,
                    (&repo, number),
                    state.transport.noun(),
                    &web_host(state),
                ),
                me,
                author: None,
                threads: false,
                resume: None,
                layers: None,
                came_from: None,
                known: None,
                thread_comment: None,
            },
        };
        target.resume = match row.as_ref() {
            Some(row) => state.kept_place(&row.id).cloned(),
            None => state
                .reading
                .as_ref()
                .and_then(|reading| {
                    reading
                        .places
                        .iter()
                        .find(|p| p.repo == repo && p.number == number)
                })
                .and_then(|p| state.kept_place(&p.pr_id))
                .cloned(),
        };
        target.came_from = Some(from);
        self.show_reader(target, window, cx);
    }

    /// View → Continue Last Read (`None`) or a Recent reads entry by position.
    fn continue_reading(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self
            .state
            .read(cx)
            .recent_places()
            .get(index.unwrap_or(0))
            .cloned();
        if let Some(place) = place {
            self.open_place(place, window, cx);
        }
    }

    /// Done reading, from the reader or a row's menu: the place (saved
    /// first, if the reader had one) leaves Continue and Recent reads. The
    /// board says so with an Undo only when a place was finished; with
    /// none, nothing was recorded and nothing is said.
    fn finish_reading(
        &mut self,
        account: Option<&prmarmot_core::attention::SnapshotNamespace>,
        pr_id: &str,
        place: Option<prmarmot_core::reader::place::Place>,
        cx: &mut Context<Self>,
    ) {
        let finished = self.state.update(cx, |state, cx| {
            state.finish_place(account, pr_id, place, cx)
        });
        let (place, across) = {
            let state = self.state.read(cx);
            (
                state
                    .kept_place(pr_id)
                    .map(|place| (place.repo.clone(), place.number)),
                state.scope.is_all() || self.links.back.is_some(),
            )
        };
        // The linked request can belong to a different repository.
        self.done_notice = match (finished, place) {
            (true, Some((repo, number))) => Some(DoneNotice {
                pr_id: pr_id.to_owned(),
                text: prmarmot_core::reader::copy::done_reading_removed(
                    across.then_some(repo.as_str()),
                    self.noun(cx).prefix(),
                    number,
                )
                .into(),
            }),
            _ => None,
        };
        cx.notify();
    }

    /// The notice's Undo: the place returns where it stood, unopened.
    fn undo_done_reading(&mut self, cx: &mut Context<Self>) {
        if let Some(notice) = self.done_notice.take() {
            self.state
                .update(cx, |state, cx| state.unfinish_place(&notice.pr_id, cx));
        }
        cx.notify();
    }

    /// View → Recent reads → Forget reading position and viewed marks, by
    /// position.
    fn forget_recent(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self
            .state
            .read(cx)
            .recent_places()
            .get(index)
            .map(|place| place.pr_id.clone());
        if let Some(id) = id {
            self.state
                .update(cx, |state, cx| state.forget_place(&id, cx));
        }
    }

    fn show_reader(
        &mut self,
        target: crate::reader::ReaderTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Recent reads, Open PR… and a layer switch all leave the old
        // reader for another one without going back to the board.
        self.close_overview_find(window, cx);
        self.links.back = None;
        self.leave_reading(false, cx);
        self.reader = None;
        self.leave_reader_description(window, cx);
        let provider = self.state.read(cx).transport.clone();
        let defaults = crate::reader::Defaults {
            mode: self.reader_mode,
            syntax: self.reader_syntax,
            resolved: self.reader_resolved,
            comments: self.reader_comments,
        };
        let mut target = target;
        target.layers = self.layers_for(&target.repo, target.number, cx);
        self.done_notice = None;
        self.reader_account = self.state.read(cx).reading_account();
        if self.reader_account.is_some() {
            self.state.update(cx, |state, _| {
                if let Some(pull) = &target.known {
                    state.reading_started(
                        &pull.node_id,
                        crate::reader::places::confirmed_closed(pull),
                    );
                } else if let Some(place) = &target.resume {
                    state.reading_started(&place.pr_id, false);
                }
            });
        }
        let reader =
            cx.new(|cx| crate::reader::ReaderView::new(target, provider, defaults, window, cx));
        let subscription = cx.subscribe_in(
            &reader,
            window,
            |this, sender, event: &crate::reader::ReaderEvent, window, cx| {
                // A checkpoint or late response from the return target must
                // never act on the reader now in front of it.
                if this.reader.as_ref().is_none_or(|(view, _)| view != sender) {
                    return;
                }
                match event {
                    crate::reader::ReaderEvent::Back => this.close_reader(window, cx),
                    crate::reader::ReaderEvent::ShowDescription => {
                        this.show_reader_description(window, cx);
                    }
                    crate::reader::ReaderEvent::ShowShortcuts => {
                        if !window.has_active_dialog(cx) {
                            this.show_shortcuts(window, cx);
                        }
                    }
                    crate::reader::ReaderEvent::ReadingSettings(invoker) => {
                        if !window.has_active_dialog(cx) {
                            this.show_config(window, cx);
                            if let Some(session) = &mut this.settings {
                                // Back to More on close, wherever the menu left
                                // focus while it shut (hub 1203 C).
                                session.return_focus = Some(invoker.clone());
                                session
                                    .view
                                    .update(cx, |settings, cx| settings.show_reading(window, cx));
                            }
                        }
                    }
                    crate::reader::ReaderEvent::CheckSignIn => {
                        if !window.has_active_dialog(cx) {
                            this.show_config(window, cx);
                        }
                    }
                    crate::reader::ReaderEvent::OpenPr => this.open_pr_sheet(None, window, cx),
                    crate::reader::ReaderEvent::Checkpoint => this.save_reader_place(cx),
                    crate::reader::ReaderEvent::ResolvedChanged => this.sync_menus(cx),
                    crate::reader::ReaderEvent::Reading { pr_id, closed } => {
                        if this.reader_account.is_some()
                            && this.reader_account == this.state.read(cx).reading_account()
                        {
                            this.state
                                .update(cx, |state, _| state.reading_started(pr_id, *closed));
                        }
                    }
                    crate::reader::ReaderEvent::Finished(pr_id, place) => {
                        let (pr_id, place) = (pr_id.clone(), place.as_deref().cloned());
                        let account = this.reader_account.clone();
                        this.finish_reading(account.as_ref(), &pr_id, place, cx);
                        this.close_reader(window, cx);
                    }
                    crate::reader::ReaderEvent::OpenLayer(number) => {
                        this.open_layer(*number, window, cx)
                    }
                }
            },
        );
        let root = cx.entity().downgrade();
        let any_root = root.clone();
        reader.update(cx, |reader, _| {
            reader.set_recent(crate::reader::RecentReads {
                any: std::rc::Rc::new(move |cx| {
                    any_root.upgrade().is_some_and(|root| {
                        !root.read(cx).state.read(cx).recent_places().is_empty()
                    })
                }),
                menu: std::rc::Rc::new(move |menu, window, cx| {
                    chrome::recent_reads_menu(root.clone(), menu, window, cx)
                }),
            })
        });
        self.media.update(cx, |media, cx| media.stop_video(cx));
        self.reader = Some((reader, subscription));
        self.sync_menus(cx);
        // The board is hidden from now on, not from the next tick: its
        // selected row must not silence an alert meanwhile (R52).
        self.state
            .update(cx, |state, _| state.set_focused_selection(None, false));
        cx.notify();
    }

    /// Where focus goes when a dialog closes, decided at close: a reload that
    /// finished meanwhile has replaced the code a handle taken at open would
    /// name (N7, earlier finding #10).
    pub(crate) fn return_focus(&self, cx: &Context<Self>) -> ReturnFocus {
        ReturnFocus(cx.entity().downgrade())
    }

    fn focus_target(&self, cx: &App) -> gpui::FocusHandle {
        match (&self.reader, &self.overview) {
            (Some((reader, _)), _) => reader.read(cx).code_focus(cx),
            (None, Some(page)) => page.focus_target(cx),
            (None, None) => self.table.focus_handle(cx),
        }
    }

    /// Back to the board: the reader and everything it holds are dropped
    /// here, and focus returns to the table.
    /// View → Refresh while reading reloads the changes, so it says so.
    pub(crate) fn refresh_menu_label(reading: bool) -> &'static str {
        if reading {
            prmarmot_core::reader::copy::RELOAD_CHANGES
        } else {
            "Refresh"
        }
    }

    /// The menu bar follows the open view, the scope and whether the reader
    /// is open (View → Refresh reads "Reload changes" there, spec §4).
    fn sync_menus(&mut self, cx: &mut Context<Self>) {
        let sign = self.noun(cx).prefix();
        let state = self.state.read(cx);
        let recent: Vec<String> = state
            .recent_places()
            .iter()
            .map(|place| crate::reader::places::menu_label(place, sign))
            .collect();
        let reading = self.reader.as_ref().map(|(reader, _)| {
            let reader = reader.read(cx);
            (
                reader.include_resolved(),
                reader.your_turn_only,
                reader.comments(),
            )
        });
        let reads_changes = state.transport.reads_changes();
        let opens_links = self.opens_links(cx);
        let overview = self.overview_offered(cx);
        let menus = (
            state.mode,
            state.scope.is_all(),
            reading,
            recent,
            (reads_changes, opens_links, overview),
            self.noun(cx),
        );
        if self.menus_for.as_ref() != Some(&menus) {
            let first_view = self.first_view_title(menus.1, cx);
            crate::set_app_menus(
                cx, menus.0, menus.1, first_view, menus.2, &menus.3, menus.4, menus.5,
            );
            self.menus_for = Some(menus);
        }
    }

    /// Save where the open reader is (R38); nothing while its code isn't in.
    pub(super) fn save_reader_place(&mut self, cx: &mut Context<Self>) {
        let Some((reader, _)) = self.reader.as_ref() else {
            return;
        };
        let place = reader.read(cx).place(cx);
        if let (Some(place), Some(account)) = (place, &self.reader_account) {
            self.state
                .update(cx, |state, cx| state.save_place(account, place, cx));
        }
    }

    /// Unlike a checkpoint, leaving consumes any confirmation of closure,
    /// including one received while reading without moving in the diff.
    fn leave_reading(&self, quitting: bool, cx: &mut App) {
        let (Some((reader, _)), Some(account)) = (&self.reader, &self.reader_account) else {
            return;
        };
        let reader = reader.read(cx);
        let place = reader.place(cx);
        let closed = reader.closed_id().map(str::to_owned);
        self.state.update(cx, |state, cx| {
            state.leave_reading(account, place, closed, quitting, cx)
        });
    }

    fn close_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Back flushes the place before the reader goes (R38).
        self.leave_reading(false, cx);
        self.leave_reader_description(window, cx);
        if let Some((reader, _)) = self.reader.take() {
            self.reader_mode = reader.read(cx).mode();
            // Measurement: say whether Back really released the reader.
            #[cfg(feature = "perf")]
            {
                let view = reader.downgrade();
                let diff = reader.read(cx).diff_state();
                drop(reader);
                cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(2))
                        .await;
                    cx.update(|_| {
                        eprintln!(
                            "prmarmot perf: reader released: view={} diff={}",
                            view.upgrade().is_none(),
                            diff.is_none_or(|d| d.upgrade().is_none())
                        );
                    });
                })
                .detach();
            }
        }
        if self.return_from_link(window, cx) {
            return;
        }
        // Back to the overview the reader was opened from, or the board.
        match self.overview.as_ref() {
            Some(page) => page.focus.focus(window, cx),
            None => self.table.focus_handle(cx).focus(window, cx),
        }
        self.refresh_description(false, cx);
        // The board left behind is still here; say so if the row is not
        // (R3). Selection is kept by ID through refreshes.
        if let Some(id) = self.reader_row.take() {
            let present = self.table.read(cx).delegate().row_by_id(&id).is_some();
            if !present {
                let noun = self.noun(cx).choose("pull request", "merge request");
                self.show_feedback(format!("This {noun} is no longer on this board."), cx);
            }
        }
        self.sync_menus(cx);
        cx.notify();
    }

    fn show_notification_help(
        &self,
        permission: crate::platform::NotificationPermission,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let noun = self.noun(cx);
        crate::notification_help::open_notification_help(
            window,
            cx,
            permission,
            noun,
            move |permission, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.notification_help_shown = false;
                    #[cfg(target_os = "macos")]
                    if permission == crate::platform::NotificationPermission::NotDetermined {
                        this.state.read(cx).request_notification_permission();
                        return;
                    }
                    let _ = permission;
                    this.state.read(cx).check_notification_permission();
                });
            },
        );
    }

    /// Write a copied board group: HTML + plain text where the platform
    /// clipboard supports it, plain text otherwise.
    fn copy_group(&mut self, copy: crate::table::GroupCopy, cx: &mut Context<Self>) {
        use prmarmot_core::share::{ShareFormat, SharePayload};
        let SharePayload { html, plain } = copy.payload;
        let rich = html
            .as_deref()
            .is_some_and(|html| crate::platform::write_rich_clipboard(html, &plain));
        if !rich {
            cx.write_to_clipboard(ClipboardItem::new_string(plain));
        }
        let what = match copy.format {
            ShareFormat::Urls => "URL",
            _ => self.noun(cx).short(),
        };
        let how = match copy.format {
            ShareFormat::List if rich => " as a list",
            ShareFormat::Table if rich => " as a table",
            ShareFormat::List | ShareFormat::Table => " as text",
            ShareFormat::Markdown => " as Markdown",
            ShareFormat::Urls => "",
        };
        let plural = if copy.count == 1 { "" } else { "s" };
        self.show_feedback(format!("Copied {} {what}{plural}{how}", copy.count), cx);
    }

    /// `Y`: copy the group containing the selected PR as a list, or the
    /// selection when it is several rows.
    fn copy_selected_group(&mut self, cx: &mut Context<Self>) {
        let copy = {
            let table = self.table.read(cx);
            if table.delegate().multi_active() {
                table
                    .delegate()
                    .selection_copy(prmarmot_core::share::ShareFormat::List)
            } else {
                table.selected_row().and_then(|row_ix| {
                    let delegate = table.delegate();
                    let label = delegate.group_label_at(row_ix)?;
                    delegate.group_copy(&label, prmarmot_core::share::ShareFormat::List)
                })
            }
        };
        if let Some(copy) = copy {
            self.copy_group(copy, cx);
        }
    }

    fn row_action(
        &mut self,
        pr_id: &str,
        action: crate::table::RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::table::RowAction;
        let Some(row) = self.table.read(cx).delegate().row_by_id(pr_id).cloned() else {
            return; // gone from the board since the click
        };
        match action {
            RowAction::Open => {
                crate::open::open_web_url(cx, &row.url);
            }
            RowAction::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.show_feedback("Copied to clipboard", cx);
            }
            RowAction::Read => self.open_reader_for(Some(row), false, window, cx),
            // The right-clicked row's, whichever is selected; the selection
            // and Details stay as they are for Back.
            RowAction::Overview => {
                if self.reader.is_none() && self.overview.is_none() && self.reads_descriptions(cx) {
                    self.open_overview_for(row, window, cx);
                }
            }
            RowAction::DoneReading => {
                let account = self.state.read(cx).reading_account();
                self.finish_reading(account.as_ref(), &row.id, None, cx);
            }
            RowAction::Watch => self.watch_row(&row, cx),
            RowAction::Snooze => self.snooze_row(row, window, cx),
            RowAction::CancelSnooze => self
                .state
                .update(cx, |state, cx| state.cancel_snooze(&row.id, cx)),
            RowAction::Details => {
                let index = self
                    .table
                    .read(cx)
                    .delegate()
                    .display_index_of_url(&row.url);
                if let Some(index) = index {
                    self.table
                        .update(cx, |table, cx| table.set_selected_row(index, cx));
                    self.set_details_open(true, cx);
                    cx.notify();
                }
            }
        }
    }

    fn selected_row(&self, cx: &App) -> Option<prmarmot_core::board::BoardRow> {
        let table = self.table.read(cx);
        table
            .selected_row()
            .and_then(|index| table.delegate().row(index))
            .cloned()
    }

    fn toggle_watch(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row(cx) else {
            return;
        };
        self.watch_row(&row, cx);
    }

    fn watch_row(&mut self, row: &prmarmot_core::board::BoardRow, cx: &mut Context<Self>) {
        if let Some(message) = self
            .state
            .update(cx, |state, cx| state.toggle_watch(row, cx))
        {
            // The watch bumped the state's generation; its observer syncs
            // the table.
            self.show_feedback_owned(message, cx);
        }
    }

    fn show_feedback_owned(&mut self, message: String, cx: &mut Context<Self>) {
        self.feedback = None;
        self.repo_status = message;
        cx.notify();
    }

    fn show_snooze_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row(cx) else {
            return;
        };
        self.snooze_row(row, window, cx);
    }

    fn snooze_row(
        &mut self,
        row: prmarmot_core::board::BoardRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::attention_state::AttentionState;
        let already = self.state.read(cx).snooze_description(&row.id).is_some();
        let waiting_on_author = self
            .state
            .read(cx)
            .me
            .as_deref()
            .and_then(|me| AttentionState::waiting_on_author(&row, me))
            .map(|waiting| {
                let label = crate::attention_state::snooze_description_local(
                    &AttentionState::snooze_for(&row, waiting.clone()),
                );
                (label, waiting)
            });
        // The dialog names the PR, not just its number; a long title is
        // shortened so the title line stays one line.
        let title = {
            let mut title: String = row.title.chars().take(44).collect();
            if row.title.chars().count() > 44 {
                title.push('…');
            }
            format!("Snooze {}{} · {title}", self.noun(cx).prefix(), row.number)
        };
        let row = vec![row];
        let picks = snooze_picks(&row, waiting_on_author, already);
        self.open_snooze_dialog(title, row, picks, window, cx);
    }

    /// Await one delivered notification's click as a task, keeping at most
    /// [`crate::platform::MAX_NOTIFICATION_WAITERS`]: past that the oldest
    /// wait is dropped, so a long session of ignored notifications never
    /// stops new ones from being delivered or clicked.
    #[cfg(target_os = "macos")]
    fn await_notification_click(
        &mut self,
        pending: crate::platform::PendingClick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        while self.notification_clicks.len() >= crate::platform::MAX_NOTIFICATION_WAITERS {
            self.notification_clicks.pop_front();
        }
        let wait = cx.spawn_in(window, async move |this, cx| {
            if let Some((pr_id, url)) = pending.opened().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.select_notification_pr(pr_id, url, cx);
                });
            }
        });
        self.notification_clicks.push_back(wait);
    }

    /// Details' lower-layer chip: select that PR on the board as it is
    /// filtered and sorted. A folded section holding it unfolds, as its
    /// header's own click would: the chip is the explicit ask.
    pub(crate) fn reveal_pr(&mut self, pr_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = self.table.read(cx).delegate().folded_section_of(pr_id) {
            self.toggle_section(kind, cx);
        }
        if let Some(ix) = self.table.read(cx).delegate().display_index_of_id(pr_id) {
            self.table.update(cx, |table, cx| {
                table.set_selected_row(ix, cx);
                table.scroll_to_row(ix, cx);
            });
            self.table.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn select_notification_pr(&mut self, pr_id: String, url: String, cx: &mut Context<Self>) {
        self.sync_table(cx);
        if let Some(index) = self.table.read(cx).delegate().display_index_of_url(&url) {
            self.table.update(cx, |table, cx| {
                table.set_selected_row(index, cx);
                table.scroll_to_row(index, cx);
            });
            return;
        }
        let watched = self.state.read(cx).watched_fallback(&pr_id);
        let (url, feedback) = crate::state::off_board_click(url, watched, self.noun(cx));
        crate::open::open_web_url(cx, &url);
        self.show_feedback_owned(feedback, cx);
    }

    fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.details_open {
            self.set_details_open(false, cx);
        } else {
            if self.selected_row_url(cx).is_none() {
                self.table.update(cx, |table, cx| {
                    let first = (0..table.delegate().display_len())
                        .find(|&ix| table.delegate().row(ix).is_some());
                    if let Some(ix) = first {
                        table.set_selected_row(ix, cx);
                        table.scroll_to_row(ix, cx);
                    }
                });
            }
            let open = self.selected_row_url(cx).is_some();
            self.set_details_open(open, cx);
        }
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

// The header sentence, the toggle tooltips and the two duration phrasings
// live in `prmarmot_core::status`, so the iPad shows the same words.
use prmarmot_core::status::{
    relative, BadgeName, HeaderCounts, RefreshProgress, AGENT_TOGGLE_LABEL, APPROVED_TOGGLE_LABEL,
    NEEDS_YOU_TOGGLE_LABEL, RECENT_FIRST_TOGGLE_LABEL, REFRESH_NOTE, REFRESH_NOW_LABEL,
    STALE_TOGGLE_LABEL, SYNC_STATUS_NOTE,
};

/// The `is:stale` chip the Stale quick filter adds and removes.
/// Filters' three choices, each a search token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickFilter {
    Stale,
    Agent,
    Approved,
}

/// How many of Filters' choices the search holds (Amp, hub 1562 3b): its
/// tokens are the one record of them; other terms are not counted.
pub(crate) fn quick_filters_on(chips: &[FilterChip]) -> usize {
    [stale_chip(), agent_chip(), approved_chip()]
        .iter()
        .filter(|chip| chips.iter().any(|held| held.same_as(chip)))
        .count()
}

pub(crate) fn stale_chip() -> FilterChip {
    FilterChip::new(Qualifier::Is, "stale")
}

/// The `is:agent` chip the Agents quick filter adds and removes.
pub(crate) fn agent_chip() -> FilterChip {
    FilterChip::new(Qualifier::Is, "agent")
}

/// The `state:approved` chip the Approved quick filter adds and removes.
pub(crate) fn approved_chip() -> FilterChip {
    FilterChip::new(Qualifier::State, "approved")
}

/// What the table area shows, derived from `AppState` truth (`last_synced` /
/// back-off / error) rather than the row `generation` — so an unseen queue or a
/// first-fetch failure never renders a contradictory "empty" or "Loading…".
enum BodyState {
    Loaded,
    /// Every repository on a provider that shows one at a time: choose one.
    ChooseRepository,
    Setup(SetupStatus),
    Loading(String),
    Paused(String),
    Failed(String),
}

fn checking_empty(
    noun: RequestNoun,
    age: Option<i64>,
    has_rows: bool,
    filtered: bool,
) -> Option<String> {
    match (age, has_rows, filtered) {
        (Some(_), true, _) => Some("No matches in the saved rows. Checking for updates…".into()),
        (Some(age), false, _) => Some(format!(
            "Checking for {}s… Last synced {}.",
            noun.short(),
            relative(age)
        )),
        (None, true, _) => Some("No matches yet. Still loading…".into()),
        (None, false, true) => Some("Checking for matches…".into()),
        (None, false, false) => None,
    }
}

fn check_result(check: &AutomaticCheck) -> Option<&CheckResult> {
    match check {
        AutomaticCheck::NotDue(result) => result.as_ref(),
        AutomaticCheck::Completed { result, .. } => Some(result),
        AutomaticCheck::Disabled | AutomaticCheck::InProgressElsewhere => None,
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}

/// "45s" / "3m" / "1h 5m" — compact, for the back-off retry countdown.
impl RootView {
    /// The board table, its delegate calling back into this view by handle.
    fn build_table(
        mode: Mode,
        all_repos: bool,
        noun: RequestNoun,
        initial_class: TableWidthClass,
        initial_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TableState<BoardTableDelegate>> {
        let view = cx.entity().downgrade();
        let table = cx.new(|cx| {
            let mut delegate = BoardTableDelegate::new(mode, all_repos);
            delegate.noun = noun;
            let group_view = view.clone();
            let empty_view = view.clone();
            let filter_view = view.clone();
            let section_view = view.clone();
            delegate.on_section_toggle = Some(std::rc::Rc::new(move |kind, _, cx| {
                let _ = section_view.update(cx, |this, cx| this.toggle_section(kind, cx));
            }));
            delegate.on_filter_click = Some(std::rc::Rc::new(move |chip, window, cx| {
                let _ = filter_view.update(cx, |this, cx| this.filter_by(chip, window, cx));
            }));
            let selection_view = view.clone();
            delegate.on_row_action = Some(std::rc::Rc::new(move |pr_id, action, window, cx| {
                let _ = view.update(cx, |this, cx| this.row_action(&pr_id, action, window, cx));
            }));
            delegate.on_selection_action = Some(std::rc::Rc::new(move |action, window, cx| {
                let _ =
                    selection_view.update(cx, |this, cx| this.selection_action(action, window, cx));
            }));
            delegate.on_group_copy = Some(std::rc::Rc::new(move |copy, _, cx| {
                let _ = group_view.update(cx, |this, cx| this.copy_group(copy, cx));
            }));
            delegate.on_empty_action = Some(std::rc::Rc::new(move |action, window, cx| {
                let _ = empty_view.update(cx, |this, cx| this.empty_action(action, window, cx));
            }));
            delegate.set_columns(
                initial_class,
                columns_for(mode, initial_class, initial_width, all_repos),
            );
            TableState::new(delegate, window, cx)
                .sortable(false)
                .col_movable(false)
                .col_resizable(true)
                .row_selectable(true)
        });
        #[cfg(all(test, feature = "shots"))]
        crate::table::SHOTS_TABLE.with(|slot| *slot.borrow_mut() = Some(table.downgrade()));
        #[cfg(all(test, feature = "shots"))]
        SHOTS_ROOT.with(|slot| *slot.borrow_mut() = Some(cx.entity().downgrade()));
        table
    }

    /// The repository picker: All repositories first, then the configured
    /// and pinned ones; discovery fills in the rest when it first opens.
    fn build_repo_select(
        state: &Entity<AppState>,
        words: PickerWords,
        repos: &[String],
        chosen: Rc<Cell<Option<RepoAction>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SelectState<RepoList>> {
        let current = scope_label(&state.read(cx).scope, words);
        // Refresh repositories joins once the provider is known: the
        // picker's first open lists it (`sync_repo_list`).
        let list = RepoList::new(
            &RepoListInput {
                words,
                pinned: &[],
                repos,
                all: true,
                count: "",
                discovery: false,
                current: None,
            },
            chosen,
        );
        let selected = list.position(&current);
        let select = cx.new(|cx| SelectState::new(list, selected, window, cx).searchable(true));
        cx.subscribe_in(
            &select,
            window,
            |this: &mut Self, _, event: &SelectEvent<RepoList>, window, cx| {
                let SelectEvent::Confirm(chosen) = event;
                if let Some(action) = this.repo_action.take() {
                    this.run_repo_action(action, window, cx);
                    cx.defer_in(window, |this, window, cx| {
                        this.table.focus_handle(cx).focus(window, cx);
                    });
                    return;
                }
                let Some(repo) = chosen else {
                    return;
                };
                this.select_scope(scope_from_label(repo), cx);
                // The picker focuses itself after it confirms; give the
                // keyboard back to the board once it has, as the pinned
                // repository chips do, or Space and the arrows do nothing.
                cx.defer_in(window, |this, window, cx| {
                    this.table.focus_handle(cx).focus(window, cx);
                });
            },
        )
        .detach();
        // 0.6 renders the trigger from the filtered cursor, not the committed
        // value. Restore the full list on close (Escape or outside click).
        // Focusable exposes the popup handle while open, the trigger otherwise.
        let trigger = select.focus_handle(cx);
        let mut was_open = false;
        cx.observe_in(
            &select,
            window,
            move |this: &mut Self, select, window, cx| {
                let open = select.focus_handle(cx) != trigger;
                let closed = was_open && !open;
                if open && !was_open {
                    this.sync_repo_list(window, cx);
                    if !this.repos_discovered {
                        this.discover_repos(window, cx);
                    }
                }
                was_open = open;
                if let Some(current) = select.read(cx).selected_value().cloned().filter(|_| closed)
                {
                    select.update(cx, |select, cx| {
                        select.set_selected_value(&current, window, cx);
                        cx.notify();
                    });
                }
            },
        )
        .detach();
        select
    }

    /// The search box: a finished `label:x` becomes a chip, the rest filters.
    fn build_search(
        mode: Mode,
        noun: RequestNoun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder(mode, noun)));
        cx.subscribe_in(
            &search,
            window,
            |this: &mut Self, input, event: &InputEvent, window, cx| {
                let all = match event {
                    InputEvent::Change => false,
                    InputEvent::PressEnter { .. } => true,
                    // An empty box closes when you leave it; `/` reopens it.
                    InputEvent::Blur => {
                        if !this.filtering() {
                            this.search_open = false;
                            cx.notify();
                        }
                        return;
                    }
                    _ => return,
                };
                // A finished `label:x` becomes a chip; the field keeps the words.
                let text = input.read(cx).value().to_string();
                let (chips, rest) = take_filter_chips(&text, all);
                if !chips.is_empty() {
                    for chip in chips {
                        this.add_filter_chip(chip, cx);
                    }
                    input.update(cx, |input, cx| input.set_value(rest.clone(), window, cx));
                }
                this.filter_text = rest;
                this.sync_table(cx);
            },
        )
        .detach();
        search
    }

    /// Push new rows into the table only when a fetch actually landed —
    /// gate the observer on generation (the PRFlow infinite-observer trap).
    /// On a mode switch, restore that queue's remembered selection + scroll
    /// once its rows are in place; on a plain refresh, keep the current
    /// selection but clamp it if the row count shrank.
    fn observe_state(state: &Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            state,
            window,
            |this, state, event: &crate::state::freshness::ReaderRefresh, window, cx| {
                let Some((reader, _)) = &this.reader else {
                    return;
                };
                if this.reader_account != state.read(cx).reading_account() {
                    return;
                }
                if let Some(revision) = &event.revision {
                    let previous = this
                        .links
                        .back
                        .as_ref()
                        .and_then(|from| from.reader.as_ref());
                    for view in std::iter::once(reader).chain(previous.map(|(view, _)| view)) {
                        if view.read(cx).accepts_refresh(event) {
                            view.update(cx, |reader, cx| {
                                reader.observe_revision(event.started, revision, cx)
                            });
                        }
                    }
                } else if reader.read(cx).accepts_refresh(event) && window.is_visible() {
                    state.update(cx, |state, cx| {
                        state.check_off_board(event, this.refresh, cx)
                    });
                }
            },
        )
        .detach();
        cx.observe_in(state, window, |this: &mut Self, state, window, cx| {
            this.link_connection_changed(window, cx);
            // The view can change without a window at hand (a scope change
            // falls back from All open), so the placeholder follows it here.
            let mode = state.read(cx).mode;
            // Another account signed in under an open reader: close it.
            // Its place is not saved into the new account (R46).
            // A reader opened before any account loaded saves nowhere and
            // stays open.
            if this.reader.is_some()
                && this.reader_account.is_some()
                && this.reader_account != state.read(cx).reading_account()
            {
                this.close_reader(window, cx);
            }
            this.sync_menus(cx);
            if this.placeholder_mode != mode {
                this.placeholder_mode = mode;
                let noun = this.noun(cx);
                this.search.update(cx, |input, cx| {
                    input.set_placeholder(search_placeholder(mode, noun), window, cx)
                });
            }
            // The pickers drop or keep the All row as the provider can
            // serve it (the configured one until it connects).
            let all = this.capabilities(cx).all_repositories;
            if all != this.picker_all {
                this.picker_all = all;
                this.sync_repo_list(window, cx);
            }
            // Waiting for a repository: the board offers its own picker.
            let awaits = state.read(cx).awaits_repository();
            if awaits && this.choose_select.is_none() {
                let words = this.picker_words(cx);
                let select = Self::build_repo_select(
                    &state,
                    words,
                    &this.repo_names.clone(),
                    this.repo_action.clone(),
                    window,
                    cx,
                );
                this.choose_select = Some(select);
                this.sync_repo_list(window, cx);
            } else if !awaits && this.choose_select.is_some() {
                // A repository was chosen: the board's picker goes, and the
                // header's names it.
                this.choose_select = None;
                this.sync_repo_list(window, cx);
            }
            // Discovery waits for the first board (or for the picker to
            // open) rather than competing with it for the connection; with
            // no board until a repository is chosen, it runs at once.
            if !this.repos_discovered && (state.read(cx).first_fetch_done() || awaits) {
                this.discover_repos(window, cx);
            }
            let generation = state.read(cx).generation;
            if generation != this.seen_generation {
                this.sync_table(cx);
                this.seen_generation = generation;
                // Load more's rows join their sections, not the bottom.
                if let Some((_, added)) = state
                    .read(cx)
                    .loaded_more
                    .filter(|&(landed, _)| landed == generation)
                {
                    this.show_feedback(this.noun(cx).loaded_more_text(added), cx);
                }
            }
            cx.notify();
        })
        .detach();
    }
}

impl RootView {
    /// The board itself: the table once a queue loaded, else the reason it
    /// has not, as the setup screen, a line, or an error with Retry.
    fn render_body(&self, body: BodyState, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        if self.visible_count == 0 || !matches!(body, BodyState::Loaded) {
            self.table_top.set(None);
        }
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .text_size(type_size::BODY)
            .map(|this| match body {
                // bordered defaults to TRUE — at full bleed the outer
                // border + rounded corners fight the window edge
                // (spec §5: header border is the only separator). Once
                // loaded, the delegate's own render_empty shows the
                // queue-specific "nothing here" — correct, because we
                // now KNOW the queue is empty.
                BodyState::Loaded if self.visible_count == 0 && self.filtering() => this.child(
                    h_flex()
                        .size_full()
                        .justify_center()
                        .text_color(theme.muted_foreground)
                        .child(self.no_match_text(cx)),
                ),
                BodyState::Loaded => {
                    // Finish the row adjustment from sync_table before the
                    // list paints, once the new header height is known.
                    let top = self.table_top.clone();
                    let page = self.state.read(cx).page_generation;
                    let scroll = self.table.read(cx).vertical_scroll_handle.clone();
                    let probe = gpui::canvas(
                        move |bounds, _, _| {
                            if let Some((old_page, y)) = top.replace(Some((page, bounds.top()))) {
                                if page != old_page && bounds.top() != y {
                                    let handle = &scroll.0.borrow().base_handle;
                                    let mut offset = handle.offset();
                                    offset.y += y - bounds.top();
                                    handle.set_offset(offset);
                                }
                            }
                        },
                        |_, _, _, _| {},
                    );
                    this.relative()
                        .when(self.visible_count > 0, |this| {
                            this.child(probe.absolute().top_0().left_0().size_full())
                        })
                        .child(
                            DataTable::new(&self.table)
                                .with_size(self.width_class.row_size())
                                .header_row_height(px(30.))
                                .stripe(false)
                                .bordered(false),
                        )
                }
                BodyState::Setup(setup) => this.child(self.render_setup(setup, cx)),
                BodyState::ChooseRepository => this.child(self.render_choose_repository(cx)),
                BodyState::Loading(text) | BodyState::Paused(text) => this.child(
                    h_flex()
                        .size_full()
                        .justify_center()
                        .text_color(theme.muted_foreground)
                        .child(text),
                ),
                BodyState::Failed(text) => this.child(
                    v_flex()
                        .size_full()
                        .gap_3()
                        .items_center()
                        .justify_center()
                        .px_4()
                        .child(div().max_w(px(640.)).text_color(theme.danger).child(text))
                        .child(
                            crate::skin::quiet(Button::new("retry-board"), cx)
                                .label("Retry")
                                .tooltip("Retry loading this queue · r")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.state.update(cx, |state, cx| state.refresh(cx));
                                    this.focus_handle.focus(window, cx);
                                })),
                        ),
                ),
            })
    }

    /// The board while it waits for a repository on a provider that shows
    /// one at a time: what it shows, and its own picker to choose one (design
    /// ruling, 2026-12-11). No fetch, countdown or Retry: choosing is the
    /// remedy.
    fn render_choose_repository(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let words = self.picker_words(cx);
        let name = self.state.read(cx).transport.display_name();
        v_flex()
            .size_full()
            .gap_3()
            .items_center()
            .justify_center()
            .px_4()
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(format!("{name} shows one {} at a time.", words.one)),
            )
            .children(self.choose_select.as_ref().map(|select| {
                div()
                    .id("choose-repository")
                    .relative()
                    .w(px(260.))
                    .children(shots_probe("choose-repository"))
                    .child(
                        Select::new(select)
                            .small()
                            .menu_width(px(420.))
                            .placeholder(words.choose)
                            .search_placeholder(words.search)
                            .accessibility_label(words.choose),
                    )
            }))
    }

    /// Glacier: the table and Details on one sheet, inset from the window
    /// by a gutter, with a boundary, rounded corners and a shadow.
    fn render_sheet(&self, body: BodyState, details_right: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        div()
            .flex_1()
            .min_h_0()
            .px(px(crate::skin::SHEET_GUTTER))
            .pt(px(crate::skin::SHEET_GUTTER_TOP))
            .pb(px(crate::skin::SHEET_GUTTER))
            .child(
                v_flex()
                    .size_full()
                    .rounded(px(crate::skin::SHEET_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow(crate::skin::sheet_shadow(cx))
                    .overflow_hidden()
                    .p(px(crate::skin::SHEET_PAD))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_start()
                            .child(self.render_body(body, cx))
                            .when(details_right, |row| {
                                row.child(self.render_details(true, cx))
                            }),
                    )
                    .when(self.details_open && !details_right, |sheet| {
                        sheet.child(self.render_details(false, cx))
                    }),
            )
    }
}

impl Focusable for RootView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RootView {
    /// The window while a reader is open: the title bar and the reader. No
    /// board handler is attached, so no reader input reaches the hidden
    /// board (spec R50); only window and app actions stay.
    fn render_reader_window(
        &self,
        reader: Entity<crate::reader::ReaderView>,
        glacier: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = cx.theme().clone();
        v_flex()
            .id("reader-window")
            .size_full()
            .relative()
            .bg(if glacier {
                crate::skin::Chrome::background(cx)
            } else {
                theme.background
            })
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_config(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowAbout, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_about(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleIncludeResolved, _, cx| {
                if let Some((reader, _)) = this.reader.as_ref() {
                    reader.update(cx, |reader, cx| {
                        let include = !reader.include_resolved();
                        reader.set_include_resolved(include, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ExpandAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Expanded, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CollapseAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Collapsed, window, cx)
            }))
            .on_action(cx.listener(|this, _: &HideAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Hidden, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ContinueReading, window, cx| {
                this.continue_reading(None, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenPr, window, cx| this.open_pr_sheet(None, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ReadChanges, window, cx| this.read_changes_menu(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ReadChangesKey, window, cx| {
                    this.read_changes_key(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ReadOverview, window, cx| this.read_overview(window, cx)),
            )
            .on_action(cx.listener(|this, action: &OpenRecentRead, window, cx| {
                this.continue_reading(Some(action.index), window, cx)
            }))
            .on_action(cx.listener(|this, action: &ForgetRecentRead, _, cx| {
                this.forget_recent(action.index, cx)
            }))
            .on_action(cx.listener(|this, _: &ClearReadingHistory, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.confirm_clear_places(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_shortcuts(window, cx);
                }
            }))
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            // Mod-R reloads the reader's changes, never the hidden board (§4).
            .on_action({
                let reader = reader.clone();
                move |_: &RefreshBoard, window, cx| {
                    // Never behind a dialog: its result would land unseen (N7).
                    if !window.has_active_dialog(cx) {
                        reader.update(cx, |reader, cx| reader.reload_from_menu(window, cx));
                    }
                }
            })
            // Mod-F / Edit → Find: Find in loaded changes, never the hidden
            // board's search (§4).
            .on_action({
                let reader = reader.clone();
                move |_: &FocusSearch, window, cx| {
                    if !window.has_active_dialog(cx) {
                        reader.update(cx, |reader, cx| reader.find_from_menu(window, cx));
                    }
                }
            })
            .child(TitleBar::new().when(glacier, |bar| bar.bg(gpui::transparent_black())))
            .when(self.reader_description.is_none(), |view| {
                view.children(self.reading_notices(cx.weak_entity(), cx))
            })
            .child(div().flex_1().min_h_0().child(reader))
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.detail_chips_in_bar, self.detail_title_whole) = self.detail_chips_fit(window, cx);
        // Body state from truth, not `generation` (which also bumps on a switch
        // to an unseen queue and on a repo change): a queue has loaded ONLY
        // once a fetch succeeded (`last_synced`). Otherwise show the real
        // reason it's not showing rows — paused for back-off, a first-fetch
        // error, or still loading — never a stale "Loading…" over an error or
        // a premature "empty" over a fetch in flight (critique #6).
        let body = {
            let s = self.state.read(cx);
            let checking = || {
                if self.visible_count != 0
                    || !s.syncing()
                    || s.error.is_some()
                    || s.pause_text().is_some()
                {
                    return None;
                }
                unavailable_filter_text(&self.unavailable_filter_terms(cx)).or_else(|| {
                    checking_empty(
                        self.noun(cx),
                        s.last_synced.map(|t| (Local::now() - t).num_seconds()),
                        !s.rows.is_empty(),
                        self.filtering() || self.changed_only || self.needs_you_only,
                    )
                })
            };
            if s.setup != SetupStatus::Ready {
                BodyState::Setup(s.setup.clone())
            } else if s.awaits_repository() {
                BodyState::ChooseRepository
            } else if let Some(text) = checking() {
                BodyState::Loading(text)
            } else if s.last_synced.is_some() || s.showing_preview() {
                // Early rows of a first load stay up when its rest fails;
                // the status line says why.
                BodyState::Loaded
            } else if let Some(paused) = s.pause_text() {
                BodyState::Paused(paused)
            } else if let Some(err) = s.error_text() {
                BodyState::Failed(format!("Couldn't load — {err}"))
            } else {
                BodyState::Loading(s.fetch_progress_text().unwrap_or_else(|| {
                    self.noun(cx)
                        .queue_loading_text(s.mode, s.scope.is_all())
                        .to_string()
                }))
            }
        };
        #[cfg(all(test, feature = "shots"))]
        SHOTS_LOADING.with(|slot| {
            *slot.borrow_mut() = match &body {
                BodyState::Loading(text) => Some(text.clone()),
                _ => None,
            }
        });
        let glacier = crate::skin::glacier(cx);
        if (glacier || self.width_class.narrow()) && matches!(body, BodyState::Loaded) {
            self.fit_to_content(window, cx);
        }
        let preview = self.settings.as_ref().and_then(|session| {
            session
                .view
                .read(cx)
                .previewing
                .then(|| session.view.clone())
        });
        // A short entrance, never a ticking background task. Closing snaps
        // immediately; Base also snaps when Reduce Motion is enabled.
        let preview_opacity = gpui_base::motion::transition(
            "appearance-preview-opacity",
            if preview.is_some() { 1f32 } else { 0f32 },
            gpui_base::motion::Transition::new(if preview.is_some() {
                Duration::from_millis(140)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        let theme = cx.theme().clone();
        if let Some((reader, _)) = &self.reader {
            return self
                .render_reader_window(reader.clone(), glacier, cx)
                .into_any_element();
        }
        if self.overview.is_some() {
            self.focus_arrived_entry(window, cx);
            return self.render_overview_window(glacier, cx).into_any_element();
        }
        let details_right = self.details_open && self.details_on_right(cx);

        v_flex()
            .size_full()
            .relative()
            .bg(if glacier {
                crate::skin::Chrome::background(cx)
            } else {
                theme.background
            })
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .when(self.details_open, |view| {
                view.key_context("PrmarmotDetails")
            })
            .on_action(cx.listener(|this, _: &CloseDetails, window, cx| {
                this.set_details_open(false, cx);
                this.table.focus_handle(cx).focus(window, cx);
                cx.notify();
            }))
            // Backspace in an empty search box removes the last chip.
            .capture_action(cx.listener(
                |this, _: &gpui_component::input::Backspace, window, cx| {
                    if this.filter_text.is_empty()
                        && !this.filter_chips.is_empty()
                        && this.search.focus_handle(cx).is_focused(window)
                    {
                        this.filter_chips.pop();
                        this.sync_table(cx);
                        cx.stop_propagation();
                    }
                },
            ))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.open_search(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_config(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
                this.check_for_updates_now(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowAbout, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_about(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleIncludeResolved, _, cx| {
                if let Some((reader, _)) = this.reader.as_ref() {
                    reader.update(cx, |reader, cx| {
                        let include = !reader.include_resolved();
                        reader.set_include_resolved(include, cx)
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &ExpandAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Expanded, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CollapseAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Collapsed, window, cx)
            }))
            .on_action(cx.listener(|this, _: &HideAllComments, window, cx| {
                this.set_reader_comments(crate::reader::Comments::Hidden, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ContinueReading, window, cx| {
                this.continue_reading(None, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenPr, window, cx| this.open_pr_sheet(None, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ReadChanges, window, cx| this.read_changes_menu(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ReadChangesKey, window, cx| {
                    this.read_changes_key(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ReadOverview, window, cx| this.read_overview(window, cx)),
            )
            .on_action(cx.listener(|this, action: &OpenRecentRead, window, cx| {
                this.continue_reading(Some(action.index), window, cx)
            }))
            .on_action(cx.listener(|this, action: &ForgetRecentRead, _, cx| {
                this.forget_recent(action.index, cx)
            }))
            .on_action(cx.listener(|this, _: &ClearReadingHistory, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.confirm_clear_places(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_shortcuts(window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &ShowFirstView, _, cx| this.select_mode(Mode::Authored, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowReviewQueue, _, cx| this.select_mode(Mode::Review, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowAllOpen, _, cx| this.select_mode(Mode::AllOpen, cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshBoard, _, cx| this.refresh_board(cx)))
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_key_down(cx.listener(Self::handle_key_down))
            .when(glacier, |root| root.child(crate::skin::Chrome::grain(cx)))
            .map(|root| {
                let (header, status_line) = self.render_header(window, cx);
                root.child(
                    TitleBar::new()
                        .when(glacier, |bar| bar.bg(gpui::transparent_black()))
                        .child(header),
                )
                .children(status_line)
            })
            .child(self.render_update_banners(cx))
            .child(self.render_tools(window, cx))
            .children(self.render_freshness_notice(cx))
            .children(self.reading_notices(cx.weak_entity(), cx))
            // Full-bleed table (spec §5): the window IS the table; 13 px
            // cells at Size::Small density. A right-hand Details panel sits
            // beside it and takes its width from the table's. Glacier sets
            // the table and Details on one inset sheet instead.
            .map(|root| {
                if glacier {
                    root.child(self.render_sheet(body, details_right, cx))
                } else {
                    root.child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_start()
                            .child(self.render_body(body, cx))
                            .when(details_right, |row| {
                                row.child(self.render_details(true, cx))
                            }),
                    )
                    .when(self.details_open && !details_right, |this| {
                        this.child(self.render_details(false, cx))
                    })
                }
            })
            .child(self.render_footer(window, cx))
            .when_some(preview, |root, settings| {
                root.child(
                    v_flex()
                        .id("appearance-preview")
                        .opacity(preview_opacity)
                        .absolute()
                        .right(px(16.))
                        .top(px(80.))
                        .w(px(440.))
                        .p_4()
                        .gap_3()
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .rounded(px(12.))
                        .shadow_lg()
                        .occlude()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Preview appearance"),
                        )
                        .child(settings),
                )
            })
            .into_any_element()
    }
}

/// What the menu bar was last built from: view, all repositories, the
/// reader's resolved choice, recent reads and whether the provider reads
/// changes.
type MenuKey = (
    Mode,
    bool,
    Option<(bool, bool, crate::reader::Comments)>,
    Vec<String>,
    // Reads changes, opens links, offers the selected row's overview.
    (bool, bool, bool),
    RequestNoun,
);

/// Whether Mod-Enter (⌘⏎, Ctrl+Enter elsewhere) reads the selected row's
/// changes: the board's second key for `d` (Oliver, 2026-12-09). Only on
/// the board, not while typing; several selected rows keep Enter's open-all
/// and this does nothing. Plain Enter still opens the row in the browser.
/// The key context Mod-Enter is bound in: the board's table, so the key
/// reads changes only with a row focused, while View → Read Selected PR's Changes works
/// from anywhere on the board (Q12).
pub(crate) const READ_CHANGES_KEY_CONTEXT: &str = "DataTable";

pub(crate) fn mod_enter_reads_changes(on_board: bool, typing: bool, multi: bool) -> bool {
    on_board && !typing && !multi
}

/// Whether `i` and View → Read Selected PR's Overview open an overview: on
/// the board (no reader, no overview already), exactly one real row (a
/// section header is none, several rows are not one), and a provider that
/// reads descriptions.
pub(crate) fn overview_opens(
    on_board: bool,
    one_row: bool,
    multi: bool,
    reads_descriptions: bool,
) -> bool {
    on_board && one_row && !multi && reads_descriptions
}

/// What "Read changes" (the Details button or `d`) opens: the selected row,
/// when its provider reads changes (spec R1). Both paths go through here.
pub(crate) fn reader_target(
    row: Option<&BoardRow>,
    reads_changes: bool,
    me: Option<&str>,
) -> Option<crate::reader::ReaderTarget> {
    let row = row.filter(|_| reads_changes)?;
    Some(crate::reader::ReaderTarget {
        repo: row.repo.clone(),
        number: row.number,
        title: row.title.clone(),
        url: row.url.clone(),
        me: me.map(str::to_owned),
        author: row.author.clone(),
        threads: false,
        resume: None,
        layers: None,
        came_from: None,
        known: None,
        thread_comment: None,
    })
}

/// A layer's browser address when the board no longer has its row: this
/// one's with the number changed, or else built on the board's web host in
/// the provider's own path.
fn layer_address(
    url: &str,
    from: u64,
    (repo, to): (&str, u64),
    noun: prmarmot_core::provider::RequestNoun,
    host: &str,
) -> String {
    layer_url(url, from, to).unwrap_or_else(|| {
        prmarmot_core::reader::open::PullRef {
            repo: repo.to_owned(),
            number: to,
        }
        .url_for(noun, host)
    })
}

/// The browser address of another PR in the same repository, from this
/// one's: only its trailing number changes.
fn layer_url(url: &str, from: u64, to: u64) -> Option<String> {
    // A pull request's page, or a merge request's (`/-/merge_requests/N`).
    ["/pull/", "/-/merge_requests/"].iter().find_map(|kind| {
        let base = url.strip_suffix(&format!("{kind}{from}"))?;
        Some(format!("{base}{kind}{to}"))
    })
}

/// The host this board's links and references name: the signed-in
/// namespace's host without its state key (`gitlab/` keeps GitLab state
/// apart and is never part of a web address); github.com before sign-in.
fn web_host(state: &crate::state::AppState) -> String {
    state
        .reading
        .as_ref()
        .map(|reading| {
            prmarmot_local::config::ProviderKind::web_host(&reading.namespace().host).to_owned()
        })
        .unwrap_or_else(|| "github.com".into())
}

/// What "Read threads" opens: the same reader, entered at its first thread,
/// only on unresolved-thread evidence (spec R2).
pub(crate) fn threads_target(
    row: Option<&BoardRow>,
    reads_changes: bool,
    me: Option<&str>,
) -> Option<crate::reader::ReaderTarget> {
    let row = row.filter(|row| row.unresolved > 0)?;
    let mut target = reader_target(Some(row), reads_changes, me)?;
    target.threads = true;
    Some(target)
}

/// The board's notice after Done reading (see [`RootView::finish_reading`]).
struct DoneNotice {
    pr_id: String,
    text: SharedString,
}

#[cfg(test)]
mod tests {
    use super::{
        chrome, layer_address, layer_url, mod_enter_reads_changes, overview_opens, reader_target,
        threads_target, PickerWords,
    };

    #[test]
    fn empty_during_a_fetch_is_not_a_final_answer() {
        use super::{
            checking_empty,
            RequestNoun::{Merge, Pull},
        };
        assert_eq!(
            checking_empty(Merge, Some(180), false, false).unwrap(),
            "Checking for MRs… Last synced 3m ago."
        );
        assert_eq!(
            checking_empty(Pull, Some(180), true, true).unwrap(),
            "No matches in the saved rows. Checking for updates…"
        );
        assert_eq!(
            checking_empty(Pull, None, false, true).unwrap(),
            "Checking for matches…"
        );
        assert_eq!(
            checking_empty(Pull, None, true, true).unwrap(),
            "No matches yet. Still loading…"
        );
        assert_eq!(checking_empty(Pull, None, false, false), None);
    }

    #[test]
    fn a_layer_url_changes_only_the_number() {
        assert_eq!(
            layer_url("https://github.com/tools/demo/pull/42", 42, 44).as_deref(),
            Some("https://github.com/tools/demo/pull/44")
        );
        // Not ours to guess: the caller builds it from the host instead.
        assert_eq!(
            layer_url("https://github.com/tools/demo/pull/420", 42, 44),
            None
        );
        assert_eq!(
            layer_url(
                "https://gitlab.example/team/sub/app/-/merge_requests/7",
                7,
                9
            )
            .as_deref(),
            Some("https://gitlab.example/team/sub/app/-/merge_requests/9")
        );
    }

    /// Without an address to change, a layer's is built on the web host in
    /// the provider's path: a merge request's on GitLab, GitHub's as before.
    #[test]
    fn a_layer_without_an_address_gets_its_forges_own() {
        use prmarmot_core::provider::RequestNoun;
        let host = prmarmot_local::config::ProviderKind::web_host("gitlab/gitlab.example");
        assert_eq!(
            layer_address("", 7, ("team/sub/app", 9), RequestNoun::Merge, host),
            "https://gitlab.example/team/sub/app/-/merge_requests/9"
        );
        assert_eq!(
            layer_address("", 42, ("tools/demo", 44), RequestNoun::Pull, "github.com"),
            "https://github.com/tools/demo/pull/44"
        );
        assert_eq!(
            layer_address(
                "https://gitlab.example/team/sub/app/-/merge_requests/7",
                7,
                ("team/sub/app", 9),
                RequestNoun::Merge,
                host
            ),
            "https://gitlab.example/team/sub/app/-/merge_requests/9"
        );
    }
    use prmarmot_core::board::BoardRow;

    fn row() -> BoardRow {
        BoardRow {
            id: "https://github.com/acme/widgets/pull/7".into(),
            repo: "acme/widgets".into(),
            number: 7,
            url: "https://github.com/acme/widgets/pull/7".into(),
            title: "Fix the cache".into(),
            ..Default::default()
        }
    }

    // The "Read changes" button and the `d` key both open the reader through
    // this one decision; only the pixel click on the button is unverified.
    #[test]
    fn read_changes_opens_the_selected_row_when_the_provider_reads_changes() {
        let target = reader_target(Some(&row()), true, Some("me")).expect("a reader target");
        assert_eq!(target.repo, "acme/widgets");
        assert_eq!(target.number, 7);
        assert_eq!(target.title, "Fix the cache");
        assert_eq!(target.url, "https://github.com/acme/widgets/pull/7");
    }

    #[test]
    fn view_refresh_names_what_it_does_while_reading() {
        assert_eq!(super::RootView::refresh_menu_label(false), "Refresh");
        assert_eq!(super::RootView::refresh_menu_label(true), "Reload changes");
    }

    #[test]
    fn read_threads_needs_unresolved_evidence_and_enters_at_threads() {
        assert!(threads_target(Some(&row()), true, None).is_none());
        let mut evidence = row();
        evidence.unresolved = 2;
        evidence.author = Some("kai".into());
        let target = threads_target(Some(&evidence), true, Some("me")).expect("a threads target");
        assert!(target.threads);
        assert_eq!(target.me.as_deref(), Some("me"));
        assert_eq!(target.author.as_deref(), Some("kai"));
        assert!(threads_target(Some(&evidence), false, None).is_none());
        assert!(!reader_target(Some(&evidence), true, None).unwrap().threads);
    }

    #[test]
    fn read_changes_needs_the_board_untyped_and_one_row() {
        assert!(mod_enter_reads_changes(true, false, false));
        assert!(!mod_enter_reads_changes(true, false, true), "several rows");
        assert!(!mod_enter_reads_changes(true, true, false), "typing");
        assert!(
            !mod_enter_reads_changes(false, false, false),
            "reading or a dialog"
        );
    }

    #[test]
    fn the_overview_opens_on_the_board_for_one_row_where_descriptions_are_read() {
        assert!(overview_opens(true, true, false, true));
        assert!(
            !overview_opens(false, true, false, true),
            "a reader or overview open"
        );
        assert!(
            !overview_opens(true, false, false, true),
            "a header or nothing"
        );
        assert!(!overview_opens(true, true, true, true), "several rows");
        assert!(!overview_opens(true, true, false, false), "no descriptions");
    }

    /// The sheet's `i` line follows the descriptions capability, not the
    /// changes one, and sits beside `d`: right under the changes line,
    /// before Continue last read.
    #[test]
    fn the_sheet_teaches_i_where_descriptions_are_read() {
        use prmarmot_core::provider::RequestNoun;
        let line = ("Read the selected PR's overview", "i");
        for reads_changes in [false, true] {
            let with =
                chrome::board_sheet_lines(RequestNoun::Pull, true, "views", reads_changes, true);
            assert!(with.contains(&line), "reads_changes {reads_changes}");
            let without =
                chrome::board_sheet_lines(RequestNoun::Pull, true, "views", reads_changes, false);
            assert!(!without.iter().any(|(what, _)| what.contains("overview")));
        }
        let board = chrome::board_sheet_lines(RequestNoun::Pull, true, "views", true, true);
        let at = board.iter().position(|l| *l == line).expect("the line");
        assert_eq!(
            board[at - 1].0,
            "Read the selected PR's changes",
            "beside d"
        );
        assert_eq!(board[at + 1].0, "Continue last read");
        assert!(
            chrome::board_sheet_lines(RequestNoun::Merge, false, "views", true, true)
                .contains(&("Read the selected MR's overview", "i"))
        );
    }

    #[test]
    fn the_footer_and_the_sheet_teach_the_readers_keys() {
        use prmarmot_core::provider::RequestNoun;
        let hints = chrome::single_row_hints();
        let keys: Vec<&str> = hints.iter().map(|(k, _)| k.as_str()).collect();
        // Hub 1241 #2: `d` is the reader control's keycap now, not a hint.
        assert_eq!(keys, ["↑↓", "⏎", "Space", "w", "s", "r"]);
        // Enter opens the browser, never the reader (Amp, hub 1406).
        assert_eq!(hints[1].1, "open in browser");
        // Several rows: the count is the selection menu's button.
        assert_eq!(chrome::selection_button_label(0), None);
        assert_eq!(chrome::selection_button_label(1), None);
        assert_eq!(
            chrome::selection_button_label(3).as_deref(),
            Some("3 selected")
        );
        // Enter opens at most ten, and says so (Amp, hub 1562 4a).
        let enter = |n: usize| chrome::multi_select_hints(n)[1].1.clone();
        assert_eq!(enter(2), "open all in browser");
        assert_eq!(enter(10), "open all in browser");
        assert_eq!(enter(11), "open first 10 in browser");
        use chrome::{reader_footer, Caret, ReaderFooter};
        assert_eq!(
            reader_footer(true, false, Caret::Nothing),
            ReaderFooter::Disabled
        );
        assert_eq!(
            reader_footer(true, false, Caret::Pr { saved: false }),
            ReaderFooter::Ready { saved: false }
        );
        assert_eq!(
            reader_footer(true, false, Caret::Pr { saved: true }),
            ReaderFooter::Ready { saved: true }
        );
        for hidden in [
            reader_footer(false, false, Caret::Pr { saved: false }),
            reader_footer(true, true, Caret::Pr { saved: false }),
            reader_footer(true, false, Caret::Other),
            reader_footer(false, false, Caret::Nothing),
        ] {
            assert_eq!(hidden, ReaderFooter::Hidden);
        }

        let mac = chrome::reader_entry_lines(RequestNoun::Pull, true, true);
        assert_eq!(
            mac,
            [
                ("Read the selected PR's changes", "d / ⌘⏎"),
                ("Continue last read", "Shift+D"),
                ("Open PR\u{2026}", "⌘O"),
            ]
        );
        let other = chrome::reader_entry_lines(RequestNoun::Pull, false, true);
        assert_eq!(other[0].1, "d / Ctrl+Enter");
        assert!(chrome::reader_entry_lines(RequestNoun::Pull, true, false).is_empty());
    }

    /// Amp's key-spelling ruling (hub 1364): every key a sheet or footer
    /// prints is spelled as typed. A bare letter is lowercase, Shift is
    /// written `Shift+`, never as ⇧ and never as a capital letter alone;
    /// ⌘ stays on macOS and other systems write `Ctrl+`.
    #[test]
    fn every_printed_key_is_spelled_as_typed() {
        use prmarmot_core::provider::RequestNoun;
        fn check(what: &str, keys: &str, mac: bool) {
            assert!(!keys.contains('⇧'), "{what}: {keys:?} writes Shift as ⇧");
            assert!(
                !keys.contains("Ctrl "),
                "{what}: {keys:?} has Ctrl without +"
            );
            if !mac {
                assert!(!keys.contains('⌘'), "{what}: {keys:?} shows ⌘ off macOS");
            }
            for token in keys.split([' ', ',', '/']) {
                let lone_capital =
                    token.len() == 1 && token.chars().all(|c| c.is_ascii_uppercase());
                assert!(!lone_capital, "{what}: {keys:?} writes {token:?} alone");
            }
        }
        for mac in [true, false] {
            for noun in [RequestNoun::Pull, RequestNoun::Merge] {
                for (what, keys) in chrome::board_sheet_lines(noun, mac, "views", true, true) {
                    check(what, keys, mac);
                }
            }
            for (what, keys) in
                crate::reader::more::shortcut_lines(mac, prmarmot_core::provider::RequestNoun::Pull)
            {
                check(what, keys, mac);
            }
        }
        for (keys, what) in chrome::multi_select_hints(3)
            .into_iter()
            .skip(1)
            .chain(chrome::single_row_hints())
        {
            check(&what, &keys, true);
        }
        let board = chrome::board_sheet_lines(RequestNoun::Pull, true, "views", true, true);
        assert!(board.contains(&("Continue last read", "Shift+D")));
        assert!(board.contains(&("Open PR\u{2026}", "⌘O")));
        assert!(
            !chrome::board_sheet_lines(RequestNoun::Pull, true, "views", false, false)
                .iter()
                .any(|(what, _)| what.starts_with("Open PR"))
        );
        assert!(board.contains(&("Copy selected PRs as a list (one PR: its group)", "Shift+Y")));
        assert!(board.contains(&("Copy selected PR URLs", "y")));
        let other = chrome::board_sheet_lines(RequestNoun::Pull, false, "views", true, true);
        assert!(other.contains(&("Search loaded PRs", "/ or Ctrl+F")));
        assert!(chrome::multi_select_hints(2).contains(&("Shift+Y".into(), "copy list".into())));
        let reader =
            crate::reader::more::shortcut_lines(false, prmarmot_core::provider::RequestNoun::Pull);
        assert!(reader.contains(&("Toggle Viewed (code focused)", "v")));
        assert!(reader.contains(&("Next / previous match (in Find)", "Enter / Shift+Enter")));
    }

    /// Before the first connection the transport is a GitHub placeholder:
    /// the board offers what the configured provider serves, and the
    /// default host still offers everything. Once connected, the
    /// connection's own capabilities.
    #[test]
    fn before_a_connection_the_board_offers_what_the_configured_provider_serves() {
        use chrome::Offers;
        use prmarmot_core::provider::Capabilities;
        use prmarmot_local::config::ProviderKind;
        let before = |provider| super::board_capabilities(None, provider);
        assert_eq!(before(ProviderKind::Github), Capabilities::GITHUB);
        assert_eq!(
            Offers::for_capabilities(before(ProviderKind::Github), false),
            Offers::ALL
        );
        assert_eq!(before(ProviderKind::Gitlab), Capabilities::GITLAB);
        assert_eq!(before(ProviderKind::Pushin), Capabilities::PUSHIN);
        assert_eq!(before(ProviderKind::Unsupported), Capabilities::GITHUB);
        let gitlab = Offers::for_capabilities(before(ProviderKind::Gitlab), false);
        assert!(
            !gitlab.stale && gitlab.agents && gitlab.smallest,
            "{gitlab:?}"
        );
        assert_eq!(
            Offers::for_capabilities(before(ProviderKind::Pushin), false).quick_filters(),
            [crate::app::QuickFilter::Approved]
        );
        for provider in [ProviderKind::Github, ProviderKind::Gitlab] {
            assert_eq!(
                super::board_capabilities(Some(Capabilities::PUSHIN), provider),
                Capabilities::PUSHIN
            );
        }
        // Descriptions (the overview's `i`): GitHub's and GitLab's before a
        // connection, the connection's own after.
        let reads = |provider| super::board_reads_descriptions(None, provider);
        assert!(reads(ProviderKind::Github) && reads(ProviderKind::Gitlab));
        assert!(!reads(ProviderKind::Pushin) && !reads(ProviderKind::Unsupported));
        assert!(!super::board_reads_descriptions(
            Some(false),
            ProviderKind::Github
        ));
        assert!(super::board_reads_descriptions(
            Some(true),
            ProviderKind::Pushin
        ));
        // Changes (the sheet's reader lines): GitHub's and GitLab's before a
        // connection, the connection's own after.
        let changes = |provider| super::board_reads_changes(None, provider);
        assert!(changes(ProviderKind::Github) && changes(ProviderKind::Gitlab));
        assert!(!changes(ProviderKind::Pushin) && !changes(ProviderKind::Unsupported));
        assert!(!super::board_reads_changes(
            Some(false),
            ProviderKind::Github
        ));
        assert!(super::board_reads_changes(Some(true), ProviderKind::Pushin));
    }

    /// Design ruling (2026-12-11): where the provider cannot serve them,
    /// Stale, Agents and Smallest first are not offered, nor the sheet's
    /// help for is:stale, is:agent, is:human and is:conflict; drafts keep
    /// their half of the mixed row. Everything stays where it can be served.
    #[test]
    fn a_provider_is_offered_only_the_filters_and_orders_it_can_serve() {
        use crate::app::QuickFilter;
        use chrome::Offers;
        use prmarmot_core::provider::{Capabilities, RequestNoun};
        let pushin = Offers::for_capabilities(Capabilities::PUSHIN, false);
        assert_eq!(
            pushin,
            Offers {
                stale: false,
                agents: false,
                humans: false,
                smallest: false,
                conflict: false
            }
        );
        for patterns in [false, true] {
            assert_eq!(
                Offers::for_capabilities(Capabilities::GITHUB, patterns),
                Offers::ALL
            );
        }
        assert_eq!(pushin.quick_filters(), [QuickFilter::Approved]);
        assert_eq!(
            Offers::ALL.quick_filters(),
            [
                QuickFilter::Stale,
                QuickFilter::Agent,
                QuickFilter::Approved
            ]
        );
        let orders = |offers| {
            chrome::sort_choices(prmarmot_core::board::Mode::Review, offers)
                .into_iter()
                .map(|(_, name)| name)
                .collect::<Vec<_>>()
        };
        assert_eq!(orders(pushin), ["Default order", "Recent first"]);
        assert_eq!(
            orders(Offers::ALL),
            ["Default order", "Recent first", "Smallest first"]
        );
        let sheet = |offers: Offers| {
            offers.sheet_lines(chrome::board_sheet_lines(
                RequestNoun::Pull,
                true,
                "views",
                false,
                false,
            ))
        };
        let all = sheet(Offers::ALL);
        assert_eq!(
            all,
            chrome::board_sheet_lines(RequestNoun::Pull, true, "views", false, false)
        );
        let served = sheet(pushin);
        for gone in ["is:stale", "is:agent", "is:human", "is:conflict"] {
            assert!(
                !served.iter().any(|(_, keys)| keys.contains(gone)),
                "{gone} in {served:?}"
            );
        }
        assert!(served.contains(&("Search drafts", "is:draft")));
        assert_eq!(served.len(), all.len() - 2);

        // agent_authors set: Agents and is:agent are offered by the patterns
        // alone, is:human still is not (nobody is a confirmed person).
        let patterns = Offers::for_capabilities(Capabilities::PUSHIN, true);
        assert_eq!(
            patterns,
            Offers {
                agents: true,
                ..pushin
            }
        );
        assert_eq!(
            patterns.quick_filters(),
            [QuickFilter::Agent, QuickFilter::Approved]
        );
        let named = sheet(patterns);
        assert!(named.contains(&(
            "Search PRs whose author matches your agent_authors setting",
            "is:agent"
        )));
        assert!(!named.iter().any(|(_, keys)| keys.contains("is:human")));
        assert_eq!(named.len(), all.len() - 1);
    }

    /// The sheet lists the reader's keys only where a reader can open: a
    /// provider without one (Pushin) gets the board's keys alone, as its
    /// board lines already leave out Read changes and Continue last read.
    #[test]
    fn the_sheet_lists_reader_keys_only_where_a_reader_opens() {
        let board = || {
            chrome::board_sheet_lines(
                prmarmot_core::provider::RequestNoun::Pull,
                true,
                "views",
                false,
                false,
            )
        };
        let reader = || {
            crate::reader::more::shortcut_lines(true, prmarmot_core::provider::RequestNoun::Pull)
        };
        let headings = |reading, reads_changes| {
            chrome::sheet_sections(reading, reads_changes, board(), reader())
                .into_iter()
                .map(|(heading, lines)| (heading, lines.len()))
                .collect::<Vec<_>>()
        };
        let (b, r) = (board().len(), reader().len());
        assert_eq!(headings(false, true), [(None, b), (Some("Reader"), r)]);
        assert_eq!(
            headings(true, true),
            [(Some("Reader"), r), (Some("Board"), b)]
        );
        assert_eq!(headings(false, false), [(None, b)]);
    }

    /// Amp, hub 1549 E: at narrow widths the header gives up the loaded
    /// count and its separator first, segments go whole, the picker shrinks
    /// to its floor, and the attention capsule is never given up.
    #[test]
    fn the_header_gives_way_loaded_count_first_and_never_the_capsule() {
        use chrome::{
            fit_header, header_gives, ContinueFit, ContinueWidths, Give, HeaderParts, Segment,
            PICKER_FLOOR, PICKER_WIDTH,
        };
        let sep = 10.;
        let gives = header_gives(true);
        let parts = |segments| HeaderParts {
            segments,
            sep,
            partial_short: None,
            cont: None,
            tabs: 0.,
            status: 0.,
        };
        let line = [(Segment::Count, 50.), (Segment::NeedYou, 75.)];
        // Before the first layout, and with room: everything, as before.
        for room in [None, Some(500.)] {
            let fit = fit_header(room, &parts(&line), &gives);
            assert_eq!(fit.keep, [true, true]);
            assert_eq!(fit.picker, PICKER_WIDTH);
        }
        // 900 pt: the count goes with its separator, then the picker gives
        // what the capsule still needs, plus a point to spare.
        let fit = fit_header(Some(41.), &parts(&line), &gives);
        assert_eq!(fit.keep, [false, true]);
        assert_eq!(fit.picker, PICKER_WIDTH - (75. + 1. - 41.));
        // Room for the capsule alone: the count goes, the picker stays.
        let fit = fit_header(Some(80.), &parts(&line), &gives);
        assert_eq!(
            (fit.keep.as_slice(), fit.picker),
            (&[false, true][..], PICKER_WIDTH)
        );
        // The order (Amp, hub 1562 1a): the count, then "partial results"
        // for a short "Partial" by the capsule, then watched/snoozed.
        let long = [
            (Segment::Count, 50.),
            (Segment::Partial, 90.),
            (Segment::NeedYou, 75.),
            (Segment::Followed, 110.),
        ];
        let partial = HeaderParts {
            partial_short: Some(40.),
            ..parts(&long)
        };
        let fit = fit_header(Some(90. + 75. + 110. + 2. * sep + 1.), &partial, &gives);
        assert_eq!(fit.keep, [false, true, true, true]);
        assert!(!fit.partial_short);
        let fit = fit_header(Some(40. + 75. + 110. + 2. * sep + 1.), &partial, &gives);
        assert_eq!(fit.keep, [false, false, true, true]);
        assert!(fit.partial_short);
        let fit = fit_header(Some(40. + 75. + sep + 1.), &partial, &gives);
        assert_eq!(fit.keep, [false, false, true, false]);
        assert!(fit.partial_short);
        assert_eq!(fit.picker, PICKER_WIDTH);
        // Nothing left to give but the picker, down to its floor; the
        // capsule and "Partial" stay even when then clipped.
        let fit = fit_header(Some(-100.), &partial, &gives);
        assert_eq!(fit.keep, [false, false, true, false]);
        assert!(fit.partial_short);
        assert_eq!(fit.picker, PICKER_FLOOR);
        // All open's "60 of 119 open" is its only sign of a partial board:
        // when it goes, a short "Partial" takes its place by the capsule.
        let all_open = HeaderParts {
            partial_short: Some(40.),
            ..parts(&line)
        };
        let fit = fit_header(Some(40. + sep + 75. + 1.), &all_open, &gives);
        assert_eq!(
            (fit.keep.as_slice(), fit.partial_short),
            (&[false, true][..], true)
        );
        assert_eq!(fit.picker, PICKER_WIDTH);
        // Continue (hub 1562 1b) gives way only past the picker's floor:
        // the chevron, then "Continue", then the header; without a menu bar
        // the chevron stays and Continue only shortens.
        let cont = Some(ContinueWidths {
            full: 100.,
            short: 70.,
            chevron: 24.,
        });
        let with = |room| {
            fit_header(
                Some(room),
                &HeaderParts {
                    cont,
                    ..parts(&line)
                },
                &gives,
            )
        };
        let floor = -(PICKER_WIDTH - PICKER_FLOOR);
        let fit = with(75. + 1. + floor);
        assert_eq!(fit.picker, PICKER_FLOOR);
        assert!(fit.cont.shown && fit.cont.chevron && !fit.cont.short);
        let fit = with(75. + 1. + floor - 24.);
        assert!(fit.cont.shown && !fit.cont.chevron && !fit.cont.short);
        let fit = with(75. + 1. + floor - 54.);
        assert!(fit.cont.shown && !fit.cont.chevron && fit.cont.short);
        let fit = with(75. + 1. + floor - 55.);
        assert!(!fit.cont.shown);
        let bare = header_gives(false);
        assert!(!bare.contains(&Give::Chevron) && !bare.contains(&Give::DropContinue));
        let fit = fit_header(
            Some(-500.),
            &HeaderParts {
                cont,
                ..parts(&line)
            },
            &bare,
        );
        assert!(fit.cont.shown && fit.cont.chevron && fit.cont.short);
        // The room the next frame starts from undoes this fit's giving.
        assert_eq!(
            fit.room_from(10., cont, 0., 0.),
            10. + PICKER_FLOOR - PICKER_WIDTH - 30.
        );
        // Hub 1580: past the picker's floor the view tabs go to their
        // labels' widths before Continue gives anything; past Continue the
        // sync age and budget move to the line below, and only then.
        let (tabs, status) = (40., 150.);
        let full = |room| {
            fit_header(
                Some(room),
                &HeaderParts {
                    cont,
                    tabs,
                    status,
                    ..parts(&line)
                },
                &gives,
            )
        };
        let fit = full(75. + 1. + floor);
        assert!(!fit.tabs_fit && fit.cont == ContinueFit::FULL && !fit.status_below);
        // What the picker gives exactly leaves the tabs whole, whatever
        // residue the subtraction leaves.
        for room in [75.3, 41.7, 33.33, 0.1, -3.9] {
            let fit = full(room);
            assert!(fit.picker > PICKER_FLOOR && !fit.tabs_fit, "{room} {fit:?}");
        }
        let fit = full(75. + 1. + floor - 1.);
        assert!(fit.tabs_fit && fit.cont == ContinueFit::FULL);
        let fit = full(75. + 1. + floor - tabs - 1.);
        assert!(fit.tabs_fit && fit.cont.shown && !fit.cont.chevron);
        // Continue whole is its gap, its button and the chevron: 136.
        let fit = full(75. + 1. + floor - tabs - 136.);
        assert!(!fit.cont.shown && !fit.status_below);
        let fit = full(75. + 1. + floor - tabs - 137.);
        assert!(!fit.cont.shown && fit.status_below);
        assert_eq!(fit.picker, PICKER_FLOOR);
        assert_eq!(
            fit.room_from(500., cont, tabs, status),
            500. - (PICKER_WIDTH - PICKER_FLOOR) - 136. - tabs - status
        );
        // Without a menu bar, the status moves before Continue goes.
        let fit = fit_header(
            Some(75. + 1. + floor - tabs - 31.),
            &HeaderParts {
                cont,
                tabs,
                status,
                ..parts(&line)
            },
            &bare,
        );
        assert!(fit.cont.shown && fit.cont.chevron && fit.cont.short && fit.status_below);
        assert_eq!(Segment::of("4 loaded"), Segment::Count);
        assert_eq!(Segment::of("60 of 759 open"), Segment::Count);
        assert_eq!(Segment::of("partial results"), Segment::Partial);
        assert_eq!(Segment::of("nothing needs you"), Segment::NeedYou);
        assert_eq!(Segment::of("2 watched/snoozed"), Segment::Followed);
    }

    /// Amp, hub 1574: the footer keeps Settings, Shortcuts, Retry, Enter,
    /// Esc and the reader's control or the selection menu; it shortens the
    /// disabled reader's sentence, then sheds whole hints in order.
    #[test]
    fn the_footer_sheds_whole_hints_in_the_ruled_order() {
        use chrome::{fit_footer, footer_gives, FooterGive, FooterParts};
        let keys = |list: Vec<(String, String)>| -> Vec<(String, f32)> {
            list.into_iter().map(|(key, _)| (key, 50.)).collect()
        };
        let single = keys(chrome::single_row_hints());
        let parts = |fixed| FooterParts {
            hints: &single,
            reason: Some((200., 90.)),
            legend: 0.,
            fixed,
        };
        let gives = footer_gives(false);
        // Room for all: nothing changes, as before.
        let fit = fit_footer(1000., &parts(300.), &gives);
        assert!(fit.keep.iter().all(|keep| *keep) && !fit.short_reason);
        // The sentence shortens first, then watch, snooze, refresh, details,
        // select go, each whole; Enter stays.
        let all = 300. + 6. * 50. + 200. + 1.;
        let fit = fit_footer(all - 1., &parts(300.), &gives);
        assert!(fit.short_reason && fit.keep.iter().all(|keep| *keep));
        let drawn = |fit: &chrome::FooterFit| -> Vec<&str> {
            single
                .iter()
                .zip(&fit.keep)
                .filter(|(_, keep)| **keep)
                .map(|((key, _), _)| key.as_str())
                .collect()
        };
        let fit = fit_footer(all - 110. - 1., &parts(300.), &gives);
        assert_eq!(drawn(&fit), ["↑↓", "⏎", "Space", "s", "r"]);
        let fit = fit_footer(all - 110. - 200., &parts(300.), &gives);
        assert_eq!(drawn(&fit), ["↑↓", "⏎"]);
        let fit = fit_footer(0., &parts(300.), &gives);
        assert_eq!(drawn(&fit), ["⏎"]);
        // Several selected: the legend, then copy list, watch, snooze, copy
        // URLs; the menu, Enter and Esc stay.
        let multi = keys(chrome::multi_select_hints(11));
        let fit = fit_footer(
            0.,
            &FooterParts {
                hints: &multi,
                reason: None,
                legend: 80.,
                fixed: 300.,
            },
            &footer_gives(true),
        );
        assert!(!fit.legend);
        let kept: Vec<&str> = multi
            .iter()
            .zip(&fit.keep)
            .filter(|(_, keep)| **keep)
            .map(|((key, _), _)| key.as_str())
            .collect();
        assert_eq!(kept, ["11 selected", "⏎", "Esc"]);
        assert_eq!(footer_gives(true)[0], FooterGive::Legend);
    }

    /// Amp, hub 1562 3a–3c: the wide filter row where it fits, else the
    /// compact one; a count that changes by a digit never toggles it back;
    /// the Sort trigger is named and the search box widens where there is
    /// room; Filters counts only its three choices.
    /// The wide row counts the open search box at its floor: with room
    /// past the wide controls the box widens up to its full width, so a
    /// third chip scrolls inside it rather than switch the row; only when
    /// the controls and the floor no longer fit does the row turn compact.
    #[test]
    fn a_wide_row_caps_the_search_box_before_turning_compact() {
        use chrome::{fit_tools, ToolsFit, ToolsParts};
        // Three chips want 630 pt; the controls leave 548 pt for the box.
        let three = ToolsParts {
            wide: 1100.,
            wide_open: 1100.,
            compact: 600.,
            sort_name: 0.,
            search: Some((630., 240.)),
        };
        assert_eq!(
            fit_tools(1408., &three, false),
            ToolsFit {
                compact: false,
                sort_named: false,
                search: Some(548.)
            }
        );
        // Two chips fit whole, as before.
        let two = ToolsParts {
            search: Some((520., 240.)),
            ..three
        };
        assert_eq!(fit_tools(1408., &two, false).search, Some(520.));
        // Narrower, the box gives way to its floor before the row does.
        assert_eq!(
            fit_tools(1100., &three, false),
            ToolsFit {
                compact: false,
                sort_named: false,
                search: Some(240.)
            }
        );
        assert!(fit_tools(1099., &three, false).compact);
        // Search closed: nothing to cap.
        let closed = ToolsParts {
            search: None,
            ..three
        };
        assert_eq!(fit_tools(1408., &closed, false).search, None);
    }

    #[test]
    fn the_filter_row_is_wide_where_it_fits_and_compact_otherwise() {
        use crate::app::{approved_chip, quick_filters_on, stale_chip, FilterChip, Qualifier};
        use chrome::{filters_label, fit_tools, sort_choices, ToolsParts};
        use prmarmot_core::board::Mode;
        let parts = ToolsParts {
            wide: 1200.,
            wide_open: 1200.,
            compact: 600.,
            sort_name: 40.,
            search: None,
        };
        assert!(!fit_tools(1408., &parts, false).compact);
        assert!(!fit_tools(1200., &parts, false).compact);
        let fit = fit_tools(868., &parts, false);
        assert!(fit.compact && fit.sort_named);
        assert!(!fit_tools(630., &parts, false).sort_named);
        // Once compact, a few points more are not enough to come back.
        assert!(fit_tools(1210., &parts, true).compact);
        assert!(!fit_tools(1230., &parts, true).compact);
        // An open search box takes what is left, between its usable least
        // and its wide width.
        let open = ToolsParts {
            search: Some((520., 240.)),
            ..parts
        };
        let fit = fit_tools(868., &open, false);
        assert_eq!((fit.sort_named, fit.search), (false, Some(268.)));
        let fit = fit_tools(600. + 240. + 40. + 100., &open, false);
        assert_eq!((fit.sort_named, fit.search), (true, Some(340.)));
        assert_eq!(fit_tools(700., &open, false).search, Some(240.));
        // Wide: the floor plus the room past the wide controls.
        assert_eq!(fit_tools(1408., &open, false).search, Some(448.));
        // Filters counts its three choices only.
        let chips = [
            stale_chip(),
            FilterChip::new(Qualifier::Label, "bug"),
            approved_chip(),
        ];
        assert_eq!(quick_filters_on(&chips), 2);
        assert_eq!(filters_label(quick_filters_on(&chips)), "Filters 2");
        assert_eq!(filters_label(0), "Filters");
        assert_eq!(
            quick_filters_on(&[FilterChip::new(Qualifier::Is, "draft")]),
            0
        );
        let names = |mode| -> Vec<&str> {
            sort_choices(mode, chrome::Offers::ALL)
                .into_iter()
                .map(|(_, name)| name)
                .collect()
        };
        assert_eq!(names(Mode::Authored), ["Default order", "Recent first"]);
        assert_eq!(
            names(Mode::Review),
            ["Default order", "Recent first", "Smallest first"]
        );
    }

    #[test]
    fn a_failure_with_no_room_says_its_state_whole() {
        use chrome::header_status_text;
        let full = || "Couldn't reach GitHub — retrying in 15s".to_owned();
        let failed = || Some("Refresh failed".to_owned());
        // Room for the sentence: the sentence, as before.
        assert_eq!(header_status_text(full(), failed(), 200., 250.), full());
        // No room: the state, whole; the reason is on hover.
        assert_eq!(
            header_status_text(full(), failed(), 200., 150.),
            "Refresh failed"
        );
        // The sync age has no short form and stays whole anyway.
        assert_eq!(header_status_text(full(), None, 200., 10.), full());
    }

    #[test]
    fn read_changes_does_nothing_without_a_row_or_a_provider_that_reads_changes() {
        assert!(reader_target(None, true, None).is_none());
        assert!(reader_target(Some(&row()), false, None).is_none());
    }

    #[test]
    fn the_repository_count_leaves_out_all_repositories_and_says_one_repository() {
        let count = |n, truncated| PickerWords::REPOSITORY.count(n, truncated);
        assert_eq!(count(1, false), "1 repository");
        assert_eq!(count(3, false), "3 repositories");
        assert_eq!(
            count(1000, true),
            "1000 repositories · discovery limit reached"
        );
    }

    /// Either wording's All row opens every repository, so a value the
    /// picker held under the other wording never becomes a repository name.
    #[test]
    fn all_projects_and_all_repositories_both_mean_every_repository() {
        use super::scope_from_label;
        use prmarmot_core::board::BoardScope;
        assert_eq!(
            scope_from_label("All projects"),
            BoardScope::AllRepositories
        );
        assert_eq!(
            scope_from_label("All repositories"),
            BoardScope::AllRepositories
        );
        assert_eq!(
            scope_from_label("acme/api"),
            BoardScope::Repository("acme/api".into())
        );
    }

    /// Open MR… waits for the configured GitLab or Pushin connection, not for
    /// rows: before it the transport is boot's GitHub placeholder, which
    /// opens links. GitHub is offered as it was, connected or not.
    #[test]
    fn open_pr_waits_for_the_configured_providers_connection() {
        use super::open_pr_offered;
        use crate::state::SetupStatus;
        use prmarmot_local::config::ProviderKind;
        let before = [
            SetupStatus::Checking,
            SetupStatus::Network("offline".into()),
            SetupStatus::NotAuthenticated("sign in".into()),
        ];
        for provider in [ProviderKind::Gitlab, ProviderKind::Pushin] {
            for setup in &before {
                assert!(
                    !open_pr_offered(true, provider, setup),
                    "{provider:?} {setup:?}"
                );
            }
        }
        assert!(open_pr_offered(
            true,
            ProviderKind::Gitlab,
            &SetupStatus::Ready
        ));
        // Pushin's own provider opens no links once connected.
        assert!(!open_pr_offered(
            false,
            ProviderKind::Pushin,
            &SetupStatus::Ready
        ));
        for setup in before.iter().chain([&SetupStatus::Ready]) {
            assert!(
                open_pr_offered(true, ProviderKind::Github, setup),
                "{setup:?}"
            );
            assert!(
                !open_pr_offered(false, ProviderKind::Github, setup),
                "{setup:?}"
            );
        }
    }

    /// Design ruling (hub 1690): on GitLab the picker counts projects; on
    /// GitHub and Pushin, repositories.
    #[test]
    fn gitlab_counts_projects_and_the_others_repositories() {
        use prmarmot_local::config::ProviderKind;
        let count =
            |provider, n, truncated| PickerWords::for_provider(provider).count(n, truncated);
        assert_eq!(count(ProviderKind::Gitlab, 1, false), "1 project");
        assert_eq!(count(ProviderKind::Gitlab, 3, false), "3 projects");
        assert_eq!(
            count(ProviderKind::Gitlab, 1000, true),
            "1000 projects · discovery limit reached"
        );
        for provider in [ProviderKind::Github, ProviderKind::Pushin] {
            assert_eq!(count(provider, 1, false), "1 repository");
            assert_eq!(count(provider, 3, false), "3 repositories");
        }
    }
}
