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

mod load;
mod markdown;
pub mod more;
mod threads;

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, uniform_list, AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::diff::{
    Diff, DiffEvent, DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffSpanHighlight, DiffState,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, Selectable, Sizable};
use prmarmot_core::github::diff::{ReaderError, Stopped};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::MAX_FIND_HITS;
use prmarmot_core::reader::admission::{Budget, Used};
use prmarmot_core::reader::comparison::{Evidence, PullIdentity};
use prmarmot_core::reader::files::{self, FileEntry, FileState};
use prmarmot_core::reader::find;
use prmarmot_core::reader::review;
use prmarmot_core::reader::{anchor, copy};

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
}

pub enum ReaderEvent {
    /// Leave for the board.
    Back,
    /// More → Keyboard shortcuts: the window's sheet, reader rows first.
    ShowShortcuts,
    /// Check sign-in after a denial: the window opens Settings, which shows
    /// the account this sign-in reads with.
    CheckSignIn,
}

/// Below this window width the file rail becomes a picker over the code
/// (spec R14).
/// Below this width the file list becomes a picker. The window's own
/// minimum is 900 pt, so the switch has to sit above it (proposal: 1100).
const NARROW: f32 = 1100.;
const RAIL_WIDTH: f32 = 280.;

enum Body {
    Loading,
    /// The sentence, and whether it is about the sign-in.
    Failed(String, bool),
    Empty(PullIdentity),
    Ready(Box<Ready>),
}

struct Ready {
    pull: PullIdentity,
    state: Entity<DiffState>,
    entries: Rc<Vec<FileEntry>>,
    /// Stream files, in entry order; replaced as a whole on Load file.
    files: Vec<DiffFile>,
    /// Widget path → entry index, for headers and the rail.
    index: Rc<HashMap<SharedString, usize>>,
    deferred: HashMap<String, String>,
    used: Used,
    stopped: Option<Stopped>,
    /// How the loaded files are known to be one revision (manifest only).
    evidence: Evidence,
    paged: bool,
    /// The file the rail marks: the last explicit destination, or the file
    /// whose line is verified at the top of the viewport (R13).
    current: Option<usize>,
    /// Whether the reader has been moved since it opened. Until then a
    /// rebuild of ours (a held file folded, a later page) keeps it at the
    /// top: the widget re-anchors on the first code line, which would slide
    /// the first header and hunk under the pinned header bar.
    moved: bool,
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
}

pub struct ReaderView {
    target: ReaderTarget,
    provider: Arc<dyn Provider>,
    body: Body,
    mode: DiffMode,
    focus: FocusHandle,
    noun: &'static str,
    filter: Entity<InputState>,
    filter_text: String,
    rail_scroll: UniformListScrollHandle,
    picker_open: bool,
    /// Find in loaded changes, while its bar is open (R17–R19).
    find: Option<FindBar>,
    notice: Option<Notice>,
    /// Review threads, loaded beside the code and never before it (R24).
    review: threads::Review,
    nav: threads::Nav,
    _review: Option<Task<()>>,
    _replies: Option<Task<()>>,
    /// Set when the view goes away, so a load still running stops at its
    /// next request or parse instead of finishing for nobody (spec §7).
    cancel: Arc<AtomicBool>,
    _load: Option<Task<()>>,
    /// A reload or Try again in flight; the code in view stays meanwhile.
    _refresh: Option<Task<()>>,
    _filter_events: Subscription,
    #[cfg_attr(not(feature = "perf"), allow(dead_code))]
    opened: Instant,
    #[cfg(feature = "perf")]
    switch_started: Option<Instant>,
}

impl EventEmitter<ReaderEvent> for ReaderView {}

impl Focusable for ReaderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ReaderView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ReaderView {
    pub fn new(
        target: ReaderTarget,
        provider: Arc<dyn Provider>,
        mode: DiffMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let noun = provider.noun().choose("pull request", "merge request");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let cancel = Arc::new(AtomicBool::new(false));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find file by path"));
        let filter_events = cx.subscribe_in(&filter, window, Self::on_filter_event);
        let mut this = Self {
            target,
            provider,
            body: Body::Loading,
            mode,
            focus,
            noun,
            filter,
            filter_text: String::new(),
            rail_scroll: UniformListScrollHandle::new(),
            picker_open: false,
            find: None,
            notice: None,
            review: threads::Review::default(),
            nav: threads::Nav::Files,
            _review: None,
            _replies: None,
            cancel,
            _load: None,
            _refresh: None,
            _filter_events: filter_events,
            opened: Instant::now(),
            #[cfg(feature = "perf")]
            switch_started: None,
        };
        this._load = Some(this.spawn_open(window, cx));
        this.spawn_review(None, window, cx);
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

    /// The prepared diff, for a measurement build to check it is released.
    #[cfg(feature = "perf")]
    pub fn diff_state(&self) -> Option<gpui::WeakEntity<DiffState>> {
        match &self.body {
            Body::Ready(ready) => Some(ready.state.downgrade()),
            _ => None,
        }
    }

    fn spawn_open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let repo = self.target.repo.clone();
        let number = self.target.number;
        let provider = self.provider.clone();
        let cancel = self.cancel.clone();
        let budget = budget();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::open(provider.as_ref(), &repo, number, &budget, &cancelled)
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
        self.body = match opened {
            Err(error) => Body::Failed(
                copy::failure(&error, self.noun),
                copy::about_sign_in(&error),
            ),
            // Empty only when GitHub also counts no files: a scan that finds
            // nothing in a non-empty comparison is not "no changes" (R23).
            Ok(opened) if opened.batch.entries.is_empty() && opened.pull.changed_files == 0 => {
                Body::Empty(opened.pull)
            }
            Ok(opened) if opened.batch.entries.is_empty() => {
                Body::Failed(copy::COULD_NOT_LOAD.into(), false)
            }
            Ok(opened) => Body::Ready(Box::new(self.ready(opened, window, cx))),
        };
        self.notice = self.stopped_notice();
        self.enter_threads(window, cx);
        cx.notify();
    }

    fn ready(
        &mut self,
        opened: load::Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Ready {
        let load::Opened {
            pull,
            batch,
            used,
            paged,
        } = opened;
        let mode = self.mode;
        // A new comparison (open or reload) clears Find (R19).
        self.find = None;
        let files = batch.files;
        let headers = header_only_paths(&batch.entries);
        let state = cx.new(|cx| {
            let mut state = DiffState::new(files.clone(), cx).with_mode(mode);
            // A held or metadata-only file has no code: show its header and
            // reason only, not the widget's own empty-file text.
            state.set_files_collapsed(headers, true, cx);
            keep_top(&mut state, cx);
            state
        });
        state.focus_handle(cx).focus(window, cx);
        let events = cx.subscribe_in(&state, window, |this, state, event: &DiffEvent, _, cx| {
            match event {
                DiffEvent::Scrolled => {
                    this.mark_moved();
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
        let observe = cx.observe(&state, |this, _, cx| this.follow_viewport(cx));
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
        Ready {
            index: Rc::new(index_of(&entries)),
            entries: Rc::new(entries),
            pull,
            state,
            files,
            deferred: batch.deferred,
            used,
            stopped: batch.stopped,
            evidence: batch.evidence,
            paged,
            current: None,
            moved: false,
            _events: events,
            _observe: observe,
        }
    }

    fn stopped_notice(&self) -> Option<Notice> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        match &ready.stopped {
            Some(Stopped::PageFailed { .. }) => Some(Notice {
                text: copy::NEXT_PAGE_FAILED.into(),
                action: Some(NoticeAction::TryAgainPage),
            }),
            Some(Stopped::SourceCap) => Some(Notice {
                text: copy::source_cap(ready.entries.len()).into(),
                action: Some(NoticeAction::OpenInBrowser),
            }),
            // Paged by number and the head couldn't be re-read afterwards:
            // the files may span two revisions, so say so (R22).
            None if ready.evidence == Evidence::Unverified => Some(Notice {
                text: copy::UNVERIFIED_REVISION.into(),
                action: Some(NoticeAction::LoadLatest),
            }),
            None => None,
        }
    }

    /// The rail follows the file whose line is verified at the top of the
    /// viewport; a header-only stretch leaves the last mark (R13).
    fn mark_moved(&mut self) {
        if let Body::Ready(ready) = &mut self.body {
            ready.moved = true;
        }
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

    fn follow_viewport(&mut self, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let state = ready.state.read(cx);
        let top = state
            .top_visible_line(DiffSide::Modified)
            .or_else(|| state.top_visible_line(DiffSide::Original));
        let Some(top) = top else {
            return;
        };
        let Some(&at) = ready.index.get(top.path()) else {
            return;
        };
        #[cfg(feature = "perf")]
        crate::perf::set_context(format!(
            "file {at}{} {top:?}",
            if ready.current != Some(at) {
                " (new file)"
            } else {
                ""
            }
        ));
        if ready.current != Some(at) {
            ready.current = Some(at);
            self.reveal_in_rail(at);
            cx.notify();
        }
    }

    fn reveal_in_rail(&self, at: usize) {
        if let Some(row) = self.visible_rows().iter().position(|&ix| ix == at) {
            self.rail_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    fn visible_rows(&self) -> Vec<usize> {
        match &self.body {
            Body::Ready(ready) => files::filter(&ready.entries, &self.filter_text),
            _ => Vec::new(),
        }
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
        ready.current = Some(at);
        ready.moved = true;
        ready
            .state
            .update(cx, |state, cx| state.scroll_to_file(&path, cx));
        ready.state.focus_handle(cx).focus(window, cx);
        self.picker_open = false;
        self.reveal_in_rail(at);
        cx.notify();
    }

    fn step_file(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &self.body else {
            return;
        };
        if let Some(at) = files::step(ready.entries.len(), ready.current, forward) {
            self.go_to_file(at, window, cx);
        }
    }

    fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.mark_moved();
        let Body::Ready(ready) = &self.body else {
            return;
        };
        let state = ready.state.clone();
        let index = ready.index.clone();
        let place = |cx: &App| {
            let state = state.read(cx);
            state
                .top_visible_line(DiffSide::Modified)
                .or_else(|| state.top_visible_line(DiffSide::Original))
                .map(|p| (index.get(p.path()).copied(), p.line()))
        };
        let before = place(cx);
        state.update(cx, |state, cx| {
            if forward {
                state.next_change(cx)
            } else {
                state.previous_change(cx)
            }
        });
        let after = place(cx);
        // The widget wraps forward silently and stops going back: say so.
        self.notice = match (before, after) {
            (Some(b), Some(a)) if forward && a < b => Some(Notice {
                text: copy::FIRST_CHANGE.into(),
                action: None,
            }),
            (Some(b), Some(a)) if !forward && a == b => Some(Notice {
                text: copy::FIRST_CHANGE.into(),
                action: None,
            }),
            _ => self.stopped_notice(),
        };
        cx.notify();
    }

    fn load_file(&mut self, at: usize, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(entry) = ready.entries.get(at).cloned() else {
            return;
        };
        let Some(text) = ready.deferred.remove(&entry.path) else {
            return;
        };
        let budget = budget();
        let mut entries = (*ready.entries).clone();
        match load::load_file(&text, &budget, &mut ready.used) {
            Ok(file) => {
                entries[at].state = FileState::Shown;
                if let Some(slot) = ready
                    .files
                    .iter_mut()
                    .find(|f| f.path().as_str() == entry.path)
                {
                    *slot = file;
                }
                let files = ready.files.clone();
                let path = entry.path.clone();
                ready.state.update(cx, |state, cx| {
                    state.set_files(files, cx);
                    state.set_file_collapsed(&path, false, cx);
                    state.scroll_to_file(&path, cx);
                });
            }
            Err(state) => entries[at].state = state,
        }
        ready.entries = Rc::new(entries);
        ready.current = Some(at);
        ready.moved = true;
        // The file's lines are searchable now.
        self.run_find(false, cx);
        cx.notify();
    }

    /// Reload changes: fetch again in the background; the code in view
    /// stays until the new comparison is ready, and stays if it fails (R8).
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.body, Body::Loading) {
            return;
        }
        if !matches!(self.body, Body::Ready(_)) {
            self.body = Body::Loading;
            self.notice = None;
            self._load = Some(self.spawn_open(window, cx));
            cx.notify();
            return;
        }
        let repo = self.target.repo.clone();
        let number = self.target.number;
        let provider = self.provider.clone();
        let cancel = self.cancel.clone();
        let budget = budget();
        self.notice = Some(Notice {
            text: copy::LOADING.into(),
            action: None,
        });
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::open(provider.as_ref(), &repo, number, &budget, &cancelled)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this._refresh = None;
                match opened {
                    Ok(opened) if !opened.batch.entries.is_empty() => {
                        let moved = this.review.answered_head.as_deref()
                            != Some(opened.pull.head_oid.as_str());
                        let ready = this.ready(opened, window, cx);
                        this.body = Body::Ready(Box::new(ready));
                        this.notice = this.stopped_notice();
                        // Threads are placed against the head being read:
                        // a new head asks for them again.
                        if moved {
                            this.restart_review(window, cx);
                        }
                    }
                    Ok(_) => {
                        this.notice = Some(Notice {
                            text: copy::COULD_NOT_LOAD.into(),
                            action: None,
                        })
                    }
                    Err(error) => {
                        this.notice = Some(Notice {
                            text: copy::failure(&error, this.noun).into(),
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
        let Some(Stopped::PageFailed { page, .. }) = ready.stopped.clone() else {
            return;
        };
        let pull = ready.pull.clone();
        let used = ready.used;
        let provider = self.provider.clone();
        let cancel = self.cancel.clone();
        let budget = budget();
        self.notice = Some(Notice {
            text: copy::batches_loaded(ready.entries.len(), ready.pull.changed_files).into(),
            action: None,
        });
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let more = cx
                .background_spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    load::more(provider.as_ref(), &pull, page, &budget, used, &cancelled)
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
        let noun = self.noun;
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let notice = match more {
            Ok((batch, used)) => {
                let headers = header_only_paths(&batch.entries);
                let mut entries = (*ready.entries).clone();
                entries.extend(batch.entries);
                ready.files.extend(batch.files);
                ready.deferred.extend(batch.deferred);
                ready.used = used;
                ready.stopped = batch.stopped;
                ready.evidence = batch.evidence;
                ready.index = Rc::new(index_of(&entries));
                ready.entries = Rc::new(entries);
                let files = ready.files.clone();
                let moved = ready.moved;
                ready.state.update(cx, |state, cx| {
                    state.set_files(files, cx);
                    state.set_files_collapsed(headers, true, cx);
                    if !moved {
                        keep_top(state, cx);
                    }
                });
                None
            }
            // A newer head: keep the verified code and offer the new one.
            Err(ReaderError::Changed) => Some(Notice {
                text: copy::changed_reading(noun, &short_rev(&ready.pull)).into(),
                action: Some(NoticeAction::LoadLatest),
            }),
            Err(_) => Some(Notice {
                text: copy::NEXT_PAGE_FAILED.into(),
                action: Some(NoticeAction::TryAgainPage),
            }),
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
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("Find in loaded changes"));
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
        let lines = state
            .files()
            .iter()
            .flat_map(|file| file.source_lines().map(|(_, text)| text.as_ref()));
        let previous = bar.current;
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
                // New code keeps the match in view when it still exists.
                bar.current = if reveal {
                    None
                } else {
                    previous.filter(|&at| at < bar.hits.len())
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
        ready.moved = true;
        ready
            .state
            .update(cx, |state, cx| state.scroll_to_line(position, cx));
        cx.notify();
    }

    /// The find bar's status: count, cap, no matches, or nothing.
    fn find_status(bar: &FindBar) -> Option<String> {
        find_status_text(bar.hits.len(), bar.truncated, bar.refused, bar.current)
    }

    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bar = self.find.as_ref()?;
        let theme = cx.theme();
        let status = Self::find_status(bar);
        let none = bar.hits.is_empty();
        Some(
            h_flex()
                .w_full()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .child(div().w(px(320.)).child(Input::new(&bar.input).small()))
                .children(status.map(|text| {
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(text)
                }))
                .child(div().flex_1())
                .child(
                    Button::new("reader-find-prev")
                        .small()
                        .ghost()
                        .label("Previous match")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step_match(false, cx))),
                )
                .child(
                    Button::new("reader-find-next")
                        .small()
                        .ghost()
                        .label("Next match")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _, cx| this.step_match(true, cx))),
                )
                .child(
                    Button::new("reader-find-close")
                        .small()
                        .ghost()
                        .label("Close")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                ),
        )
    }

    /// Collapse or expand every loaded file at once (R21). Files that show
    /// only their header stay folded; nothing is fetched.
    fn fold_loaded(&mut self, collapse: bool, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        ready.moved = true;
        let paths: Vec<SharedString> = ready
            .files
            .iter()
            .map(|file| file.path().clone())
            .filter(|path| {
                !ready
                    .index
                    .get(path.as_str())
                    .and_then(|&at| ready.entries.get(at))
                    .is_some_and(|entry| entry.note().is_some())
            })
            .collect();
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
        if self.narrow(window) {
            self.picker_open = true;
        }
        self.filter.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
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
            // Dismiss the topmost first: find bar, filter, picker, then the
            // reader.
            if in_find {
                self.close_find(window, cx);
            } else if in_filter || self.picker_open {
                self.picker_open = false;
                self.focus_code(window, cx);
                cx.notify();
            } else {
                cx.emit(ReaderEvent::Back);
            }
            cx.stop_propagation();
            return;
        }
        if !in_filter
            && !in_find
            && matches!(
                keystroke.key.as_str(),
                "up" | "down" | "pageup" | "pagedown" | "home" | "end" | "space"
            )
        {
            self.mark_moved();
        }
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
        let handled = match keystroke.key.as_str() {
            "[" => {
                self.step_change(false, cx);
                true
            }
            "]" => {
                self.step_change(true, cx);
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
        window.viewport_size().width < px(NARROW)
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (reference, title, branches) = match &self.body {
            Body::Ready(ready) => identity(&ready.pull),
            Body::Empty(pull) => identity(pull),
            _ => (
                format!("{}#{}", self.target.repo, self.target.number),
                self.target.title.clone(),
                None,
            ),
        };
        let mode = self.mode;
        h_flex()
            .w_full()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("reader-back")
                    .small()
                    .ghost()
                    .label("Back to board")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ReaderEvent::Back))),
            )
            .child(div().text_color(theme.muted_foreground).child(reference))
            // Title and branches sit together and give way in that order:
            // the title shrinks first, the branches keep a readable width,
            // and the spacer, not the title, takes what is left over.
            .child(div().min_w_0().truncate().child(title))
            .children(branches.map(|text| {
                div()
                    .flex_shrink_0()
                    .max_w(px(280.))
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .truncate()
                    .child(text)
            }))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("reader-unified")
                            .small()
                            .label("Unified")
                            .when(mode == DiffMode::Unified, |b| b.primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_mode(DiffMode::Unified, window, cx)
                            })),
                    )
                    .child(
                        Button::new("reader-split")
                            .small()
                            .label("Split")
                            .when(mode == DiffMode::Split, |b| b.primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_mode(DiffMode::Split, window, cx)
                            })),
                    ),
            )
            .child(
                Button::new("reader-reload")
                    .small()
                    .ghost()
                    .label("Reload changes")
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            )
            .child(
                Button::new("reader-browser")
                    .small()
                    .ghost()
                    .label("Open in browser")
                    .on_click(cx.listener(|this, _, _, cx| {
                        crate::open::open_web_url(cx, &this.target.url);
                    })),
            )
            .child({
                let view = cx.entity().downgrade();
                Button::new("reader-more")
                    .small()
                    .ghost()
                    .label("More")
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, cx| {
                        let bounds = view.upgrade().map(|v| v.read(cx).more_bounds(cx));
                        for entry in more::MORE {
                            let Some(item) = *entry else {
                                menu = menu.separator();
                                continue;
                            };
                            let view = view.clone();
                            let enabled = bounds.is_some_and(|b| more::enabled(item, b));
                            menu = menu.item(
                                PopupMenuItem::new(item.label())
                                    .disabled(!enabled)
                                    .on_click(move |_, window, cx| {
                                        let _ = view
                                            .update(cx, |this, cx| this.run_more(item, window, cx));
                                    }),
                            );
                        }
                        menu
                    })
            })
    }

    fn render_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let notice = self.notice.clone()?;
        let theme = cx.theme();
        let action = notice.action.map(|action| {
            let label = match action {
                NoticeAction::TryAgainPage => "Try again",
                NoticeAction::LoadLatest => "Load latest changes",
                NoticeAction::OpenInBrowser => "Open in browser",
            };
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
                }))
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

    fn render_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let theme = cx.theme();
        let shown = ready
            .entries
            .iter()
            .filter(|e| e.state == FileState::Shown)
            .count();
        // Against GitHub's own count, not what the pages delivered.
        let of = ready.pull.changed_files.max(ready.entries.len());
        let mut text = format!("{shown} of {of} files shown · {} lines", ready.used.lines);
        if ready.paged {
            text.push_str(&format!(" · {}", copy::files_loaded(ready.entries.len())));
        }
        let last = ready.entries.len().saturating_sub(1);
        Some(
            h_flex()
                .w_full()
                .gap_1()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_t_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    Button::new("reader-collapse-all")
                        .xsmall()
                        .ghost()
                        .label("Collapse loaded files")
                        .on_click(cx.listener(|this, _, _, cx| this.fold_loaded(true, cx))),
                )
                .child(
                    Button::new("reader-expand-all")
                        .xsmall()
                        .ghost()
                        .label("Expand loaded files")
                        .on_click(cx.listener(|this, _, _, cx| this.fold_loaded(false, cx))),
                )
                .child(
                    Button::new("reader-prev-change")
                        .xsmall()
                        .ghost()
                        .label("Previous change")
                        .on_click(cx.listener(|this, _, _, cx| this.step_change(false, cx))),
                )
                .child(
                    Button::new("reader-next-change")
                        .xsmall()
                        .ghost()
                        .label("Next change")
                        .on_click(cx.listener(|this, _, _, cx| this.step_change(true, cx))),
                )
                .child(
                    Button::new("reader-prev-file")
                        .xsmall()
                        .ghost()
                        .label("Previous file")
                        .disabled(ready.current == Some(0))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.step_file(false, window, cx)),
                        ),
                )
                .child(
                    Button::new("reader-next-file")
                        .xsmall()
                        .ghost()
                        .label("Next file")
                        .disabled(ready.current == Some(last))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.step_file(true, window, cx)),
                        ),
                ),
        )
    }

    /// The file rail (wide) or the picker's list (narrow): filter field and
    /// the filtered entries, the current one marked.
    fn render_files(&self, picker: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Body::Ready(ready) = &self.body else {
            return None;
        };
        let theme = cx.theme().clone();
        let rows = Rc::new(self.visible_rows());
        let entries = ready.entries.clone();
        let current = ready.current;
        let view = cx.entity().downgrade();
        let count = rows.len();
        let counts = Rc::new(self.review.counts());
        let list = if count == 0 {
            div()
                .p_3()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(files::no_match_text(&self.filter_text))
                .into_any_element()
        } else {
            uniform_list(
                "reader-files",
                count,
                move |range: Range<usize>, _window, cx| {
                    range
                        .filter_map(|row| {
                            let at = *rows.get(row)?;
                            let unresolved = counts.get(&entries[at].path).map(|c| c.0);
                            Some(file_row(
                                &entries[at],
                                at,
                                current == Some(at),
                                unresolved,
                                &view,
                                cx,
                            ))
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&self.rail_scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        let threads_nav = self.nav == threads::Nav::Threads;
        let tab =
            |id: &'static str, label: &'static str, nav: threads::Nav, cx: &mut Context<Self>| {
                // Selected draws the state; toggled is its accessible value.
                Button::new(id)
                    .xsmall()
                    .ghost()
                    .selected(self.nav == nav)
                    .toggled(self.nav == nav)
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.nav = nav;
                        if nav == threads::Nav::Files {
                            this.filter.update(cx, |input, cx| input.focus(window, cx));
                        }
                        cx.notify();
                    }))
            };
        let tabs = h_flex()
            .px_2()
            .pt_1()
            .gap_1()
            .child(tab("reader-nav-files", "Files", threads::Nav::Files, cx))
            .child(tab(
                "reader-nav-threads",
                "Threads",
                threads::Nav::Threads,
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
                    nav.child(
                        div()
                            .px_2()
                            .py_1p5()
                            .child(Input::new(&self.filter).small().cleanable(true)),
                    )
                    .child(list)
                })
                .when(threads_nav, |nav| nav.child(self.render_threads(cx)))
                .into_any_element(),
        )
    }

    fn render_diff(&self, ready: &Ready, cx: &mut Context<Self>) -> AnyElement {
        let split = self.mode == DiffMode::Split;
        let entries = ready.entries.clone();
        let index = ready.index.clone();
        let view = cx.entity().downgrade();
        let url: SharedString = self.target.url.clone().into();
        let kept: Rc<Vec<bool>> = Rc::new(
            entries
                .iter()
                .map(|e| ready.deferred.contains_key(&e.path))
                .collect(),
        );
        // Every match in the loaded code, the one last revealed stronger
        // and underlined (R18).
        let highlights = self.find.as_ref().map(|bar| {
            let theme = cx.theme();
            let (match_fill, active_fill) =
                (theme.warning.opacity(0.28), theme.warning.opacity(0.7));
            bar.hits
                .iter()
                .enumerate()
                .map(|(ix, (position, span))| {
                    let highlight = DiffSpanHighlight::new(position.clone(), span.clone());
                    if bar.current == Some(ix) {
                        highlight.with_background(active_fill).with_underline()
                    } else {
                        highlight.with_background(match_fill)
                    }
                })
                .collect::<Vec<_>>()
        });
        let counts = Rc::new(self.review.counts());
        let (annotations, cards) = self.annotations(cx);
        let card_view = view.clone();
        Diff::new(&ready.state)
            .span_highlights(highlights.unwrap_or_default())
            .syntax_highlight(SYNTAX)
            .soft_wrap(split)
            .sticky_header(true)
            .render_header(move |file, _window, cx| {
                header(file, &entries, &index, &kept, &counts, &view, &url, cx)
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _window, cx| {
                let card = match annotation.id() {
                    gpui::ElementId::Name(id) => cards.get(id),
                    _ => None,
                };
                match card {
                    Some(card) => threads::render_card(card, &card_view, cx),
                    None => div().into_any_element(),
                }
            })
            .size_full()
            .into_any_element()
    }
}

/// `owner/name#12`, the title, and `head → target`.
fn identity(pull: &PullIdentity) -> (String, String, Option<String>) {
    (
        pull.reference(),
        pull.title.clone(),
        Some(format!("{} → {}", pull.head_ref, pull.base_ref)),
    )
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

/// Widget paths of files that show only a header: held, withheld,
/// unsupported or metadata-only.
fn header_only_paths(entries: &[FileEntry]) -> Vec<SharedString> {
    entries
        .iter()
        .filter(|entry| entry.note().is_some())
        .map(|entry| SharedString::from(entry.path.clone()))
        .collect()
}

fn index_of(entries: &[FileEntry]) -> HashMap<SharedString, usize> {
    entries
        .iter()
        .enumerate()
        .map(|(ix, entry)| (SharedString::from(entry.path.clone()), ix))
        .collect()
}

fn file_row(
    entry: &FileEntry,
    at: usize,
    current: bool,
    unresolved: Option<usize>,
    view: &WeakEntity<ReaderView>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let name = files::short_name(&entry.path).to_owned();
    let dir = entry
        .path
        .strip_suffix(name.as_str())
        .unwrap_or("")
        .trim_end_matches('/')
        .to_owned();
    let view = view.clone();
    let muted = entry.state != FileState::Shown;
    let path: SharedString = entry.path.clone().into();
    h_flex()
        .id(("reader-file", at))
        .w_full()
        .gap_2()
        .px_3()
        .py_0p5()
        .text_sm()
        .cursor_pointer()
        .when(current, |row| row.bg(theme.accent))
        .hover(|row| row.bg(theme.list_hover))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(path.clone()).build(window, cx)
        })
        .on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.go_to_file(at, window, cx));
        })
        .child(
            div()
                .flex_none()
                .when(muted, |name| name.text_color(theme.muted_foreground))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(dir),
        )
        // "(1)": known unresolved threads on this file (R29).
        .children(unresolved.filter(|n| *n > 0).map(|n| {
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("({n})"))
        }))
        .into_any_element()
}

/// A file header: full path, former path, kind and counts, and when the
/// code is not shown, why, with Load file only where it can succeed and the
/// browser for the rest (R11, R20, R23).
#[allow(clippy::too_many_arguments)]
fn header(
    file: &DiffFile,
    entries: &[FileEntry],
    index: &HashMap<SharedString, usize>,
    kept: &[bool],
    counts: &HashMap<String, (usize, bool)>,
    view: &WeakEntity<ReaderView>,
    url: &SharedString,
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
            .label("Load file")
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.load_file(at, cx));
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
    v_flex()
        .w_full()
        .min_w_0()
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .child(entry.path.clone()),
                )
                .child(quiet(files::kind_label(entry.kind).to_owned()).flex_none())
                .child(quiet(files::counts_text(entry.additions, entry.deletions)).flex_none())
                // Known unresolved threads; nothing while unknown (R29).
                .children(
                    counts
                        .get(&entry.path)
                        .map(|&(n, exact)| quiet(review::unresolved_label(n, exact)).flex_none()),
                )
                .child(div().flex_1())
                .children(load)
                .children(browser),
        )
        .children(former.map(quiet))
        .children(note.map(quiet))
        .into_any_element()
}

impl Render for ReaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let narrow = self.narrow(window);
        let many = matches!(&self.body, Body::Ready(ready) if ready.entries.len() > 1);
        let body = match &self.body {
            Body::Loading => centered(copy::LOADING.into(), &theme).into_any_element(),
            Body::Failed(text, sign_in) => self.render_failed(text, *sign_in, cx),
            Body::Empty(_) => centered(copy::NO_FILE_CHANGES.into(), &theme).into_any_element(),
            Body::Ready(ready) => self.render_diff(ready, cx),
        };
        // One-file comparisons need no permanent rail (R14).
        let rail = if !narrow && many {
            self.render_files(false, cx)
        } else {
            None
        };
        let picker = if (narrow || !many) && self.picker_open {
            self.render_files(true, cx)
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
                .label("Files")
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
                    .label("Threads")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picker_open = true;
                        this.nav = threads::Nav::Threads;
                        cx.notify();
                    }))
            });
        let buttons = (files_button.is_some() || threads_button.is_some()).then(|| {
            h_flex()
                .px_3()
                .py_0p5()
                .gap_1()
                .children(files_button)
                .children(threads_button)
        });
        let notice = self.render_notice(cx);
        let status = self.render_status(cx);
        v_flex()
            .id("reader")
            .key_context("Reader")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_toolbar(cx))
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
                            // A press on the code or its scrollbar counts
                            // as moving the reader.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| this.mark_moved()),
                            )
                            .child(body),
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
                .label("Try again")
                .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
        };
        let url = self.target.url.clone();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p(px(24.))
            .text_color(theme.muted_foreground)
            .child(text.to_owned())
            .child(
                h_flex().gap_2().child(first).child(
                    Button::new("reader-failed-browser")
                        .small()
                        .ghost()
                        .label("Open in browser")
                        .on_click(move |_, _, cx| {
                            crate::open::open_web_url(cx, &url);
                        }),
                ),
            )
            .into_any_element()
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

/// Syntax colouring is off by default (spec §7); the never-shipped
/// `reader-syntax` (tree-sitter) and `reader-syntax-syntect` features turn it
/// on for the measurement.
const SYNTAX: bool = cfg!(any(
    feature = "reader-syntax",
    feature = "reader-syntax-syntect"
));

/// The ceilings this run applies. A measurement build may switch automatic
/// admission off with `PRMARMOT_READER_ADMISSION=hard`.
fn budget() -> Budget {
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
        // "First 1000 matches shown" already gives the count.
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
            Some("First 1000 matches shown")
        );
        assert_eq!(
            find_status_text(1000, true, None, Some(0)).as_deref(),
            Some("Match 1 of 1000 \u{b7} First 1000 matches shown")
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
