//! Viewed ticks in the iPad's reader (hub 1517 (c2)): the saved marks and
//! unchecks from the reading place, GitHub's own marks as a seed, and the
//! desktop's rules over them (`prmarmot_core::reader::marks`). The session
//! holds them; Swift toggles, reads and saves through it.

use std::collections::HashSet;
use std::sync::Arc;

use prmarmot_core::github::diff::ReaderError;
use prmarmot_core::github::viewed_files::{fetch_all_viewed, MAX_VIEWED_RESPONSE_BYTES};
use prmarmot_core::reader::progress::Progress;
use prmarmot_core::reader::viewed::{self as core_viewed, MAX_VIEWED_FILES};
use prmarmot_core::reader::{copy, marks};

use super::{ReaderCancel, ReaderSession, State};
use crate::error::FfiError;

/// The forge the iPad reads marks from.
const FORGE: &str = "GitHub";

/// The session's Viewed state.
#[derive(Debug, Default)]
pub(super) struct Marks {
    /// Saved marks (`digest.version`), as the reading place keeps them.
    marks: Vec<String>,
    /// Saved unchecks, likewise.
    unviewed: Vec<String>,
    /// Ticked paths: saved, visit-only or seeded.
    ticked: HashSet<String>,
    /// Paths whose mark was lost because the file may have changed.
    changed: HashSet<String>,
    /// Ticked because GitHub says so: never saved.
    seeded: HashSet<String>,
    /// Paths the last settle folds, in list order.
    fold: Vec<String>,
    /// GitHub's marks and the head they were read for.
    github: Option<(String, Vec<String>)>,
    /// GitHub refused the read: local marks only, and the reader says so.
    refused: bool,
}

/// Apply the rules after the files or the marks changed.
pub(super) fn settle(state: &mut State, current: Option<&str>, fresh: bool) {
    let complete = marks::listing_complete(
        state.stopped.is_some(),
        state.entries.len(),
        state.pull.changed_files,
    );
    let Marks {
        marks: saved,
        unviewed,
        ticked,
        changed,
        seeded,
        fold,
        github,
        ..
    } = &mut state.marks;
    marks::forget_unlisted(saved, unviewed, &state.entries, complete);
    let on_github = github
        .as_ref()
        .filter(|(head, _)| *head == state.pull.head_oid)
        .map(|(_, paths)| paths.as_slice());
    let settled = marks::settle_viewed(
        saved,
        unviewed,
        &state.entries,
        ticked,
        changed,
        on_github,
        current,
        fresh,
    );
    *ticked = settled.viewed;
    *changed = settled.changed;
    *seeded = settled.seeded;
    *fold = settled.fold;
}

/// The Viewed ticks, every list in file-list order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderViewed {
    /// Ticked: draw the checkbox on, fold the file.
    pub viewed: Vec<String>,
    /// "Changed since viewed." beside these headers.
    pub changed: Vec<String>,
    /// Ticked because GitHub says so (a subset of `viewed`).
    pub seeded: Vec<String>,
    /// Fold these now: the files the last change newly ticked.
    pub fold: Vec<String>,
    /// "Viewed" and "Changed since viewed.", for the header.
    pub viewed_label: String,
    pub changed_label: String,
    /// Why GitHub's marks are missing, when its read was refused.
    pub unavailable: Option<String>,
}

/// What to save with the reading place
/// ([`crate::ReadingPlace::viewed`] and `unviewed`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderViewedSave {
    pub viewed: Vec<String>,
    pub unviewed: Vec<String>,
}

/// What reading GitHub's marks came to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderViewedLoad {
    /// Applied: read [`ReaderSession::viewed`] (or this copy).
    Applied { viewed: ReaderViewed },
    /// Refused: local marks only; `viewed.unavailable` says so.
    Unavailable { viewed: ReaderViewed },
    /// Cancelled, or the head moved during the read (the reader offers the
    /// newer comparison): nothing changed.
    Skipped,
}

/// The footer's review progress, as the desktop draws it: one bar beside
/// the count, never for a list still arriving.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ReaderProgress {
    /// Files viewed now; a file changed since it was viewed is not.
    pub viewed: u32,
    /// Every changed file, by the provider's count.
    pub total: u32,
    /// Files listed so far.
    pub listed: u32,
    /// Files viewed once and changed since.
    pub changed: u32,
    /// Every file is listed: the bar may be drawn.
    pub complete: bool,
    pub all_viewed: bool,
    /// The bar's fill, 0 to 1; none while pages remain or with no files.
    pub fraction: Option<f32>,
    /// "2 of 6 viewed", "All 6 files viewed", "2 viewed among 40 loaded".
    pub text: String,
    /// "2/6 viewed" where room is short; the partial sentence stays whole.
    pub short_text: String,
    /// The bar's spoken name; its value is `text`.
    pub name: String,
}

/// A Viewed toggle and what to say about it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderToggleNoted {
    pub toggle: ReaderToggle,
    /// Said once beside the code: an untick at the Viewed bound holds for
    /// this visit only.
    pub note: Option<String>,
}

/// What a Viewed toggle did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderToggle {
    /// Ticked: fold the file.
    Marked,
    /// Unticked: unfold it, unless its header shows a note instead of code.
    Unmarked,
    /// Over the cap: nothing changed.
    Refused { sentence: String },
}

fn in_list_order(state: &State, set: &HashSet<String>) -> Vec<String> {
    state
        .entries
        .iter()
        .filter(|e| set.contains(&e.path))
        .map(|e| e.path.clone())
        .collect()
}

fn snapshot(state: &State) -> ReaderViewed {
    let m = &state.marks;
    ReaderViewed {
        viewed: in_list_order(state, &m.ticked),
        changed: in_list_order(state, &m.changed),
        seeded: in_list_order(state, &m.seeded),
        fold: m.fold.clone(),
        viewed_label: copy::VIEWED.into(),
        changed_label: copy::VIEWED_CHANGED.into(),
        unavailable: m.refused.then(|| copy::viewed_seed_refused(FORGE)),
    }
}

#[uniffi::export]
impl ReaderSession {
    /// The marks and unchecks the reading place saved for this pull
    /// request, applied to the files as just opened (every viewed file
    /// folds, except a seeded one being read). `current`: the file in view.
    pub fn set_viewed(
        &self,
        viewed: Vec<String>,
        unviewed: Vec<String>,
        current: Option<String>,
    ) -> ReaderViewed {
        let mut state = self.lock();
        state.marks.marks = viewed
            .into_iter()
            .filter(|m| core_viewed::valid(m))
            .collect();
        state.marks.unviewed = unviewed
            .into_iter()
            .filter(|m| core_viewed::valid(m))
            .collect();
        settle(&mut state, current.as_deref(), true);
        snapshot(&state)
    }

    pub fn viewed(&self) -> ReaderViewed {
        snapshot(&self.lock())
    }

    /// Read GitHub's Viewed marks for this head (every page, each under
    /// its byte ceiling) and seed the files without a decision of the
    /// reader's. Nothing is ever sent back. The code never waits on it.
    pub async fn load_viewed(
        &self,
        current: Option<String>,
        cancel: Arc<ReaderCancel>,
    ) -> Result<ReaderViewedLoad, FfiError> {
        let (repo, number) = {
            let state = self.lock();
            (state.pull.repo.clone(), state.pull.number)
        };
        let cancelled = cancel.checker();
        let read = self
            .client
            .run_raw(move |provider| {
                if !provider.reads_viewed_marks() {
                    return None;
                }
                let graphql = |query: &str, vars: &[(&str, &str)]| {
                    provider.reader_graphql(query, vars, MAX_VIEWED_RESPONSE_BYTES)
                };
                Some(fetch_all_viewed(&graphql, &repo, number, &cancelled))
            })
            .await?;
        let mut state = self.lock();
        Ok(match read {
            None | Some(Err(ReaderError::Cancelled | ReaderError::Changed)) => {
                ReaderViewedLoad::Skipped
            }
            Some(Err(_)) => {
                state.marks.refused = true;
                ReaderViewedLoad::Unavailable {
                    viewed: snapshot(&state),
                }
            }
            Some(Ok(seed)) => {
                state.marks.refused = false;
                state.marks.github = Some(seed);
                settle(&mut state, current.as_deref(), false);
                ReaderViewedLoad::Applied {
                    viewed: snapshot(&state),
                }
            }
        })
    }

    /// The header's Viewed checkbox: tick or untick `path`.
    pub fn toggle_viewed(&self, path: String) -> Result<ReaderToggle, FfiError> {
        self.toggle_viewed_noted(path).map(|noted| noted.toggle)
    }

    /// The footer's review progress over the files as now listed.
    pub fn progress(&self) -> ReaderProgress {
        let state = self.lock();
        let progress = Progress::of(
            &state.entries,
            state.pull.changed_files,
            state.paged,
            &state.marks.ticked,
            &state.marks.changed,
        );
        ReaderProgress {
            viewed: progress.viewed as u32,
            total: progress.total as u32,
            listed: progress.listed as u32,
            changed: progress.changed as u32,
            complete: progress.complete(),
            all_viewed: progress.all_viewed(),
            fraction: progress.fraction(),
            text: progress.viewed_text(),
            short_text: progress.short_text(),
            name: copy::REVIEW_PROGRESS.into(),
        }
    }

    /// [`Self::toggle_viewed`], with what the desktop says beside it: an
    /// untick at the Viewed bound unticks for this visit only.
    pub fn toggle_viewed_noted(&self, path: String) -> Result<ReaderToggleNoted, FfiError> {
        let mut guard = self.lock();
        let state = &mut *guard;
        let entry = state
            .entries
            .iter()
            .find(|e| e.path == path)
            .cloned()
            .ok_or_else(|| FfiError::invalid(format!("no file {path} in this reader")))?;
        let m = &mut state.marks;
        let toggle = marks::toggle_mark(
            &mut m.ticked,
            &mut m.marks,
            &mut m.unviewed,
            &m.seeded,
            &entry,
        );
        let note = matches!(toggle, marks::Toggle::UnmarkedThisVisit).then(|| {
            copy::viewed_untick_not_kept(
                MAX_VIEWED_FILES,
                prmarmot_core::provider::RequestNoun::Pull,
            )
        });
        let toggle = match toggle {
            marks::Toggle::Marked => {
                m.changed.remove(&path);
                ReaderToggle::Marked
            }
            // The enum has no case for an untick kept for this visit only:
            // it unticks all the same, and `note` says so.
            marks::Toggle::Unmarked | marks::Toggle::UnmarkedThisVisit => ReaderToggle::Unmarked,
            marks::Toggle::Refused => ReaderToggle::Refused {
                sentence: copy::viewed_limit(MAX_VIEWED_FILES),
            },
        };
        Ok(ReaderToggleNoted { toggle, note })
    }

    /// The marks and unchecks to save with the reading place: the reader's
    /// own, never GitHub's seeds, at most the cap.
    pub fn viewed_to_save(&self) -> ReaderViewedSave {
        let state = self.lock();
        let none = HashSet::new();
        ReaderViewedSave {
            viewed: core_viewed::merge(&state.marks.marks, &[], &none),
            unviewed: core_viewed::merge(&state.marks.unviewed, &[], &none),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::tests::{answer, Script};
    use crate::reader_session::tests::{opened, pull, DIFF};
    use futures::executor::block_on;

    fn session(script: &Arc<Script>) -> Arc<ReaderSession> {
        opened(script)
    }

    fn mark(path: &str, version: &str) -> String {
        core_viewed::mark(path, Some(version)).unwrap()
    }

    #[test]
    fn saved_marks_tick_fold_and_note_and_toggles_are_saved() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = session(&script);
        let v = s.set_viewed(
            vec![mark("Cargo.lock", "4444444"), mark("docs/a.md", "5555555")],
            Vec::new(),
            Some("src/turns.rs".into()),
        );
        assert_eq!(v.viewed, ["Cargo.lock"], "same version: still viewed");
        assert_eq!(v.changed, ["docs/a.md"], "another version: changed");
        assert_eq!(v.fold, ["Cargo.lock"]);
        assert_eq!(v.changed_label, "Changed since viewed.");

        assert_eq!(
            s.toggle_viewed("docs/a.md".into()).unwrap(),
            ReaderToggle::Marked
        );
        assert!(s.viewed().changed.is_empty(), "ticking clears the note");
        assert_eq!(
            s.toggle_viewed("Cargo.lock".into()).unwrap(),
            ReaderToggle::Unmarked
        );
        let save = s.viewed_to_save();
        assert_eq!(save.viewed, [mark("docs/a.md", "6666666")]);
        assert_eq!(save.unviewed, [mark("Cargo.lock", "4444444")]);
        assert!(matches!(
            s.toggle_viewed("nope".into()),
            Err(FfiError::Invalid { .. })
        ));
    }

    /// The footer's numbers and words, as the desktop's: a file changed
    /// since it was viewed does not count; the bar fills by the count.
    #[test]
    fn progress_counts_valid_ticks_of_every_changed_file() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = session(&script);
        s.set_viewed(
            vec![mark("Cargo.lock", "4444444"), mark("docs/a.md", "5555555")],
            Vec::new(),
            None,
        );
        let p = s.progress();
        assert_eq!((p.viewed, p.total, p.listed, p.changed), (1, 3, 3, 1));
        assert!(p.complete && !p.all_viewed);
        assert_eq!(p.text, "1 of 3 viewed");
        assert_eq!(p.short_text, "1/3 viewed");
        assert!((p.fraction.unwrap() - 1. / 3.).abs() < 1e-6);
        assert_eq!(p.name, "Review progress");
        s.toggle_viewed("docs/a.md".into()).unwrap();
        s.toggle_viewed("src/turns.rs".into()).unwrap();
        let p = s.progress();
        assert_eq!(p.text, "All 3 files viewed");
        assert_eq!(p.fraction, Some(1.));
    }

    /// A toggle within the bound says nothing more. (An untick at the
    /// bound is core's `Toggle::UnmarkedThisVisit`, pinned in core; it
    /// takes 1,001 listed files, more than this session's fixture lists.)
    #[test]
    fn a_toggle_within_the_bound_has_no_note() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = session(&script);
        let noted = s.toggle_viewed_noted("Cargo.lock".into()).unwrap();
        assert_eq!((noted.toggle, noted.note), (ReaderToggle::Marked, None));
        let noted = s.toggle_viewed_noted("Cargo.lock".into()).unwrap();
        assert_eq!((noted.toggle, noted.note), (ReaderToggle::Unmarked, None));
    }

    fn github(paths: &[&str]) -> Vec<u8> {
        let nodes: Vec<String> = paths
            .iter()
            .map(|p| format!(r#"{{"path":"{p}","viewerViewedState":"VIEWED"}}"#))
            .collect();
        format!(
            r#"{{"data":{{"repository":{{"pullRequest":{{"headRefOid":"bbbbbbb2","files":{{"nodes":[{}],"pageInfo":{{"hasNextPage":false}}}}}}}}}}}}"#,
            nodes.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn githubs_marks_seed_files_without_a_decision_and_are_never_saved() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = session(&script);
        // Unchecked here at this version: GitHub's mark does not re-tick it.
        s.set_viewed(Vec::new(), vec![mark("src/turns.rs", "2222222")], None);
        script.answers.lock().unwrap().push(answer(
            200,
            &github(&["docs/a.md", "src/turns.rs"]),
            false,
        ));
        let out = block_on(s.load_viewed(None, Arc::new(ReaderCancel::new()))).unwrap();
        let ReaderViewedLoad::Applied { viewed } = out else {
            panic!("{out:?}");
        };
        assert_eq!(viewed.viewed, ["docs/a.md"]);
        assert_eq!(viewed.seeded, ["docs/a.md"]);
        assert_eq!(viewed.fold, ["docs/a.md"]);
        {
            let seen = script.seen.lock().unwrap();
            let request = seen.last().unwrap();
            assert_eq!(request.method, "POST");
            assert!(request.url.ends_with("/graphql"));
        }
        let save = s.viewed_to_save();
        assert!(save.viewed.is_empty(), "a seed is never saved");
        assert_eq!(save.unviewed, [mark("src/turns.rs", "2222222")]);
    }

    #[test]
    fn a_refused_read_leaves_local_marks_and_says_so() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
            answer(403, br#"{"message":"Forbidden"}"#, false),
        ]);
        let s = session(&script);
        let out = block_on(s.load_viewed(None, Arc::new(ReaderCancel::new()))).unwrap();
        let ReaderViewedLoad::Unavailable { viewed } = out else {
            panic!("{out:?}");
        };
        assert_eq!(
            viewed.unavailable.as_deref(),
            Some("Viewed marks from GitHub unavailable")
        );
        assert!(viewed.viewed.is_empty());

        let cancel = Arc::new(ReaderCancel::new());
        cancel.cancel();
        let before = script.seen.lock().unwrap().len();
        assert_eq!(
            block_on(s.load_viewed(None, cancel)).unwrap(),
            ReaderViewedLoad::Skipped
        );
        assert_eq!(script.seen.lock().unwrap().len(), before, "nothing sent");
    }
}
