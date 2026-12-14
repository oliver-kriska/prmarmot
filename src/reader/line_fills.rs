//! The reader's own line fills (hub 1223 #5): with a diff colour scheme
//! that carries line backgrounds the kit's change wash is off and each
//! changed run is a decoration in the scheme's fill.
//!
//! The kit finds a row's decoration by scanning that file's decorations
//! (gpui-component 0.13 `Decorations::at`), so a frame never hands it a
//! whole file: only a window of runs around the line at the top of the
//! view, and the files below it, at most [`MAX_FILL_RUNS_DRAWN`] in all.
//! The window moves when the top comes near its edge.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;

use gpui::{Hsla, SharedString};
use gpui_component::diff::{DiffDecoration, DiffLineRange, DiffSide};
use prmarmot_core::reader::files::FileEntry;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::rows::{self, ChangedRange, ContextRun};

/// Runs kept above the top line in its file, for a scroll up.
pub const FILL_RUNS_BEFORE: usize = 100;
/// Runs from the top line down in its file; each is at least one row, so
/// far more than a screen.
pub const FILL_RUNS_AFTER: usize = 300;
/// Runs one frame hands the kit in all, the files below included.
pub const MAX_FILL_RUNS_DRAWN: usize = 600;
/// Files a frame looks at, the top one included. Every file below the
/// top draws at least its header, never shorter than a code row (the
/// kit's font size x 1.6, about 19 pt at the smallest font), so 256 files
/// are over 4,800 pt: more than any window shows. A frame's work is then
/// the same for 50 files or 3,000 (hub 1260): files past this get their
/// fills when the view reaches them.
pub const MAX_FILL_FILES_LOOKED_AT: usize = 256;

/// Where the top of the view is: the file's index in the entries, and the
/// top line on each side (0 where that side shows none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Top {
    pub file: usize,
    pub old: u32,
    pub new: u32,
}

#[derive(Default)]
pub(super) struct LineFills {
    runs: HashMap<String, Vec<ChangedRange>>,
    /// Each file's unchanged runs: the rows Unified draws with both numbers.
    context: HashMap<String, Vec<ContextRun>>,
    /// The window last handed out: the top file and its run range there.
    window: Cell<Option<(usize, Range<usize>)>>,
    /// The last frame was drawn before the view had a top line.
    untopped: Cell<bool>,
}

impl LineFills {
    pub(super) fn of(
        runs: HashMap<String, Vec<ChangedRange>>,
        context: HashMap<String, Vec<ContextRun>>,
    ) -> Self {
        let mut fills = Self::default();
        fills.extend(runs, context);
        fills
    }

    pub(super) fn extend(
        &mut self,
        runs: HashMap<String, Vec<ChangedRange>>,
        context: HashMap<String, Vec<ContextRun>>,
    ) {
        self.runs.extend(runs);
        self.context.extend(context);
        self.window.set(None);
    }

    /// A file loaded on request: its runs from its patch text.
    pub(super) fn insert(&mut self, path: String, patch: &str) {
        self.runs.insert(path.clone(), rows::changed_ranges(patch));
        self.context.insert(path, rows::context_runs(patch));
        self.window.set(None);
    }

    /// The row Unified draws a line on: an unchanged old line sits on its
    /// new line's row.
    pub(super) fn unified_row(&self, path: &str, side: Side, line: u32) -> (Side, u32) {
        match side {
            Side::Old => self
                .context
                .get(path)
                .and_then(|runs| rows::new_line_of(runs, line))
                .map_or((side, line), |new| (Side::New, new)),
            Side::New => (side, line),
        }
    }

    /// A removed line followed by another removal cannot be the kit's
    /// fallback to the last old line above a viewport full of additions.
    pub(super) fn removal_continues(&self, path: &str, line: u32) -> bool {
        self.runs.get(path).is_some_and(|runs| {
            runs.iter()
                .any(|run| run.side == Side::Old && (run.start..run.end).contains(&line))
        })
    }

    /// The decorations for one frame in `added` and `removed`.
    pub(super) fn decorations(
        &self,
        entries: &[FileEntry],
        top: Option<Top>,
        added: Hsla,
        removed: Hsla,
    ) -> Vec<DiffDecoration> {
        let runs_of = |file: usize| self.runs_of(entries, file);
        let drawn = frame(entries.len(), top, runs_of);
        self.untopped.set(top.is_none() && !drawn.is_empty());
        self.window.set(
            top.filter(|top| top.file < entries.len())
                .map(|top| (top.file, window(runs_of(top.file), top))),
        );
        let mut out = Vec::new();
        for (file, range) in drawn {
            let path = SharedString::from(entries[file].path.clone());
            out.extend(runs_of(file)[range].iter().map(|run| {
                let (side, fill) = match run.side {
                    Side::Old => (DiffSide::Original, removed),
                    Side::New => (DiffSide::Modified, added),
                };
                DiffDecoration::new(DiffLineRange::new(
                    path.clone(),
                    side,
                    run.start as usize,
                    run.end as usize,
                ))
                .with_background(fill)
            }));
        }
        out
    }

    /// One file's changed runs, by its index in the entries.
    fn runs_of(&self, entries: &[FileEntry], file: usize) -> &[ChangedRange] {
        entries
            .get(file)
            .and_then(|entry| self.runs.get(&entry.path))
            .map_or(&[][..], Vec::as_slice)
    }

    /// Whether the view has come near the edge of the window last drawn,
    /// so the reader draws again to move it.
    pub(super) fn stale(&self, entries: &[FileEntry], top: Top) -> bool {
        if self.untopped.get() {
            return true;
        }
        let Some((file, drawn)) = self.window.take() else {
            return false;
        };
        let runs = self.runs_of(entries, top.file);
        let stale = file != top.file || near_edge(runs, top, &drawn);
        self.window.set(Some((file, drawn)));
        stale
    }
}

/// The first run not wholly above the top line. Runs are in patch order,
/// the order rows are drawn; each side's numbers only grow, but the two
/// sides interleave, so this is a scan (one file: at most
/// `MAX_CHANGED_RANGES`), not a binary search.
fn first_at(runs: &[ChangedRange], top: Top) -> usize {
    runs.iter()
        .position(|run| {
            run.end
                >= match run.side {
                    Side::Old => top.old,
                    Side::New => top.new,
                }
        })
        .unwrap_or(runs.len())
}

/// The runs of the top file a frame draws.
pub fn window(runs: &[ChangedRange], top: Top) -> Range<usize> {
    let at = first_at(runs, top);
    at.saturating_sub(FILL_RUNS_BEFORE)..(at + FILL_RUNS_AFTER).min(runs.len())
}

/// Half a margin left on either side of the window.
fn near_edge(runs: &[ChangedRange], top: Top, drawn: &Range<usize>) -> bool {
    let at = first_at(runs, top);
    (drawn.start > 0 && at < drawn.start + FILL_RUNS_BEFORE / 2)
        || (drawn.end < runs.len() && at + FILL_RUNS_AFTER / 2 > drawn.end)
}

/// The runs one frame draws, per file: the top file's window, then the
/// files below from their first run, until [`MAX_FILL_RUNS_DRAWN`] runs
/// or [`MAX_FILL_FILES_LOOKED_AT`] files. Without a top yet, from the
/// first file. `runs_of` is asked only for the files looked at, so a
/// frame costs the same however many files the pull request has.
pub fn frame<'a>(
    files: usize,
    top: Option<Top>,
    runs_of: impl Fn(usize) -> &'a [ChangedRange],
) -> Vec<(usize, Range<usize>)> {
    let start = top.map_or(0, |top| top.file).min(files);
    let end = files.min(start + MAX_FILL_FILES_LOOKED_AT);
    let mut out = Vec::new();
    let mut total = 0;
    for file in start..end {
        let file_runs = runs_of(file);
        let range = match top {
            Some(top) if file == top.file => window(file_runs, top),
            _ => 0..file_runs.len(),
        };
        let range = range.start..range.end.min(range.start + (MAX_FILL_RUNS_DRAWN - total));
        total += range.len();
        if !range.is_empty() {
            out.push((file, range));
        }
        if total >= MAX_FILL_RUNS_DRAWN {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review 0c5ed7a L2 does not hold: the reader puts one side's number
    /// in for the other only when that side has no line in this file at or
    /// above the view (the kit gives the last line above otherwise). Then
    /// no run of that side comes before the top, so skewed numbers on it
    /// cannot move the window: 400 additions at new 1..800, then removals
    /// at old 1..100 below them; the top on new 601 finds run 300.
    #[test]
    fn a_side_put_in_for_the_other_finds_the_run_under_the_top() {
        let mut file = runs(400);
        file.extend((0..50).map(|i| ChangedRange {
            side: Side::Old,
            start: 2 * i + 1,
            end: 2 * i + 1,
        }));
        let at = Top {
            file: 0,
            old: 601,
            new: 601,
        };
        assert_eq!(first_at(&file, at), 300);
        assert!(window(&file, at).contains(&300));
    }

    fn frame_of(files: &[&[ChangedRange]], top: Option<Top>) -> Vec<(usize, Range<usize>)> {
        frame(files.len(), top, |file| files[file])
    }

    /// Hub 1260: a scrolled frame looks only at the files it can show,
    /// from the top file down; never at a file above the top or past
    /// [`MAX_FILL_FILES_LOOKED_AT`], however long the list.
    #[test]
    fn a_frame_looks_only_at_the_files_it_can_show() {
        for files in [571, 3_000] {
            let looked = std::cell::RefCell::new(Vec::new());
            let drawn = frame(files, Some(top(400, 1)), |file| {
                looked.borrow_mut().push(file);
                &[][..]
            });
            assert!(drawn.is_empty());
            let looked = looked.into_inner();
            let first = looked.iter().min().copied();
            assert_eq!(first, Some(400), "{files}");
            assert!(
                looked.len() <= MAX_FILL_FILES_LOOKED_AT,
                "{files}: {}",
                looked.len()
            );
            assert!(looked.iter().all(|&f| f < 400 + MAX_FILL_FILES_LOOKED_AT));
        }
        // Near the end of the list it stops at the last file.
        let looked = std::cell::Cell::new(0);
        frame(3_000, Some(top(2_990, 1)), |_| {
            looked.set(looked.get() + 1);
            &[][..]
        });
        assert_eq!(looked.get(), 10);
    }

    /// `n` one-line added runs with a context line between each.
    fn runs(n: u32) -> Vec<ChangedRange> {
        (0..n)
            .map(|i| ChangedRange {
                side: Side::New,
                start: 2 * i + 1,
                end: 2 * i + 1,
            })
            .collect()
    }

    fn top(file: usize, new: u32) -> Top {
        Top {
            file,
            old: new,
            new,
        }
    }

    #[test]
    fn the_window_is_around_the_top_line() {
        let file = runs(10_000);
        // Line 4001 is run 2000.
        assert_eq!(window(&file, top(0, 4001)), 1900..2300);
        assert_eq!(window(&file, top(0, 1)), 0..FILL_RUNS_AFTER);
        assert_eq!(window(&file, top(0, 19_999)), 9_899..10_000);
        assert_eq!(window(&runs(5), top(0, 3)), 0..5);
        assert_eq!(window(&[], top(0, 3)), 0..0);
    }

    #[test]
    fn a_window_finds_its_place_on_either_side() {
        // A removal then an addition: old 10-12, new 10-11.
        let file = [
            ChangedRange {
                side: Side::Old,
                start: 10,
                end: 12,
            },
            ChangedRange {
                side: Side::New,
                start: 10,
                end: 11,
            },
            ChangedRange {
                side: Side::New,
                start: 40,
                end: 40,
            },
        ];
        let at = |old, new| first_at(&file, Top { file: 0, old, new });
        assert_eq!(at(5, 5), 0);
        assert_eq!(at(13, 12), 2, "both runs above the top");
        assert_eq!(at(11, 30), 0, "the removal still shows");
    }

    /// No frame hands the kit more than MAX_FILL_RUNS_DRAWN runs, however
    /// large the files, and the files above the top are not drawn.
    #[test]
    fn a_frame_is_bounded_whatever_the_pull_request() {
        let big = runs(30_000);
        let small = runs(5);
        let files: Vec<&[ChangedRange]> = vec![&small, &big, &small, &big, &small];
        let drawn = frame_of(&files, Some(top(1, 20_001)));
        let total: usize = drawn.iter().map(|(_, r)| r.len()).sum();
        assert!(total <= MAX_FILL_RUNS_DRAWN);
        assert_eq!(drawn[0], (1, 9_900..10_300));
        assert_eq!(drawn[1], (2, 0..5));
        assert_eq!(drawn[2], (3, 0..MAX_FILL_RUNS_DRAWN - 405));
        assert!(drawn.iter().all(|(file, _)| *file >= 1));
        // Before the view has a top: from the first file.
        let first = frame_of(&files, None);
        assert_eq!(first[0], (0, 0..5));
        assert!(first.iter().map(|(_, r)| r.len()).sum::<usize>() <= MAX_FILL_RUNS_DRAWN);
    }

    /// Review 0c5ed7a M6: the densest file an admitted patch can make, a
    /// run per counted line, still hands the kit one bounded window.
    #[test]
    fn the_densest_file_draws_one_bounded_window() {
        let dense = runs(rows::MAX_CHANGED_RANGES as u32);
        let files: Vec<&[ChangedRange]> = vec![&dense, &dense];
        for line in [1, 25_001, 2 * rows::MAX_CHANGED_RANGES as u32 - 1] {
            let drawn = frame_of(&files, Some(top(0, line)));
            let total: usize = drawn.iter().map(|(_, r)| r.len()).sum();
            assert!(total <= MAX_FILL_RUNS_DRAWN, "{line}: {total}");
            assert!(total > 0, "{line}");
        }
    }

    #[test]
    fn the_window_moves_only_near_its_edge() {
        let file = runs(10_000);
        let drawn = window(&file, top(0, 4001));
        assert!(!near_edge(&file, top(0, 4001), &drawn));
        // 100 runs further down: still inside the margin.
        assert!(!near_edge(&file, top(0, 4201), &drawn));
        // Past half the margin below.
        assert!(near_edge(&file, top(0, 4401), &drawn));
        // Half the margin above.
        assert!(near_edge(&file, top(0, 3801), &drawn));
        // A window that reaches the file's ends never needs to move there.
        let whole = window(&runs(50), top(0, 1));
        assert!(!near_edge(&runs(50), top(0, 99), &whole));
    }
}

/// Hub 1260: what one frame's fill lookup costs on a real listing. Run by
/// hand: `PRMARMOT_FILLS_FIXTURE=<dir of files-*.json> cargo test -p
/// prmarmot fill_lookup_cost -- --ignored --nocapture`.
#[cfg(test)]
mod cost {
    use super::*;
    use prmarmot_core::reader::files::FileState;
    use prmarmot_core::reader::patch::ChangeKind;
    use std::collections::HashMap;

    #[test]
    #[ignore]
    fn fill_lookup_cost() {
        let Some(dir) = std::env::var_os("PRMARMOT_FILLS_FIXTURE") else {
            return;
        };
        let mut entries = Vec::new();
        let mut runs = HashMap::new();
        let mut context = HashMap::new();
        for page in 1.. {
            let file = std::path::Path::new(&dir).join(format!("files-{page}.json"));
            let Ok(text) = std::fs::read_to_string(&file) else {
                break;
            };
            let list: Vec<serde_json::Value> = serde_json::from_str(&text).expect("json");
            for item in list {
                let path = item["filename"].as_str().expect("filename").to_owned();
                let patch = item["patch"].as_str().unwrap_or("");
                runs.insert(path.clone(), rows::changed_ranges(patch));
                context.insert(path.clone(), rows::context_runs(patch));
                entries.push(FileEntry {
                    path,
                    former_path: None,
                    kind: ChangeKind::Modified,
                    additions: 0,
                    deletions: 0,
                    state: FileState::Shown,
                    metadata_only: false,
                    mode_changed: false,
                    version: None,
                });
            }
        }
        let fills = LineFills::of(runs, context);
        let ink = gpui::hsla(0., 0., 0.5, 1.);
        let frames = 2_000u32;
        for (name, file) in [("top file 0", 0), ("middle", entries.len() / 2)] {
            let top = Top {
                file,
                old: 1,
                new: 1,
            };
            let mut drawn = 0;
            let started = std::time::Instant::now();
            for _ in 0..frames {
                drawn += fills.decorations(&entries, Some(top), ink, ink).len();
            }
            let each = started.elapsed() / frames;
            println!(
                "fills: {} files, {name}: {:.1} us per frame, {} runs drawn",
                entries.len(),
                each.as_secs_f64() * 1e6,
                drawn / frames as usize
            );
        }
    }
}
