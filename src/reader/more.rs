//! The reader's More menu and its section of the shortcut sheet (spec §4,
//! the reader rows of the shortcuts table and the "Reader toolbar/More"
//! menu list). One list each, so the menu, the sheet and the tests agree.

use std::rc::Rc;
use std::sync::LazyLock;

use gpui::{px, App, Context, ParentElement, Styled, Window};
use gpui_base::ElementExt as _;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::ActiveTheme;
use prmarmot_core::reader::{copy, progress::Progress};

use super::{Body, Comments, ReaderEvent, ReaderView};

/// Fills More's menu from [`more_entries`]: a heading names its group and is
/// never chosen (the menu's arrow keys pass over it), and the menu scrolls
/// only where the window is too short for it, keeping 96 pt for the
/// toolbar and the menu's margins.
pub(crate) fn fill_menu(
    mut menu: PopupMenu,
    (fit, noun): (
        Option<super::toolbar::Fit>,
        prmarmot_core::provider::RequestNoun,
    ),
    state: impl Fn(MoreItem) -> (bool, bool),
    choose: impl Fn(MoreItem, &mut Window, &mut App) + Clone + 'static,
    recent: Option<Rc<super::MenuBuilder>>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let mut skip_separator = false;
    for entry in more_entries(fit.is_some()) {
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
        if fit.is_some_and(|fit| match item {
            MoreItem::Description => fit.description,
            MoreItem::Reload => fit.reload || fit.latest_in_footer,
            MoreItem::OpenInBrowser => fit.browser,
            _ => false,
        }) {
            continue;
        }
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

/// Shown means the code is available, not that the file was viewed. Even
/// equal counts don't establish coverage if the listing stopped at a cap.
pub fn footer_shown(progress: Progress, listed_all: bool) -> Option<String> {
    (!listed_all || progress.shown != progress.total)
        .then(|| format!("{} of {} files shown", progress.shown, progress.total))
}

pub fn footer_lines(lines: usize) -> String {
    format!("{} lines", grouped(lines))
}

/// What still fits after the controls, notices and Undo have their space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FooterFit {
    pub jump_back: bool,
    pub lines: bool,
}

/// Jump back gives way first (it is always in More), then the line count.
pub fn footer_fit(room: f32, lines: f32, jump_back: f32) -> FooterFit {
    FooterFit {
        lines: lines <= room,
        jump_back: jump_back > 0. && lines + jump_back <= room,
    }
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
    // At any width, also available in the toolbar.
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
    static MORE_LINES: LazyLock<String> =
        LazyLock::new(|| format!("{} (code focused)", copy::LOAD_UNCHANGED_LINES));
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
        (MORE_LINES.as_str(), "e"),
        (copy::FIND_FILE, "/"),
        (copy::FIND_IN_CHANGES, if mac { "⌘F" } else { "Ctrl+F" }),
        (super::FIND_OVERVIEW, if mac { "⌘F" } else { "Ctrl+F" }),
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
        let thread = |forward| self.thread_destination(&items, forward).is_some();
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
    fn the_footer_only_counts_files_when_coverage_is_incomplete() {
        let mut progress = Progress {
            total: 28,
            listed: 28,
            shown: 28,
            ..Default::default()
        };
        assert_eq!(footer_shown(progress, true), None);
        assert_eq!(
            footer_shown(progress, false).as_deref(),
            Some("28 of 28 files shown"),
            "a stopped listing is not complete"
        );
        progress.shown = 26;
        progress.held_back = 1;
        progress.cannot_show = 1;
        progress.viewed = 28;
        assert_eq!(
            footer_shown(progress, true).as_deref(),
            Some("26 of 28 files shown"),
            "even with all files viewed"
        );
        assert_eq!(footer_lines(12_006), "12,006 lines");
    }

    #[test]
    fn the_footer_fits_the_space_left_by_notices_and_steps() {
        let fit = |lines, jump_back| FooterFit { lines, jump_back };
        assert_eq!(footer_fit(150., 80., 70.), fit(true, true));
        assert_eq!(footer_fit(149., 80., 70.), fit(true, false));
        assert_eq!(footer_fit(80., 80., 0.), fit(true, false));
        assert_eq!(footer_fit(79., 80., 0.), fit(false, false));
        assert_eq!(footer_fit(-1., 80., 70.), fit(false, false));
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
        // Load unchanged lines (Oliver, 2026-12-23).
        assert!(mac.contains(&("Load unchanged lines (code focused)", "e")));
    }
}
