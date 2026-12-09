//! Off the main thread: fetch a comparison, measure and admit each file,
//! and parse only what was admitted. Every file becomes one list entry and
//! one stream file in the same order (spec R10); a file without code in the
//! reader is a header-only placeholder whose header says why.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_component::diff::{DiffFile, DiffParseOptions};
use prmarmot_core::github::diff::{self, Fetched, ReaderError, Stopped};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::{self, Admission, Budget, Measure, Used};
use prmarmot_core::reader::comparison::{Evidence, ManifestFile, PullIdentity};
use prmarmot_core::reader::files::{placeholder_diff, FileEntry, FileState};
use prmarmot_core::reader::patch::{self, FilePatch};

/// Files appended to the reader in one go: the first open, or the pages a
/// Try again fetched.
pub struct Batch {
    pub entries: Vec<FileEntry>,
    /// One per entry whose header could be built, in entry order.
    pub files: Vec<DiffFile>,
    /// Text kept for deferred files, so Load file needs no request.
    pub deferred: HashMap<String, String>,
    pub stopped: Option<Stopped>,
    pub evidence: Evidence,
}

pub struct Opened {
    pub pull: PullIdentity,
    pub batch: Batch,
    pub used: Used,
    /// Paged by number rather than one diff by commits.
    pub paged: bool,
}

fn options() -> DiffParseOptions {
    DiffParseOptions::new().truncated_hunks(true)
}

/// The first open.
pub fn open(
    provider: &dyn Provider,
    repo: &str,
    number: u64,
    budget: &Budget,
    cancelled: &dyn Fn() -> bool,
) -> Result<Opened, ReaderError> {
    let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
        provider.get_text(path, query, accept, max)
    };
    let mut used = Used::default();
    match diff::fetch_comparison(&get, repo, number, cancelled)? {
        Fetched::Whole { pull, text } => {
            let mut scanned = patch::scan(&text);
            // One order for the list and the stream: full path (spec R10).
            scanned.sort_by(|a, b| a.path.cmp(&b.path));
            let items = scanned
                .iter()
                .map(|file| (file.clone(), &text[file.range.clone()]));
            let batch = admit(items, budget, &mut used, Evidence::Pinned, None, cancelled)?;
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
            let batch = admit_manifest(&files, budget, &mut used, evidence, stopped, cancelled)?;
            Ok(Opened {
                pull,
                batch,
                used,
                paged: true,
            })
        }
    }
}

/// Try again after a failed page: the pages from `page` on.
pub fn more(
    provider: &dyn Provider,
    pull: &PullIdentity,
    page: usize,
    budget: &Budget,
    used: Used,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Batch, Used), ReaderError> {
    let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
        provider.get_text(path, query, accept, max)
    };
    let (files, stopped, evidence) = diff::fetch_more(&get, pull, page, cancelled)?;
    admit_more(&files, budget, used, evidence, stopped, cancelled)
}

/// Admit a later page's files against the reader's usage when the request
/// started; returns what this batch itself charged.
fn admit_more(
    files: &[ManifestFile],
    budget: &Budget,
    mut used: Used,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Batch, Used), ReaderError> {
    let start = used;
    let batch = admit_manifest(files, budget, &mut used, evidence, stopped, cancelled)?;
    let charged = Used {
        bytes: used.bytes - start.bytes,
        lines: used.lines - start.lines,
    };
    Ok((batch, charged))
}

fn admit_manifest(
    list: &[ManifestFile],
    budget: &Budget,
    used: &mut Used,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Batch, ReaderError> {
    let texts: Vec<Option<String>> = list.iter().map(ManifestFile::to_git_diff).collect();
    let mut items = Vec::with_capacity(list.len());
    let mut absent = Vec::new();
    for (file, text) in list.iter().zip(&texts) {
        match text.as_deref().map(|t| (patch::scan(t), t)) {
            Some((scanned, text)) if !scanned.is_empty() => {
                let mut scanned = scanned.into_iter().next().expect("one file");
                // The manifest's counts are GitHub's own; keep them.
                scanned.additions = file.additions;
                scanned.deletions = file.deletions;
                items.push((scanned, text));
            }
            _ => absent.push(file),
        }
    }
    let mut batch = admit(
        items.into_iter(),
        budget,
        used,
        evidence,
        stopped,
        cancelled,
    )?;
    // GitHub listed these without a patch: a header that says so (R23).
    for file in absent {
        let entry = FileEntry {
            path: file.path.clone(),
            former_path: file.former_path.clone(),
            kind: file.kind,
            additions: file.additions,
            deletions: file.deletions,
            state: FileState::Withheld(admission::Withheld::NoPatch),
            metadata_only: false,
            mode_changed: false,
        };
        push_placeholder(&mut batch, entry);
    }
    // Keep list order: absent files were appended last; restore path order.
    sort_together(&mut batch);
    Ok(batch)
}

fn admit<'a>(
    items: impl Iterator<Item = (FilePatch, &'a str)>,
    budget: &Budget,
    used: &mut Used,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Batch, ReaderError> {
    let mut batch = Batch {
        entries: Vec::new(),
        files: Vec::new(),
        deferred: HashMap::new(),
        stopped,
        evidence,
    };
    // Deferred text is kept only while it could still be admitted on
    // request: never more than the reader's hard total.
    let mut retained = 0usize;
    for (file, text) in items {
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
        };
        match decision {
            Admission::Admit => match DiffFile::parse_with(text, options()) {
                Ok(parsed) if parsed.len() == 1 => {
                    batch.entries.push(entry);
                    batch.files.extend(parsed);
                    continue;
                }
                _ => entry.state = FileState::Unsupported,
            },
            Admission::Defer(_) => {
                if retained + text.len() <= budget.max_total_bytes {
                    retained += text.len();
                    batch.deferred.insert(entry.path.clone(), text.to_owned());
                }
            }
            Admission::Withhold(_) => {}
        }
        push_placeholder(&mut batch, entry);
    }
    Ok(batch)
}

/// The entry with a header-only stream file. Should the placeholder not
/// parse, the entry stays in the list without a stream header.
fn push_placeholder(batch: &mut Batch, entry: FileEntry) {
    if let Ok(mut parsed) = DiffFile::parse_with(&placeholder_diff(&entry), options()) {
        if parsed.len() == 1 {
            batch.files.push(parsed.remove(0));
        }
    }
    batch.entries.push(entry);
}

/// Path order for entries and for stream files, each independently: both
/// are keyed by path, so they line up again.
fn sort_together(batch: &mut Batch) {
    batch.entries.sort_by(|a, b| a.path.cmp(&b.path));
    batch.files.sort_by(|a, b| a.path().cmp(b.path()));
}

/// Load file: admit the kept text on request (hard ceilings still apply)
/// and parse it. `Err` carries the refusal for the header.
pub fn load_file(text: &str, budget: &Budget, used: &mut Used) -> Result<DiffFile, FileState> {
    let scanned = patch::scan(text);
    let Some(file) = scanned.first() else {
        return Err(FileState::Unsupported);
    };
    match admission::admit_on_request(&Measure::of(file), budget, used) {
        Admission::Admit => match DiffFile::parse_with(text, options()) {
            Ok(mut parsed) if parsed.len() == 1 => Ok(parsed.remove(0)),
            _ => Err(FileState::Unsupported),
        },
        other => Err(other.into()),
    }
}

/// The admission constants this build applies, for the morning list.
#[allow(dead_code)]
pub fn describe(budget: &Budget) -> String {
    format!(
        "auto file {} B / {} lines, line {} B, auto total {} B / {} lines; hard file {} B / {} lines, line {} B, total {} B / {} lines",
        budget.auto_file_bytes,
        budget.auto_file_lines,
        budget.auto_line_bytes,
        budget.auto_total_bytes,
        budget.auto_total_lines,
        budget.max_file_bytes,
        budget.max_file_lines,
        budget.max_line_bytes,
        budget.max_total_bytes,
        budget.max_total_lines,
    )
}

/// The code stream's load generations (spec §7: "never accumulate old
/// workers"). Each open, reload or Try again gets its own cancel flag, and
/// starting one sets the flag of the one it replaces, so that worker stops at
/// its next request or file instead of paging on for nobody.
#[derive(Debug, Default)]
pub struct Generations {
    current: Option<Arc<AtomicBool>>,
}

impl Generations {
    pub fn start(&mut self) -> Arc<AtomicBool> {
        self.stop();
        let flag = Arc::new(AtomicBool::new(false));
        self.current = Some(flag.clone());
        flag
    }

    /// Stop the generation in flight, if any.
    pub fn stop(&self) {
        if let Some(flag) = &self.current {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use prmarmot_core::reader::patch::ChangeKind;

    fn entry(path: &str, kind: ChangeKind, former: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: former.map(str::to_owned),
            kind,
            additions: 0,
            deletions: 0,
            state: FileState::Withheld(admission::Withheld::Binary),
            metadata_only: false,
            mode_changed: false,
        }
    }

    /// N1: each load generation has its own flag; starting the next one
    /// stops the one it replaces, and stopping the stream stops the last.
    #[test]
    fn a_new_generation_stops_the_one_it_replaces() {
        let mut stream = Generations::default();
        let first = stream.start();
        let second = stream.start();
        assert!(
            first.load(Ordering::Relaxed),
            "the replaced load keeps running"
        );
        assert!(!second.load(Ordering::Relaxed));
        stream.stop();
        assert!(second.load(Ordering::Relaxed));
    }

    /// N2: a Try again result reports only its own charge, so the reader
    /// adds it to whatever a Load file charged meanwhile.
    #[test]
    fn a_later_page_reports_only_what_it_charged() {
        let file = ManifestFile {
            path: "a.rs".into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: None,
            patch: Some("@@ -1 +1 @@\n-x\n+y\n".into()),
        };
        let before = Used {
            bytes: 5_000,
            lines: 50,
        };
        let (batch, charged) = admit_more(
            &[file],
            &Budget::DEFAULT,
            before,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        assert_eq!(batch.files.len(), 1);
        assert!(charged.lines > 0 && charged.lines < 10, "{charged:?}");
        assert!(charged.bytes < 1_000, "{charged:?}");
    }

    #[test]
    fn the_widget_reads_each_placeholder_under_its_own_path() {
        for case in [
            entry("src/a b.rs", ChangeKind::Modified, None),
            entry("new.rs", ChangeKind::Renamed, Some("old.rs")),
            entry("added.png", ChangeKind::Added, None),
            entry("gone.rs", ChangeKind::Removed, None),
            entry("caf\u{e9}.png", ChangeKind::Modified, None),
        ] {
            let text = placeholder_diff(&case);
            let parsed = DiffFile::parse_with(&text, options()).expect(&text);
            assert_eq!(parsed.len(), 1, "{text}");
            assert_eq!(parsed[0].path().as_str(), case.path, "{text}");
            assert_eq!(parsed[0].additions() + parsed[0].deletions(), 0);
        }
    }

    #[test]
    fn every_file_is_listed_once_in_path_order_and_only_admitted_code_is_parsed() {
        let diff = "\
diff --git a/b.rs b/b.rs
--- a/b.rs
+++ b/b.rs
@@ -1 +1 @@
-x
+y
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1 @@
-x
+y
diff --git a/pic.png b/pic.png
Binary files a/pic.png and b/pic.png differ
";
        let mut scanned = patch::scan(diff);
        scanned.sort_by(|a, b| a.path.cmp(&b.path));
        let items = scanned.iter().map(|f| (f.clone(), &diff[f.range.clone()]));
        let mut used = Used::default();
        let batch = admit(
            items,
            &Budget::DEFAULT,
            &mut used,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        let paths: Vec<&str> = batch.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["Cargo.lock", "b.rs", "pic.png"]);
        let stream: Vec<&str> = batch.files.iter().map(|f| f.path().as_str()).collect();
        assert_eq!(stream, paths);
        assert!(matches!(batch.entries[0].state, FileState::Deferred(_)));
        assert_eq!(batch.entries[1].state, FileState::Shown);
        assert!(matches!(batch.entries[2].state, FileState::Withheld(_)));
        // Only the lockfile's text is kept, for Load file.
        assert_eq!(batch.deferred.len(), 1);
        let text = &batch.deferred["Cargo.lock"];
        let loaded = load_file(text, &Budget::DEFAULT, &mut used).unwrap();
        assert_eq!(loaded.additions(), 1);
    }

    #[test]
    fn closing_stops_admission_between_files() {
        let diff = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-x\n+y\n";
        let scanned = patch::scan(diff);
        let items = scanned.iter().map(|f| (f.clone(), &diff[f.range.clone()]));
        let result = admit(
            items,
            &Budget::DEFAULT,
            &mut Used::default(),
            Evidence::Pinned,
            None,
            &|| true,
        );
        assert!(matches!(result, Err(ReaderError::Cancelled)));
    }
}
