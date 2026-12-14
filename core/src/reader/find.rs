//! Find in loaded changes (spec R17–R19): a literal, case-insensitive search
//! of individual source lines. The front end passes the lines the renderer
//! was given (an unchanged line once, deleted and added lines each once), so
//! chrome, threads and gaps can never match, and held files, which reach no
//! renderer, have no lines to search.

use std::ops::Range;

use super::admission::{MAX_FIND_HITS, MAX_FIND_QUERY_BYTES};

/// One match: the line's position in the order given, and the matched text
/// as a byte range of that line, before any tab expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub span: Range<usize>,
}

/// What a search found, at most [`MAX_FIND_HITS`] of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// More matches exist past the cap; the count shown is "first n".
    pub truncated: bool,
}

/// Why a query is not searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Nothing typed: no search, no status (spec §4: "Empty query does
    /// nothing").
    Empty,
    /// Longer than [`MAX_FIND_QUERY_BYTES`].
    TooLong,
}

/// Searches `lines` for `query`, case-insensitively and literally, keeping
/// at most `max_hits`. Matches in one line do not overlap.
pub fn find<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    query: &str,
    max_hits: usize,
) -> Result<Found, Refused> {
    if query.is_empty() {
        return Err(Refused::Empty);
    }
    if query.len() > MAX_FIND_QUERY_BYTES {
        return Err(Refused::TooLong);
    }
    let max_hits = max_hits.min(MAX_FIND_HITS);
    let needle = fold_all(query);
    let mut found = Found::default();
    for (line, text) in lines.into_iter().enumerate() {
        // Each line is folded once and searched with the standard library's
        // linear (two-way) search, so a keystroke costs work in proportion
        // to the text, never text times query (N16).
        let mut folded = Folded::of(text);
        let mut from = 0;
        while let Some(span) = folded.find(&needle, from) {
            if found.hits.len() == max_hits {
                found.truncated = true;
                return Ok(found);
            }
            from = span.end;
            found.hits.push(Hit { line, span });
        }
    }
    Ok(found)
}

/// Every character in lower case. Characters whose lower case is more than
/// one character (such as `İ`) become that whole sequence.
fn fold_all(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            folded.push(ch.to_ascii_lowercase());
        } else {
            folded.extend(ch.to_lowercase());
        }
    }
    folded
}

/// A line in lower case, with where each of its characters starts in both
/// the folded and the original text.
struct Folded<'a> {
    /// Non-ASCII source until the first candidate needs its byte offsets.
    unmapped: Option<&'a str>,
    folded: String,
    /// `(folded start, original start)` per character, then both ends.
    starts: Vec<(usize, usize)>,
}

impl<'a> Folded<'a> {
    fn of(text: &'a str) -> Self {
        let ascii = text.is_ascii();
        Folded {
            unmapped: (!ascii).then_some(text),
            folded: if ascii {
                text.to_ascii_lowercase()
            } else {
                fold_all(text)
            },
            starts: Vec::new(),
        }
    }

    fn map_offsets(&mut self, text: &str) {
        self.starts.reserve(text.len() + 1);
        let mut folded = 0;
        for (at, ch) in text.char_indices() {
            self.starts.push((folded, at));
            folded += if ch.is_ascii() {
                1
            } else {
                ch.to_lowercase().map(char::len_utf8).sum()
            };
        }
        self.starts.push((folded, text.len()));
    }

    /// The original byte offset where a folded offset starts a character.
    fn original(&self, folded_at: usize) -> Option<usize> {
        if self.starts.is_empty() {
            return Some(folded_at);
        }
        self.starts
            .binary_search_by_key(&folded_at, |&(f, _)| f)
            .ok()
            .map(|i| self.starts[i].1)
    }

    /// The first match of `needle` (already folded) starting at or after
    /// original byte `from`, as an original byte range. A match must start
    /// and end on whole characters of the line.
    fn find(&mut self, needle: &str, from: usize) -> Option<Range<usize>> {
        let mut at = if self.starts.is_empty() {
            from
        } else {
            let i = self.starts.partition_point(|&(_, o)| o < from);
            self.starts.get(i)?.0
        };
        while at <= self.folded.len() {
            let start = at + self.folded.get(at..)?.find(needle)?;
            let end = start + needle.len();
            if let Some(text) = self.unmapped.take() {
                self.map_offsets(text);
            }
            if let (Some(s), Some(e)) = (self.original(start), self.original(end)) {
                return Some(s..e);
            }
            // Inside one character's folded sequence: look past its start.
            at = start + self.folded[start..].chars().next()?.len_utf8();
        }
        None
    }
}

/// The find bar's status: count, cap, no matches, or nothing. Until a step
/// chooses a match it gives the count alone, not "Match 0 of n". The
/// desktop's words (`find_status_text` in src/reader.rs).
pub fn status_text(
    count: usize,
    truncated: bool,
    refused: Option<Refused>,
    current: Option<usize>,
) -> Option<String> {
    use super::copy;
    match refused {
        Some(Refused::Empty) => return None,
        Some(Refused::TooLong) => return Some(copy::QUERY_TOO_LONG.into()),
        None => {}
    }
    if count == 0 {
        return Some(copy::NO_MATCHES.into());
    }
    let mut text = match current {
        Some(at) => copy::match_of(at + 1, count),
        // "First 1000 matches in loaded changes shown" already gives the count.
        None if truncated => return Some(copy::first_matches_shown(count)),
        None => copy::match_count(count),
    };
    if truncated {
        text.push_str(" \u{b7} ");
        text.push_str(&copy::first_matches_shown(count));
    }
    Some(text)
}

/// Which hit is shown after `current` when stepping, wrapping at the ends
/// (spec §4: Enter / Shift-Enter wrap).
pub fn step(count: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(found: &Found) -> Vec<(usize, Range<usize>)> {
        found
            .hits
            .iter()
            .map(|hit| (hit.line, hit.span.clone()))
            .collect()
    }

    #[test]
    fn matches_any_case_on_every_line_given() {
        let lines = ["let Retry = 1;", "// no", "retry_once(RETRY)"];
        let found = find(lines, "retry", 100).unwrap();
        assert_eq!(spans(&found), vec![(0, 4..9), (2, 0..5), (2, 11..16)]);
        assert!(!found.truncated);
    }

    #[test]
    fn spans_are_bytes_of_the_line_after_non_ascii_text() {
        // "č" and "ü" are two bytes each: the span must land on the hit.
        let line = "čaj üRetry";
        let found = find([line], "retry", 10).unwrap();
        let span = found.hits[0].span.clone();
        assert_eq!(&line[span], "Retry");
    }

    #[test]
    fn matches_need_both_boundaries_of_an_expanded_lowercase_character() {
        let line = "İiİKİ";
        assert_eq!(spans(&find([line], "i", 10).unwrap()), [(0, 2..3)]);
        assert!(find([line], "\u{307}", 10).unwrap().hits.is_empty());
        assert_eq!(
            spans(&find([line], "i\u{307}", 10).unwrap()),
            [(0, 0..2), (0, 3..5), (0, 8..10)]
        );
        assert_eq!(spans(&find([line], "k", 10).unwrap()), [(0, 5..8)]);
    }

    #[test]
    fn non_ascii_letters_match_across_case() {
        let found = find(["ŽLUŤOUČKÝ kůň"], "žluťoučký", 10).unwrap();
        assert_eq!(spans(&found), vec![(0, 0..13)]);
    }

    #[test]
    fn tabs_count_as_one_byte_before_expansion() {
        let found = find(["\tfoo\tbar"], "bar", 10).unwrap();
        assert_eq!(spans(&found), vec![(0, 5..8)]);
    }

    #[test]
    fn matches_in_a_line_do_not_overlap() {
        let found = find(["aaaa"], "aa", 10).unwrap();
        assert_eq!(spans(&found), vec![(0, 0..2), (0, 2..4)]);
    }

    #[test]
    fn a_match_never_spans_two_lines() {
        // Lines are searched one at a time (R17).
        let found = find(["ret", "ry"], "retry", 10).unwrap();
        assert!(found.hits.is_empty());
    }

    #[test]
    fn stops_at_the_cap_and_says_so() {
        let lines = ["x x x"; 10];
        let found = find(lines.iter().copied(), "x", 7).unwrap();
        assert_eq!(found.hits.len(), 7);
        assert!(found.truncated);
        // Exactly the cap is not truncated.
        let found = find(["x x"], "x", 2).unwrap();
        assert_eq!(found.hits.len(), 2);
        assert!(!found.truncated);
    }

    #[test]
    fn the_cap_never_exceeds_max_find_hits() {
        let lines = vec!["x"; MAX_FIND_HITS + 5];
        let found = find(lines.iter().copied(), "x", usize::MAX).unwrap();
        assert_eq!(found.hits.len(), MAX_FIND_HITS);
        assert!(found.truncated);
    }

    #[test]
    fn empty_and_over_long_queries_are_not_searched() {
        assert_eq!(find(["a"], "", 10), Err(Refused::Empty));
        let long = "a".repeat(MAX_FIND_QUERY_BYTES + 1);
        assert_eq!(find(["a"], &long, 10), Err(Refused::TooLong));
        let longest = "a".repeat(MAX_FIND_QUERY_BYTES);
        assert!(find(["a"], &longest, 10).is_ok());
    }

    #[test]
    fn the_query_is_literal_not_a_pattern() {
        let found = find(["a.b axb"], "a.b", 10).unwrap();
        assert_eq!(spans(&found), vec![(0, 0..3)]);
    }

    #[test]
    fn stepping_wraps_both_ways() {
        assert_eq!(step(0, None, true), None);
        assert_eq!(step(3, None, true), Some(0));
        assert_eq!(step(3, None, false), Some(2));
        assert_eq!(step(3, Some(2), true), Some(0));
        assert_eq!(step(3, Some(0), false), Some(2));
        assert_eq!(step(3, Some(1), true), Some(2));
    }
}
