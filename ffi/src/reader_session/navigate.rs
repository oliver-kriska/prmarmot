//! Find in loaded changes and reopening at a saved place, in the iPad's
//! reader (hub 1517 (c3)). Find searches what the desktop's Find searches:
//! the source lines of every file whose code is in, in list order, an
//! unchanged line once (core::reader::lines::source_lines, held to the kit
//! by the root crate's lines_parity). Resume is core's policy over the
//! same evidence the desktop hands it.

use prmarmot_core::reader::admission::MAX_FIND_HITS;
use prmarmot_core::reader::files::FileState;
use prmarmot_core::reader::find::{self, Refused};
use prmarmot_core::reader::lines;
use prmarmot_core::reader::marks;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::resume::{self, Current, FileFacts, Landing, Pending, ThreadResume};

use super::threads::{placement_record, ReaderPlacement};
use super::{ReaderSession, ReaderTextRange, State, NOUN};
use crate::error::FfiError;
use crate::places::{ReadingPlace, ReadingSide};

/// One match: where it is and which bytes of that row's text matched.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFindHit {
    pub path: String,
    /// The row's index in that file's rows (see `rows`).
    pub row: u32,
    pub side: ReadingSide,
    pub line: u32,
    /// UTF-8 bytes of the row's text.
    pub range: ReaderTextRange,
}

/// What a search found, at most 1,000 matches.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFind {
    pub hits: Vec<ReaderFindHit>,
    /// More matches exist past the cap.
    pub truncated: bool,
    /// The match shown, an index into `hits`.
    pub current: Option<u32>,
    /// "3 matches", "Match 2 of 3", "No matches in loaded changes.", or
    /// nothing for an empty query.
    pub status: Option<String>,
}

/// One step through the matches: the one to reveal now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFindStep {
    pub current: Option<u32>,
    pub hit: Option<ReaderFindHit>,
    pub status: Option<String>,
}

/// The find bar's state, bounded by `MAX_FIND_HITS`.
#[derive(Debug, Default)]
pub(super) struct Finding {
    hits: Vec<ReaderFindHit>,
    truncated: bool,
    refused: Option<Refused>,
    current: Option<usize>,
}

impl Finding {
    fn status(&self) -> Option<String> {
        find::status_text(self.hits.len(), self.truncated, self.refused, self.current)
    }

    fn record(&self) -> ReaderFind {
        ReaderFind {
            hits: self.hits.clone(),
            truncated: self.truncated,
            current: self.current.map(|at| at as u32),
            status: self.status(),
        }
    }
}

fn reading_side(side: Side) -> ReadingSide {
    match side {
        Side::Old => ReadingSide::Old,
        Side::New => ReadingSide::New,
    }
}

/// The paths whose code is in, in list order.
fn shown_paths(state: &State) -> impl Iterator<Item = &str> {
    state
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .filter(|path| state.shown.contains_key(*path))
}

fn search(state: &State, query: &str) -> Finding {
    let mut places = Vec::new();
    let mut texts = Vec::new();
    for path in shown_paths(state) {
        let shown = &state.shown[path];
        for (side, line, row) in lines::source_lines(&shown.rows) {
            places.push((path, side, line, row));
            texts.push(shown.rows[row].text(&shown.text));
        }
    }
    match find::find(texts.iter().copied(), query, MAX_FIND_HITS) {
        Ok(found) => Finding {
            hits: found
                .hits
                .into_iter()
                .map(|hit| {
                    let (path, side, line, row) = places[hit.line];
                    ReaderFindHit {
                        path: path.to_owned(),
                        row: row as u32,
                        side: reading_side(side),
                        line,
                        range: ReaderTextRange {
                            start: hit.span.start as u32,
                            end: hit.span.end as u32,
                        },
                    }
                })
                .collect(),
            truncated: found.truncated,
            refused: None,
            current: None,
        },
        Err(refused) => Finding {
            refused: Some(refused),
            ..Finding::default()
        },
    }
}

/// Where a saved place reopens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderLanding {
    /// The saved line itself. `row`: its index in the file's rows.
    Line {
        path: String,
        side: ReadingSide,
        line: u32,
        row: Option<u32>,
    },
    /// A verified nearby change in the same file and side.
    Nearby {
        path: String,
        side: ReadingSide,
        line: u32,
        row: Option<u32>,
    },
    /// The file's header.
    Header { path: String },
    /// The first file: the saved one is absent, or not loaded so far.
    FirstFile,
}

/// What is still pending, so the reader can offer the way to it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderPending {
    None,
    /// Listed, its code not loaded: offer Load file for `path`.
    File {
        path: String,
    },
    /// Perhaps on a page not loaded yet: offer Load more files.
    Page,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderResume {
    pub landing: ReaderLanding,
    pub pending: ReaderPending,
    /// What changed and where the reader landed, one sentence after the
    /// other. The desktop puts it after a paging notice, which keeps its
    /// action.
    pub notice: String,
    /// The saved destination itself: only then may the place be saved
    /// again without a deliberate move.
    pub exact: bool,
}

/// A saved thread, once the first page of threads is in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderThreadResume {
    /// Whether the thread is held: open its card.
    pub held: bool,
    /// Where its card is, when held.
    pub placement: Option<ReaderPlacement>,
    /// "Reopened the saved thread." or why not.
    pub notice: String,
}

fn row_of(state: &State, path: &str, side: Side, line: u32) -> Option<u32> {
    let shown = state.shown.get(path)?;
    lines::source_lines(&shown.rows)
        .find(|&(s, l, _)| s == side && l == line)
        .map(|(.., row)| row as u32)
}

fn landing(state: &State, landing: Landing) -> ReaderLanding {
    match landing {
        Landing::Line { path, side, line } => ReaderLanding::Line {
            row: row_of(state, &path, side, line),
            side: reading_side(side),
            path,
            line,
        },
        Landing::Nearby { path, side, line } => ReaderLanding::Nearby {
            row: row_of(state, &path, side, line),
            side: reading_side(side),
            path,
            line,
        },
        Landing::Header { path } => ReaderLanding::Header { path },
        Landing::FirstFile => ReaderLanding::FirstFile,
    }
}

#[uniffi::export]
impl ReaderSession {
    /// Search the loaded code for `query`, literally and ignoring case.
    /// `keep_current`: after new code came in, keep the same match current
    /// when it still exists (the desktop's rerun); otherwise none is.
    pub fn find(&self, query: String, keep_current: bool) -> ReaderFind {
        let mut state = self.lock();
        let previous = state
            .finding
            .current
            .and_then(|at| state.finding.hits.get(at).cloned());
        let mut finding = search(&state, &query);
        if keep_current {
            finding.current = previous.and_then(|p| finding.hits.iter().position(|h| *h == p));
        }
        let record = finding.record();
        state.finding = finding;
        record
    }

    /// Step to the next or previous match, wrapping at the ends.
    pub fn find_step(&self, forward: bool) -> ReaderFindStep {
        let mut state = self.lock();
        let finding = &mut state.finding;
        if let Some(at) = find::step(finding.hits.len(), finding.current, forward) {
            finding.current = Some(at);
        }
        ReaderFindStep {
            current: finding.current.map(|at| at as u32),
            hit: finding.current.and_then(|at| finding.hits.get(at).cloned()),
            status: finding.status(),
        }
    }

    /// Close the find bar: its matches go.
    pub fn find_close(&self) {
        self.lock().finding = Finding::default();
    }

    /// Where `place` reopens in what this session holds, once its code is
    /// in. Saves nothing.
    pub fn resume(&self, place: ReadingPlace) -> Result<ReaderResume, FfiError> {
        let place = place.into_place()?;
        let state = self.lock();
        let evidence: Vec<_> = state
            .entries
            .iter()
            .map(|entry| {
                let shown = state.shown.get(&entry.path);
                let runs = shown.map_or_else(Vec::new, |s| lines::runs(&s.rows));
                let blobs = shown.map_or((None, None), |s| resume::header_blobs(&s.text));
                (
                    shown.is_some() && entry.state == FileState::Shown,
                    runs,
                    blobs,
                )
            })
            .collect();
        let facts: Vec<FileFacts> = state
            .entries
            .iter()
            .zip(&evidence)
            .map(|(entry, (shown, runs, (old, new)))| FileFacts {
                path: &entry.path,
                former_path: entry.former_path.as_deref(),
                shown: *shown,
                old_blob: old.as_deref(),
                new_blob: new.as_deref(),
                hunks: runs,
            })
            .collect();
        let pull = &state.pull;
        let current = Current {
            base_ref: &pull.base_ref,
            base_oid: Some(pull.base_oid.as_str()).filter(|o| !o.is_empty()),
            head_oid: Some(pull.head_oid.as_str()).filter(|o| !o.is_empty()),
            complete: marks::listing_complete(
                state.stopped.is_some(),
                state.entries.len(),
                pull.changed_files,
            ),
            noun: NOUN,
        };
        let outcome = resume::resume(&place, current, &facts);
        Ok(ReaderResume {
            landing: landing(&state, outcome.landing),
            pending: match outcome.pending {
                Pending::None => ReaderPending::None,
                Pending::File { path } => ReaderPending::File { path },
                Pending::Page => ReaderPending::Page,
            },
            notice: outcome.notices.join(" "),
            exact: outcome.exact,
        })
    }

    /// Reopen the saved thread `thread_id`, looked for once after the first
    /// page of threads is in; `None` before then.
    pub fn resume_thread(&self, thread_id: String) -> Option<ReaderThreadResume> {
        let state = self.lock();
        let review = state.review.state();
        if review.status != prmarmot_core::reader::review_state::Status::Loaded {
            return None;
        }
        let thread = review.thread(&thread_id);
        let found = ThreadResume::of(thread.is_some(), review.index.complete);
        Some(ReaderThreadResume {
            held: thread.is_some(),
            placement: thread.map(|t| placement_record(&state, t)),
            notice: found.text().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::places::{ReadingAnchor, ReadingAnchorKind};
    use crate::reader::tests::{answer, Script};
    use crate::reader_session::tests::{opened, pull, DIFF};
    use crate::reader_session::ReaderCancel;
    use futures::executor::block_on;

    fn session() -> (Arc<Script>, Arc<ReaderSession>) {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = opened(&script);
        (script, s)
    }

    fn place(path: &str, side: Option<ReadingSide>, line: Option<u32>, head: &str) -> ReadingPlace {
        ReadingPlace {
            pr_id: "PR_x".into(),
            repo: "o/r".into(),
            number: 5,
            inserted: 1,
            visited_at_epoch: 1_796_724_000,
            base_ref: "main".into(),
            base_oid: Some("aaaaaaa1".into()),
            head_oid: Some(head.into()),
            anchor: ReadingAnchor {
                kind: if line.is_some() {
                    ReadingAnchorKind::Line
                } else {
                    ReadingAnchorKind::Header
                },
                path: path.into(),
                side,
                line,
                blob: None,
                renamed_from: None,
                thread_id: None,
            },
            threads_visit_cutoff_epoch: None,
            viewed: Vec::new(),
            unviewed: Vec::new(),
            finished_at_epoch: None,
        }
    }

    #[test]
    fn find_searches_loaded_lines_once_and_steps_with_wrap() {
        let (_, s) = session();
        let found = s.find("COUNT".into(), false);
        let at: Vec<_> = found
            .hits
            .iter()
            .map(|h| {
                (
                    h.path.as_str(),
                    h.side,
                    h.line,
                    h.row,
                    h.range.start,
                    h.range.end,
                )
            })
            .collect();
        assert_eq!(
            at,
            [
                ("src/turns.rs", ReadingSide::Old, 2, 2, 8, 13),
                ("src/turns.rs", ReadingSide::New, 2, 3, 8, 13),
            ]
        );
        assert_eq!(found.status.as_deref(), Some("2 matches"));
        assert_eq!(found.current, None);
        // An unchanged line is searched once.
        assert_eq!(s.find("fn turns".into(), false).hits.len(), 1);
        // A held file's code is not in the reader, so not searched.
        let held = s.find("a = ".into(), false);
        assert!(held.hits.iter().all(|h| h.path != "Cargo.lock"), "{held:?}");

        s.find("count".into(), false);
        let first = s.find_step(true);
        assert_eq!(first.current, Some(0));
        assert_eq!(first.status.as_deref(), Some("Match 1 of 2"));
        assert_eq!(s.find_step(true).current, Some(1));
        assert_eq!(s.find_step(true).current, Some(0), "wraps forward");
        assert_eq!(s.find_step(false).current, Some(1), "wraps back");
        // New code keeps the same match current when it still exists.
        assert_eq!(s.find("count".into(), true).current, Some(1));
        assert_eq!(s.find("count".into(), false).current, None);

        assert_eq!(s.find(String::new(), false).status, None);
        assert_eq!(
            s.find("x".repeat(257), false).status.as_deref(),
            Some("This search is too long.")
        );
        assert_eq!(
            s.find("zzz".into(), false).status.as_deref(),
            Some("No matches in loaded changes.")
        );
        assert_eq!(s.find_step(true).hit, None);
        s.find("count".into(), false);
        s.find_close();
        assert_eq!(s.find_step(true).current, None, "closing drops the matches");
    }

    #[test]
    fn resume_lands_only_on_evidence_and_says_where() {
        let (_, s) = session();
        let at = s
            .resume(place(
                "src/turns.rs",
                Some(ReadingSide::New),
                Some(2),
                "bbbbbbb2",
            ))
            .unwrap();
        assert_eq!(
            at.landing,
            ReaderLanding::Line {
                path: "src/turns.rs".into(),
                side: ReadingSide::New,
                line: 2,
                row: Some(3)
            }
        );
        assert!(at.exact);
        assert_eq!(at.pending, ReaderPending::None);

        // Another head, no blob: a same-numbered line is no evidence.
        let moved = s
            .resume(place(
                "src/turns.rs",
                Some(ReadingSide::New),
                Some(2),
                "ccccccc3",
            ))
            .unwrap();
        assert_eq!(
            moved.landing,
            ReaderLanding::Header {
                path: "src/turns.rs".into()
            }
        );
        assert!(!moved.exact);
        assert!(moved
            .notice
            .starts_with("This pull request changed since you stopped."));

        // An unchanged line is on the new side only, as the desktop's runs
        // hold it: the old side's number 1 is a nearby change.
        let near = s
            .resume(place(
                "src/turns.rs",
                Some(ReadingSide::Old),
                Some(1),
                "bbbbbbb2",
            ))
            .unwrap();
        assert_eq!(
            near.landing,
            ReaderLanding::Nearby {
                path: "src/turns.rs".into(),
                side: ReadingSide::Old,
                line: 2,
                row: Some(2)
            }
        );

        // A held file: its header, and Load file to get back.
        let held = s
            .resume(place(
                "Cargo.lock",
                Some(ReadingSide::New),
                Some(1),
                "bbbbbbb2",
            ))
            .unwrap();
        assert_eq!(
            held.pending,
            ReaderPending::File {
                path: "Cargo.lock".into()
            }
        );
        assert_eq!(held.notice, "Load this file to return to line 1.");

        let gone = s
            .resume(place("src/gone.rs", None, None, "bbbbbbb2"))
            .unwrap();
        assert_eq!(gone.landing, ReaderLanding::FirstFile);
        assert_eq!(gone.notice, "Your previous file is no longer in this diff.");
    }

    #[test]
    fn a_saved_thread_is_looked_for_after_the_first_page() {
        let (script, s) = session();
        assert_eq!(s.resume_thread("T1".into()), None);
        script.answers.lock().unwrap().push(answer(
            200,
            &crate::reader_session::threads::tests::first_page(),
            false,
        ));
        block_on(s.load_threads(false, Arc::new(ReaderCancel::new()))).unwrap();
        let found = s.resume_thread("T1".into()).unwrap();
        assert!(found.held);
        assert_eq!(
            found.placement,
            Some(ReaderPlacement::Line {
                side: ReadingSide::New,
                line: 2
            })
        );
        assert_eq!(found.notice, ThreadResume::Found.text());
        let missing = s.resume_thread("T9".into()).unwrap();
        assert!(!missing.held);
        assert_eq!(missing.notice, copy_not_yet());
    }

    fn copy_not_yet() -> &'static str {
        prmarmot_core::reader::copy::THREAD_NOT_YET
    }
}
