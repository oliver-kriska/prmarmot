//! The diff reader: one pull request's changes inside the board window,
//! read-only. Slice 1 of the build spec, the measurement build: open, show
//! Unified or Split on the toolkit's diff widget, Back releases everything.
//!
//! What it holds is released with the entity: the prepared diff, the file
//! list and the load task. A late result cannot install, because the task
//! that would install it is dropped with the view.

use std::sync::Arc;
use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled,
    Task, Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::diff::{Diff, DiffFile, DiffMode, DiffParseOptions, DiffState};
use gpui_component::{h_flex, v_flex, ActiveTheme, Sizable};
use prmarmot_core::github::diff::{self, ReaderError};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::{self, Admission, Budget, Measure, Used};
use prmarmot_core::reader::comparison::{append_sorted, ManifestFile, PullIdentity};
use prmarmot_core::reader::{copy, patch};

/// What the reader was opened for: enough to fetch it and to name it while
/// it loads.
#[derive(Debug, Clone)]
pub struct ReaderTarget {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
}

pub enum ReaderEvent {
    /// Leave for the board.
    Back,
}

/// One file the reader did not hand to the widget, and why.
#[derive(Debug, Clone)]
struct Held {
    path: String,
    admission: Admission,
}

/// Everything prepared off the main thread for one open.
struct Prepared {
    pull: PullIdentity,
    files: Vec<DiffFile>,
    held: Vec<Held>,
    total_files: usize,
    used: Used,
    unparsed: usize,
}

enum Body {
    Loading,
    Failed(String),
    Ready {
        pull: PullIdentity,
        state: Entity<DiffState>,
        held: Vec<Held>,
        total_files: usize,
        used: Used,
        unparsed: usize,
    },
    Empty(PullIdentity),
}

pub struct ReaderView {
    target: ReaderTarget,
    body: Body,
    mode: DiffMode,
    focus: FocusHandle,
    noun: &'static str,
    /// The open's fetch and preparation; dropping it abandons the result.
    _load: Option<Task<()>>,
    opened: Instant,
    /// A layout switch waiting for its frame, for the measurement.
    #[cfg(feature = "perf")]
    switch_started: Option<Instant>,
}

impl EventEmitter<ReaderEvent> for ReaderView {}

impl Focusable for ReaderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
        let load = {
            let repo = target.repo.clone();
            let number = target.number;
            let budget = budget();
            cx.spawn_in(window, async move |this, cx| {
                let prepared = cx
                    .background_spawn(
                        async move { prepare(provider.as_ref(), &repo, number, &budget) },
                    )
                    .await;
                let _ = this.update_in(cx, |this, window, cx| this.install(prepared, window, cx));
            })
        };
        Self {
            target,
            body: Body::Loading,
            mode,
            focus,
            noun,
            _load: Some(load),
            opened: Instant::now(),
            #[cfg(feature = "perf")]
            switch_started: None,
        }
    }

    pub fn mode(&self) -> DiffMode {
        self.mode
    }

    /// The prepared diff, for a measurement build to check it is released.
    #[cfg(feature = "perf")]
    pub fn diff_state(&self) -> Option<gpui::WeakEntity<DiffState>> {
        match &self.body {
            Body::Ready { state, .. } => Some(state.downgrade()),
            _ => None,
        }
    }

    fn install(
        &mut self,
        prepared: Result<Prepared, ReaderError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._load = None;
        self.body = match prepared {
            Err(error) => Body::Failed(copy::failure(&error, self.noun)),
            Ok(prepared) if prepared.total_files == 0 => Body::Empty(prepared.pull),
            Ok(prepared) => {
                let mode = self.mode;
                let files = prepared.files;
                let state = cx.new(|cx| DiffState::new(files, cx).with_mode(mode));
                state.focus_handle(cx).focus(window, cx);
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
                Body::Ready {
                    pull: prepared.pull,
                    state,
                    held: prepared.held,
                    total_files: prepared.total_files,
                    used: prepared.used,
                    unparsed: prepared.unparsed,
                }
            }
        };
        let _ = self.opened;
        cx.notify();
    }

    fn set_mode(&mut self, mode: DiffMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if let Body::Ready { state, .. } = &self.body {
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
            state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        let _ = window;
        cx.notify();
    }

    #[cfg(feature = "perf")]
    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.mode {
            DiffMode::Unified => DiffMode::Split,
            _ => DiffMode::Unified,
        };
        self.set_mode(next, window, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if keystroke.key == "escape" && !modifiers.modified() {
            cx.emit(ReaderEvent::Back);
            cx.stop_propagation();
            return;
        }
        // Measurement only: a key for the layout switch, since a posted
        // click is not a GPUI click.
        #[cfg(feature = "perf")]
        if keystroke.key == "\\" && !modifiers.modified() {
            self.toggle_mode(window, cx);
            cx.stop_propagation();
        }
        let _ = (window, modifiers);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (reference, title, branches) = match &self.body {
            Body::Ready { pull, .. } | Body::Empty(pull) => (
                pull.reference(),
                pull.title.clone(),
                Some(format!("{} → {}", pull.head_ref, pull.base_ref)),
            ),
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
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(branches.map(|text| {
                div()
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .child(text)
            }))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("reader-unified")
                            .small()
                            .label("Unified")
                            .when(mode == DiffMode::Unified, |b| b.primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_mode(DiffMode::Unified, window, cx)
                            })),
                    )
                    .child(
                        Button::new("reader-split")
                            .small()
                            .label("Split")
                            .when(mode == DiffMode::Split, |b| b.primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_mode(DiffMode::Split, window, cx)
                            })),
                    ),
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
    }

    fn render_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let Body::Ready {
            held,
            total_files,
            used,
            unparsed,
            ..
        } = &self.body
        else {
            return None;
        };
        let theme = cx.theme();
        let shown = total_files - held.len() - unparsed;
        let mut text = format!(
            "{shown} of {total_files} files shown · {} lines",
            used.lines
        );
        if !held.is_empty() {
            let reasons: Vec<String> = held
                .iter()
                .take(3)
                .map(|held| format!("{} ({})", held.path, reason(held.admission)))
                .collect();
            text.push_str(&format!(
                " · {} held back: {}",
                held.len(),
                reasons.join(", ")
            ));
            if held.len() > 3 {
                text.push_str(", …");
            }
        }
        if *unparsed > 0 {
            text.push_str(&format!(" · {unparsed} couldn’t be displayed"));
        }
        Some(
            div()
                .w_full()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .truncate()
                .child(text),
        )
    }
}

fn reason(admission: Admission) -> &'static str {
    match admission {
        Admission::Admit => "",
        Admission::Defer(deferred) => deferred.text(),
        Admission::Withhold(withheld) => withheld.text(),
    }
}

impl Render for ReaderView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let status = self.render_status(cx);
        let body = match &self.body {
            Body::Loading => centered(copy::LOADING.into(), &theme).into_any_element(),
            Body::Failed(text) => centered(text.clone().into(), &theme).into_any_element(),
            Body::Empty(_) => centered(copy::NO_FILE_CHANGES.into(), &theme).into_any_element(),
            Body::Ready { state, .. } => {
                let split = self.mode == DiffMode::Split;
                Diff::new(state)
                    .syntax_highlight(SYNTAX)
                    .soft_wrap(split)
                    .size_full()
                    .into_any_element()
            }
        };
        v_flex()
            .id("reader")
            .key_context("Reader")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_toolbar(cx))
            .children(status)
            .child(div().flex_1().min_h_0().child(body))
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
    Budget::DEFAULT
}

/// Fetch, measure, admit and parse, off the main thread. Only admitted
/// files are parsed; nothing held back reaches the widget.
fn prepare(
    provider: &dyn Provider,
    repo: &str,
    number: u64,
    budget: &Budget,
) -> Result<Prepared, ReaderError> {
    let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
        provider.get_text(path, query, accept, max)
    };
    let pull = diff::fetch_identity(&get, repo, number)?;
    let options = DiffParseOptions::new().truncated_hunks(true);
    let mut used = Used::default();
    let mut held = Vec::new();
    let mut files = Vec::new();
    let mut unparsed = 0;
    let mut admit = |path: &str, text: &str, decision: Admission| match decision {
        Admission::Admit => match DiffFile::parse_with(text, options) {
            Ok(parsed) => files.extend(parsed),
            Err(_) => unparsed += 1,
        },
        other => held.push(Held {
            path: path.to_owned(),
            admission: other,
        }),
    };
    match diff::fetch_whole(&get, &pull, admission::MAX_RESPONSE_BYTES) {
        Ok(text) => {
            let mut scanned = patch::scan(&text);
            // One order for the list and the stream: full path (spec R10).
            scanned.sort_by(|a, b| a.path.cmp(&b.path));
            let measures: Vec<Measure> = scanned.iter().map(Measure::of).collect();
            let decided = admission::admit_all(&measures, budget, &mut used);
            for (file, decision) in scanned.iter().zip(decided) {
                admit(&file.path, &text[file.range.clone()], decision);
            }
            drop(admit);
            Ok(Prepared {
                total_files: scanned.len(),
                pull,
                files,
                held,
                used,
                unparsed,
            })
        }
        Err(ReaderError::TooManyFiles) => {
            let mut list: Vec<ManifestFile> = Vec::new();
            for page in 1..=diff::last_manifest_page() {
                let got =
                    diff::fetch_manifest_page(&get, &pull, page, admission::MAX_RESPONSE_BYTES)?;
                let more = got.more;
                append_sorted(&mut list, got.files, |f| f.path.as_str());
                if !more {
                    break;
                }
            }
            for file in &list {
                let text = file.to_git_diff();
                let scanned = text.as_deref().map(patch::scan).unwrap_or_default();
                let measure = match scanned.first() {
                    Some(scanned) => Measure::of(scanned),
                    None => Measure {
                        path: &file.path,
                        bytes: 0,
                        lines: 0,
                        longest_line: 0,
                        binary: false,
                        patch_present: false,
                    },
                };
                let decision = admission::admit_all(&[measure], budget, &mut used)[0];
                admit(&file.path, text.as_deref().unwrap_or(""), decision);
            }
            drop(admit);
            Ok(Prepared {
                total_files: list.len(),
                pull,
                files,
                held,
                used,
                unparsed,
            })
        }
        Err(error) => Err(error),
    }
}
