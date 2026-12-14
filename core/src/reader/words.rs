//! Changed words inside a changed line (hub 1203 A, Amp call 1201): the
//! ranges a front end marks on both the removed and the added line, from
//! the patch it already parsed. Computed once per admitted file and
//! revision, off the main thread, inside the colouring bound; nothing here
//! runs while the reader scrolls or steps through Find.
//!
//! Bounded on purpose and kept apart so it can go the day the renderer
//! offers its own ranges to the application: lines pair in order within a
//! changed run, allowing gaps in small runs. Lines that share too
//! little, a line over [`MAX_WORD_LINE_BYTES`] or over [`MAX_WORD_TOKENS`],
//! and an unpaired line stay row-only. No whole-file alignment.

use std::ops::Range;

use super::place::Side;

/// A line longer than this stays row-only (the kit's own inline limit).
pub const MAX_WORD_LINE_BYTES: usize = 1_000;
/// Tokens per line compared at most: a pair costs at most this squared.
pub const MAX_WORD_TOKENS: usize = 256;
/// Ranges kept per file at most; past it the rest stays row-only.
pub const MAX_WORD_SPANS: usize = 4_000;
/// Ranges one reader keeps in all (S3); a file that would pass it stays
/// row-only.
pub const MAX_WORD_SPANS_TOTAL: usize = 40_000;
/// Ranges handed to the renderer for one frame: the files from the top of
/// the view down, the current file first (S3).
pub const MAX_WORD_SPANS_DRAWN: usize = 6_000;
/// Files from the top of the view whose words are drawn.
pub const MAX_WORD_FILES_DRAWN: usize = 12;

/// Whether a file's `more` ranges still fit beside the `kept` ones.
pub fn fits_total(kept: usize, more: usize) -> bool {
    kept + more <= MAX_WORD_SPANS_TOTAL
}

/// The files whose words one frame draws: from `top` (the file at the top
/// of the view) down, at most [`MAX_WORD_FILES_DRAWN`] of them, until
/// [`MAX_WORD_SPANS_DRAWN`] would be passed. The top file is always drawn
/// (one file holds at most [`MAX_WORD_SPANS`]). `counts[i]`: file i's ranges.
pub fn drawn_files(top: Option<usize>, counts: &[usize]) -> std::ops::Range<usize> {
    let start = top.unwrap_or(0).min(counts.len());
    let mut total = 0;
    let mut end = start;
    for &count in counts[start..].iter().take(MAX_WORD_FILES_DRAWN) {
        if end > start && total + count > MAX_WORD_SPANS_DRAWN {
            break;
        }
        total += count;
        end += 1;
    }
    start..end
}

/// Token pairs one file's word pass may compare (S4): past it, the rest of
/// the file stays row-only. A shared start and end of a pair cost nothing.
pub const MAX_WORD_CELLS: usize = 2_000_000;
/// Bound even comparisons whose common ends leave no billable cells.
const MAX_CANDIDATES: usize = 64;
/// Below this share of unchanged text a pair is a rewrite: row-only (the
/// kit's own threshold).
pub const MIN_WORD_SIMILARITY: f64 = 0.25;

/// Byte ranges of one line.
pub type Ranges = Vec<Range<usize>>;

/// One changed stretch of one line, as a byte range of that line's text
/// (without the patch's `+`/`-`), before any tab expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub side: Side,
    /// The line's number on its side, from 1.
    pub line: u32,
    pub range: Range<usize>,
}

/// The changed words of one file's patch text, within the default budget.
pub fn changed_words(patch: &str) -> Vec<Span> {
    changed_words_within(patch, MAX_WORD_CELLS, &|| false)
}

/// The same, comparing at most `cells` token pairs in all, after which the
/// rest of the file stays row-only; nothing once `cancelled`.
pub fn changed_words_within(patch: &str, cells: usize, cancelled: &dyn Fn() -> bool) -> Vec<Span> {
    let mut work = Work {
        cells: Some(cells),
        cancelled,
        stopped: false,
    };
    let spans = pass(patch, &mut work);
    if work.stopped {
        Vec::new()
    } else {
        spans
    }
}

/// What a file's word pass may still spend.
struct Work<'c> {
    /// Token pairs left. `Some(0)` completed the last comparison exactly;
    /// `None` means a comparison would have overspent and was skipped.
    cells: Option<usize>,
    cancelled: &'c dyn Fn() -> bool,
    stopped: bool,
}

impl Work<'_> {
    fn cancelled(&mut self) -> bool {
        self.stopped |= (self.cancelled)();
        self.stopped
    }
}

fn pass(patch: &str, work: &mut Work) -> Vec<Span> {
    let mut spans = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    let mut removed: Vec<(u32, &str)> = Vec::new();
    let mut added: Vec<(u32, &str)> = Vec::new();
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("@@") {
            pair_block(&mut removed, &mut added, &mut spans, work);
            match hunk_starts(rest) {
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
                // Split collects the entire changed run, even if + and - alternate.
                removed.push((old, &line[1..]));
                old += 1;
            }
            Some(b'+') => {
                added.push((new, &line[1..]));
                new += 1;
            }
            // "\ No newline at end of file" belongs to the line before.
            Some(b'\\') => {}
            Some(b' ') | None => {
                pair_block(&mut removed, &mut added, &mut spans, work);
                old += 1;
                new += 1;
            }
            // Anything else ends the hunk (the next file's header).
            Some(_) => {
                pair_block(&mut removed, &mut added, &mut spans, work);
                in_hunk = false;
            }
        }
        if spans.len() >= MAX_WORD_SPANS || work.stopped {
            break;
        }
    }
    pair_block(&mut removed, &mut added, &mut spans, work);
    spans.truncate(MAX_WORD_SPANS);
    spans
}

/// `-a,b +c,d @@`: where the hunk starts on each side.
pub(crate) fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.split_whitespace();
    let start = |part: Option<&str>, sign: char| -> Option<u32> {
        part?.strip_prefix(sign)?.split(',').next()?.parse().ok()
    };
    Some((start(parts.next(), '-')?, start(parts.next(), '+')?))
}

fn pair_block<'a>(
    removed: &mut Vec<(u32, &'a str)>,
    added: &mut Vec<(u32, &'a str)>,
    spans: &mut Vec<Span>,
    work: &mut Work,
) {
    if !work.stopped && !removed.is_empty() && !added.is_empty() {
        mark_block(removed, added, spans, work);
    }
    removed.clear();
    added.clear();
}

struct Pair {
    shared: usize,
    old: Ranges,
    new: Ranges,
}

impl Pair {
    fn mark(&self, old: u32, new: u32, spans: &mut Vec<Span>) {
        for (side, line, ranges) in [(Side::Old, old, &self.old), (Side::New, new, &self.new)] {
            spans.extend(
                ranges
                    .iter()
                    .cloned()
                    .map(|range| Span { side, line, range }),
            );
        }
    }
}

/// Compare by position first in equal runs. A nearby insertion or deletion
/// can shift every edit, so in small runs also check for a better pairing.
fn mark_block(
    removed: &[(u32, &str)],
    added: &[(u32, &str)],
    spans: &mut Vec<Span>,
    work: &mut Work,
) {
    let equal = removed.len() == added.len();
    if !equal && work.cancelled() {
        return;
    }
    let search = (2..=MAX_CANDIDATES).contains(&removed.len().saturating_mul(added.len()));
    let mut candidates = Vec::new();
    let mut positional = Vec::new();
    let mut identical = false;
    // Spend the budget on the original pairs first. Keep those marks on
    // ties, or if the budget runs out before any better match is found.
    let start = spans.len();
    if equal {
        for (&(old_line, old), &(new_line, new)) in removed.iter().zip(added) {
            if work.cancelled() || spans.len() >= MAX_WORD_SPANS {
                return;
            }
            let pair = line_words_within(old, new, &mut work.cells);
            if let Some(pair) = &pair {
                pair.mark(old_line, new_line, spans);
            }
            if !search {
                continue;
            }
            if let Some(pair) = pair {
                positional.push(pair.shared);
                candidates.push((old_line, new_line, pair));
            } else if old == new {
                identical = true;
                positional.push(usize::MAX);
            } else {
                positional.push(0);
            }
        }
    }
    if !search {
        return;
    }
    let mut contested = false;
    for (i, &(old_line, old)) in removed.iter().enumerate() {
        for (j, &(new_line, new)) in added.iter().enumerate() {
            if equal && i == j {
                continue;
            }
            if work.cancelled() || work.cells.unwrap_or(0) == 0 {
                return;
            }
            let shared = if old == new {
                if !equal {
                    return;
                }
                identical = true;
                if old.len() > MAX_WORD_LINE_BYTES || tokens(old).len() > MAX_WORD_TOKENS {
                    continue;
                }
                2 * old
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .map(char::len_utf8)
                    .sum::<usize>()
            } else if let Some(pair) = line_words_within(old, new, &mut work.cells) {
                let shared = pair.shared;
                candidates.push((old_line, new_line, pair));
                shared
            } else if work.cells.is_none() {
                return;
            } else {
                continue;
            };
            if equal && (shared > positional[i] || shared > positional[j]) {
                contested = true;
                spans.truncate(start);
            }
        }
    }
    if equal {
        // A repeated unchanged line may be the anchor of the shift. Do
        // not guess which neighbour belongs to it, even in an equal run.
        if !contested || identical {
            return;
        }
        candidates.sort_unstable_by_key(|&(old, _, _)| old);
    }
    mark_shifted(&candidates, removed[0].0, added[0].0, spans);
}

/// Only mark mutual, unique best matches in order. Score by unchanged bytes,
/// so versions of the same assignment tie even when their values differ in length.
fn mark_shifted(
    candidates: &[(u32, u32, Pair)],
    first_old: u32,
    first_new: u32,
    spans: &mut Vec<Span>,
) {
    let matches: Vec<_> = candidates
        .iter()
        .filter(|(old, new, pair)| {
            !candidates.iter().any(|(o, n, other)| {
                let competes = (old == o && new != n) || (new == n && old != o);
                competes && other.shared >= pair.shared
            })
        })
        .collect();
    if matches.windows(2).any(|w| w[0].1 >= w[1].1) {
        return;
    }
    // Split still pairs rows by position. Opposite marks from different
    // edits would suggest a replacement that never happened.
    for &(old, _, pair) in &matches {
        if !pair.old.is_empty()
            && matches.iter().any(|(other, new, candidate)| {
                old != other && old - first_old == new - first_new && !candidate.new.is_empty()
            })
        {
            return;
        }
    }
    for (old, new, pair) in matches {
        pair.mark(*old, *new, spans);
    }
}

/// The changed ranges of a removed and an added line, or `None` when the
/// pair stays row-only (too long, too many tokens, too different).
pub fn line_words(old: &str, new: &str) -> Option<(Ranges, Ranges)> {
    let mut unbounded = Some(usize::MAX);
    line_words_within(old, new, &mut unbounded).map(|pair| (pair.old, pair.new))
}

/// The same, charging the pairs it compares to `cells`; a pair that would
/// overspend stays row-only and spends the rest, so the file's later pairs
/// do too (S4).
fn line_words_within(old: &str, new: &str, cells: &mut Option<usize>) -> Option<Pair> {
    let remaining = (*cells)?;
    if remaining == 0
        || old.len() > MAX_WORD_LINE_BYTES
        || new.len() > MAX_WORD_LINE_BYTES
        || old == new
    {
        return None;
    }
    let a = tokens(old);
    let b = tokens(new);
    if a.len() > MAX_WORD_TOKENS || b.len() > MAX_WORD_TOKENS {
        return None;
    }
    // Tokens as small ids, so the comparison never touches text.
    let mut ids: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    let mut a_ids = Vec::with_capacity(a.len());
    for token in &a {
        let next = ids.len() as u32;
        a_ids.push(*ids.entry(&old[token.clone()]).or_insert(next));
    }
    let mut b_ids = Vec::with_capacity(b.len());
    for token in &b {
        let next = ids.len() as u32;
        b_ids.push(*ids.entry(&new[token.clone()]).or_insert(next));
    }
    // A shared start and end are kept without comparing.
    let start = a_ids.iter().zip(&b_ids).take_while(|(x, y)| x == y).count();
    let end = a_ids[start..]
        .iter()
        .rev()
        .zip(b_ids[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a_mid, b_mid) = (
        &a_ids[start..a_ids.len() - end],
        &b_ids[start..b_ids.len() - end],
    );
    let cost = a_mid.len() * b_mid.len();
    *cells = remaining.checked_sub(cost);
    (*cells)?;
    let (mid_a, mid_b) = common(a_mid, b_mid);
    let kept = |len: usize, mid: Vec<bool>| -> Vec<bool> {
        let mut all = vec![true; start];
        all.extend(mid);
        all.resize(len, true);
        all
    };
    let (kept_a, kept_b) = (kept(a.len(), mid_a), kept(b.len(), mid_b));
    let solid = |text: &str, toks: &[Range<usize>], kept: &[bool], want: bool| -> usize {
        toks.iter()
            .zip(kept)
            .filter(|(t, k)| **k == want && !is_space(&text[(*t).clone()]))
            .map(|(t, _)| t.len())
            .sum()
    };
    let shared = solid(old, &a, &kept_a, true) + solid(new, &b, &kept_b, true);
    let total = shared + solid(old, &a, &kept_a, false) + solid(new, &b, &kept_b, false);
    if total == 0 || (shared as f64) / (total as f64) < MIN_WORD_SIMILARITY {
        return None;
    }
    Some(Pair {
        shared,
        old: runs(old, &a, &kept_a),
        new: runs(new, &b, &kept_b),
    })
}

fn is_space(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Whitespace runs, words, numbers (a version such as `0.28.5` is one),
/// and single other characters, as byte ranges.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let mut end = start + ch.len_utf8();
        if ch.is_whitespace() {
            while let Some(&(at, next)) = chars.peek() {
                if !next.is_whitespace() {
                    break;
                }
                end = at + next.len_utf8();
                chars.next();
            }
        } else if is_word(ch) {
            let number = ch.is_ascii_digit();
            while let Some(&(at, next)) = chars.peek() {
                let dot_in_number =
                    number && next == '.' && text[at + 1..].chars().next().is_some_and(is_word);
                if !(is_word(next) || dot_in_number) {
                    break;
                }
                end = at + next.len_utf8();
                chars.next();
            }
        }
        out.push(start..end);
    }
    out
}

/// Which tokens of each line the longest common subsequence keeps.
fn common(a: &[u32], b: &[u32]) -> (Vec<bool>, Vec<bool>) {
    let (n, m) = (a.len(), b.len());
    let same = |i: usize, j: usize| a[i] == b[j];
    // lengths[i][j]: the LCS of a[i..] and b[j..], row-major.
    let mut lengths = vec![0u16; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lengths[at(i, j)] = if same(i, j) {
                lengths[at(i + 1, j + 1)] + 1
            } else {
                lengths[at(i + 1, j)].max(lengths[at(i, j + 1)])
            };
        }
    }
    let (mut kept_a, mut kept_b) = (vec![false; n], vec![false; m]);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if same(i, j) {
            kept_a[i] = true;
            kept_b[j] = true;
            i += 1;
            j += 1;
        } else if lengths[at(i + 1, j)] >= lengths[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (kept_a, kept_b)
}

/// Changed tokens joined into ranges: whitespace between two changed
/// tokens joins them; a kept word ends a run, and a run never starts or
/// ends on whitespace.
fn runs(text: &str, toks: &[Range<usize>], kept: &[bool]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut open: Option<Range<usize>> = None;
    for (tok, &keep) in toks.iter().zip(kept) {
        if is_space(&text[tok.clone()]) {
            continue;
        }
        match (&mut open, keep) {
            (Some(run), false) => run.end = tok.end,
            (None, false) => open = Some(tok.clone()),
            (_, true) => out.extend(open.take()),
        }
    }
    out.extend(open);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S3: a frame draws the words of the files from the top of the view
    /// down, the top one always, then as many as fit under the cap.
    #[test]
    fn a_frame_draws_the_words_from_the_top_of_the_view_down_under_a_cap() {
        assert_eq!(drawn_files(None, &[10, 20, 30]), 0..3);
        assert_eq!(drawn_files(Some(1), &[10, 20, 30]), 1..3);
        assert_eq!(
            drawn_files(Some(0), &[MAX_WORD_SPANS, MAX_WORD_SPANS, 5]),
            0..1
        );
        assert_eq!(drawn_files(Some(5), &[1, 2]), 2..2);
        let many = vec![1; MAX_WORD_FILES_DRAWN + 5];
        assert_eq!(drawn_files(Some(0), &many), 0..MAX_WORD_FILES_DRAWN);
        assert!(fits_total(MAX_WORD_SPANS_TOTAL - 4, 4));
        assert!(!fits_total(MAX_WORD_SPANS_TOTAL - 4, 5));
        const { assert!(MAX_WORD_SPANS <= MAX_WORD_SPANS_DRAWN) };
    }

    fn pairs_patch(lines: &[(&str, &str)]) -> String {
        let mut out = format!("@@ -1,{0} +1,{0} @@\n", lines.len());
        for (old, new) in lines {
            out.push_str(&format!("-{old}\n+{new}\n"));
        }
        out
    }

    /// S4: a file's word pass compares at most so many token pairs; the
    /// pairs after that stay row-only, the ones before keep their words.
    #[test]
    fn past_its_budget_the_rest_of_a_file_stays_row_only() {
        let patch = pairs_patch(&[("x a y", "x b y"), ("x c y", "x d y"), ("x e y", "x f y")]);
        assert_eq!(
            changed_words_within(&patch, MAX_WORD_CELLS, &|| false).len(),
            6
        );
        // Each pair, its shared ends trimmed, costs one cell.
        let spans = changed_words_within(&patch, 1, &|| false);
        assert_eq!(spans.iter().map(|s| s.line).collect::<Vec<_>>(), [1, 1]);
    }

    /// A long line changed in one word costs one cell, not its length squared.
    #[test]
    fn a_shared_start_and_end_cost_nothing() {
        let old = format!("{}a {}", "x ".repeat(50), "y ".repeat(50));
        let new = format!("{}b {}", "x ".repeat(50), "y ".repeat(50));
        let patch = pairs_patch(&[(&old, &new)]);
        assert_eq!(changed_words_within(&patch, 1, &|| false).len(), 2);
    }

    #[test]
    fn a_cancelled_pass_stops() {
        let patch = pairs_patch(&[("x a y", "x b y")]);
        assert!(changed_words_within(&patch, MAX_WORD_CELLS, &|| true).is_empty());
    }

    fn words(old: &str, new: &str) -> (Vec<&'static str>, Vec<&'static str>) {
        let (a, b) = line_words(old, new).expect("a pair with words marked");
        let leak = |s: &str| -> &'static str { Box::leak(s.to_owned().into_boxed_str()) };
        (
            a.into_iter().map(|r| leak(&old[r])).collect(),
            b.into_iter().map(|r| leak(&new[r])).collect(),
        )
    }

    /// The salsa bump from the acceptance case: the versions carry the cue,
    /// the text beside them does not.
    #[test]
    fn a_version_bump_marks_the_versions_and_nothing_beside_them() {
        assert_eq!(
            words("version = \"0.28.5\"", "version = \"0.28.6\""),
            (vec!["0.28.5"], vec!["0.28.6"])
        );
        let patch = "diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -10,3 +10,3 @@\n name = \"salsa\"\n-version = \"0.28.5\"\n+version = \"0.28.6\"\n source = \"registry\"\n";
        assert_eq!(
            changed_words(patch),
            [
                Span {
                    side: Side::Old,
                    line: 11,
                    range: 11..17
                },
                Span {
                    side: Side::New,
                    line: 11,
                    range: 11..17
                },
            ]
        );
    }

    #[test]
    fn an_unpaired_line_stays_row_only() {
        let patch = "@@ -1,2 +1,3 @@\n keep\n-let a = 1;\n+let a = 2;\n+let b = 3;\n";
        let spans = changed_words(patch);
        assert!(spans.iter().all(|s| s.line == 2), "{spans:?}");
        assert_eq!(spans.len(), 2);
    }

    #[test]
    fn an_insertion_before_an_edit_does_not_steal_its_word_marks() {
        let patch =
            "@@ -1 +1,2 @@\n-let timeout_ms = 1500;\n+let retries = 3;\n+let timeout_ms = 2000;\n";
        assert_eq!(
            changed_words(patch),
            [
                Span {
                    side: Side::Old,
                    line: 1,
                    range: 17..21
                },
                Span {
                    side: Side::New,
                    line: 2,
                    range: 17..21
                },
            ]
        );
    }

    #[test]
    fn a_deletion_before_an_edit_keeps_each_sides_line_numbers_and_bytes() {
        let patch = "@@ -9,2 +20 @@\n-discard\n-\tlet č = \"ü1\";\n+\tlet č = \"ü2\";\n";
        assert_eq!(
            changed_words(patch),
            [
                Span {
                    side: Side::Old,
                    line: 10,
                    range: 11..14
                },
                Span {
                    side: Side::New,
                    line: 20,
                    range: 11..14
                },
            ]
        );
    }

    #[test]
    fn an_insertion_and_a_deletion_can_shift_one_edit() {
        let old = "let timeout_ms = 1500;";
        let new = "let timeout_ms = 2000;";
        for (patch, left, right) in [
            (
                pairs_patch(&[(old, "let retries = 3;"), ("let backoff_ms = 100;", new)]),
                1,
                2,
            ),
            (
                pairs_patch(&[("let retries = 3;", old), (new, "let backoff_ms = 100;")]),
                2,
                1,
            ),
        ] {
            assert_eq!(
                changed_words(&patch),
                [
                    Span {
                        side: Side::Old,
                        line: left,
                        range: 17..21
                    },
                    Span {
                        side: Side::New,
                        line: right,
                        range: 17..21
                    },
                ],
                "{patch}"
            );
        }
    }

    #[test]
    fn equal_runs_keep_their_positions_without_a_better_match() {
        for lines in [
            [
                ("foo(1)", "foo(10)"),
                ("foo(2)", "foo(20)"),
                ("foo(3)", "foo(30)"),
            ],
            [
                ("abc(1)", "abc(10)"),
                ("def(2)", "def(20)"),
                ("ghi(3)", "ghi(30)"),
            ],
        ] {
            let expected: Vec<_> = (1..=3)
                .flat_map(|line| {
                    [
                        Span {
                            side: Side::Old,
                            line,
                            range: 4..5,
                        },
                        Span {
                            side: Side::New,
                            line,
                            range: 4..6,
                        },
                    ]
                })
                .collect();
            assert_eq!(changed_words(&pairs_patch(&lines)), expected);
        }
        let equal = "@@ -1,2 +1,2 @@\n-limit 1\n-limit 2\n+limit 3\n+limit 4\n";
        assert_eq!(changed_words(equal).len(), 4);
    }

    #[test]
    fn equal_runs_obey_the_candidate_and_cell_limits() {
        let mut lines = vec![("x a y", "extra"), ("gone", "x b y")];
        let patch = pairs_patch(&lines);
        // Five cells per positional pair, then one for each alternative.
        assert!(changed_words_within(&patch, 11, &|| false).is_empty());
        assert_eq!(changed_words_within(&patch, 12, &|| false).len(), 2);
        lines.resize(8, ("left", "right"));
        assert_eq!(changed_words(&pairs_patch(&lines)).len(), 2);
        lines.push(("left", "right"));
        assert!(changed_words(&pairs_patch(&lines)).is_empty());
    }

    #[test]
    fn two_edits_shifted_by_one_line_stay_row_only() {
        for patch in [
            "@@ -1,2 +1,3 @@\n-timeout 1\n-backoff 2\n+extra\n+timeout 3\n+backoff 4\n",
            "@@ -1,3 +1,2 @@\n-extra\n-timeout 1\n-backoff 2\n+timeout 3\n+backoff 4\n",
            "@@ -1,2 +1,3 @@\n-timeout 1\n+extra\n+timeout 3\n-backoff 2\n+backoff 4\n",
            "@@ -1,3 +1,3 @@\n-timeout 1\n-backoff 2\n-removed\n+extra\n+timeout 3\n+backoff 4\n",
        ] {
            assert!(changed_words(patch).is_empty(), "{patch}");
        }
    }

    #[test]
    fn ambiguous_or_crossed_edits_stay_row_only() {
        for patch in [
            "@@ -1 +1,2 @@\n-limit = 1\n+limit = 2\n+limit = 30\n",
            "@@ -1,2 +1 @@\n-limit = 1\n-limit = 1\n+limit = 2\n",
            "@@ -1 +1,2 @@\n-limit = 1\n+limit = 2\n+limit = 1\n",
            "@@ -1,2 +1,3 @@\n-limit = 1\n-delay = 2\n+delay = 3\n+other\n+limit = 4\n",
            "@@ -1,2 +1,2 @@\n-limit = 1\n-delay = 2\n+delay = 3\n+limit = 4\n",
            "@@ -1,2 +1,2 @@\n-limit = 1\n-delay = 2\n+delay = 2\n+limit = 4\n",
        ] {
            assert!(changed_words(patch).is_empty(), "{patch}");
        }
    }

    #[test]
    fn shifted_edits_need_a_complete_search_within_the_budget() {
        let patch = "@@ -1 +1,2 @@\n-limit = 1\n+limit = 2\n+extra\n";
        // One cell for the edit and five for the other candidate.
        assert!(changed_words_within(patch, 5, &|| false).is_empty());
        assert_eq!(changed_words_within(patch, 6, &|| false).len(), 2);
        assert!(changed_words_within(patch, 6, &|| true).is_empty());
        let large = format!(
            "@@ -1 +1,65 @@\n-limit = 1\n+limit = 2\n{}",
            "+extra\n".repeat(64)
        );
        assert!(changed_words(&large).is_empty());
    }

    #[test]
    fn a_dissimilar_pair_stays_row_only() {
        assert_eq!(
            line_words(
                "fn render(&self) -> Html {",
                "    // nothing alike here at all"
            ),
            None
        );
    }

    /// Ranges are bytes of the line before tab expansion: a tab is one byte,
    /// a two-byte letter two, and nothing drifts.
    #[test]
    fn tabs_and_non_ascii_text_do_not_move_the_ranges() {
        let (old, new) = ("\tlet č = \"ü1\";", "\tlet č = \"ü2\";");
        let (a, b) = line_words(old, new).unwrap();
        assert_eq!((&old[a[0].clone()], &new[b[0].clone()]), ("ü1", "ü2"));
        assert_eq!(b[0], 11..14);
    }

    #[test]
    fn a_line_or_a_file_over_its_limit_stays_row_only() {
        let long = "x".repeat(MAX_WORD_LINE_BYTES + 1);
        assert_eq!(line_words(&long, &format!("{long}y")), None);
        let many = "a ".repeat(MAX_WORD_TOKENS);
        assert_eq!(line_words(&many, &format!("{many}b")), None);
        let mut patch = String::from("@@ -1,9000 +1,9000 @@\n");
        for n in 0..MAX_WORD_SPANS {
            patch.push_str(&format!("-let a{n} = 1;\n+let a{n} = 2;\n"));
        }
        assert_eq!(changed_words(&patch).len(), MAX_WORD_SPANS);
    }

    #[test]
    fn words_changed_together_make_one_range() {
        assert_eq!(
            words("call(old one, x)", "call(new two, x)"),
            (vec!["old one"], vec!["new two"])
        );
        // An inserted word marks only the new line.
        let (a, b) = line_words("let x = f(a);", "let x = f(a, b);").unwrap();
        assert!(a.is_empty());
        assert_eq!(b.len(), 1);
    }
}
