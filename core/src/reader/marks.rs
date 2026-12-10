//! The reader's Viewed ticks over the listed files: marking and unmarking,
//! saved marks against the files now listed, GitHub's marks as a seed, and
//! what folds (spec Q1–Q10, hub 1166, review 11fc2f9 S5).
//!
//! The same rules as the desktop's `src/reader/places.rs` (`toggle_mark`,
//! `reconcile_marks`, `settle_viewed`, `forget_unlisted`), here so a front
//! end without the desktop's code (the iPad) keeps the same ticks. A
//! root-crate parity test holds the two to each other.

use std::collections::HashSet;

use super::files::FileEntry;
use super::viewed;

/// What marking a file viewed did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Marked,
    Unmarked,
    /// Over [`viewed::MAX_VIEWED_FILES`]: nothing changed; the reader says
    /// why ([`super::copy::viewed_limit`]).
    Refused,
}

fn digest_of(mark: &str) -> Option<&str> {
    mark.split_once('.').map(|(digest, _)| digest)
}

/// Mark or unmark one file. A file without a known blob is viewed for this
/// visit only: there is nothing to tell its next version apart by.
pub fn toggle_mark(
    viewed: &mut HashSet<String>,
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    seeded: &HashSet<String>,
    entry: &FileEntry,
) -> Toggle {
    let digest = viewed::digest(&entry.path);
    let unmark = |marks: &mut Vec<String>| {
        marks.retain(|m| digest_of(m) != Some(digest.as_str()));
    };
    if viewed.remove(&entry.path) {
        unmark(marks);
        // Remembered at this version, so GitHub's mark never re-checks it.
        unmark(unviewed);
        unviewed.extend(viewed::mark(&entry.path, entry.version.as_deref()));
        return Toggle::Unmarked;
    }
    // What is saved, marks and unchecks together, stays within the cap:
    // refused here rather than dropped at the save. This file's own mark or
    // uncheck makes room for its new one.
    let saved = marks
        .iter()
        .chain(unviewed.iter())
        .filter(|m| digest_of(m) != Some(digest.as_str()))
        .count();
    let adds = usize::from(entry.version.is_some());
    // The forge's marks are not the reader's and never take its room.
    let own = viewed.iter().filter(|path| !seeded.contains(*path)).count();
    if own >= viewed::MAX_VIEWED_FILES || saved + adds > viewed::MAX_VIEWED_FILES {
        return Toggle::Refused;
    }
    viewed.insert(entry.path.clone());
    unmark(marks);
    unmark(unviewed);
    marks.extend(viewed::mark(&entry.path, entry.version.as_deref()));
    Toggle::Marked
}

/// Saved marks against the files now listed: the paths that stay viewed
/// and the paths whose mark was lost because the file may have changed
/// (their marks are removed). A visit-only mark on a file still without a
/// blob carries on.
pub fn reconcile_marks(
    marks: &mut Vec<String>,
    entries: &[FileEntry],
    session: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut changed = Vec::new();
    for entry in entries {
        match viewed::reconcile(marks, &entry.path, entry.version.as_deref()) {
            Some(viewed::Saved::Viewed) => kept.push(entry.path.clone()),
            Some(viewed::Saved::Changed) => {
                let digest = viewed::digest(&entry.path);
                marks.retain(|m| digest_of(m) != Some(digest.as_str()));
                changed.push(entry.path.clone());
            }
            None if entry.version.is_none() && session.contains(&entry.path) => {
                kept.push(entry.path.clone())
            }
            None => {}
        }
    }
    (kept, changed)
}

/// The Viewed ticks after the files or GitHub's marks change.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Settled {
    pub viewed: HashSet<String>,
    /// Files whose mark was lost because they may have changed.
    pub changed: HashSet<String>,
    /// Files to fold now, in list order.
    pub fold: Vec<String>,
    /// Viewed because the forge says so, with no decision of the reader's:
    /// never saved.
    pub seeded: HashSet<String>,
}

/// One rule for every path that changes the files or the marks: an open, a
/// rebuild, GitHub's marks arriving, a Try again page. `before` and
/// `changed_before` are the ticks and notes shown until now; `on_github`
/// is GitHub's marks for this head only. `fresh` says the diff was just
/// built with every file open: every viewed file folds. Otherwise only
/// files newly ticked fold, never the one being read.
#[allow(clippy::too_many_arguments)]
pub fn settle_viewed(
    marks: &mut Vec<String>,
    unviewed: &[String],
    entries: &[FileEntry],
    before: &HashSet<String>,
    changed_before: &HashSet<String>,
    on_github: Option<&[String]>,
    current: Option<&str>,
    fresh: bool,
) -> Settled {
    let (kept, newly_changed) = reconcile_marks(marks, entries, before);
    let mut viewed: HashSet<String> = kept.into_iter().collect();
    let listed: HashSet<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    let mut changed: HashSet<String> = changed_before
        .iter()
        .filter(|path| listed.contains(path.as_str()) && !viewed.contains(*path))
        .cloned()
        .collect();
    changed.extend(newly_changed);
    let mut seeded = HashSet::new();
    if let Some(on_github) = on_github {
        let files: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.path.as_str(), e.version.as_deref()))
            .collect();
        let chosen: HashSet<String> = viewed::seed(on_github, &files, marks, unviewed)
            .into_iter()
            .collect();
        for entry in entries {
            if viewed::mark(&entry.path, entry.version.as_deref())
                .is_some_and(|mark| chosen.contains(&mark))
            {
                viewed.insert(entry.path.clone());
                changed.remove(&entry.path);
                seeded.insert(entry.path.clone());
            }
        }
    }
    let reading = |path: &str| current == Some(path);
    let fold = entries
        .iter()
        .map(|e| &e.path)
        .filter(|path| viewed.contains(*path))
        .filter(|path| {
            if fresh {
                // A seed never folds the file being read.
                !(seeded.contains(*path) && reading(path))
            } else {
                !before.contains(*path) && !reading(path)
            }
        })
        .cloned()
        .collect();
    Settled {
        viewed,
        changed,
        fold,
        seeded,
    }
}

/// Once every file is listed, forget marks and unchecks for files no
/// longer in the pull request; with pages missing, keep them.
pub fn forget_unlisted(
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    entries: &[FileEntry],
    complete: bool,
) {
    if !complete {
        return;
    }
    let listed: HashSet<String> = entries.iter().map(|e| viewed::digest(&e.path)).collect();
    let here = |m: &String| digest_of(m).is_some_and(|d| listed.contains(d));
    marks.retain(here);
    unviewed.retain(here);
}

/// Every file of the pull request is listed: paging did not stop and the
/// list reaches GitHub's count.
pub fn listing_complete(stopped: bool, listed: usize, counted: usize) -> bool {
    !stopped && listed >= counted
}
