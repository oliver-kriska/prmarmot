//! One open reader for the iPad (hub 1517 (c1); the iPad session's request
//! for one object): the comparison, what admission charged, each admitted
//! file's text and rows and the deferred files' text stay here, in Rust, and
//! Swift asks for the rows on screen by file and range. Up to the reader's
//! own ceilings (8 MiB, 100,000 lines) are held once.
//!
//! Everything is core's: the fetch order and its fallback to pages
//! (`github::diff`), admission, rows (`reader::lines`), changed words, and
//! every sentence.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use prmarmot_core::github::diff::{ReaderError, Stopped};
use prmarmot_core::reader::admission::{self, Admission, Budget, Used};
use prmarmot_core::reader::comparison::{append_sorted, Evidence, PullIdentity};
use prmarmot_core::reader::files::{self, FileEntry, FileState};
use prmarmot_core::reader::lines::{self, LineKind};
use prmarmot_core::reader::load::{self, Kept, Shown};
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::{copy, syntax, viewed};

use crate::error::FfiError;
use crate::reader::{ReaderClient, ReaderPullIdentity};

/// The iPad's noun: a pull request.
const NOUN: &str = "pull request";

/// Rows one call returns at most; ask again for the next range.
pub const MAX_ROWS_PER_CALL: u32 = 2_000;

/// Stops a reader's work between requests and between files. One per open,
/// Try again or Load remaining files; cancelling one never stops another.
#[derive(Debug, Default, uniffi::Object)]
pub struct ReaderCancel {
    flag: Arc<AtomicBool>,
}

#[uniffi::export]
impl ReaderCancel {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Back, a newer open, or the sheet closed: no further request is sent.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }
}

impl ReaderCancel {
    fn checker(&self) -> impl Fn() -> bool + Send + 'static {
        let flag = self.flag.clone();
        move || flag.load(Ordering::Relaxed)
    }
}

/// Why an open, a Try again or a Load could not go on, in core's words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFailure {
    /// "Couldn't load changes.", "This pull request couldn't be found with
    /// this sign-in.", …
    pub sentence: String,
    /// Offer Check sign-in rather than Try again.
    pub sign_in: bool,
    /// Trying again could help (not a size refusal).
    pub retry: bool,
}

fn failure(error: &ReaderError) -> ReaderFailure {
    ReaderFailure {
        sentence: copy::failure(error, NOUN),
        sign_in: copy::about_sign_in(error),
        retry: copy::retry_helps(error),
    }
}

/// What an open came to.
#[derive(uniffi::Enum)]
pub enum ReaderOpen {
    Opened {
        session: Arc<ReaderSession>,
    },
    Failed {
        failure: ReaderFailure,
    },
    /// The cancel flag was set: nothing to show.
    Cancelled,
}

/// What a Try again came to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMore {
    /// Files were added; ask [`ReaderSession::files`] again.
    Added {
        files: u32,
    },
    Failed {
        failure: ReaderFailure,
    },
    /// The head moved since this reader opened: keep the code in view and
    /// offer the newer comparison (open a new session).
    Changed {
        sentence: String,
    },
    Cancelled,
    /// No failed page to try again.
    Nothing,
}

/// Whether a file's code is in the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderFileState {
    /// Rows are here.
    Shown,
    /// Hidden by rule; Load file can bring it in.
    Deferred,
    /// Not shown here: the note says why, the browser can show it.
    Withheld,
    /// Admitted but its patch could not be read.
    Unsupported,
}

/// One entry of the file list, in path order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFile {
    pub path: String,
    pub former_path: Option<String>,
    /// "Renamed from {path}." beside the code, when renamed or copied.
    pub former_path_text: Option<String>,
    /// "Added", "Modified", "Removed", "Renamed", "Copied".
    pub kind: String,
    pub additions: u64,
    pub deletions: u64,
    /// "+12 −3".
    pub counts: String,
    pub state: ReaderFileState,
    /// The sentence the header shows in place of code, if any.
    pub note: Option<String>,
    /// Offer Load file.
    pub loadable: bool,
    /// Rows [`ReaderSession::rows`] has for it (0 unless shown).
    pub rows: u32,
    /// Split rows [`ReaderSession::split_rows`] has for it.
    pub split_rows: u32,
    /// Within the syntax colouring bound.
    pub coloured: bool,
    /// The reader's own grammar name where the renderer's detection
    /// leaves it plain ([`crate::reader_language`]).
    pub language: Option<String>,
    /// The key a Viewed mark for this version of the file is stored under
    /// ([`crate::ReadingPlace::viewed`]); `None` when GitHub gave no version.
    pub viewed_mark: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderRowKind {
    /// `@@ -a,b +c,d @@ …`
    Hunk,
    Context,
    Removed,
    Added,
}

/// A changed stretch of a row's text, in UTF-8 bytes of `text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderTextRange {
    pub start: u32,
    pub end: u32,
}

/// One row of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderRow {
    pub kind: ReaderRowKind,
    /// Old-side line number; `None` for an added line or a hunk header.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Without the `+`, `-` or space; a hunk header's whole line.
    pub text: String,
    /// Followed by "\ No newline at end of file".
    pub no_newline: bool,
    /// Changed words, inside the colouring bound only.
    pub changed: Vec<ReaderTextRange>,
}

/// One Split row: the old line beside the new one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSplitRow {
    pub old: Option<ReaderRow>,
    pub new: Option<ReaderRow>,
}

/// What a notice under the file list offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderNoticeAction {
    /// [`ReaderSession::try_again`].
    TryAgain,
    OpenInBrowser,
    /// Open a new session: the files may span two revisions.
    LoadLatest,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderNotice {
    pub sentence: String,
    pub action: ReaderNoticeAction,
}

/// The reader as a whole.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSummary {
    pub pull: ReaderPullIdentity,
    /// Paged by number rather than one diff by commits.
    pub paged: bool,
    pub files: u32,
    pub shown: u32,
    /// Why paging stopped, or that the pages are unverified.
    pub notice: Option<ReaderNotice>,
    /// How many kept files one Load remaining files would admit now.
    pub remaining_fit: u32,
    /// "Load remaining files (12)" when any fit.
    pub load_remaining: Option<String>,
    /// "Up to 8 MB or 100,000 lines of changes in this reader, …".
    pub load_remaining_limit: String,
    /// "This pull request has no file changes." for an empty comparison.
    pub empty: Option<String>,
}

/// What Load remaining files did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLoaded {
    pub loaded: u32,
    pub browser_only: u32,
    /// "Loaded 8 files. 3 can only be opened in the browser."
    pub sentence: String,
}

struct State {
    pull: PullIdentity,
    entries: Vec<FileEntry>,
    shown: HashMap<String, Shown>,
    deferred: HashMap<String, Kept>,
    used: Used,
    paged: bool,
    stopped: Option<Stopped>,
    evidence: Evidence,
}

/// One open reader.
#[derive(uniffi::Object)]
pub struct ReaderSession {
    client: Arc<ReaderClient>,
    state: Mutex<State>,
}

const BUDGET: Budget = Budget::DEFAULT;

pub(crate) async fn open(
    client: Arc<ReaderClient>,
    repo: String,
    number: u64,
    known: Option<ReaderPullIdentity>,
    cancel: Arc<ReaderCancel>,
) -> Result<ReaderOpen, FfiError> {
    let cancelled = cancel.checker();
    let known = known.map(ReaderPullIdentity::into_core);
    let opened = client
        .run_raw(move |provider| {
            let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
                provider.get_text(path, query, accept, max)
            };
            load::open(&get, &repo, number, known, &BUDGET, &cancelled)
        })
        .await?;
    Ok(match opened {
        Ok(opened) => ReaderOpen::Opened {
            session: Arc::new(ReaderSession {
                client,
                state: Mutex::new(State {
                    pull: opened.pull,
                    entries: opened.batch.entries,
                    shown: opened.batch.shown,
                    deferred: opened.batch.deferred,
                    used: opened.used,
                    paged: opened.paged,
                    stopped: opened.batch.stopped,
                    evidence: opened.batch.evidence,
                }),
            }),
        },
        Err(ReaderError::Cancelled) => ReaderOpen::Cancelled,
        Err(error) => ReaderOpen::Failed {
            failure: failure(&error),
        },
    })
}

fn file_record(entry: &FileEntry, shown: Option<&Shown>) -> ReaderFile {
    let rows = shown.map_or(0, |shown| shown.rows.len() as u32);
    let split_rows = shown.map_or(0, |shown| lines::split_rows(&shown.rows).len() as u32);
    ReaderFile {
        path: entry.path.clone(),
        former_path: entry.former_path.clone(),
        former_path_text: files::former_path_text(entry),
        kind: files::kind_label(entry.kind).into(),
        additions: entry.additions as u64,
        deletions: entry.deletions as u64,
        counts: files::counts_text(entry.additions, entry.deletions),
        state: match entry.state {
            FileState::Shown => ReaderFileState::Shown,
            FileState::Deferred(_) => ReaderFileState::Deferred,
            FileState::Withheld(_) => ReaderFileState::Withheld,
            FileState::Unsupported => ReaderFileState::Unsupported,
        },
        note: entry.note(),
        loadable: entry.loadable(),
        rows,
        split_rows,
        coloured: shown.is_some_and(|shown| shown.coloured),
        language: syntax::reader_language(&entry.path).map(str::to_owned),
        viewed_mark: viewed::mark(&entry.path, entry.version.as_deref()),
    }
}

fn row_record(shown: &Shown, index: usize) -> Option<ReaderRow> {
    let line = shown.rows.get(index)?;
    let (side, number) = match line.kind {
        LineKind::Removed => (Some(Side::Old), line.old),
        LineKind::Added => (Some(Side::New), line.new),
        _ => (None, 0),
    };
    let changed = match side {
        Some(side) => shown
            .words
            .iter()
            .filter(|span| span.side == side && span.line == number)
            .map(|span| ReaderTextRange {
                start: span.range.start as u32,
                end: span.range.end as u32,
            })
            .collect(),
        None => Vec::new(),
    };
    let number = |n: u32| (n != 0).then_some(n);
    Some(ReaderRow {
        kind: match line.kind {
            LineKind::Hunk => ReaderRowKind::Hunk,
            LineKind::Context => ReaderRowKind::Context,
            LineKind::Removed => ReaderRowKind::Removed,
            LineKind::Added => ReaderRowKind::Added,
        },
        old: number(line.old),
        new: number(line.new),
        text: line.text(&shown.text).to_owned(),
        no_newline: line.no_newline,
        changed,
    })
}

/// Deferred entries in list order, with their kept text's measure.
fn remaining(state: &State) -> Vec<(usize, String)> {
    state
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            matches!(entry.state, FileState::Deferred(_))
                && state.deferred.contains_key(&entry.path)
        })
        .map(|(at, entry)| (at, entry.path.clone()))
        .collect()
}

fn remaining_fit(state: &State) -> usize {
    let picked = remaining(state);
    let measures: Vec<_> = picked
        .iter()
        .filter_map(|(_, path)| Some(state.deferred.get(path)?.measure(path)))
        .collect();
    admission::remaining_that_fit(&measures, &BUDGET, state.used)
}

fn notice(state: &State) -> Option<ReaderNotice> {
    match &state.stopped {
        Some(Stopped::PageFailed { error, .. }) => Some(if copy::retry_helps(error) {
            ReaderNotice {
                sentence: copy::NEXT_PAGE_FAILED.into(),
                action: ReaderNoticeAction::TryAgain,
            }
        } else {
            ReaderNotice {
                sentence: copy::TOO_LARGE_REST.into(),
                action: ReaderNoticeAction::OpenInBrowser,
            }
        }),
        Some(Stopped::SourceCap) => Some(ReaderNotice {
            sentence: copy::source_cap(state.entries.len()),
            action: ReaderNoticeAction::OpenInBrowser,
        }),
        None if state.evidence == Evidence::Unverified => Some(ReaderNotice {
            sentence: copy::UNVERIFIED_REVISION.into(),
            action: ReaderNoticeAction::LoadLatest,
        }),
        None => None,
    }
}

#[uniffi::export]
impl ReaderSession {
    /// The pull request this reader shows, at the revision it read.
    pub fn identity(&self) -> ReaderPullIdentity {
        self.lock().pull.clone().into()
    }

    pub fn summary(&self) -> ReaderSummary {
        let state = self.lock();
        let fit = remaining_fit(&state);
        ReaderSummary {
            pull: state.pull.clone().into(),
            paged: state.paged,
            files: state.entries.len() as u32,
            shown: state.shown.len() as u32,
            notice: notice(&state),
            remaining_fit: fit as u32,
            load_remaining: (fit > 0).then(|| copy::load_remaining(fit)),
            load_remaining_limit: copy::load_remaining_limit(),
            empty: state
                .entries
                .is_empty()
                .then(|| prmarmot_core::reader::comparison::empty_sentence(&state.pull).to_owned()),
        }
    }

    /// Every file, in path order.
    pub fn files(&self) -> Vec<ReaderFile> {
        let state = self.lock();
        state
            .entries
            .iter()
            .map(|entry| file_record(entry, state.shown.get(&entry.path)))
            .collect()
    }

    /// Up to `count` (at most [`MAX_ROWS_PER_CALL`]) of `path`'s rows from
    /// `start`; fewer at the end. Throws `invalid` for a file without rows.
    pub fn rows(&self, path: String, start: u32, count: u32) -> Result<Vec<ReaderRow>, FfiError> {
        let state = self.lock();
        let shown = shown_file(&state, &path)?;
        let end = (start as usize)
            .saturating_add(count.min(MAX_ROWS_PER_CALL) as usize)
            .min(shown.rows.len());
        Ok((start as usize..end)
            .filter_map(|index| row_record(shown, index))
            .collect())
    }

    /// The same for Split: old beside new, changed runs paired in order.
    pub fn split_rows(
        &self,
        path: String,
        start: u32,
        count: u32,
    ) -> Result<Vec<ReaderSplitRow>, FfiError> {
        let state = self.lock();
        let shown = shown_file(&state, &path)?;
        let split = lines::split_rows(&shown.rows);
        let end = (start as usize)
            .saturating_add(count.min(MAX_ROWS_PER_CALL) as usize)
            .min(split.len());
        let row = |index: Option<u32>| index.and_then(|i| row_record(shown, i as usize));
        Ok(split
            .get(start as usize..end)
            .unwrap_or_default()
            .iter()
            .map(|pair| ReaderSplitRow {
                old: row(pair.old),
                new: row(pair.new),
            })
            .collect())
    }

    /// Load file: bring one deferred file in (hard ceilings still apply).
    /// Returns its entry as it now is; a refusal is in its state and note.
    pub fn load_file(&self, path: String) -> Result<ReaderFile, FfiError> {
        let mut state = self.lock();
        let at = state
            .entries
            .iter()
            .position(|entry| entry.path == path)
            .ok_or_else(|| FfiError::invalid(format!("no file {path} in this reader")))?;
        if let Some(kept) = state.deferred.remove(&path) {
            let mut used = state.used;
            match load::load_file(&kept.text, &BUDGET, &mut used) {
                Ok(shown) => {
                    state.used = used;
                    state.entries[at].state = FileState::Shown;
                    state.shown.insert(path.clone(), shown);
                }
                Err(refused) => state.entries[at].state = refused,
            }
        }
        let entry = &state.entries[at];
        Ok(file_record(entry, state.shown.get(&path)))
    }

    /// Load remaining files: every kept file that still fits this reader,
    /// in list order; one that no longer fits is refused, later smaller
    /// ones are tried. Nothing is fetched and no ceiling is raised.
    pub fn load_remaining(&self, cancel: Arc<ReaderCancel>) -> ReaderLoaded {
        let cancelled = cancel.checker();
        let mut state = self.lock();
        let picked = remaining(&state);
        let mut used = state.used;
        let decisions = {
            let measures: Vec<_> = picked
                .iter()
                .filter_map(|(_, path)| Some(state.deferred.get(path)?.measure(path)))
                .collect();
            admission::admit_remaining(&measures, &BUDGET, &mut used)
        };
        state.used = used;
        let (mut loaded, mut browser_only) = (0, 0);
        for ((at, path), decision) in picked.into_iter().zip(decisions) {
            let Some(kept) = state.deferred.remove(&path) else {
                continue;
            };
            match decision {
                Admission::Admit => match load::read_admitted(&kept.text, &cancelled) {
                    Ok(shown) => {
                        state.entries[at].state = FileState::Shown;
                        state.shown.insert(path, shown);
                        loaded += 1;
                    }
                    Err(refused) => {
                        state.entries[at].state = refused;
                        browser_only += 1;
                    }
                },
                other => {
                    state.entries[at].state = other.into();
                    browser_only += 1;
                }
            }
        }
        ReaderLoaded {
            loaded,
            browser_only,
            sentence: copy::loaded_remaining(loaded as usize, browser_only as usize),
        }
    }

    /// Try again after a later page failed: the pages from it on, admitted
    /// against what this reader has used.
    pub async fn try_again(&self, cancel: Arc<ReaderCancel>) -> Result<ReaderMore, FfiError> {
        let (pull, page, used, kept) = {
            let state = self.lock();
            let Some(Stopped::PageFailed { page, .. }) = state.stopped else {
                return Ok(ReaderMore::Nothing);
            };
            let kept = state.deferred.values().map(|kept| kept.text.len()).sum();
            (state.pull.clone(), page, state.used, kept)
        };
        let cancelled = cancel.checker();
        let more = self
            .client
            .run_raw(move |provider| {
                let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
                    provider.get_text(path, query, accept, max)
                };
                load::more(&get, &pull, page, &BUDGET, used, kept, &cancelled)
            })
            .await?;
        let (batch, charged) = match more {
            Ok(more) => more,
            Err(ReaderError::Cancelled) => return Ok(ReaderMore::Cancelled),
            Err(ReaderError::Changed) => {
                return Ok(ReaderMore::Changed {
                    sentence: copy::CHANGED_WHILE_LOADING.into(),
                })
            }
            Err(error) => {
                return Ok(ReaderMore::Failed {
                    failure: failure(&error),
                })
            }
        };
        let mut state = self.lock();
        let added = batch.entries.len() as u32;
        state.used.bytes += charged.bytes;
        state.used.lines += charged.lines;
        append_sorted(&mut state.entries, batch.entries, |entry| &entry.path);
        state.shown.extend(batch.shown);
        state.deferred.extend(batch.deferred);
        state.stopped = batch.stopped;
        state.evidence = batch.evidence;
        Ok(ReaderMore::Added { files: added })
    }
}

impl ReaderSession {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("reader session")
    }
}

fn shown_file<'a>(state: &'a State, path: &str) -> Result<&'a Shown, FfiError> {
    state
        .shown
        .get(path)
        .ok_or_else(|| FfiError::invalid(format!("{path} has no rows in this reader")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::tests::{answer, client, Board, Script};
    use futures::executor::block_on;

    fn pull(changed: usize) -> String {
        format!(
            r#"{{"number":5,"node_id":"PR_x","title":"Group by turn","html_url":"https://github.com/o/r/pull/5","state":"open","changed_files":{changed},"user":{{"login":"sam"}},"base":{{"ref":"main","sha":"aaaaaaa1"}},"head":{{"ref":"board/turns","sha":"bbbbbbb2"}}}}"#
        )
    }

    const DIFF: &str = "diff --git a/src/turns.rs b/src/turns.rs\nindex 1111111..2222222 100644\n--- a/src/turns.rs\n+++ b/src/turns.rs\n@@ -1,3 +1,3 @@\n fn turns() {\n-    let count = 1;\n+    let count = 2;\n }\ndiff --git a/Cargo.lock b/Cargo.lock\nindex 3333333..4444444 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1 +1 @@\n-a = 1\n+a = 2\ndiff --git a/docs/a.md b/docs/a.md\nindex 5555555..6666666 100644\n--- a/docs/a.md\n+++ b/docs/a.md\n@@ -1,2 +1,1 @@\n-one\n-two\n+three\n";

    fn opened(script: &Arc<Script>) -> Arc<ReaderSession> {
        let board = Arc::new(Board(Mutex::new(0)));
        let out = block_on(client(script, &board).open_session(
            "o/r".into(),
            5,
            None,
            Arc::new(ReaderCancel::new()),
        ))
        .unwrap();
        match out {
            ReaderOpen::Opened { session } => session,
            ReaderOpen::Failed { failure } => panic!("{failure:?}"),
            ReaderOpen::Cancelled => panic!("cancelled"),
        }
    }

    #[test]
    fn an_open_lists_every_file_and_serves_rows_by_range() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let session = opened(&script);
        {
            let seen = script.seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "identity, then one whole diff");
            assert!(seen[1]
                .url
                .ends_with("/repos/o/r/compare/aaaaaaa1...bbbbbbb2"));
        }
        let files = session.files();
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["Cargo.lock", "docs/a.md", "src/turns.rs"]);
        let lock = &files[0];
        assert_eq!(lock.state, ReaderFileState::Deferred);
        assert_eq!(lock.note.as_deref(), Some("Lockfile. Changes are hidden."));
        assert!(lock.loadable);
        let turns = &files[2];
        assert_eq!(
            (turns.state, turns.rows, turns.counts.as_str()),
            (ReaderFileState::Shown, 5, "+1 \u{2212}1")
        );
        assert_eq!(
            turns.viewed_mark,
            viewed::mark("src/turns.rs", Some("2222222"))
        );

        let rows = session.rows("src/turns.rs".into(), 1, 3).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (rows[0].kind, rows[0].old, rows[0].new),
            (ReaderRowKind::Context, Some(1), Some(1))
        );
        assert_eq!(
            (rows[1].kind, rows[1].old, rows[1].new),
            (ReaderRowKind::Removed, Some(2), None)
        );
        assert_eq!(rows[2].text, "    let count = 2;");
        let word = rows[2].changed[0];
        assert_eq!(&rows[2].text[word.start as usize..word.end as usize], "2");
        assert!(session
            .rows("src/turns.rs".into(), 99, 5)
            .unwrap()
            .is_empty());
        assert!(matches!(
            session.rows("Cargo.lock".into(), 0, 5),
            Err(FfiError::Invalid { .. })
        ));

        let split = session.split_rows("docs/a.md".into(), 0, 10).unwrap();
        assert_eq!(split.len(), 3, "hunk, then two removed beside one added");
        assert_eq!(split[1].new.as_ref().unwrap().text, "three");
        assert!(split[2].new.is_none());

        let summary = session.summary();
        assert_eq!(
            (summary.files, summary.shown, summary.remaining_fit),
            (3, 2, 1)
        );
        assert_eq!(
            summary.load_remaining.as_deref(),
            Some("Load remaining files (1)")
        );
        assert!(!summary.paged && summary.notice.is_none());

        let loaded = session.load_file("Cargo.lock".into()).unwrap();
        assert_eq!((loaded.state, loaded.rows), (ReaderFileState::Shown, 3));
        assert_eq!(session.summary().load_remaining, None);
    }

    #[test]
    fn load_remaining_brings_in_what_fits_and_says_so() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let session = opened(&script);
        let loaded = session.load_remaining(Arc::new(ReaderCancel::new()));
        assert_eq!((loaded.loaded, loaded.browser_only), (1, 0));
        assert_eq!(loaded.sentence, "Loaded 1 file.");
        assert_eq!(session.files()[0].state, ReaderFileState::Shown);
    }

    #[test]
    fn a_failure_is_worded_and_a_cancel_sends_nothing() {
        let script = Script::new(vec![answer(404, br#"{"message":"Not Found"}"#, false)]);
        let board = Arc::new(Board(Mutex::new(0)));
        let out = block_on(client(&script, &board).open_session(
            "o/r".into(),
            5,
            None,
            Arc::new(ReaderCancel::new()),
        ))
        .unwrap();
        let ReaderOpen::Failed { failure } = out else {
            panic!("expected a failure");
        };
        assert_eq!(
            failure.sentence,
            "This pull request couldn\u{2019}t be found with this sign-in."
        );
        assert!(failure.sign_in);

        let script = Script::new(Vec::new());
        let cancel = Arc::new(ReaderCancel::new());
        cancel.cancel();
        let out =
            block_on(client(&script, &board).open_session("o/r".into(), 5, None, cancel)).unwrap();
        assert!(matches!(out, ReaderOpen::Cancelled));
        assert!(script.seen.lock().unwrap().is_empty(), "nothing was sent");
    }

    fn page(from: usize, count: usize) -> String {
        let files: Vec<String> = (from..from + count)
            .map(|i| {
                format!(
                    r#"{{"filename":"f/{i:04}.txt","status":"modified","additions":1,"deletions":1,"sha":"abcdef{i:04}","patch":"@@ -1 +1 @@\n-a\n+b"}}"#
                )
            })
            .collect();
        format!("[{}]", files.join(","))
    }

    #[test]
    fn a_failed_page_is_kept_and_try_again_adds_the_rest() {
        let script = Script::new(vec![
            answer(200, pull(101).as_bytes(), false),
            answer(406, br#"{"message":"too many files"}"#, false),
            answer(200, page(0, 100).as_bytes(), false),
            answer(500, br#"{"message":"oops"}"#, false),
            answer(200, pull(101).as_bytes(), false),
        ]);
        let session = opened(&script);
        let summary = session.summary();
        assert!(summary.paged);
        assert_eq!(summary.files, 100);
        assert_eq!(
            summary.notice.as_ref().map(|n| n.action),
            Some(ReaderNoticeAction::TryAgain)
        );
        script.answers.lock().unwrap().extend([
            answer(200, page(100, 1).as_bytes(), false),
            answer(200, pull(101).as_bytes(), false),
        ]);
        let more = block_on(session.try_again(Arc::new(ReaderCancel::new()))).unwrap();
        assert_eq!(more, ReaderMore::Added { files: 1 });
        let summary = session.summary();
        assert_eq!(summary.files, 101);
        assert_eq!(summary.notice, None);
        assert_eq!(session.files().last().unwrap().path, "f/0100.txt");
        assert_eq!(
            block_on(session.try_again(Arc::new(ReaderCancel::new()))).unwrap(),
            ReaderMore::Nothing
        );
    }

    /// Sets the cancel flag once `after` reads have been answered, as Back
    /// pressed while pages load.
    struct Cancelling {
        script: Arc<Script>,
        cancel: Arc<ReaderCancel>,
        after: usize,
    }

    #[async_trait::async_trait]
    impl crate::transport::ReaderTransport for Cancelling {
        async fn fetch(
            &self,
            request: crate::transport::BoundedRequest,
        ) -> Result<crate::transport::BoundedResponse, FfiError> {
            let out = self.script.fetch(request).await;
            if self.script.seen.lock().unwrap().len() >= self.after {
                self.cancel.cancel();
            }
            out
        }
    }

    #[test]
    fn a_cancel_while_pages_load_stops_the_next_request() {
        let script = Script::new(vec![
            answer(200, pull(250).as_bytes(), false),
            answer(406, br#"{"message":"too many files"}"#, false),
            answer(200, page(0, 100).as_bytes(), false),
            answer(200, page(100, 100).as_bytes(), false),
        ]);
        let cancel = Arc::new(ReaderCancel::new());
        let transport = Arc::new(Cancelling {
            script: script.clone(),
            cancel: cancel.clone(),
            after: 3,
        });
        let board = Arc::new(Board(Mutex::new(0)));
        let client = ReaderClient::new(
            crate::reader::tests::config(),
            board,
            transport,
            Arc::new(crate::reader::tests::Token),
        );
        let out = block_on(client.open_session("o/r".into(), 5, None, cancel)).unwrap();
        assert!(matches!(out, ReaderOpen::Cancelled));
        assert_eq!(
            script.seen.lock().unwrap().len(),
            3,
            "page two was never asked for"
        );
    }
}
