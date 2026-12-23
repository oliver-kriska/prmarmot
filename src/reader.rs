//! The diff reader: one pull request's changes inside the board window,
//! read-only. Slice 2 of the build spec: the comparison by its two commits
//! with a stable revision, file headers that say what is and isn't shown, a
//! file rail (picker when narrow) with a path filter, Previous/Next change
//! and file, Load file for deferred files, Try again for a failed page, and
//! Reload changes that keeps the code in view until a newer one is ready.
//!
//! What it holds is released with the entity: the prepared diff, the file
//! list, the kept deferred text and the load tasks. A late result cannot
//! install, because the task that would install it is dropped with the
//! view, and the cancel flag stops the work itself at its next request or
//! parse (spec §7).

mod identity;
mod layer_bar;
mod line_fills;
mod load;
pub(crate) mod markdown;
pub mod media;
pub mod more;
mod more_lines;
#[cfg(all(test, feature = "shots"))]
pub(crate) use load::SHOTS_KEEP_COLOUR;
pub mod places;
mod progress;
mod syntax;
mod threads;
mod toolbar;
mod top_file;
mod tree_rail;
mod word_marks;

pub(crate) use threads::time_text;
pub use threads::Comments;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, point, px, uniform_list, AnyElement, App, AppContext, Context, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, WeakEntity,
    Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::diff::{
    Diff, DiffEvent, DiffFile, DiffGutterMarker, DiffInlineUnit, DiffLinePosition, DiffMode,
    DiffSide, DiffSpanHighlight, DiffState,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::DropdownMenu;
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, Selectable, Sizable, WindowExt};
use prmarmot_core::github::diff::{ReaderError, Stopped};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::MAX_FIND_HITS;
use prmarmot_core::reader::admission::{self, Admission, Budget, Used};
use prmarmot_core::reader::comparison::{Evidence, PullIdentity};
use prmarmot_core::reader::files::{self, FileEntry, FileState};
use prmarmot_core::reader::find;
use prmarmot_core::reader::progress::Progress;
use prmarmot_core::reader::review;
use prmarmot_core::reader::{anchor, copy, marks, tree};

/// What the reader was opened for: enough to fetch it and to name it while
/// it loads.
#[derive(Debug, Clone)]
pub struct ReaderTarget {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// The signed-in login and the PR's author, for whose turn a thread is
    /// on (R30); unknown means no turn label.
    pub me: Option<String>,
    pub author: Option<String>,
    /// Opened by Read threads: go to the first thread once it is known (R2).
    pub threads: bool,
    /// Continue, Recent reads or Read on a row with a place: where to
    /// reopen (R35-R42). Read threads overrides it.
    pub resume: Option<prmarmot_core::reader::place::Place>,
    /// The stack or branch tree around this PR among the loaded rows
    /// (R47, R48); `None` outside one.
    pub layers: Option<prmarmot_core::reader::layers::Layers>,
    /// Opened by a layer switch from this PR: its failure page offers
    /// Return to it (R49).
    pub came_from: Option<u64>,
    /// The identity Open PR… read before leaving the board: the first open
    /// uses it instead of reading it again; a reload reads afresh.
    pub known: Option<prmarmot_core::reader::comparison::PullIdentity>,
    /// View inline thread on a review in the overview's conversation: the
    /// review's first inline comment, whose thread Read threads opens at
    /// instead of the first one (with `threads`).
    pub thread_comment: Option<String>,
}

/// The window's Recent reads: whether there is any, and its menu.
#[derive(Clone)]
pub struct RecentReads {
    pub any: std::rc::Rc<dyn Fn(&App) -> bool>,
    pub menu: std::rc::Rc<MenuBuilder>,
}

/// Fills a dropdown menu.
pub type MenuBuilder = dyn Fn(
    gpui_component::menu::PopupMenu,
    &mut Window,
    &mut Context<gpui_component::menu::PopupMenu>,
) -> gpui_component::menu::PopupMenu;

pub enum ReaderEvent {
    /// Leave for the board.
    Back,
    /// Switch to another layer of the stack or tree (R49): the window
    /// saves this reader's place, releases it and opens that PR.
    OpenLayer(u64),
    /// The menu bar follows the tick and availability of Include resolved.
    ResolvedChanged,
    /// Read the current request's description without leaving the diff.
    ShowDescription,
    /// More → Keyboard shortcuts: the window's sheet, reader rows first.
    ShowShortcuts,
    /// Settings, scrolled to Reading changes (hub 1198 #5), with the More
    /// button that asked, where focus returns when Settings closes (1203 C).
    ReadingSettings(FocusHandle),
    /// Check sign-in after a denial: the window opens Settings, which shows
    /// the account this sign-in reads with.
    CheckSignIn,
    /// More → Open PR…: the window's sheet (hub 1411, Task 4).
    OpenPr,
    /// The loaded identity can differ from the saved route. Protect its
    /// place while reading, even when already closed or merged.
    Reading { pr_id: String, closed: bool },
    /// Deliberate navigation settled: the window saves [`ReaderView::place`]
    /// (R38).
    Checkpoint,
    /// The reader is done with this pull request (its node ID): the window
    /// saves the place given, if any, then finishes it, so it leaves
    /// Continue and Recent reads and keeps its Viewed marks.
    #[cfg_attr(not(all(test, feature = "shots")), allow(dead_code))]
    Finished(String, Option<Box<prmarmot_core::reader::place::Place>>),
}

/// Below this window width the file rail becomes a picker over the code
/// (spec R14).
/// Below this width the file list becomes a picker. The window's own
/// minimum is 900 pt, so the switch has to sit above it (proposal: 1100).
const NARROW: f32 = 1100.;

/// The file rail and the footer steps switch together. The toolbar fits
/// its own labels independently.
fn is_narrow(width: f32) -> bool {
    width < NARROW
}
const RAIL_WIDTH: f32 = 280.;
/// The footer's side padding, its gap between parts and an xsmall ghost
/// button's own padding and border.
const FOOTER_PAD_X: f32 = 12.;
const FOOTER_GAP: f32 = 4.;
const FOOTER_BUTTON_PAD: f32 = 10.;
/// Rounding between measured text and laid-out text.
const FOOTER_SAFETY: f32 = 8.;

enum Body {
    Loading,
    /// The sentence, and whether it is about the sign-in.
    Failed(String, bool),
    Empty(Box<PullIdentity>),
    Ready(Box<Ready>),
}

/// The list can clamp at the bottom. Offer a return only once the first
/// frame after choosing a thread shows that the code actually moved.
enum ThreadJump {
    Pending(DiffLinePosition),
    Away(DiffLinePosition),
}

struct Ready {
    pull: PullIdentity,
    state: Entity<DiffState>,
    entries: Rc<Vec<FileEntry>>,
    /// Stream files, in entry order; replaced as a whole on Load file.
    files: Vec<DiffFile>,
    /// Widget path → entry index, for headers and the rail.
    index: Rc<HashMap<SharedString, usize>>,
    /// Each listed file's distinguishing parent, in list order: built when
    /// the listing changes, never per header.
    parents: Rc<Vec<String>>,
    deferred: HashMap<String, load::Kept>,
    /// Load remaining files in flight: its parse, stopped with this Ready
    /// (a reload or a new open drops it), and what the last one did.
    bulk: Option<Task<()>>,
    bulks: load::Generations,
    bulk_note: Option<SharedString>,
    /// Changed words by path (hub 1203 A), from the batch that admitted
    /// the file or the background task after Load file.
    words: word_marks::WordMarks,
    /// Changed line runs, drawn when a diff colour scheme fills rows.
    fills: line_fills::LineFills,
    /// Files drawn plain past the colouring bound (`load::Batch::bound`).
    bound: Rc<HashMap<String, SharedString>>,
    used: Used,
    /// Load unchanged lines: the patches held for it, what each header
    /// offers, and the files whose lines are in.
    more: more_lines::Lines,
    stopped: Option<Stopped>,
    /// How the loaded files are known to be one revision (manifest only).
    evidence: Evidence,
    paged: bool,
    /// The file the rail marks: the last explicit destination, or the file
    /// whose line is verified at the top of the viewport (R13).
    current: Option<usize>,
    /// An explicit move's file, held until the reader scrolls (hub 1318).
    hold: Option<top_file::Hold>,
    /// The source line before the first chosen thread in this comparison.
    thread_origin: Option<ThreadJump>,
    /// Where the code rests and whether the reader moved it (N6, P10, Q3).
    motion: places::Motion<(SharedString, usize)>,
    /// The line last seen at the top and its anchor: what a fold's reflow
    /// leaves behind is held from here (hub 1209 #2).
    last_top: Option<((SharedString, usize), prmarmot_core::reader::place::Anchor)>,
    _events: Subscription,
    _observe: Subscription,
}

/// The content find bar and what its query found in the loaded code.
struct FindBar {
    input: Entity<InputState>,
    /// Each match's line and byte span, in stream order.
    hits: Vec<(DiffLinePosition, Range<usize>)>,
    truncated: bool,
    /// Why the query was not searched; `Empty` shows no status.
    refused: Option<find::Refused>,
    /// The match last revealed.
    current: Option<usize>,
    _events: Subscription,
}

/// A one-line message under the toolbar, with at most one action.
#[derive(Clone)]
struct Notice {
    text: SharedString,
    action: Option<NoticeAction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeAction {
    TryAgainPage,
    LoadLatest,
    OpenInBrowser,
    /// Undo the last folder mark.
    UndoMarks,
    /// Said in the footer's slot, nothing to press.
    Note,
}

impl Notice {
    /// Said in the footer's slot beside the steps, not in the band
    /// above the code: a folder mark and its Undo, an untick's note.
    fn in_footer(&self) -> bool {
        matches!(
            self.action,
            Some(NoticeAction::UndoMarks | NoticeAction::Note)
        )
    }
}

/// How the files of a folder mark were before it: their marks (core's
/// point) and whether each was folded.
struct MarkUndo {
    point: marks::Undo,
    folded: Vec<(SharedString, bool)>,
    tree: Option<tree::ViewedFold>,
}

/// The cursor moved to a folder without the reader choosing that folder.
struct TreeTick {
    file: String,
    origin: Option<TickOrigin>,
    undo: MarkUndo,
}

enum TickOrigin {
    Header,
    Line(DiffLinePosition),
}

/// What each visit starts with, from Settings → Reading changes (hub 1160).
#[derive(Debug, Clone, Copy)]
pub struct Defaults {
    pub mode: DiffMode,
    pub syntax: bool,
    pub resolved: bool,
    pub comments: Comments,
}

/// Hub 1318, for the harness: a painted header instance as its path, its
/// top and height, and its visible top and bottom.
#[cfg(all(test, feature = "shots"))]
pub(crate) type ShotHeader = (String, f32, f32, f32, f32);

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// Where the toolbar's Done reading was drawn last.
    static SHOTS_DONE_AT: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> =
        const { std::cell::Cell::new(None) };
    /// The focused field's query and the status passed to the painted Find row.
    pub(crate) static SHOTS_FIND: Cell<Option<(String, Option<String>)>> = const { Cell::new(None) };
}

pub struct ReaderView {
    /// What the code pane painted last: its file headers, from which the
    /// current file is read (hub 1318).
    painted: Rc<RefCell<top_file::Painted>>,
    /// A change step whose landing is not laid out yet: its number, its
    /// direction and where the top was before it (R16). Settled two frames
    /// on, when the kit reports the new top line.
    change_step: Option<(u64, bool, Option<StepPlace>)>,
    change_steps: u64,
    /// Syntax colouring (Settings, on by default); turning it off swaps in
    /// an empty highlighter, so nothing is parsed for it.
    syntax: bool,
    target: ReaderTarget,
    provider: Arc<dyn Provider>,
    body: Body,
    mode: DiffMode,
    focus: FocusHandle,
    /// The More button: Reading settings returns focus here on close.
    more_focus: FocusHandle,
    identity_copy: identity::CopyState,
    noun: &'static str,
    filter: Entity<InputState>,
    filter_text: String,
    rail_scroll: UniformListScrollHandle,
    /// The Files tree's folds for this visit (hub 1238): its shape is
    /// chosen when the first files arrive.
    tree_folds: Option<tree::Folds>,
    /// Files only: viewed files leave the tree.
    unviewed_only: bool,
    /// The tree's keyboard cursor, by real path.
    tree_cursor: Option<String>,
    /// The tree's one tab stop.
    tree_focus: FocusHandle,
    /// A pointer over the list: passive follow leaves the tree alone.
    rail_hovered: bool,
    /// The last deliberate input went to the tree, a click or a key: the
    /// same, until a wheel or a scroll key in the code (or focus leaving
    /// the tree) releases it. Not the focus bit a click leaves behind.
    tree_owns_input: bool,
    /// The reading moved while the tree was in use: it follows once when
    /// released.
    follow_pending: bool,
    /// A folder's Viewed menu, open: from a right-click, its More button
    /// or Shift+F10 on the tree's cursor.
    tree_menu: Option<TreeMenu>,
    /// The folder row under the pointer: it shows its More button.
    tree_hover: Option<String>,
    _tree_focus_in: Subscription,
    _tree_focus_out: Subscription,
    /// The last folder mark, for its notice's Undo; dropped by the next
    /// tick or mark and when the marks are settled again.
    mark_undo: Option<MarkUndo>,
    tree_tick: Option<TreeTick>,
    /// The tree's one cached projection (hub 1245 #4): rebuilt when what it
    /// shows changes, never for a scroll.
    tree_cache: RefCell<tree_rail::TreeCache>,
    /// Counts changes to the Viewed marks, for the cache.
    viewed_gen: u64,
    /// The rows the list's top and the cursor were last settled on.
    rail_seen: Option<Rc<Vec<tree::Row>>>,
    picker_open: bool,
    /// Find in loaded changes, while its bar is open (R17–R19).
    find: Option<FindBar>,
    notice: Option<Notice>,
    changed: bool,
    observed_at: Instant,
    /// Where focus went after Hide thread or Show (hub 1219 A), and the
    /// handles that marker, header action and restored card take on.
    focus_after: Option<threads::FocusAfter>,
    marker_focus: FocusHandle,
    header_focus: FocusHandle,
    card_focus: FocusHandle,
    /// The current entry in Threads: where a header's Show sends focus for
    /// a thread with no place on the code (review 0c5ed7a L4).
    thread_entry_focus: FocusHandle,
    /// Review threads, loaded beside the code and never before it (R24).
    review: threads::Review,
    /// A visit-only list filter, independent of the cards on the code.
    pub(crate) your_turn_only: bool,
    nav: threads::Nav,
    _review: Option<Task<()>>,
    _replies: Option<Task<()>>,
    /// One cancel flag per load: a reload or Try again stops the load it
    /// replaces, and the view going away stops the last, each at its next
    /// request or parse instead of finishing for nobody (spec §7, N1).
    loads: load::Generations,
    /// The GitHub-marks read in flight: stopped when it is replaced or the
    /// reader goes (Q2).
    seeds: load::Generations,
    _load: Option<Task<()>>,
    /// The load in `_load` is a reload from a failed or empty page, so the
    /// threads it finds stale are asked for again (N14); never on first open.
    reloading: bool,
    /// The reader finished this pull request in this visit: no place is
    /// saved, on exit or at a checkpoint, until it moves or ticks a file
    /// again, which reads it again.
    finished: bool,
    /// The file a resumed place points into, held on reopen: its Load file
    /// returns to the saved line (R41).
    held_return: Option<String>,
    /// Files marked viewed in this visit, by path: folded, ticked in the
    /// rail, counted beside the tabs (local marks, never sent anywhere).
    /// Shared with the headers a render draws, copied only when a mark
    /// changes while a drawn frame still holds it (hub 1260).
    viewed: Rc<HashSet<String>>,
    /// Files whose saved mark was lost: their content may have changed.
    viewed_changed: Rc<HashSet<String>>,
    /// The viewed files only the forge's marks tick: never saved, so they
    /// never take the room the reader's own marks need (S5).
    seeded: HashSet<String>,
    /// The marks to save with the place (`digest.version`), including
    /// those for files on pages not fetched yet.
    marks: Vec<String>,
    /// Files unchecked here (`digest.version`): GitHub's mark never
    /// re-checks them at that version (hub 1166).
    unviewed: Vec<String>,
    /// GitHub's own Viewed marks for the viewer and the head they belong
    /// to, once read; bounded by the manifest's file cap.
    github_viewed: Option<(String, Vec<String>)>,
    /// GitHub would not give its marks: the footer says so, quietly.
    seed_refused: bool,
    /// The read of GitHub's marks; dropped with the reader or on Reload.
    _viewed_seed: Option<Task<()>>,
    /// A reload or Try again in flight; the code in view stays meanwhile.
    _refresh: Option<Task<()>>,
    _filter_events: Subscription,
    /// The code's own key actions (arrows, pages, Home, End): the reader's
    /// input, so the move they make is seen (P3).
    _keys: Subscription,
    /// A control inside the code that stopped drawing (Hide all, Collapse
    /// all, Hide thread) hands focus to the code; one that still draws,
    /// such as a collapsed card's chevron, keeps it (review b8ef629 #8).
    _focus_lost: Subscription,
    /// What this visit has done: moved, visited Threads (a complete
    /// snapshot then sets the next cutoff, R31), the thread opened last.
    /// It outlives a rebuild of the code (P2).
    visit: places::Visit,
    /// The saved place was applied once the code was in.
    resumed: bool,
    /// The saved thread was looked for once threads were in.
    thread_resumed: bool,
    /// The debounced checkpoint after deliberate navigation.
    _checkpoint: Option<Task<()>>,
    /// The word passes over files loaded one by one: dropped with the
    /// reader, and a file's newer load replaces its older pass (nit).
    _word_tasks: VecDeque<(String, Task<()>)>,
    /// Recent reads, drawn by the window that owns the places (R36).
    recent: Option<RecentReads>,
    pub(crate) link_back: Option<SharedString>,
    suspended: bool,
    #[cfg_attr(not(feature = "perf"), allow(dead_code))]
    opened: Instant,
    #[cfg(feature = "perf")]
    switch_started: Option<Instant>,
}

impl EventEmitter<ReaderEvent> for ReaderView {}

/// For the windowless screenshots: the changes are on screen.
#[cfg(all(test, feature = "shots"))]
impl ReaderView {
    pub(crate) fn shown(&self) -> bool {
        matches!(self.body, Body::Ready(_))
    }

    /// One step on the Files tree, as the hand or the keys would take it.
    pub(crate) fn shots_tree(
        &mut self,
        op: crate::shots::TreeOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::shots::TreeOp;
        match op {
            TreeOp::Filter(query) => {
                self.filter
                    .update(cx, |input, cx| input.set_value(query, window, cx));
                self.filter_text = query.to_owned();
                if !self.searching() {
                    if let Some(folds) = &mut self.tree_folds {
                        folds.end_search();
                    }
                }
            }
            TreeOp::UnviewedOnly => self.unviewed_only = true,
            TreeOp::View(path) => {
                let at = match &self.body {
                    Body::Ready(ready) => ready.entries.iter().position(|e| e.path == path),
                    _ => None,
                };
                if let Some(at) = at {
                    self.toggle_viewed(at, cx);
                }
            }
            TreeOp::Fold(key, open) => self.fold_folder(key, open, cx),
            // A headless window is never active, so GPUI delivers no focus
            // events to it: these do what the tree's focus listeners do.
            TreeOp::Focus => {
                self.tree_focus.focus(window, cx);
                self.tree_owns_input = true;
            }
            TreeOp::FocusCode => {
                if let Body::Ready(ready) = &self.body {
                    ready.state.focus_handle(cx).focus(window, cx);
                }
                self.tree_owns_input = false;
                self.tree_released(cx);
            }
            TreeOp::Picker => self.picker_open = true,
            TreeOp::Key(key) => self.tree_key(key, window, cx),
            TreeOp::ScrollRail(y) => {
                let handle = self.rail_scroll.0.borrow().base_handle.clone();
                handle.set_offset(point(px(0.), px(-y)));
            }
            TreeOp::ScrollCode(line) => {
                if let Body::Ready(ready) = &self.body {
                    if let Some(entry) = ready.current.and_then(|at| ready.entries.get(at)) {
                        let position = gpui_component::diff::DiffLinePosition::new(
                            entry.path.clone(),
                            gpui_component::diff::DiffSide::Modified,
                            line,
                        );
                        ready
                            .state
                            .update(cx, |state, cx| state.scroll_to_line(position, cx));
                    }
                }
            }
            TreeOp::CodeTo(path, line) => {
                if let Body::Ready(ready) = &self.body {
                    let position = gpui_component::diff::DiffLinePosition::new(
                        path.to_owned(),
                        gpui_component::diff::DiffSide::Modified,
                        line,
                    );
                    ready
                        .state
                        .update(cx, |state, cx| state.scroll_to_line(position, cx));
                }
            }
            TreeOp::Rerender
            | TreeOp::Hover(..)
            | TreeOp::Wheel(..)
            | TreeOp::RightClick(..)
            | TreeOp::HoverRow(..)
            | TreeOp::ClickMore(..)
            | TreeOp::ClickRow(..)
            | TreeOp::Press(..) => {}
            TreeOp::CursorTo(path) => self.tree_cursor = Some(path.to_owned()),
            TreeOp::Changed(path) => {
                Rc::make_mut(&mut self.viewed).remove(path);
                Rc::make_mut(&mut self.viewed_changed).insert(path.to_owned());
                self.viewed_gen += 1;
            }
            TreeOp::Jump(path) => {
                let at = match &self.body {
                    Body::Ready(ready) => ready.entries.iter().position(|e| e.path == path),
                    _ => None,
                };
                if let Some(at) = at {
                    self.go_to_file(at, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// How many tree projections were built, and the real path of the row at
    /// the list's top.
    pub(crate) fn shots_tree_state(&self) -> (u64, Option<String>) {
        let offset = self.rail_scroll.0.borrow().base_handle.offset();
        let top = (-offset.y / px(tree_rail::TREE_ROW_HEIGHT)).floor().max(0.) as usize;
        let rows = self.tree_rows();
        (
            self.tree_cache.borrow().builds,
            rows.get(top).map(|row| row.path().to_owned()),
        )
    }

    /// Where the tree's current mark is: the current file, the row that
    /// carries the mark (the file's own row, or the closed folder said to
    /// hold it) and whether that row is at least half inside the list's
    /// view, and whether a pointer is over the list.
    pub(crate) fn shots_tree_mark(&self) -> crate::shots::TreeMark {
        let Body::Ready(ready) = &self.body else {
            return crate::shots::TreeMark::default();
        };
        let rows = self.tree_rows();
        let at = rows.iter().position(|row| match row {
            tree::Row::Leaf(leaf) => leaf.current,
            tree::Row::Folder(folder) => folder.reading,
        });
        let handle = self.rail_scroll.0.borrow().base_handle.clone();
        let height = tree_rail::TREE_ROW_HEIGHT;
        let top = f32::from(-handle.offset().y);
        let bottom = top + f32::from(handle.bounds().size.height);
        crate::shots::TreeMark {
            current: ready
                .current
                .and_then(|at| ready.entries.get(at))
                .map(|e| e.path.clone()),
            marked: at.map(|at| {
                let row = &rows[at];
                (row.path().to_owned(), matches!(row, tree::Row::Folder(_)))
            }),
            shown: at.map(|at| {
                let middle = (at as f32 + 0.5) * height;
                middle >= top && middle <= bottom
            }),
            located: ready
                .current
                .and_then(|at| ready.entries.get(at))
                .and_then(|e| tree::locate(&rows, &e.path))
                .map(|at| {
                    let row = &rows[at];
                    (row.path().to_owned(), matches!(row, tree::Row::Folder(_)))
                }),
            hovered: self.rail_hovered,
            focused: self.tree_owns_input,
            opened: {
                let mut v: Vec<String> = self
                    .tree_folds
                    .as_ref()
                    .map(|f| f.opened_by_reading().map(str::to_owned).collect())
                    .unwrap_or_default();
                v.sort();
                v
            },
            folds_gen: self.tree_folds.as_ref().map_or(0, |f| f.generation()),
            hidden: (self.searching() || self.unviewed_only)
                && !rows.is_empty()
                && ready.current.is_some_and(|at| {
                    !self
                        .tree_projection()
                        .shown
                        .get(at)
                        .copied()
                        .unwrap_or(true)
                }),
            list_top: top,
        }
    }

    /// Put focus on this thread's chevron, as Show on its marker does.
    pub(crate) fn shots_focus_card(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_to(threads::FocusAfter::Card(id.to_owned()), window, cx);
        cx.notify();
    }

    /// Where focus is: a card's chevron, the code, or elsewhere.
    pub(crate) fn shots_focus(&self, window: &Window, cx: &App) -> &'static str {
        if self.card_focus.is_focused(window) {
            return "chevron";
        }
        if self.thread_entry_focus.is_focused(window) {
            return "thread entry";
        }
        match &self.body {
            Body::Ready(ready) if ready.state.focus_handle(cx).is_focused(window) => "code",
            _ => "elsewhere",
        }
    }

    /// `]` or `[`, as the key does; the notice it left, and the top line
    /// read straight after the step, before any frame.
    pub(crate) fn shots_step_change(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(String, usize)> {
        self.step_change(forward, window, cx);
        self.shots_top_line(cx)
    }

    /// The notice under the reader's header, if any, and the thread open.
    pub(crate) fn shots_notice_and_thread(&self) -> (Option<String>, Option<String>) {
        (
            self.notice.as_ref().map(|n| n.text.to_string()),
            self.review.current.clone(),
        )
    }

    /// What the step's next-frame callback does once its landing is laid
    /// out (the harness draws by hand and runs no frame callbacks); the
    /// notice left.
    pub(crate) fn shots_settle_change_step(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if let Some((step, _, _)) = self.change_step {
            self.settle_change_step(step, cx);
        }
        self.notice.as_ref().map(|n| n.text.to_string())
    }

    /// Hub 1318: press a reader key with focus in the code, as a person
    /// would after clicking it (the harness posts no keystrokes).
    pub(crate) fn shots_press(
        &mut self,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Body::Ready(ready) = &self.body {
            ready.state.focus_handle(cx).focus(window, cx);
        }
        let event = KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).expect("key"),
            is_held: false,
            prefer_character_input: false,
        };
        self.on_key_down(&event, window, cx);
    }

    /// The picker: open it, type `query` in its path field and press Enter,
    /// as the hand would (hub 1401, item 4).
    pub(crate) fn shots_picker_enter(
        &mut self,
        query: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker_open = true;
        self.shots_tree(crate::shots::TreeOp::Filter(query), window, cx);
        let input = self.filter.clone();
        let enter = InputEvent::PressEnter {
            secondary: false,
            shift: false,
        };
        self.on_filter_event(&input, &enter, window, cx);
    }

    /// The header's Load file on `path`, as its button does.
    pub(crate) fn shots_load_file(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = match &self.body {
            Body::Ready(ready) => ready.entries.iter().position(|e| e.path == path),
            _ => None,
        };
        let Some(at) = at else {
            return false;
        };
        let deferred =
            matches!(&self.body, Body::Ready(ready) if ready.deferred.contains_key(path));
        self.load_file(at, window, cx);
        deferred
    }

    /// Hub 1318: the files marked Viewed, sorted.
    /// Files loaded, and whether the notice offers Try again for a page.
    pub(crate) fn shots_paging(&self) -> (usize, bool) {
        let loaded = match &self.body {
            Body::Ready(ready) => ready.entries.len(),
            _ => 0,
        };
        let retry = self
            .notice
            .as_ref()
            .is_some_and(|notice| matches!(notice.action, Some(NoticeAction::TryAgainPage)));
        (loaded, retry)
    }

    /// The notice's Try again, as its button does.
    pub(crate) fn shots_try_again_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.try_again_page(window, cx);
    }

    /// The sentence an empty reader draws, when the body is empty.
    pub(crate) fn shots_empty_sentence(&self) -> Option<&'static str> {
        match &self.body {
            Body::Empty(pull) => Some(prmarmot_core::reader::comparison::empty_sentence_for(
                pull,
                self.provider.noun(),
            )),
            _ => None,
        }
    }

    /// The sentence a failed open draws, and whether its first button is
    /// Check sign-in (else Try again).
    pub(crate) fn shots_failed(&self) -> Option<(String, bool)> {
        match &self.body {
            Body::Failed(text, sign_in) => Some((text.to_string(), *sign_in)),
            _ => None,
        }
    }

    /// Whether the first read has answered (code, empty, or a failure).
    pub(crate) fn shots_settled(&self) -> bool {
        !matches!(self.body, Body::Loading)
    }

    pub(crate) fn shots_long_identity(&mut self, cx: &mut Context<Self>) {
        if let Body::Ready(ready) = &mut self.body {
            ready.pull.title =
                "Group the board by whose turn it is and include all the pending discussions"
                    .into();
            ready.pull.repo = "demo-labs/atlas-with-a-very-long-repository-name".into();
            ready.pull.head_ref = "feature/group-the-board-by-whose-turn-it-is".into();
            ready.pull.base_ref = "release/next-months-board".into();
            cx.notify();
        }
    }

    /// "Closed" or "Merged" as the header shows it beside the identity.
    pub(crate) fn shots_pull_state(&self) -> Option<&'static str> {
        match &self.body {
            Body::Ready(ready) => ready.pull.state.label(),
            Body::Empty(pull) => pull.state.label(),
            _ => None,
        }
    }

    /// The middle of this real path's tree row, in window points, when the
    /// row is shown.
    pub(crate) fn shots_row_center(&self, path: &str) -> Option<gpui::Point<gpui::Pixels>> {
        let rows = self.tree_rows();
        let ix = rows.iter().position(|row| row.path() == path)?;
        let handle = self.rail_scroll.0.borrow().base_handle.clone();
        let bounds = handle.bounds();
        Some(point(
            bounds.left() + bounds.size.width / 2.,
            bounds.top() + handle.offset().y + px((ix as f32 + 0.5) * tree_rail::TREE_ROW_HEIGHT),
        ))
    }

    /// The real path drawn with the keyboard ring.
    pub(crate) fn shots_tree_ring(&self, window: &Window, cx: &App) -> Option<String> {
        let rows = self.tree_rows();
        self.tree_ring(&rows, window, cx)
            .map(|ix| rows[ix].path().to_owned())
    }

    /// The real path under the tree's keyboard cursor, as shown (a row that
    /// left gives way to the next one that stayed).
    pub(crate) fn shots_tree_cursor(&self) -> Option<String> {
        let rows = self.tree_rows();
        self.tree_cursor
            .as_deref()
            .and_then(|path| tree::locate(&rows, path))
            .map(|ix| rows[ix].path().to_owned())
    }

    /// Whether keyboard focus is on the tree itself.
    pub(crate) fn shots_tree_focused(&self, window: &Window) -> bool {
        self.tree_focus.is_focused(window)
    }

    /// The tree list's width, in window points.
    pub(crate) fn shots_rail_width(&self) -> gpui::Pixels {
        self.rail_scroll.0.borrow().base_handle.bounds().size.width
    }

    /// The open folder menu: its folder and its rows' words.
    pub(crate) fn shots_menu(&self) -> Option<(String, Vec<String>)> {
        self.tree_menu.as_ref().map(|menu| {
            (
                menu.folder.clone(),
                menu.items.iter().map(|(label, _)| label.clone()).collect(),
            )
        })
    }

    /// Choose the open menu's row `at`, as a click on it does, and close it.
    pub(crate) fn shots_menu_pick(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(menu) = &self.tree_menu else {
            return;
        };
        let (folder, on) = (menu.folder.clone(), menu.items[at].1);
        let view = menu.view.clone();
        self.mark_folder(&folder, on, cx);
        view.update(cx, |_, cx| cx.emit(gpui::DismissEvent));
    }

    /// A folder row's Viewed tally, by its real path.
    pub(crate) fn shots_folder_tally(&self, path: &str) -> Option<tree::Tally> {
        let projection = self.tree_projection();
        let ix = projection.rows.iter().position(|row| row.path() == path)?;
        projection.tallies.get(ix).copied().flatten()
    }

    /// Whether the tree's folder kept by `key` is open.
    pub(crate) fn shots_folder_open(&self, key: &str) -> bool {
        self.tree_folds
            .as_ref()
            .is_some_and(|folds| folds.is_open(key, self.searching()))
    }

    /// The files folded in the code now, sorted.
    pub(crate) fn shots_folded(&self, cx: &App) -> Vec<String> {
        let Body::Ready(ready) = &self.body else {
            return Vec::new();
        };
        let state = ready.state.read(cx);
        let mut folded: Vec<String> = ready
            .entries
            .iter()
            .filter(|e| state.is_file_collapsed(&e.path))
            .map(|e| e.path.clone())
            .collect();
        folded.sort();
        folded
    }

    /// The notice's words and whether it offers Undo.
    pub(crate) fn shots_notice(&self) -> Option<(String, bool)> {
        self.notice.as_ref().map(|n| {
            (
                n.text.to_string(),
                n.action == Some(NoticeAction::UndoMarks),
            )
        })
    }

    /// Where the toolbar's Done reading was drawn in the last frame.
    pub(crate) fn shots_done_at() -> Option<gpui::Bounds<gpui::Pixels>> {
        SHOTS_DONE_AT.with(|at| at.get())
    }

    /// Whether this visit was finished (Done reading).
    pub(crate) fn shots_finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn shots_can_jump_back(&self, cx: &App) -> bool {
        more::enabled(more::MoreItem::JumpBack, self.more_bounds(cx))
    }

    pub(crate) fn shots_review_loaded(&self) -> bool {
        self._refresh.is_none() && self.review.status == threads::Status::Loaded
    }

    pub(crate) fn shots_show_threads(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.show_list(threads::Nav::Threads, window);
        cx.notify();
    }

    pub(crate) fn shots_thread_steps(&self, cx: &App) -> (bool, bool) {
        self.more_bounds(cx).threads
    }

    /// Choose an entry of More, as its row does.
    pub(crate) fn shots_more(
        &mut self,
        item: more::MoreItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_more(item, window, cx);
    }

    /// The Undo of the notice, as its button does.
    pub(crate) fn shots_undo_marks(&mut self, cx: &mut Context<Self>) {
        self.undo_marks(cx);
    }

    pub(crate) fn shots_viewed(&self) -> Vec<String> {
        let mut viewed: Vec<String> = self.viewed.iter().cloned().collect();
        viewed.sort();
        viewed
    }

    /// Hub 1318: the file headers the code pane painted last, raw: the
    /// pane's top, then each instance in paint order as its path, its top
    /// and height, and its visible top and bottom.
    pub(crate) fn shots_headers(&self) -> (f32, Vec<ShotHeader>) {
        let Body::Ready(ready) = &self.body else {
            return (0., Vec::new());
        };
        let painted = self.painted.borrow();
        let headers = painted
            .headers
            .iter()
            .map(|h| {
                (
                    ready
                        .entries
                        .get(h.file)
                        .map_or_else(String::new, |e| e.path.clone()),
                    f32::from(h.bounds.top()),
                    f32::from(h.bounds.size.height),
                    f32::from(h.visible.top()),
                    f32::from(h.visible.bottom()),
                )
            })
            .collect();
        (painted.top.map_or(0., f32::from), headers)
    }

    /// The file an explicit move holds, if any (hub 1332).
    pub(crate) fn shots_held(&self) -> Option<String> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let hold = ready.hold.as_ref()?;
        ready.entries.get(hold.file).map(|e| e.path.clone())
    }

    /// Hub 1302 probe: the file the tree names (the current file, which
    /// `v` and `,` `.` also act on), and the top line on each side.
    pub(crate) fn shots_follow(&self, cx: &App) -> (Option<String>, String, String) {
        let Body::Ready(ready) = &self.body else {
            return (None, String::new(), String::new());
        };
        let state = ready.state.read(cx);
        let side = |side| {
            state.top_visible_line(side).map_or("-".to_owned(), |p| {
                format!("{}:{}", files::short_name(p.path()), p.line())
            })
        };
        (
            ready
                .current
                .and_then(|at| ready.entries.get(at))
                .map(|entry| entry.path.clone()),
            side(DiffSide::Modified),
            side(DiffSide::Original),
        )
    }

    /// The code's top line on the new side, as drawn.
    pub(crate) fn shots_top_line(&self, cx: &App) -> Option<(String, usize)> {
        match &self.body {
            Body::Ready(ready) => ready
                .state
                .read(cx)
                .top_visible_line(DiffSide::Modified)
                .map(|p| (p.path().to_string(), p.line())),
            _ => None,
        }
    }

    /// Load remaining files: its label and whether it is enabled, and what
    /// the last one said.
    pub(crate) fn shots_remaining(&self) -> (Option<(String, bool)>, Option<String>) {
        let note = match &self.body {
            Body::Ready(ready) => ready.bulk_note.as_ref().map(|n| n.to_string()),
            _ => None,
        };
        let label = self
            .remaining_label()
            .map(|(label, enabled)| (label.to_string(), enabled));
        (label, note)
    }

    /// Load remaining files, as its button does.
    pub(crate) fn shots_load_remaining(&mut self, cx: &mut Context<Self>) {
        self.load_remaining(cx);
    }

    /// Each listed file's state, as its header says it, by path.
    pub(crate) fn shots_file_state(&self, path: &str) -> Option<String> {
        match &self.body {
            Body::Ready(ready) => ready
                .entries
                .iter()
                .find(|e| e.path == path)
                .map(|e| format!("{:?}", e.state)),
            _ => None,
        }
    }

    /// Whether the code folds `path`.
    pub(crate) fn shots_collapsed(&self, path: &str, cx: &App) -> bool {
        match &self.body {
            Body::Ready(ready) => ready.state.read(cx).is_file_collapsed(path),
            _ => false,
        }
    }

    /// A header's chevron on `path`: fold or unfold it.
    pub(crate) fn shots_fold_file(&mut self, path: &str, collapsed: bool, cx: &mut Context<Self>) {
        if let Body::Ready(ready) = &self.body {
            ready.state.update(cx, |state, cx| {
                state.set_file_collapsed(path, collapsed, cx)
            });
        }
    }

    /// The header's Viewed checkbox on `path`.
    pub(crate) fn shots_toggle_viewed(&mut self, path: &str, cx: &mut Context<Self>) {
        let at = match &self.body {
            Body::Ready(ready) => ready.entries.iter().position(|e| e.path == path),
            _ => None,
        };
        if let Some(at) = at {
            self.toggle_viewed(at, cx);
        }
    }

    /// What this reader has admitted so far.
    pub(crate) fn shots_used(&self) -> Used {
        match &self.body {
            Body::Ready(ready) => ready.used,
            _ => Used::default(),
        }
    }

    /// More → Collapse loaded files (`true`) or Expand loaded files.
    pub(crate) fn shots_fold_loaded(&mut self, collapse: bool, cx: &mut Context<Self>) {
        self.fold_loaded(collapse, cx);
    }

    /// A header's Show for these hidden threads, as clicking it does.
    pub(crate) fn shots_show_hidden(
        &mut self,
        ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_hidden(ids, true, window, cx);
    }

    /// Find `query`, as typing it in the find bar does.
    pub(crate) fn shots_find(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(window, cx);
        if let Some(bar) = &self.find {
            let query = query.to_owned();
            bar.input
                .update(cx, |input, cx| input.set_value(query, window, cx));
        }
        self.run_find(true, cx);
    }

    pub(crate) fn shots_find_state(&self, cx: &App) -> Option<(String, Option<usize>)> {
        let bar = self.find.as_ref()?;
        Some((bar.input.read(cx).value().to_string(), bar.current))
    }

    /// Select lines `start..=end` of `path` on one side, as a drag does.
    pub(crate) fn shots_select(
        &mut self,
        path: &str,
        side: DiffSide,
        start: usize,
        end: usize,
        cx: &mut Context<Self>,
    ) {
        if let Body::Ready(ready) = &self.body {
            let range = gpui_component::diff::DiffLineRange::new(path.to_owned(), side, start, end);
            ready
                .state
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
        }
        cx.notify();
    }
}

impl Focusable for ReaderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ReaderView {
    fn drop(&mut self) {
        self.loads.stop();
        self.seeds.stop();
    }
}

impl ReaderView {
    pub fn new(
        target: ReaderTarget,
        provider: Arc<dyn Provider>,
        defaults: Defaults,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = defaults.mode;
        let noun = provider.noun().choose("pull request", "merge request");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(copy::FIND_FILE));
        let filter_events = cx.subscribe_in(&filter, window, Self::on_filter_event);
        // A bound key's action stops it before any key listener of ours;
        // observers still hear it, before the scroll it made is looked at.
        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            if let Body::Ready(ready) = &this.body {
                let code = ready.state.focus_handle(cx);
                if window.focus_lost_restore_target(cx).as_ref() == Some(&code) {
                    code.focus(window, cx);
                }
            }
        });
        // The tree in use by the keyboard: a passive follow waits for it.
        let tree_focus = cx.focus_handle().tab_stop(true);
        let tree_focus_in = cx.on_focus_in(&tree_focus, window, |this, _, _| {
            this.tree_owns_input = true;
        });
        let tree_focus_out = cx.on_focus_out(&tree_focus, window, |this, _, _, cx| {
            this.tree_owns_input = false;
            this.tree_tick = None;
            this.tree_released(cx);
        });
        let keys = cx.observe_keystrokes(|this, event, _, cx| {
            if event.action.is_some() {
                this.tree_tick = None;
            }
            if event
                .action
                .as_ref()
                .is_some_and(|action| code_key_action(action.name()))
            {
                this.reader_input();
                this.code_took_input(cx);
            }
        });
        let mut this = Self {
            syntax: defaults.syntax,
            target,
            provider,
            body: Body::Loading,
            mode,
            focus,
            more_focus: cx.focus_handle(),
            identity_copy: identity::CopyState::new(cx),
            noun,
            filter,
            filter_text: String::new(),
            rail_scroll: UniformListScrollHandle::new(),
            tree_folds: None,
            unviewed_only: false,
            tree_cursor: None,
            tree_focus,
            rail_hovered: false,
            tree_owns_input: false,
            follow_pending: false,
            tree_menu: None,
            tree_hover: None,
            _tree_focus_in: tree_focus_in,
            _tree_focus_out: tree_focus_out,
            mark_undo: None,
            tree_tick: None,
            tree_cache: RefCell::default(),
            viewed_gen: 0,
            rail_seen: None,
            picker_open: false,
            find: None,
            change_step: None,
            painted: Rc::default(),
            change_steps: 0,
            notice: None,
            changed: false,
            observed_at: Instant::now(),
            focus_after: None,
            marker_focus: cx.focus_handle(),
            header_focus: cx.focus_handle(),
            card_focus: cx.focus_handle(),
            thread_entry_focus: cx.focus_handle(),
            review: threads::Review::default(),
            your_turn_only: false,
            nav: threads::Nav::Files,
            visit: places::Visit::default(),
            resumed: false,
            thread_resumed: false,
            _checkpoint: None,
            _word_tasks: VecDeque::new(),
            recent: None,
            link_back: None,
            suspended: false,
            _review: None,
            _replies: None,
            loads: load::Generations::default(),
            seeds: load::Generations::default(),
            _load: None,
            reloading: false,
            finished: false,
            held_return: None,
            viewed: Rc::default(),
            seeded: HashSet::new(),
            viewed_changed: Rc::default(),
            marks: Vec::new(),
            unviewed: Vec::new(),
            github_viewed: None,
            seed_refused: false,
            _viewed_seed: None,
            _refresh: None,
            _filter_events: filter_events,
            _keys: keys,
            _focus_lost: focus_lost,
            opened: Instant::now(),
            #[cfg(feature = "perf")]
            switch_started: None,
        };
        // Each visit starts from Settings (1169 #4): resolved threads and
        // how comments are drawn.
        this.review.include_resolved = defaults.resolved;
        this.review.folds.set_mode(defaults.comments);
        // Labels of new activity are judged against the saved visit, which
        // stays frozen for this whole visit (R31).
        this.review.prior_cutoff = this
            .target
            .resume
            .as_ref()
            .and_then(|place| place.threads_visit_cutoff);
        this.marks = this
            .target
            .resume
            .as_ref()
            .map(|place| place.viewed.clone())
            .unwrap_or_default();
        this.unviewed = this
            .target
            .resume
            .as_ref()
            .map(|place| place.unviewed.clone())
            .unwrap_or_default();
        // A finished read (Done reading) brings its Viewed marks and
        // nothing else: it opens as Read changes, and opening or leaving
        // it saves nothing until a deliberate move or tick.
        if this
            .target
            .resume
            .as_ref()
            .is_some_and(|place| place.finished_at.is_some())
        {
            this.target.resume = None;
            this.finished = true;
        }
        if this.target.threads {
            // A named thread entry overrides the landing, not the record
            // (R39): the saved place is kept, never landed on (P4).
            this.resumed = true;
            this.thread_resumed = true;
        }
        this._load = Some(this.spawn_open(window, cx));
        this.spawn_review(None, window, cx);
        this.spawn_viewed_seed(cx);
        this
    }

    pub fn mode(&self) -> DiffMode {
        self.mode
    }

    /// The code when it is shown, otherwise the reader itself: where focus
    /// returns after a dialog.
    pub fn code_focus(&self, cx: &App) -> FocusHandle {
        match &self.body {
            Body::Ready(ready) => ready.state.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }

    /// A sheet can refer back to the same diff without keeping it alive.
    pub fn diff_state(&self) -> Option<gpui::WeakEntity<DiffState>> {
        match &self.body {
            Body::Ready(ready) => Some(ready.state.downgrade()),
            _ => None,
        }
    }

    /// Keep the diff, but stop multi-request work at the next page. A single
    /// thread request already sent can finish without moving focus or asking
    /// for replies until the reader is visible again.
    pub(crate) fn suspend(&mut self) {
        self.suspended = true;
        self._checkpoint = None;
        self.loads.stop();
        self._load = None;
        if self._refresh.take().is_some() {
            self.notice = self.stopped_notice();
        }
        self.seeds.stop();
    }

    pub(crate) fn resume_after_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suspended = false;
        if matches!(self.body, Body::Loading) {
            self._load = Some(self.spawn_open(window, cx));
        }
        if self._viewed_seed.is_some() {
            self.spawn_viewed_seed(cx);
        }
        self.resume_thread(window, cx);
        self.enter_threads(window, cx);
        self.next_replies(window, cx);
    }

    fn spawn_open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let repo = self.target.repo.clone();
        let number = self.target.number;
        let known = self.target.known.take();
        let provider = self.provider.clone();
        let cancel = self.loads.start();
        let budget = budget();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::open(provider.as_ref(), &repo, number, known, &budget, &cancelled)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.install(opened, window, cx));
        })
    }

    fn install(
        &mut self,
        opened: Result<load::Opened, ReaderError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._load = None;
        let take_focus = self.focus_is_ours(window, cx);
        let mut head = None;
        self.body = match opened {
            Err(error) => Body::Failed(
                copy::failure_for(&error, self.provider.noun()),
                copy::about_sign_in(&error),
            ),
            Ok(opened) => match outcome(opened.batch.entries.len(), opened.pull.changed_files) {
                Outcome::Empty => {
                    Self::note_state(&opened.pull, cx);
                    Body::Empty(Box::new(opened.pull))
                }
                Outcome::NotLoaded => Body::Failed(copy::COULD_NOT_LOAD.into(), false),
                Outcome::Ready => {
                    head = Some(opened.pull.head_oid.clone());
                    Self::note_state(&opened.pull, cx);
                    // The saved place's route now names another pull
                    // request: open without it, and leave its record alone.
                    if self
                        .target
                        .resume
                        .as_ref()
                        .is_some_and(|place| !places::names_this_pull(place, &opened.pull))
                    {
                        self.target.resume = None;
                        self.review.prior_cutoff = None;
                        self.marks.clear();
                        self.unviewed.clear();
                    }
                    Body::Ready(Box::new(self.ready(opened, take_focus, window, cx)))
                }
            },
        };
        self.observed_at = Instant::now();
        self.notice = self.stopped_notice();
        // Threads that arrived first may name another head (N18).
        self.offer_latest_for_threads();
        // A reload from a failed or empty page: threads answered for another
        // head, or refused, are asked for again (N14).
        let reloading = std::mem::take(&mut self.reloading);
        if let Some(head) = head.filter(|_| reloading) {
            let answered = self.review.answered_head.as_deref();
            if review_stale(&self.review.status, answered, &head) {
                self.restart_review(window, cx);
            }
            // Every reload is the reader's own (Q1).
            self.reseed_viewed(cx);
        }
        self.apply_viewed(true, cx);
        self.apply_resume(window, cx);
        self.init_tree();
        self.enter_threads(window, cx);
        cx.notify();
    }

    /// The tree's shape, once per visit, from the first files that arrive:
    /// a large listing opens only the way to the file being read.
    fn init_tree(&mut self) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        if self.tree_folds.is_some() {
            return;
        }
        let more = ready.paged
            && !listing_complete(
                ready.stopped.as_ref(),
                ready.entries.len(),
                ready.pull.changed_files,
            );
        let total = (ready.pull.changed_files > 0).then_some(ready.pull.changed_files);
        let shape = tree::Shape::for_visit(total, ready.entries.len(), more);
        let entry = ready
            .current
            .or(Some(0))
            .and_then(|at| ready.entries.get(at))
            .map(|e| e.path.as_str());
        self.tree_folds = Some(tree::Folds::new(shape, entry));
    }

    fn searching(&self) -> bool {
        !self.filter_text.trim().is_empty()
    }

    /// Everything the Files tree reads now.
    fn tree_inputs<'a>(&'a self, ready: &'a Ready) -> tree_rail::TreeInputs<'a> {
        tree_rail::TreeInputs {
            entries: &ready.entries,
            query: &self.filter_text,
            unviewed_only: self.unviewed_only,
            viewed: &self.viewed,
            changed: &self.viewed_changed,
            viewed_gen: self.viewed_gen,
            folds: self.tree_folds.as_ref(),
            current: ready.current,
        }
    }

    /// Which entries the Files filter keeps, by index; `None` with no
    /// filter in force.
    fn tree_kept(&self, _ready: &Ready) -> Option<Rc<Vec<bool>>> {
        (self.searching() || self.unviewed_only).then(|| self.tree_projection().shown)
    }

    /// Clear Find file by path and Unviewed only.
    fn clear_tree_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unviewed_only = false;
        self.filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.filter_text.clear();
        if let Some(folds) = &mut self.tree_folds {
            folds.end_search();
        }
        cx.notify();
    }

    /// The tree as it is drawn now: built once per change of what it shows.
    fn tree_projection(&self) -> tree_rail::Projection {
        let Body::Ready(ready) = &self.body else {
            return tree_rail::Projection::default();
        };
        let inputs = self.tree_inputs(ready);
        self.tree_cache
            .borrow_mut()
            .get(inputs.key(), &ready.entries, || inputs.project())
    }

    /// The row drawn with the keyboard ring, if any: the shown cursor
    /// while the tree has focus. While a folder's menu is open the focus
    /// shows on the menu's row, not as a ring on the folder too (design);
    /// Escape brings it back.
    fn tree_ring(&self, rows: &[tree::Row], window: &Window, cx: &App) -> Option<usize> {
        if self.tree_menu.is_some() || !self.tree_focus.contains_focused(window, cx) {
            return None;
        }
        self.tree_cursor
            .as_deref()
            .and_then(|path| tree::locate(rows, path))
    }

    /// The tree's displayed rows.
    fn tree_rows(&self) -> Rc<Vec<tree::Row>> {
        self.tree_projection().rows
    }

    /// Once the rows change (a page, a filter, a fold): the list's top stays
    /// on the same real path at the same pixel offset, unless a deliberate
    /// scroll is on its way, and a cursor whose row went moves to the next
    /// one that stayed (hub 1245 #1, #2). Reads the list's offset only then.
    fn settle_tree(&mut self, marking: bool) {
        let rows = self.tree_rows();
        let Some(before) = self.rail_seen.replace(rows.clone()) else {
            return;
        };
        if Rc::ptr_eq(&before, &rows) {
            return;
        }
        if let Some(cursor) = self.tree_cursor.take() {
            self.tree_cursor = if marking && self.unviewed_only {
                // The marked branch left, even if an open parent remains.
                tree::locate(&before, &cursor)
                    .and_then(|at| tree::survivor(&before, at, &rows))
                    .map(|(_, now)| rows[now].path().to_owned())
            } else if marking {
                // Keep the cursor on the closed row even when reopened.
                tree::locate(&rows, &cursor).map(|ix| rows[ix].path().to_owned())
            } else {
                tree::follow_cursor(&before, &rows, &cursor)
            };
        }
        let handle = {
            let state = self.rail_scroll.0.borrow();
            if state.deferred_scroll_to_item.is_some() {
                return;
            }
            state.base_handle.clone()
        };
        let offset = handle.offset();
        let height = px(tree_rail::TREE_ROW_HEIGHT);
        let scrolled = -offset.y;
        if scrolled <= px(0.) {
            return;
        }
        let top = (scrolled / height).floor() as usize;
        let within = scrolled - height * top as f32;
        // A mark only removes rows below the folder, so keeping the top
        // also pins a visible folder. If the top was itself removed, pin
        // the first surviving visible row, not an ancestor off screen.
        if marking {
            if let Some((was, now)) = tree::survivor(&before, top, &rows) {
                let y = height * was as f32 - scrolled;
                if was >= top && y < handle.bounds().size.height {
                    if was != now {
                        handle.set_offset(point(offset.x, (y - height * now as f32).min(px(0.))));
                    }
                    return;
                }
            }
        }
        if let Some(now) = tree::keep_top(&before, top, &rows) {
            // On the top row's own path, the same pixel offset; on an
            // ancestor that closed around it, that row whole (Amp 1244 #1).
            let same = before.get(top).map(tree::Row::path) == rows.get(now).map(tree::Row::path);
            let within = if same { within } else { px(0.) };
            if now != top || !same {
                handle.set_offset(point(offset.x, -(height * now as f32 + within)));
            }
        }
    }

    /// The tree's change letters for the chosen diff colours, each held to
    /// 4.5:1 on the list's idle, hover and current rows as they are drawn.
    fn kind_inks(&self, cx: &App) -> crate::code_colors::KindInks {
        use prmarmot_local::config::ReaderColors;
        let theme = cx.theme();
        let look = crate::skin::look(cx);
        let base = match &look.code {
            ReaderColors::App => None,
            ReaderColors::Review => Some("review"),
            ReaderColors::BlueOrange => Some("blue-orange"),
            ReaderColors::User(stem) => look.diff_schemes.find(stem).map(|s| s.parent.key),
        };
        let hex = crate::design::hex;
        crate::code_colors::kind_inks(
            base,
            theme.mode.is_dark(),
            [
                hex(theme.success),
                hex(theme.danger),
                hex(theme.warning),
                hex(theme.link),
            ],
            hex(theme.foreground),
            &crate::code_colors::rail_rows(&theme.colors),
        )
    }

    /// Open or close a folder of the tree; the code is not touched.
    pub(crate) fn fold_folder(&mut self, key: &str, open: bool, cx: &mut Context<Self>) {
        let searching = self.searching();
        let before = self.tree_rows();
        let folder = before.iter().find_map(|row| match row {
            tree::Row::Folder(folder) if folder.key == key => Some(folder),
            _ => None,
        });
        if let (Some(folds), Some(folder), Body::Ready(ready)) =
            (&mut self.tree_folds, folder, &self.body)
        {
            folds.by_hand(folder, open, searching, ready.current_path());
        }
        // A deliberate fold: the folded row, if it straddles the list's
        // edge, comes fully into view, as little as needed (Amp 1244 #1). A
        // row wholly out of view is left there; the list's top holds.
        let rows = self.tree_rows();
        if let Some(ix) = rows
            .iter()
            .position(|row| matches!(row, tree::Row::Folder(f) if f.key == key))
        {
            let handle = self.rail_scroll.0.borrow().base_handle.clone();
            let top = -handle.offset().y;
            let bottom = top + handle.bounds().size.height;
            let height = px(tree_rail::TREE_ROW_HEIGHT);
            let (start, end) = (height * ix as f32, height * (ix + 1) as f32);
            let straddles = (start < top && end > top) || (start < bottom && end > bottom);
            if straddles {
                self.rail_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        }
        cx.notify();
    }

    /// An explicit jump shows its file: the folders on the way open (not
    /// under a search, which opens them anyway).
    fn reveal_path(&mut self, path: &str) {
        if self.searching() {
            return;
        }
        let Some(folds) = &mut self.tree_folds else {
            return;
        };
        if let Some((dir, _)) = path.rsplit_once('/') {
            for (at, _) in dir.match_indices('/') {
                folds.set(&dir[..at], true, false);
            }
            folds.set(dir, true, false);
        }
    }

    /// A key in the tree (one tab stop): the cursor moves by real path.
    fn tree_key(&mut self, key: tree::Key, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let cursor = self
            .tree_cursor
            .as_deref()
            .and_then(|path| tree::locate(&rows, path));
        match tree::key(&rows, cursor, key) {
            tree::Act::Cursor(ix) => {
                self.tree_cursor = Some(rows[ix].path().to_owned());
                self.rail_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
            tree::Act::Fold { key, open } => {
                if let Some(ix) = cursor {
                    self.tree_cursor = Some(rows[ix].path().to_owned());
                }
                self.fold_folder(&key, open, cx);
            }
            tree::Act::Jump(at) => {
                self.go_to_file(at, window, cx);
                return;
            }
            tree::Act::Nothing => {}
        }
        cx.notify();
    }

    /// The forge's Viewed marks are read again on every Reload, same head
    /// or not: they may have changed on the website (Q1). A rebuild of our
    /// own (layout, colours) never comes here, so it reuses what was read
    /// (review b8ef629: the old "not asked" branch had no caller).
    fn reseed_viewed(&mut self, cx: &mut Context<Self>) {
        self.spawn_viewed_seed(cx);
    }

    /// Settle the Viewed ticks against the files and GitHub's marks for
    /// this head (places::settle_viewed): a saved mark folds its file
    /// while its blob matches; a mark whose file may have changed is lost
    /// and its header says so. `fresh`: the diff was just built, every file
    /// open (open, Reload changes, Load latest).
    fn apply_viewed(&mut self, fresh: bool, cx: &mut Context<Self>) {
        // The ticks are settled again: an older folder mark's Undo would
        // put back what no longer holds.
        self.mark_undo = None;
        self.tree_tick = None;
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let on_github = self
            .github_viewed
            .as_ref()
            .filter(|(head, _)| *head == ready.pull.head_oid)
            .map(|(_, paths)| paths.as_slice());
        let current = ready
            .current
            .and_then(|at| ready.entries.get(at))
            .map(|entry| entry.path.as_str());
        // Every file listed: marks for files that left go (Q10).
        places::forget_unlisted(
            &mut self.marks,
            &mut self.unviewed,
            &ready.entries,
            every_file_listed(ready),
        );
        let settled = places::settle_viewed(
            &mut self.marks,
            &self.unviewed,
            &ready.entries,
            &self.viewed,
            &self.viewed_changed,
            on_github,
            current,
            fresh,
        );
        self.viewed = Rc::new(settled.viewed);
        self.viewed_changed = Rc::new(settled.changed);
        self.viewed_gen += 1;
        self.seeded = settled.seeded;
        if !settled.fold.is_empty() {
            let Body::Ready(ready) = &mut self.body else {
                return;
            };
            // Our rebuild: where it leaves the top line is not a move (S1),
            // and a pending wheel does not let a held file go on it.
            own_scroll(ready);
            let paths: Vec<SharedString> =
                settled.fold.into_iter().map(SharedString::from).collect();
            ready
                .state
                .update(cx, |state, cx| state.set_files_collapsed(paths, true, cx));
        }
    }

    /// Read the viewer's Viewed marks from GitHub beside the diff, every
    /// page up to the manifest's cap, each under its byte ceiling. Never a
    /// reason the code waits; a refusal leaves local marks only (1166).
    fn spawn_viewed_seed(&mut self, cx: &mut Context<Self>) {
        use prmarmot_core::github::viewed_files::{fetch_all_viewed, MAX_VIEWED_RESPONSE_BYTES};
        self.seed_refused = false;
        // A provider without marks of its own is never asked (1193 #7).
        if !self.provider.reads_viewed_marks() {
            self.seeds.stop();
            self._viewed_seed = None;
            return;
        }
        let provider = self.provider.clone();
        let repo = self.target.repo.clone();
        let number = self.target.number;
        // A newer read, a reload or leaving stops this one before its next
        // request (Q2).
        let cancel = self.seeds.start();
        self._viewed_seed = Some(cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let graphql = |query: &str, vars: &[(&str, &str)]| {
                        provider.reader_graphql(query, vars, MAX_VIEWED_RESPONSE_BYTES)
                    };
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    fetch_all_viewed(&graphql, &repo, number, &cancelled)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.suspended {
                    return;
                }
                this._viewed_seed = None;
                match read {
                    Ok(seed) => {
                        this.github_viewed = Some(seed);
                        this.apply_viewed(false, cx);
                    }
                    // Stopped on purpose, or the head moved mid-read (the
                    // reader offers the new head): not "unavailable" (N10).
                    Err(ReaderError::Cancelled | ReaderError::Changed) => {}
                    Err(_) => this.seed_refused = true,
                }
                cx.notify();
            });
        }));
    }

    /// The header's Viewed checkbox or `v` on the current file: mark it and
    /// fold it, or unmark it and unfold it. Saved with the place.
    fn toggle_viewed(&mut self, at: usize, cx: &mut Context<Self>) -> Option<tree::ViewedFold> {
        let before = self.tree_projection();
        let Body::Ready(ready) = &mut self.body else {
            return None;
        };
        let entry = ready.entries.get(at)?.clone();
        let path: SharedString = entry.path.clone().into();
        let toggle = places::toggle_mark(
            Rc::make_mut(&mut self.viewed),
            &mut self.marks,
            &mut self.unviewed,
            &self.seeded,
            &entry,
        );
        let toggled = toggle != places::Toggle::Refused;
        if toggled {
            self.viewed_gen += 1;
        }
        match toggle {
            places::Toggle::Refused => {
                self.notice = Some(Notice {
                    text: copy::viewed_limit(prmarmot_core::reader::viewed::MAX_VIEWED_FILES)
                        .into(),
                    action: None,
                });
            }
            places::Toggle::Marked => {
                Rc::make_mut(&mut self.viewed_changed).remove(&entry.path);
                refold(ready, &[path], true, &self.painted.borrow(), cx);
            }
            places::Toggle::Unmarked | places::Toggle::UnmarkedThisVisit => {
                if toggle == places::Toggle::UnmarkedThisVisit {
                    self.notice = Some(Notice {
                        text: copy::viewed_untick_not_kept(
                            prmarmot_core::reader::viewed::MAX_VIEWED_FILES,
                            self.provider.noun(),
                        )
                        .into(),
                        action: Some(NoticeAction::Note),
                    });
                }
                if entry.note().is_none() {
                    refold(ready, &[path], false, &self.painted.borrow(), cx);
                } else {
                    own_scroll(ready);
                }
            }
        }
        // An actual toggle makes this a visit, saved at that file (1169 #1).
        if toggled {
            self.finished = false;
            self.mark_undo = None;
            self.tree_tick = None;
            if matches!(
                self.notice.as_ref().and_then(|n| n.action.as_ref()),
                Some(NoticeAction::UndoMarks)
            ) {
                self.notice = None;
            }
            self.visit.toggled_viewed(&entry.path);
        }
        let mut closed = None;
        if toggle == places::Toggle::Marked {
            closed = entry
                .path
                .rsplit_once('/')
                .and_then(|(dir, _)| self.close_viewed_folder(&before, dir, false));
            if closed.is_some() || self.unviewed_only {
                self.settle_tree(true);
            }
        }
        self.schedule_checkpoint(cx);
        cx.notify();
        closed
    }

    /// A folder command covers the listed matches. A single tick must
    /// instead finish the entire known subtree of its direct parent. Do
    /// not walk up to a different row when that parent is out of sight.
    fn close_viewed_folder(
        &mut self,
        before: &tree_rail::Projection,
        path: &str,
        explicit: bool,
    ) -> Option<tree::ViewedFold> {
        // The completed row disappears under Unviewed only. Do not leave
        // a fold behind in the unfiltered tree.
        if self.unviewed_only {
            return None;
        }
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let (ix, folder) = before
            .rows
            .iter()
            .enumerate()
            .find_map(|(ix, row)| match row {
                tree::Row::Folder(folder) if folder.path == path || folder.key == path => {
                    Some((ix, folder))
                }
                _ => None,
            })?;
        if !explicit {
            // The projection counts every listed descendant even under
            // Find. Exactly one of them just gained its tick.
            let tally = before.tallies[ix]?;
            if !every_file_listed(ready) || tally.viewed + 1 != tally.files {
                return None;
            }
        }
        let searching = self.searching();
        self.tree_folds
            .as_mut()?
            .close_viewed(folder, searching, ready.current_path(), explicit)
    }

    fn mark_snapshot(&self, ready: &Ready, files: &[usize], cx: &App) -> MarkUndo {
        let point = marks::undo_point(
            &self.viewed,
            &self.viewed_changed,
            &self.marks,
            &self.unviewed,
            &ready.entries,
            files,
        );
        let state = ready.state.read(cx);
        let folded = files
            .iter()
            .map(|&at| {
                let path = &ready.entries[at].path;
                (
                    SharedString::from(path.clone()),
                    state.is_file_collapsed(path),
                )
            })
            .collect();
        MarkUndo {
            point,
            folded,
            tree: None,
        }
    }

    /// Mark (`on`) or unmark every listed file below the real folder
    /// `folder` (only those the Files filter keeps, under one), as a tick
    /// on each would, in list order, with one save of the place. Newly
    /// viewed files fold in one batch; unmarking unfolds nothing. Files
    /// over the bound are refused and counted; the notice says what was
    /// done and offers Undo. `None` before the code is in.
    #[cfg_attr(not(all(test, feature = "shots")), allow(dead_code))]
    pub(crate) fn mark_folder(
        &mut self,
        folder: &str,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Option<(marks::Batch, marks::Cover)> {
        let projection = self.tree_projection();
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let complete = every_file_listed(ready);
        let kept = self.tree_kept(ready);
        // The set is taken before anything changes (Unviewed only would
        // otherwise shrink it as it goes).
        let cover = marks::cover(
            &ready.entries,
            folder,
            complete,
            kept.as_deref().map(Vec::as_slice),
        );
        let files: Vec<usize> = cover.files.iter().map(|(at, _)| *at).collect();
        let mut undo = self.mark_snapshot(ready, &files, cx);
        let before: HashSet<String> = files
            .iter()
            .map(|&at| ready.entries[at].path.clone())
            .filter(|path| self.viewed.contains(path))
            .collect();
        let Body::Ready(ready) = &mut self.body else {
            return None;
        };
        let batch = marks::mark_many(
            Rc::make_mut(&mut self.viewed),
            &mut self.marks,
            &mut self.unviewed,
            &self.seeded,
            &ready.entries,
            &files,
            on,
        );
        if batch.changed == 0 {
            if batch.refused > 0 {
                self.mark_undo = None;
                self.notice = Some(Notice {
                    text: copy::folder_marked(0, on, batch.refused, 0).into(),
                    action: None,
                });
                cx.notify();
            }
            return Some((batch, cover));
        }
        self.viewed_gen += 1;
        let current = ready.current;
        let mut first = None;
        let mut fold = Vec::new();
        for &at in &files {
            let entry = &ready.entries[at];
            let now = self.viewed.contains(&entry.path);
            if now == before.contains(&entry.path) {
                continue;
            }
            first.get_or_insert(at);
            if now {
                Rc::make_mut(&mut self.viewed_changed).remove(&entry.path);
                fold.push(SharedString::from(entry.path.clone()));
            }
        }
        refold(ready, &fold, true, &self.painted.borrow(), cx);
        self.notice = Some(Notice {
            text: copy::folder_marked(batch.changed, on, batch.refused, batch.not_kept).into(),
            action: Some(NoticeAction::UndoMarks),
        });
        // A visit, saved at the current file or the folder's first changed.
        if let Some(at) = current.or(first) {
            if let Some(entry) = ready.entries.get(at) {
                self.visit.toggled_viewed(&entry.path);
            }
        }
        undo.tree = if on
            && files
                .iter()
                .all(|&at| self.viewed.contains(&ready.entries[at].path))
        {
            self.close_viewed_folder(&projection, folder, true)
        } else {
            None
        };
        if undo.tree.is_some() || (on && self.unviewed_only) {
            self.settle_tree(true);
        }
        self.mark_undo = Some(undo);
        self.finished = false;
        self.schedule_checkpoint(cx);
        cx.notify();
        Some((batch, cover))
    }

    /// Undo the last folder mark: its files' ticks, saved marks, notes and
    /// folds as they were; every other file as it is. One save.
    fn undo_marks(&mut self, cx: &mut Context<Self>) {
        if let Some(undo) = self.mark_undo.take() {
            self.notice = None;
            self.restore_marks(undo, cx);
        }
    }

    fn restore_marks(&mut self, undo: MarkUndo, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        marks::undo(
            Rc::make_mut(&mut self.viewed),
            Rc::make_mut(&mut self.viewed_changed),
            &mut self.marks,
            &mut self.unviewed,
            &undo.point,
        );
        self.viewed_gen += 1;
        let (close, open): (Vec<_>, Vec<_>) = undo.folded.into_iter().partition(|(_, f)| *f);
        let close: Vec<SharedString> = close.into_iter().map(|(p, _)| p).collect();
        let open: Vec<SharedString> = open.into_iter().map(|(p, _)| p).collect();
        refold(ready, &close, true, &self.painted.borrow(), cx);
        refold(ready, &open, false, &self.painted.borrow(), cx);
        if let (Some(folds), Some(tree)) = (&mut self.tree_folds, undo.tree) {
            folds.undo_viewed(tree, ready.current_path());
        }
        if let Some(entry) = ready.current.and_then(|at| ready.entries.get(at)) {
            self.visit.toggled_viewed(&entry.path);
        }
        self.finished = false;
        self.schedule_checkpoint(cx);
        cx.notify();
    }

    fn ready(
        &mut self,
        opened: load::Opened,
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Ready {
        let load::Opened {
            pull,
            batch,
            used,
            paged,
        } = opened;
        // Opened without a board row (Open PR…, a place whose row is gone):
        // the identity names the PR and its author, for thread turns.
        if self.target.author.is_none() {
            self.target.author = pull.author.clone();
        }
        if self.target.title.is_empty() {
            self.target.title = pull.title.clone();
        }
        let mode = self.mode;
        let syntax = self.syntax;
        // A new comparison (open or reload) clears Find (R19).
        self.find = None;
        let files = batch.files;
        let headers = header_only_paths(&batch.entries);
        let state = cx.new(|cx| {
            let mut state = DiffState::new(files.clone(), cx)
                .with_mode(mode)
                .with_inline_unit(KIT_INLINE_UNIT);
            if !syntax {
                state = state.with_syntax_highlighter(no_syntax);
            }
            // A held or metadata-only file has no code: show its header and
            // reason only, not the widget's own empty-file text.
            state.set_files_collapsed(headers, true, cx);
            keep_top(&mut state, cx);
            state
        });
        // New code takes focus only from the old code, the reader itself or
        // nowhere: never from the file filter, Find or a dialog (R52, N7).
        if take_focus {
            state.focus_handle(cx).focus(window, cx);
        }
        let events = cx.subscribe_in(&state, window, |this, state, event: &DiffEvent, _, cx| {
            match event {
                // A wheel packet is input, not a move: only a new settled
                // top line is (Q3).
                DiffEvent::Scrolled => {
                    this.reader_input();
                    this.code_took_input(cx);
                    this.held_input(cx);
                    this.follow_viewport(cx);
                }
                // A file without code has nothing to expand into: the
                // widget's empty-file text would wrongly say "No changes"
                // for changes that exist but are held. Fold it back before
                // the next frame; its header keeps the reason and actions.
                DiffEvent::FileExpanded(path) if this.header_only(path) => {
                    let path = path.clone();
                    state.update(cx, |state, cx| state.set_file_collapsed(&path, true, cx));
                }
                _ => {}
            }
        });
        // Keyboard and scrollbar moves notify the state rather than emit.
        let observe = cx.observe_in(&state, window, |this, _, _, cx| {
            this.held_input(cx);
            this.follow_viewport(cx);
        });
        #[cfg(feature = "perf")]
        {
            let opened = self.opened;
            // The frame after the one that draws the first hunk.
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |_, _| {
                    crate::perf::mark("first_hunk", opened.elapsed());
                });
            });
        }
        #[cfg(feature = "perf")]
        eprintln!(
            "prmarmot perf: admitted files={} of {} lines={} bytes={}",
            files.len() - header_only_paths(&batch.entries).len(),
            batch.entries.len(),
            used.lines,
            used.bytes
        );
        let entries = batch.entries;
        let mut more = more_lines::Lines::new(self.provider.reads_file_lines());
        more.hold(batch.patches);
        Ready {
            index: Rc::new(index_of(&entries)),
            parents: Rc::new(parents_of(&entries)),
            entries: Rc::new(entries),
            pull,
            state,
            files,
            deferred: batch.deferred,
            bulk: None,
            bulks: load::Generations::default(),
            bulk_note: None,
            words: word_marks::WordMarks::of(batch.words),
            fills: line_fills::LineFills::of(batch.runs, batch.contexts),
            bound: Rc::new(batch.bound),
            used,
            more,
            stopped: batch.stopped,
            evidence: batch.evidence,
            paged,
            current: None,
            hold: None,
            thread_origin: None,
            motion: places::Motion::default(),
            last_top: None,
            _events: events,
            _observe: observe,
        }
    }

    fn stopped_notice(&self) -> Option<Notice> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        paging_notice(ready.stopped.as_ref(), ready.evidence, ready.entries.len())
    }

    /// A check that predates this comparison (or a newer answer) cannot
    /// change its status, even for the same PR after a reload.
    pub(crate) fn accepts_refresh(&self, event: &crate::state::freshness::ReaderRefresh) -> bool {
        event.started >= self.observed_at && self.pull().is_some_and(|p| p.node_id == event.id)
    }

    pub(crate) fn observe_revision(
        &mut self,
        started: Instant,
        revision: &crate::state::freshness::Snapshot,
        cx: &mut Context<Self>,
    ) {
        let pull = match &mut self.body {
            Body::Ready(ready) => &mut ready.pull,
            Body::Empty(pull) => pull.as_mut(),
            _ => return,
        };
        self.observed_at = started;
        let changed = self.changed || revision.changed(pull);
        if changed != self.changed || pull.state != revision.state {
            self.changed = changed;
            pull.state = revision.state;
            Self::note_state(pull, cx);
            cx.notify();
        }
    }

    /// A thread answer is independent of the notice slot and its Undo.
    pub(super) fn offer_latest_for_threads(&mut self) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let answered = self.review.answered_head.as_deref();
        self.changed |=
            threads_name_another_head(&self.review.status, answered, &ready.pull.head_oid);
    }

    /// Whether focus is where new code may take it from: the code shown
    /// now, the reader itself, or nowhere (N7).
    fn focus_is_ours(&self, window: &Window, cx: &App) -> bool {
        let in_code = match &self.body {
            Body::Ready(ready) => ready.state.focus_handle(cx).contains_focused(window, cx),
            _ => false,
        };
        in_code || self.focus.is_focused(window) || window.focused(cx).is_none()
    }

    /// A deliberate move in the code: it replaces a thread target, and the
    /// place is saved once it settles (R38, R39).
    fn moved_to_code(&mut self, cx: &mut Context<Self>) {
        self.finished = false;
        self.visit.moved_in_code();
        self.schedule_checkpoint(cx);
    }

    /// The reader is done with this pull request: its place, as it stands
    /// now (marks included), is saved and finished by the window, and no
    /// later save in this visit undoes that unless the reader moves or
    /// ticks a file again. Nothing is sent to GitHub.
    #[cfg_attr(not(all(test, feature = "shots")), allow(dead_code))]
    pub fn finish_review(&mut self, cx: &mut Context<Self>) {
        let pr_id = match &self.body {
            Body::Ready(ready) => Some(ready.pull.node_id.clone()),
            Body::Empty(pull) => Some(pull.node_id.clone()),
            _ => None,
        }
        .filter(|id| !id.is_empty())
        .or_else(|| self.target.resume.as_ref().map(|p| p.pr_id.clone()));
        // Nothing to finish: back to the board all the same, nothing
        // recorded.
        let Some(pr_id) = pr_id else {
            cx.emit(ReaderEvent::Back);
            return;
        };
        let place = self.place(cx);
        self.finished = true;
        self._checkpoint = None;
        cx.emit(ReaderEvent::Finished(pr_id, place.map(Box::new)));
    }

    /// Save the place shortly after deliberate navigation stops, not on
    /// every step.
    pub(super) fn schedule_checkpoint(&mut self, cx: &mut Context<Self>) {
        self._checkpoint = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1_500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this._checkpoint = None;
                cx.emit(ReaderEvent::Checkpoint);
            });
        }));
    }

    fn note_state(pull: &PullIdentity, cx: &mut Context<Self>) {
        if !pull.node_id.is_empty() {
            cx.emit(ReaderEvent::Reading {
                pr_id: pull.node_id.clone(),
                closed: places::confirmed_closed(pull),
            });
        }
    }

    /// Read the live identity on exit: a freshness check may have found
    /// a close or merge without rebuilding the diff or emitting an event.
    pub(crate) fn closed_id(&self) -> Option<&str> {
        let pull = self.pull()?;
        (places::confirmed_closed(pull) && !pull.node_id.is_empty())
            .then_some(pull.node_id.as_str())
    }

    /// Recent reads in the toolbar (wide) or More (narrow).
    pub fn set_recent(&mut self, recent: RecentReads) {
        self.recent = Some(recent);
    }

    /// Whether resolved threads are listed (the Threads list's checkbox and
    /// View → Include Resolved Threads).
    pub fn include_resolved(&self) -> bool {
        self.review.include_resolved
    }

    pub fn set_include_resolved(&mut self, include: bool, cx: &mut Context<Self>) {
        if self.your_turn_only {
            return;
        }
        self.review.include_resolved = include;
        cx.emit(ReaderEvent::ResolvedChanged);
        cx.notify();
    }

    /// Settings → Syntax colouring, applied to the open reader in place:
    /// the code is not rebuilt and the reading line stays.
    pub fn set_syntax(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.syntax == on {
            return;
        }
        self.syntax = on;
        if let Body::Ready(ready) = &self.body {
            ready.state.update(cx, |state, cx| {
                if on {
                    state.clear_syntax_highlighter(cx);
                } else {
                    state.set_syntax_highlighter(no_syntax, cx);
                }
            });
        }
        cx.notify();
    }

    /// How comments on the code are drawn (View menu's tick).
    pub fn comments(&self) -> Comments {
        self.review.folds.mode
    }

    /// All comments at once: expanded, collapsed or hidden. The line being
    /// read stays where it is while the cards change height.
    pub fn set_comments(&mut self, mode: Comments, _window: &mut Window, cx: &mut Context<Self>) {
        self.hold_line(cx, |this| this.review.folds.set_mode(mode));
        // Focus on a card control that this took away goes to the code when
        // the frame without it is drawn (`_focus_lost`); a control that
        // still draws keeps it (Q11, S8; review b8ef629 #8).
        self.notice = Some(Notice {
            text: match mode {
                Comments::Expanded => copy::COMMENTS_EXPANDED,
                Comments::Collapsed => copy::COMMENTS_COLLAPSED,
                Comments::Hidden => copy::COMMENTS_HIDDEN,
            }
            .into(),
            action: None,
        });
        cx.emit(ReaderEvent::ResolvedChanged);
        cx.notify();
    }

    /// Hide thread: the card leaves the code and the view stays put. Focus
    /// goes to the marker that now stands for it, or the header's Show for
    /// a file-level card, never to a control that no longer exists (hub
    /// 1219 A).
    pub(crate) fn hide_card(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self
            .hideables(cx)
            .into_iter()
            .find(|thread| thread.id == id);
        let took = if hidden
            .as_ref()
            .is_some_and(|t| t.at() == threads::ShowAt::Threads)
        {
            self.review.folds.hide(id)
        } else {
            let mut took = true;
            self.hold_line(cx, |this| took = this.review.folds.hide(id));
            took
        };
        if !took {
            // Refused at the cap: the card stays, so focus stays on it.
            self.say_card_states_full(cx);
            return;
        }
        let row = |path: &str, side, line| self.drawn_row(path, side, line);
        let after = hidden.map_or(threads::FocusAfter::Code, |thread| {
            threads::after_hide(&thread, &self.review.folds, &row)
        });
        self.focus_to(after, window, cx);
        cx.notify();
    }

    /// The row the diff draws a line on in the current layout: Unified
    /// draws an unchanged old line on its new line's row, Split gives each
    /// side its own cell (review b8ef629 #2).
    fn drawn_row(
        &self,
        path: &str,
        side: prmarmot_core::reader::place::Side,
        line: u32,
    ) -> (prmarmot_core::reader::place::Side, u32) {
        match &self.body {
            Body::Ready(ready) if self.mode == DiffMode::Unified => {
                ready.fills.unified_row(path, side, line)
            }
            _ => (side, line),
        }
    }

    /// Move keyboard focus to what [`threads::FocusAfter`] names; the
    /// element takes the handle when it next draws.
    fn focus_to(
        &mut self,
        after: threads::FocusAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &after {
            threads::FocusAfter::Marker(_) => self.marker_focus.focus(window, cx),
            threads::FocusAfter::Header(_) => self.header_focus.focus(window, cx),
            threads::FocusAfter::Card(_) => self.card_focus.focus(window, cx),
            threads::FocusAfter::Code => {
                if let Body::Ready(ready) = &self.body {
                    ready.state.focus_handle(cx).focus(window, cx);
                }
            }
        }
        self.focus_after = Some(after);
    }

    /// Hide all's Show: back to the mode before, hand-hidden threads still
    /// hidden; focus to the code, as the control leaves.
    pub(crate) fn show_all_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hold_line(cx, |this| this.review.folds.show_all());
        self.focus_to(threads::FocusAfter::Code, window, cx);
        self.notice = Some(Notice {
            text: match self.review.folds.mode {
                Comments::Expanded => copy::COMMENTS_EXPANDED,
                Comments::Collapsed => copy::COMMENTS_COLLAPSED,
                Comments::Hidden => copy::COMMENTS_HIDDEN,
            }
            .into(),
            action: None,
        });
        cx.emit(ReaderEvent::ResolvedChanged);
        cx.notify();
    }

    /// One card collapsed or expanded, from its disclosure.
    pub(crate) fn toggle_card(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let mut took = true;
        self.hold_line(cx, |this| took = this.review.folds.toggle(&id));
        if !took {
            self.say_card_states_full(cx);
            return;
        }
        cx.notify();
    }

    /// Why a card's own control did nothing (review b8ef629 #7).
    fn say_card_states_full(&mut self, cx: &mut Context<Self>) {
        self.notice = Some(Notice {
            text: copy::card_states_full(prmarmot_core::reader::review::MAX_THREADS_PER_READER)
                .into(),
            action: None,
        });
        cx.notify();
    }

    /// Change what the cards look like without moving the line at the top:
    /// cards sit inside their line's row, so putting the same line back at
    /// the top keeps it through the re-measure.
    fn hold_line(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let top = match &self.body {
            Body::Ready(ready) => {
                let state = ready.state.read(cx);
                state
                    .top_visible_line(DiffSide::Modified)
                    .or_else(|| state.top_visible_line(DiffSide::Original))
            }
            _ => None,
        };
        change(self);
        if let (Some(top), Body::Ready(ready)) = (top, &mut self.body) {
            ready
                .state
                .update(cx, |state, cx| state.scroll_to_line(top, cx));
            own_scroll(ready);
        }
    }

    /// What this reader was opened on.
    pub fn target(&self) -> &ReaderTarget {
        &self.target
    }

    /// What to save for this visit (R38-R42): `None` unless the code is in.
    /// Unmoved, a resumed place is kept as it was (only the visit time
    /// changes) and a fresh open saves the first file; moved, the line at
    /// the top, or the thread opened last with that line as its fallback.
    pub fn place(&self, cx: &App) -> Option<prmarmot_core::reader::place::Place> {
        if self.finished {
            return None;
        }
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let now = chrono::Utc::now();
        let cutoff = self.next_cutoff();
        places::visit_place(self.target.resume.as_ref(), &self.visit, cutoff, || {
            self.place_here(ready, cutoff, now, cx)
        })
        .map(|mut place| {
            place.viewed =
                prmarmot_core::reader::viewed::merge(&self.marks, &[], &Default::default());
            place.unviewed =
                prmarmot_core::reader::viewed::merge(&self.unviewed, &[], &Default::default());
            place
        })
    }

    /// The place the reader is at: the line at the top once moved, or the
    /// thread opened last with that line as its fallback; unmoved, the
    /// first file's header.
    fn place_here(
        &self,
        ready: &Ready,
        cutoff: Option<chrono::DateTime<chrono::Utc>>,
        now: chrono::DateTime<chrono::Utc>,
        cx: &App,
    ) -> Option<prmarmot_core::reader::place::Place> {
        let (code, thread) = if self.visit.moved {
            self.visit.moved_place(self.top_anchor(ready, cx))?
        } else {
            let thread_file = self
                .visit
                .thread
                .as_deref()
                .and_then(|id| self.review.thread(id))
                .map(|thread| thread.path.as_str());
            let listed = |path: &str| ready.entries.iter().any(|entry| entry.path == path);
            places::unmoved_place(
                &self.visit,
                thread_file,
                listed,
                &ready.entries.first()?.path,
            )
        };
        let anchor = match thread {
            Some(id) => places::thread_anchor(code, id),
            None => code,
        };
        Some(places::checkpoint(&ready.pull, anchor, cutoff, now))
    }

    /// The line at the top of the code, or the current file's header.
    fn top_anchor(&self, ready: &Ready, cx: &App) -> Option<prmarmot_core::reader::place::Anchor> {
        let line = ready
            .jump_line(self.painted.borrow().top_file(), cx)
            .or_else(|| ready.top_line(cx));
        let code = match line {
            Some(top) => {
                let side = places::side(top.side());
                let blob = ready
                    .files
                    .iter()
                    .find(|file| file.path() == top.path())
                    .and_then(|file| {
                        let (old, new) = places::header_blobs(file);
                        match side {
                            prmarmot_core::reader::place::Side::Old => old,
                            prmarmot_core::reader::place::Side::New => new,
                        }
                    });
                let line = u32::try_from(top.line()).ok()?;
                places::line_anchor(top.path(), side, line, blob)
            }
            None => {
                let at = ready.current.unwrap_or(0);
                places::header_anchor(&ready.entries.get(at)?.path)
            }
        };
        Some(code)
    }

    /// The cutoff to save: a deliberately visited complete snapshot sets a
    /// new one; otherwise the saved one carries on (R31).
    fn next_cutoff(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        let fresh = self
            .visit
            .threads_visited
            .then(|| {
                prmarmot_core::reader::review::snapshot_cutoff(
                    self.review.index.threads(),
                    self.review.index.complete,
                )
            })
            .flatten();
        fresh.or(self.review.prior_cutoff)
    }

    /// Reopen at the saved place once the code is in (R40-R42): exact only
    /// on evidence, otherwise the fallback the policy names, and always say
    /// which. Never saves anything by itself.
    fn apply_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resumed {
            return;
        }
        let Some(place) = self.target.resume.clone() else {
            return;
        };
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        self.resumed = true;
        use prmarmot_core::reader::resume::{self, Current, FileFacts, Landing};
        // Runs and blobs of the files whose code is in.
        let shown: HashMap<&str, places::Evidence> = ready
            .files
            .iter()
            .map(|file| {
                (
                    file.path().as_ref(),
                    (places::file_runs(file), places::header_blobs(file)),
                )
            })
            .collect();
        let empty = Vec::new();
        let facts: Vec<FileFacts> = ready
            .entries
            .iter()
            .map(|entry| {
                let parsed = shown.get(entry.path.as_str());
                FileFacts {
                    path: &entry.path,
                    former_path: entry.former_path.as_deref(),
                    shown: parsed.is_some() && entry.state == FileState::Shown,
                    old_blob: parsed.and_then(|p| p.1 .0.as_deref()),
                    new_blob: parsed.and_then(|p| p.1 .1.as_deref()),
                    hunks: parsed.map_or(&empty, |p| &p.0),
                }
            })
            .collect();
        let current = Current {
            base_ref: &ready.pull.base_ref,
            base_oid: Some(ready.pull.base_oid.as_str()).filter(|o| !o.is_empty()),
            head_oid: Some(ready.pull.head_oid.as_str()).filter(|o| !o.is_empty()),
            complete: every_file_listed(ready),
            noun: self.noun,
        };
        let outcome = resume::resume(&place, current, &facts);
        self.held_return = match &outcome.pending {
            resume::Pending::File { path } => Some(path.clone()),
            _ => None,
        };
        drop(facts);
        drop(shown);
        let landing = outcome.landing.clone();
        // A resumed place is an explicit jump: its file is held for the
        // tree, `v` and the file keys even where the code cannot bring it
        // to the top; the default position holds nothing (Amp, hub 1363).
        match landing {
            Landing::Line { path, side, line } | Landing::Nearby { path, side, line } => {
                ready.hold_path(&path);
                let position =
                    DiffLinePosition::new(path, threads::diff_side_of(side), line as usize);
                ready
                    .state
                    .update(cx, |state, cx| state.scroll_to_line(position, cx));
            }
            Landing::Header { path } => {
                ready.hold_path(&path);
                ready
                    .state
                    .update(cx, |state, cx| state.scroll_to_file(&path, cx));
            }
            Landing::FirstFile => {}
        }
        // Our own scroll: where it lands is the new rest, not a move (P10).
        own_scroll(ready);
        let _ = window;
        let text = outcome.notices.join(" ");
        self.notice = Some(match self.notice.take() {
            // A paging notice keeps its action; the resume sentence follows.
            Some(notice) => Notice {
                text: format!("{} {text}", notice.text).into(),
                action: notice.action,
            },
            None => Notice {
                text: text.into(),
                action: None,
            },
        });
        // A saved thread reopens when threads are in (R39).
        if place.anchor.thread_id.is_some() {
            self.resume_thread(window, cx);
        }
    }

    /// Reopen the saved thread once the threads say where it is (R39).
    pub(super) fn resume_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .target
            .resume
            .as_ref()
            .and_then(|place| place.anchor.thread_id.clone())
        else {
            return;
        };
        if !self.resumed || self.thread_resumed || self.review.status != threads::Status::Loaded {
            return;
        }
        // Looked for once: a later page never yanks the reader to it.
        self.thread_resumed = true;
        let held = self.review.thread(&id).is_some();
        let found =
            prmarmot_core::reader::resume::ThreadResume::of(held, self.review.index.complete);
        if held {
            let items = self.thread_items(cx);
            let placement = items.iter().find(|item| item.id == id).map_or(
                review::Placement::Unplaced(review::Unplaced::NotLoaded),
                |i| i.placement,
            );
            // Reopening is neither a move (R42) nor a new visit (R31).
            self.go_to_thread(&id, placement, places::ThreadOpen::Resume, window, cx);
        }
        let text = found.text();
        self.notice = Some(Notice {
            text: text.into(),
            action: None,
        });
        cx.notify();
    }

    /// Whether the file at widget path `path` shows only its header.
    fn header_only(&self, path: &str) -> bool {
        let Body::Ready(ready) = &self.body else {
            return false;
        };
        ready
            .index
            .get(path)
            .and_then(|&at| ready.entries.get(at))
            .is_some_and(|entry| entry.note().is_some())
    }

    /// A key, the wheel or a press from the reader: from here a new top
    /// line is the reader moving.
    fn reader_input(&mut self) {
        self.tree_tick = None;
        if let Body::Ready(ready) = &mut self.body {
            ready.motion.input();
        }
    }

    /// The rail follows the file whose line is verified at the top of the
    /// viewport; a header-only stretch leaves the last mark (R13).
    fn follow_viewport(&mut self, cx: &mut Context<Self>) {
        // A top line other than where our own last scroll or rebuild left
        // it is the reader moving, by any input: wheel, keys, scrollbar
        // (P3). It replaces a thread target and is saved once it settles.
        let (left, reflowed) = match &mut self.body {
            Body::Ready(ready) => {
                let state = ready.state.read(cx);
                let reflowed = ready.motion.folds(fold_fingerprint(&ready.files, state));
                let left = state
                    .top_visible_line(DiffSide::Modified)
                    .or_else(|| state.top_visible_line(DiffSide::Original))
                    .is_some_and(|top| ready.motion.at((top.path().clone(), top.line())));
                (left, reflowed)
            }
            _ => (false, false),
        };
        // A fold by any path (the kit's chevron, Viewed, a late seed,
        // Collapse all) keeps the line reached before it (hub 1209 #2).
        if reflowed {
            if let Body::Ready(ready) = &mut self.body {
                let before = ready.last_top.as_ref().map(|(_, anchor)| anchor.clone());
                // What the fold moves is ours: it does not let a held file
                // go, whatever input or press came before it.
                if let Some(hold) = ready.hold.as_mut() {
                    hold.input = None;
                    hold.press = None;
                }
                self.visit.reflowed(before);
            }
        }
        if left {
            self.moved_to_code(cx);
        }
        self.visit.settled();
        self.note_top(cx);
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        // The line fills' window moves when the view nears its edge.
        if fill_top(ready, cx).is_some_and(|top| ready.fills.stale(&ready.entries, top)) {
            cx.notify();
        }
    }

    /// Reader input reached the code (a wheel packet or a key that
    /// notified the state while no scroll of ours settles): a held file is
    /// let go if the next paint shows the code moved (hub 1318). During a
    /// press the press decides: a press on the thumb can nudge the list by
    /// a point without moving the top line, and that is not a move.
    fn held_input(&mut self, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        if ready.motion.settling() {
            return;
        }
        if let Some(hold) = ready
            .hold
            .as_mut()
            .filter(|hold| hold.input.is_none() && hold.press.is_none())
        {
            let mut painted = self.painted.borrow_mut();
            hold.input = Some(painted.layout());
            painted.look = true;
            cx.notify();
        }
    }

    /// Where the code stands: the kit's top line and the painted top file.
    fn spot(&self, cx: &App) -> top_file::Spot {
        let line = match &self.body {
            Body::Ready(ready) => {
                let state = ready.state.read(cx);
                state
                    .top_visible_line(DiffSide::Modified)
                    .or_else(|| state.top_visible_line(DiffSide::Original))
                    .map(|top| (top.path().clone(), top.line()))
            }
            _ => None,
        };
        (line, self.painted.borrow().top_file())
    }

    /// A press in the code pane while a file is held: where the code stood,
    /// so a scrollbar drag or track click that moves it lets the file go
    /// (Amp, hub 1363) and a press alone does not.
    fn press_began(&mut self, cx: &mut Context<Self>) {
        let spot = self.spot(cx);
        if let Body::Ready(ready) = &mut self.body {
            if let Some(hold) = ready.hold.as_mut() {
                hold.press = Some(top_file::Press {
                    at: spot,
                    up: false,
                });
            }
        }
    }

    /// The press ended: the next paint says whether it moved the code.
    fn press_ended(&mut self, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        if let Some(press) = ready.hold.as_mut().and_then(|hold| hold.press.as_mut()) {
            press.up = true;
            self.painted.borrow_mut().look = true;
            cx.notify();
        }
    }

    /// After a paint of the code: the current file is the file whose header
    /// the top shows (hub 1318, Amp's ruling a), unless an explicit move
    /// holds its file (ruling b) and the reader has not moved the code since.
    fn follow_painted(&mut self, cx: &mut Context<Self>) {
        let spot = self.spot(cx);
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let (top, layout) = {
            let mut painted = self.painted.borrow_mut();
            let top = painted.top_file();
            painted.seen = top;
            painted.look = false;
            (top, painted.layout())
        };
        if let Some(ThreadJump::Pending(origin)) = &ready.thread_origin {
            ready.thread_origin = (ready.jump_line(top, cx).as_ref() != Some(origin))
                .then(|| ThreadJump::Away(origin.clone()));
            cx.notify();
        }
        if let Some(hold) = ready.hold.as_mut() {
            if !top_file::release(hold, &layout, &spot) {
                return;
            }
            ready.hold = None;
        }
        let top = top
            .and_then(|at| ready.entries.get(at))
            .map(|e| e.path.as_str());
        let Some(at) = rail_follows(&ready.index, top, ready.current) else {
            return;
        };
        #[cfg(feature = "perf")]
        crate::perf::set_context(format!("file {at} (new file) {top:?}"));
        ready.current = Some(at);
        self.follow_tree(cx);
        cx.notify();
    }

    /// The pointer, the last deliberate input or a menu is on the tree: a
    /// passive follow leaves its folds and scroll alone until released.
    fn tree_in_use(&self) -> bool {
        self.rail_hovered || self.tree_owns_input || self.tree_menu.is_some()
    }

    /// Open the Viewed menu of the real folder `folder` at `at` (window
    /// points): its counted commands over what a mark on it covers, the
    /// ones with nothing to do left out (no menu when none is left). Focus
    /// goes back where it was when the menu closes.
    pub(crate) fn open_tree_menu(
        &mut self,
        folder: &str,
        at: gpui::Point<gpui::Pixels>,
        anchor: gpui::Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let kept = self.tree_kept(ready);
        let cover = marks::cover(
            &ready.entries,
            folder,
            every_file_listed(ready),
            kept.as_deref().map(Vec::as_slice),
        );
        let items = marks::FolderCommands::new(&ready.entries, &cover, &self.viewed).items();
        if items.is_empty() {
            return;
        }
        let rows = items.clone();
        // Back to the tree when focus was in it (a row's More button is
        // gone once the pointer leaves), else where it was.
        let back = if self.tree_focus.contains_focused(window, cx) {
            self.tree_focus.clone()
        } else {
            window
                .focused(cx)
                .unwrap_or_else(|| self.tree_focus.clone())
        };
        let view = cx.entity().downgrade();
        let folder_path = folder.to_owned();
        let menu = gpui_component::menu::PopupMenu::build(window, cx, move |mut menu, _, _| {
            menu = menu.action_context(back);
            for (label, on) in items {
                let view = view.clone();
                let folder = folder_path.clone();
                menu = menu.item(gpui_component::menu::PopupMenuItem::new(label).on_click(
                    move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.mark_folder(&folder, on, cx);
                        });
                    },
                ));
            }
            menu
        });
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, _, cx| {
            this.tree_menu = None;
            this.tree_released(cx);
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);
        self.tree_menu = Some(TreeMenu {
            folder: folder.to_owned(),
            items: rows,
            at,
            anchor,
            view: menu,
            select_first: Rc::new(Cell::new(false)),
            _dismiss: dismiss,
        });
        cx.notify();
    }

    /// `v` in the tree: the cursor's file ticked or unticked; on a folder,
    /// the rest of what a mark on it covers marked viewed, or all of it
    /// unmarked once every covered file is viewed. The cursor stays; if
    /// its row leaves (Unviewed only), it moves to the next row that stays.
    pub(crate) fn tree_cursor_viewed(&mut self, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let tick = self.tree_tick.take();
        let Some(ix) = self
            .tree_cursor
            .as_deref()
            .and_then(|path| tree::locate(&rows, path))
        else {
            return;
        };
        match &rows[ix] {
            tree::Row::Leaf(leaf) => {
                let Body::Ready(ready) = &self.body else {
                    return;
                };
                let mut undo = self.mark_snapshot(ready, &[leaf.entry], cx);
                // Only folding the code at the top loses its anchor. A file
                // selected elsewhere in Files must not steal the viewport.
                let origin = {
                    let painted = self.painted.borrow();
                    if painted.top_file() != Some(leaf.entry)
                        || ready.state.read(cx).is_file_collapsed(&leaf.path)
                    {
                        None
                    } else if painted.at_header() {
                        Some(TickOrigin::Header)
                    } else {
                        ready
                            .jump_line(painted.top_file(), cx)
                            .filter(|line| line.path() == &leaf.path)
                            .map(TickOrigin::Line)
                    }
                };
                if let Some(tree) = self.toggle_viewed(leaf.entry, cx) {
                    undo.tree = Some(tree);
                    self.tree_tick = Some(TreeTick {
                        file: leaf.path.clone(),
                        origin,
                        undo,
                    });
                }
            }
            tree::Row::Folder(folder) => {
                if let Some(tick) = tick.filter(|t| {
                    t.file
                        .rsplit_once('/')
                        .is_some_and(|(dir, _)| dir == folder.path)
                }) {
                    self.restore_marks(tick.undo, cx);
                    if let (Some(origin), Body::Ready(ready)) = (tick.origin, &mut self.body) {
                        ready.state.update(cx, |state, cx| match origin {
                            TickOrigin::Header => state.scroll_to_file(&tick.file, cx),
                            TickOrigin::Line(line) => state.scroll_to_line(line, cx),
                        });
                        own_scroll(ready);
                    }
                    self.tree_cursor = Some(tick.file);
                    return;
                }
                let Body::Ready(ready) = &self.body else {
                    return;
                };
                let kept = self.tree_kept(ready);
                let cover = marks::cover(
                    &ready.entries,
                    &folder.path,
                    every_file_listed(ready),
                    kept.as_deref().map(Vec::as_slice),
                );
                let on = marks::FolderCommands::new(&ready.entries, &cover, &self.viewed).key();
                if let Some(on) = on {
                    let path = folder.path.clone();
                    self.mark_folder(&path, on, cx);
                }
            }
        }
    }

    /// The pointer entered or left a folder row: its More button comes and
    /// goes with it.
    pub(crate) fn hover_tree_folder(&mut self, path: &str, over: bool, cx: &mut Context<Self>) {
        let now = if over {
            Some(path.to_owned())
        } else if self.tree_hover.as_deref() == Some(path) {
            None
        } else {
            return;
        };
        if self.tree_hover != now {
            self.tree_hover = now;
            cx.notify();
        }
    }

    /// Shift+F10 on the tree: the menu of the folder under the keyboard
    /// cursor, below its row.
    fn open_tree_menu_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let Some(ix) = self
            .tree_cursor
            .as_deref()
            .and_then(|path| tree::locate(&rows, path))
        else {
            return;
        };
        let tree::Row::Folder(folder) = &rows[ix] else {
            return;
        };
        let left = self.rail_scroll.0.borrow().base_handle.bounds().left();
        let at = point(left + px(24.), self.tree_row_bottom(ix));
        let path = folder.path.clone();
        self.open_tree_menu(&path, at, gpui::Anchor::TopLeft, window, cx);
        if let Some(menu) = &self.tree_menu {
            menu.select_first.set(true);
        }
    }

    /// The bottom edge of the tree's row `ix`, in window points.
    pub(crate) fn tree_row_bottom(&self, ix: usize) -> gpui::Pixels {
        let handle = self.rail_scroll.0.borrow().base_handle.clone();
        handle.bounds().top() + handle.offset().y + px((ix + 1) as f32 * tree_rail::TREE_ROW_HEIGHT)
    }

    /// The tree follows the reading after a passive move: the folders on
    /// the way to the current file open, those the reading opened and left
    /// close (core's rules), and the file's row (or the closed folder the
    /// reader keeps shut around it) comes into view at the nearest edge.
    /// While the tree is in use it waits and follows once on release,
    /// without replaying the files passed meanwhile. A file the Files
    /// filter hides stays hidden: nothing opens or scrolls.
    fn follow_tree(&mut self, cx: &mut Context<Self>) {
        if self.tree_in_use() {
            self.follow_pending = true;
            return;
        }
        self.follow_pending = false;
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let Some(at) = ready.current else {
            return;
        };
        let Some(path) = ready.entries.get(at).map(|e| e.path.clone()) else {
            return;
        };
        if self
            .tree_kept(ready)
            .is_some_and(|kept| !kept.get(at).copied().unwrap_or(false))
        {
            return;
        }
        if !self.searching() {
            if let Some(folds) = &mut self.tree_folds {
                folds.follow(&path);
            }
        }
        self.reveal_in_rail(at);
        cx.notify();
    }

    /// A wheel, a scroll key or a press in the code: the last deliberate
    /// input is the code's, so the tree no longer holds the follow back,
    /// wherever keyboard focus was left.
    fn code_took_input(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.tree_owns_input) {
            self.tree_released(cx);
        }
    }

    /// The tree is no longer in use: catch up with the reading once.
    fn tree_released(&mut self, cx: &mut Context<Self>) {
        if self.follow_pending && !self.tree_in_use() {
            self.follow_tree(cx);
        }
    }

    /// Remember the line at the top, and its anchor when it changed.
    fn note_top(&mut self, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let state = ready.state.read(cx);
        let Some(top) = state
            .top_visible_line(DiffSide::Modified)
            .or_else(|| state.top_visible_line(DiffSide::Original))
        else {
            return;
        };
        let key = (top.path().clone(), top.line());
        if ready
            .last_top
            .as_ref()
            .is_some_and(|(seen, _)| *seen == key)
        {
            return;
        }
        let anchor = self.top_anchor(ready, cx);
        if let (Body::Ready(ready), Some(anchor)) = (&mut self.body, anchor) {
            ready.last_top = Some((key, anchor));
        }
    }

    /// Bring the file's row (or the closed folder holding it) into the
    /// list's view at the nearest edge, never moving a row already in
    /// view; never under a pointer browsing the list (ruling 1234).
    fn reveal_in_rail(&self, at: usize) {
        if self.rail_hovered {
            return;
        }
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let Some(entry) = ready.entries.get(at) else {
            return;
        };
        if let Some(row) = tree::locate(&self.tree_rows(), &entry.path) {
            self.rail_scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// The files the list shows, in its order.
    fn visible_rows(&self) -> Vec<usize> {
        self.tree_rows()
            .iter()
            .filter_map(|row| match row {
                tree::Row::Leaf(leaf) => Some(leaf.entry),
                tree::Row::Folder(_) => None,
            })
            .collect()
    }

    fn set_mode(&mut self, mode: DiffMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if let Body::Ready(ready) = &self.body {
            #[cfg(feature = "perf")]
            {
                self.switch_started = Some(Instant::now());
                let view = cx.entity().downgrade();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, cx| {
                        if let Some(view) = view.upgrade() {
                            if let Some(started) =
                                view.update(cx, |this, _| this.switch_started.take())
                            {
                                crate::perf::mark("layout_switch", started.elapsed());
                            }
                        }
                    });
                });
            }
            ready.state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        let _ = window;
        cx.notify();
    }

    /// An explicit layout choice: kept for later readers and relaunch on
    /// this device (R6). The measurement key does not write it.
    fn choose_mode(&mut self, mode: DiffMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            crate::config::persist_reader_layout(mode == DiffMode::Split);
        }
        self.set_mode(mode, window, cx);
    }

    /// Reveal a file's header from the rail, picker or Previous/Next file.
    fn go_to_file(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(entry) = ready.entries.get(at) else {
            return;
        };
        let path = entry.path.clone();
        ready.thread_origin = None;
        ready.hold(at);
        self.visit.moved_in_code();
        self.tree_cursor = Some(path.clone());
        ready
            .state
            .update(cx, |state, cx| state.scroll_to_file(&path, cx));
        own_scroll(ready);
        ready.state.focus_handle(cx).focus(window, cx);
        self.picker_open = false;
        self.reveal_path(&path);
        self.reveal_in_rail(at);
        // A deliberate move: saved once it settles (P3).
        self.schedule_checkpoint(cx);
        cx.notify();
    }

    fn file_destination(&self, ready: &Ready, forward: bool) -> Option<usize> {
        files::step(
            ready.entries.len(),
            ready.current,
            self.tree_kept(ready).as_deref().map(Vec::as_slice),
            forward,
        )
    }

    fn step_file(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        if let Some(at) = self.file_destination(ready, forward) {
            self.go_to_file(at, window, cx);
        }
    }

    /// The code's top line as the stream's file and line, on the new side
    /// or else the old one.
    fn step_place(&self, cx: &App) -> Option<StepPlace> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        ready
            .top_line(cx)
            .map(|p| (ready.index.get(p.path()).copied(), p.line()))
    }

    fn step_change(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.moved_to_code(cx);
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        // A change step ends an explicit file hold (hub 1332, Amp): the
        // kit gives no file for where it lands, so the painted top leads.
        ready.thread_origin = None;
        ready.hold = None;
        self.painted.borrow_mut().look = true;
        let state = ready.state.clone();
        // A step pressed before the last one landed starts where that
        // one started.
        let before = match self.change_step {
            Some((_, _, before)) => before,
            None => self.step_place(cx),
        };
        state.update(cx, |state, cx| {
            if forward {
                state.next_change(cx)
            } else {
                state.previous_change(cx)
            }
        });
        // The kit scrolls the list, but reads the top line from the rows
        // it laid out last frame until it lays them out again: straight
        // after the step it names the line above the target, which can
        // equal where the step began. Decide once the frame that draws the
        // landing has been laid out (the callbacks run before a frame's
        // draw, so the second sees the first's layout).
        self.change_steps += 1;
        let step = self.change_steps;
        self.change_step = Some((step, forward, before));
        self.notice = self.stopped_notice();
        let view = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| this.settle_change_step(step, cx));
                }
            });
        });
        cx.notify();
    }

    /// Says where a change step landed (R16), once it is laid out: the kit
    /// wraps both ways without a word (gpui-component 0.13 `move_change`,
    /// `.or(groups.first())` and `.or(groups.last())`).
    fn settle_change_step(&mut self, step: u64, cx: &mut Context<Self>) {
        let Some((pending, forward, before)) = self.change_step else {
            return;
        };
        if pending != step {
            return;
        }
        self.change_step = None;
        let after = self.step_place(cx);
        if let Some(text) = change_step_notice(forward, before, after) {
            self.notice = Some(Notice {
                text: text.into(),
                action: None,
            });
            cx.notify();
        }
    }

    fn load_file(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self._refresh.is_some() {
            return;
        }
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(entry) = ready.entries.get(at).cloned() else {
            return;
        };
        // Load remaining files charged the usage when it started; its files
        // are on their way.
        if ready.bulk.is_some() {
            return;
        }
        let Some(text) = ready.deferred.remove(&entry.path).map(|kept| kept.text) else {
            return;
        };
        let budget = budget();
        let mut entries = (*ready.entries).clone();
        match load::load_file(&text, &budget, &mut ready.used) {
            Ok((file, bound)) => {
                entries[at].state = FileState::Shown;
                Rc::make_mut(&mut ready.bound).extend(bound.map(|b| (entry.path.clone(), b)));
                if let Some(slot) = ready
                    .files
                    .iter_mut()
                    .find(|f| f.path().as_str() == entry.path)
                {
                    *slot = file;
                }
                ready.fills.insert(entry.path.clone(), &text);
                ready.more.hold_one(&entry.path, &text);
                let files = ready.files.clone();
                let path = entry.path.clone();
                ready.thread_origin = None;
                ready.state.update(cx, |state, cx| {
                    state.set_files(files, cx);
                    state.set_file_collapsed(&path, false, cx);
                    state.scroll_to_file(&path, cx);
                });
            }
            Err(state) => entries[at].state = state,
        }
        let shown = entries[at].state == FileState::Shown;
        ready.entries = Rc::new(entries);
        ready.hold(at);
        if shown && places::returns_to_place(self.held_return.as_deref(), &entry.path, &self.visit)
        {
            // The saved line is in now: go on to it, as resume said; still
            // not a move, so the saved place stands (R41, R42).
            self.held_return = None;
            self.resumed = false;
            // The "load to return" sentence gives way to where it landed; a
            // paging notice keeps its action.
            if self.notice.as_ref().is_some_and(|n| n.action.is_none()) {
                self.notice = None;
            }
            self.apply_resume(window, cx);
        } else {
            self.visit.moved_in_code();
            self.schedule_checkpoint(cx);
        }
        if shown {
            self.mark_loaded_words(entry.path.clone(), text, cx);
        }
        // The file's lines are searchable now.
        self.run_find(false, cx);
        cx.notify();
    }

    /// Load unchanged lines (Oliver, 2026-12-23): one read of the file at
    /// the head commit, off the main thread; nothing moves while it waits.
    /// A reader with no room left says so and sends nothing.
    fn load_more_lines(&mut self, at: usize, cx: &mut Context<Self>) {
        // A page is charged against the usage when it starts (N2).
        if self._refresh.is_some() {
            return;
        }
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(entry) = ready.entries.get(at) else {
            return;
        };
        if entry.state != FileState::Shown {
            return;
        }
        let path = entry.path.clone();
        let Some(original) = ready.more.patch(&path) else {
            return;
        };
        if !more_lines::room(&original, &budget(), ready.used) {
            ready.more.ended(
                &path,
                more_lines::Offer::Refused(copy::UNCHANGED_LINES_OVER_LIMIT.into()),
            );
            cx.notify();
            return;
        }
        ready.more.set(&path, more_lines::Offer::Loading);
        let provider = self.provider.clone();
        let pull = ready.pull.clone();
        let state = ready.state.downgrade();
        let key = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let read_path = path.clone();
            let outcome = cx
                .background_spawn(async move {
                    more_lines::read(provider.as_ref(), &pull, &read_path, &original)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let same =
                    matches!(&this.body, Body::Ready(ready) if ready.state.downgrade() == state);
                if same {
                    this.finish_more_lines(path, outcome, cx);
                }
            });
        });
        ready.more.keep_read(key, task);
        cx.notify();
    }

    /// The read's outcome: the lines charged and put in, or why not, said
    /// under the file's header. The line at the top stays at the top.
    fn finish_more_lines(
        &mut self,
        path: String,
        outcome: more_lines::Outcome,
        cx: &mut Context<Self>,
    ) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        if ready.more.offer(&path) != Some(&more_lines::Offer::Loading) {
            return;
        }
        let mut read = match outcome {
            more_lines::Outcome::Read(read) => *read,
            more_lines::Outcome::Failed(text) => {
                ready.more.ended(&path, more_lines::Offer::Failed(text));
                cx.notify();
                return;
            }
            more_lines::Outcome::Refused(text) => {
                ready.more.ended(&path, more_lines::Offer::Refused(text));
                cx.notify();
                return;
            }
        };
        let decision = prmarmot_core::reader::more_lines::charge(
            read.original,
            &read.size.measure(&path),
            &budget(),
            &mut ready.used,
        );
        if decision != admission::Admission::Admit {
            let text = more_lines::refusal(decision);
            ready
                .more
                .ended(&path, more_lines::Offer::Refused(text.into()));
            cx.notify();
            return;
        }
        let top = {
            let state = ready.state.read(cx);
            state
                .top_visible_line(DiffSide::Modified)
                .or_else(|| state.top_visible_line(DiffSide::Original))
        };
        let was_plain = ready.bound.contains_key(&path);
        let spliced_cost = prmarmot_core::reader::more_lines::cost(&read.size.measure(&path));
        let Some((_, Ok(file))) = read.prepared.files.pop() else {
            return;
        };
        install_prepared(ready, &path, file, &mut read.prepared);
        let plain = !was_plain && ready.bound.contains_key(&path);
        if let Some(back) = ready
            .more
            .spliced(&path, read.original, spliced_cost, plain)
        {
            // Past the bound the oldest file gives its lines back: drawn with
            // its own patch again, charged as it was.
            prmarmot_core::reader::more_lines::give_back(back.cost, back.spliced, &mut ready.used);
            if let Ok(mut prepared) =
                load::prepare_loaded(vec![(back.path.clone(), back.text.to_string())], &|| false)
            {
                prepared.patches.clear();
                if let Some((_, Ok(file))) = prepared.files.pop() {
                    install_prepared(ready, &back.path, file, &mut prepared);
                }
            }
        }
        // Our own rebuild: where it leaves the top line is not a move.
        own_scroll(ready);
        let files = ready.files.clone();
        let current = ready
            .current
            .and_then(|at| ready.entries.get(at))
            .map(|entry| entry.path.clone());
        ready.state.update(cx, |state, cx| {
            state.set_files(files, cx);
            match (top.filter(|top| state.has_line(top)), current) {
                (Some(top), _) => state.scroll_to_line(top, cx),
                (None, Some(path)) => state.scroll_to_file(&path, cx),
                (None, None) => keep_top(state, cx),
            }
        });
        // The new lines are searchable now.
        self.run_find(false, cx);
        cx.notify();
    }

    /// How many kept files one Load remaining files would admit now, in
    /// diff order against what this reader has left: the N it offers.
    fn remaining_fit(&self) -> usize {
        let Body::Ready(ready) = &self.body else {
            return 0;
        };
        let measures = remaining_measures(ready);
        let measures: Vec<_> = measures
            .iter()
            .map(|(_, measure)| measure.clone())
            .collect();
        admission::remaining_that_fit(&measures, &budget(), ready.used)
    }

    /// Load remaining files (Amp's review, "Load only what the reader can
    /// show"): every kept file that still fits this reader's budget, in diff
    /// order; one that no longer fits is refused and later, smaller ones are
    /// tried. Local and read-only: nothing is fetched, no ceiling is raised.
    /// Admission and its charge happen here; the parse runs off the main
    /// thread and [`Self::finish_remaining`] puts it in.
    fn load_remaining(&mut self, cx: &mut Context<Self>) {
        // A page or a reload was admitted against the usage when it started
        // (N2): the batch waits for it.
        if self._refresh.is_some() {
            return;
        }
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        if ready.bulk.is_some() {
            return;
        }
        let picked: Vec<(usize, String)> = remaining_measures(ready)
            .into_iter()
            .map(|(at, measure)| (at, measure.path.to_owned()))
            .collect();
        if picked.is_empty() {
            return;
        }
        let mut used = ready.used;
        let decisions = {
            let measures: Vec<_> = picked
                .iter()
                .filter_map(|(_, path)| Some(ready.deferred.get(path)?.measure(path)))
                .collect();
            admission::admit_remaining(&measures, &budget(), &mut used)
        };
        ready.used = used;
        let mut entries = (*ready.entries).clone();
        let mut items = Vec::new();
        let mut refused = 0;
        for ((at, path), decision) in picked.into_iter().zip(decisions) {
            let Some(kept) = ready.deferred.remove(&path) else {
                continue;
            };
            match decision {
                Admission::Admit => items.push((path, kept.text)),
                // It can never fit now: its text goes, its header keeps the
                // reason and the browser route.
                other => {
                    entries[at].state = other.into();
                    refused += 1;
                }
            }
        }
        ready.entries = Rc::new(entries);
        ready.bulk_note = None;
        let cancel = ready.bulks.start();
        ready.bulk = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::prepare_loaded(items, &cancelled)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(prepared) = prepared {
                    this.finish_remaining(prepared, refused, cx);
                }
            });
        }));
        cx.notify();
    }

    /// The batch's files in place of their headers. Not a move: the line at
    /// the top stays at the top, Viewed files stay folded, and a file the
    /// person folded stays folded (the kit keeps folds of paths still
    /// present); the outcome is said where the action was.
    fn finish_remaining(
        &mut self,
        prepared: load::Prepared,
        refused: usize,
        cx: &mut Context<Self>,
    ) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        ready.bulk = None;
        let (top, current) = {
            let state = ready.state.read(cx);
            let top = state
                .top_visible_line(DiffSide::Modified)
                .or_else(|| state.top_visible_line(DiffSide::Original));
            let current = ready
                .current
                .and_then(|at| ready.entries.get(at))
                .map(|entry| entry.path.clone());
            (top, current)
        };
        let mut entries = (*ready.entries).clone();
        let mut unfold = Vec::new();
        let mut loaded = 0;
        let mut failed = 0;
        for (path, result) in prepared.files {
            let Some(&at) = ready.index.get(path.as_str()) else {
                continue;
            };
            match result {
                Ok(file) => {
                    if let Some(slot) = ready.files.iter_mut().find(|f| f.path().as_str() == path) {
                        *slot = file;
                    }
                    entries[at].state = FileState::Shown;
                    loaded += 1;
                    if !self.viewed.contains(&path) {
                        unfold.push(SharedString::from(path));
                    }
                }
                Err(state) => {
                    entries[at].state = state;
                    failed += 1;
                }
            }
        }
        ready.words.extend(prepared.words);
        ready.fills.extend(prepared.runs, prepared.contexts);
        Rc::make_mut(&mut ready.bound).extend(prepared.bound);
        ready.more.hold(prepared.patches);
        ready.entries = Rc::new(entries);
        // Our own rebuild: where it leaves the top line is not a move.
        own_scroll(ready);
        let files = ready.files.clone();
        ready.state.update(cx, |state, cx| {
            state.set_files(files, cx);
            state.set_files_collapsed(unfold, false, cx);
            match (top, current) {
                (Some(top), _) => state.scroll_to_line(top, cx),
                (None, Some(path)) => state.scroll_to_file(&path, cx),
                (None, None) => keep_top(state, cx),
            }
        });
        ready.bulk_note = Some(copy::loaded_remaining(loaded, refused + failed).into());
        // The loaded lines are searchable now.
        self.run_find(false, cx);
        cx.notify();
    }

    /// Reload changes: fetch again in the background; the code in view
    /// stays until the new comparison is ready, and stays if it fails (R8).
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.body, Body::Loading) {
            return;
        }
        if let Body::Ready(ready) = &mut self.body {
            ready.thread_origin = None;
        } else if !matches!(self.body, Body::Empty(_)) {
            self.body = Body::Loading;
            self.notice = None;
            self.reloading = true;
            self._load = Some(self.spawn_open(window, cx));
            cx.notify();
            return;
        }
        let repo = self.target.repo.clone();
        let number = self.target.number;
        let provider = self.provider.clone();
        let cancel = self.loads.start();
        let budget = budget();
        self.notice = Some(Notice {
            text: copy::LOADING.into(),
            action: None,
        });
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::open(provider.as_ref(), &repo, number, None, &budget, &cancelled)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this._refresh = None;
                match opened {
                    Ok(opened) => {
                        match outcome(opened.batch.entries.len(), opened.pull.changed_files) {
                            Outcome::Ready => {
                                this.observed_at = Instant::now();
                                if opened.batch.evidence != Evidence::Unverified {
                                    this.changed = false;
                                }
                                Self::note_state(&opened.pull, cx);
                                let moved = this.review.answered_head.as_deref()
                                    != Some(opened.pull.head_oid.as_str());
                                // The rebuilt code lands at its top: keep
                                // the place chosen so far (P2).
                                let here = this.place(cx);
                                if let Some((kept, visit)) =
                                    places::after_rebuild(&this.visit, here)
                                {
                                    this.target.resume = Some(kept);
                                    this.visit = visit;
                                    this.resumed = true;
                                    this.thread_resumed = true;
                                }
                                let take_focus = this.focus_is_ours(window, cx);
                                let ready = this.ready(opened, take_focus, window, cx);
                                this.body = Body::Ready(Box::new(ready));
                                this.notice = this.stopped_notice();
                                // The rebuilt code has every file open:
                                // Viewed is settled as on an open (Q1).
                                this.reseed_viewed(cx);
                                this.apply_viewed(true, cx);
                                // Threads are placed against the head being read:
                                // a new head asks for them again.
                                if moved {
                                    this.restart_review(window, cx);
                                }
                            }
                            // GitHub now counts no files: say so, as an open would.
                            Outcome::Empty => {
                                this.observed_at = Instant::now();
                                this.changed = false;
                                Self::note_state(&opened.pull, cx);
                                this.body = Body::Empty(Box::new(opened.pull));
                                this.notice = None;
                            }
                            Outcome::NotLoaded => {
                                this.notice = Some(Notice {
                                    text: copy::COULD_NOT_LOAD.into(),
                                    action: None,
                                })
                            }
                        }
                    }
                    Err(error) => {
                        this.notice = Some(Notice {
                            text: copy::failure_for(&error, this.provider.noun()).into(),
                            action: None,
                        })
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Try again after a failed page: only the pages from the failed one,
    /// keeping every file already loaded (R22).
    fn try_again_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let Some(page) = page_to_retry(self._refresh.is_some(), ready.stopped.as_ref()) else {
            return;
        };
        // A page is admitted against what this reader has used when it
        // starts: it waits for a read of unchanged lines to be charged.
        if ready.more.loading() {
            return;
        }
        let pull = ready.pull.clone();
        let used = ready.used;
        // The text Load file already keeps counts against this page (P11).
        let kept: usize = ready.deferred.values().map(|kept| kept.text.len()).sum();
        let provider = self.provider.clone();
        let cancel = self.loads.start();
        let budget = budget();
        self.notice = Some(Notice {
            text: copy::batches_loaded(ready.entries.len(), ready.pull.changed_files).into(),
            action: None,
        });
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let more = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::more(
                        provider.as_ref(),
                        &pull,
                        page,
                        &budget,
                        used,
                        kept,
                        &cancelled,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this._refresh = None;
                this.append(more, cx);
            });
        }));
        cx.notify();
    }

    fn append(&mut self, more: Result<(load::Batch, Used), ReaderError>, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let notice = match more {
            // The batch's own charge, added to what a Load file charged
            // while it was on its way (N2).
            Ok((batch, charged)) => {
                let headers = header_only_paths(&batch.entries);
                let mut entries = (*ready.entries).clone();
                entries.extend(batch.entries);
                ready.files.extend(batch.files);
                ready.deferred.extend(batch.deferred);
                ready.words.extend(batch.words);
                ready.fills.extend(batch.runs, batch.contexts);
                Rc::make_mut(&mut ready.bound).extend(batch.bound);
                ready.more.hold(batch.patches);
                ready.used.bytes += charged.bytes;
                ready.used.lines += charged.lines;
                ready.stopped = batch.stopped;
                ready.evidence = batch.evidence;
                ready.index = Rc::new(index_of(&entries));
                ready.parents = Rc::new(parents_of(&entries));
                ready.entries = Rc::new(entries);
                let files = ready.files.clone();
                let moved = self.visit.moved;
                // After a move, the line at the top stays at the top: the
                // rebuild alone would put another file there (hub 1437).
                let top = if moved {
                    let state = ready.state.read(cx);
                    state
                        .top_visible_line(DiffSide::Modified)
                        .or_else(|| state.top_visible_line(DiffSide::Original))
                } else {
                    None
                };
                ready.state.update(cx, |state, cx| {
                    state.set_files(files, cx);
                    state.set_files_collapsed(headers, true, cx);
                    match top {
                        Some(top) => state.scroll_to_line(top, cx),
                        None if !moved => keep_top(state, cx),
                        None => {}
                    }
                });
                // Our own rebuild: the next layout sets a new rest.
                own_scroll(ready);
                self.apply_viewed(false, cx);
                None
            }
            // A newer head: keep the verified code and offer the new one.
            Err(ReaderError::Changed) => {
                self.changed = true;
                self.notice = None;
                cx.notify();
                return;
            }
            Err(error) => Some(page_failed_notice(&error)),
        };
        self.notice = notice.or_else(|| self.stopped_notice());
        // New code arrived: the matches are counted again over all of it.
        self.run_find(false, cx);
        cx.notify();
    }

    /// Mod-F: opens the find bar, or returns to it, with its text selected.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.body, Body::Ready(_)) {
            return;
        }
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(copy::FIND_IN_CHANGES));
            let events = cx.subscribe_in(&input, window, Self::on_find_event);
            self.find = Some(FindBar {
                input,
                hits: Vec::new(),
                truncated: false,
                refused: Some(find::Refused::Empty),
                current: None,
                _events: events,
            });
        }
        if let Some(bar) = &self.find {
            bar.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        cx.notify();
    }

    /// Esc in the find bar: close it and go back to the code (R51).
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus_code(window, cx);
        cx.notify();
    }

    fn on_find_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // Typing finds again and shows the first match.
            InputEvent::Change => self.run_find(true, cx),
            // Enter / Shift-Enter: next / previous, wrapping (spec §4).
            InputEvent::PressEnter { shift, .. } => self.step_match(!shift, cx),
            _ => {}
        }
    }

    /// A file loaded on request gets its changed words from a background
    /// task (hub 1203 A); they apply only if the same comparison and file
    /// are still shown.
    fn mark_loaded_words(&mut self, path: String, text: String, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let state = ready.state.downgrade();
        let key = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let marked = cx
                .background_spawn(async move { load::words_of_loaded(&text) })
                .await;
            if marked.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let Body::Ready(ready) = &mut this.body else {
                    return;
                };
                if ready.state.downgrade() != state {
                    return;
                }
                ready.words.insert(path, marked);
                cx.notify();
            });
        });
        keep_task(&mut self._word_tasks, key, task);
    }

    /// Searches the code the widget holds for the bar's query. Synchronous
    /// and bounded: the lines are what admission let in, the hits at most
    /// `MAX_FIND_HITS`, so a newer query never races an older one (R19).
    fn run_find(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        let started = Instant::now();
        let query = bar.input.read(cx).value().to_string();
        let state = ready.state.read(cx);
        let lines = find_lines(state.files());
        let previous = bar.current.and_then(|at| bar.hits.get(at).cloned());
        bar.hits.clear();
        bar.truncated = false;
        bar.current = None;
        match find::find(lines, &query, MAX_FIND_HITS) {
            Ok(found) => {
                bar.refused = None;
                bar.truncated = found.truncated;
                // Hits come in line order: one more walk gives their places.
                let mut want = found.hits.into_iter().peekable();
                let all = state.files().iter().flat_map(|file| file.source_lines());
                for (ix, (position, _)) in all.enumerate() {
                    while want.peek().is_some_and(|hit| hit.line == ix) {
                        if let Some(hit) = want.next() {
                            bar.hits.push((position.clone(), hit.span));
                        }
                    }
                    if want.peek().is_none() {
                        break;
                    }
                }
                // New code keeps the same match current when it still exists.
                bar.current = if reveal {
                    None
                } else {
                    same_match(previous.as_ref(), &bar.hits)
                };
            }
            Err(refused) => bar.refused = Some(refused),
        }
        #[cfg(feature = "perf")]
        crate::perf::mark("find", started.elapsed());
        let _ = started;
        if reveal {
            self.step_match(true, cx);
        }
        cx.notify();
    }

    /// Reveals the next or previous match, unfolding its file and context.
    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        let Some(at) = find::step(bar.hits.len(), bar.current, forward) else {
            return;
        };
        bar.current = Some(at);
        let position = bar.hits[at].0.clone();
        ready.thread_origin = None;
        ready.hold_path(position.path());
        self.visit.moved_in_code();
        ready
            .state
            .update(cx, |state, cx| state.scroll_to_line(position, cx));
        own_scroll(ready);
        self.schedule_checkpoint(cx);
        cx.notify();
    }

    /// The find bar's status: count, cap, no matches, or nothing.
    fn find_status(bar: &FindBar) -> Option<String> {
        find_status_text(bar.hits.len(), bar.truncated, bar.refused, bar.current)
    }

    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bar = self.find.as_ref()?;
        Some(find_row(
            &bar.input,
            Self::find_status(bar),
            None,
            bar.hits.is_empty(),
            cx,
            |this, action, window, cx| match action {
                FindAction::Step(forward) => this.step_match(forward, cx),
                FindAction::Close => this.close_find(window, cx),
            },
        ))
    }
}

pub(crate) enum FindAction {
    Step(bool),
    Close,
}

pub(crate) const FIND_OVERVIEW: &str = prmarmot_core::reader::overview_find::PLACEHOLDER;

/// Both pages share the field and actions. The overview adds the search
/// scope and the source of the active match to its accessible status.
pub(crate) fn find_row<V: 'static>(
    input: &Entity<InputState>,
    status: Option<String>,
    overview: Option<&str>,
    none: bool,
    cx: &Context<V>,
    act: impl Fn(&mut V, FindAction, &mut Window, &mut Context<V>) + Copy + 'static,
) -> gpui::Div {
    let theme = cx.theme();
    let field = div()
        .w(px(320.))
        .min_w(px(132.))
        .child(Input::new(input).small().when(overview.is_some(), |field| {
            field
                .role(gpui::Role::SearchInput)
                .aria_label(FIND_OVERVIEW)
        }));
    #[cfg(all(test, feature = "shots"))]
    let field = {
        let input = input.clone();
        let shown = status.clone();
        field.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let input = input.read(cx);
                    if input.focus_handle(cx).is_focused(window) {
                        SHOTS_FIND.set(Some((input.value().to_string(), shown)));
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    };
    h_flex()
        .w_full()
        .flex_shrink_0()
        .gap_2()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .child(field)
        .child(
            v_flex()
                .flex_shrink_0()
                .text_color(theme.muted_foreground)
                // Keep the scope on line two without exposing an empty status to VoiceOver.
                .when(overview.is_some() && status.is_none(), |col| {
                    col.child(div().text_sm().invisible().child(" "))
                })
                .children(status.map(|text| {
                    div()
                        .id("find-status")
                        .role(gpui::Role::Label)
                        .when_some(overview, |label, spoken| {
                            label.aria_label(spoken.to_owned())
                        })
                        .text_sm()
                        .child(text)
                }))
                .when(overview.is_some(), |col| {
                    col.child(div().text_xs().child("Description and loaded conversation"))
                }),
        )
        .child(div().flex_1())
        .child(
            Button::new("reader-find-prev")
                .small()
                .ghost()
                .label(copy::PREVIOUS_MATCH)
                .disabled(none)
                .on_click(cx.listener(move |this, _, window, cx| {
                    act(this, FindAction::Step(false), window, cx)
                })),
        )
        .child(
            Button::new("reader-find-next")
                .small()
                .ghost()
                .label(copy::NEXT_MATCH)
                .disabled(none)
                .on_click(cx.listener(move |this, _, window, cx| {
                    act(this, FindAction::Step(true), window, cx)
                })),
        )
        .child(
            Button::new("reader-find-close")
                .small()
                .ghost()
                .label("Close")
                .accessibility_label("Close Find")
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        act(this, FindAction::Close, window, cx)
                    }),
                ),
        )
}

impl ReaderView {
    /// Collapse or expand every loaded file at once (R21). Files that show
    /// only their header stay folded; nothing is fetched.
    /// Collapse or Expand all loaded files: a fold, not a move. Where
    /// reading stopped stays as it was (hub 1209 #2).
    fn fold_loaded(&mut self, collapse: bool, cx: &mut Context<Self>) {
        let before = match &self.body {
            Body::Ready(ready) => self.top_anchor(ready, cx),
            _ => return,
        };
        places::bulk_fold(&mut self.visit, before);
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        own_scroll(ready);
        let paths = loaded_paths(&ready.files, &ready.entries, &ready.index);
        ready.state.update(cx, |state, cx| {
            state.set_files_collapsed(paths, collapse, cx)
        });
        cx.notify();
    }

    fn on_filter_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.filter_text = input.read(cx).value().to_string();
                // Clearing the query brings the browsing folds back.
                if !self.searching() {
                    if let Some(folds) = &mut self.tree_folds {
                        folds.end_search();
                    }
                }
                self.rail_scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            // Enter reveals the first match and returns to the code (R12).
            InputEvent::PressEnter { .. } => {
                if let Some(&first) = self.visible_rows().first() {
                    self.go_to_file(first, window, cx);
                }
            }
            _ => {}
        }
    }

    fn focus_code(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Ready(ready) => ready.state.focus_handle(cx).focus(window, cx),
            _ => self.focus.focus(window, cx),
        }
    }

    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The filter is drawn only over Files (N5).
        self.show_list(threads::Nav::Files, window);
        self.filter.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Show Files or Threads: in the rail when it is on screen, otherwise in
    /// the picker, so the list always appears (N4).
    pub(super) fn show_list(&mut self, nav: threads::Nav, window: &Window) {
        self.nav = nav;
        if nav == threads::Nav::Threads {
            // Deliberately showing Threads is a visit (R31).
            self.visit.threads_visited = true;
        }
        let (files, ready) = match &self.body {
            Body::Ready(ready) => (ready.entries.len(), true),
            _ => (0, false),
        };
        if needs_picker(self.narrow(window), files, ready) {
            self.picker_open = true;
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if keystroke.key != "v" || modifiers.modified() || !self.tree_focus.is_focused(window) {
            self.tree_tick = None;
        }
        let in_filter = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let in_find = self
            .find
            .as_ref()
            .is_some_and(|bar| bar.input.read(cx).focus_handle(cx).is_focused(window));
        // Mod-F: Find in loaded changes, from anywhere in the reader.
        if keystroke.key == "f" && modifiers.secondary(cx) && !modifiers.shift && !modifiers.alt {
            self.open_find(window, cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.key == "escape" && !modifiers.modified() {
            // Dismiss the topmost first, one layer per press: the find bar
            // being typed in, the list, the find bar, then the reader (N9).
            match escape_layer(in_find, self.find.is_some(), in_filter, self.picker_open) {
                Layer::Find => self.close_find(window, cx),
                Layer::List => {
                    self.picker_open = false;
                    self.focus_code(window, cx);
                    cx.notify();
                }
                Layer::Reader => cx.emit(ReaderEvent::Back),
            }
            cx.stop_propagation();
            return;
        }
        if !in_filter
            && !in_find
            && jump_back_key(keystroke, cfg!(target_os = "macos"))
            && !window.has_active_dialog(cx)
        {
            self.jump_back(window, cx);
            cx.stop_propagation();
            return;
        }
        // Keys move the code only through the code's own bindings, which
        // follow_viewport sees as a new top line; arrows in the rail, Space
        // on the Viewed checkbox or a card button are not moves (Q3, 1200).
        // Shift+N / Shift+P: next or previous thread; modifiers must match
        // exactly (spec §4).
        let only_shift = modifiers.shift
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform
            && !modifiers.function;
        if !in_filter && !in_find && only_shift {
            let key = keystroke.key.to_ascii_lowercase();
            if key == "n" || key == "p" {
                self.step_thread(key == "n", window, cx);
                cx.stop_propagation();
                return;
            }
        }
        // In a text field every other key types (spec §4).
        if in_filter || in_find || modifiers.modified() {
            return;
        }
        // The Files tree's own keys while it has focus (hub 1238).
        if self.tree_focus.is_focused(window) {
            // A key in the tree is deliberate input to it.
            self.tree_owns_input = true;
            let key = match keystroke.key.as_str() {
                "up" => Some(tree::Key::Up),
                "down" => Some(tree::Key::Down),
                "home" => Some(tree::Key::Home),
                "end" => Some(tree::Key::End),
                "left" => Some(tree::Key::Left),
                "right" => Some(tree::Key::Right),
                "enter" => Some(tree::Key::Enter),
                _ => None,
            };
            if let Some(key) = key {
                self.tree_key(key, window, cx);
                cx.stop_propagation();
                return;
            }
            // `v` on the cursor: a file's tick, or a folder's remainder
            // (all of it unmarked once all is viewed).
            if keystroke.key == "v" {
                if !event.is_held {
                    self.tree_cursor_viewed(cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        let handled = match keystroke.key.as_str() {
            "[" => {
                self.step_change(false, window, cx);
                true
            }
            "]" => {
                self.step_change(true, window, cx);
                true
            }
            "," => {
                self.step_file(false, window, cx);
                true
            }
            "." => {
                self.step_file(true, window, cx);
                true
            }
            "/" => {
                self.open_filter(window, cx);
                true
            }
            "i" if self.provider.reads_descriptions() => {
                if !event.is_held {
                    cx.emit(ReaderEvent::ShowDescription);
                }
                true
            }
            // Mark the current file viewed, or unmark it.
            "v" => {
                if let Body::Ready(ready) = &self.body {
                    let in_code = ready.state.focus_handle(cx).contains_focused(window, cx);
                    if let Some(at) = viewed_key_target(in_code, ready.current) {
                        self.toggle_viewed(at, cx);
                    }
                }
                true
            }
            // Load unchanged lines of the current file.
            "e" => {
                if let Body::Ready(ready) = &self.body {
                    let in_code = ready.state.focus_handle(cx).contains_focused(window, cx);
                    if let Some(at) = viewed_key_target(in_code, ready.current) {
                        if !event.is_held {
                            self.load_more_lines(at, cx);
                        }
                    }
                }
                true
            }
            // Previous / next layer, or parent / child (spec §4, R47-R48).
            "p" | "n" if self.target.layers.is_some() => {
                self.step_layer(keystroke.key == "n", window, cx);
                true
            }
            // Measurement only: trackpad-like scrolling over the code.
            #[cfg(feature = "perf")]
            "=" => {
                crate::perf::wheel(window, 240, 12., 0.7);
                true
            }
            // Measurement only: the shortcut sheet by key, since a posted
            // click cannot open More.
            #[cfg(feature = "perf")]
            "`" => {
                cx.emit(ReaderEvent::ShowShortcuts);
                true
            }
            // Measurement only: a key for the layout switch, since a posted
            // click is not a GPUI click.
            #[cfg(feature = "perf")]
            "\\" => {
                let next = match self.mode {
                    DiffMode::Unified => DiffMode::Split,
                    _ => DiffMode::Unified,
                };
                self.set_mode(next, window, cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// Mod-F or Edit → Find inside the reader: Find in loaded changes.
    pub fn find_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(window, cx);
    }

    /// Mod-R inside the reader: Reload changes, never a board refresh.
    pub fn reload_from_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(window, cx);
    }

    fn narrow(&self, window: &Window) -> bool {
        is_narrow(f32::from(window.viewport_size().width))
    }

    fn latest_button(&self, small: bool, cx: &mut Context<Self>) -> Button {
        Button::new("reader-latest")
            .small()
            .when(small, |b| b.xsmall())
            .child(div().size(px(6.)).rounded_full().bg(cx.theme().warning))
            .child(toolbar::LATEST)
            .accessibility_label(toolbar::LATEST)
            .children(crate::app::shots_probe("reader-latest"))
            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
    }

    fn render_toolbar(
        &self,
        progress: Progress,
        fit: toolbar::Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let pull = self.pull();
        let title = pull.map_or(&self.target.title, |p| &p.title).clone();
        let state = pull.and_then(|p| p.state.label());
        let mode = self.mode;
        let recent = self.recent.clone().filter(|recent| (recent.any)(cx));
        let (reference, branches) = self.render_identity(fit, window, cx);
        let complete = progress.all_viewed()
            && progress.held_back == 0
            && matches!(&self.body, Body::Ready(ready) if every_file_listed(ready) && ready.evidence != Evidence::Unverified)
            && !self.changed;
        let back = self
            .link_back
            .as_ref()
            .map(|from| format!("Back to {from}"));
        let done_tip = match &self.link_back {
            Some(from) => format!(
                "Finish reading {}#{} and return to {from}. Keeps viewed marks.",
                self.target.repo, self.target.number
            ),
            None => copy::done_reading_description(self.provider.noun()),
        };
        let done = div().relative().flex_none().child(
            Button::new("reader-done")
                .small()
                .label(copy::DONE_READING)
                .when(complete, |button| button.primary())
                .tooltip(done_tip)
                .on_click(cx.listener(|this, _, _, cx| this.finish_review(cx))),
        );
        #[cfg(all(test, feature = "shots"))]
        let done = done.child(
            canvas(
                |bounds, _, _| SHOTS_DONE_AT.with(|at| at.set(Some(bounds))),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
        h_flex()
            .w_full()
            .gap(px(8.))
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .relative()
                    .children(crate::app::shots_probe("reader-back"))
                    .child(
                        // The way out reads as a button in every look: the kit's
                        // bordered default style with a leading chevron, never ghost
                        // text that sinks into the toolbar.
                        Button::new("reader-back")
                            .small()
                            .icon(gpui_component::IconName::ChevronLeft)
                            // 3:1 against the toolbar in every look.
                            .border_color(crate::design::way_out_border(&cx.theme().colors))
                            .label(if self.link_back.is_some() {
                                "Back"
                            } else {
                                fit.back
                            })
                            .when_some(back.clone(), |button, label| {
                                button.accessibility_label(label)
                            })
                            // Esc gets there too, after closing a menu, Find or a
                            // dialog first (Amp, hub 1169 #2).
                            .tooltip(back.unwrap_or_else(|| copy::BACK_TOOLTIP.into()))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Back))),
                    ),
            )
            .child(done)
            .child(reference)
            .children(state.map(|label| {
                div()
                    .id("reader-pull-state")
                    .flex_shrink_0()
                    .px_1p5()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.border)
                    .text_size(crate::design::type_size::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(label)
            }))
            .child(
                div()
                    .relative()
                    .min_w(px(if branches.is_some() { fit.title } else { 0. }))
                    .truncate()
                    .child(title)
                    .children(crate::app::shots_probe("reader-title")),
            )
            .children(branches)
            .child(div().flex_1())
            .when(fit.layout_menu, |bar| {
                let view = cx.entity().downgrade();
                bar.child(
                    Button::new("reader-layout")
                        .small()
                        .label(if mode == DiffMode::Unified {
                            copy::LAYOUT_UNIFIED
                        } else {
                            copy::LAYOUT_SPLIT
                        })
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            for (label, value) in [
                                (copy::LAYOUT_UNIFIED, DiffMode::Unified),
                                (copy::LAYOUT_SPLIT, DiffMode::Split),
                            ] {
                                let view = view.clone();
                                menu = menu.item(
                                    gpui_component::menu::PopupMenuItem::new(label)
                                        .checked(mode == value)
                                        .on_click(move |_, window, cx| {
                                            let _ = view.update(cx, |reader, cx| {
                                                reader.choose_mode(value, window, cx)
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
            })
            .when(!fit.layout_menu, |bar| {
                bar.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(
                            Button::new("reader-unified")
                                .small()
                                .label(copy::LAYOUT_UNIFIED)
                                .when(mode == DiffMode::Unified, |b| b.primary())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose_mode(DiffMode::Unified, window, cx)
                                })),
                        )
                        .child(
                            Button::new("reader-split")
                                .small()
                                .label(copy::LAYOUT_SPLIT)
                                .when(mode == DiffMode::Split, |b| b.primary())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose_mode(DiffMode::Split, window, cx)
                                })),
                        ),
                )
            })
            .when(fit.description, |bar| {
                let label = prmarmot_core::reader::description::DESCRIPTION;
                bar.child(
                    Button::new("reader-description")
                        .small()
                        .ghost()
                        .child(crate::app::chrome::hinted_label(label, "i", cx))
                        .accessibility_label(label)
                        .tooltip("Toggle description (i)")
                        .keep_text_selection("description-selection")
                        .children(crate::app::shots_probe("reader-description"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::ShowDescription))),
                )
            })
            .when(fit.reload && self.changed, |bar| {
                bar.child(self.latest_button(false, cx))
            })
            .when(fit.reload && !self.changed, |bar| {
                bar.child(
                    Button::new("reader-reload")
                        .small()
                        .ghost()
                        .label(copy::RELOAD_CHANGES)
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                )
            })
            .when(fit.browser, |bar| {
                bar.child(
                    Button::new("reader-browser")
                        .small()
                        .ghost()
                        .label(copy::OPEN_IN_BROWSER)
                        .on_click(cx.listener(|this, _, _, cx| {
                            crate::open::open_web_url(cx, &this.target.url);
                        })),
                )
            })
            .children(recent.clone().filter(|_| fit.recent).map(|recent| {
                Button::new("reader-recent")
                    .small()
                    .ghost()
                    .label(copy::RECENT_READS)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, window, cx| (recent.menu)(menu, window, cx))
            }))
            .child({
                let view = cx.entity().downgrade();
                let noun = self.provider.noun();
                let recent = recent.filter(|_| !fit.recent);
                Button::new("reader-more")
                    .track_focus(&self.more_focus)
                    .small()
                    .ghost()
                    .label(copy::MORE)
                    .keep_text_selection("more-selection")
                    .children(crate::app::shots_probe("reader-more"))
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, window, cx| {
                        let bounds = view.upgrade().map(|v| v.read(cx).more_bounds(cx));
                        let view = view.clone();
                        more::fill_menu(
                            menu,
                            (Some(fit), noun),
                            |item| {
                                (
                                    bounds.is_some_and(|b| more::enabled(item, b)),
                                    bounds.is_some_and(|b| more::checked(item, b)),
                                )
                            },
                            move |item, window, cx| {
                                let _ = view.update(cx, |this, cx| this.run_more(item, window, cx));
                            },
                            recent.clone().map(|recent| recent.menu),
                            window,
                            cx,
                        )
                    })
            })
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let notice = self.notice.clone().filter(|notice| !notice.in_footer())?;
        let theme = cx.theme();
        let action = notice.action.and_then(|action| {
            let label = match action {
                NoticeAction::TryAgainPage => copy::TRY_AGAIN,
                NoticeAction::LoadLatest if self.changed => return None,
                NoticeAction::LoadLatest => toolbar::LATEST,
                NoticeAction::OpenInBrowser => copy::OPEN_IN_BROWSER,
                // Said in the footer's slot, never here.
                NoticeAction::UndoMarks | NoticeAction::Note => return None,
            };
            Some(
                Button::new("reader-notice-action")
                    .small()
                    .ghost()
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| match action {
                        NoticeAction::TryAgainPage => this.try_again_page(window, cx),
                        NoticeAction::LoadLatest => this.reload(window, cx),
                        NoticeAction::OpenInBrowser => {
                            let url = format!("{}/files", this.target.url);
                            crate::open::open_web_url(cx, &url);
                        }
                        NoticeAction::UndoMarks | NoticeAction::Note => {}
                    })),
            )
        });
        Some(
            h_flex()
                .w_full()
                .gap_2()
                .px_3()
                .py_1()
                .text_sm()
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().truncate().child(notice.text))
                .children(action),
        )
    }

    fn render_status(
        &self,
        progress: Progress,
        narrow: bool,
        latest_in_footer: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let changed_text = self
            .pull()
            .filter(|_| self.changed)
            .map(|pull| copy::changed_reading(self.provider.noun().short(), &short_rev(pull)));
        let changed = changed_text.as_ref().map(|text| {
            div()
                .id("reader-changed")
                .role(gpui::Role::Status)
                .aria_value(text.clone())
                .a11y_synthetic_children(|tree| {
                    tree.parent_node().set_live(gpui::accesskit::Live::Polite)
                })
                .min_w_0()
                .truncate()
                .text_color(cx.theme().foreground)
                .child(gpui::Text::new_inaccessible(text.clone().into()))
        });
        let latest = latest_in_footer.then(|| self.latest_button(true, cx));
        let Body::Ready(ready) = &self.body else {
            return changed.map(|label| {
                h_flex()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .text_xs()
                    .child(label)
                    .children(latest)
                    .into_any_element()
            });
        };
        let theme = cx.theme().clone();
        let shown_text = more::footer_shown(progress, every_file_listed(ready));
        let lines = more::footer_lines(ready.used.lines);
        let prefix = if shown_text.is_some() || self.changed {
            "\u{b7} "
        } else {
            ""
        };
        let mut notes = Vec::new();
        // What the last Load remaining files did, where it was asked for.
        if let Some(note) = &ready.bulk_note {
            notes.push(note.to_string());
        }
        // The provider's marks could not be read: local marks only (1166).
        if self.seed_refused {
            notes.push(copy::viewed_seed_refused(self.provider.display_name()));
        }
        // The footer's own notice: a folder mark with its Undo, or what an
        // untick at the Viewed bound means. One fixed-height slot, so
        // nothing above it moves.
        let notice = self.notice.clone().filter(|notice| notice.in_footer());
        let remaining = self.remaining_button("reader-footer-load-remaining", cx);
        let remaining_label = self.remaining_label().filter(|_| !narrow);
        let bounds = self.more_bounds(cx);
        let threads = self.nav == threads::Nav::Threads;
        let step_items = more::footer_items(threads, narrow);
        let hidden = self.review.folds.mode == Comments::Hidden;
        // Measured with the footer's own font: what gives way is decided by
        // the room there is, not by a fixed window width (design).
        let fit = {
            let measure =
                |text: &str| progress::measure(window, text, 0.75, gpui::FontWeight::NORMAL);
            let button = |label: &str| measure(label) + FOOTER_BUTTON_PAD + FOOTER_GAP;
            let text_gap = FOOTER_GAP
                + if prefix.is_empty() {
                    0.
                } else {
                    measure(prefix)
                };
            let mut fixed = FOOTER_SAFETY;
            if let Some(text) = &changed_text {
                fixed += measure(text) + FOOTER_GAP;
                if latest_in_footer {
                    fixed += button(toolbar::LATEST) + 14.;
                }
            }
            if let Some(label) = &shown_text {
                fixed += measure(label) + FOOTER_GAP;
                if narrow && remaining.is_some() {
                    fixed += FOOTER_BUTTON_PAD;
                }
            }
            if let Some((label, _)) = &remaining_label {
                fixed += button(label);
            }
            if hidden {
                fixed += measure(copy::COMMENTS_HIDDEN_STATE) + FOOTER_GAP + button(copy::SHOW);
            }
            fixed += step_items
                .iter()
                .map(|item| button(item.label()))
                .sum::<f32>();
            if !notes.is_empty() {
                fixed += text_gap + measure(&notes.join(" \u{b7} "));
            }
            if let Some(notice) = &notice {
                fixed += measure(&notice.text) + measure("· ") + FOOTER_GAP;
                if notice.action == Some(NoticeAction::UndoMarks) {
                    fixed += measure("\u{b7}") + FOOTER_GAP + button(copy::UNDO);
                }
            }
            let room = f32::from(window.viewport_size().width) - FOOTER_PAD_X * 2. - fixed;
            let line_width = measure(&lines)
                + if notes.is_empty() {
                    text_gap
                } else {
                    measure(" \u{b7} ")
                };
            let jump_width = if bounds.jump_back {
                button(more::MoreItem::JumpBack.label())
            } else {
                0.
            };
            more::footer_fit(room, line_width, jump_width)
        };
        if fit.lines {
            notes.insert(0, lines);
        }
        let text = (!notes.is_empty()).then(|| format!("{prefix}{}", notes.join(" \u{b7} ")));
        // The notice's words and its Undo together, "100 files marked
        // viewed · Undo"; it holds no focus and takes none.
        let slot = notice.map(|notice| {
            let undo = notice.action == Some(NoticeAction::UndoMarks);
            h_flex()
                .id("reader-footer-notice")
                .role(gpui::Role::Status)
                .aria_label(notice.text.clone())
                .relative()
                .flex_shrink(1.)
                .min_w_0()
                .gap_1()
                .text_color(theme.foreground)
                .when(text.is_some() || !prefix.is_empty(), |slot| {
                    slot.child(gpui::Text::new_inaccessible("·".into()))
                })
                .child(div().min_w_0().truncate().child(notice.text.clone()))
                .when(undo, |slot| {
                    slot.child(div().flex_none().child("\u{b7}")).child(
                        div()
                            .flex_none()
                            .relative()
                            .child(
                                Button::new("reader-footer-undo")
                                    .xsmall()
                                    .ghost()
                                    .label(copy::UNDO)
                                    .on_click(cx.listener(|this, _, _, cx| this.undo_marks(cx))),
                            )
                            .children(crate::app::shots_probe("reader-footer-undo")),
                    )
                })
                .children(crate::app::shots_probe("reader-footer-notice"))
        });
        // Beside the shown count when wide; narrow, the count opens the
        // Files picker, which offers it at its top (Amp's review).
        let shown = shown_text.map(|label| {
            let group = div()
                .flex_none()
                .relative()
                .children(crate::app::shots_probe("reader-footer-shown"));
            if narrow && remaining.is_some() {
                group.child(
                    Button::new("reader-footer-shown")
                        .xsmall()
                        .ghost()
                        .label(label)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.picker_open = true;
                            this.nav = threads::Nav::Files;
                            this.filter.update(cx, |input, cx| input.focus(window, cx));
                            cx.notify();
                        })),
                )
            } else {
                group.child(label)
            }
        });
        let remaining = remaining.filter(|_| !narrow);
        let jump_back = ready.jump_target().filter(|_| fit.jump_back).map(|origin| {
            let name =
                copy::jump_back_name(origin.path(), places::side(origin.side()), origin.line());
            Button::new("reader-jump-back")
                .xsmall()
                .ghost()
                .label(more::MoreItem::JumpBack.label())
                .accessibility_label(name.clone())
                .tooltip(name)
                .on_click(cx.listener(|this, _, window, cx| this.jump_back(window, cx)))
        });
        // The steps for the list beside the code (1169 #6): files and
        // changes with Files, files and threads with Threads; narrow keeps
        // the second pair only. Disabled at a bound.
        let compact = self.changed && f32::from(window.viewport_size().width) < 660.;
        let steps = step_items.iter().enumerate().map(|(i, &item)| {
            Button::new(SharedString::from(format!(
                "reader-footer-{}",
                item.label()
            )))
            .xsmall()
            .ghost()
            .when(!compact, |b| b.label(item.label()))
            .when(compact, |b| {
                b.icon(if i == 0 {
                    gpui_component::IconName::ChevronLeft
                } else {
                    gpui_component::IconName::ChevronRight
                })
                .tooltip(item.label())
                .accessibility_label(item.label())
            })
            .disabled(!more::enabled(item, bounds))
            .on_click(cx.listener(move |this, _, window, cx| this.run_more(item, window, cx)))
        });
        Some(
            h_flex()
                .w_full()
                .gap_1()
                .px(px(FOOTER_PAD_X))
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_t_1()
                .border_color(theme.border)
                .children(changed)
                .children(latest)
                .children(shown)
                .children(remaining)
                .children(text.map(|text| div().flex_shrink(1.).min_w_0().truncate().child(text)))
                .children(slot)
                .child(div().flex_1())
                // Hide all leaves one control, not a gutter full of marks
                // (hub 1219 A): it returns to the mode before.
                .when(hidden, |row| {
                    row.child(div().flex_none().child(copy::COMMENTS_HIDDEN_STATE))
                        .child(
                            Button::new("reader-show-comments")
                                .xsmall()
                                .ghost()
                                .label(copy::SHOW)
                                .accessibility_label(copy::SHOW_COMMENTS)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_all_comments(window, cx)
                                })),
                        )
                })
                .children(jump_back)
                .child(
                    h_flex()
                        .relative()
                        .flex_none()
                        .gap_1()
                        .children(steps)
                        .children(crate::app::shots_probe("reader-footer-steps")),
                )
                .into_any_element(),
        )
    }

    /// The batch action's label and whether it can be pressed: its own
    /// work in flight, a page or reload it waits for, or the files that fit.
    fn remaining_label(&self) -> Option<(SharedString, bool)> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        if ready.bulk.is_some() {
            return Some((copy::LOADING_FILES.into(), false));
        }
        let n = self.remaining_fit();
        if n == 0 {
            return None;
        }
        Some(if self._refresh.is_some() {
            (copy::WAITING_FOR_FILES.into(), false)
        } else {
            (copy::load_remaining(n).into(), true)
        })
    }

    /// Load remaining files, or what it waits for; none when no kept file
    /// fits. Its tooltip says what it can take before it is used.
    fn remaining_button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<Button> {
        let (label, enabled) = self.remaining_label()?;
        Some(
            Button::new(id)
                .xsmall()
                .ghost()
                .label(label)
                .disabled(!enabled)
                .tooltip(copy::load_remaining_limit())
                .on_click(cx.listener(|this, _, _, cx| this.load_remaining(cx))),
        )
    }

    /// The file rail (wide) or the picker's list (narrow): filter field and
    /// the filtered entries, the current one marked.
    fn render_files(
        &self,
        picker: bool,
        progress: Progress,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let theme = cx.theme().clone();
        let projection = self.tree_projection();
        let rows = projection.rows.clone();
        let entries = ready.entries.clone();
        let view = cx.entity().downgrade();
        let count = rows.len();
        let counts = Rc::new(self.review.counts());
        let marks = projection.marks.clone();
        let tallies = projection.tallies.clone();
        let menu_folder = self.tree_menu.as_ref().map(|menu| menu.folder.clone());
        let hover_folder = self.tree_hover.clone();
        let filtered = self.searching() || self.unviewed_only;
        let cursor = self.tree_ring(&rows, window, cx);
        let inks = self.kind_inks(cx);
        let stroke = crate::code_colors::current_stroke(&cx.theme().colors);
        // A complete unfiltered list would only repeat the progress total.
        // Keep the scope of a partial list and the result of every filter.
        let partial = !every_file_listed(ready);
        let count_text = (filtered || partial)
            .then(|| tree::header_count(projection.matching, entries.len(), partial));
        // The file being read is one the filters leave out: say so, with
        // the way out, and keep the results still (the empty list says it
        // already when nothing is left).
        let hidden = count > 0
            && filtered
            && ready
                .current
                .is_some_and(|at| !projection.shown.get(at).copied().unwrap_or(true));
        let hidden_line = hidden.then(|| {
            h_flex()
                .id("reader-tree-hidden")
                .px_3()
                .py_1()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(copy::CURRENT_HIDDEN_BY_FILTER),
                )
                .child(
                    Button::new("reader-tree-hidden-clear")
                        .xsmall()
                        .ghost()
                        .label(copy::CLEAR_FILTERS)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.clear_tree_filters(window, cx)),
                        ),
                )
        });
        let list = if count == 0 {
            let empty = tree::empty(&self.filter_text, self.unviewed_only);
            v_flex()
                .p_3()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .children(empty.map(|empty| {
                    let action = empty.action;
                    v_flex().gap_2().child(empty.text).child(
                        Button::new("reader-tree-empty")
                            .xsmall()
                            .ghost()
                            .label(action)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if action != "Clear search" {
                                    this.unviewed_only = false;
                                }
                                if action != "Show viewed files" {
                                    this.filter
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.filter_text.clear();
                                    if let Some(folds) = &mut this.tree_folds {
                                        folds.end_search();
                                    }
                                }
                                cx.notify();
                            })),
                    )
                }))
                .into_any_element()
        } else {
            let look_view = view.clone();
            uniform_list(
                "reader-files",
                count,
                move |range: Range<usize>, _window, cx| {
                    let look = tree_rail::Context {
                        view: &look_view,
                        inks,
                        stroke,
                        cursor,
                        filtered,
                        partial,
                        menu_folder: menu_folder.as_deref(),
                        hover_folder: hover_folder.as_deref(),
                    };
                    range
                        .filter_map(|ix| {
                            Some(match rows.get(ix)? {
                                tree::Row::Folder(folder) => tree_rail::folder_row(
                                    ix,
                                    folder,
                                    tallies.get(ix).copied().flatten(),
                                    &look,
                                    cx,
                                ),
                                tree::Row::Leaf(leaf) => {
                                    let entry = entries.get(leaf.entry)?;
                                    let unresolved = counts.get(&entry.path).map(|c| c.0);
                                    tree_rail::leaf_row(
                                        ix,
                                        leaf,
                                        entry,
                                        marks[leaf.entry],
                                        unresolved,
                                        &look,
                                        cx,
                                    )
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&self.rail_scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        // One tab stop for the whole tree; its keys are the reader's
        // (`on_key_down`), so they reach it wherever the row is.
        let list = div()
            .id("reader-tree")
            .role(gpui::Role::Tree)
            .aria_label(copy::FILES)
            .track_focus(&self.tree_focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // A click in the tree is deliberate input to it, like a key; a
            // right-click opens a menu, which holds the follow on its own.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                if event.button == MouseButton::Left {
                    this.tree_owns_input = true;
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.rail_hovered = *hovered;
                if !*hovered {
                    this.tree_released(cx);
                }
            }))
            .on_action(cx.listener(
                |this, _: &gpui_component::menu::ShowContextMenu, window, cx| {
                    this.open_tree_menu_at_cursor(window, cx)
                },
            ))
            .children(self.tree_menu.as_ref().map(|menu| {
                // Opened from the keyboard: once this frame is drawn the menu
                // can take its first row as active (a down arrow's work).
                let first = menu.select_first.clone();
                let handle = menu.view.focus_handle(cx);
                let select = canvas(
                    move |_, window, cx| {
                        if first.replace(false) {
                            let handle = handle.clone();
                            window.defer(cx, move |window, cx| {
                                handle.dispatch_action(&gpui_base::actions::SelectDown, window, cx);
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0();
                gpui::deferred(
                    gpui::anchored()
                        .position(menu.at)
                        .anchor(menu.anchor)
                        .snap_to_window_with_margin(px(8.))
                        .child(menu.view.clone())
                        .child(select),
                )
                .with_priority(1)
            }))
            .children(hidden_line)
            .child(list);
        let unviewed_only = self.unviewed_only;
        let filters = h_flex()
            .px_3()
            .pb_1()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                gpui_component::checkbox::Checkbox::new("reader-unviewed-only")
                    .small()
                    .label(tree::UNVIEWED_ONLY)
                    .checked(unviewed_only)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.unviewed_only = *checked;
                        cx.notify();
                    })),
            )
            .children(count_text.map(|text| {
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .child(text)
                    .children(crate::app::shots_probe("reader-filter-count"))
            }));
        let threads_nav = self.nav == threads::Nav::Threads;
        let tab =
            |id: &'static str, label: &'static str, nav: threads::Nav, cx: &mut Context<Self>| {
                // Selected draws the state; toggled is its accessible value.
                // The unselected tab is muted: the kit's selected pill keeps
                // the same ink on a grey fill, which read weaker than the
                // unselected tab on white (6.97 vs 9.44 : 1).
                let on = self.nav == nav;
                let theme = cx.theme();
                let quiet = gpui_component::button::ButtonCustomVariant::new(cx)
                    .color(gpui::transparent_black())
                    .foreground(theme.muted_foreground)
                    .hover_foreground(theme.foreground)
                    .hover(theme.secondary_hover)
                    .active(theme.secondary_active);
                Button::new(id)
                    .xsmall()
                    .map(|button| {
                        if on {
                            button.ghost()
                        } else {
                            button.custom(quiet)
                        }
                    })
                    .selected(on)
                    .toggled(on)
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.nav = nav;
                        if nav == threads::Nav::Files {
                            this.filter.update(cx, |input, cx| input.focus(window, cx));
                        } else if this.filter.read(cx).focus_handle(cx).is_focused(window) {
                            // The filter is not drawn over Threads: focus
                            // must not stay in it (N5).
                            this.focus_code(window, cx);
                        }
                        cx.notify();
                    }))
            };
        let tabs = h_flex()
            .relative()
            .px_2()
            .pt_1()
            .gap_1()
            .children(
                (!picker)
                    .then(|| crate::app::shots_probe("reader-tabs"))
                    .flatten(),
            )
            .child(tab(
                "reader-nav-files",
                copy::FILES,
                threads::Nav::Files,
                cx,
            ))
            .child(tab(
                "reader-nav-threads",
                copy::THREADS,
                threads::Nav::Threads,
                cx,
            ))
            .children(progress::top(
                progress,
                if picker {
                    progress::Row::Picker
                } else {
                    progress::Row::Rail
                },
                window,
                cx,
            ));
        let close = picker.then(|| {
            h_flex().px_3().py_1().child(div().flex_1()).child(
                Button::new("reader-picker-close")
                    .small()
                    .ghost()
                    .label("Close")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.picker_open = false;
                        this.focus_code(window, cx);
                        cx.notify();
                    })),
            )
        });
        // Narrow, the Files picker offers Load remaining files at its top;
        // the footer's count opens it here (Amp's review).
        let remaining = picker
            .then(|| self.remaining_button("reader-picker-load-remaining", cx))
            .flatten()
            .map(|button| {
                h_flex()
                    .relative()
                    .px_2()
                    .pt_1()
                    .child(button)
                    .children(crate::app::shots_probe("reader-picker-load-remaining"))
            });
        Some(
            v_flex()
                .id(if picker {
                    "reader-picker"
                } else {
                    "reader-rail"
                })
                .h_full()
                .min_h_0()
                .bg(theme.background)
                .when(!picker, |rail| {
                    rail.w(px(RAIL_WIDTH))
                        .flex_none()
                        .border_r_1()
                        .border_color(theme.border)
                })
                .when(picker, |picker| picker.size_full())
                .children(close)
                .child(tabs)
                .when(!threads_nav, |nav| {
                    nav.children(remaining)
                        .child(
                            div()
                                .px_2()
                                .py_1p5()
                                .child(Input::new(&self.filter).small().cleanable(true)),
                        )
                        .child(filters)
                        .child(list)
                })
                .when(threads_nav, |nav| nav.child(self.render_threads(cx)))
                .into_any_element(),
        )
    }

    /// The Viewed and changed-since-viewed sets every file header reads:
    /// the reader's own, shared, never copied per render (hub 1260).
    fn viewed_for_headers(&self) -> Rc<ViewedSets> {
        Rc::new((self.viewed.clone(), self.viewed_changed.clone()))
    }

    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_viewed_shared(&self) -> bool {
        let drawn = self.viewed_for_headers();
        Rc::ptr_eq(&drawn.0, &self.viewed) && Rc::ptr_eq(&drawn.1, &self.viewed_changed)
    }

    fn render_diff(&self, ready: &Ready, cx: &mut Context<Self>) -> AnyElement {
        let split = self.mode == DiffMode::Split;
        let entries = ready.entries.clone();
        let index = ready.index.clone();
        let parents = ready.parents.clone();
        let view = cx.entity().downgrade();
        // Hub 1318: every header says where it was painted, and the current
        // file's header carries the tree's current stroke.
        let painted = self.painted.clone();
        let current = ready.current;
        let stroke = crate::code_colors::current_stroke(&cx.theme().colors);
        let url: SharedString = self.target.url.clone().into();
        // While a reload or a later page is on its way, Load file waits: that
        // batch was admitted against the usage when it started (N2).
        // Load remaining files waits the same way, and Load file waits for it.
        let paging = self._refresh.is_some() || ready.bulk.is_some();
        let kept: Rc<Vec<bool>> = Rc::new(
            entries
                .iter()
                .map(|e| ready.deferred.contains_key(&e.path))
                .collect(),
        );
        // A diff colour scheme's own fills (hub 1223), or none: the kit's
        // wash and the adaptive word fill, exactly as before.
        let theme = cx.theme();
        let code_look = crate::design::code_look(theme);
        let resolved = crate::skin::look(cx).diff_scheme(theme.mode.is_dark());
        let scheme = crate::code_colors::line_fills(resolved.as_ref(), code_look);
        let chosen_ink = resolved.as_ref().and_then(|scheme| scheme.word_ink);
        let word_look = match scheme {
            Some(drawn) => {
                let ink = |word| {
                    crate::design::opaque(crate::code_colors::word_ink(
                        code_look[1],
                        chosen_ink,
                        word,
                    ))
                };
                [
                    crate::design::opaque(drawn.added_word),
                    ink(drawn.added_word),
                    crate::design::opaque(drawn.removed_word),
                    ink(drawn.removed_word),
                ]
            }
            None => {
                let added =
                    crate::design::word_fill(theme.background, theme.foreground, theme.success);
                let removed =
                    crate::design::word_fill(theme.background, theme.foreground, theme.danger);
                [added.0, added.1, removed.0, removed.1]
            }
        };
        let decorations = scheme.map(|drawn| {
            ready.fills.decorations(
                &ready.entries,
                fill_top(ready, cx),
                crate::design::opaque(drawn.added),
                crate::design::opaque(drawn.removed),
            )
        });
        // Every match in the loaded code, the one last revealed stronger
        // and underlined (R18).
        let highlights = self.find.as_ref().map(|bar| {
            let theme = cx.theme();
            // Fills and an ink that keep the matched text at 4.5:1 on every
            // row (hub 1165 B1): syntax colour gives way inside a match.
            let inks = match scheme {
                Some(drawn) => crate::design::find_inks_on(
                    theme.background,
                    theme.foreground,
                    &[
                        code_look[0],
                        drawn.added,
                        drawn.removed,
                        drawn.added_word,
                        drawn.removed_word,
                    ],
                    theme.warning,
                ),
                None => crate::design::find_inks(
                    theme.background,
                    theme.foreground,
                    theme.success,
                    theme.danger,
                    theme.warning,
                ),
            };
            bar.hits
                .iter()
                .enumerate()
                .map(|(ix, (position, span))| {
                    let highlight = DiffSpanHighlight::new(position.clone(), span.clone());
                    if bar.current == Some(ix) {
                        highlight
                            .with_background(inks.current_fill)
                            .with_foreground(inks.current_ink)
                            .with_underline()
                    } else {
                        highlight
                            .with_background(inks.match_fill)
                            .with_foreground(inks.match_ink)
                    }
                })
                .collect::<Vec<_>>()
        });
        let counts = Rc::new(self.review.counts());
        let colouring = (self.syntax, ready.bound.clone(), ready.more.offers());
        let viewed = self.viewed_for_headers();
        let (annotations, cards) = self.annotations(cx);
        let card_view = view.clone();
        // Hidden threads (hub 1219 A): a marker where each line's hidden
        // threads are anchored, and the header's Show for each file.
        let hideables = self.hideables(cx);
        let row = |path: &str, side, line| self.drawn_row(path, side, line);
        let markers = threads::hidden_markers(&hideables, &self.review.folds, &row);
        let focus_after = self.focus_after.clone();
        let card_focus = match &focus_after {
            Some(threads::FocusAfter::Card(id)) => Some((id.clone(), self.card_focus.clone())),
            _ => None,
        };
        let shows = Rc::new(HeaderShows {
            // Only files with a thread hidden by hand ask, each once.
            by_path: hideables
                .iter()
                .filter(|t| self.review.folds.hidden_by_hand(&t.id))
                .filter_map(|t| {
                    threads::header_show(&t.path, &hideables, &self.review.folds)
                        .map(|show| (t.path.clone(), show))
                })
                .collect(),
            focus: match &focus_after {
                Some(threads::FocusAfter::Header(path)) => Some(path.clone()),
                _ => None,
            },
            handle: self.header_focus.clone(),
        });
        type MarkerNames = (Vec<String>, SharedString, SharedString);
        let marker_ids: Rc<HashMap<SharedString, MarkerNames>> = Rc::new(
            markers
                .iter()
                .map(|m| {
                    let names = (m.ids.clone(), m.name().into(), m.accessible_name().into());
                    (m.key().into(), names)
                })
                .collect(),
        );
        // Hub 1229 #1: an inert marker keeps the lane while no thread is
        // hidden, so Hide and Show never move the code. Its key is not in
        // `marker_ids`, so it draws an empty cell: no control, no name.
        let keep_lane =
            threads::lane_anchor(&hideables, &markers, &row).map(|(path, side, line)| {
                DiffGutterMarker::new(
                    ElementId::Name("marker-lane-kept".into()),
                    DiffLinePosition::new(
                        SharedString::from(path),
                        threads::diff_side_of(side),
                        line as usize,
                    ),
                )
            });
        let gutter: Vec<DiffGutterMarker> = markers
            .iter()
            .map(|m| {
                DiffGutterMarker::new(
                    ElementId::Name(m.key().into()),
                    DiffLinePosition::new(
                        SharedString::from(m.path.clone()),
                        threads::diff_side_of(m.side),
                        m.line as usize,
                    ),
                )
                .with_label(m.name())
            })
            .chain(keep_lane)
            .collect();
        let marker_focus = match &focus_after {
            Some(threads::FocusAfter::Marker(key)) => {
                Some((key.clone(), self.marker_focus.clone()))
            }
            _ => None,
        };
        let marker_view = view.clone();
        let unviewed_only = self.unviewed_only;
        let diff = Diff::new(&ready.state)
            .span_highlights(layered(
                ready
                    .words
                    .highlights(&ready.entries, ready.current, word_look),
                highlights.unwrap_or_default(),
            ))
            .when_some(decorations, |diff, decorations| {
                diff.change_background(false).decorations(decorations)
            })
            .syntax_highlight(self.syntax)
            .soft_wrap(split)
            .sticky_header(true)
            .render_header(move |file, window, cx| {
                let narrow = is_narrow(f32::from(window.viewport_size().width));
                header(
                    file,
                    &entries,
                    &index,
                    &parents,
                    &kept,
                    paging,
                    narrow,
                    &counts,
                    &viewed,
                    unviewed_only,
                    &shows,
                    &view,
                    &url,
                    (current, stroke, &painted),
                    (colouring.0, &colouring.1, &colouring.2),
                    cx,
                )
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _window, cx| {
                let card = match annotation.id() {
                    gpui::ElementId::Name(id) => cards.get(id),
                    _ => None,
                };
                let focus = card_focus
                    .as_ref()
                    .filter(|(id, _)| card.is_some_and(|card| card.id == *id))
                    .map(|(_, handle)| handle);
                match card {
                    Some(card) => threads::render_card(card, &card_view, focus, cx),
                    None => div().into_any_element(),
                }
            })
            .gutter_markers(gutter)
            .render_gutter_marker(move |marker, _window, _cx| {
                let ElementId::Name(key) = marker.id() else {
                    return div().into_any_element();
                };
                let Some((ids, name, spoken)) = marker_ids.get(key).cloned() else {
                    return div().into_any_element();
                };
                let view = marker_view.clone();
                let button = Button::new(marker.id().clone())
                    .xsmall()
                    .ghost()
                    .accessibility_label(spoken)
                    .tooltip(name)
                    .when_some(
                        marker_focus
                            .as_ref()
                            .filter(|(focused, _)| focused == key.as_ref()),
                        |button, (_, handle)| button.track_focus(handle),
                    )
                    .on_click(move |_, window, cx| {
                        let _ =
                            view.update(cx, |this, cx| this.show_hidden(&ids, false, window, cx));
                    });
                // One thread: Lucide's outline speech bubble (hub 1229 #2:
                // eye-off read as "hide this"); several: how many, alone,
                // as bubble and count do not fit the xsmall lane legibly.
                if marker_ids.get(key).is_some_and(|(ids, _, _)| ids.len() > 1) {
                    button
                        .label(marker_ids[key].0.len().to_string())
                        .into_any_element()
                } else {
                    button
                        .icon(gpui_component::Icon::empty().path(HIDDEN_THREAD_ICON))
                        .into_any_element()
                }
            })
            .size_full();
        let begin = self.painted.clone();
        let end = self.painted.clone();
        let follow = cx.entity().downgrade();
        div()
            .relative()
            .size_full()
            // Before the code: a new frame of the pane, from its top edge,
            // where the kit pins the top file's header (hub 1318).
            .child(
                canvas(
                    move |bounds, _, _| begin.borrow_mut().begin(bounds.top(), bounds.bottom()),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(diff)
            // After it: every header has said where it was painted. Look
            // again when the top shows another file or input waits on it.
            .child(
                canvas(
                    move |_, _, cx| {
                        if end.borrow().wants_look() {
                            let view = follow.clone();
                            cx.defer(move |cx| {
                                let _ = view.update(cx, |this, cx| this.follow_painted(cx));
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }
}

/// The hidden-thread marker's glyph (Lucide `message-square`, ISC).
pub(crate) const HIDDEN_THREAD_ICON: &str = "icons/message-square.svg";

/// The text Find searches (R17): every admitted file's code lines, both
/// sides, an unchanged line once; never headers, hunk lines, cards or the
/// placeholder of a file whose code is not loaded.
fn find_lines<'a>(files: impl IntoIterator<Item = &'a DiffFile>) -> impl Iterator<Item = &'a str> {
    files
        .into_iter()
        .flat_map(|file| file.source_lines().map(|(_, text)| text.as_ref()))
}

/// The files Collapse/Expand loaded acts on (R21): those whose code is in
/// the reader. A header that stands in for code it does not hold (deferred,
/// withheld, unsupported) is left as it is, and nothing is fetched.
fn loaded_paths(
    files: &[DiffFile],
    entries: &[FileEntry],
    index: &HashMap<SharedString, usize>,
) -> Vec<SharedString> {
    files
        .iter()
        .map(|file| file.path().clone())
        .filter(|path| {
            !index
                .get(path.as_str())
                .and_then(|&at| entries.get(at))
                .is_some_and(|entry| entry.note().is_some())
        })
        .collect()
}

/// The kit anchors a rebuild to a source line. At a file boundary that
/// puts the first lines under the pinned bar. Restore the actual header
/// there, or when the fold removes the code at the top. A held selection
/// near the end of the diff may be a different file entirely.
fn refold(
    ready: &mut Ready,
    paths: &[SharedString],
    collapsed: bool,
    painted: &top_file::Painted,
    cx: &mut Context<ReaderView>,
) {
    if paths.is_empty() {
        return;
    }
    let header = painted
        .top_file()
        .or(ready.current)
        .and_then(|at| ready.entries.get(at))
        .map(|entry| entry.path.as_str())
        .filter(|path| painted.at_header() || (collapsed && paths.iter().any(|p| p == *path)));
    ready.state.update(cx, |state, cx| {
        state.set_files_collapsed(paths.iter().cloned(), collapsed, cx);
        if let Some(path) = header {
            state.scroll_to_file(path, cx);
        }
    });
    own_scroll(ready);
}

/// The file the rail marks once the view settles on `top`'s file (R13):
/// `None` while a header-only stretch is at the top, for a path the list
/// does not hold, or when the mark is already there.
fn rail_follows(
    index: &HashMap<SharedString, usize>,
    top: Option<&str>,
    current: Option<usize>,
) -> Option<usize> {
    let at = *index.get(top?)?;
    (current != Some(at)).then_some(at)
}

/// The head commit's first seven characters, for "You're reading {rev}".
fn short_rev(pull: &PullIdentity) -> String {
    pull.head_oid.chars().take(7).collect()
}

/// Puts the first file's header back at the viewport top.
fn keep_top(state: &mut DiffState, cx: &mut Context<DiffState>) {
    let first = state.files().first().map(|file| file.path().clone());
    if let Some(first) = first {
        state.scroll_to_file(&first, cx);
    }
}

/// Each kept (deferred) file in diff order: its entry and what admission
/// measures of it.
fn remaining_measures(ready: &Ready) -> Vec<(usize, admission::Measure<'_>)> {
    ready
        .entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| {
            let kept = ready.deferred.get(&entry.path)?;
            Some((at, kept.measure(&entry.path)))
        })
        .collect()
}

/// Widget paths of files that show only a header: held, withheld,
/// unsupported or metadata-only.
fn header_only_paths(entries: &[FileEntry]) -> Vec<SharedString> {
    entries
        .iter()
        .filter(|entry| entry.note().is_some())
        .map(|entry| SharedString::from(entry.path.clone()))
        .collect()
}

/// Word passes kept at once; the oldest is dropped (and so stopped) past it.
const MAX_WORD_TASKS: usize = 4;

/// Keep `task` for `path`: one per path, at most [`MAX_WORD_TASKS`], FIFO.
/// A file parsed off the main thread in place of the one shown: its
/// stream file, changed words, line runs and colouring bound.
fn install_prepared(ready: &mut Ready, path: &str, file: DiffFile, prepared: &mut load::Prepared) {
    if let Some(slot) = ready.files.iter_mut().find(|f| f.path().as_str() == path) {
        *slot = file;
    }
    ready.words.insert(
        path.to_owned(),
        prepared.words.remove(path).unwrap_or_default(),
    );
    ready.fills.extend(
        std::mem::take(&mut prepared.runs),
        std::mem::take(&mut prepared.contexts),
    );
    let bound = Rc::make_mut(&mut ready.bound);
    match prepared.bound.remove(path) {
        Some(language) => {
            bound.insert(path.to_owned(), language);
        }
        None => {
            bound.remove(path);
        }
    }
}

fn keep_task<T>(tasks: &mut VecDeque<(String, T)>, path: String, task: T) {
    tasks.retain(|(kept, _)| *kept != path);
    while tasks.len() >= MAX_WORD_TASKS {
        tasks.pop_front();
    }
    tasks.push_back((path, task));
}

/// A file header's title (hub 1198 #4, 1318 c): the file's name, the
/// distinguishing parent when its name is listed more than once, and the
/// full path the title's hover and accessible name give.
fn header_title(path: &str, parent: &str) -> (String, String, SharedString) {
    (
        files::short_name(path).to_owned(),
        parent.to_owned(),
        path.to_owned().into(),
    )
}

fn parents_of(entries: &[FileEntry]) -> Vec<String> {
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    files::distinguishing_parents(&paths)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Where the top of the view is, for the line fills' window: the file at
/// the top and its top line on each side (a side the view shows none of
/// takes the other's number, near enough for a window with margins).
fn fill_top(ready: &Ready, cx: &App) -> Option<line_fills::Top> {
    let state = ready.state.read(cx);
    let new = state.top_visible_line(DiffSide::Modified);
    let old = state.top_visible_line(DiffSide::Original);
    let at = new.as_ref().or(old.as_ref())?;
    let file = *ready.index.get(at.path())?;
    let line = |top: &Option<DiffLinePosition>| {
        top.as_ref()
            .filter(|top| top.path() == at.path())
            .map(|top| top.line() as u32)
    };
    let (new, old) = (line(&new), line(&old));
    Some(line_fills::Top {
        file,
        old: old.or(new).unwrap_or(0),
        new: new.or(old).unwrap_or(0),
    })
}

/// Where a change step is read: the file's place in the stream, then its
/// top line.
type StepPlace = (Option<usize>, usize);

/// What a change step says (R16): a step forward that went up wrapped to
/// the first change; a step back that went down wrapped to the last; a
/// step that did not move had no other change to go to. A step in its own
/// direction says nothing.
fn change_step_notice(
    forward: bool,
    before: Option<StepPlace>,
    after: Option<StepPlace>,
) -> Option<&'static str> {
    let (before, after) = (before?, after?);
    if after == before {
        Some(copy::NO_OTHER_CHANGE)
    } else if forward && after < before {
        Some(copy::FIRST_CHANGE)
    } else if !forward && after > before {
        Some(copy::LAST_CHANGE)
    } else {
        None
    }
}

/// Whether a frame draws the Files list (in the rail or the picker), the
/// same choice `render` makes: a rail beside a wide multi-file view, else
/// the open picker, and Files, not Threads, in it.
fn files_list_drawn(
    ready: bool,
    narrow: bool,
    many: bool,
    picker_open: bool,
    nav: threads::Nav,
) -> bool {
    let shown = if !narrow && many { true } else { picker_open };
    ready && shown && nav == threads::Nav::Files
}

/// What a file header reads of the Viewed marks: the viewed files, then
/// the ones whose saved mark was lost.
type ViewedSets = (Rc<HashSet<String>>, Rc<HashSet<String>>);

fn index_of(entries: &[FileEntry]) -> HashMap<SharedString, usize> {
    entries
        .iter()
        .enumerate()
        .map(|(ix, entry)| (SharedString::from(entry.path.clone()), ix))
        .collect()
}

/// Each file's Show for its hidden threads, and the header that takes
/// focus after a file-level card is hidden (hub 1219 A).
struct HeaderShows {
    by_path: HashMap<String, threads::HeaderShow>,
    focus: Option<String>,
    handle: FocusHandle,
}

/// A file header: full path, former path, kind and counts, and when the
/// code is not shown, why, with Load file only where it can succeed and the
/// browser for the rest (R11, R20, R23).
#[allow(clippy::too_many_arguments)]
fn header(
    file: &DiffFile,
    entries: &[FileEntry],
    index: &HashMap<SharedString, usize>,
    parents: &[String],
    kept: &[bool],
    paging: bool,
    narrow: bool,
    counts: &HashMap<String, (usize, bool)>,
    viewed: &ViewedSets,
    unviewed_only: bool,
    shows: &HeaderShows,
    view: &WeakEntity<ReaderView>,
    url: &SharedString,
    (current, stroke, painted): (Option<usize>, u32, &Rc<RefCell<top_file::Painted>>),
    (colour, bound, more): (
        bool,
        &HashMap<String, SharedString>,
        &HashMap<String, more_lines::Offer>,
    ),
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let Some(&at) = index.get(file.path()) else {
        return div().child(file.path().clone()).into_any_element();
    };
    let entry = &entries[at];
    let note = entry.note();
    let former = files::former_path_text(entry).filter(|_| !entry.metadata_only);
    let load = (entry.loadable() && kept.get(at).copied().unwrap_or(false)).then(|| {
        let view = view.clone();
        Button::new(("reader-load-file", at))
            .xsmall()
            .label(copy::LOAD_FILE)
            .disabled(paging)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.load_file(at, window, cx));
            })
    });
    let browser = (entry.state != FileState::Shown).then(|| {
        let link = anchor::file_url(url, &entry.path);
        Button::new(("reader-open-file", at))
            .xsmall()
            .ghost()
            .label("Open file in browser")
            .on_click(move |_, _, cx| {
                crate::open::open_web_url(cx, &link);
            })
    });
    let quiet = |text: String| {
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(text)
    };
    // Load unchanged lines (Oliver, 2026-12-23): a quiet action of a shown
    // file, beside where Load file sits for a kept one; its outcome is said
    // under the header like the file's other notes.
    let offer = more
        .get(&entry.path)
        .filter(|_| entry.state == FileState::Shown);
    let more_button = offer.and_then(|offer| {
        let label = match offer {
            more_lines::Offer::Load => copy::LOAD_UNCHANGED_LINES,
            more_lines::Offer::Loading => copy::LOADING_UNCHANGED_LINES,
            more_lines::Offer::Failed(_) => copy::TRY_AGAIN,
            _ => return None,
        };
        let view = view.clone();
        Some(
            Button::new(("reader-more-lines", at))
                .xsmall()
                .ghost()
                .label(label)
                .disabled(paging || *offer == more_lines::Offer::Loading)
                .tooltip(copy::LOAD_UNCHANGED_LINES_HINT)
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.load_more_lines(at, cx));
                }),
        )
    });
    let more_note = offer.and_then(|offer| match offer {
        more_lines::Offer::Failed(text) | more_lines::Offer::Refused(text) => {
            Some(quiet(text.to_string()))
        }
        more_lines::Offer::Plain => Some(quiet(copy::SYNTAX_OVER_BOUND.to_owned())),
        _ => None,
    });
    let is_viewed = viewed.0.contains(&entry.path);
    let changed = (!is_viewed && viewed.1.contains(&entry.path))
        .then(|| quiet(copy::VIEWED_CHANGED.to_owned()));
    let viewed_box = {
        let view = view.clone();
        gpui_component::checkbox::Checkbox::new(("reader-viewed", at))
            .label(copy::VIEWED)
            .checked(is_viewed)
            .small()
            .when(!unviewed_only, |check| {
                check.tooltip(
                    "Press . for the next file. Turn on Unviewed only to skip viewed files.",
                )
            })
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.toggle_viewed(at, cx));
            })
    };
    #[cfg(all(test, feature = "shots"))]
    let viewed_box = div().relative().child(viewed_box).when(at == 0, |wrapper| {
        wrapper.children(crate::app::shots_probe("first-viewed"))
    });
    let painted = painted.clone();
    v_flex()
        .w_full()
        .min_w_0()
        .relative()
        // Hub 1318: where this header was painted and what of it its clip
        // shows; the pinned copy and the row both draw it.
        .child(
            canvas(
                move |bounds, window, _| {
                    let clip = window.content_mask().bounds;
                    painted.borrow_mut().record(top_file::PaintedHeader {
                        file: at,
                        bounds,
                        visible: bounds.intersect(&clip),
                        clip_bottom: clip.bottom(),
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        // The current file's header carries the tree row's stroke, just
        // before its name; no layout moves (Amp's ruling b, d).
        .when(current == Some(at), |header| {
            header.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-6.))
                    .w(px(2.))
                    .bg(gpui::rgb(stroke)),
            )
        })
        .child(
            h_flex()
                .w_full()
                .gap_2()
                // Hub 1198 #4: the short header by default. The name and its
                // distinguishing parent stay together and shrink last (the
                // full path on hover and as the accessible name); a rule
                // sets the status apart, and narrow drops the kind, which the
                // counts already say.
                .child({
                    let (name, parent, mut full) =
                        header_title(&entry.path, parents.get(at).map_or("", String::as_str));
                    // Code shown: what it is drawn as, after the path.
                    if note.is_none() {
                        full = syntax::description(file, colour, bound);
                    }
                    h_flex()
                        .id(("reader-header-path", at))
                        .min_w_0()
                        .gap_2()
                        .aria_label(full.clone())
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                        })
                        // The parent gives way first: the name keeps its
                        // width and truncates only at the row's (nit).
                        .child(
                            div()
                                .flex_shrink_0()
                                .max_w_full()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .child(name),
                        )
                        .when(!parent.is_empty(), |row| {
                            row.child(quiet(parent).min_w_0().truncate())
                        })
                })
                .child(
                    div()
                        .flex_none()
                        .mx_1()
                        .w(px(1.))
                        .h(px(12.))
                        .bg(theme.border),
                )
                .when(!narrow, |row| {
                    row.child(quiet(files::kind_label(entry.kind).to_owned()).flex_none())
                })
                .child(quiet(files::counts_text(entry.additions, entry.deletions)).flex_none())
                // Known unresolved threads; nothing while unknown (R29).
                .children(
                    counts
                        .get(&entry.path)
                        .map(|&(n, exact)| quiet(review::unresolved_label(n, exact)).flex_none()),
                )
                // Beside it, only while threads of this file are hidden by
                // hand (hub 1219 A): the route when their line is off
                // screen.
                .children(shows.by_path.get(&entry.path).map(|show| {
                    let view = view.clone();
                    let ids = show.ids.clone();
                    Button::new(("reader-show-hidden", at))
                        .xsmall()
                        .ghost()
                        .label(show.label.clone())
                        .when(
                            shows.focus.as_deref() == Some(entry.path.as_str()),
                            |button| button.track_focus(&shows.handle),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = view
                                .update(cx, |this, cx| this.show_hidden(&ids, true, window, cx));
                        })
                }))
                .child(div().flex_1())
                // Load file and the browser link first; Viewed trails
                // (1169 #5).
                .children(load)
                .children(more_button)
                .children(browser)
                .child(viewed_box),
        )
        .children(former.map(quiet))
        .children(changed)
        .children(note.map(quiet))
        .children(more_note)
        .into_any_element()
}

impl Render for ReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle_tree(false);
        let theme = cx.theme().clone();
        let narrow = self.narrow(window);
        let many = matches!(&self.body, Body::Ready(ready) if ready.entries.len() > 1);
        // A list not drawn hears no pointer leave it: passive follow would
        // stay off until the next hover (review 0c5ed7a L1).
        let ready = matches!(&self.body, Body::Ready(_));
        if !files_list_drawn(ready, narrow, many, self.picker_open, self.nav) {
            self.rail_hovered = false;
        }
        let body = match &self.body {
            Body::Loading => centered(copy::LOADING.into(), &theme).into_any_element(),
            Body::Failed(text, sign_in) => self.render_failed(text, *sign_in, cx),
            Body::Empty(pull) => centered(
                prmarmot_core::reader::comparison::empty_sentence_for(pull, self.provider.noun())
                    .into(),
                &theme,
            )
            .into_any_element(),
            Body::Ready(ready) => self.render_diff(ready, cx),
        };
        // Both counts cover the whole comparison, regardless of tree filters.
        let progress = match &self.body {
            Body::Ready(ready) => Progress::of(
                &ready.entries,
                ready.pull.changed_files,
                ready.paged,
                &self.viewed,
                &self.viewed_changed,
            ),
            _ => Progress::default(),
        };
        // One-file comparisons need no permanent rail (R14).
        let rail = if !narrow && many {
            self.render_files(false, progress, window, cx)
        } else {
            None
        };
        let picker = if (narrow || !many) && self.picker_open {
            self.render_files(true, progress, window, cx)
        } else {
            None
        };
        // While the picker is open its own heading says "Files"; the
        // button that opened it would say it twice.
        let rail_shown = rail.is_some();
        let files_button = (narrow && many && !self.picker_open).then(|| {
            Button::new("reader-files")
                .small()
                .ghost()
                .label(copy::FILES)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.picker_open = true;
                    this.nav = threads::Nav::Files;
                    this.filter.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }))
        });
        // Threads stays reachable at every width, rail or not (R14).
        let threads_button =
            (!rail_shown && !self.picker_open && matches!(self.body, Body::Ready(_))).then(|| {
                Button::new("reader-threads")
                    .small()
                    .ghost()
                    .label(copy::THREADS)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picker_open = true;
                        this.nav = threads::Nav::Threads;
                        cx.notify();
                    }))
            });
        let buttons = (files_button.is_some() || threads_button.is_some()).then(|| {
            h_flex()
                .pl_3()
                .pr_2()
                .py_0p5()
                .gap_1()
                .children(files_button)
                .children(threads_button)
                .children(progress::top(
                    progress,
                    progress::Row::Launcher { files: many },
                    window,
                    cx,
                ))
        });
        let notice = self.render_notice(cx);
        let fit = toolbar::Fit::measure(self, window, cx);
        let status = self.render_status(progress, narrow, fit.latest_in_footer, window, cx);
        v_flex()
            .id("reader")
            .key_context("Reader")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(self.tree_tick.is_some(), |reader| {
                reader.capture_any_mouse_down(cx.listener(|this, _, _, _| this.tree_tick = None))
            })
            .child(self.render_toolbar(progress, fit, window, cx))
            .children(self.render_layers(narrow, cx))
            .children(self.render_find(cx))
            .children(buttons)
            .children(notice)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .children(rail)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // A scrollbar drag moves the list without the
                            // diff state knowing: look when it ends (P3).
                            // A press alone is not a move. The kit's
                            // scrollbar stops a press on it from bubbling,
                            // so the press is seen on the way down
                            // (review 8, finding 1).
                            .capture_any_mouse_down(cx.listener(
                                |this, event: &MouseDownEvent, _, cx| {
                                    if event.button == MouseButton::Left {
                                        this.reader_input();
                                        this.code_took_input(cx);
                                        this.press_began(cx);
                                    }
                                },
                            ))
                            .capture_any_mouse_up(cx.listener(
                                |this, event: &MouseUpEvent, _, cx| {
                                    if event.button == MouseButton::Left {
                                        this.press_ended(cx);
                                    }
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.follow_viewport(cx)),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.press_ended(cx);
                                    this.follow_viewport(cx);
                                }),
                            )
                            .relative()
                            .child(body)
                            .children(crate::app::shots_probe("reader-code")),
                    )
                    .children(
                        picker.map(|picker| {
                            div().absolute().top_0().left_0().size_full().child(picker)
                        }),
                    ),
            )
            .children(status)
    }
}

impl ReaderView {
    /// A failed open says why and offers the way on (spec §5 rows C, D):
    /// Check sign-in for a denial or a not-found, Try again otherwise, and
    /// Open in browser either way.
    fn render_failed(&self, text: &str, sign_in: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let first = if sign_in {
            Button::new("reader-failed-sign-in")
                .small()
                .label(copy::CHECK_SIGN_IN)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::CheckSignIn)))
        } else {
            Button::new("reader-failed-retry")
                .small()
                .label(copy::TRY_AGAIN)
                .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
        };
        let url = self.target.url.clone();
        // A layer switch that failed: Retry, Return to the layer it came
        // from, or the board (R49).
        let came_from = self.target.came_from;
        let noun = self.provider.noun();
        let switched = came_from
            .map(|_| prmarmot_core::reader::layers::could_not_open_for(noun, self.target.number));
        let return_button = came_from.map(|number| {
            Button::new("reader-failed-return")
                .small()
                .ghost()
                .label(prmarmot_core::reader::layers::return_to_for(noun, number))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ReaderEvent::OpenLayer(number))))
        });
        let board_button = came_from.map(|_| {
            Button::new("reader-failed-board")
                .small()
                .icon(gpui_component::IconName::ChevronLeft)
                // 3:1 against the toolbar in every look.
                .border_color(crate::design::way_out_border(&cx.theme().colors))
                .label("Back to board")
                .tooltip(copy::BACK_TOOLTIP)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Back)))
        });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p(px(24.))
            .text_color(theme.muted_foreground)
            .children(switched)
            .child(text.to_owned())
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .child(first)
                    .children(return_button)
                    .children(board_button)
                    .child(
                        Button::new("reader-failed-browser")
                            .small()
                            .ghost()
                            .label(copy::OPEN_IN_BROWSER)
                            .on_click(move |_, _, cx| {
                                crate::open::open_web_url(cx, &url);
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// One of the code's own key actions (its scrolling keys among them).
fn code_key_action(name: &str) -> bool {
    name.starts_with("diff::")
}

/// The file `v` marks: the current file, and only with focus in the code
/// (Q6). The rail, the Threads list and the find field leave it alone.
fn viewed_key_target(in_code: bool, current: Option<usize>) -> Option<usize> {
    current.filter(|_| in_code)
}

/// A folder's open Viewed menu.
struct TreeMenu {
    /// The real folder it acts on.
    folder: String,
    /// Its rows: words, and whether each marks viewed (read by the
    /// scenes).
    #[cfg_attr(not(all(test, feature = "shots")), allow(dead_code))]
    items: Vec<(String, bool)>,
    /// Where it opened, in window points, and which of its corners is there.
    at: gpui::Point<gpui::Pixels>,
    anchor: gpui::Anchor,
    view: Entity<gpui_component::menu::PopupMenu>,
    /// Opened from the keyboard: its first row becomes the active one once
    /// it is drawn, so focus shows on a row of the menu (design), not on
    /// the folder that opened it. Cleared when done.
    select_first: Rc<Cell<bool>>,
    _dismiss: Subscription,
}

/// Our own scroll or rebuild of the code: where it settles is the new rest.
fn own_scroll(ready: &mut Ready) {
    ready.motion.own_scroll();
    // What moves now is ours: a pending wheel or press cannot release a
    // held file on its strength (hub 1318).
    if let Some(hold) = ready.hold.as_mut() {
        hold.input = None;
        hold.press = None;
    }
}

fn jump_back_key(key: &gpui::Keystroke, mac: bool) -> bool {
    if mac {
        key.key == "[" && key.modifiers == gpui::Modifiers::command()
    } else {
        key.key == "left" && key.modifiers == gpui::Modifiers::alt()
    }
}

impl Ready {
    fn current_path(&self) -> Option<&str> {
        self.current
            .and_then(|at| self.entries.get(at))
            .map(|e| e.path.as_str())
    }

    fn top_line(&self, cx: &App) -> Option<DiffLinePosition> {
        let state = self.state.read(cx);
        state
            .top_visible_line(DiffSide::Modified)
            .or_else(|| state.top_visible_line(DiffSide::Original))
    }

    /// A screen of deletions can put the kit's new-side position many
    /// lines (or a file) above the viewport. Skip earlier files but allow
    /// code below a folded header at the top.
    fn jump_line(&self, top: Option<usize>, cx: &App) -> Option<DiffLinePosition> {
        let top = top?;
        let state = self.state.read(cx);
        let on_side = |side| {
            state
                .top_visible_line(side)
                .filter(|p| self.index.get(p.path()).is_some_and(|&file| file >= top))
        };
        let old = on_side(DiffSide::Original);
        let new = on_side(DiffSide::Modified);
        if let (Some(o), Some(n)) = (&old, &new) {
            if self.index[o.path()] < self.index[n.path()]
                || (o.path() == n.path() && self.fills.removal_continues(o.path(), o.line() as u32))
            {
                return old;
            }
        }
        new.or(old)
    }

    fn jump_target(&self) -> Option<&DiffLinePosition> {
        match &self.thread_origin {
            Some(ThreadJump::Away(origin)) => Some(origin),
            _ => None,
        }
    }

    /// An explicit move to `at` (hub 1318, Amp's ruling b): the current file
    /// for the tree, `v` and the file keys until the reader scrolls, even
    /// where the code cannot bring it to the top.
    fn hold(&mut self, at: usize) {
        self.current = Some(at);
        self.hold = Some(top_file::Hold {
            file: at,
            input: None,
            press: None,
        });
    }

    /// [`Ready::hold`] by path, for a move to a line.
    pub(super) fn hold_path(&mut self, path: &str) {
        if let Some(&at) = self.index.get(path) {
            self.hold(at);
        }
    }
}

/// The failed page Try again fetches: none while a reload or another Try
/// again is in flight, which it would otherwise cancel (review nit).
fn page_to_retry(refresh_in_flight: bool, stopped: Option<&Stopped>) -> Option<usize> {
    match stopped {
        Some(Stopped::PageFailed { page, .. }) if !refresh_in_flight => Some(*page),
        _ => None,
    }
}

/// A later manifest page that failed: Try again, unless it was refused for
/// size, which only the browser can show (§7, N10).
/// What paging that stopped says, and the one action it offers (R22).
/// GitHub's own file limit offers the browser, never Load more: there is
/// no later page to ask for.
fn paging_notice(stopped: Option<&Stopped>, evidence: Evidence, listed: usize) -> Option<Notice> {
    match stopped {
        Some(Stopped::PageFailed { error, .. }) => Some(page_failed_notice(error)),
        Some(Stopped::SourceCap) => Some(Notice {
            text: copy::source_cap(listed).into(),
            action: Some(NoticeAction::OpenInBrowser),
        }),
        // Paged by number and the head couldn't be re-read afterwards:
        // the files may span two revisions, so say so (R22).
        None if evidence == Evidence::Unverified => Some(Notice {
            text: copy::UNVERIFIED_REVISION.into(),
            action: Some(NoticeAction::LoadLatest),
        }),
        None => None,
    }
}

fn page_failed_notice(error: &ReaderError) -> Notice {
    if copy::retry_helps(error) {
        Notice {
            text: copy::NEXT_PAGE_FAILED.into(),
            action: Some(NoticeAction::TryAgainPage),
        }
    } else {
        Notice {
            text: copy::TOO_LARGE_REST.into(),
            action: Some(NoticeAction::OpenInBrowser),
        }
    }
}

/// Whether the threads GitHub answered name another head than the code in
/// view (R8, N18): their places can't be verified until the code is reloaded.
fn threads_name_another_head(
    status: &threads::Status,
    answered: Option<&str>,
    reading: &str,
) -> bool {
    *status == threads::Status::Loaded && answered != Some(reading)
}

/// Where the previous current match is among the hits counted again: the
/// same match by its place, or none (N12).
fn same_match<T: PartialEq>(previous: Option<&T>, hits: &[T]) -> Option<usize> {
    previous.and_then(|p| hits.iter().position(|hit| hit == p))
}

/// What one Escape closes (R51: one layer per press, the last to Board).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Find,
    List,
    Reader,
}

fn escape_layer(in_find: bool, find_open: bool, in_filter: bool, picker_open: bool) -> Layer {
    if in_find {
        Layer::Find
    } else if in_filter || picker_open {
        Layer::List
    } else if find_open {
        Layer::Find
    } else {
        Layer::Reader
    }
}

/// Whether Files or Threads can only be shown in the picker: no rail is on
/// screen in a narrow window, for one file, or before the code is in (R14).
fn needs_picker(narrow: bool, files: usize, ready: bool) -> bool {
    narrow || files <= 1 || !ready
}

/// What an answer from GitHub becomes, on open and on reload alike (R23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ready,
    /// GitHub also counts no files: an empty comparison.
    Empty,
    /// Files are counted but none came: never "no changes".
    NotLoaded,
}

fn outcome(entries: usize, changed_files: usize) -> Outcome {
    match (entries, changed_files) {
        (0, 0) => Outcome::Empty,
        (0, _) => Outcome::NotLoaded,
        _ => Outcome::Ready,
    }
}

/// Whether threads must be asked for again for `head` (R8, N14): answered
/// for another head, or failed; a first page still on its way is left to
/// arrive and be placed against the head it names.
fn review_stale(status: &threads::Status, answered: Option<&str>, head: &str) -> bool {
    match status {
        threads::Status::Loading => false,
        threads::Status::Failed { .. } => true,
        threads::Status::Loaded => answered != Some(head),
    }
}

fn centered(text: SharedString, theme: &gpui_component::theme::Theme) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .text_color(theme.muted_foreground)
        .child(text)
}

/// Which loaded files are folded, as one number: it changes when any fold
/// does (S1). O(files) bool reads per viewport look.
fn fold_fingerprint(files: &[DiffFile], state: &DiffState) -> u64 {
    files.iter().enumerate().fold(0u64, |hash, (ix, file)| {
        if state.is_file_collapsed(file.path()) {
            hash.wrapping_mul(0x100_0000_01b3)
                .wrapping_add(ix as u64 + 1)
        } else {
            hash
        }
    })
}

/// The kit's own changed-word emphasis stays off, colouring on or off (hub
/// 1203 A): it paints its status colour at a fixed 0.3 under syntax inks
/// that fall below 4.5:1 there, and the application cannot set its ink.
/// Changed words come from `prmarmot_core::reader::words` instead, drawn
/// as span highlights (`word_highlights`).
pub(crate) const KIT_INLINE_UNIT: Option<DiffInlineUnit> = None;

/// The order spans reach the kit, which lets a later span win on the
/// characters two share (row < word < Find < current Find; a live
/// selection is drawn over all of them by the kit).
fn layered<T>(words: Vec<T>, find: Vec<T>) -> Vec<T> {
    let mut all = words;
    all.extend(find);
    all
}

/// Colouring off: a highlighter that finds nothing, so the kit prepares
/// no syntax and parses nothing for it.
fn no_syntax(_: &str, _: &str) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    Vec::new()
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// A scene's own ceilings in place of the reader's (hub 1411, Task 3);
    /// per thread, so no other test sees them.
    pub(crate) static SHOTS_BUDGET: std::cell::Cell<Option<Budget>> =
        const { std::cell::Cell::new(None) };
}

/// The ceilings this run applies. A measurement build may switch automatic
/// admission off with `PRMARMOT_READER_ADMISSION=hard`.
fn budget() -> Budget {
    #[cfg(all(test, feature = "shots"))]
    if let Some(budget) = SHOTS_BUDGET.with(std::cell::Cell::get) {
        return budget;
    }
    #[cfg(feature = "perf")]
    if std::env::var("PRMARMOT_READER_ADMISSION").as_deref() == Ok("hard") {
        return Budget::DEFAULT.hard_only();
    }
    // Measurement only: sweep the automatic total to see how the reading
    // peak scales with what is admitted.
    #[cfg(feature = "perf")]
    if let Some(lines) = std::env::var("PRMARMOT_READER_AUTO_LINES")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Budget {
            auto_total_lines: lines,
            ..Budget::DEFAULT
        };
    }
    Budget::DEFAULT
}

/// The find bar's status: count, cap, no matches, or nothing. Until a step
/// chooses a match it gives the count alone, not "Match 0 of n".
fn find_status_text(
    count: usize,
    truncated: bool,
    refused: Option<find::Refused>,
    current: Option<usize>,
) -> Option<String> {
    match refused {
        Some(find::Refused::Empty) => return None,
        Some(find::Refused::TooLong) => return Some(copy::QUERY_TOO_LONG.into()),
        None => {}
    }
    if count == 0 {
        return Some(copy::NO_MATCHES.into());
    }
    let mut text = match current {
        Some(at) => copy::match_of(at + 1, count),
        // "First 1000 matches in loaded changes shown" already gives the count.
        None if truncated => return Some(copy::first_matches_shown(count)),
        None => copy::match_count(count),
    };
    if truncated {
        text.push_str(" \u{b7} ");
        text.push_str(&copy::first_matches_shown(count));
    }
    Some(text)
}

#[cfg(test)]
mod find_status_tests {
    use super::*;

    /// The desktop's words against core's copy for the iPad, over every
    /// combination that matters.
    #[test]
    fn core_says_the_same() {
        let refusals = [
            None,
            Some(find::Refused::Empty),
            Some(find::Refused::TooLong),
        ];
        for count in [0usize, 1, 2, 9, 999, 1000] {
            for truncated in [false, true] {
                for refused in refusals {
                    for current in [None, Some(0), Some(count.saturating_sub(1))] {
                        assert_eq!(
                            find_status_text(count, truncated, refused, current),
                            find::status_text(count, truncated, refused, current),
                            "{count} {truncated} {refused:?} {current:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_count_stands_alone_until_a_step_chooses_a_match() {
        assert_eq!(
            find_status_text(9, false, None, None).as_deref(),
            Some("9 matches")
        );
        assert_eq!(
            find_status_text(1, false, None, None).as_deref(),
            Some("1 match")
        );
        assert_eq!(
            find_status_text(9, false, None, Some(1)).as_deref(),
            Some("Match 2 of 9")
        );
    }

    #[test]
    fn a_capped_search_says_so_before_and_after_a_step() {
        assert_eq!(
            find_status_text(1000, true, None, None).as_deref(),
            Some("First 1000 matches in loaded changes shown")
        );
        assert_eq!(
            find_status_text(1000, true, None, Some(0)).as_deref(),
            Some("Match 1 of 1000 \u{b7} First 1000 matches in loaded changes shown")
        );
    }

    #[test]
    fn refusals_and_no_matches_keep_their_sentences() {
        assert_eq!(
            find_status_text(0, false, Some(find::Refused::Empty), None),
            None
        );
        assert_eq!(
            find_status_text(0, false, None, None).as_deref(),
            Some(copy::NO_MATCHES)
        );
    }
}

/// Whether the reader lists every file the pull request counts: no page
/// stopped short and as many files as the forge counts. Marks for files not
/// listed are forgotten, and a resumed place judged, only then (S9: one
/// test where there were two, and the looser one could forget the marks
/// of files a capped listing never reached).
fn every_file_listed(ready: &Ready) -> bool {
    listing_complete(
        ready.stopped.as_ref(),
        ready.entries.len(),
        ready.pull.changed_files,
    )
}

fn listing_complete(stopped: Option<&Stopped>, listed: usize, counted: usize) -> bool {
    stopped.is_none() && listed >= counted
}

#[cfg(test)]
mod reload_tests {
    use super::*;

    /// S9 (review 11fc2f9): a listing is complete only with no page
    /// stopped and every counted file listed; a listing that ends short of
    /// the count without a stop (a forge's own file cap) is not.
    #[test]
    fn a_listing_short_of_the_count_is_not_complete() {
        assert!(listing_complete(None, 3, 3));
        assert!(!listing_complete(None, 2, 3));
        assert!(!listing_complete(Some(&Stopped::SourceCap), 3, 3));
    }

    /// Review nit (11fc2f9): word passes over loaded files are kept, one
    /// per file and a handful at most, oldest out first, instead of
    /// detached; dropping one stops it.
    #[test]
    fn word_passes_are_kept_one_per_file_and_bounded() {
        let mut tasks = VecDeque::new();
        keep_task(&mut tasks, "a".into(), 1);
        keep_task(&mut tasks, "a".into(), 2);
        assert_eq!(tasks, [("a".to_string(), 2)]);
        for n in 0..MAX_WORD_TASKS + 2 {
            keep_task(&mut tasks, format!("f{n}"), n + 10);
        }
        assert_eq!(tasks.len(), MAX_WORD_TASKS);
        assert_eq!(
            tasks.back(),
            Some(&(format!("f{}", MAX_WORD_TASKS + 1), MAX_WORD_TASKS + 11))
        );
    }

    /// N14: a reload answers the same way an open does: Empty only when
    /// GitHub also counts no files, a failure when files are counted but
    /// none came.
    #[test]
    fn reload_and_open_read_an_empty_answer_alike() {
        assert_eq!(outcome(0, 0), Outcome::Empty);
        assert_eq!(outcome(0, 3), Outcome::NotLoaded);
        assert_eq!(outcome(2, 2), Outcome::Ready);
    }

    /// N14: a reader whose review was answered for another head, or failed,
    /// asks for threads again after a reload; one still loading is left to
    /// finish.
    #[test]
    fn a_reload_asks_for_threads_again_only_when_they_are_stale() {
        use threads::Status;
        assert!(review_stale(&Status::Loaded, Some("old"), "new"));
        assert!(!review_stale(&Status::Loaded, Some("new"), "new"));
        assert!(review_stale(&Status::Loaded, None, "new"));
        let failed = Status::Failed {
            text: copy::THREADS_FAILED,
            denied: false,
            retry: true,
        };
        assert!(review_stale(&failed, Some("new"), "new"));
        assert!(!review_stale(&Status::Loading, None, "new"));
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    #[test]
    fn jump_back_requires_the_exact_platform_chord() {
        let key = |s| gpui::Keystroke::parse(s).unwrap();
        assert!(jump_back_key(&key("cmd-["), true));
        assert!(jump_back_key(&key("alt-left"), false));
        assert!(!jump_back_key(&key("alt-left"), true));
        assert!(!jump_back_key(&key("cmd-["), false));
        for mac in [true, false] {
            for chord in ["[", "left", "ctrl-[", "cmd-shift-[", "alt-shift-left"] {
                assert!(!jump_back_key(&key(chord), mac));
            }
        }
    }

    /// N9: Escape pops one layer per press, and an open find bar is a layer
    /// wherever focus is; only the last press leaves for the board.
    #[test]
    fn escape_closes_the_find_bar_before_leaving() {
        // Focus in the code, find bar open: close it, stay.
        assert_eq!(escape_layer(false, true, false, false), Layer::Find);
        assert_eq!(escape_layer(true, true, false, false), Layer::Find);
        // The picker over the code goes first, then the find bar under it.
        assert_eq!(escape_layer(false, true, false, true), Layer::List);
        assert_eq!(escape_layer(false, false, true, false), Layer::List);
        assert_eq!(escape_layer(false, false, false, false), Layer::Reader);
    }

    /// N4, N5: with no rail on screen (narrow window, one file, or no code
    /// yet), showing Files or Threads opens the picker; with a rail it does
    /// not.
    #[test]
    fn the_list_opens_as_a_picker_whenever_no_rail_is_shown() {
        assert!(!needs_picker(false, 3, true));
        assert!(needs_picker(true, 3, true));
        assert!(needs_picker(false, 1, true));
        assert!(needs_picker(false, 3, false));
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use prmarmot_core::github::GhError;

    /// N10: a later manifest page refused for size routes to the browser
    /// with the remaining-changes sentence; any other failure offers Try
    /// again.
    #[test]
    fn a_page_too_large_routes_to_the_browser() {
        let large = page_failed_notice(&ReaderError::TooLarge);
        assert_eq!(&*large.text, copy::TOO_LARGE_REST);
        assert!(matches!(large.action, Some(NoticeAction::OpenInBrowser)));
        let other = page_failed_notice(&ReaderError::Gh(GhError::Timeout("x".into())));
        assert_eq!(&*other.text, copy::NEXT_PAGE_FAILED);
        assert!(matches!(other.action, Some(NoticeAction::TryAgainPage)));
    }

    /// Review nit: Try again never starts while a reload is in flight,
    /// which it would cancel without a word.
    #[test]
    fn try_again_waits_for_a_reload_in_flight() {
        let failed = Stopped::PageFailed {
            page: 3,
            error: ReaderError::Gh(GhError::Timeout("x".into())),
        };
        assert_eq!(page_to_retry(false, Some(&failed)), Some(3));
        assert_eq!(page_to_retry(true, Some(&failed)), None);
        assert_eq!(page_to_retry(false, None), None);
    }
}

#[cfg(test)]
mod head_tests {
    use super::*;

    /// N18: threads answered for another head than the code being read
    /// offer Load latest, not only "couldn't be verified" on every card.
    #[test]
    fn threads_from_another_head_offer_the_latest() {
        use threads::Status;
        assert!(threads_name_another_head(
            &Status::Loaded,
            Some("new"),
            "old"
        ));
        // Pages from two heads leave no answered head: also not this one.
        assert!(threads_name_another_head(&Status::Loaded, None, "old"));
        assert!(!threads_name_another_head(
            &Status::Loaded,
            Some("old"),
            "old"
        ));
        assert!(!threads_name_another_head(&Status::Loading, None, "old"));
    }
}

#[cfg(test)]
mod find_keep_tests {
    use super::*;

    /// N12: after new code arrives the current match is the same match, found
    /// again by its place, not the one now at its old index.
    #[test]
    fn the_current_match_is_found_again_by_its_place() {
        let before = [("b.rs", 4), ("c.rs", 9)];
        // A loaded file adds a match ahead of them.
        let after = [("a.rs", 1), ("b.rs", 4), ("c.rs", 9)];
        assert_eq!(same_match(Some(&before[1]), &after), Some(2));
        // Gone: no current match, never a different one.
        assert_eq!(same_match(Some(&("z.rs", 1)), &after), None);
        assert_eq!(same_match::<(&str, i32)>(None, &after), None);
    }
}

#[cfg(test)]
mod find_work_tests {
    use prmarmot_core::reader::find::find;
    use std::time::{Duration, Instant};

    /// N16: Find's work per keystroke is bounded by the text, not by the text
    /// times the query. The worst case for a naive scan (2 MiB of one letter,
    /// a 256-byte query that almost matches everywhere) measured 417 ms in a
    /// release build before; the bound here is loose for a debug build.
    #[test]
    fn a_near_miss_query_costs_linear_work() {
        let line = "A".repeat(64 * 1024 - 1);
        let lines: Vec<&str> = std::iter::repeat_n(line.as_str(), 32).collect();
        let query = format!("{}B", "A".repeat(255));
        let started = Instant::now();
        let found = find(lines.iter().copied(), &query, 1_000).unwrap();
        assert!(found.hits.is_empty());
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "{took:?}");
        // Non-ASCII text takes the same linear path.
        let wide = "\u{e1}".repeat(16 * 1024);
        let lines: Vec<&str> = std::iter::repeat_n(wide.as_str(), 32).collect();
        let query = format!("{}b", "\u{c1}".repeat(120));
        let started = Instant::now();
        assert!(find(lines.iter().copied(), &query, 1_000)
            .unwrap()
            .hits
            .is_empty());
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "{took:?}");
    }
}

#[cfg(test)]
mod moved_tests {
    use super::*;

    #[test]
    fn v_marks_the_current_file_only_from_the_code() {
        assert_eq!(viewed_key_target(true, Some(3)), Some(3));
        assert_eq!(viewed_key_target(false, Some(3)), None);
        assert_eq!(viewed_key_target(true, None), None);
    }

    #[test]
    fn the_codes_key_actions_are_reader_input() {
        assert!(code_key_action("diff::PageDown"));
        assert!(code_key_action("diff::ScrollDown"));
        assert!(!code_key_action("prmarmot::ContinueReading"));
        assert!(!code_key_action("input::Backspace"));
    }
}

#[cfg(test)]
mod emphasis_tests {
    use super::*;

    /// R17: Find sees both sides of a change and an unchanged line once,
    /// and none of the diff's own chrome or a deferred file's placeholder.
    #[test]
    fn find_searches_code_lines_once_and_no_chrome() {
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1,3 +1,3 @@ fn main\n keep\n-old line\n+new line\n tail\n";
        let file = DiffFile::parse(text).unwrap().remove(0);
        let entry = FileEntry {
            path: "Cargo.lock".into(),
            former_path: None,
            kind: prmarmot_core::reader::patch::ChangeKind::Modified,
            additions: 4,
            deletions: 2,
            state: prmarmot_core::reader::files::FileState::Deferred(
                prmarmot_core::reader::admission::Deferred::Lockfile,
            ),
            metadata_only: false,
            mode_changed: false,
            version: None,
        };
        let placeholder = DiffFile::parse(&prmarmot_core::reader::files::placeholder_diff(&entry))
            .unwrap()
            .remove(0);
        let files = [file, placeholder];
        let lines: Vec<&str> = find_lines(&files).collect();
        assert_eq!(lines, ["keep", "old line", "new line", "tail"]);
    }

    /// R21: Collapse/Expand loaded acts on files whose code is loaded and
    /// leaves a deferred file's header alone.
    #[test]
    fn collapse_loaded_acts_only_on_files_whose_code_is_loaded() {
        use prmarmot_core::reader::files::FileState;
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1 +1 @@\n-old\n+new\n";
        let shown = FileEntry {
            path: "src/a.rs".into(),
            former_path: None,
            kind: prmarmot_core::reader::patch::ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: None,
        };
        let lock = FileEntry {
            path: "Cargo.lock".into(),
            state: FileState::Deferred(prmarmot_core::reader::admission::Deferred::Lockfile),
            ..shown.clone()
        };
        let files = vec![
            DiffFile::parse(text).unwrap().remove(0),
            DiffFile::parse(&prmarmot_core::reader::files::placeholder_diff(&lock))
                .unwrap()
                .remove(0),
        ];
        let entries = [shown, lock];
        let paths = loaded_paths(&files, &entries, &index_of(&entries));
        assert_eq!(paths, [SharedString::from("src/a.rs")]);
    }

    /// R23 rests on the kit: the reader hands it only the patch, and its
    /// parse makes up no context between two hunks, so the numbers jump
    /// over the stretch nobody fetched. This pins the kit's behaviour for
    /// a kit bump; no reader code is under test (review b8ef629).
    #[test]
    fn the_kits_parse_makes_up_no_context_between_hunks() {
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1,2 +1,2 @@\n top\n-one\n+uno\n\
                    @@ -40,2 +40,2 @@\n-forty\n+cuarenta\n end\n";
        let file = DiffFile::parse(text).unwrap().remove(0);
        let lines: Vec<(usize, &str)> = file
            .source_lines()
            .map(|(at, text)| (at.line(), text.as_ref()))
            .collect();
        assert_eq!(
            lines,
            [
                (1, "top"),
                (2, "one"),
                (2, "uno"),
                (40, "forty"),
                (40, "cuarenta"),
                (41, "end")
            ]
        );
    }

    /// R22: GitHub's file limit offers the browser and never a later page;
    /// a failed page offers Try again; a verified, complete list says
    /// nothing.
    #[test]
    fn the_file_limit_offers_the_browser_never_a_later_page() {
        let cap = paging_notice(Some(&Stopped::SourceCap), Evidence::Pinned, 3000).unwrap();
        assert!(cap.action == Some(NoticeAction::OpenInBrowser));
        assert!(paging_notice(None, Evidence::Pinned, 12).is_none());
        assert!(paging_notice(None, Evidence::HeadUnchanged, 12).is_none());
        let unverified = paging_notice(None, Evidence::Unverified, 12).unwrap();
        assert!(unverified.action == Some(NoticeAction::LoadLatest));
    }

    /// R15: Previous/Next file steps from the file the view settled on
    /// (R13), and a deferred file's header counts as a stop, since it stays
    /// listed in order with its reason.
    #[test]
    fn file_stepping_starts_from_the_followed_file_and_stops_at_deferred_headers() {
        use prmarmot_core::reader::admission::Deferred;
        use prmarmot_core::reader::files::{step, FileState};
        use prmarmot_core::reader::patch::ChangeKind;
        let entry = |path: &str, state| FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state,
            metadata_only: false,
            mode_changed: false,
            version: None,
        };
        let entries = [
            entry("src/a.rs", FileState::Shown),
            entry("Cargo.lock", FileState::Deferred(Deferred::Lockfile)),
            entry("src/b.rs", FileState::Shown),
        ];
        let index = index_of(&entries);
        let current = rail_follows(&index, Some("src/a.rs"), None);
        let kept = [true, true, false];
        assert_eq!(step(entries.len(), current, Some(&kept), true), Some(1));
        let current = rail_follows(&index, Some("Cargo.lock"), current);
        assert_eq!(step(entries.len(), current, Some(&kept), true), None);
        assert_eq!(step(entries.len(), current, None, true), Some(2));
        assert_eq!(step(entries.len(), current, None, false), Some(0));
    }

    /// R13: the rail marks the file at the top of the view, keeps its mark
    /// over a header-only stretch, and ignores a path the list lacks.
    #[test]
    fn the_rail_follows_the_file_at_the_top_and_keeps_its_mark_between() {
        let index: HashMap<SharedString, usize> = [("src/a.rs".into(), 0), ("src/b.rs".into(), 1)]
            .into_iter()
            .collect();
        assert_eq!(rail_follows(&index, Some("src/b.rs"), Some(0)), Some(1));
        assert_eq!(rail_follows(&index, Some("src/b.rs"), Some(1)), None);
        assert_eq!(rail_follows(&index, None, Some(1)), None);
        assert_eq!(rail_follows(&index, Some("src/gone.rs"), Some(1)), None);
        assert_eq!(rail_follows(&index, Some("src/a.rs"), None), Some(0));
    }

    /// Hub 1318 (Amp's ruling c): #167106 lists two lib.rs; their headers
    /// read apart by the distinguishing parent, and each gives its full path
    /// on hover and as its accessible name.
    #[test]
    fn two_files_with_one_name_have_headers_that_read_apart() {
        use prmarmot_core::reader::files::FileState;
        use prmarmot_core::reader::patch::ChangeKind;
        let entry = |path: &str| FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: None,
        };
        let entries = [
            entry("compiler/rustc_driver_impl/src/diagnostics.rs"),
            entry("compiler/rustc_driver_impl/src/lib.rs"),
            entry("src/librustdoc/lib.rs"),
        ];
        let parents = parents_of(&entries);
        let title = |at: usize| header_title(&entries[at].path, &parents[at]);
        let (first, second) = (title(1), title(2));
        assert_eq!(first.0, "lib.rs");
        assert_eq!(second.0, "lib.rs");
        assert_ne!((&first.0, &first.1), (&second.0, &second.1));
        assert!(!first.1.is_empty() && !second.1.is_empty());
        assert_eq!(first.2.as_ref(), "compiler/rustc_driver_impl/src/lib.rs");
        assert_eq!(second.2.as_ref(), "src/librustdoc/lib.rs");
        println!("two lib.rs: {:?} / {:?}", first, second);
    }

    #[test]
    fn the_toolbar_folds_below_eleven_hundred_points() {
        assert!(is_narrow(900.));
        assert!(is_narrow(1099.));
        assert!(is_narrow(1099.9));
        assert!(!is_narrow(1100.));
        assert!(!is_narrow(1440.));
    }

    #[test]
    fn the_kits_own_word_emphasis_is_off_with_colouring_on_or_off() {
        assert_eq!(KIT_INLINE_UNIT, None);
        let source = include_str!("reader.rs");
        assert!(!source.contains(concat!("set_inline_unit", "(")));
    }

    /// Hub 1203 A: a Find match inside a changed word takes only the
    /// characters it covers; the rest of the word keeps the word's fill.
    #[test]
    fn a_find_match_inside_a_changed_word_wins_only_its_own_characters() {
        let order = layered(
            vec![("word", 2..8)],
            vec![("find", 4..6), ("current", 9..11)],
        );
        // The kit lets the later span win where two overlap.
        let at = |ch: usize| {
            order
                .iter()
                .rev()
                .find(|(_, r)| r.contains(&ch))
                .map(|(n, _)| *n)
        };
        let drawn: Vec<_> = (0..12).map(at).collect();
        assert_eq!(
            drawn,
            [
                None,
                None,
                Some("word"),
                Some("word"),
                Some("find"),
                Some("find"),
                Some("word"),
                Some("word"),
                None,
                Some("current"),
                Some("current"),
                None
            ]
        );
    }
}

#[cfg(test)]
mod rail_hover_tests {
    use super::*;
    use threads::Nav;

    /// Review 0c5ed7a L1: every way the Files list stops drawing counts as
    /// the pointer leaving it.
    #[test]
    fn the_files_list_draws_only_in_files_in_the_rail_or_open_picker() {
        // Wide, many files: the rail, whatever the picker says.
        assert!(files_list_drawn(true, false, true, false, Nav::Files));
        // Threads over the rail: no list.
        assert!(!files_list_drawn(true, false, true, false, Nav::Threads));
        // Narrow: only while the picker is open.
        assert!(files_list_drawn(true, true, true, true, Nav::Files));
        assert!(!files_list_drawn(true, true, true, false, Nav::Files));
        // One file: no rail; the picker when opened.
        assert!(!files_list_drawn(true, false, false, false, Nav::Files));
        assert!(files_list_drawn(true, false, false, true, Nav::Files));
        // Loading or failed: nothing drawn.
        assert!(!files_list_drawn(false, false, true, true, Nav::Files));
    }
}

#[cfg(test)]
mod change_step_tests {
    use super::*;

    /// R16 (hub 1296): both wraps are named, the backward one included,
    /// and a step that cannot move says so; an ordinary step is silent.
    #[test]
    fn a_change_step_names_a_wrap_either_way() {
        let at = |file, line| Some((Some(file), line));
        assert_eq!(change_step_notice(true, at(3, 40), at(3, 90)), None);
        assert_eq!(change_step_notice(true, at(3, 40), at(5, 2)), None);
        assert_eq!(
            change_step_notice(true, at(9, 400), at(0, 12)),
            Some(copy::FIRST_CHANGE)
        );
        assert_eq!(change_step_notice(false, at(3, 90), at(3, 40)), None);
        assert_eq!(
            change_step_notice(false, at(0, 12), at(9, 400)),
            Some(copy::LAST_CHANGE)
        );
        // One change, or none: the kit does not move.
        for forward in [true, false] {
            assert_eq!(
                change_step_notice(forward, at(2, 7), at(2, 7)),
                Some(copy::NO_OTHER_CHANGE)
            );
        }
        // Nothing to compare: the paging notice stands.
        assert_eq!(change_step_notice(true, None, at(0, 1)), None);
        assert_eq!(change_step_notice(false, at(0, 1), None), None);
    }
}

/// The reader's chrome labels are core's (hub 1616, c4a): one copy, the
/// same words the iPad gets through `reader_copy`.
#[cfg(test)]
mod chrome_copy_tests {
    use super::more::MoreItem;
    use prmarmot_core::reader::copy;

    /// The view's code (everything before its first tests, comments left
    /// out) quotes none of the labels it reads from core.
    #[test]
    fn the_view_reads_its_labels_from_core() {
        let source = include_str!("reader.rs");
        let code = source
            .split("#[cfg(test)]\nmod find_status_tests {")
            .next()
            .expect("code before the tests");
        assert!(code.len() < source.len(), "the tests' marker moved");
        let code: String = code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for label in [
            copy::FIND_FILE,
            copy::FIND_IN_CHANGES,
            copy::PREVIOUS_MATCH,
            copy::NEXT_MATCH,
            copy::LAYOUT_UNIFIED,
            copy::LAYOUT_SPLIT,
            copy::RELOAD_CHANGES,
            copy::OPEN_IN_BROWSER,
            copy::TRY_AGAIN,
            copy::CHECK_SIGN_IN,
            copy::FILES,
            copy::THREADS,
            copy::LOAD_FILE,
            copy::VIEWED,
            copy::MORE,
            copy::RECENT_READS,
        ] {
            let quoted = format!("\"{label}\"");
            assert!(!code.contains(&quoted), "{quoted} is a second copy");
        }
    }

    /// More's items, its headings and the shortcut sheet say what core says.
    #[test]
    fn more_says_what_core_says() {
        for (item, core) in [
            (MoreItem::FindFile, copy::FIND_FILE),
            (MoreItem::FindInChanges, copy::FIND_IN_CHANGES),
            (MoreItem::PreviousChange, copy::PREVIOUS_CHANGE),
            (MoreItem::NextChange, copy::NEXT_CHANGE),
            (MoreItem::PreviousFile, copy::PREVIOUS_FILE),
            (MoreItem::NextFile, copy::NEXT_FILE),
            (MoreItem::PreviousThread, copy::PREVIOUS_THREAD),
            (MoreItem::NextThread, copy::NEXT_THREAD),
            (MoreItem::JumpBack, copy::JUMP_BACK),
            (MoreItem::CollapseLoaded, copy::COLLAPSE_LOADED_FILES),
            (MoreItem::ExpandLoaded, copy::EXPAND_LOADED_FILES),
            (MoreItem::ExpandComments, copy::EXPAND_ALL_COMMENTS),
            (MoreItem::CollapseComments, copy::COLLAPSE_ALL_COMMENTS),
            (MoreItem::HideComments, copy::HIDE_ALL_COMMENTS),
            (MoreItem::Reload, copy::RELOAD_CHANGES),
            (MoreItem::OpenInBrowser, copy::OPEN_IN_BROWSER),
            (MoreItem::ReadingSettings, copy::READING_SETTINGS),
            (MoreItem::OpenPr, copy::OPEN_PR),
        ] {
            assert_eq!(item.label(), core, "{item:?}");
        }
        let lines = super::more::shortcut_lines(true, prmarmot_core::provider::RequestNoun::Pull);
        for label in [copy::FIND_FILE, copy::FIND_IN_CHANGES, copy::RELOAD_CHANGES] {
            assert!(lines.iter().any(|(l, _)| *l == label), "{label}");
        }
        let pair = |a: &str, b: &str| format!("{a} / {b}");
        for want in [
            pair(copy::PREVIOUS_CHANGE, copy::NEXT_CHANGE),
            pair(copy::PREVIOUS_FILE, copy::NEXT_FILE),
            pair(copy::PREVIOUS_THREAD, copy::NEXT_THREAD),
        ] {
            assert!(lines.iter().any(|(l, _)| *l == want), "{want}");
        }
        assert_eq!(super::more::NAVIGATE, copy::NAVIGATE);
        assert_eq!(super::more::COMMENTS, copy::SETTINGS_COMMENTS);
    }

    /// The code of a file (before `marker`, when it has tests after one),
    /// comments left out.
    fn code_of(source: &str, marker: Option<&str>) -> String {
        let code = match marker {
            Some(marker) => {
                let code = source.split(marker).next().expect("code");
                assert!(code.len() < source.len(), "the tests' marker moved");
                code
            }
            None => source,
        };
        code.lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// More, the board's menus and the View menu keep no second copy of a
    /// reader label: each reads core's (c4b).
    #[test]
    fn the_menus_read_the_reader_labels_from_core() {
        let pair = |a: &str, b: &str| format!("{a} / {b}");
        let more: Vec<String> = [
            copy::FIND_FILE,
            copy::FIND_IN_CHANGES,
            copy::PREVIOUS_CHANGE,
            copy::NEXT_CHANGE,
            copy::PREVIOUS_FILE,
            copy::NEXT_FILE,
            copy::PREVIOUS_THREAD,
            copy::NEXT_THREAD,
            copy::JUMP_BACK,
            copy::COLLAPSE_LOADED_FILES,
            copy::EXPAND_LOADED_FILES,
            copy::EXPAND_ALL_COMMENTS,
            copy::COLLAPSE_ALL_COMMENTS,
            copy::HIDE_ALL_COMMENTS,
            copy::RELOAD_CHANGES,
            copy::OPEN_IN_BROWSER,
            copy::READING_SETTINGS,
            copy::RECENT_READS,
            copy::NAVIGATE,
            copy::SETTINGS_COMMENTS,
        ]
        .iter()
        .map(|label| (*label).to_owned())
        .chain([
            pair(copy::PREVIOUS_CHANGE, copy::NEXT_CHANGE),
            pair(copy::PREVIOUS_FILE, copy::NEXT_FILE),
            pair(copy::PREVIOUS_THREAD, copy::NEXT_THREAD),
        ])
        .collect();
        let files: [(&str, String, Vec<String>); 4] = [
            (
                "reader/more.rs",
                code_of(
                    include_str!("reader/more.rs"),
                    Some("#[cfg(test)]\nmod tests {"),
                ),
                more,
            ),
            (
                "app.rs",
                code_of(include_str!("app.rs"), Some("#[cfg(test)]\nmod tests {")),
                vec![copy::RELOAD_CHANGES.to_owned()],
            ),
            (
                "app/chrome.rs",
                code_of(include_str!("app/chrome.rs"), None),
                vec![copy::RECENT_READS.to_owned()],
            ),
            (
                "main.rs",
                code_of(
                    include_str!("main.rs"),
                    Some("#[cfg(test)]\nmod cli_tests {"),
                ),
                vec![copy::RECENT_READS.to_owned()],
            ),
        ];
        for (file, code, labels) in &files {
            for label in labels {
                let quoted = format!("\"{label}\"");
                assert!(!code.contains(&quoted), "{file}: {quoted} is a second copy");
            }
        }
    }
}
