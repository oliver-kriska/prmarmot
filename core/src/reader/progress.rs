//! Review progress: how far through a pull request's files the reader is,
//! as numbers both front ends draw from (the footer's words, and whatever
//! else shows the same progress). Viewed marks are local, never sent
//! anywhere.

use std::collections::HashSet;

use super::files::{FileEntry, FileState};

/// Where the reader stands in the pull request's files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Listed files viewed: the reader's own ticks and the provider's.
    pub viewed: usize,
    /// The pull request's changed files: the provider's own count, never
    /// fewer than are listed.
    pub total: usize,
    /// Files listed so far; below `total` while pages are still to come.
    pub listed: usize,
    /// Files marked viewed once and changed since: not viewed now.
    pub changed: usize,
    /// Listed files whose code is in the reader.
    pub shown: usize,
    /// Listed files held back behind Load file.
    pub held_back: usize,
    /// Listed files this reader cannot show: withheld (the browser's) or
    /// unreadable.
    pub cannot_show: usize,
}

impl Progress {
    /// From the listed files and their ticks. `counted` is the provider's
    /// count of changed files (0 when unknown); `paged` says the list
    /// arrives in pages, so files beyond those listed may still come.
    pub fn of(
        entries: &[FileEntry],
        counted: usize,
        paged: bool,
        viewed: &HashSet<String>,
        changed: &HashSet<String>,
    ) -> Progress {
        let total = counted.max(entries.len());
        let mut progress = Progress {
            total,
            listed: if paged { entries.len() } else { total },
            ..Progress::default()
        };
        for entry in entries {
            if viewed.contains(&entry.path) {
                progress.viewed += 1;
            } else if changed.contains(&entry.path) {
                progress.changed += 1;
            }
            match entry.state {
                FileState::Shown => progress.shown += 1,
                FileState::Deferred(_) => progress.held_back += 1,
                FileState::Withheld(_) | FileState::Unsupported => progress.cannot_show += 1,
            }
        }
        progress
    }

    /// Every file of the pull request is listed.
    pub fn complete(&self) -> bool {
        self.listed >= self.total
    }

    /// The footer's words: "2 of 93 viewed", or "2 viewed among 40 loaded"
    /// while the list is still coming (F-reader-5).
    pub fn viewed_text(&self) -> String {
        if !self.complete() {
            super::copy::viewed_among(self.viewed, self.listed)
        } else if self.all_viewed() {
            super::copy::all_viewed(self.total)
        } else {
            super::copy::viewed_count(self.viewed, self.total)
        }
    }

    /// The same where room is short: "2/6 viewed"; the partial sentence
    /// keeps its qualifier.
    pub fn short_text(&self) -> String {
        if self.complete() {
            super::copy::viewed_count_short(self.viewed, self.total)
        } else {
            self.viewed_text()
        }
    }

    /// A complete, nonempty list, every file viewed.
    pub fn all_viewed(&self) -> bool {
        self.complete() && self.total > 0 && self.viewed >= self.total
    }

    /// The bar's fill, from 0 to 1, once every file is listed; `None` while
    /// pages are still to come (the share of an unknown whole is not drawn)
    /// and with no files.
    pub fn fraction(&self) -> Option<f32> {
        (self.complete() && self.total > 0)
            .then(|| self.viewed.min(self.total) as f32 / self.total as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::admission::{Deferred, Withheld};
    use crate::reader::patch::ChangeKind;

    fn entry(path: &str, state: FileState) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state,
            metadata_only: false,
            mode_changed: false,
            version: None,
        }
    }

    fn set(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn progress_counts_viewed_changed_and_what_cannot_be_shown() {
        let entries = [
            entry("a.rs", FileState::Shown),
            entry("b.rs", FileState::Shown),
            entry("yarn.lock", FileState::Deferred(Deferred::Lockfile)),
            entry("big.bin", FileState::Withheld(Withheld::Binary)),
            entry("odd.rs", FileState::Unsupported),
        ];
        let p = Progress::of(
            &entries,
            93,
            false,
            &set(&["a.rs", "yarn.lock"]),
            &set(&["b.rs", "a.rs"]),
        );
        assert_eq!(
            p,
            Progress {
                viewed: 2,
                total: 93,
                listed: 93,
                changed: 1,
                shown: 2,
                held_back: 1,
                cannot_show: 2,
            }
        );
        assert_eq!(p.viewed_text(), "2 of 93 viewed");
        // Paged, with pages to come: of those listed.
        let p = Progress::of(&entries, 93, true, &set(&["a.rs"]), &set(&[]));
        assert_eq!((p.listed, p.complete()), (5, false));
        assert_eq!(p.viewed_text(), "1 viewed among 5 loaded");
        assert_eq!(p.short_text(), "1 viewed among 5 loaded");
        assert_eq!(p.fraction(), None, "no bar for an unknown whole");
        // No count from the provider: the listed files are the total.
        let p = Progress::of(&entries, 0, false, &set(&["a.rs"]), &set(&[]));
        assert_eq!((p.total, p.viewed_text()), (5, "1 of 5 viewed".to_owned()));
        assert_eq!(
            (p.short_text(), p.fraction()),
            ("1/5 viewed".to_owned(), Some(0.2))
        );
        let all = set(&["a.rs", "b.rs", "yarn.lock", "big.bin", "odd.rs"]);
        let p = Progress::of(&entries, 0, false, &all, &set(&[]));
        assert!(p.all_viewed());
        assert_eq!(
            (p.viewed_text(), p.fraction()),
            ("All 5 files viewed".to_owned(), Some(1.0))
        );
        assert_eq!(
            Progress::of(&[], 0, false, &set(&[]), &set(&[])).fraction(),
            None
        );
    }
}
