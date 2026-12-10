//! Open a comparison, measure and admit each file, and read only what was
//! admitted into rows (hub 1517 (c), for a front end that draws the diff
//! itself: the iPad). Every file becomes one list entry in path order (spec
//! R10); a file without code is an entry whose note says why.
//!
//! The same composition as the desktop's `src/reader/load.rs`, with core's
//! [`super::lines`] in place of the desktop kit's parser. Nothing here reads
//! the clock or a path; `cancelled` is checked between files and requests.

use std::collections::HashMap;

use crate::github::diff::{self, Fetched, GetText, ReaderError, Stopped};
use crate::reader::admission::{self, Admission, Budget, Measure, Used, Withheld};
use crate::reader::comparison::{Evidence, ManifestFile, PullIdentity};
use crate::reader::files::{FileEntry, FileState};
use crate::reader::lines::{self, Line};
use crate::reader::patch::{self, FilePatch};
use crate::reader::words::{self, Span};

/// An admitted file: its patch text and what is drawn from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// This file's part of the diff, from its `diff --git` line.
    pub text: String,
    /// Its rows, as byte ranges into `text`.
    pub rows: Vec<Line>,
    /// Changed words, inside the colouring bound only.
    pub words: Vec<Span>,
    /// Within the syntax colouring bound ([`admission::coloured`]).
    pub coloured: bool,
}

/// A deferred file's text and what admission measured of it, so Load file
/// and Load remaining files need no request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub text: String,
    pub lines: usize,
    pub longest_line: usize,
}

impl Kept {
    /// What admission measures, for the file at `path`.
    pub fn measure<'a>(&self, path: &'a str) -> Measure<'a> {
        Measure {
            path,
            bytes: self.text.len(),
            lines: self.lines,
            longest_line: self.longest_line,
            binary: false,
            patch_present: true,
        }
    }
}

/// Files added to the reader in one go: the first open, or the pages a Try
/// again fetched. At most [`admission::MAX_MANIFEST_FILES`] entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// In path order.
    pub entries: Vec<FileEntry>,
    /// Admitted files by path.
    pub shown: HashMap<String, Shown>,
    /// Deferred files' text by path, within the reader's hard total.
    pub deferred: HashMap<String, Kept>,
    pub stopped: Option<Stopped>,
    pub evidence: Evidence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub pull: PullIdentity,
    pub batch: Batch,
    pub used: Used,
    /// Paged by number rather than one diff by commits.
    pub paged: bool,
}

/// The first open: `known` is an identity read moments ago (Open PR…), so
/// it is not read again.
pub fn open(
    get: GetText,
    repo: &str,
    number: u64,
    known: Option<PullIdentity>,
    budget: &Budget,
    cancelled: &dyn Fn() -> bool,
) -> Result<Opened, ReaderError> {
    // Closed before it started: not even the identity is read.
    if cancelled() {
        return Err(ReaderError::Cancelled);
    }
    let mut used = Used::default();
    let fetched = match known {
        Some(pull) if pull.repo == repo && pull.number == number => {
            diff::fetch_comparison_from(get, pull, cancelled)?
        }
        _ => diff::fetch_comparison(get, repo, number, cancelled)?,
    };
    match fetched {
        Fetched::Whole { pull, text } => {
            let mut scanned = patch::scan(&text);
            // One order for the list and the stream: full path (spec R10).
            scanned.sort_by(|a, b| a.path.cmp(&b.path));
            let items = scanned
                .iter()
                .map(|file| (file.clone(), &text[file.range.clone()]));
            let batch = admit(
                items,
                budget,
                &mut used,
                0,
                Evidence::Pinned,
                None,
                cancelled,
            )?;
            Ok(Opened {
                pull,
                batch,
                used,
                paged: false,
            })
        }
        Fetched::Manifest {
            pull,
            files,
            evidence,
            stopped,
        } => {
            let batch = admit_manifest(&files, budget, &mut used, 0, evidence, stopped, cancelled)?;
            Ok(Opened {
                pull,
                batch,
                used,
                paged: true,
            })
        }
    }
}

/// Try again after a failed page: the pages from `page` on, admitted
/// against `used`; returns the batch and what it charged. `kept`: deferred
/// text the reader already keeps.
pub fn more(
    get: GetText,
    pull: &PullIdentity,
    page: usize,
    budget: &Budget,
    used: Used,
    kept: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Batch, Used), ReaderError> {
    let (files, stopped, evidence) = diff::fetch_more(get, pull, page, cancelled)?;
    let mut after = used;
    let batch = admit_manifest(
        &files, budget, &mut after, kept, evidence, stopped, cancelled,
    )?;
    let charged = Used {
        bytes: after.bytes - used.bytes,
        lines: after.lines - used.lines,
    };
    Ok((batch, charged))
}

fn admit_manifest(
    list: &[ManifestFile],
    budget: &Budget,
    used: &mut Used,
    kept: usize,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Batch, ReaderError> {
    // One file's git diff at a time: only admitted and retained text stays.
    let mut absent = Vec::new();
    let items = list.iter().filter_map(|file| {
        let text = file.to_git_diff();
        let scanned = text.as_deref().map(patch::scan).unwrap_or_default();
        match (scanned.into_iter().next(), text) {
            (Some(mut scanned), Some(text)) => {
                // The manifest's counts are GitHub's own; keep them.
                scanned.additions = file.additions;
                scanned.deletions = file.deletions;
                // The one-file diff has no `index` line: GitHub's `sha` is.
                scanned.version = file.blob.clone();
                Some((scanned, text))
            }
            _ => {
                absent.push(file);
                None
            }
        }
    });
    let mut batch = admit(items, budget, used, kept, evidence, stopped, cancelled)?;
    // GitHub listed these without a patch: an entry that says so (R23).
    for file in absent {
        batch.entries.push(FileEntry {
            path: file.path.clone(),
            former_path: file.former_path.clone(),
            kind: file.kind,
            additions: file.additions,
            deletions: file.deletions,
            state: FileState::Withheld(file.held_back.unwrap_or(Withheld::NoPatch)),
            metadata_only: false,
            mode_changed: false,
            version: file.blob.clone(),
        });
    }
    batch.entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(batch)
}

fn admit<S: AsRef<str>>(
    items: impl Iterator<Item = (FilePatch, S)>,
    budget: &Budget,
    used: &mut Used,
    kept: usize,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Batch, ReaderError> {
    let mut batch = Batch {
        entries: Vec::new(),
        shown: HashMap::new(),
        deferred: HashMap::new(),
        stopped,
        evidence,
    };
    // Deferred text is kept only while it could still be admitted on
    // request: never more than the reader's hard total.
    let mut retained = kept;
    for (file, text) in items {
        let text = text.as_ref();
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        let decision = admission::admit_all(&[Measure::of(&file)], budget, used)[0];
        let mut entry = FileEntry {
            path: file.path.clone(),
            former_path: file.former_path.clone(),
            kind: file.kind,
            additions: file.additions,
            deletions: file.deletions,
            state: decision.into(),
            metadata_only: file.is_metadata_only(),
            mode_changed: file.mode_changed,
            version: file.version.clone(),
        };
        match decision {
            Admission::Admit => match shown(text, &Measure::of(&file), cancelled) {
                Some(shown) => {
                    batch.shown.insert(entry.path.clone(), shown);
                }
                None => entry.state = FileState::Unsupported,
            },
            Admission::Defer(_) => {
                if retained + text.len() <= budget.max_total_bytes {
                    retained += text.len();
                    batch.deferred.insert(
                        entry.path.clone(),
                        Kept {
                            text: text.to_owned(),
                            lines: file.hunk_lines,
                            longest_line: file.longest_line,
                        },
                    );
                } else {
                    // Without its text Load file could not load anything.
                    entry.state = FileState::Withheld(Withheld::OverReaderLimit);
                }
            }
            Admission::Withhold(_) => {}
        }
        batch.entries.push(entry);
    }
    Ok(batch)
}

/// An admitted file's rows and words; `None` when its patch cannot be read
/// as rows (the entry is then Unsupported).
fn shown(text: &str, measure: &Measure, cancelled: &dyn Fn() -> bool) -> Option<Shown> {
    let rows = lines::parse(text).ok()?;
    let coloured = admission::coloured(measure);
    // Past the colouring bound a file stays row-only, as it stays plain.
    let words = if coloured {
        words::changed_words_within(text, words::MAX_WORD_CELLS, cancelled)
    } else {
        Vec::new()
    };
    Some(Shown {
        text: text.to_owned(),
        rows,
        words,
        coloured,
    })
}

/// Load file: admit kept text on request (hard ceilings still apply) and
/// read it. `Err` carries the refusal for the entry.
pub fn load_file(text: &str, budget: &Budget, used: &mut Used) -> Result<Shown, FileState> {
    let scanned = patch::scan(text);
    let Some(file) = scanned.first() else {
        return Err(FileState::Unsupported);
    };
    match admission::admit_on_request(&Measure::of(file), budget, used) {
        Admission::Admit => {
            shown(text, &Measure::of(file), &|| false).ok_or(FileState::Unsupported)
        }
        other => Err(other.into()),
    }
}

/// Read text already admitted and charged (Load remaining files).
pub fn read_admitted(text: &str, cancelled: &dyn Fn() -> bool) -> Result<Shown, FileState> {
    let scanned = patch::scan(text);
    let file = scanned.first().ok_or(FileState::Unsupported)?;
    shown(text, &Measure::of(file), cancelled).ok_or(FileState::Unsupported)
}

/// Each kept file in list order, as the desktop's `remaining_measures`:
/// its entry's index and its path.
fn kept_in_order(entries: &[FileEntry], deferred: &HashMap<String, Kept>) -> Vec<(usize, String)> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| deferred.contains_key(&entry.path))
        .map(|(at, entry)| (at, entry.path.clone()))
        .collect()
}

/// How many kept files one Load remaining files would admit now: the N in
/// "Load remaining files (N)".
pub fn remaining_fit(
    entries: &[FileEntry],
    deferred: &HashMap<String, Kept>,
    budget: &Budget,
    used: Used,
) -> usize {
    let picked = kept_in_order(entries, deferred);
    let measures: Vec<_> = picked
        .iter()
        .filter_map(|(_, path)| Some(deferred.get(path)?.measure(path)))
        .collect();
    admission::remaining_that_fit(&measures, budget, used)
}

/// What one Load remaining files did, for [`crate::reader::copy::loaded_remaining`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoadedRemaining {
    pub loaded: usize,
    /// Refused by admission or unreadable: only the browser shows them.
    pub browser_only: usize,
}

/// Load remaining files: every kept file that still fits, in list order;
/// one that no longer fits is refused and later, smaller ones are tried
/// (the desktop's rule). A refused file's text goes; its entry keeps the
/// reason. Cancelled part-way, the files not yet read keep their text.
pub fn load_remaining(
    entries: &mut [FileEntry],
    shown_files: &mut HashMap<String, Shown>,
    deferred: &mut HashMap<String, Kept>,
    budget: &Budget,
    used: &mut Used,
    cancelled: &dyn Fn() -> bool,
) -> LoadedRemaining {
    let picked = kept_in_order(entries, deferred);
    let decisions = {
        let measures: Vec<_> = picked
            .iter()
            .filter_map(|(_, path)| Some(deferred.get(path)?.measure(path)))
            .collect();
        admission::admit_remaining(&measures, budget, used)
    };
    let mut out = LoadedRemaining::default();
    for ((at, path), decision) in picked.into_iter().zip(decisions) {
        if decision == Admission::Admit && cancelled() {
            // Charged but not read: give the charge back with the text kept.
            if let Some(kept) = deferred.get(&path) {
                used.bytes = used.bytes.saturating_sub(kept.text.len());
                used.lines = used.lines.saturating_sub(kept.lines);
            }
            continue;
        }
        let Some(kept) = deferred.remove(&path) else {
            continue;
        };
        match decision {
            Admission::Admit => match read_admitted(&kept.text, cancelled) {
                Ok(shown) => {
                    entries[at].state = FileState::Shown;
                    shown_files.insert(path, shown);
                    out.loaded += 1;
                }
                Err(state) => {
                    entries[at].state = state;
                    out.browser_only += 1;
                }
            },
            other => {
                entries[at].state = other.into();
                out.browser_only += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{GhError, TextBody};
    use crate::reader::admission::Deferred;
    use std::cell::RefCell;

    const PULL: &str = r#"{"node_id":"PR_x","number":7,"title":"T","html_url":"https://github.com/o/r/pull/7","state":"open","changed_files":3,"user":{"login":"sam"},"base":{"ref":"main","sha":"aaaaaaa"},"head":{"ref":"f","sha":"bbbbbbb"}}"#;

    fn diff_of(files: &[(&str, usize)]) -> String {
        let mut out = String::new();
        for (path, lines) in files {
            out.push_str(&format!(
                "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{lines} +1,{lines} @@\n"
            ));
            for i in 0..*lines {
                out.push_str(&format!("-old {i}\n+new {i}\n"));
            }
        }
        out
    }

    fn opened(diff: String, cancel_after: Option<usize>) -> Result<Opened, ReaderError> {
        let calls = RefCell::new(0usize);
        let get = |path: &str,
                   _q: &[(&str, &str)],
                   _accept: &str,
                   _max: usize|
         -> Result<TextBody, GhError> {
            *calls.borrow_mut() += 1;
            if path.contains("/compare/") {
                Ok(TextBody::Complete(diff.clone()))
            } else {
                Ok(TextBody::Complete(PULL.into()))
            }
        };
        let cancelled = || cancel_after.is_some_and(|n| *calls.borrow() >= n);
        open(&get, "o/r", 7, None, &Budget::DEFAULT, &cancelled)
    }

    fn opened_with(diff: String, budget: &Budget) -> Opened {
        let get = |path: &str, _: &[(&str, &str)], _: &str, _: usize| {
            Ok(TextBody::Complete(if path.contains("/compare/") {
                diff.clone()
            } else {
                PULL.into()
            }))
        };
        open(&get, "o/r", 7, None, budget, &|| false).unwrap()
    }

    /// Each changed line is two diff lines. Opens with a and b admitted
    /// (8 lines); c (6), d (12) and e (6) are kept, past 12.
    const SMALL: Budget = Budget {
        auto_total_lines: 12,
        max_total_lines: 24,
        ..Budget::DEFAULT
    };

    fn small() -> Opened {
        opened_with(
            diff_of(&[("a", 2), ("b", 2), ("c", 3), ("d", 6), ("e", 3)]),
            &SMALL,
        )
    }

    #[test]
    fn load_remaining_refuses_what_no_longer_fits_and_tries_smaller_ones() {
        let mut o = small();
        let kept: Vec<_> = o
            .batch
            .entries
            .iter()
            .filter(|e| o.batch.deferred.contains_key(&e.path))
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(kept, ["c", "d", "e"]);
        assert_eq!(
            remaining_fit(&o.batch.entries, &o.batch.deferred, &SMALL, o.used),
            2
        );
        let out = load_remaining(
            &mut o.batch.entries,
            &mut o.batch.shown,
            &mut o.batch.deferred,
            &SMALL,
            &mut o.used,
            &|| false,
        );
        assert_eq!(
            out,
            LoadedRemaining {
                loaded: 2,
                browser_only: 1
            }
        );
        let state = |path: &str| {
            o.batch
                .entries
                .iter()
                .find(|e| e.path == path)
                .unwrap()
                .state
        };
        assert_eq!(state("c"), FileState::Shown);
        assert!(
            matches!(state("d"), FileState::Withheld(_)),
            "d no longer fits"
        );
        assert_eq!(state("e"), FileState::Shown, "the smaller e still does");
        assert!(o.batch.deferred.is_empty());
        assert_eq!(o.used.lines, 8 + 6 + 6, "a, b, c and e charged");
    }

    #[test]
    fn a_cancelled_load_remaining_keeps_the_rest_and_its_charge() {
        let mut o = small();
        let before = o.used;
        let out = load_remaining(
            &mut o.batch.entries,
            &mut o.batch.shown,
            &mut o.batch.deferred,
            &SMALL,
            &mut o.used,
            &|| true,
        );
        assert_eq!(out.loaded, 0);
        assert_eq!(o.used, before, "nothing read, nothing charged");
        assert!(o.batch.deferred.contains_key("c") && o.batch.deferred.contains_key("e"));
    }

    #[test]
    fn files_are_listed_in_path_order_with_rows_for_the_admitted() {
        let opened = opened(
            diff_of(&[("src/z.rs", 2), ("Cargo.lock", 2), ("src/a.rs", 1)]),
            None,
        )
        .unwrap();
        let paths: Vec<_> = opened
            .batch
            .entries
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(paths, ["Cargo.lock", "src/a.rs", "src/z.rs"]);
        assert_eq!(
            opened.batch.entries[0].state,
            FileState::Deferred(Deferred::Lockfile)
        );
        assert!(opened.batch.deferred.contains_key("Cargo.lock"));
        let a = &opened.batch.shown["src/a.rs"];
        assert_eq!(a.rows.len(), 3, "a hunk, a removed and an added line");
        assert!(a.coloured);
        assert!(!a.words.is_empty(), "old 0 → new 0 marks a changed word");
        assert!(!opened.paged);
        assert_eq!(opened.used.lines, 2 + 4);
    }

    #[test]
    fn load_file_admits_kept_text_and_reads_it() {
        let opened = opened(diff_of(&[("Cargo.lock", 3)]), None).unwrap();
        let mut used = opened.used;
        let kept = &opened.batch.deferred["Cargo.lock"];
        let shown = load_file(&kept.text, &Budget::DEFAULT, &mut used).unwrap();
        assert_eq!(shown.rows.len(), 7);
        assert_eq!(used.lines, 6);
        assert_eq!(read_admitted(&kept.text, &|| false).unwrap().rows.len(), 7);
    }

    #[test]
    fn an_unreadable_admitted_patch_is_unsupported_not_dropped() {
        let mut diff = diff_of(&[("src/a.rs", 1)]);
        diff.push_str("diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1,1 +1,1 @@\n a\n b\n");
        let opened = opened(diff, None).unwrap();
        let b = opened.batch.entries.iter().find(|e| e.path == "b").unwrap();
        assert_eq!(b.state, FileState::Unsupported);
        assert!(!opened.batch.shown.contains_key("b"));
    }

    #[test]
    fn an_open_cancelled_before_it_starts_sends_nothing() {
        let sent = RefCell::new(0);
        let get = |_: &str, _: &[(&str, &str)], _: &str, _: usize| -> Result<TextBody, GhError> {
            *sent.borrow_mut() += 1;
            Ok(TextBody::Complete(PULL.into()))
        };
        let out = open(&get, "o/r", 7, None, &Budget::DEFAULT, &|| true);
        assert_eq!(out.unwrap_err(), ReaderError::Cancelled);
        assert_eq!(*sent.borrow(), 0);
    }

    #[test]
    fn cancelling_stops_the_open() {
        // The identity read is the first request; cancelled after it.
        assert_eq!(
            opened(diff_of(&[("src/a.rs", 1)]), Some(1)).unwrap_err(),
            ReaderError::Cancelled
        );
    }
}
