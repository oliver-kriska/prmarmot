//! Off the main thread: fetch a comparison, measure and admit each file,
//! and parse only what was admitted. Every file becomes one list entry and
//! one stream file in the same order (spec R10); a file without code in the
//! reader is a header-only placeholder whose header says why.
//!
//! Syntax colouring stops at a per-file bound (`admission::MAX_SYNTAX_FILE_LINES`
//! lines, `admission::MAX_SYNTAX_FILE_BYTES` bytes): a larger file is parsed
//! as plain text, so its colouring is never prepared.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::SharedString;
use gpui_component::diff::{DiffFile, DiffParseOptions};
use prmarmot_core::github::diff::{Fetched, ReaderError, Stopped};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::{self, Admission, Budget, Measure, Used};
use prmarmot_core::reader::comparison::{Evidence, ManifestFile, PullIdentity};
use prmarmot_core::reader::files::{placeholder_diff, FileEntry, FileState};
use prmarmot_core::reader::more_lines;
use prmarmot_core::reader::patch::{self, FilePatch};
use prmarmot_core::reader::rows::{self, ChangedRange, ContextRun};
use prmarmot_core::reader::words::{self, Span};

/// Files appended to the reader in one go: the first open, or the pages a
/// Try again fetched.
pub struct Batch {
    pub entries: Vec<FileEntry>,
    /// One per entry whose header could be built, in entry order.
    pub files: Vec<DiffFile>,
    /// Text kept for deferred files, so Load file needs no request.
    pub deferred: HashMap<String, Kept>,
    /// Changed words of each admitted file inside the colouring bound
    /// (hub 1203 A), worked out here, off the main thread, once per batch.
    pub words: HashMap<String, Vec<Span>>,
    /// Changed line runs of each admitted file (hub 1223 #5), for a diff
    /// colour scheme that fills rows itself.
    pub runs: HashMap<String, Vec<ChangedRange>>,
    /// Unchanged runs of each admitted file: which old and new lines
    /// Unified draws as one row (review b8ef629 #2).
    pub contexts: HashMap<String, Vec<ContextRun>>,
    /// Files drawn plain past the colouring bound, by path, and the
    /// language each would have had (its header says so).
    pub bound: HashMap<String, SharedString>,
    /// The patches of admitted files that leave unchanged lines out, for
    /// Load unchanged lines (`more_lines::offered`).
    pub patches: Vec<(String, Arc<str>)>,
    pub stopped: Option<Stopped>,
    pub evidence: Evidence,
}

/// A deferred file's text and what admission measured of it, so Load
/// remaining files can count what fits without scanning it again.
#[derive(Debug, Clone)]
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
    known: Option<prmarmot_core::reader::comparison::PullIdentity>,
    budget: &Budget,
    cancelled: &dyn Fn() -> bool,
) -> Result<Opened, ReaderError> {
    let mut used = Used::default();
    let fetched = provider.reader_comparison(repo, number, known, cancelled)?;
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

/// Try again after a failed page: the pages from `page` on.
pub fn more(
    provider: &dyn Provider,
    pull: &PullIdentity,
    page: usize,
    budget: &Budget,
    used: Used,
    kept: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Batch, Used), ReaderError> {
    let (files, stopped, evidence) = provider.reader_more(pull, page, cancelled)?;
    admit_more(&files, budget, used, kept, evidence, stopped, cancelled)
}

/// Admit a later page's files against the reader's usage when the request
/// started; returns what this batch itself charged.
fn admit_more(
    files: &[ManifestFile],
    budget: &Budget,
    mut used: Used,
    kept: usize,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Batch, Used), ReaderError> {
    let start = used;
    let batch = admit_manifest(files, budget, &mut used, kept, evidence, stopped, cancelled)?;
    let charged = Used {
        bytes: used.bytes - start.bytes,
        lines: used.lines - start.lines,
    };
    Ok((batch, charged))
}

/// `kept`: deferred text this reader already keeps from earlier batches,
/// so the bound on kept text is the reader's, not one request's (P11).
fn admit_manifest(
    list: &[ManifestFile],
    budget: &Budget,
    used: &mut Used,
    kept: usize,
    evidence: Evidence,
    stopped: Option<Stopped>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Batch, ReaderError> {
    // One file's git diff at a time: only admitted and retained text stays
    // (N15; a second copy of every patch measured 2x the manifest).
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
    // GitHub listed these without a patch: a header that says so (R23).
    for file in absent {
        let entry = FileEntry {
            path: file.path.clone(),
            former_path: file.former_path.clone(),
            kind: file.kind,
            additions: file.additions,
            deletions: file.deletions,
            // Held back while paging: over what this reader holds (N15).
            state: FileState::Withheld(file.held_back.unwrap_or(admission::Withheld::NoPatch)),
            metadata_only: false,
            mode_changed: false,
            version: file.blob.clone(),
        };
        push_placeholder(&mut batch, entry);
    }
    // Keep list order: absent files were appended last; restore path order.
    sort_together(&mut batch);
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
        files: Vec::new(),
        deferred: HashMap::new(),
        words: HashMap::new(),
        runs: HashMap::new(),
        contexts: HashMap::new(),
        bound: HashMap::new(),
        patches: Vec::new(),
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
            Admission::Admit => match DiffFile::parse_with(text, options()) {
                Ok(mut parsed) if parsed.len() == 1 => {
                    let marked = words_within_bound(text, &Measure::of(&file), cancelled);
                    if !marked.is_empty() {
                        batch.words.insert(entry.path.clone(), marked);
                    }
                    let runs = rows::changed_ranges(text);
                    if !runs.is_empty() {
                        batch.runs.insert(entry.path.clone(), runs);
                    }
                    let context = rows::context_runs(text);
                    if !context.is_empty() {
                        batch.contexts.insert(entry.path.clone(), context);
                    }
                    let (parsed, bound) = plain_if_large(parsed.remove(0), &Measure::of(&file));
                    if let Some(language) = bound {
                        batch.bound.insert(entry.path.clone(), language);
                    }
                    if more_lines::offered(text) {
                        batch.patches.push((entry.path.clone(), Arc::from(text)));
                    }
                    batch.entries.push(entry);
                    batch.files.push(parsed);
                    continue;
                }
                _ => entry.state = FileState::Unsupported,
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
                    entry.state = FileState::Withheld(admission::Withheld::OverReaderLimit);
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

/// Past the colouring bound a file is plain text: the kit skips "text"
/// when it prepares syntax (see the module header). Inside it, the
/// reader's own name for the file where it has one. Past it, also the
/// language the file would have had.
fn plain_if_large(file: DiffFile, measure: &Measure) -> (DiffFile, Option<SharedString>) {
    // Measurement only: what colouring a file past the bound would cost.
    #[cfg(all(test, feature = "shots"))]
    if SHOTS_KEEP_COLOUR.load(Ordering::Relaxed) {
        let small = Measure {
            bytes: 0,
            lines: 0,
            ..measure.clone()
        };
        return super::syntax::coloured_as(file, &small);
    }
    super::syntax::coloured_as(file, measure)
}

/// A scene that measures colouring past the bound sets this (the scenes
/// run one at a time).
#[cfg(all(test, feature = "shots"))]
pub(crate) static SHOTS_KEEP_COLOUR: AtomicBool = AtomicBool::new(false);

/// Changed words of one file's patch, or none past the colouring bound:
/// there the file stays row-only, the same bound that keeps it plain.
fn words_within_bound(text: &str, measure: &Measure, cancelled: &dyn Fn() -> bool) -> Vec<Span> {
    if admission::coloured(measure) {
        words::changed_words_within(text, words::MAX_WORD_CELLS, cancelled)
    } else {
        Vec::new()
    }
}

/// The changed words of a file loaded on request, for a background task:
/// Load file parses on the main thread, the words come after.
pub fn words_of_loaded(text: &str) -> Vec<Span> {
    patch::scan(text)
        .first()
        .map(|file| words_within_bound(text, &Measure::of(file), &|| false))
        .unwrap_or_default()
}

/// Load file: admit the kept text on request (hard ceilings still apply)
/// and parse it, with the language it would have had past the colouring
/// bound. `Err` carries the refusal for the header.
pub fn load_file(
    text: &str,
    budget: &Budget,
    used: &mut Used,
) -> Result<(DiffFile, Option<SharedString>), FileState> {
    let scanned = patch::scan(text);
    let Some(file) = scanned.first() else {
        return Err(FileState::Unsupported);
    };
    match admission::admit_on_request(&Measure::of(file), budget, used) {
        Admission::Admit => match DiffFile::parse_with(text, options()) {
            Ok(mut parsed) if parsed.len() == 1 => {
                Ok(plain_if_large(parsed.remove(0), &Measure::of(file)))
            }
            _ => Err(FileState::Unsupported),
        },
        other => Err(other.into()),
    }
}

/// Files Load remaining files admitted on the main thread, parsed here, off
/// it: each one's stream file (or why it could not be shown), and the
/// changed words, line runs and unchanged runs a batch would carry.
pub struct Prepared {
    pub files: Vec<(String, Result<DiffFile, FileState>)>,
    /// As [`Batch::bound`].
    pub bound: HashMap<String, SharedString>,
    pub words: HashMap<String, Vec<Span>>,
    pub runs: HashMap<String, Vec<ChangedRange>>,
    pub contexts: HashMap<String, Vec<ContextRun>>,
    /// As [`Batch::patches`].
    pub patches: Vec<(String, Arc<str>)>,
}

/// Parse files already admitted and charged (Load remaining files). The
/// text is dropped as each file is parsed; only the parsed files stay.
pub fn prepare_loaded(
    items: Vec<(String, String)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Prepared, ReaderError> {
    prepare(items, cancelled, true)
}

/// A file whose unchanged lines were put into its patch, parsed like a
/// loaded one; its patch is not held again (it leaves nothing out).
pub fn prepare_spliced(path: String, text: String) -> Result<Prepared, ReaderError> {
    prepare(vec![(path, text)], &|| false, false)
}

fn prepare(
    items: Vec<(String, String)>,
    cancelled: &dyn Fn() -> bool,
    hold: bool,
) -> Result<Prepared, ReaderError> {
    let mut prepared = Prepared {
        files: Vec::with_capacity(items.len()),
        bound: HashMap::new(),
        words: HashMap::new(),
        runs: HashMap::new(),
        contexts: HashMap::new(),
        patches: Vec::new(),
    };
    for (path, text) in items {
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        if hold && more_lines::offered(&text) {
            prepared
                .patches
                .push((path.clone(), Arc::from(text.as_str())));
        }
        let scanned = patch::scan(&text);
        let parsed = scanned.first().and_then(|file| {
            let mut parsed = DiffFile::parse_with(&text, options()).ok()?;
            (parsed.len() == 1).then(|| (file, parsed.remove(0)))
        });
        let Some((file, parsed)) = parsed else {
            prepared.files.push((path, Err(FileState::Unsupported)));
            continue;
        };
        let measure = Measure::of(file);
        let marked = words_within_bound(&text, &measure, cancelled);
        if !marked.is_empty() {
            prepared.words.insert(path.clone(), marked);
        }
        let runs = rows::changed_ranges(&text);
        if !runs.is_empty() {
            prepared.runs.insert(path.clone(), runs);
        }
        let context = rows::context_runs(&text);
        if !context.is_empty() {
            prepared.contexts.insert(path.clone(), context);
        }
        let (parsed, bound) = plain_if_large(parsed, &measure);
        if let Some(language) = bound {
            prepared.bound.insert(path.clone(), language);
        }
        prepared.files.push((path, Ok(parsed)));
    }
    Ok(prepared)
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

/// A generation dropped with its owner stops: a Ready replaced by a reload
/// stops its Load remaining files at the next file.
impl Drop for Generations {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use prmarmot_core::reader::admission::Withheld;
    use prmarmot_core::reader::patch::ChangeKind;

    #[test]
    fn a_file_past_the_colouring_bound_is_parsed_as_plain_text() {
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let measure = |lines| Measure {
            path: "src/a.rs",
            bytes: text.len(),
            lines,
            longest_line: 1,
            binary: false,
            patch_present: true,
        };
        let parse = || DiffFile::parse_with(text, options()).unwrap().remove(0);
        let (small, bound) = plain_if_large(parse(), &measure(2));
        assert_ne!(small.language().as_ref(), "text");
        assert_eq!(bound, None);
        let (large, bound) =
            plain_if_large(parse(), &measure(admission::MAX_SYNTAX_FILE_LINES + 1));
        assert_eq!(large.language().as_ref(), "text");
        assert_eq!(bound.as_deref(), Some("rust"));
    }

    /// Hub 1203 A: changed words are worked out inside the colouring bound
    /// only; past it the file stays row-only.
    #[test]
    fn changed_words_stop_at_the_colouring_bound() {
        let text = "diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1 +1 @@\n-version = \"0.28.5\"\n+version = \"0.28.6\"\n";
        let measure = |lines| Measure {
            path: "Cargo.lock",
            bytes: text.len(),
            lines,
            longest_line: 20,
            binary: false,
            patch_present: true,
        };
        assert_eq!(words_within_bound(text, &measure(2), &|| false).len(), 2);
        assert!(words_within_bound(
            text,
            &measure(admission::MAX_SYNTAX_FILE_LINES + 1),
            &|| false
        )
        .is_empty());
        assert_eq!(words_of_loaded(text).len(), 2);
    }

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
            version: None,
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

    /// R4's counter: every start stops the generation before it and gets a
    /// fresh flag, so A, B, A again leaves the first A stopped. That late
    /// work checks this flag before installing is the loaders' part and is
    /// not modelled here (review b8ef629).
    #[test]
    fn each_start_stops_the_generation_before_it() {
        let mut stream = Generations::default();
        let a = stream.start();
        let b = stream.start();
        let a_again = stream.start();
        assert!(a.load(Ordering::Relaxed) && b.load(Ordering::Relaxed));
        assert!(!a_again.load(Ordering::Relaxed));
        assert!(!Arc::ptr_eq(&a, &a_again));
    }

    /// Viewed marks need each file's blob: from the whole diff's `index`
    /// line, or GitHub's `sha` in the paged list, patch or not.
    #[test]
    fn every_entry_carries_its_blob_from_either_source() {
        let diff = "diff --git a/a.rs b/a.rs\nindex 1111111..2222222 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n";
        let scanned = patch::scan(diff);
        let items = scanned.iter().map(|f| (f.clone(), &diff[f.range.clone()]));
        let mut used = Used::default();
        let batch = admit(
            items,
            &Budget::DEFAULT,
            &mut used,
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        assert_eq!(batch.entries[0].version.as_deref(), Some("2222222"));

        let listed = |path: &str, patch: Option<&str>| ManifestFile {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: Some(format!("{path}0000000abc").replace('.', "")),
            patch: patch.map(str::to_owned),
            held_back: None,
        };
        let files = [
            listed("b", Some("@@ -1 +1 @@\n-x\n+y\n")),
            listed("c", None),
        ];
        let (batch, _) = admit_more(
            &files,
            &Budget::DEFAULT,
            Used::default(),
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        let versions: Vec<_> = batch.entries.iter().map(|e| e.version.as_deref()).collect();
        assert_eq!(versions, [Some("b0000000abc"), Some("c0000000abc")]);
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
            held_back: None,
        };
        let before = Used {
            bytes: 5_000,
            lines: 50,
        };
        let (batch, charged) = admit_more(
            &[file],
            &Budget::DEFAULT,
            before,
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        assert_eq!(batch.files.len(), 1);
        assert!(charged.lines > 0 && charged.lines < 10, "{charged:?}");
        assert!(charged.bytes < 1_000, "{charged:?}");
    }

    /// N15: a file whose patch paging held back, and a deferred file whose
    /// text could not be kept, are over what this reader has left; neither
    /// offers a Load file that could not load anything.
    #[test]
    fn a_file_without_kept_text_offers_no_load() {
        let file = |path: &str, patch: Option<String>, held_back: Option<Withheld>| ManifestFile {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: None,
            patch,
            held_back,
        };
        let mut big = String::from("@@ -1,200 +1,200 @@\n");
        while big.len() < 4_000 {
            big.push_str("-old line of text\n+new line of text\n");
        }
        let list = vec![
            file("a.rs", Some(big.clone()), None),
            file("b.rs", Some(big.clone()), None),
            file("c.rs", None, Some(Withheld::OverReaderLimit)),
        ];
        // Room to admit nothing and to keep one deferred file's text.
        let budget = Budget {
            auto_total_bytes: 100,
            max_total_bytes: 6_000,
            ..Budget::DEFAULT
        };
        let mut used = Used::default();
        let batch = admit_manifest(
            &list,
            &budget,
            &mut used,
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        let state = |path: &str| {
            let entry = batch.entries.iter().find(|e| e.path == path).unwrap();
            (entry.state, entry.loadable())
        };
        assert!(state("a.rs").1, "kept: loadable");
        assert!(batch.deferred.contains_key("a.rs"));
        let over = FileState::Withheld(admission::Withheld::OverReaderLimit);
        assert_eq!(state("b.rs"), (over, false), "not kept");
        assert_eq!(state("c.rs"), (over, false), "held back while paging");
    }

    /// P11: text kept for Load file is bounded per reader: a Try again
    /// starts from what earlier batches already keep.
    #[test]
    fn kept_text_is_bounded_per_reader_not_per_request() {
        let mut big = String::from("@@ -1,200 +1,200 @@\n");
        while big.len() < 4_000 {
            big.push_str("-old line of text\n+new line of text\n");
        }
        let list = vec![ManifestFile {
            path: "a.rs".into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: None,
            patch: Some(big),
            held_back: None,
        }];
        let budget = Budget {
            auto_total_bytes: 100,
            max_total_bytes: 6_000,
            ..Budget::DEFAULT
        };
        // Alone it would be kept; after 5,000 bytes kept already, not.
        let mut used = Used::default();
        let fresh = admit_manifest(
            &list,
            &budget,
            &mut used,
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        assert!(fresh.deferred.contains_key("a.rs"));
        let mut used = Used::default();
        let later = admit_manifest(
            &list,
            &budget,
            &mut used,
            5_000,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        assert!(later.deferred.is_empty());
        assert_eq!(
            later.entries[0].state,
            FileState::Withheld(admission::Withheld::OverReaderLimit)
        );
    }

    /// N15: a paged open converts and admits one file at a time, so the
    /// peak holds the admitted and retained text, never a second copy of the
    /// whole manifest. Measured with this thread's own allocations.
    #[test]
    fn a_paged_open_never_holds_a_second_copy_of_every_patch() {
        let mut hunk = String::from("@@ -1,400 +1,400 @@\n");
        while hunk.len() < 32 * 1024 {
            hunk.push_str("-old line of text here\n+new line of text here\n");
        }
        let list: Vec<ManifestFile> = (0..300)
            .map(|i| ManifestFile {
                path: format!("src/f{i:03}.rs"),
                former_path: None,
                kind: ChangeKind::Modified,
                additions: 1,
                deletions: 1,
                blob: None,
                patch: Some(hunk.clone()),
                held_back: None,
            })
            .collect();
        let budget = Budget {
            auto_total_bytes: 100 * 1024,
            max_total_bytes: 100 * 1024,
            ..Budget::DEFAULT
        };
        let start = alloc_probe::reset();
        let mut used = Used::default();
        let batch = admit_manifest(
            &list,
            &budget,
            &mut used,
            0,
            Evidence::Pinned,
            None,
            &|| false,
        )
        .unwrap();
        let peak = alloc_probe::peak() - start;
        assert_eq!(batch.entries.len(), 300);
        // The patches alone are 9.4 MiB; one copy of them all is the bug.
        assert!(peak < 3 * 1024 * 1024, "peak {} KiB", peak / 1024);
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
            0,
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
        let kept = &batch.deferred["Cargo.lock"];
        let measured = patch::scan(&kept.text);
        assert_eq!(kept.measure("Cargo.lock"), Measure::of(&measured[0]));
        let (loaded, bound) = load_file(&kept.text, &Budget::DEFAULT, &mut used).unwrap();
        assert_eq!(loaded.additions(), 1);
        assert_eq!(bound, None);
        // The reader's own name for it: the kit's detection leaves it plain.
        assert_eq!(loaded.language().as_ref(), "toml");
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
            0,
            Evidence::Pinned,
            None,
            &|| true,
        );
        assert!(matches!(result, Err(ReaderError::Cancelled)));
    }

    /// Load remaining files parses off the main thread what the main thread
    /// admitted: each file in the order given, its runs beside it, and a
    /// text that is no patch says so instead of vanishing.
    #[test]
    fn load_remaining_parses_what_was_admitted_in_order() {
        let a = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-let x = 1;\n+let x = 2;\n";
        let items = vec![
            ("a.rs".to_owned(), a.to_owned()),
            ("b.rs".to_owned(), "not a patch".to_owned()),
        ];
        let prepared = prepare_loaded(items.clone(), &|| false).unwrap();
        let paths: Vec<&str> = prepared.files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["a.rs", "b.rs"]);
        assert!(prepared.files[0]
            .1
            .as_ref()
            .is_ok_and(|f| f.path() == "a.rs"));
        assert_eq!(
            prepared.files[1].1.as_ref().err(),
            Some(&FileState::Unsupported)
        );
        assert!(prepared.runs.contains_key("a.rs"));
        assert!(prepared.words.contains_key("a.rs"));
        assert!(matches!(
            prepare_loaded(items, &|| true),
            Err(ReaderError::Cancelled)
        ));
    }
}

/// Counts this thread's live heap bytes, for tests that bound a peak.
#[cfg(test)]
mod alloc_probe {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<isize> = const { Cell::new(0) };
        static PEAK: Cell<isize> = const { Cell::new(0) };
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            add(layout.size() as isize);
            // SAFETY: forwarded unchanged to the system allocator.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            add(-(layout.size() as isize));
            // SAFETY: `ptr` came from `alloc` above with this layout.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    fn add(delta: isize) {
        let _ = NOW.try_with(|now| {
            now.set(now.get() + delta);
            let _ = PEAK.try_with(|peak| peak.set(peak.get().max(now.get())));
        });
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// Starts a new peak at the current level and returns that level.
    pub fn reset() -> usize {
        let now = NOW.with(Cell::get);
        PEAK.with(|peak| peak.set(now));
        now.max(0) as usize
    }

    pub fn peak() -> usize {
        PEAK.with(Cell::get).max(0) as usize
    }
}

/// Core's row parser (`prmarmot_core::reader::lines`, for the iPad) must
/// read every patch the way this reader's kit does: the same lines on each
/// side with the same numbers and text, and the same patches refused.
#[cfg(test)]
mod lines_parity {
    use super::{patch, Budget, Evidence, FileEntry, FileState, Used};
    use gpui_component::diff::{DiffFile, DiffSide};
    use prmarmot_core::reader::lines::{self, LineKind};

    type Side = Vec<(u8, usize, String)>;

    fn kit(patch: &str) -> Option<Side> {
        let mut parsed = DiffFile::parse_with(patch, super::options()).ok()?;
        if parsed.len() != 1 {
            return None;
        }
        let file = parsed.remove(0);
        let mut out: Side = file
            .source_lines()
            .map(|(at, text)| {
                let side = match at.side() {
                    DiffSide::Original => 0,
                    DiffSide::Modified => 1,
                };
                (side, at.line(), text.to_string())
            })
            .collect();
        out.sort();
        Some(out)
    }

    fn core(patch: &str) -> Option<Side> {
        let rows = lines::parse(patch).ok()?;
        let mut out: Side = Vec::new();
        for row in &rows {
            let text = row.text(patch).to_owned();
            // The kit lists an unchanged line once, on the new side.
            if row.kind == LineKind::Removed {
                out.push((0, row.old as usize, text.clone()));
            }
            if matches!(row.kind, LineKind::Context | LineKind::Added) {
                out.push((1, row.new as usize, text));
            }
        }
        out.sort();
        Some(out)
    }

    fn agree(patch: &str) -> Result<(), String> {
        let (kit, core) = (kit(patch), core(patch));
        // A file the kit reads without source lines (binary, rename) has
        // no rows in core either; the kit refusing means Unsupported.
        match (&kit, &core) {
            (Some(k), Some(c)) if k == c => Ok(()),
            (None, None) => Ok(()),
            _ => Err(format!("kit {kit:?}\ncore {core:?}")),
        }
    }

    /// Hand-written edge cases (hub 1541), each named. Real pull-request
    /// content is never committed; the corpus run stays outside the repo.
    const CASES: &[(&str, &str)] = &[
        (
            "hunk header with a function suffix, an empty context line",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,4 +1,5 @@ fn f()\n a\n-b\n+c\n+d\n\n e\n",
        ),
        (
            "no newline at end of file, both sides",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n\\ No newline at end of file\n",
        ),
        (
            "truncated hunk (fewer lines than its counts)",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,10 +1,10 @@\n a\n-b\n+c\n",
        ),
        (
            "new file",
            "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n+++ b/x\n@@ -0,0 +1,2 @@\n+a\n+b\n",
        ),
        (
            "deleted file",
            "diff --git a/x b/x\ndeleted file mode 100644\n--- a/x\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n",
        ),
        (
            "empty new file: no hunk",
            "diff --git a/e b/e\nnew file mode 100644\nindex 0000000..e69de29\n",
        ),
        (
            "hunk exceeding its counts (refused by both)",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n a\n b\n",
        ),
        (
            "overlapping hunks (refused by both)",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -5,1 +5,1 @@\n a\n@@ -5,1 +5,1 @@\n a\n",
        ),
        (
            "binary file",
            "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n",
        ),
        (
            "rename with no hunk",
            "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n",
        ),
        (
            "rename with a hunk",
            "diff --git a/a b/b\nsimilarity index 80%\nrename from a\nrename to b\n--- a/a\n+++ b/b\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n",
        ),
        (
            "CRLF line ends in the code",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\r\n-b\r\n+c\r\n d\r\n",
        ),
        (
            "invalid UTF-8 already replaced by U+FFFD",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\u{FFFD}\n-b\u{FFFD}c\n+b\n",
        ),
        (
            "two hunks, the second after a gap",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n@@ -20,2 +20,3 @@ mod m\n y\n+z\n z\n",
        ),
    ];

    /// Cases where core reads a patch differently from the kit on purpose,
    /// with the reason. Each must still differ: if the two converge, the
    /// entry goes.
    const ON_PURPOSE: &[(&str, &str)] = &[];

    #[test]
    fn tricky_patches_read_alike() {
        for (name, patch) in CASES {
            let on_purpose = ON_PURPOSE.iter().find(|(case, _)| case == name);
            match (agree(patch), on_purpose) {
                (Ok(()), None) => {}
                (Err(why), Some(_)) => drop(why),
                (Err(why), None) => panic!("{name}: core and the kit differ\n{why}"),
                (Ok(()), Some((_, reason))) => {
                    panic!("{name}: listed as differing ({reason}) but now agrees")
                }
            }
        }
    }

    /// The kit's source lines in order (Find's text and the stepping
    /// order), the runs resume takes as evidence, and the header blobs,
    /// read by the desktop through the kit and by core from its rows.
    fn evidence_agree(patch: &str) -> Result<(), String> {
        use prmarmot_core::reader::place::Side as PlaceSide;
        let Ok(mut parsed) = DiffFile::parse_with(patch, super::options()) else {
            return Ok(());
        };
        if parsed.len() != 1 {
            return Ok(());
        }
        let file = parsed.remove(0);
        let Ok(rows) = lines::parse(patch) else {
            return Err("core refused what the kit read".into());
        };
        let kit_lines: Vec<(u8, usize, String)> = file
            .source_lines()
            .map(|(at, text)| {
                let side = match at.side() {
                    DiffSide::Original => 0,
                    DiffSide::Modified => 1,
                };
                (side, at.line(), text.to_string())
            })
            .collect();
        let core_lines: Vec<(u8, usize, String)> = lines::source_lines(&rows)
            .map(|(side, line, ix)| {
                let side = match side {
                    PlaceSide::Old => 0,
                    PlaceSide::New => 1,
                };
                (side, line as usize, rows[ix].text(patch).to_owned())
            })
            .collect();
        if kit_lines != core_lines {
            return Err(format!(
                "source lines\n kit:  {kit_lines:?}\n core: {core_lines:?}"
            ));
        }
        let (kit_runs, core_runs) = (crate::reader::places::file_runs(&file), lines::runs(&rows));
        if kit_runs != core_runs {
            return Err(format!("runs\n kit:  {kit_runs:?}\n core: {core_runs:?}"));
        }
        let (kit_blobs, core_blobs) = (
            crate::reader::places::header_blobs(&file),
            prmarmot_core::reader::resume::header_blobs(patch),
        );
        if kit_blobs != core_blobs {
            return Err(format!(
                "blobs\n kit:  {kit_blobs:?}\n core: {core_blobs:?}"
            ));
        }
        Ok(())
    }

    /// Patches for the order and evidence beyond [`CASES`].
    const EVIDENCE_CASES: &[(&str, &str)] = &[
        (
            "interleaved removals and additions in one run",
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,5 +1,5 @@\n a\n-b\n+B\n-c\n+C\n d\n-e\n+E\n",
        ),
        (
            "an index line with a mode, and two hunks",
            "diff --git a/x b/x\nindex 1234567..89abcde 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+b\n c\n@@ -10,2 +10,3 @@\n k\n+l\n m\n",
        ),
        (
            "a new file: an all-zero old blob is no evidence",
            "diff --git a/n b/n\nnew file mode 100644\nindex 0000000..abcdef1\n--- /dev/null\n+++ b/n\n@@ -0,0 +1,2 @@\n+x\n+y\n",
        ),
        (
            "a short or non-hex blob is no evidence",
            "diff --git a/x b/x\nindex 12ab..xyz1234 100644\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
        ),
        (
            "removals then additions with context between",
            "diff --git a/x b/x\nindex aaaaaaa..bbbbbbb\n--- a/x\n+++ b/x\n@@ -3,6 +3,6 @@\n-a\n-b\n c\n+d\n+e\n f\n g\n",
        ),
    ];

    #[test]
    fn find_lines_runs_and_blobs_agree() {
        for (name, patch) in CASES.iter().chain(EVIDENCE_CASES) {
            if let Err(why) = evidence_agree(patch) {
                panic!("{name}: {why}");
            }
        }
    }

    const PULL: &str = r#"{"node_id":"PR_x","number":7,"title":"T","html_url":"https://github.com/o/r/pull/7","state":"open","changed_files":3,"user":{"login":"sam"},"base":{"ref":"main","sha":"aaaaaaa"},"head":{"ref":"f","sha":"bbbbbbb"}}"#;

    type Composed = (Vec<FileEntry>, Used, Vec<String>);

    /// The desktop's batch of a whole diff, as `open` builds it.
    fn desktop_batch(diff: &str, budget: &Budget) -> (super::Batch, Used) {
        let mut scanned = patch::scan(diff);
        scanned.sort_by(|a, b| a.path.cmp(&b.path));
        let items = scanned
            .iter()
            .map(|file| (file.clone(), &diff[file.range.clone()]));
        let mut used = Used::default();
        let batch = super::admit(items, budget, &mut used, 0, Evidence::Pinned, None, &|| {
            false
        })
        .unwrap();
        (batch, used)
    }

    /// Core's open, for the iPad, over the same diff.
    fn core_opened(diff: &str, budget: &Budget) -> prmarmot_core::reader::load::Opened {
        let get = |path: &str, _: &[(&str, &str)], _: &str, _: usize| {
            Ok(prmarmot_core::github::TextBody::Complete(
                if path.contains("/compare/") {
                    diff
                } else {
                    PULL
                }
                .to_owned(),
            ))
        };
        prmarmot_core::reader::load::open(&get, "o/r", 7, None, budget, &|| false).unwrap()
    }

    fn desktop(diff: &str) -> Composed {
        let (batch, used) = desktop_batch(diff, &Budget::DEFAULT);
        let mut kept: Vec<_> = batch.deferred.into_keys().collect();
        kept.sort();
        (batch.entries, used, kept)
    }

    fn core_composed(diff: &str) -> Composed {
        let opened = core_opened(diff, &Budget::DEFAULT);
        let mut kept: Vec<_> = opened.batch.deferred.into_keys().collect();
        kept.sort();
        (opened.batch.entries, opened.used, kept)
    }

    #[test]
    fn the_compositions_agree_on_a_mixed_diff() {
        let diff: String = CASES
            .iter()
            .enumerate()
            .map(|(i, (_, patch))| patch.replace(" a/x", &format!(" a/f{i:02}")).replace(" b/x", &format!(" b/f{i:02}")))
            .chain([
                "diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,1 +1,1 @@\n-a\n+b\n".to_owned(),
            ])
            .collect();
        let (desktop, core) = (desktop(&diff), core_composed(&diff));
        assert_eq!(desktop, core);
        assert!(core.0.iter().any(|e| e.state == FileState::Unsupported));
        assert!(!core.2.is_empty(), "a file was deferred");
    }

    /// Files of `n` changed lines each, in path order, plus a lockfile
    /// whose patch cannot be read (deferred by rule, so read only on Load).
    fn sized_diff(files: &[(&str, usize)]) -> String {
        let mut out = String::new();
        for (path, n) in files {
            out.push_str(&format!(
                "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,{n} +1,{n} @@\n"
            ));
            for i in 0..*n {
                out.push_str(&format!("-old {i}\n+new {i}\n"));
            }
        }
        out.push_str("diff --git a/z/Cargo.lock b/z/Cargo.lock\n--- a/z/Cargo.lock\n+++ b/z/Cargo.lock\n@@ -1,1 +1,1 @@\n a\n b\n");
        out
    }

    /// A budget small enough that the open defers files and Load remaining
    /// files must refuse one and still take a later, smaller one.
    const SMALL: Budget = Budget {
        auto_total_lines: 12,
        max_total_lines: 40,
        ..Budget::DEFAULT
    };

    fn files() -> String {
        sized_diff(&[("a", 4), ("b", 4), ("c", 6), ("d", 12), ("e", 3), ("f", 2)])
    }

    #[test]
    fn load_file_agrees() {
        let diff = files();
        let (desktop, mut desktop_used) = desktop_batch(&diff, &SMALL);
        let core = core_opened(&diff, &SMALL);
        let mut core_used = core.used;
        let mut paths: Vec<_> = desktop.deferred.keys().cloned().collect();
        paths.sort();
        assert!(paths.len() >= 3, "{paths:?}");
        for path in paths {
            let d = super::load_file(&desktop.deferred[&path].text, &SMALL, &mut desktop_used);
            let c = prmarmot_core::reader::load::load_file(
                &core.batch.deferred[&path].text,
                &SMALL,
                &mut core_used,
            );
            match (&d, &c) {
                (Ok(_), Ok(_)) => {}
                (Err(d), Err(c)) => assert_eq!(d, c, "{path}"),
                _ => panic!("{path}: desktop ok {}, core ok {}", d.is_ok(), c.is_ok()),
            }
            assert_eq!(desktop_used, core_used, "{path}");
        }
    }

    /// The desktop's Load remaining files, from its own building blocks in
    /// the order `src/reader.rs` composes them (`remaining_measures`,
    /// `load_remaining`, `finish_remaining`): the view itself needs GPUI.
    fn desktop_remaining(
        entries: &mut [FileEntry],
        deferred: &mut std::collections::HashMap<String, super::Kept>,
        used: &mut Used,
    ) -> (Vec<String>, String) {
        use prmarmot_core::reader::admission::{self, Admission};
        let picked: Vec<(usize, String)> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| deferred.contains_key(&entry.path))
            .map(|(at, entry)| (at, entry.path.clone()))
            .collect();
        let decisions = {
            let measures: Vec<_> = picked
                .iter()
                .filter_map(|(_, path)| Some(deferred.get(path)?.measure(path)))
                .collect();
            admission::admit_remaining(&measures, &SMALL, used)
        };
        let (mut items, mut refused) = (Vec::new(), 0);
        for ((at, path), decision) in picked.into_iter().zip(decisions) {
            let kept = deferred.remove(&path).unwrap();
            match decision {
                Admission::Admit => items.push((path, kept.text)),
                other => {
                    entries[at].state = other.into();
                    refused += 1;
                }
            }
        }
        let prepared = super::prepare_loaded(items, &|| false).unwrap();
        let (mut loaded, mut failed) = (Vec::new(), 0);
        for (path, result) in prepared.files {
            let at = entries.iter().position(|e| e.path == path).unwrap();
            match result {
                Ok(_) => {
                    entries[at].state = FileState::Shown;
                    loaded.push(path);
                }
                Err(state) => {
                    entries[at].state = state;
                    failed += 1;
                }
            }
        }
        let sentence =
            prmarmot_core::reader::copy::loaded_remaining(loaded.len(), refused + failed);
        (loaded, sentence)
    }

    #[test]
    fn load_remaining_files_agrees() {
        let diff = files();
        let (desktop, mut desktop_used) = desktop_batch(&diff, &SMALL);
        let (mut d_entries, mut d_deferred) = (desktop.entries, desktop.deferred);
        let core = core_opened(&diff, &SMALL);
        let mut core_used = core.used;
        let (mut c_entries, mut c_shown, mut c_deferred) =
            (core.batch.entries, core.batch.shown, core.batch.deferred);
        assert_eq!(d_entries, c_entries, "the opens agree first");

        let (d_loaded, d_sentence) =
            desktop_remaining(&mut d_entries, &mut d_deferred, &mut desktop_used);
        let out = prmarmot_core::reader::load::load_remaining(
            &mut c_entries,
            &mut c_shown,
            &mut c_deferred,
            &SMALL,
            &mut core_used,
            &|| false,
        );
        let c_sentence =
            prmarmot_core::reader::copy::loaded_remaining(out.loaded, out.browser_only);
        let c_loaded: Vec<_> = c_entries
            .iter()
            .filter(|e| e.state == FileState::Shown && d_loaded.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();

        assert_eq!(d_entries, c_entries, "states after the batch");
        assert_eq!(desktop_used, core_used);
        assert_eq!(d_loaded, c_loaded, "loaded, in list order");
        assert_eq!(out.loaded, d_loaded.len());
        assert_eq!(d_sentence, c_sentence);
        assert!(d_deferred.is_empty() && c_deferred.is_empty());
        // The scenario covers what it claims: something loaded, something
        // refused by admission, the unreadable lockfile.
        assert!(out.loaded > 0 && out.browser_only >= 2, "{out:?}");
        assert!(c_entries
            .iter()
            .any(|e| matches!(e.state, FileState::Withheld(_))));
        assert_eq!(
            c_entries
                .iter()
                .find(|e| e.path == "z/Cargo.lock")
                .unwrap()
                .state,
            FileState::Unsupported
        );
    }

    /// Where core's Load remaining files differs from the desktop's on
    /// purpose, with the reason. The test below pins core's side (texts
    /// kept, charge given back) and the desktop's (the prepared batch
    /// answers Cancelled); the view's dropping of the batch is glue in
    /// src/reader.rs that no test here reaches.
    const LOAD_ON_PURPOSE: &[(&str, &str)] = &[(
        "Load remaining files cancelled part-way",
        "core keeps each unread file's text and gives its charge back, so a \
         later Load remaining files can still bring it in; the desktop view \
         drops the whole prepared batch (prepare_loaded answers Cancelled) \
         and the texts it took out of `deferred` are gone (hub 1552)",
    )];

    #[test]
    fn a_cancelled_load_remaining_differs_on_purpose() {
        assert_eq!(LOAD_ON_PURPOSE.len(), 1);
        let diff = files();
        let (desktop, desktop_used) = desktop_batch(&diff, &SMALL);
        let core = core_opened(&diff, &SMALL);
        assert_eq!(desktop_used, core.used);

        // The desktop: admission charges, then the cancelled parse answers
        // Cancelled and the view keeps nothing of the batch.
        let items: Vec<(String, String)> = desktop
            .deferred
            .iter()
            .map(|(path, kept)| (path.clone(), kept.text.clone()))
            .collect();
        assert!(!items.is_empty());
        assert!(matches!(
            super::prepare_loaded(items, &|| true),
            Err(prmarmot_core::github::diff::ReaderError::Cancelled)
        ));

        // Core: nothing loaded, the texts kept, the charge given back.
        let mut core_used = core.used;
        let (mut entries, mut shown, mut deferred) =
            (core.batch.entries, core.batch.shown, core.batch.deferred);
        let kept_before = deferred.len();
        let out = prmarmot_core::reader::load::load_remaining(
            &mut entries,
            &mut shown,
            &mut deferred,
            &SMALL,
            &mut core_used,
            &|| true,
        );
        assert_eq!(out.loaded, 0);
        assert_eq!(core_used, core.used, "charge given back");
        assert!(
            deferred.len() + out.browser_only >= kept_before,
            "the admitted files' texts are kept"
        );
    }

    /// `PRMARMOT_LINES_PARITY=<dir of one-file .patch files>`.
    #[test]
    #[ignore]
    fn a_corpus_reads_alike() {
        let dir = std::env::var("PRMARMOT_LINES_PARITY").expect("PRMARMOT_LINES_PARITY");
        let (mut checked, mut refused, mut differ) = (0, 0, Vec::new());
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            let Ok(patch) = std::fs::read_to_string(&path) else {
                continue;
            };
            checked += 1;
            if kit(&patch).is_none() {
                refused += 1;
            }
            if let Err(why) = agree(&patch) {
                differ.push(format!("{}: {why}", path.display()));
            }
            if let Err(why) = evidence_agree(&patch) {
                differ.push(format!("{} (evidence): {why}", path.display()));
            }
        }
        eprintln!(
            "checked {checked}, kit refused {refused}, differ {}",
            differ.len()
        );
        for line in differ.iter().take(20) {
            eprintln!("{line}");
        }
        // And the compositions, forty files to a diff.
        let dir = std::env::var("PRMARMOT_LINES_PARITY").unwrap();
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        let (mut whole, mut diffs, mut composed_differ) = (String::new(), 0, 0);
        for (i, path) in paths.iter().enumerate() {
            whole.push_str(&std::fs::read_to_string(path).unwrap_or_default());
            if (i + 1) % 40 == 0 || i + 1 == paths.len() {
                diffs += 1;
                if desktop(&whole) != core_composed(&whole) {
                    composed_differ += 1;
                }
                whole.clear();
            }
        }
        eprintln!("compositions: {diffs} diffs, differ {composed_differ}");
        assert_eq!(composed_differ, 0);
        assert!(differ.is_empty());
    }
}
