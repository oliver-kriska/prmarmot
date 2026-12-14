//! One file's patch as rows (hub 1517 (c)): hunk headers and context,
//! removed and added lines with their numbers, for a front end that draws
//! the diff itself (the iPad). The desktop's kit parses the same text with
//! its own parser; this one follows the rules the desktop asks it for:
//!
//! - a hunk ends at its declared counts; a hunk cut short by GitHub
//!   (`truncated_hunks`) ends at the first line that is not a source line;
//! - an empty line inside a hunk is an unchanged line whose space was
//!   stripped;
//! - `\ No newline at end of file` marks the line before it;
//! - a hunk that overlaps or precedes the one before it, a hunk that runs
//!   past its counts, a source line outside any hunk, or source after an
//!   unterminated last line makes the file unreadable, which the reader
//!   shows as [`super::files::FileState::Unsupported`].
//!
//! Rows hold byte offsets into the text, not copies: about 20 bytes a
//! line, so the reader's 100,000-line ceiling is about 2 MB of rows.

use std::ops::Range;

/// What one row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// The `@@ -a,b +c,d @@ …` line opening a hunk.
    Hunk,
    Context,
    Removed,
    Added,
}

/// One row, in patch order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    /// The line's number on the old side, from 1; 0 for none (an added
    /// line, a hunk header).
    pub old: u32,
    /// On the new side; 0 for none.
    pub new: u32,
    start: u32,
    end: u32,
    /// Followed by `\ No newline at end of file`.
    pub no_newline: bool,
}

impl Line {
    /// The byte range of the row's text in the patch, without the `+`,
    /// `-` or space; a hunk header's whole line.
    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    /// The row's text in `patch`, the text it was parsed from.
    pub fn text<'a>(&self, patch: &'a str) -> &'a str {
        patch.get(self.range()).unwrap_or("")
    }
}

/// Why a patch could not be read as rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed {
    /// The 1-based line of the patch where it went wrong.
    pub line: usize,
    pub reason: &'static str,
}

fn malformed(line: usize, reason: &'static str) -> Malformed {
    Malformed {
        line: line + 1,
        reason,
    }
}

/// `@@ -a[,b] +c[,d] @@`: starts and counts (a missing count is 1).
fn hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let side = |text: &str| -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let (old_start, old_count) = side(old)?;
    let (new_start, new_count) = side(new)?;
    Some((old_start, old_count, new_start, new_count))
}

/// The lines of `patch` with each one's byte offset, as `str::lines`
/// splits them (a trailing `\r` is not part of the line).
fn split(patch: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut offset = 0;
    for raw in patch.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push((offset, line));
        offset += raw.len();
    }
    out
}

fn is_source(line: &str) -> bool {
    line.starts_with('+') || line.starts_with('-') || line.starts_with(' ')
}

const NO_NEWLINE: &str = "\\ No newline at end of file";

/// The rows of one file's patch text (from its `diff --git` line). A file
/// without hunks (binary, a rename, a mode change) has none.
pub fn parse(patch: &str) -> Result<Vec<Line>, Malformed> {
    if patch.len() > u32::MAX as usize {
        return Err(malformed(0, "patch too large for row offsets"));
    }
    let lines = split(patch);
    let mut rows: Vec<Line> = Vec::new();
    // The headers end at the `+++` line, or the first hunk.
    let mut headers_done = false;
    let (mut last_old, mut last_new) = (0u32, 0u32);
    let mut last_start: Option<(u32, u32)> = None;
    let (mut old_ended, mut new_ended) = (false, false);
    let mut ix = 0;
    while ix < lines.len() {
        let (offset, line) = lines[ix];
        if line.starts_with("diff --git ") && ix > 0 {
            break;
        }
        if !line.starts_with("@@ ") {
            if headers_done && is_source(line) {
                return Err(malformed(ix, "source line outside a hunk"));
            }
            if line.starts_with("+++ ") {
                headers_done = true;
            }
            ix += 1;
            continue;
        }
        headers_done = true;
        let (old_start, old_count, new_start, new_count) =
            hunk_header(line).ok_or_else(|| malformed(ix, "unreadable hunk header"))?;
        let first_old = old_start + u32::from(old_count == 0);
        let first_new = new_start + u32::from(new_count == 0);
        let unordered = last_start.is_some_and(|(old, new)| first_old < old || first_new < new);
        if unordered
            || (old_count > 0 && last_old >= old_start)
            || (new_count > 0 && last_new >= new_start)
        {
            return Err(malformed(ix, "overlapping or unordered hunks"));
        }
        last_start = Some((first_old, first_new));
        rows.push(Line {
            kind: LineKind::Hunk,
            old: 0,
            new: 0,
            start: offset as u32,
            end: (offset + line.len()) as u32,
            no_newline: false,
        });
        ix += 1;
        let (mut old_used, mut new_used) = (0u32, 0u32);
        let mut last: Option<usize> = None;
        while ix < lines.len() {
            let (offset, content) = lines[ix];
            if content == NO_NEWLINE {
                let index = last
                    .ok_or_else(|| malformed(ix, "newline marker has no preceding source line"))?;
                rows[index].no_newline = true;
                match rows[index].kind {
                    LineKind::Removed => old_ended = true,
                    LineKind::Added => new_ended = true,
                    _ => {
                        old_ended = true;
                        new_ended = true;
                    }
                }
                last = None;
                ix += 1;
                continue;
            }
            if old_used == old_count && new_used == new_count {
                break;
            }
            let tag = content.as_bytes().first().copied().unwrap_or(b' ');
            if !matches!(tag, b' ' | b'+' | b'-') {
                // Cut short by GitHub: the hunk ends here.
                break;
            }
            if (tag != b'+' && old_ended) || (tag != b'-' && new_ended) {
                return Err(malformed(
                    ix,
                    "source continues after an unterminated final line",
                ));
            }
            let start = (offset + content.len().min(1)) as u32;
            let end = (offset + content.len()) as u32;
            let (kind, old, new) = match tag {
                b' ' => {
                    if old_used >= old_count || new_used >= new_count {
                        return Err(malformed(ix, "hunk exceeds declared line counts"));
                    }
                    let row = (
                        LineKind::Context,
                        old_start + old_used,
                        new_start + new_used,
                    );
                    old_used += 1;
                    new_used += 1;
                    row
                }
                b'-' => {
                    if old_used >= old_count {
                        return Err(malformed(ix, "hunk exceeds original line count"));
                    }
                    let row = (LineKind::Removed, old_start + old_used, 0);
                    old_used += 1;
                    row
                }
                _ => {
                    if new_used >= new_count {
                        return Err(malformed(ix, "hunk exceeds modified line count"));
                    }
                    let row = (LineKind::Added, 0, new_start + new_used);
                    new_used += 1;
                    row
                }
            };
            if old != 0 {
                last_old = old;
            }
            if new != 0 {
                last_new = new;
            }
            last = Some(rows.len());
            rows.push(Line {
                kind,
                old,
                new,
                start,
                end,
                no_newline: false,
            });
            ix += 1;
        }
    }
    group_changes(&mut rows);
    Ok(rows)
}

/// Within each run of changed rows, the removed lines come before the added
/// ones, as the desktop kit shows a change (and as Git writes one). Line
/// numbers are untouched: each side counts its own rows.
fn group_changes(rows: &mut [Line]) {
    let changed = |row: &Line| matches!(row.kind, LineKind::Removed | LineKind::Added);
    let mut at = 0;
    while at < rows.len() {
        if !changed(&rows[at]) {
            at += 1;
            continue;
        }
        let end = rows[at..]
            .iter()
            .position(|row| !changed(row))
            .map_or(rows.len(), |n| at + n);
        rows[at..end].sort_by_key(|row| row.kind == LineKind::Added);
        at = end;
    }
}

/// Whether `rows` carry source line `line` on `side`, as the desktop kit's
/// `has_line` reads its files: an unchanged line is on both sides, a
/// removed one only on the old side, an added one only on the new.
pub fn has_line(rows: &[Line], side: super::place::Side, line: u32) -> bool {
    use super::place::Side;
    line != 0
        && rows.iter().any(|row| match (side, row.kind) {
            (Side::Old, LineKind::Context | LineKind::Removed) => row.old == line,
            (Side::New, LineKind::Context | LineKind::Added) => row.new == line,
            _ => false,
        })
}

/// The source lines of `rows`, as the desktop kit's `source_lines` gives
/// them: an unchanged line once, on the new side; a removed line on the
/// old side; an added one on the new side; in patch order. Each comes with
/// its row's index. Find searches these, and a saved place's evidence is
/// their runs.
pub fn source_lines(rows: &[Line]) -> impl Iterator<Item = (super::place::Side, u32, usize)> + '_ {
    use super::place::Side;
    rows.iter()
        .enumerate()
        .filter_map(|(ix, row)| match row.kind {
            LineKind::Context | LineKind::Added => Some((Side::New, row.new, ix)),
            LineKind::Removed => Some((Side::Old, row.old, ix)),
            LineKind::Hunk => None,
        })
}

/// Consecutive source lines on one side, as `(side, first, last)`, in the
/// order [`source_lines`] meets them: what resume takes as a file's
/// supplied lines.
pub fn runs(rows: &[Line]) -> Vec<(super::place::Side, u32, u32)> {
    use super::place::Side;
    let mut runs: Vec<(Side, u32, u32)> = Vec::new();
    let mut open: [Option<usize>; 2] = [None, None];
    for (side, line, _) in source_lines(rows) {
        let slot = match side {
            Side::Old => 0,
            Side::New => 1,
        };
        match open[slot] {
            Some(at) if runs[at].2.checked_add(1) == Some(line) => runs[at].2 = line,
            _ => {
                open[slot] = Some(runs.len());
                runs.push((side, line, line));
            }
        }
    }
    runs
}

/// One Split row: the old line on the left, the new one on the right, as
/// indices into the rows [`parse`] returned. A hunk header and an unchanged
/// line are the same row on both sides; removed and added lines are paired
/// in order within each changed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitRow {
    pub old: Option<u32>,
    pub new: Option<u32>,
}

/// The Split rows of `rows`.
pub fn split_rows(rows: &[Line]) -> Vec<SplitRow> {
    let mut out = Vec::with_capacity(rows.len());
    let (mut removed, mut added): (Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new());
    let flush = |out: &mut Vec<SplitRow>, removed: &mut Vec<u32>, added: &mut Vec<u32>| {
        for i in 0..removed.len().max(added.len()) {
            out.push(SplitRow {
                old: removed.get(i).copied(),
                new: added.get(i).copied(),
            });
        }
        removed.clear();
        added.clear();
    };
    for (index, row) in rows.iter().enumerate() {
        let index = index as u32;
        match row.kind {
            LineKind::Removed => removed.push(index),
            LineKind::Added => added.push(index),
            LineKind::Hunk | LineKind::Context => {
                flush(&mut out, &mut removed, &mut added);
                out.push(SplitRow {
                    old: Some(index),
                    new: Some(index),
                });
            }
        }
    }
    flush(&mut out, &mut removed, &mut added);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/turns.rs b/src/turns.rs\nindex 1111111..2222222 100644\n--- a/src/turns.rs\n+++ b/src/turns.rs\n@@ -1,4 +1,5 @@ fn turns()\n use std::fmt;\n-let a = 1;\n+let a = 2;\n+let b = 3;\n \n fn x() {}\n@@ -20,2 +21,2 @@\n-old\n+new\n context\n";

    fn shape(patch: &str) -> Vec<(LineKind, u32, u32, String)> {
        parse(patch)
            .unwrap()
            .iter()
            .map(|row| (row.kind, row.old, row.new, row.text(patch).to_owned()))
            .collect()
    }

    #[test]
    fn rows_carry_both_numbers_and_their_text() {
        use LineKind::*;
        assert_eq!(
            shape(PATCH),
            vec![
                (Hunk, 0, 0, "@@ -1,4 +1,5 @@ fn turns()".into()),
                (Context, 1, 1, "use std::fmt;".into()),
                (Removed, 2, 0, "let a = 1;".into()),
                (Added, 0, 2, "let a = 2;".into()),
                (Added, 0, 3, "let b = 3;".into()),
                (Context, 3, 4, "".into()),
                (Context, 4, 5, "fn x() {}".into()),
                (Hunk, 0, 0, "@@ -20,2 +21,2 @@".into()),
                (Removed, 20, 0, "old".into()),
                (Added, 0, 21, "new".into()),
                (Context, 21, 22, "context".into()),
            ]
        );
    }

    #[test]
    fn a_stripped_blank_context_line_crlf_and_no_newline_markers() {
        let patch = "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\r\n a\r\n\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n";
        let rows = parse(patch).unwrap();
        assert_eq!(rows[1].text(patch), "a", "the \\r is not part of the line");
        assert_eq!(
            (rows[2].kind, rows[2].old, rows[2].new),
            (LineKind::Context, 2, 2)
        );
        assert!(rows[3].no_newline && rows[4].no_newline);
        assert_eq!(rows[4].text(patch), "c");
    }

    #[test]
    fn a_truncated_hunk_ends_at_its_first_non_source_line() {
        let patch = "--- a/x\n+++ b/x\n@@ -1,10 +1,10 @@\n a\n-b\n+c\nsomething GitHub appended\n";
        assert_eq!(parse(patch).unwrap().len(), 4);
    }

    #[test]
    fn what_the_kit_refuses_is_refused() {
        let over = "--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n a\n b\n";
        assert_eq!(
            parse(over).unwrap_err().reason,
            "source line outside a hunk"
        );
        let overlap = "--- a/x\n+++ b/x\n@@ -5,1 +5,1 @@\n a\n@@ -5,1 +5,1 @@\n a\n";
        assert_eq!(
            parse(overlap).unwrap_err().reason,
            "overlapping or unordered hunks"
        );
        let unordered = "--- a/x\n+++ b/x\n@@ -9,1 +9,1 @@\n a\n@@ -2,1 +2,1 @@\n a\n";
        assert!(parse(unordered).is_err());
        let after = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n\\ No newline at end of file\n b\n";
        assert_eq!(
            parse(after).unwrap_err().reason,
            "source continues after an unterminated final line"
        );
        let orphan = "--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n\\ No newline at end of file\n";
        assert!(parse(orphan).is_err());
        assert!(parse("--- a/x\n+++ b/x\n@@ nonsense @@\n").is_err());
    }

    #[test]
    fn a_file_without_hunks_has_no_rows() {
        let binary = "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n";
        assert_eq!(parse(binary).unwrap(), Vec::new());
        let rename = "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n";
        assert_eq!(parse(rename).unwrap(), Vec::new());
    }

    #[test]
    fn opposite_word_marks_in_split_belong_to_the_same_edit() {
        use crate::reader::{place::Side, words::changed_words};

        for count in 1..=6 {
            for at in 0..=count {
                for extra in ['-', '+', '='] {
                    let mut old = Vec::new();
                    let mut new = Vec::new();
                    for i in 0..count {
                        old.push(format!("-setting_{i} = 1\n"));
                        new.push(format!("+setting_{i} = 2\n"));
                    }
                    if extra == '=' {
                        old.push("-removed\n".into());
                        new.insert(at, "+inserted\n".into());
                    } else {
                        let longer = if extra == '-' { &mut old } else { &mut new };
                        longer.insert(at, format!("{extra}unrelated\n"));
                    }
                    let patch = format!(
                        "--- a/x\n+++ b/x\n@@ -5,{} +7,{} @@\n{}{}",
                        old.len(),
                        new.len(),
                        old.concat(),
                        new.concat()
                    );
                    let rows = parse(&patch).unwrap();
                    let marks = changed_words(&patch);
                    let marked =
                        |side, line| marks.iter().any(|s| s.side == side && s.line == line);
                    for row in split_rows(&rows) {
                        let (Some(left), Some(right)) = (row.old, row.new) else {
                            continue;
                        };
                        let (a, b) = (&rows[left as usize], &rows[right as usize]);
                        if marked(Side::Old, a.old) && marked(Side::New, b.new) {
                            assert_eq!(
                                a.text(&patch).split_once(' ').unwrap().0,
                                b.text(&patch).split_once(' ').unwrap().0,
                                "{patch}"
                            );
                        }
                    }
                    if at == count {
                        assert_eq!(marks.len(), 2 * count, "{patch}");
                    }
                }
            }
        }
    }

    #[test]
    fn split_pairs_each_changed_run_in_order() {
        let rows = parse(PATCH).unwrap();
        let split = split_rows(&rows);
        let pair = |old: Option<u32>, new: Option<u32>| SplitRow { old, new };
        assert_eq!(
            split,
            vec![
                pair(Some(0), Some(0)),
                pair(Some(1), Some(1)),
                pair(Some(2), Some(3)),
                pair(None, Some(4)),
                pair(Some(5), Some(5)),
                pair(Some(6), Some(6)),
                pair(Some(7), Some(7)),
                pair(Some(8), Some(9)),
                pair(Some(10), Some(10)),
            ]
        );
    }
}
