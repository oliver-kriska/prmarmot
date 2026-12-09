//! The reader's More menu and its section of the shortcut sheet (spec §4,
//! the reader rows of the shortcuts table and the "Reader toolbar/More"
//! menu list). One list each, so the menu, the sheet and the tests agree.

use gpui::{App, Context, Window};
use prmarmot_core::reader::files;

use super::{threads, Body, ReaderEvent, ReaderView};

/// A More menu entry. Back to board, Unified and Split stay on the toolbar
/// itself; everything else the spec lists for More is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoreItem {
    Files,
    Threads,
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
    Reload,
    OpenInBrowser,
    Shortcuts,
}

/// The menu in order; `None` draws a separator.
pub const MORE: &[Option<MoreItem>] = &[
    Some(MoreItem::Files),
    Some(MoreItem::Threads),
    None,
    Some(MoreItem::FindFile),
    Some(MoreItem::FindInChanges),
    None,
    Some(MoreItem::PreviousChange),
    Some(MoreItem::NextChange),
    Some(MoreItem::PreviousFile),
    Some(MoreItem::NextFile),
    Some(MoreItem::PreviousThread),
    Some(MoreItem::NextThread),
    None,
    Some(MoreItem::CollapseLoaded),
    Some(MoreItem::ExpandLoaded),
    None,
    Some(MoreItem::Reload),
    Some(MoreItem::OpenInBrowser),
    None,
    Some(MoreItem::Shortcuts),
];

impl MoreItem {
    /// The spec's exact wording (§5, reader chrome rows).
    pub fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Threads => "Threads",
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
            Self::Reload => "Reload changes",
            Self::OpenInBrowser => "Open in browser",
            Self::Shortcuts => "Keyboard shortcuts",
        }
    }
}

/// The reader's rows of the shortcut sheet: only keys the reader handles
/// today. `p` / `n` for stack layers join when the stack menu does.
pub fn shortcut_lines(mac: bool) -> Vec<(&'static str, &'static str)> {
    vec![
        ("Previous change / Next change", "[ / ]"),
        ("Previous file / Next file", ", / ."),
        ("Previous thread / Next thread", "⇧P / ⇧N"),
        ("Previous layer / Next layer", "P / N"),
        ("Mark the current file viewed, or unmark it", "V"),
        ("Find file by path", "/"),
        ("Find in loaded changes", if mac { "⌘F" } else { "Ctrl F" }),
        ("Next match / Previous match", "Enter / ⇧Enter"),
        ("Reload changes", if mac { "⌘R" } else { "Ctrl R" }),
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
}

/// Whether an entry would do something now. A direction at its bound is
/// disabled rather than silently doing nothing. Changes stay offered: the
/// widget says nothing about where the next change is until it moves, and
/// the reader names the wrap when it happens.
pub fn enabled(item: MoreItem, bounds: Bounds) -> bool {
    match item {
        MoreItem::Files
        | MoreItem::Threads
        | MoreItem::Reload
        | MoreItem::OpenInBrowser
        | MoreItem::Shortcuts => true,
        MoreItem::FindFile
        | MoreItem::FindInChanges
        | MoreItem::PreviousChange
        | MoreItem::NextChange
        | MoreItem::CollapseLoaded
        | MoreItem::ExpandLoaded => bounds.ready,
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
        }
    }

    pub(super) fn run_more(&mut self, item: MoreItem, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            MoreItem::Files | MoreItem::Threads => {
                let nav = if item == MoreItem::Files {
                    threads::Nav::Files
                } else {
                    threads::Nav::Threads
                };
                // Without a rail on screen the list lives in the picker.
                self.show_list(nav, window);
                cx.notify();
            }
            MoreItem::FindFile => self.open_filter(window, cx),
            MoreItem::FindInChanges => self.open_find(window, cx),
            MoreItem::PreviousChange | MoreItem::NextChange => {
                self.step_change(item == MoreItem::NextChange, cx)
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
            MoreItem::Reload => self.reload(window, cx),
            MoreItem::OpenInBrowser => {
                crate::open::open_web_url(cx, &self.target.url);
            }
            MoreItem::Shortcuts => cx.emit(ReaderEvent::ShowShortcuts),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direction_is_disabled_at_its_bound() {
        let middle = Bounds {
            ready: true,
            files: (true, true),
            threads: (true, true),
        };
        assert!(MORE.iter().flatten().all(|&item| enabled(item, middle)));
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
        };
        let offered: Vec<&str> = MORE
            .iter()
            .flatten()
            .filter(|&&item| enabled(item, loading))
            .map(|item| item.label())
            .collect();
        assert_eq!(
            offered,
            [
                "Files",
                "Threads",
                "Reload changes",
                "Open in browser",
                "Keyboard shortcuts"
            ]
        );
    }

    #[test]
    fn more_lists_the_spec_entries_once_in_order() {
        let labels: Vec<&str> = MORE.iter().flatten().map(|item| item.label()).collect();
        assert_eq!(
            labels,
            [
                "Files",
                "Threads",
                "Find file by path",
                "Find in loaded changes",
                "Previous change",
                "Next change",
                "Previous file",
                "Next file",
                "Previous thread",
                "Next thread",
                "Collapse loaded files",
                "Expand loaded files",
                "Reload changes",
                "Open in browser",
                "Keyboard shortcuts",
            ]
        );
        // No separator at either end or twice in a row.
        assert!(MORE.first().unwrap().is_some() && MORE.last().unwrap().is_some());
        assert!(MORE
            .windows(2)
            .all(|pair| pair[0].is_some() || pair[1].is_some()));
    }

    #[test]
    fn the_sheet_names_the_platform_modifier_and_the_layer_keys() {
        let mac = shortcut_lines(true);
        let other = shortcut_lines(false);
        assert!(mac.contains(&("Find in loaded changes", "⌘F")));
        assert!(other.contains(&("Find in loaded changes", "Ctrl F")));
        assert!(other.contains(&("Reload changes", "Ctrl R")));
        assert!(!other.iter().any(|(_, keys)| keys.contains('⌘')));
        // Stack layers and branch-tree steps (`p` / `n`) are built: taught
        // (R56, matrix finding).
        assert!(mac.contains(&("Previous layer / Next layer", "P / N")));
        // Viewed marks (Oliver, 2026-12-09).
        assert!(mac.contains(&("Mark the current file viewed, or unmark it", "V")));
    }
}
