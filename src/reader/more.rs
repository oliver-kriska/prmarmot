//! The reader's More menu and its section of the shortcut sheet (spec §4,
//! the reader rows of the shortcuts table and the "Reader toolbar/More"
//! menu list). One list each, so the menu, the sheet and the tests agree.

use gpui::{App, Context, Window};
use prmarmot_core::reader::{copy, files};

use super::{threads, Body, Comments, ReaderEvent, ReaderView};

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
    CollapseLoaded,
    ExpandLoaded,
    ExpandComments,
    CollapseComments,
    HideComments,
    Reload,
    OpenInBrowser,
    /// Settings, at Reading changes (hub 1198 #5).
    ReadingSettings,
    /// Open PR… beside Recent reads (hub 1411, Task 4).
    OpenPr,
    Shortcuts,
}

/// More in order for the window's width; `None` draws a separator.
pub fn more_entries(narrow: bool) -> Vec<Option<MoreItem>> {
    let mut entries = MORE.to_vec();
    if narrow {
        // Reload and Open in browser leave the toolbar for More, in their
        // own group before the last (Recent reads joins them as a submenu).
        let at = entries
            .iter()
            .position(|entry| *entry == Some(MoreItem::ReadingSettings))
            .unwrap_or(entries.len());
        entries.splice(
            at..at,
            [Some(MoreItem::Reload), Some(MoreItem::OpenInBrowser), None],
        );
    }
    entries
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
    /// Files the manifest has listed so far.
    pub listed: usize,
    pub viewed: usize,
}

/// "91 of 93 files shown · 12,006 lines · 2 of 93 viewed" (design 1169 #6);
/// narrow drops the line count. The footer draws its parts apart.
#[cfg(test)]
pub fn footer_text(footer: Footer, narrow: bool) -> String {
    let mut parts = vec![footer_shown(footer)];
    parts.extend(footer_rest(footer, narrow));
    parts.join(" \u{b7} ")
}

/// The footer's first part, "91 of 93 files shown": Load remaining files
/// stands beside it (Amp's review), so it is drawn on its own.
pub fn footer_shown(footer: Footer) -> String {
    format!("{} of {} files shown", footer.shown, footer.of)
}

/// The footer's parts after the shown count.
pub fn footer_rest(footer: Footer, narrow: bool) -> Vec<String> {
    let mut parts = Vec::new();
    if !narrow {
        parts.push(format!("{} lines", grouped(footer.lines)));
    }
    if footer.listed < footer.of {
        // One phrase, one word for the number (N5).
        parts.push(copy::viewed_among(footer.viewed, footer.listed));
    } else {
        parts.push(copy::viewed_count(footer.viewed, footer.of));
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

/// The menu in order; `None` draws a separator.
const MORE: &[Option<MoreItem>] = &[
    Some(MoreItem::FindFile),
    Some(MoreItem::FindInChanges),
    None,
    Some(MoreItem::PreviousFile),
    Some(MoreItem::NextFile),
    Some(MoreItem::PreviousChange),
    Some(MoreItem::NextChange),
    Some(MoreItem::PreviousThread),
    Some(MoreItem::NextThread),
    None,
    // Comments (this visit): one checked.
    Some(MoreItem::ExpandComments),
    Some(MoreItem::CollapseComments),
    Some(MoreItem::HideComments),
    None,
    Some(MoreItem::CollapseLoaded),
    Some(MoreItem::ExpandLoaded),
    None,
    Some(MoreItem::ReadingSettings),
    // Narrow, Recent reads goes in after it, before Shortcuts.
    Some(MoreItem::OpenPr),
    Some(MoreItem::Shortcuts),
];

impl MoreItem {
    /// The spec's exact wording (§5, reader chrome rows).
    pub fn label(self) -> &'static str {
        match self {
            Self::FindFile => "Find file by path",
            Self::FindInChanges => "Find in loaded changes",
            Self::PreviousChange => "Previous change",
            Self::NextChange => "Next change",
            Self::PreviousFile => "Previous file",
            Self::NextFile => "Next file",
            Self::PreviousThread => "Previous thread",
            Self::NextThread => "Next thread",
            Self::CollapseLoaded => "Collapse loaded files",
            Self::ExpandLoaded => "Expand loaded files",
            Self::ExpandComments => "Expand all comments",
            Self::CollapseComments => "Collapse all comments",
            Self::HideComments => "Hide all comments",
            Self::Reload => "Reload changes",
            Self::OpenInBrowser => "Open in browser",
            Self::ReadingSettings => "Reading settings\u{2026}",
            Self::OpenPr => copy::OPEN_PR,
            Self::Shortcuts => "Keyboard shortcuts",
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
pub fn shortcut_lines(mac: bool) -> Vec<(&'static str, &'static str)> {
    vec![
        ("Previous change / Next change", "[ / ]"),
        ("Previous file / Next file", ", / ."),
        ("Previous thread / Next thread", "Shift+P / Shift+N"),
        (
            "Previous / next stack layer, or branch-tree parent / child",
            "p / n",
        ),
        ("Toggle Viewed (code focused)", "v"),
        ("Find file by path", "/"),
        ("Find in loaded changes", if mac { "⌘F" } else { "Ctrl+F" }),
        ("Next / previous match (in Find)", "Enter / Shift+Enter"),
        ("Reload changes", if mac { "⌘R" } else { "Ctrl+R" }),
        (copy::OPEN_PR, if mac { "⌘O" } else { "Ctrl+O" }),
        ("Close find, the picker, or the reader", "Esc"),
    ]
}

/// Where the reader stands, for which More entries can do anything: whether
/// the code is in, and whether a file or a thread lies back and ahead.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub ready: bool,
    pub files: (bool, bool),
    pub threads: (bool, bool),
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
        | MoreItem::OpenPr
        | MoreItem::Shortcuts => true,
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
    }
}

impl ReaderView {
    /// The reader's bounds for the More menu, read when it opens.
    pub(super) fn more_bounds(&self, cx: &App) -> Bounds {
        let (ready, files) = match &self.body {
            Body::Ready(ready) => {
                let len = ready.entries.len();
                let step = |forward| files::step(len, ready.current, forward).is_some();
                (true, (step(false), step(true)))
            }
            _ => (false, (false, false)),
        };
        let items = self.thread_items(cx);
        let current = self.review.current.as_deref();
        let thread = |forward| threads::step(&items, current, forward).is_some();
        Bounds {
            ready,
            files,
            threads: (thread(false), thread(true)),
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
            MoreItem::CollapseLoaded | MoreItem::ExpandLoaded => {
                self.fold_loaded(item == MoreItem::CollapseLoaded, cx)
            }
            MoreItem::ExpandComments => self.set_comments(super::Comments::Expanded, window, cx),
            MoreItem::CollapseComments => self.set_comments(super::Comments::Collapsed, window, cx),
            MoreItem::HideComments => self.set_comments(super::Comments::Hidden, window, cx),
            MoreItem::Reload => self.reload(window, cx),
            MoreItem::OpenInBrowser => {
                crate::open::open_web_url(cx, &self.target.url);
            }
            MoreItem::ReadingSettings => {
                cx.emit(ReaderEvent::ReadingSettings(self.more_focus.clone()))
            }
            MoreItem::OpenPr => cx.emit(ReaderEvent::OpenPr),
            MoreItem::Shortcuts => cx.emit(ReaderEvent::ShowShortcuts),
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
            files: (true, true),
            threads: (true, true),
            comments: Comments::Expanded,
        };
        assert!(more_entries(true)
            .iter()
            .flatten()
            .all(|&item| enabled(item, middle)));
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
            files: (false, false),
            threads: (false, false),
            comments: Comments::Expanded,
        };
        let offered: Vec<&str> = more_entries(true)
            .iter()
            .flatten()
            .filter(|&&item| enabled(item, loading))
            .map(|item| item.label())
            .collect();
        assert_eq!(
            offered,
            [
                "Reload changes",
                "Open in browser",
                "Reading settings\u{2026}",
                "Open PR\u{2026}",
                "Keyboard shortcuts"
            ]
        );
    }

    #[test]
    fn more_lists_the_spec_entries_once_in_order() {
        let labels = |narrow| -> Vec<&str> {
            more_entries(narrow)
                .iter()
                .flatten()
                .map(|item| item.label())
                .collect()
        };
        // Design 1169 #6: Find, Navigate, Comments, file folds, Shortcuts.
        // Hub 1203 B: Files and Threads are labelled controls at every
        // width, so More does not repeat them. Hub 1198 #5: Reading
        // settings in the last group, just before Keyboard shortcuts.
        let wide = [
            "Find file by path",
            "Find in loaded changes",
            "Previous file",
            "Next file",
            "Previous change",
            "Next change",
            "Previous thread",
            "Next thread",
            "Expand all comments",
            "Collapse all comments",
            "Hide all comments",
            "Collapse loaded files",
            "Expand loaded files",
            "Reading settings\u{2026}",
            // Hub 1411 Task 4: Open PR… beside Recent reads.
            "Open PR\u{2026}",
            "Keyboard shortcuts",
        ];
        assert_eq!(labels(false), wide);
        // Narrow: Reload and Open in browser move in, in their own group
        // before the last one.
        let mut narrow = wide[..wide.len() - 3].to_vec();
        narrow.extend([
            "Reload changes",
            "Open in browser",
            "Reading settings\u{2026}",
            "Open PR\u{2026}",
            "Keyboard shortcuts",
        ]);
        assert_eq!(labels(true), narrow);
        for list in [more_entries(false), more_entries(true)] {
            // No separator at either end or twice in a row.
            assert!(list.first().unwrap().is_some() && list.last().unwrap().is_some());
            assert!(list
                .windows(2)
                .all(|pair| pair[0].is_some() || pair[1].is_some()));
        }
    }

    #[test]
    fn the_active_comments_mode_is_checked() {
        let bounds = Bounds {
            ready: true,
            files: (true, true),
            threads: (true, true),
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
            listed: 93,
            viewed: 2,
        };
        assert_eq!(
            footer_text(full, false),
            "91 of 93 files shown \u{b7} 12,006 lines \u{b7} 2 of 93 viewed"
        );
        assert_eq!(
            footer_text(full, true),
            "91 of 93 files shown \u{b7} 2 of 93 viewed"
        );
        // While the list is still coming: counted among the files listed.
        let partial = Footer { listed: 40, ..full };
        assert_eq!(
            footer_text(partial, true),
            "91 of 93 files shown \u{b7} 2 viewed among 40 loaded"
        );
    }

    #[test]
    fn the_sheet_names_the_platform_modifier_and_the_layer_keys() {
        let mac = shortcut_lines(true);
        let other = shortcut_lines(false);
        assert!(mac.contains(&("Find in loaded changes", "⌘F")));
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
