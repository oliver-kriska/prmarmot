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

use super::tree::ReaderTreeInput;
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
    pub(super) ticked: HashSet<String>,
    /// Paths whose mark was lost because the file may have changed.
    pub(super) changed: HashSet<String>,
    /// Ticked because GitHub says so: never saved.
    seeded: HashSet<String>,
    /// Paths the last change folds, in list order.
    fold: Vec<String>,
    /// Core restores decisions, not the origin of a tick. Keep the seeds
    /// unticked by this batch alongside the single undo point.
    undo: Option<(marks::Undo, Vec<String>)>,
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

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFolderCommand {
    pub label: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderFolderBatch {
    pub changed: u32,
    pub already: u32,
    pub refused: u32,
    pub not_kept: u32,
    pub sentence: String,
    pub undo: Option<String>,
    /// Retain the previous disclosure of just these files for Undo. The
    /// view owns code disclosure, separate from the tree's folder folds.
    pub covered: Vec<String>,
    pub viewed: ReaderViewed,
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
        state.marks.undo = None;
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
        if toggle != marks::Toggle::Refused {
            m.undo = None;
            m.seeded.remove(&path);
            m.fold.clear();
        }
        let note = matches!(toggle, marks::Toggle::UnmarkedThisVisit).then(|| {
            copy::viewed_untick_not_kept(
                MAX_VIEWED_FILES,
                prmarmot_core::provider::RequestNoun::Pull,
            )
        });
        let toggle = match toggle {
            marks::Toggle::Marked => {
                m.changed.remove(&path);
                m.fold.push(path);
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

    /// Ask when opening a menu, not once per row on every scroll.
    pub fn folder_commands(
        &self,
        input: ReaderTreeInput,
        path: String,
    ) -> Vec<ReaderFolderCommand> {
        let state = self.lock();
        let cover = input.cover(&state, &path);
        marks::FolderCommands::new(&state.entries, &cover, &state.marks.ticked)
            .items()
            .into_iter()
            .map(|(label, on)| ReaderFolderCommand { label, on })
            .collect()
    }

    /// One local change in list order. Save once through `viewed_to_save`;
    /// fold only newly ticked paths and unfold nothing when unmarking.
    pub fn mark_folder(&self, input: ReaderTreeInput, path: String, on: bool) -> ReaderFolderBatch {
        let mut guard = self.lock();
        let state = &mut *guard;
        let cover = input.cover(state, &path);
        let files: Vec<_> = cover.files.iter().map(|&(at, _)| at).collect();
        let covered: Vec<_> = files
            .iter()
            .map(|&at| state.entries[at].path.clone())
            .collect();
        let m = &mut state.marks;
        m.undo = None;
        let point = marks::undo_point(
            &m.ticked,
            &m.changed,
            &m.marks,
            &m.unviewed,
            &state.entries,
            &files,
        );
        let before: Vec<_> = covered.iter().map(|p| m.ticked.contains(p)).collect();
        let batch = marks::mark_many(
            &mut m.ticked,
            &mut m.marks,
            &mut m.unviewed,
            &m.seeded,
            &state.entries,
            &files,
            on,
        );
        m.fold.clear();
        if batch.changed > 0 {
            let mut seeds = Vec::new();
            for (path, was) in covered.iter().zip(before) {
                let now = m.ticked.contains(path);
                if now == was {
                    continue;
                }
                if now {
                    m.changed.remove(path);
                    m.fold.push(path.clone());
                } else if m.seeded.remove(path) {
                    seeds.push(path.clone());
                }
            }
            m.undo = Some((point, seeds));
        }
        ReaderFolderBatch {
            changed: batch.changed as u32,
            already: batch.already as u32,
            refused: batch.refused as u32,
            not_kept: batch.not_kept as u32,
            sentence: copy::folder_marked(batch.changed, on, batch.refused, batch.not_kept),
            undo: m.undo.is_some().then(|| copy::UNDO.into()),
            covered,
            viewed: snapshot(state),
        }
    }

    /// Restore only the covered paths. Swift restores their pre-batch
    /// disclosure and saves the place once. A second Undo does nothing.
    pub fn undo_marks(&self) -> Option<ReaderViewed> {
        let mut state = self.lock();
        let m = &mut state.marks;
        let (point, seeds) = m.undo.take()?;
        marks::undo(
            &mut m.ticked,
            &mut m.changed,
            &mut m.marks,
            &mut m.unviewed,
            &point,
        );
        m.seeded.extend(seeds);
        m.seeded.retain(|path| m.ticked.contains(path));
        m.fold.clear();
        Some(snapshot(&state))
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
    fn a_folder_marks_just_the_matches_including_closed_descendants() {
        use crate::reader_session::tree::{ReaderTreeKind, ReaderTreeMark};
        let diff = DIFF
            .replace("docs/a.md", "src/lib/a.rs")
            .replace("Cargo.lock", "src/b.txt");
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, diff.as_bytes(), false),
        ]);
        let s = session(&script);
        s.set_viewed(
            vec![mark("src/lib/a.rs", "5555555")],
            vec![mark("src/turns.rs", "2222222")],
            None,
        );
        let saved = s.viewed_to_save();
        let input = ReaderTreeInput {
            query: ".RS".into(),
            unviewed_only: true,
            current: Some("src/turns.rs".into()),
        };
        let t = s.set_tree_folder(input.clone(), "src".into(), false);
        assert_eq!(t.rows.len(), 1);
        assert!(matches!(
            t.rows[0].kind,
            ReaderTreeKind::Folder {
                files: 3,
                matching: 2,
                changed: 1,
                ..
            }
        ));
        let menu = s.folder_commands(input.clone(), "src".into());
        assert_eq!(
            menu,
            [ReaderFolderCommand {
                label: copy::folder_mark_command(2, true, true, false),
                on: true
            }]
        );
        let b = s.mark_folder(input.clone(), "src".into(), menu[0].on);
        assert_eq!((b.changed, b.refused, b.already), (2, 0, 0));
        assert_eq!(b.covered, ["src/lib/a.rs", "src/turns.rs"]);
        assert_eq!(b.viewed.fold, b.covered);
        assert!(b.viewed.changed.is_empty());
        assert_eq!(b.sentence, copy::folder_marked(2, true, 0, 0));
        assert_eq!(b.undo.as_deref(), Some(copy::UNDO));
        assert_eq!(s.progress().viewed, 2);
        assert_eq!(
            s.viewed_to_save().viewed,
            [
                mark("src/lib/a.rs", "6666666"),
                mark("src/turns.rs", "2222222")
            ]
        );
        assert!(s.viewed_to_save().unviewed.is_empty());
        let t = s.tree(input.clone(), true);
        let empty = prmarmot_core::reader::tree::empty(&input.query, true).unwrap();
        assert_eq!(t.empty, Some(empty.text));
        assert_eq!(t.action.as_deref(), Some(empty.action));
        assert!(t.current_hidden.is_none() && t.reading_path.is_none());
        let all = ReaderTreeInput::default();
        let t = s.tree(all.clone(), false);
        assert_eq!(t.rows[0].mark, ReaderTreeMark::Mixed);
        let menu = s.folder_commands(all, "src".into());
        assert_eq!(menu.len(), 2);
        assert!(menu[0].on && !menu[1].on);
        let v = s.undo_marks().unwrap();
        assert!(v.viewed.is_empty());
        assert_eq!(v.changed, ["src/lib/a.rs"]);
        assert_eq!(s.viewed_to_save(), saved);
        assert!(s.undo_marks().is_none());
        assert_eq!(script.seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_second_batch_replaces_undo_and_hidden_files_do_not_open_folders() {
        let s = session(&Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]));
        let mut input = ReaderTreeInput::default();
        s.set_tree_folder(input.clone(), "src".into(), false);
        s.mark_folder(input.clone(), "src".into(), true);
        input.current = Some("src/turns.rs".into());
        input.unviewed_only = true;
        let hidden = s.tree(input.clone(), true);
        assert!(hidden.current_hidden.is_some() && hidden.reading_path.is_none());
        input.unviewed_only = false;
        assert_eq!(
            s.tree(input.clone(), false).reading_path.as_deref(),
            Some("src")
        );
        s.mark_folder(input.clone(), "docs".into(), true);
        assert_eq!(s.undo_marks().unwrap().viewed, ["src/turns.rs"]);
        assert!(s.undo_marks().is_none());
        s.mark_folder(input, "docs".into(), true);
        s.set_viewed(Vec::new(), Vec::new(), None);
        assert!(s.undo_marks().is_none());
    }

    #[test]
    fn unmarking_a_seed_saves_only_the_uncheck_until_undo() {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
            answer(200, &github(&["src/turns.rs"]), false),
        ]);
        let s = session(&script);
        block_on(s.load_viewed(None, Arc::new(ReaderCancel::new()))).unwrap();
        let input = ReaderTreeInput {
            unviewed_only: true,
            ..Default::default()
        };
        assert!(s.folder_commands(input, "src".into()).is_empty());
        let b = s.mark_folder(ReaderTreeInput::default(), "src".into(), false);
        assert_eq!(b.changed, 1);
        assert!(b.viewed.seeded.is_empty() && b.viewed.fold.is_empty());
        assert_eq!(
            s.viewed_to_save().unviewed,
            [mark("src/turns.rs", "2222222")]
        );
        let restored = s.undo_marks().unwrap();
        assert_eq!(restored.seeded, ["src/turns.rs"]);
        assert_eq!(restored.viewed, restored.seeded);
        let saved = s.viewed_to_save();
        assert!(saved.viewed.is_empty() && saved.unviewed.is_empty());
        s.mark_folder(ReaderTreeInput::default(), "src".into(), false);
        s.toggle_viewed("src/turns.rs".into()).unwrap();
        assert!(s.undo_marks().is_none());
        assert!(s.viewed().seeded.is_empty());
        assert_eq!(s.viewed_to_save().viewed, [mark("src/turns.rs", "2222222")]);
    }

    #[test]
    fn a_partial_listing_keeps_unlisted_marks_and_refuses_at_the_bound() {
        let script = Script::new(vec![
            answer(200, pull(201).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = session(&script);
        let saved: Vec<_> = (0..MAX_VIEWED_FILES)
            .map(|i| mark(&format!("later/{i}"), "abc1234"))
            .collect();
        s.set_viewed(saved.clone(), Vec::new(), None);
        let menu = s.folder_commands(ReaderTreeInput::default(), "docs".into());
        assert_eq!(
            menu[0].label,
            copy::folder_mark_command(1, true, false, true)
        );
        let b = s.mark_folder(ReaderTreeInput::default(), "docs".into(), true);
        assert_eq!((b.changed, b.refused), (0, 1));
        assert_eq!(b.sentence, copy::folder_marked(0, true, 1, 0));
        assert!(b.undo.is_none() && s.undo_marks().is_none());
        assert_eq!(s.viewed_to_save().viewed, saved);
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
