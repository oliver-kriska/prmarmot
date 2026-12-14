//! The reader's More menu and its section of the shortcut sheet (spec §4,
//! the reader rows of the shortcuts table and the "Reader toolbar/More"
//! menu list). One list each, so the menu, the sheet and the tests agree.

use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{px, App, Context, ParentElement, Styled, Window};
use gpui_base::ElementExt as _;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::ActiveTheme;
use prmarmot_core::reader::copy;

use super::{threads, Body, Comments, ReaderEvent, ReaderView};

/// Fills More's menu from [`more_entries`]: a heading names its group and is
/// never chosen (the menu's arrow keys pass over it), and the menu scrolls
/// only where the window is too short for it, keeping 96 pt for the
/// toolbar and the menu's margins.
pub(crate) fn fill_menu(
    mut menu: PopupMenu,
    (narrow, noun): (bool, prmarmot_core::provider::RequestNoun),
    state: impl Fn(MoreItem) -> (bool, bool),
    choose: impl Fn(MoreItem, &mut Window, &mut App) + Clone + 'static,
    recent: Option<Rc<super::MenuBuilder>>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let mut skip_separator = false;
    for entry in more_entries(narrow) {
        let item = match entry {
            MoreEntry::Item(item) => item,
            MoreEntry::Separator => {
                if !std::mem::take(&mut skip_separator) {
                    menu = menu.separator();
                }
                continue;
            }
            // A group's name, never chosen (hub 1562 5a).
            MoreEntry::Heading(text) => {
                menu = menu.label(text);
                continue;
            }
            MoreEntry::RecentReads => {
                if let Some(recent) = recent.clone() {
                    menu = menu.submenu(copy::RECENT_READS, window, cx, move |menu, window, cx| {
                        recent(menu, window, cx)
                    });
                }
                continue;
            }
        };
        let (enabled, checked) = state(item);
        if item == MoreItem::Description && !enabled {
            continue;
        }
        // Open PR… is left out where it could never open anything, and
        // with it the separator it would leave doubled.
        if item == MoreItem::OpenPr && !enabled {
            skip_separator = true;
            continue;
        }
        let choose = choose.clone();
        let entry = match item {
            MoreItem::DoneReading => done_reading_item(noun),
            MoreItem::Description => PopupMenuItem::element(move |_, cx| {
                crate::app::chrome::hinted_label(item.label(), "i", cx)
                    .w_full()
                    .keep_text_selection("description-selection")
                    .children(crate::app::shots_probe("more-description"))
            })
            .accessibility_label(item.label()),
            _ => PopupMenuItem::new(item.label_for(noun)).checked(checked),
        };
        menu = menu.item(
            entry
                .disabled(!enabled)
                .on_click(move |_, window, cx| choose(item, window, cx)),
        );
    }
    // The headings add two lines: at the window's least height the menu
    // scrolls to its last item rather than run off the window.
    let room = window.viewport_size().height - px(MORE_MARGIN);
    menu.scrollable(true).max_h(room).min_w(px(MORE_MIN_WIDTH))
}

/// Done reading in More: the command, and under it in small muted type
/// what it does and keeps (design). The row is named "Done reading".
fn done_reading_item(noun: prmarmot_core::provider::RequestNoun) -> PopupMenuItem {
    let description = gpui::SharedString::from(copy::done_reading_description(noun));
    PopupMenuItem::element(move |_, cx| {
        // The description wraps inside the width the other commands give
        // the menu and never widens it: no width of its own, the row's
        // at least.
        gpui_component::v_flex()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .py_1()
            .children(crate::app::shots_probe("more-done-reading"))
            .child(copy::DONE_READING)
            .child(
                gpui::div()
                    .w(px(0.))
                    .min_w_full()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(description.clone()),
            )
    })
    .accessibility_label(copy::DONE_READING)
}

/// More's least width: Done reading's description takes two lines under
/// it rather than four, the commands' own width being about 190 pt.
pub(crate) const MORE_MIN_WIDTH: f32 = 272.;

/// What More leaves of the window's height: the toolbar above it and the
/// menu's margins.
pub(crate) const MORE_MARGIN: f32 = 96.;

/// A More menu entry. Back to board, Unified and Split stay on the toolbar
/// itself; everything else the spec lists for More is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoreItem {
    FindFile,
    FindInChanges,
    PreviousChange,
    NextChange,
    PreviousFile,
    NextFile,
    PreviousThread,
    NextThread,
    JumpBack,
    CollapseLoaded,
    ExpandLoaded,
    ExpandComments,
    CollapseComments,
    HideComments,
    Description,
    Reload,
    OpenInBrowser,
    /// Settings, at Reading changes (hub 1198 #5).
    ReadingSettings,
    /// Open PR… beside Recent reads (hub 1411, Task 4).
    OpenPr,
    Shortcuts,
    /// Back to the board, out of Continue and Recent reads.
    DoneReading,
}

/// One line of More.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoreEntry {
    Item(MoreItem),
    /// A group's name: drawn, never chosen, skipped by the arrow keys.
    Heading(&'static str),
    Separator,
    /// The Recent reads submenu, where the window has any (narrow only: wide,
    /// it is on the toolbar).
    RecentReads,
}

/// The headings of More's two groups of choices (Amp, hub 1562 5a):
/// core's, the same as the iPad's More → Navigate and More → Comments.
pub const NAVIGATE: &str = copy::NAVIGATE;
pub const COMMENTS: &str = copy::SETTINGS_COMMENTS;

/// More in order for the window's width (Amp, hub 1562 5a/5b): Find; the
/// steps under Navigate; the comment modes under Comments; the file folds;
/// Open PR… (narrow, beside Reload, Open in browser and Recent reads, which
/// leave the toolbar for More); and Reading settings… and Keyboard
/// shortcuts last.
pub fn more_entries(narrow: bool) -> Vec<MoreEntry> {
    let mut entries = MORE.to_vec();
    let at = entries
        .iter()
        .position(|entry| *entry == MoreEntry::Item(MoreItem::OpenPr))
        .unwrap_or(entries.len());
    if narrow {
        entries.splice(
            at..at,
            [
                MoreEntry::Item(MoreItem::Description),
                MoreEntry::Item(MoreItem::Reload),
                MoreEntry::Item(MoreItem::OpenInBrowser),
                MoreEntry::RecentReads,
            ],
        );
    }
    entries
}

/// More's items in order, without its headings, separators and submenu.
#[cfg(test)]
fn items(entries: &[MoreEntry]) -> Vec<MoreItem> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            MoreEntry::Item(item) => Some(*item),
            _ => None,
        })
        .collect()
}

/// Whether an entry carries a check: the comments mode in force.
pub fn checked(item: MoreItem, bounds: Bounds) -> bool {
    match item {
        MoreItem::ExpandComments => bounds.comments == Comments::Expanded,
        MoreItem::CollapseComments => bounds.comments == Comments::Collapsed,
        MoreItem::HideComments => bounds.comments == Comments::Hidden,
        _ => false,
    }
}

/// What the footer counts.
#[derive(Debug, Clone, Copy)]
pub struct Footer {
    pub shown: usize,
    /// GitHub's own count of changed files.
    pub of: usize,
    pub lines: usize,
}

/// "91 of 93 files shown · 12,006 lines · 2 of 93 viewed" (design 1169 #6);
/// narrow drops the line count. The footer draws its parts apart.
#[cfg(test)]
pub fn footer_text(
    footer: Footer,
    progress: &prmarmot_core::reader::progress::Progress,
    narrow: bool,
) -> String {
    let mut parts = vec![footer_shown(footer)];
    parts.extend(footer_rest(footer, narrow));
    parts.extend(footer_progress(progress, FooterFit::WHOLE).0);
    parts.join(" \u{b7} ")
}

/// What a footer fit is decided from: widths in points, measured with the
/// footer's own font and gaps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FooterWidths {
    /// The room the footer has, its padding taken off.
    pub available: f32,
    /// What never gives way: the shown count (with Load remaining files),
    /// Comments hidden with Show, the Previous / Next steps, their gaps.
    pub fixed: f32,
    /// Jump back with its gap, only on a trip through threads.
    pub jump_back: f32,
    /// "· 12,006 lines" with its gap; 0 when there is none.
    pub lines: f32,
    /// The 84 × 4 track with its gap; 0 while pages remain.
    pub bar: f32,
    /// "2 of 6 viewed" and "2/6 viewed", with their gap.
    pub count: f32,
    pub count_short: f32,
    /// Done reading with its gap.
    pub done: f32,
    /// The footer's notice and its Undo, while one is up.
    pub notice: Option<f32>,
}

/// What the footer keeps at its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FooterFit {
    pub jump_back: bool,
    /// The line count.
    pub lines: bool,
    /// The 84 × 4 track.
    pub bar: bool,
    /// The count beside it; it gives way only to the footer's notice.
    pub count: bool,
    /// "2/6 viewed" for "2 of 6 viewed".
    pub short: bool,
    /// Done reading beside the count (it stays in More either way).
    pub done: bool,
}

impl FooterFit {
    /// Everything, at full length.
    pub const WHOLE: FooterFit = FooterFit {
        jump_back: true,
        lines: true,
        bar: true,
        count: true,
        short: false,
        done: true,
    };
}

/// The order things give way in (design), measured, never at a fixed
/// width: Jump back, the line count, the track, the count's long form, then
/// (only while the footer's notice is up) the count, and Done reading
/// last. The steps never give way; the notice's words cut at their end
/// only when nothing else is left to give.
pub fn footer_fit(widths: FooterWidths) -> FooterFit {
    let used = |fit: &FooterFit| {
        let count = if !fit.count {
            0.
        } else if fit.short {
            widths.count_short
        } else {
            widths.count
        };
        widths.fixed
            + if fit.jump_back { widths.jump_back } else { 0. }
            + if fit.lines { widths.lines } else { 0. }
            + if fit.bar && fit.count { widths.bar } else { 0. }
            + count
            + if fit.done { widths.done } else { 0. }
            + widths.notice.unwrap_or(0.)
    };
    let mut fit = FooterFit {
        jump_back: widths.jump_back > 0.,
        lines: widths.lines > 0.,
        ..FooterFit::WHOLE
    };
    let noticed = widths.notice.is_some();
    let steps: [fn(&mut FooterFit, bool); 6] = [
        |fit, _| fit.jump_back = false,
        |fit, _| fit.lines = false,
        |fit, _| fit.bar = false,
        |fit, _| fit.short = true,
        |fit, noticed| {
            if noticed {
                fit.count = false;
                fit.bar = false;
            }
        },
        |fit, _| fit.done = false,
    ];
    for step in steps {
        if used(&fit) <= widths.available {
            break;
        }
        step(&mut fit, noticed);
    }
    fit
}

/// The footer's progress: its words while the count is drawn, and the
/// bar's fill when a bar is drawn (never while pages remain: the share of
/// an unknown whole is not drawn; core's `Progress::fraction`).
pub fn footer_progress(
    progress: &prmarmot_core::reader::progress::Progress,
    fit: FooterFit,
) -> (Option<String>, Option<f32>) {
    if !fit.count {
        return (None, None);
    }
    let text = if fit.short {
        progress.short_text()
    } else {
        progress.viewed_text()
    };
    (Some(text), progress.fraction().filter(|_| fit.bar))
}

/// The progress of `viewed` among `listed` of `total` files (tests).
#[cfg(test)]
fn progress_of(
    viewed: usize,
    listed: usize,
    total: usize,
) -> prmarmot_core::reader::progress::Progress {
    prmarmot_core::reader::progress::Progress {
        viewed,
        total,
        listed,
        ..Default::default()
    }
}

/// The footer's first part, "91 of 93 files shown": Load remaining files
/// stands beside it (Amp's review), so it is drawn on its own.
pub fn footer_shown(footer: Footer) -> String {
    format!("{} of {} files shown", footer.shown, footer.of)
}

/// The footer's parts after the shown count and before its progress
/// ([`footer_progress`], drawn apart with its bar).
pub fn footer_rest(footer: Footer, narrow: bool) -> Vec<String> {
    let mut parts = Vec::new();
    if !narrow {
        parts.push(format!("{} lines", grouped(footer.lines)));
    }
    parts
}

/// 12006 → "12,006".
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The menu in order, wide; narrow adds its group before Open PR….
const MORE: &[MoreEntry] = &[
    MoreEntry::Item(MoreItem::FindFile),
    MoreEntry::Item(MoreItem::FindInChanges),
    MoreEntry::Separator,
    MoreEntry::Heading(NAVIGATE),
    MoreEntry::Item(MoreItem::PreviousFile),
    MoreEntry::Item(MoreItem::NextFile),
    MoreEntry::Item(MoreItem::PreviousChange),
    MoreEntry::Item(MoreItem::NextChange),
    MoreEntry::Item(MoreItem::PreviousThread),
    MoreEntry::Item(MoreItem::NextThread),
    MoreEntry::Item(MoreItem::JumpBack),
    MoreEntry::Separator,
    // Comments (this visit): one checked.
    MoreEntry::Heading(COMMENTS),
    MoreEntry::Item(MoreItem::ExpandComments),
    MoreEntry::Item(MoreItem::CollapseComments),
    MoreEntry::Item(MoreItem::HideComments),
    MoreEntry::Separator,
    MoreEntry::Item(MoreItem::CollapseLoaded),
    MoreEntry::Item(MoreItem::ExpandLoaded),
    MoreEntry::Separator,
    // Hub 1411 Task 4: Open PR… beside Recent reads (and, narrow, Reload).
    MoreEntry::Item(MoreItem::OpenPr),
    MoreEntry::Separator,
    // At any width, beside the footer's progress where it fits too.
    MoreEntry::Item(MoreItem::DoneReading),
    MoreEntry::Separator,
    MoreEntry::Item(MoreItem::ReadingSettings),
    MoreEntry::Item(MoreItem::Shortcuts),
];

impl MoreItem {
    /// The spec's exact wording (§5, reader chrome rows).
    pub fn label(self) -> &'static str {
        match self {
            Self::FindFile => copy::FIND_FILE,
            Self::FindInChanges => copy::FIND_IN_CHANGES,
            Self::PreviousChange => copy::PREVIOUS_CHANGE,
            Self::NextChange => copy::NEXT_CHANGE,
            Self::PreviousFile => copy::PREVIOUS_FILE,
            Self::NextFile => copy::NEXT_FILE,
            Self::PreviousThread => copy::PREVIOUS_THREAD,
            Self::NextThread => copy::NEXT_THREAD,
            Self::JumpBack => copy::JUMP_BACK,
            Self::CollapseLoaded => copy::COLLAPSE_LOADED_FILES,
            Self::ExpandLoaded => copy::EXPAND_LOADED_FILES,
            Self::ExpandComments => copy::EXPAND_ALL_COMMENTS,
            Self::CollapseComments => copy::COLLAPSE_ALL_COMMENTS,
            Self::HideComments => copy::HIDE_ALL_COMMENTS,
            Self::Description => prmarmot_core::reader::description::DESCRIPTION,
            Self::Reload => copy::RELOAD_CHANGES,
            Self::OpenInBrowser => copy::OPEN_IN_BROWSER,
            Self::ReadingSettings => copy::READING_SETTINGS,
            Self::OpenPr => copy::OPEN_PR,
            Self::Shortcuts => "Keyboard shortcuts",
            Self::DoneReading => copy::DONE_READING,
        }
    }

    /// [`Self::label`], with Open PR… in the provider's noun.
    pub fn label_for(self, noun: prmarmot_core::provider::RequestNoun) -> &'static str {
        match self {
            Self::OpenPr => copy::open_request(noun),
            other => other.label(),
        }
    }
}

/// The footer's steps for the list beside the code: changes and files with
/// Files, threads with Threads (1162). Folding loaded files lives in More.
pub fn footer_items(threads: bool, narrow: bool) -> &'static [MoreItem] {
    use MoreItem::*;
    match (threads, narrow) {
        (false, false) => &[PreviousFile, NextFile, PreviousChange, NextChange],
        (true, false) => &[PreviousFile, NextFile, PreviousThread, NextThread],
        (false, true) => &[PreviousChange, NextChange],
        (true, true) => &[PreviousThread, NextThread],
    }
}

/// The reader's rows of the shortcut sheet: only keys the reader handles
/// today. Keys as typed (Amp, hub 1364): a bare letter in lowercase, Shift
/// spelled out as `Shift+`, never a capital to mean Shift; ⌘ stays on macOS,
/// `Ctrl+` elsewhere.
pub fn shortcut_lines(
    mac: bool,
    noun: prmarmot_core::provider::RequestNoun,
) -> Vec<(&'static str, &'static str)> {
    // Each pair is core's two labels, composed once for the process.
    static CHANGES: LazyLock<String> =
        LazyLock::new(|| step_pair(copy::PREVIOUS_CHANGE, copy::NEXT_CHANGE));
    static FILES: LazyLock<String> =
        LazyLock::new(|| step_pair(copy::PREVIOUS_FILE, copy::NEXT_FILE));
    static THREADS: LazyLock<String> =
        LazyLock::new(|| step_pair(copy::PREVIOUS_THREAD, copy::NEXT_THREAD));
    vec![
        (CHANGES.as_str(), "[ / ]"),
        (FILES.as_str(), ", / ."),
        (THREADS.as_str(), "Shift+P / Shift+N"),
        ("Jump back after a thread", if mac { "⌘[" } else { "Alt+←" }),
        (
            "Previous / next stack layer, or branch-tree parent / child",
            "p / n",
        ),
        ("Toggle Viewed (code focused)", "v"),
        (copy::FIND_FILE, "/"),
        (copy::FIND_IN_CHANGES, if mac { "⌘F" } else { "Ctrl+F" }),
        ("Next / previous match (in Find)", "Enter / Shift+Enter"),
        (copy::RELOAD_CHANGES, if mac { "⌘R" } else { "Ctrl+R" }),
        (copy::open_request(noun), if mac { "⌘O" } else { "Ctrl+O" }),
        ("Close find, the picker, or the reader", "Esc"),
    ]
}

/// "Previous change / Next change": a sheet line naming two steps.
fn step_pair(previous: &str, next: &str) -> String {
    format!("{previous} / {next}")
}

/// Where the reader stands, for which More entries can do anything: whether
/// the code is in, and whether a file or a thread lies back and ahead.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub ready: bool,
    pub descriptions: bool,
    /// Open PR… opens this provider's requests (`Provider::opens_links`).
    pub links: bool,
    pub files: (bool, bool),
    pub threads: (bool, bool),
    pub jump_back: bool,
    pub comments: Comments,
}

/// Whether an entry would do something now. A direction at its bound is
/// disabled rather than silently doing nothing. Changes stay offered: the
/// widget says nothing about where the next change is until it moves, and
/// the reader names the wrap when it happens.
pub fn enabled(item: MoreItem, bounds: Bounds) -> bool {
    match item {
        MoreItem::ReadingSettings
        | MoreItem::Reload
        | MoreItem::OpenInBrowser
        | MoreItem::Shortcuts
        | MoreItem::DoneReading => true,
        MoreItem::Description => bounds.descriptions,
        MoreItem::OpenPr => bounds.links,
        MoreItem::FindFile
        | MoreItem::FindInChanges
        | MoreItem::PreviousChange
        | MoreItem::NextChange
        | MoreItem::CollapseLoaded
        | MoreItem::ExpandLoaded
        | MoreItem::ExpandComments
        | MoreItem::CollapseComments
        | MoreItem::HideComments => bounds.ready,
        MoreItem::PreviousFile => bounds.ready && bounds.files.0,
        MoreItem::NextFile => bounds.ready && bounds.files.1,
        MoreItem::PreviousThread => bounds.threads.0,
        MoreItem::NextThread => bounds.threads.1,
        MoreItem::JumpBack => bounds.jump_back,
    }
}

impl ReaderView {
    /// The reader's bounds for the More menu, read when it opens.
    pub(super) fn more_bounds(&self, cx: &App) -> Bounds {
        let (ready, files, jump_back) = match &self.body {
            Body::Ready(ready) => {
                let step = |forward| self.file_destination(ready, forward).is_some();
                (
                    true,
                    (step(false), step(true)),
                    ready.jump_target().is_some(),
                )
            }
            _ => (false, (false, false), false),
        };
        let items = self.thread_items(cx);
        let current = self.review.current.as_deref();
        let thread = |forward| threads::step(&items, current, forward).is_some();
        Bounds {
            ready,
            descriptions: self.provider.reads_descriptions(),
            links: self.provider.opens_links(),
            files,
            threads: (thread(false), thread(true)),
            jump_back,
            comments: self.review.folds.mode,
        }
    }

    pub(super) fn run_more(&mut self, item: MoreItem, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            MoreItem::FindFile => self.open_filter(window, cx),
            MoreItem::FindInChanges => self.open_find(window, cx),
            MoreItem::PreviousChange | MoreItem::NextChange => {
                self.step_change(item == MoreItem::NextChange, window, cx)
            }
            MoreItem::PreviousFile | MoreItem::NextFile => {
                self.step_file(item == MoreItem::NextFile, window, cx)
            }
            MoreItem::PreviousThread | MoreItem::NextThread => {
                self.step_thread(item == MoreItem::NextThread, window, cx)
            }
            MoreItem::JumpBack => self.jump_back(window, cx),
            MoreItem::CollapseLoaded | MoreItem::ExpandLoaded => {
                self.fold_loaded(item == MoreItem::CollapseLoaded, cx)
            }
            MoreItem::ExpandComments => self.set_comments(super::Comments::Expanded, window, cx),
            MoreItem::CollapseComments => self.set_comments(super::Comments::Collapsed, window, cx),
            MoreItem::HideComments => self.set_comments(super::Comments::Hidden, window, cx),
            MoreItem::Description => cx.emit(ReaderEvent::ShowDescription),
            MoreItem::Reload => self.reload(window, cx),
            MoreItem::OpenInBrowser => {
                crate::open::open_web_url(cx, &self.target.url);
            }
            MoreItem::ReadingSettings => {
                cx.emit(ReaderEvent::ReadingSettings(self.more_focus.clone()))
            }
            MoreItem::OpenPr => cx.emit(ReaderEvent::OpenPr),
            MoreItem::Shortcuts => cx.emit(ReaderEvent::ShowShortcuts),
            MoreItem::DoneReading => self.finish_review(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_steps_through_what_the_list_beside_it_lists() {
        use MoreItem::*;
        assert_eq!(
            footer_items(false, false),
            [PreviousFile, NextFile, PreviousChange, NextChange]
        );
        assert_eq!(
            footer_items(true, false),
            [PreviousFile, NextFile, PreviousThread, NextThread]
        );
        // Narrow: only the labelled pair of the list beside the code.
        assert_eq!(footer_items(false, true), [PreviousChange, NextChange]);
        assert_eq!(footer_items(true, true), [PreviousThread, NextThread]);
    }

    #[test]
    fn a_direction_is_disabled_at_its_bound() {
        let middle = Bounds {
            ready: true,
            descriptions: true,
            links: true,
            files: (true, true),
            threads: (true, true),
            jump_back: true,
            comments: Comments::Expanded,
        };
        assert!(items(&more_entries(true))
            .into_iter()
            .all(|item| enabled(item, middle)));
        // Open PR… only where the provider's links open.
        let no_links = Bounds {
            links: false,
            ..middle
        };
        assert!(!enabled(MoreItem::OpenPr, no_links));
        assert!(enabled(MoreItem::OpenInBrowser, no_links));
        assert!(!enabled(
            MoreItem::Description,
            Bounds {
                descriptions: false,
                ..middle
            }
        ));
        let first = Bounds {
            files: (false, true),
            threads: (false, true),
            ..middle
        };
        assert!(!enabled(MoreItem::PreviousFile, first));
        assert!(enabled(MoreItem::NextFile, first));
        assert!(!enabled(MoreItem::PreviousThread, first));
        assert!(enabled(MoreItem::NextThread, first));
        let last = Bounds {
            files: (true, false),
            threads: (true, false),
            ..middle
        };
        assert!(enabled(MoreItem::PreviousFile, last));
        assert!(!enabled(MoreItem::NextFile, last));
        assert!(!enabled(MoreItem::NextThread, last));
        // Before the code is in, only what works without it is offered.
        let loading = Bounds {
            ready: false,
            descriptions: true,
            links: true,
            files: (false, false),
            threads: (false, false),
            jump_back: false,
            comments: Comments::Expanded,
        };
        let offered: Vec<&str> = items(&more_entries(true))
            .into_iter()
            .filter(|&item| enabled(item, loading))
            .map(|item| item.label())
            .collect();
        assert_eq!(
            offered,
            [
                "Description",
                "Reload changes",
                "Open in browser",
                "Open PR\u{2026}",
                "Done reading",
                "Reading settings\u{2026}",
                "Keyboard shortcuts"
            ]
        );
    }

    #[test]
    fn more_lists_the_spec_entries_once_in_order() {
        let labels = |narrow| -> Vec<&str> {
            more_entries(narrow)
                .iter()
                .map(|entry| match entry {
                    MoreEntry::Item(item) => item.label(),
                    MoreEntry::Heading(text) => text,
                    MoreEntry::RecentReads => "Recent reads >",
                    MoreEntry::Separator => "--",
                })
                .collect()
        };
        // Design 1169 #6: Find, Navigate, Comments, file folds, Shortcuts.
        // Hub 1203 B: Files and Threads are labelled controls at every
        // width, so More does not repeat them. Hub 1562 5a: the steps and
        // the comment modes under headings, in the same menu; 5b: Open PR…
        // beside Recent reads and Reload, then Reading settings… and
        // Keyboard shortcuts last.
        let head = [
            "Find file by path",
            "Find in loaded changes",
            "--",
            "Navigate",
            "Previous file",
            "Next file",
            "Previous change",
            "Next change",
            "Previous thread",
            "Next thread",
            "Jump back",
            "--",
            "Comments",
            "Expand all comments",
            "Collapse all comments",
            "Hide all comments",
            "--",
            "Collapse loaded files",
            "Expand loaded files",
            "--",
        ];
        let tail = [
            "Open PR\u{2026}",
            "--",
            "Done reading",
            "--",
            "Reading settings\u{2026}",
            "Keyboard shortcuts",
        ];
        assert_eq!(labels(false), [&head[..], &tail[..]].concat());
        // Narrow: the request actions move in beside Open PR….
        let narrow = [
            &head[..],
            &[
                "Description",
                "Reload changes",
                "Open in browser",
                "Recent reads >",
            ][..],
            &tail[..],
        ]
        .concat();
        assert_eq!(labels(true), narrow);
        for list in [more_entries(false), more_entries(true)] {
            // No separator at either end or twice in a row; a heading always
            // heads something.
            assert!(!matches!(list.first(), Some(MoreEntry::Separator)));
            assert!(!matches!(list.last(), Some(MoreEntry::Separator)));
            assert!(list.windows(2).all(|pair| !matches!(
                pair,
                [MoreEntry::Separator, MoreEntry::Separator]
                    | [MoreEntry::Heading(_), MoreEntry::Separator]
                    | [MoreEntry::Heading(_), MoreEntry::Heading(_)]
            )));
        }
    }

    #[test]
    fn the_active_comments_mode_is_checked() {
        let bounds = Bounds {
            ready: true,
            descriptions: true,
            links: true,
            files: (true, true),
            threads: (true, true),
            jump_back: false,
            comments: Comments::Collapsed,
        };
        assert!(checked(MoreItem::CollapseComments, bounds));
        assert!(!checked(MoreItem::ExpandComments, bounds));
        assert!(!checked(MoreItem::NextFile, bounds));
    }

    #[test]
    fn the_footer_says_coverage_and_viewed_and_drops_lines_when_narrow() {
        let full = Footer {
            shown: 91,
            of: 93,
            lines: 12_006,
        };
        let listed = progress_of(2, 93, 93);
        assert_eq!(
            footer_text(full, &listed, false),
            "91 of 93 files shown \u{b7} 12,006 lines \u{b7} 2 of 93 viewed"
        );
        assert_eq!(
            footer_text(full, &listed, true),
            "91 of 93 files shown \u{b7} 2 of 93 viewed"
        );
        // While the list is still coming: counted among the files listed.
        assert_eq!(
            footer_text(full, &progress_of(2, 40, 93), true),
            "91 of 93 files shown \u{b7} 2 viewed among 40 loaded"
        );
    }

    /// Design: one bar beside the count with Done reading, never for an
    /// unknown whole; "All 6 files viewed" fills the bar. Jump back goes
    /// first, then the line count, then the track, then the count shortens,
    /// then Done reading leaves; the steps never. The footer's notice may
    /// take the count's place, never the steps'.
    #[test]
    fn the_footer_progress_gives_way_in_order() {
        let six = |viewed, listed| progress_of(viewed, listed, 6);
        let widths = FooterWidths {
            available: 1000.,
            fixed: 400.,
            jump_back: 80.,
            lines: 80.,
            bar: 92.,
            count: 90.,
            count_short: 70.,
            done: 90.,
            notice: None,
        };
        let at = |available| {
            footer_fit(FooterWidths {
                available,
                ..widths
            })
        };
        let fit = |lines, bar, short, done| FooterFit {
            jump_back: false,
            lines,
            bar,
            count: true,
            short,
            done,
        };
        assert_eq!(at(832.), FooterFit::WHOLE);
        assert_eq!(at(831.), fit(true, true, false, true));
        assert_eq!(at(751.), fit(false, true, false, true));
        assert_eq!(at(671.), fit(false, false, false, true));
        assert_eq!(at(570.), fit(false, false, true, true));
        assert_eq!(at(559.), fit(false, false, true, false));
        // Too narrow even then: the steps stay; nothing else is left.
        assert_eq!(at(300.), fit(false, false, true, false));
        // The notice up: the count goes before Done reading.
        let noticed = |available| {
            footer_fit(FooterWidths {
                available,
                notice: Some(150.),
                ..widths
            })
        };
        assert_eq!(noticed(900.), fit(false, true, false, true));
        let without_count = FooterFit {
            jump_back: false,
            lines: false,
            bar: false,
            count: false,
            short: true,
            done: true,
        };
        assert_eq!(noticed(650.), without_count);
        assert_eq!(
            noticed(600.),
            FooterFit {
                done: false,
                ..without_count
            }
        );
        let (text, fill) = footer_progress(&six(2, 6), FooterFit::WHOLE);
        assert_eq!(text.as_deref(), Some("2 of 6 viewed"));
        assert!((fill.unwrap() - 2. / 6.).abs() < 1e-6);
        assert_eq!(
            footer_progress(&six(2, 6), at(570.)),
            (Some("2/6 viewed".to_owned()), None)
        );
        assert_eq!(
            footer_progress(&six(6, 6), FooterFit::WHOLE),
            (Some("All 6 files viewed".to_owned()), Some(1.))
        );
        assert_eq!(footer_progress(&six(2, 6), without_count), (None, None));
        // Pages still to come: the sentence as before, no bar.
        assert_eq!(
            footer_progress(&six(2, 4), FooterFit::WHOLE),
            (Some("2 viewed among 4 loaded".to_owned()), None)
        );
        assert_eq!(
            footer_progress(&six(2, 4), at(570.)),
            (Some("2 viewed among 4 loaded".to_owned()), None)
        );
    }

    #[test]
    fn the_sheet_names_the_platform_modifier_and_the_layer_keys() {
        let mac = shortcut_lines(true, prmarmot_core::provider::RequestNoun::Pull);
        let other = shortcut_lines(false, prmarmot_core::provider::RequestNoun::Pull);
        // The provider owns the noun: Open MR… on a merge request's reader.
        let merge = shortcut_lines(true, prmarmot_core::provider::RequestNoun::Merge);
        assert!(merge.contains(&("Open MR\u{2026}", "⌘O")));
        assert_eq!(
            MoreItem::OpenPr.label_for(prmarmot_core::provider::RequestNoun::Merge),
            "Open MR\u{2026}"
        );
        assert_eq!(
            MoreItem::Reload.label_for(prmarmot_core::provider::RequestNoun::Merge),
            MoreItem::Reload.label()
        );
        assert!(mac.contains(&("Find in loaded changes", "⌘F")));
        assert!(mac.contains(&("Jump back after a thread", "⌘[")));
        assert!(other.contains(&("Jump back after a thread", "Alt+←")));
        assert!(other.contains(&("Find in loaded changes", "Ctrl+F")));
        assert!(other.contains(&("Reload changes", "Ctrl+R")));
        assert!(!other.iter().any(|(_, keys)| keys.contains('⌘')));
        // Stack layers and branch-tree steps (`p` / `n`) are built: taught
        // (R56, matrix finding).
        assert!(mac.contains(&(
            "Previous / next stack layer, or branch-tree parent / child",
            "p / n"
        )));
        // Viewed marks (Oliver, 2026-12-09).
        assert!(mac.contains(&("Toggle Viewed (code focused)", "v")));
    }
}
