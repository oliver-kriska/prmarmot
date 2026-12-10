//! The changed line runs of one file's patch (hub 1223 #5): what the
//! reader fills itself when a diff colour scheme carries line backgrounds,
//! in place of the kit's change wash. Pure: the patch text in, the runs
//! out, each on one side, never across a context line or a hunk.

use crate::reader::admission::MAX_FILE_LINES;
use crate::reader::place::Side;

/// Runs one file keeps at most. A run starts only at a changed line, and
/// a hunk header is not a counted line, so a file of one-line hunks has a
/// run per counted line (review 0c5ed7a M6): this never cuts a file the
/// reader admits; past it the rest stays unfilled. Only a window of them
/// is drawn in a frame (the app's `MAX_FILL_RUNS_DRAWN`).
pub const MAX_CHANGED_RANGES: usize = MAX_FILE_LINES;

/// One contiguous run of added (`New`) or removed (`Old`) lines, by line
/// number on its side, from 1, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangedRange {
    pub side: Side,
    pub start: u32,
    pub end: u32,
}

/// Unchanged runs one file keeps at most; like changed runs, one per
/// counted line at worst, so enough for any admitted file.
pub const MAX_CONTEXT_RUNS: usize = MAX_FILE_LINES;

/// A run of unchanged lines: Unified draws each as one row carrying both
/// numbers, `old + i` beside `new + i` for `i < len`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextRun {
    pub old: u32,
    pub new: u32,
    pub len: u32,
}

/// The unchanged runs of one file's patch text, in patch order (both
/// sides' numbers grow along it).
pub fn context_runs(patch: &str) -> Vec<ContextRun> {
    let mut runs: Vec<ContextRun> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    // Whether the last run is still growing: no change or hunk since.
    let mut open = false;
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("@@") {
            open = false;
            match crate::reader::words::hunk_starts(rest) {
                Some((o, n)) => (old, new, in_hunk) = (o, n, true),
                None => in_hunk = false,
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match line.as_bytes().first() {
            Some(b'-') => {
                open = false;
                old = old.saturating_add(1);
            }
            Some(b'+') => {
                open = false;
                new = new.saturating_add(1);
            }
            Some(b'\\') => {}
            Some(b' ') | None => {
                if let Some(run) = runs.last_mut().filter(|_| open) {
                    run.len = run.len.saturating_add(1);
                } else if runs.len() < MAX_CONTEXT_RUNS {
                    runs.push(ContextRun { old, new, len: 1 });
                    open = true;
                } else {
                    break;
                }
                old = old.saturating_add(1);
                new = new.saturating_add(1);
            }
            Some(_) => {
                open = false;
                in_hunk = false;
            }
        }
    }
    runs
}

/// The new-side number of the Unified row old line `old` sits on, when
/// that line is unchanged; `None` for a removed line or one not shown.
pub fn new_line_of(runs: &[ContextRun], old: u32) -> Option<u32> {
    // Widened: a run near the top of `u32` ends past it (review L6).
    let at = runs.partition_point(|run| u64::from(run.old) + u64::from(run.len) <= u64::from(old));
    let run = runs.get(at)?;
    (run.old <= old).then(|| run.new.saturating_add(old - run.old))
}

/// The changed runs of one file's patch text, in patch order.
pub fn changed_ranges(patch: &str) -> Vec<ChangedRange> {
    let mut runs: Vec<ChangedRange> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    // The run each side is extending, until context or a hunk ends it.
    let (mut removing, mut adding): (Option<usize>, Option<usize>) = (None, None);
    for raw in patch.lines() {
        if runs.len() >= MAX_CHANGED_RANGES {
            break;
        }
        if let Some(rest) = raw.strip_prefix("@@") {
            (removing, adding) = (None, None);
            match crate::reader::words::hunk_starts(rest) {
                Some((o, n)) => (old, new, in_hunk) = (o, n, true),
                None => in_hunk = false,
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match line.as_bytes().first() {
            Some(b'-') => {
                extend(&mut runs, &mut removing, Side::Old, old);
                old = old.saturating_add(1);
            }
            Some(b'+') => {
                extend(&mut runs, &mut adding, Side::New, new);
                new = new.saturating_add(1);
            }
            // "\ No newline at end of file" belongs to the line before.
            Some(b'\\') => {}
            Some(b' ') | None => {
                (removing, adding) = (None, None);
                old = old.saturating_add(1);
                new = new.saturating_add(1);
            }
            // Anything else ends the hunk (the next file's header).
            Some(_) => {
                (removing, adding) = (None, None);
                in_hunk = false;
            }
        }
    }
    runs
}

/// Line `line` on `side`: the open run grows, or a new one starts.
fn extend(runs: &mut Vec<ChangedRange>, open: &mut Option<usize>, side: Side, line: u32) {
    match open.and_then(|ix| runs.get_mut(ix)) {
        Some(run) => run.end = line,
        None => {
            *open = Some(runs.len());
            runs.push(ChangedRange {
                side,
                start: line,
                end: line,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review 0c5ed7a L6: line numbers at the top of `u32` neither panic
    /// (debug) nor wrap (release); they stop at the largest number.
    #[test]
    fn line_numbers_at_the_limit_stop_there() {
        let max = u32::MAX;
        let patch = format!("@@ -{max},3 +{max},3 @@\n a\n b\n-c\n+d\n e\n");
        // Past the limit every number stays at it: the removed and the
        // added line each make a one-line run there, never a wrapped one.
        assert_eq!(
            changed_ranges(&patch),
            [run(Side::Old, max, max), run(Side::New, max, max)]
        );
        let context = context_runs(&patch);
        assert_eq!(context[0].old, max);
        assert_eq!(new_line_of(&context, max), Some(max));
        assert_eq!(new_line_of(&context, max - 1), None);
    }

    fn run(side: Side, start: u32, end: u32) -> ChangedRange {
        ChangedRange { side, start, end }
    }

    #[test]
    fn a_pure_addition_is_one_new_run() {
        let patch = "@@ -1,2 +1,5 @@\n a\n+b\n+c\n+d\n e\n";
        assert_eq!(changed_ranges(patch), [run(Side::New, 2, 4)]);
    }

    #[test]
    fn a_pure_removal_is_one_old_run() {
        let patch = "@@ -10,4 +10,1 @@\n a\n-b\n-c\n-d\n";
        assert_eq!(changed_ranges(patch), [run(Side::Old, 11, 13)]);
    }

    #[test]
    fn a_replacement_block_is_a_run_on_each_side() {
        let patch = "@@ -1,4 +1,5 @@\n a\n-b\n-c\n+B\n+C\n+D\n d\n";
        assert_eq!(
            changed_ranges(patch),
            [run(Side::Old, 2, 3), run(Side::New, 2, 4)]
        );
    }

    #[test]
    fn context_and_hunks_split_runs() {
        // Two blocks in one hunk, then a hunk whose numbers continue the
        // last run: still its own run.
        let patch = "@@ -1,5 +1,5 @@\n-a\n+A\n b\n-c\n+C\n@@ -4,2 +4,2 @@\n-d\n+D\n";
        assert_eq!(
            changed_ranges(patch),
            [
                run(Side::Old, 1, 1),
                run(Side::New, 1, 1),
                run(Side::Old, 3, 3),
                run(Side::New, 3, 3),
                run(Side::Old, 4, 4),
                run(Side::New, 4, 4),
            ]
        );
    }

    #[test]
    fn a_no_newline_marker_and_crlf_change_nothing() {
        let patch = "@@ -1,1 +1,2 @@\r\n-a\r\n\\ No newline at end of file\r\n+a\r\n+b\r\n";
        assert_eq!(
            changed_ranges(patch),
            [run(Side::Old, 1, 1), run(Side::New, 1, 2)]
        );
    }

    #[test]
    fn lines_outside_a_hunk_are_not_changes() {
        let patch =
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/y b/y\n";
        assert_eq!(
            changed_ranges(patch),
            [run(Side::Old, 1, 1), run(Side::New, 1, 1)]
        );
        assert!(changed_ranges("no hunk\n+x\n-y\n").is_empty());
        assert!(changed_ranges("@@ broken @@\n+x\n").is_empty());
    }

    #[test]
    fn unchanged_runs_pair_both_numbers_across_hunks() {
        let patch = "@@ -1,4 +1,5 @@\n a\n-b\n+B\n+C\n c\n d\n@@ -20,2 +21,2 @@\n x\r\n-y\n+Y\n";
        let runs = context_runs(patch);
        assert_eq!(
            runs,
            [
                ContextRun {
                    old: 1,
                    new: 1,
                    len: 1
                },
                ContextRun {
                    old: 3,
                    new: 4,
                    len: 2
                },
                ContextRun {
                    old: 20,
                    new: 21,
                    len: 1
                },
            ]
        );
        assert_eq!(new_line_of(&runs, 1), Some(1));
        assert_eq!(new_line_of(&runs, 4), Some(5));
        assert_eq!(new_line_of(&runs, 20), Some(21));
        assert_eq!(new_line_of(&runs, 2), None, "removed");
        assert_eq!(new_line_of(&runs, 21), None, "removed");
        assert_eq!(new_line_of(&runs, 9), None, "not shown");
        assert_eq!(new_line_of(&[], 1), None);
        assert!(context_runs("no hunk\n a\n").is_empty());
    }

    /// Review 0c5ed7a M6: the densest admitted files. A hunk header is not
    /// a counted line, so one-line hunks give a run per counted line; the
    /// review's `-x`, `+y`, ` z` gives two per three. Every run is kept.
    #[test]
    fn the_densest_admitted_file_keeps_every_run() {
        let mut hunks = String::new();
        for n in 0..(MAX_FILE_LINES / 2) as u32 {
            let at = 2 * n + 1;
            hunks.push_str(&format!("@@ -{at} +{at} @@\n-x\n+y\n"));
        }
        let runs = changed_ranges(&hunks);
        assert_eq!(runs.len(), MAX_FILE_LINES, "one run per counted line");
        assert_eq!(runs[MAX_FILE_LINES - 1], run(Side::New, 49_999, 49_999));
        let mut triplets = String::from("@@ -1 +1 @@\n");
        for _ in 0..MAX_FILE_LINES / 3 {
            triplets.push_str("-x\n+y\n z\n");
        }
        assert_eq!(changed_ranges(&triplets).len(), 2 * (MAX_FILE_LINES / 3));
        let mut context = String::new();
        for n in 1..=MAX_FILE_LINES as u32 {
            context.push_str(&format!("@@ -{n} +{n} @@\n z\n"));
        }
        assert_eq!(context_runs(&context).len(), MAX_FILE_LINES);
    }

    /// A file at the admission bound, alternating changed and unchanged
    /// lines: every run is kept.
    #[test]
    fn a_file_at_the_bound_keeps_every_run() {
        let lines = MAX_FILE_LINES as u32;
        let mut patch = format!("@@ -1,{lines} +1,{lines} @@\n");
        for _ in 0..lines / 2 {
            patch.push_str("+x\n y\n");
        }
        let runs = changed_ranges(&patch);
        assert_eq!(runs.len(), MAX_FILE_LINES / 2);
        assert_eq!(runs[1], run(Side::New, 3, 3));
        // Past the bound the count stops, never grows with the text.
        let mut beyond = String::from("@@ -1 +1 @@\n");
        for _ in 0..MAX_CHANGED_RANGES + 10 {
            beyond.push_str("+x\n y\n");
        }
        assert_eq!(changed_ranges(&beyond).len(), MAX_CHANGED_RANGES);
        assert_eq!(context_runs(&patch).len(), MAX_FILE_LINES / 2);
        assert_eq!(context_runs(&beyond).len(), MAX_CONTEXT_RUNS);
    }
}
