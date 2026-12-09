//! The reader's changed words (hub 1203 A): kept by path under one total,
//! and drawn as span highlights built once per file and look, for the
//! files from the top of the view down (review 11fc2f9 S3). A frame that
//! steps Find or crosses a file boundary reuses what was built.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{Hsla, SharedString};
use gpui_component::diff::{DiffLinePosition, DiffSide, DiffSpanHighlight};
use prmarmot_core::reader::files::FileEntry;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::words::{self, Span};

/// What the built highlights were drawn with: each side's fill and ink.
pub(super) type Look = [Hsla; 4];
/// Each file's built highlights, and the look they were built for.
type Built = (Option<Look>, HashMap<String, Rc<Vec<DiffSpanHighlight>>>);

#[derive(Default)]
pub(super) struct WordMarks {
    spans: HashMap<String, Vec<Span>>,
    /// Ranges kept in all, at most `MAX_WORD_SPANS_TOTAL`.
    kept: usize,
    /// Highlights built per file, for the look they were built with.
    built: RefCell<Built>,
}

impl WordMarks {
    pub(super) fn of(batch: HashMap<String, Vec<Span>>) -> Self {
        let mut marks = Self::default();
        marks.extend(batch);
        marks
    }

    pub(super) fn extend(&mut self, batch: HashMap<String, Vec<Span>>) {
        for (path, spans) in batch {
            self.insert(path, spans);
        }
    }

    /// A file's words; past the reader's total it stays row-only.
    pub(super) fn insert(&mut self, path: String, spans: Vec<Span>) {
        if let Some(before) = self.spans.remove(&path) {
            self.kept -= before.len();
        }
        self.built.borrow_mut().1.remove(&path);
        if words::fits_total(self.kept, spans.len()) {
            self.kept += spans.len();
            self.spans.insert(path, spans);
        }
    }

    #[cfg(test)]
    pub(super) fn kept(&self) -> usize {
        self.kept
    }

    /// The highlights for one frame: the files from `top` down, as
    /// `words::drawn_files` bounds them, built once per file and look.
    /// `look`: the added word's fill and ink, then the removed word's.
    pub(super) fn highlights(
        &self,
        entries: &[FileEntry],
        top: Option<usize>,
        look: Look,
    ) -> Vec<DiffSpanHighlight> {
        let [added_fill, added_ink, removed_fill, removed_ink] = look;
        let (added, removed) = ((added_fill, added_ink), (removed_fill, removed_ink));
        // Counts for the files a frame can draw from `top`, not for every
        // file (review b8ef629 #5): `drawn_files` never looks further.
        let start = top.unwrap_or(0).min(entries.len());
        let counts: Vec<usize> = entries[start..]
            .iter()
            .take(words::MAX_WORD_FILES_DRAWN)
            .map(|entry| self.spans.get(&entry.path).map_or(0, Vec::len))
            .collect();
        let window = words::drawn_files(Some(0), &counts);
        let window = start + window.start..start + window.end;
        let mut built = self.built.borrow_mut();
        if built.0 != Some(look) {
            *built = (Some(look), HashMap::new());
        }
        let mut out = Vec::new();
        for entry in &entries[window] {
            let Some(spans) = self.spans.get(&entry.path) else {
                continue;
            };
            let file = built
                .1
                .entry(entry.path.clone())
                .or_insert_with(|| Rc::new(build(&entry.path, spans, added, removed)));
            out.extend(file.iter().cloned());
        }
        out
    }
}

fn build(
    path: &str,
    spans: &[Span],
    added: (Hsla, Hsla),
    removed: (Hsla, Hsla),
) -> Vec<DiffSpanHighlight> {
    let path = SharedString::from(path.to_owned());
    spans
        .iter()
        .map(|span| {
            let (side, (fill, ink)) = match span.side {
                Side::Old => (DiffSide::Original, removed),
                Side::New => (DiffSide::Modified, added),
            };
            let position = DiffLinePosition::new(path.clone(), side, span.line as usize);
            DiffSpanHighlight::new(position, span.range.clone())
                .with_background(fill)
                .with_foreground(ink)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(n: usize) -> Vec<Span> {
        (0..n)
            .map(|line| Span {
                side: Side::New,
                line: line as u32 + 1,
                range: 0..1,
            })
            .collect()
    }

    /// S3: the reader keeps at most MAX_WORD_SPANS_TOTAL ranges; a file
    /// past it stays row-only, and replacing a file's words frees its share.
    #[test]
    fn the_readers_words_stay_under_one_total() {
        let mut marks = WordMarks::default();
        let full = words::MAX_WORD_SPANS_TOTAL;
        marks.insert("a".into(), spans(full - 3));
        marks.insert("b".into(), spans(4));
        assert_eq!(marks.kept(), full - 3, "b would pass the total");
        marks.insert("c".into(), spans(3));
        assert_eq!(marks.kept(), full);
        marks.insert("a".into(), spans(1));
        assert_eq!(marks.kept(), 4);
    }
}
