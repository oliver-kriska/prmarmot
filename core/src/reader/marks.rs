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
    /// Unticked, but at [`viewed::MAX_VIEWED_FILES`] there is no room to
    /// remember it: the untick holds for this visit and the reader is told
    /// it will not be kept ([`super::copy::viewed_untick_not_kept`]).
    UnmarkedThisVisit,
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
        if let Some(uncheck) = viewed::mark(&entry.path, entry.version.as_deref()) {
            // Only an untick of the forge's mark adds an entry; at the cap
            // it is not saved (never dropped later at the save).
            if marks.len() + unviewed.len() >= viewed::MAX_VIEWED_FILES {
                return Toggle::UnmarkedThisVisit;
            }
            unviewed.push(uncheck);
        }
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

/// How a folder's mark covers one of its listed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covered {
    /// Its tick is saved with the place, kept while its version holds.
    Saved,
    /// No known version: ticked for this visit only, never saved, as a
    /// single tick of such a file is ([`toggle_mark`]).
    VisitOnly,
}

/// The files a mark on the folder `folder` covers: every listed file below
/// it, in list order, closed subfolders included; under a Files filter,
/// only the files it keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cover {
    pub files: Vec<(usize, Covered)>,
    /// Pages not fetched yet may hold more files of the folder: those are
    /// not listed, so not covered.
    pub unlisted: bool,
    /// A Files filter narrowed it to the files it keeps.
    pub narrowed: bool,
}

/// What a mark on `folder` (a real folder path) covers among `entries`;
/// `complete` says every file of the pull request is listed
/// ([`listing_complete`]); `kept`, when a Files filter is in force, says
/// which entries it keeps, by index.
pub fn cover(entries: &[FileEntry], folder: &str, complete: bool, kept: Option<&[bool]>) -> Cover {
    let below = |path: &str| {
        path.len() > folder.len()
            && path.starts_with(folder)
            && path.as_bytes()[folder.len()] == b'/'
    };
    let keeps = |at: usize| kept.is_none_or(|kept| kept.get(at).copied().unwrap_or(false));
    Cover {
        files: entries
            .iter()
            .enumerate()
            .filter(|(at, e)| keeps(*at) && below(&e.path))
            .map(|(at, e)| {
                let how = if viewed::mark(&e.path, e.version.as_deref()).is_some() {
                    Covered::Saved
                } else {
                    Covered::VisitOnly
                };
                (at, how)
            })
            .collect(),
        unlisted: !complete,
        narrowed: kept.is_some(),
    }
}

/// A folder's Viewed commands over what a mark on it covers: how many of
/// those files "Mark as viewed" would tick and "Mark as unviewed" untick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderCommands {
    pub to_view: usize,
    pub to_unview: usize,
    pub narrowed: bool,
    pub unlisted: bool,
}

impl FolderCommands {
    /// Counted over `cover` against the ticks in `viewed` (a file changed
    /// since it was viewed is not ticked: marking it again is a command).
    pub fn new(entries: &[FileEntry], cover: &Cover, viewed: &HashSet<String>) -> Self {
        let ticked = cover
            .files
            .iter()
            .filter(|(at, _)| entries.get(*at).is_some_and(|e| viewed.contains(&e.path)))
            .count();
        FolderCommands {
            to_view: cover.files.len() - ticked,
            to_unview: ticked,
            narrowed: cover.narrowed,
            unlisted: cover.unlisted,
        }
    }

    /// The menu's rows, worded and counted, each with whether it marks
    /// viewed: mark first, then unmark; a command with nothing to do is
    /// left out.
    pub fn items(&self) -> Vec<(String, bool)> {
        [(self.to_view, true), (self.to_unview, false)]
            .into_iter()
            .filter(|(files, _)| *files > 0)
            .map(|(files, on)| {
                (
                    super::copy::folder_mark_command(files, on, self.narrowed, self.unlisted),
                    on,
                )
            })
            .collect()
    }

    /// What `v` on the folder does: marks the rest viewed, or unmarks all
    /// once every covered file is viewed; nothing with nothing covered.
    pub fn key(&self) -> Option<bool> {
        if self.to_view > 0 {
            Some(true)
        } else if self.to_unview > 0 {
            Some(false)
        } else {
            None
        }
    }
}

/// What marking or unmarking many files in one step did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Batch {
    /// Files whose tick changed.
    pub changed: usize,
    /// Files already as asked.
    pub already: usize,
    /// Files left unticked: no room under [`viewed::MAX_VIEWED_FILES`].
    pub refused: usize,
    /// Of `changed`, files unticked for this visit only: no room to
    /// remember the untick ([`Toggle::UnmarkedThisVisit`]).
    pub not_kept: usize,
}

/// Mark (`on`) or unmark the entries `files` in one step: the same ticks,
/// marks and unchecks as [`toggle_mark`] on each file in turn that is not
/// already as asked, with the room checked file by file in the order
/// given, so a full store refuses the rest and says how many. Each mark
/// list is rewritten once, so the place is saved once.
pub fn mark_many(
    viewed: &mut HashSet<String>,
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    seeded: &HashSet<String>,
    entries: &[FileEntry],
    files: &[usize],
    on: bool,
) -> Batch {
    let mut batch = Batch::default();
    // Saved entries per path digest, marks and unchecks together.
    let mut held: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for m in marks.iter().chain(unviewed.iter()) {
        if let Some(d) = digest_of(m) {
            *held.entry(d.to_owned()).or_default() += 1;
        }
    }
    let mut saved = marks.len() + unviewed.len();
    let mut own = viewed.iter().filter(|path| !seeded.contains(*path)).count();
    let mut gone: HashSet<String> = HashSet::new();
    let mut new_marks = Vec::new();
    let mut new_unchecks = Vec::new();
    let mut done: HashSet<usize> = HashSet::new();
    for &at in files {
        let Some(entry) = entries.get(at).filter(|_| done.insert(at)) else {
            continue;
        };
        if viewed.contains(&entry.path) != on {
            let digest = viewed::digest(&entry.path);
            let had = held.get(&digest).copied().unwrap_or(0);
            if on {
                let adds = usize::from(entry.version.is_some());
                if own >= viewed::MAX_VIEWED_FILES || saved - had + adds > viewed::MAX_VIEWED_FILES
                {
                    batch.refused += 1;
                    continue;
                }
                viewed.insert(entry.path.clone());
                if !seeded.contains(&entry.path) {
                    own += 1;
                }
                new_marks.extend(viewed::mark(&entry.path, entry.version.as_deref()));
                saved = saved - had + adds;
            } else {
                viewed.remove(&entry.path);
                if !seeded.contains(&entry.path) {
                    own -= 1;
                }
                let mut uncheck = viewed::mark(&entry.path, entry.version.as_deref());
                if uncheck.is_some() && saved - had >= viewed::MAX_VIEWED_FILES {
                    uncheck = None;
                    batch.not_kept += 1;
                }
                saved = saved - had + usize::from(uncheck.is_some());
                new_unchecks.extend(uncheck);
            }
            held.insert(digest.clone(), 0);
            gone.insert(digest);
            batch.changed += 1;
        } else {
            batch.already += 1;
        }
    }
    if !gone.is_empty() {
        let kept = |m: &String| digest_of(m).is_none_or(|d| !gone.contains(d));
        marks.retain(kept);
        unviewed.retain(kept);
    }
    marks.extend(new_marks);
    unviewed.extend(new_unchecks);
    batch
}

/// How the files of a batch were before it: their ticks, saved marks,
/// unchecks and "changed since viewed" notes, so Undo puts back exactly
/// those and touches no other file ([`undo_point`], [`undo`]). Taken
/// before the batch; good until the next tick or batch, which the front
/// end makes drop it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undo {
    files: Vec<Before>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Before {
    path: String,
    digest: String,
    ticked: bool,
    changed: bool,
    marks: Vec<String>,
    unchecks: Vec<String>,
}

impl Undo {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Note how the entries `files` stand now, before a batch changes them.
pub fn undo_point(
    viewed: &HashSet<String>,
    changed: &HashSet<String>,
    marks: &[String],
    unviewed: &[String],
    entries: &[FileEntry],
    files: &[usize],
) -> Undo {
    let mut seen = HashSet::new();
    let files = files
        .iter()
        .filter_map(|&at| entries.get(at).filter(|_| seen.insert(at)))
        .map(|entry| {
            let digest = viewed::digest(&entry.path);
            let own = |list: &[String]| -> Vec<String> {
                list.iter()
                    .filter(|m| digest_of(m) == Some(digest.as_str()))
                    .cloned()
                    .collect()
            };
            Before {
                path: entry.path.clone(),
                ticked: viewed.contains(&entry.path),
                changed: changed.contains(&entry.path),
                marks: own(marks),
                unchecks: own(unviewed),
                digest,
            }
        })
        .collect();
    Undo { files }
}

/// Put the files of `point` back as they were; every other file stays as
/// it is. Each mark list is rewritten once.
pub fn undo(
    viewed: &mut HashSet<String>,
    changed: &mut HashSet<String>,
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    point: &Undo,
) {
    let gone: HashSet<&str> = point.files.iter().map(|b| b.digest.as_str()).collect();
    let kept = |m: &String| digest_of(m).is_none_or(|d| !gone.contains(d));
    marks.retain(kept);
    unviewed.retain(kept);
    for before in &point.files {
        if before.ticked {
            viewed.insert(before.path.clone());
        } else {
            viewed.remove(&before.path);
        }
        if before.changed {
            changed.insert(before.path.clone());
        } else {
            changed.remove(&before.path);
        }
        marks.extend(before.marks.iter().cloned());
        unviewed.extend(before.unchecks.iter().cloned());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::files::FileState;
    use crate::reader::patch::ChangeKind;

    fn entry(path: &str, version: Option<String>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version,
        }
    }

    fn blob(n: u64) -> String {
        format!("{:016x}", 0x1000_0000_0000_0000u64 + n)
    }

    /// A folder covers its listed files below it, in list order; a file
    /// without a version is ticked for the visit only; pages still to come
    /// are said, never guessed.
    #[test]
    fn a_folder_covers_its_listed_files() {
        let entries = [
            entry("src/a.rs", Some(blob(1))),
            entry("src2/b.rs", Some(blob(2))),
            entry("src/deep/c.rs", None),
            entry("src", Some(blob(3))),
            entry("src/d.rs", Some(blob(4))),
        ];
        assert_eq!(
            cover(&entries, "src", true, None),
            Cover {
                files: vec![
                    (0, Covered::Saved),
                    (2, Covered::VisitOnly),
                    (4, Covered::Saved)
                ],
                unlisted: false,
                narrowed: false,
            }
        );
        assert!(cover(&entries, "src/deep", false, None).unlisted);
        assert!(cover(&entries, "lib", true, None).files.is_empty());
        // Under a filter, only what it keeps; said, for the words.
        let kept = [true, true, false, true, true];
        let narrowed = cover(&entries, "src", true, Some(&kept));
        assert_eq!(narrowed.files, [(0, Covered::Saved), (4, Covered::Saved)]);
        assert!(narrowed.narrowed);
    }

    /// A mixed folder of 3 with 1 viewed offers "Mark 2 files as viewed"
    /// and "Mark 1 file as unviewed"; a command with nothing to do is left
    /// out; `v` marks the rest, or unmarks all once all are viewed; under
    /// a filter and while pages remain the words say so.
    #[test]
    fn a_folder_offers_counted_commands() {
        let entries = [
            entry("src/a.rs", Some(blob(1))),
            entry("src/b.rs", Some(blob(2))),
            entry("src/c.rs", Some(blob(3))),
            entry("lib/d.rs", Some(blob(4))),
        ];
        let viewed: HashSet<String> = ["src/b.rs", "lib/d.rs"].map(String::from).into();
        let commands = FolderCommands::new(&entries, &cover(&entries, "src", true, None), &viewed);
        assert_eq!(
            commands.items(),
            [
                ("Mark 2 files as viewed".to_owned(), true),
                ("Mark 1 file as unviewed".to_owned(), false)
            ]
        );
        assert_eq!(commands.key(), Some(true));
        let all: HashSet<String> = ["src/a.rs", "src/b.rs", "src/c.rs"]
            .map(String::from)
            .into();
        let commands = FolderCommands::new(&entries, &cover(&entries, "src", true, None), &all);
        assert_eq!(
            commands.items(),
            [("Mark 3 files as unviewed".to_owned(), false)]
        );
        assert_eq!(commands.key(), Some(false));
        let none = FolderCommands::new(&entries, &cover(&entries, "web", true, None), &all);
        assert!(none.items().is_empty());
        assert_eq!(none.key(), None);
        let kept = [true, false, true, true];
        let narrowed = FolderCommands::new(
            &entries,
            &cover(&entries, "src", false, Some(&kept)),
            &viewed,
        );
        assert_eq!(
            narrowed.items(),
            [("Mark 2 listed matches as viewed".to_owned(), true)]
        );
    }

    /// One step over many files does what a tick on each would, in the
    /// same order: same ticks, same saved marks and unchecks, the same
    /// refusals once the store is full.
    #[test]
    fn many_at_once_is_each_in_turn() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for round in 0..300 {
            let size = 20 + next(160) as usize;
            let entries: Vec<FileEntry> = (0..size)
                .map(|n| {
                    let version = (next(8) != 0).then(|| blob(next(3) * 1000 + n as u64));
                    entry(&format!("f{}/{n}.rs", next(4)), version)
                })
                .collect();
            let mut viewed = HashSet::new();
            let mut marks = Vec::new();
            let mut unviewed = Vec::new();
            let mut seeded = HashSet::new();
            // A history of single ticks, some files the forge's.
            for _ in 0..next(140) {
                let e = &entries[next(size as u64) as usize];
                if next(6) == 0 && !viewed.contains(&e.path) {
                    viewed.insert(e.path.clone());
                    seeded.insert(e.path.clone());
                } else {
                    toggle_mark(&mut viewed, &mut marks, &mut unviewed, &seeded, e);
                }
            }
            let on = next(2) == 0;
            let files: Vec<usize> = (0..next(size as u64) as usize)
                .map(|_| next(size as u64) as usize)
                .collect();
            let (mut v1, mut m1, mut u1) = (viewed.clone(), marks.clone(), unviewed.clone());
            let mut want = Batch::default();
            let mut done = HashSet::new();
            for &at in &files {
                if !done.insert(at) {
                    continue;
                }
                let e = &entries[at];
                if v1.contains(&e.path) == on {
                    want.already += 1;
                    continue;
                }
                match toggle_mark(&mut v1, &mut m1, &mut u1, &seeded, e) {
                    Toggle::Refused => want.refused += 1,
                    Toggle::UnmarkedThisVisit => {
                        want.changed += 1;
                        want.not_kept += 1;
                    }
                    _ => want.changed += 1,
                }
            }
            let (mut v2, mut m2, mut u2) = (viewed, marks, unviewed);
            let got = mark_many(&mut v2, &mut m2, &mut u2, &seeded, &entries, &files, on);
            assert_eq!(got, want, "round {round}");
            assert_eq!((v2, m2, u2), (v1, m1, u1), "round {round}");
        }
    }

    /// At the bound, unticking a file only the forge marked has no room
    /// to be remembered: it is unticked for this visit, said, and what is
    /// saved stays within the bound instead of losing the untick at the
    /// save. A file with its own mark trades it for the untick as before.
    #[test]
    fn an_untick_at_the_bound_holds_for_the_visit_and_says_so() {
        let max = viewed::MAX_VIEWED_FILES;
        let entries: Vec<FileEntry> = (0..max as u64 + 2)
            .map(|n| entry(&format!("f/{n}.rs"), Some(blob(n))))
            .collect();
        let forge = &entries[max];
        let seeded: HashSet<String> = [forge.path.clone()].into();
        let (mut viewed, mut marks, mut unviewed) = (HashSet::new(), Vec::new(), Vec::new());
        let all: Vec<usize> = (0..max).collect();
        mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &seeded,
            &entries,
            &all,
            true,
        );
        assert_eq!(marks.len(), max);
        viewed.insert(forge.path.clone());
        let (v, m, u) = (viewed.clone(), marks.clone(), unviewed.clone());
        assert_eq!(
            toggle_mark(&mut viewed, &mut marks, &mut unviewed, &seeded, forge),
            Toggle::UnmarkedThisVisit
        );
        assert!(!viewed.contains(&forge.path), "unticked for this visit");
        assert_eq!(marks.len() + unviewed.len(), max, "nothing over the bound");
        // The same through a batch.
        let (mut viewed, mut marks, mut unviewed) = (v, m, u);
        let batch = mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &seeded,
            &entries,
            &[max, 0],
            false,
        );
        assert_eq!((batch.changed, batch.not_kept), (2, 1));
        assert_eq!(marks.len() + unviewed.len(), max);
        assert_eq!(unviewed, [viewed::mark("f/0.rs", Some(&blob(0))).unwrap()]);
    }

    /// Undo of a batch puts back its files' ticks, marks, unchecks and
    /// notes, and leaves a file outside the batch as it is.
    #[test]
    fn a_batch_undoes_in_one_step() {
        let entries: Vec<FileEntry> = (0..6)
            .map(|n| entry(&format!("src/{n}.rs"), Some(blob(n))))
            .chain([
                entry("src/none.rs", None),
                entry("lib/out.rs", Some(blob(9))),
            ])
            .collect();
        let none = HashSet::new();
        let (mut viewed, mut marks, mut unviewed) = (HashSet::new(), Vec::new(), Vec::new());
        // Before: one marked, one unchecked over the forge's mark, one
        // changed since viewed, and a file outside the folder marked.
        let mut seeded = HashSet::new();
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &none, &entries[1]);
        viewed.insert("src/2.rs".into());
        seeded.insert("src/2.rs".to_owned());
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &seeded, &entries[2]);
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &none, &entries[7]);
        let mut changed: HashSet<String> = ["src/3.rs".to_owned()].into();
        let before = (
            viewed.clone(),
            changed.clone(),
            marks.clone(),
            unviewed.clone(),
        );
        let files = cover(&entries, "src", true, None)
            .files
            .iter()
            .map(|&(at, _)| at)
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 7);
        for on in [true, false] {
            let point = undo_point(&viewed, &changed, &marks, &unviewed, &entries, &files);
            mark_many(
                &mut viewed,
                &mut marks,
                &mut unviewed,
                &seeded,
                &entries,
                &files,
                on,
            );
            for &at in &files {
                changed.remove(&entries[at].path);
            }
            assert_ne!((&viewed, &marks), (&before.0, &before.2));
            undo(&mut viewed, &mut changed, &mut marks, &mut unviewed, &point);
            let sorted = |v: &Vec<String>| {
                let mut v = v.clone();
                v.sort();
                v
            };
            assert_eq!(viewed, before.0, "on {on}");
            assert_eq!(changed, before.1, "on {on}");
            assert_eq!(sorted(&marks), sorted(&before.2), "on {on}");
            assert_eq!(sorted(&unviewed), sorted(&before.3), "on {on}");
        }
        assert!(
            viewed.contains("lib/out.rs"),
            "outside the batch, untouched"
        );
    }

    /// Near the bound, a folder of 12 with 8 slots left: 8 marked in list
    /// order, 4 left unchanged and counted, the marks already saved kept.
    #[test]
    fn near_the_bound_a_folder_marks_what_fits() {
        let max = viewed::MAX_VIEWED_FILES;
        let entries: Vec<FileEntry> = (0..max as u64 + 4)
            .map(|n| {
                entry(
                    &format!("d{}/{n:04}.rs", u64::from(n >= max as u64 - 8)),
                    Some(blob(n)),
                )
            })
            .collect();
        let (mut viewed, mut marks, mut unviewed) = (HashSet::new(), Vec::new(), Vec::new());
        let earlier: Vec<usize> = (0..max - 8).collect();
        let none = HashSet::new();
        mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &none,
            &entries,
            &earlier,
            true,
        );
        let kept = marks.clone();
        let folder: Vec<usize> = cover(&entries, "d1", true, None)
            .files
            .iter()
            .map(|&(at, _)| at)
            .collect();
        assert_eq!(folder.len(), 12);
        let batch = mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &none,
            &entries,
            &folder,
            true,
        );
        assert_eq!(
            batch,
            Batch {
                changed: 8,
                already: 0,
                refused: 4,
                not_kept: 0
            }
        );
        assert_eq!(marks.len(), max);
        assert_eq!(&marks[..max - 8], &kept[..], "earlier marks kept");
        let marked: Vec<usize> = folder
            .iter()
            .copied()
            .filter(|&at| viewed.contains(&entries[at].path))
            .collect();
        assert_eq!(marked, folder[..8], "in list order");
    }

    /// A folder 200 files larger than the bound: the first files that fit
    /// are marked, the rest refused and counted, nothing dropped.
    #[test]
    fn a_full_store_refuses_the_rest_and_counts_them() {
        let max = viewed::MAX_VIEWED_FILES;
        let total = max + 200;
        let entries: Vec<FileEntry> = (0..total as u64)
            .map(|n| entry(&format!("big/{n:04}.rs"), Some(blob(n))))
            .collect();
        let files: Vec<usize> = (0..total).collect();
        let (mut viewed, mut marks, mut unviewed) = (HashSet::new(), Vec::new(), Vec::new());
        let batch = mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &HashSet::new(),
            &entries,
            &files,
            true,
        );
        assert_eq!(
            batch,
            Batch {
                changed: max,
                already: 0,
                refused: total - max,
                not_kept: 0,
            }
        );
        assert_eq!((viewed.len(), marks.len()), (max, max));
        // Unmarking them all leaves unchecks in their place, within the
        // same room.
        let batch = mark_many(
            &mut viewed,
            &mut marks,
            &mut unviewed,
            &HashSet::new(),
            &entries,
            &files,
            false,
        );
        assert_eq!((batch.changed, batch.already), (max, total - max));
        assert!(viewed.is_empty() && marks.is_empty());
        assert_eq!(unviewed.len(), max);
    }
}
