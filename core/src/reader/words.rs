//! Changed words inside a changed line (hub 1203 A, Amp call 1201): the
//! ranges a front end marks on both the removed and the added line, from
//! the patch it already parsed. Computed once per admitted file and
//! revision, off the main thread, inside the colouring bound; nothing here
//! runs while the reader scrolls or steps through Find.
//!
//! Bounded on purpose and kept apart so it can go the day the renderer
//! offers its own ranges to the application: removed lines pair with the
//! added lines that follow them, in order; a pair whose lines share too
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

/// The changed words of one file's patch text.
pub fn changed_words(patch: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    let mut removed: Vec<(u32, &str)> = Vec::new();
    let mut added: Vec<(u32, &str)> = Vec::new();
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("@@") {
            pair_block(&mut removed, &mut added, &mut spans);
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
                // A removal after additions starts a new block.
                if !added.is_empty() {
                    pair_block(&mut removed, &mut added, &mut spans);
                }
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
                pair_block(&mut removed, &mut added, &mut spans);
                old += 1;
                new += 1;
            }
            // Anything else ends the hunk (the next file's header).
            Some(_) => {
                pair_block(&mut removed, &mut added, &mut spans);
                in_hunk = false;
            }
        }
        if spans.len() >= MAX_WORD_SPANS {
            break;
        }
    }
    pair_block(&mut removed, &mut added, &mut spans);
    spans.truncate(MAX_WORD_SPANS);
    spans
}

/// `-a,b +c,d @@`: where the hunk starts on each side.
fn hunk_starts(header: &str) -> Option<(u32, u32)> {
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
) {
    for (&(old_line, old_text), &(new_line, new_text)) in removed.iter().zip(added.iter()) {
        if let Some((old_ranges, new_ranges)) = line_words(old_text, new_text) {
            spans.extend(old_ranges.into_iter().map(|range| Span {
                side: Side::Old,
                line: old_line,
                range,
            }));
            spans.extend(new_ranges.into_iter().map(|range| Span {
                side: Side::New,
                line: new_line,
                range,
            }));
        }
    }
    removed.clear();
    added.clear();
}

/// The changed ranges of a removed and an added line, or `None` when the
/// pair stays row-only (too long, too many tokens, too different).
pub fn line_words(old: &str, new: &str) -> Option<(Ranges, Ranges)> {
    if old.len() > MAX_WORD_LINE_BYTES || new.len() > MAX_WORD_LINE_BYTES || old == new {
        return None;
    }
    let a = tokens(old);
    let b = tokens(new);
    if a.len() > MAX_WORD_TOKENS || b.len() > MAX_WORD_TOKENS {
        return None;
    }
    let (kept_a, kept_b) = common(old, &a, new, &b);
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
    Some((runs(old, &a, &kept_a), runs(new, &b, &kept_b)))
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
fn common(
    a_text: &str,
    a: &[Range<usize>],
    b_text: &str,
    b: &[Range<usize>],
) -> (Vec<bool>, Vec<bool>) {
    let (n, m) = (a.len(), b.len());
    let same = |i: usize, j: usize| a_text[a[i].clone()] == b_text[b[j].clone()];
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
