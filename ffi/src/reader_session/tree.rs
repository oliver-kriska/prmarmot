//! The Files tree. Only the visit's folds survive a projection; the caller
//! owns the filter, the file in view and when a passive scroll may follow it.

use prmarmot_core::reader::{copy, files, load, marks, tree};

use super::{ReaderSession, State};

pub(super) struct Visit {
    shape: tree::Shape,
    folds: Option<tree::Folds>,
    searching: bool,
}

impl Visit {
    /// Choose the shape on open, but wait for the first snapshot to know
    /// the entry path: a saved reading place may have chosen it.
    pub(super) fn new(opened: &load::Opened) -> Self {
        let listed = opened.batch.entries.len();
        let total = opened.pull.changed_files;
        let more =
            opened.paged && !marks::listing_complete(opened.batch.stopped.is_some(), listed, total);
        Self {
            shape: tree::Shape::for_visit((total > 0).then_some(total), listed, more),
            folds: None,
            searching: false,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderTreeInput {
    pub query: String,
    pub unviewed_only: bool,
    /// Real file path, never a row number or the displayed name.
    pub current: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderTree {
    pub rows: Vec<ReaderTreeRow>,
    pub matching: u32,
    pub listed: u32,
    pub header_count: String,
    /// Scroll target: the current leaf or the closed row that holds it.
    /// None when there is no current file or the filter hides it.
    pub reading_path: Option<String>,
    pub current_hidden: Option<String>,
    pub empty: Option<String>,
    /// The way out beside `current_hidden` or `empty`.
    pub action: Option<String>,
    /// Destinations in manifest order, including matches in closed folders.
    #[uniffi(default = None)]
    pub previous_file: Option<String>,
    #[uniffi(default = None)]
    pub next_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderTreeRow {
    /// Full path, including the innermost folder of a joined chain. Use
    /// this for every action; core keeps the fold by the outer folder.
    pub path: String,
    pub depth: u32,
    /// Uncut; the view truncates in the middle if needed.
    pub label: String,
    pub accessible_name: String,
    pub mark: ReaderTreeMark,
    pub kind: ReaderTreeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderTreeMark {
    Unviewed,
    Viewed,
    Changed,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderTreeKind {
    Folder {
        open: bool,
        reading: Option<String>,
        /// What the filter keeps, including folded descendants.
        matching: u32,
        /// The tally covers the whole listed folder, even under a filter.
        files: u32,
        viewed: u32,
        changed: u32,
        count: Option<String>,
        short_count: Option<String>,
        more: String,
    },
    File {
        current: bool,
        /// Core's distinguishing parent across the whole listing.
        parent: String,
        letter: String,
        unresolved: Option<u32>,
    },
}

impl ReaderTreeInput {
    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn filtered(&self) -> bool {
        self.searching() || self.unviewed_only
    }

    fn shown(&self, state: &State) -> Vec<bool> {
        let mut shown = vec![false; state.entries.len()];
        for at in files::filter(&state.entries, &self.query) {
            shown[at] =
                !(self.unviewed_only && state.marks.ticked.contains(&state.entries[at].path));
        }
        shown
    }

    /// The menu and the command both take this same snapshot, before any
    /// tick can shrink an Unviewed only result.
    pub(super) fn cover(&self, state: &State, path: &str) -> marks::Cover {
        let complete = marks::listing_complete(
            state.stopped.is_some(),
            state.entries.len(),
            state.pull.changed_files,
        );
        let kept = self.filtered().then(|| self.shown(state));
        marks::cover(&state.entries, path, complete, kept.as_deref())
    }

    fn project(
        &self,
        state: &mut State,
        follow: bool,
        by_hand: Option<(&str, bool)>,
    ) -> ReaderTree {
        let shown = self.shown(state);
        let items: Vec<_> = state
            .entries
            .iter()
            .zip(&shown)
            .map(|(entry, &shown)| tree::Item {
                path: &entry.path,
                shown,
            })
            .collect();
        let current = self
            .current
            .as_deref()
            .and_then(|path| items.iter().position(|i| i.path == path));
        let entry = items.get(current.unwrap_or(0)).map(|i| i.path);
        let visit = &mut state.tree;
        let folds = visit
            .folds
            .get_or_insert_with(|| tree::Folds::new(visit.shape, entry));
        let searching = self.searching();
        if visit.searching && !searching {
            folds.end_search();
        }
        visit.searching = searching;
        let visible = current.filter(|&at| shown[at]).map(|at| items[at].path);
        if let Some(path) = visible.filter(|_| follow && !searching) {
            folds.follow(path);
        }
        let mut rows = tree::rows(&items, folds, searching, current);
        if let Some((path, open)) = by_hand {
            // A stale row after a page split must not fold its ancestor.
            if let Some(tree::Row::Folder(folder)) = rows.iter().find(|row| row.path() == path) {
                folds.by_hand(folder, open, searching, current.map(|at| items[at].path));
                rows = tree::rows(&items, folds, searching, current);
            }
        }
        let reading_path = visible
            .and_then(|path| tree::locate(&rows, path))
            .map(|at| rows[at].path().to_owned());
        let matching = shown.iter().filter(|&&keep| keep).count();
        let listed = items.len();
        let partial = listed < state.pull.changed_files;
        let hidden = !rows.is_empty() && current.is_some_and(|at| !shown[at]);
        let empty = if rows.is_empty() {
            tree::empty(&self.query, self.unviewed_only)
        } else {
            None
        };
        // Reuse the tree's mask for both commands. A hidden file still
        // anchors a step, but a path from a stale listing cannot.
        let destination = |forward| {
            if self.current.is_some() && current.is_none() {
                return None;
            }
            let at = files::step(listed, current, Some(&shown), forward)?;
            Some(items[at].path.to_owned())
        };
        ReaderTree {
            rows: project_rows(state, rows, self.filtered(), partial),
            matching: matching as u32,
            listed: listed as u32,
            header_count: tree::header_count(matching, listed, partial),
            reading_path,
            current_hidden: hidden.then(|| copy::CURRENT_HIDDEN_BY_FILTER.into()),
            action: empty
                .as_ref()
                .map(|e| e.action.into())
                .or_else(|| hidden.then(|| copy::CLEAR_FILTERS.into())),
            empty: empty.map(|e| e.text),
            previous_file: destination(false),
            next_file: destination(true),
        }
    }
}

fn project_rows(
    state: &State,
    rows: Vec<tree::Row>,
    filtered: bool,
    partial: bool,
) -> Vec<ReaderTreeRow> {
    let paths: Vec<_> = state.entries.iter().map(|e| e.path.as_str()).collect();
    let parents = files::distinguishing_parents(&paths);
    let marks = &state.marks;
    let tallies = tree::tallies(&rows, &paths, &marks.ticked, &marks.changed);
    let counts = state.review.state().counts();
    rows.into_iter()
        .zip(tallies)
        .map(|(row, tally)| match row {
            tree::Row::Folder(folder) => {
                let tally = tally.unwrap_or_default();
                ReaderTreeRow {
                    accessible_name: tree::folder_name(&folder, Some(tally), filtered, partial),
                    mark: match tally.mark() {
                        tree::FolderMark::None => ReaderTreeMark::Unviewed,
                        tree::FolderMark::Some => ReaderTreeMark::Mixed,
                        tree::FolderMark::All => ReaderTreeMark::Viewed,
                    },
                    kind: ReaderTreeKind::Folder {
                        open: folder.open,
                        reading: folder.reading.then(|| tree::READING.into()),
                        matching: folder.files as u32,
                        files: tally.files as u32,
                        viewed: tally.viewed as u32,
                        changed: tally.changed as u32,
                        count: (!folder.open).then(|| {
                            tree::folder_closed_count(folder.files, tally, filtered, partial)
                        }),
                        short_count: (!folder.open).then(|| {
                            tree::folder_closed_count_files(folder.files, tally, filtered, partial)
                        }),
                        more: copy::folder_more(&folder.path),
                    },
                    path: folder.path,
                    depth: folder.depth as u32,
                    label: folder.label,
                }
            }
            tree::Row::Leaf(leaf) => {
                let entry = &state.entries[leaf.entry];
                let unresolved = counts.get(&leaf.path).map(|&(count, _)| count);
                let (mark, slot) = if marks.ticked.contains(&leaf.path) {
                    (tree::Mark::Viewed, ReaderTreeMark::Viewed)
                } else if marks.changed.contains(&leaf.path) {
                    (tree::Mark::Changed, ReaderTreeMark::Changed)
                } else {
                    (tree::Mark::Unviewed, ReaderTreeMark::Unviewed)
                };
                ReaderTreeRow {
                    accessible_name: tree::leaf_name(
                        &leaf.path,
                        entry.kind,
                        mark,
                        unresolved,
                        leaf.current,
                        entry.former_path.as_deref(),
                    ),
                    mark: slot,
                    kind: ReaderTreeKind::File {
                        current: leaf.current,
                        parent: parents[leaf.entry].into(),
                        letter: tree::kind_letter(entry.kind).into(),
                        unresolved: unresolved.map(|n| n as u32),
                    },
                    label: files::short_name(&leaf.path).into(),
                    path: leaf.path,
                    depth: leaf.depth as u32,
                }
            }
        })
        .collect()
}

#[uniffi::export]
impl ReaderSession {
    /// Pass `follow` for a passive move or once on release, not while
    /// interacting with the tree. Only scroll to the returned reading path.
    pub fn tree(&self, input: ReaderTreeInput, follow: bool) -> ReaderTree {
        input.project(&mut self.lock(), follow, None)
    }

    /// A manual disclosure, including core's hold around the current file.
    pub fn set_tree_folder(&self, input: ReaderTreeInput, path: String, open: bool) -> ReaderTree {
        input.project(&mut self.lock(), false, Some((&path, open)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::ReadingSide;
    use crate::reader::tests::{answer, Script};
    use crate::reader_session::tests::{opened, pull, DIFF};
    use crate::reader_session::{
        reader_forget_reading_position, reader_forget_reading_position_of, threads, ReaderCancel,
    };
    use futures::executor::block_on;
    use std::sync::Arc;

    fn input(path: &str) -> ReaderTreeInput {
        ReaderTreeInput {
            current: Some(path.into()),
            ..Default::default()
        }
    }

    #[test]
    fn file_steps_follow_filters_but_ignore_disclosure_and_do_not_wrap() {
        let s = opened(&Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]));
        let first = "Cargo.lock";
        let middle = "docs/a.md";
        let last = "src/turns.rs";
        let step = |req, forward| {
            let tree = s.tree(req, false);
            if forward {
                tree.next_file
            } else {
                tree.previous_file
            }
        };
        assert_eq!(step(Default::default(), true).as_deref(), Some(first));
        assert_eq!(step(Default::default(), false).as_deref(), Some(last));
        assert_eq!(step(input(first), false), None);
        assert_eq!(step(input(last), true), None);
        assert_eq!(step(input("gone"), true), None);

        let mut req = input(first);
        req.query = " SRC/ ".into();
        s.set_tree_folder(req.clone(), "src".into(), false);
        assert_eq!(step(req.clone(), true).as_deref(), Some(last));
        req.query = "absent".into();
        assert_eq!(step(req, true), None);

        s.toggle_viewed(middle.into()).unwrap();
        let mut req = input(middle);
        req.unviewed_only = true;
        assert_eq!(step(req.clone(), false).as_deref(), Some(first));
        assert_eq!(step(req.clone(), true).as_deref(), Some(last));
        req.current = Some(first.into());
        assert_eq!(step(req.clone(), true).as_deref(), Some(last));
        req.query = "docs".into();
        assert_eq!(step(req, true), None);
    }

    #[test]
    fn joined_rows_and_duplicate_names_use_the_whole_listing() {
        let diff = DIFF
            .replace("src/turns.rs", "src/shared/turns.rs")
            .replace("docs/a.md", "lib/shared/turns.rs");
        let s = opened(&Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, diff.as_bytes(), false),
        ]));
        let mut req = input("lib/shared/turns.rs");
        let t = s.tree(req.clone(), false);
        assert_eq!(t.header_count, tree::header_count(3, 3, false));
        assert_eq!(
            t.rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            [
                "lib/shared",
                "lib/shared/turns.rs",
                "src/shared",
                "src/shared/turns.rs",
                "Cargo.lock"
            ]
        );
        assert_eq!(t.rows[0].label, "lib/shared");
        assert_eq!(t.rows[1].depth, 1);
        assert!(
            matches!(&t.rows[1].kind, ReaderTreeKind::File { current: true, parent, .. } if parent == "lib")
        );
        req.query = " SRC/ ".into();
        let t = s.tree(req.clone(), true);
        assert_eq!(t.reading_path, None);
        assert_eq!(
            t.current_hidden.as_deref(),
            Some(copy::CURRENT_HIDDEN_BY_FILTER)
        );
        assert_eq!(t.action.as_deref(), Some(copy::CLEAR_FILTERS));
        assert!(matches!(&t.rows[1].kind, ReaderTreeKind::File { parent, .. } if parent == "src"));
        let t = s.set_tree_folder(req.clone(), "src/shared".into(), false);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(s.tree(req.clone(), true).rows.len(), 1);
        // Clearing the query ends the search folds, not browsing folds.
        assert_eq!(s.tree(ReaderTreeInput::default(), false).rows.len(), 5);
        assert_eq!(s.tree(req, false).rows.len(), 2);
    }

    #[test]
    fn compact_follows_on_release_and_respects_a_manual_hold() {
        let s = opened(&Script::new(vec![
            answer(200, pull(tree::EXPAND_ALL_UP_TO + 1).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]));
        let docs = input("docs/a.md");
        let src = input("src/turns.rs");
        let initial = s.tree(docs.clone(), false);
        assert_eq!(initial.reading_path, docs.current);
        assert_eq!(initial.header_count, tree::header_count(3, 3, true));
        let t = s.tree(src.clone(), false);
        assert_eq!(t.reading_path.as_deref(), Some("src"));
        let tally = tree::Tally {
            files: 1,
            ..Default::default()
        };
        let expected = tree::folder_closed_count(1, tally, false, true);
        assert!(
            matches!(&t.rows[2].kind, ReaderTreeKind::Folder { reading: Some(word), count: Some(count), .. }
            if word == tree::READING && count == &expected)
        );
        assert_eq!(s.tree(src.clone(), true).reading_path, src.current);
        assert_eq!(s.tree(docs.clone(), true), initial);
        assert_eq!(
            s.tree(src.clone(), false).reading_path.as_deref(),
            Some("src")
        );
        s.tree(src.clone(), true);
        s.set_tree_folder(src.clone(), "src".into(), false);
        assert_eq!(
            s.tree(src.clone(), true).reading_path.as_deref(),
            Some("src")
        );
        s.tree(docs, true);
        assert_eq!(s.tree(src.clone(), true).reading_path, src.current);
    }

    #[test]
    fn leaf_counts_and_reader_words_use_core() {
        let s = opened(&Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
            answer(200, &threads::tests::first_page(), false),
        ]));
        block_on(s.load_threads(false, Arc::new(ReaderCancel::new()))).unwrap();
        let t = s.tree(input("src/turns.rs"), false);
        let row = t.rows.iter().find(|r| r.path == "src/turns.rs").unwrap();
        assert!(matches!(
            row.kind,
            ReaderTreeKind::File {
                unresolved: Some(3),
                ..
            }
        ));
        assert!(row.accessible_name.contains(&row.path));
        assert_eq!(
            s.changed_reading(),
            copy::changed_reading(super::super::NOUN, "bbbbbbb")
        );
        assert_eq!(
            reader_forget_reading_position(),
            copy::FORGET_READING_POSITION
        );
        assert_eq!(
            reader_forget_reading_position_of("o/r".into(), 5),
            copy::forget_reading_position_of("o/r", '#', 5)
        );
        let marker = threads::reader_hidden_marker(2, ReadingSide::Old, 7, row.path.clone());
        let old = prmarmot_core::reader::place::Side::Old;
        assert_eq!(marker.name, copy::hidden_marker_name(2, old, 7));
        assert_eq!(
            marker.accessible_name,
            copy::hidden_marker_accessible_name(2, old, 7, &row.path)
        );
        assert_eq!(
            threads::reader_show_hidden_threads(2),
            copy::show_hidden_threads(2)
        );
    }
}
