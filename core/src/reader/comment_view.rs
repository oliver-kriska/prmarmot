//! How a parsed comment is drawn, without the drawing: a paragraph as one
//! string with non-overlapping styled stretches and link ranges, a list's
//! markers, a suggestion's label, a code block's lines, and a compact
//! card's first line (spec R32, R33, P9, N3).
//!
//! The same rules as the desktop's `src/reader/markdown.rs` (`flatten`,
//! `suggestion_label`, the list markers and `code_box`'s lines) and
//! `src/reader/threads.rs` (`ParsedBody::of`), here for a front end without
//! the desktop's code (the iPad). A root-crate parity test holds the two to
//! each other.

use std::ops::Range;

use super::comment::{self, Block, Inline};
use super::copy;
use super::media::{MediaKind, MediaRef};
use super::review_state::first_line;

/// How one stretch of a paragraph is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    pub strong: bool,
    pub emphasis: bool,
    pub code: bool,
    pub link: bool,
    pub image: bool,
}

/// A paragraph as one string with non-overlapping styled stretches and the
/// targets of its clickable ranges, in UTF-8 bytes of `text`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Flat {
    pub text: String,
    pub spans: Vec<(Range<usize>, Marks)>,
    pub links: Vec<(Range<usize>, String)>,
    /// The images with an address, over the words that stand in for each.
    pub media: Vec<FlatMedia>,
}

/// An image or other media in a flattened paragraph: the range of the
/// words drawn in its place, and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatMedia {
    pub range: Range<usize>,
    pub media: MediaRef,
    pub kind: MediaKind,
}

/// A media block flattened as the paragraph it reads as
/// ([`comment::media_inlines`]), with one media entry over all its words.
pub fn flatten_media(media: &MediaRef, kind: MediaKind) -> Flat {
    let mut flat = flatten(&comment::media_inlines(media, kind), Marks::default());
    flat.media = vec![FlatMedia {
        range: 0..flat.text.len(),
        media: media.clone(),
        kind,
    }];
    flat
}

pub fn flatten(inlines: &[Inline], base: Marks) -> Flat {
    let mut flat = Flat::default();
    walk(inlines, base, &mut flat);
    flat
}

fn push(flat: &mut Flat, text: &str, marks: Marks) {
    let start = flat.text.len();
    flat.text.push_str(text);
    if marks != Marks::default() && !text.is_empty() {
        flat.spans.push((start..flat.text.len(), marks));
    }
}

fn walk(inlines: &[Inline], marks: Marks, flat: &mut Flat) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => push(flat, text, marks),
            Inline::Code(text) => push(
                flat,
                text,
                Marks {
                    code: true,
                    ..marks
                },
            ),
            Inline::Strong(inner) => walk(
                inner,
                Marks {
                    strong: true,
                    ..marks
                },
                flat,
            ),
            Inline::Emphasis(inner) => walk(
                inner,
                Marks {
                    emphasis: true,
                    ..marks
                },
                flat,
            ),
            Inline::Link { label, url } => {
                let start = flat.text.len();
                walk(
                    label,
                    Marks {
                        link: true,
                        ..marks
                    },
                    flat,
                );
                if flat.text.len() > start {
                    let words = flat.text[start..].to_owned();
                    flat.links.push((start..flat.text.len(), url.clone()));
                    // Words naming another address: where it really goes,
                    // seen before it opens (P9).
                    if let Some(host) = comment::disguised_host(&words, url) {
                        push(
                            flat,
                            &format!(" ({host})"),
                            Marks {
                                link: false,
                                ..marks
                            },
                        );
                    }
                }
            }
            Inline::Image { alt, src } => {
                let start = flat.text.len();
                push(
                    flat,
                    &copy::image_not_loaded(alt),
                    Marks {
                        image: true,
                        ..marks
                    },
                );
                if let Some(media) = src {
                    flat.media.push(FlatMedia {
                        range: start..flat.text.len(),
                        media: media.clone(),
                        kind: MediaKind::Image,
                    });
                }
            }
            Inline::Break => push(flat, "\n", Marks::default()),
            Inline::Task { done } => push(flat, &comment::task_mark(*done), marks),
        }
    }
}

/// The marks a heading's text starts from: bold throughout.
pub const HEADING: Marks = Marks {
    strong: true,
    emphasis: false,
    code: false,
    link: false,
    image: false,
};

/// Item `n`'s marker (from 0): its number in an ordered list starting at
/// `start`, a bullet otherwise.
pub fn list_marker(start: Option<u64>, n: usize) -> String {
    match start {
        Some(first) => format!("{}.", first.saturating_add(n as u64)),
        None => "\u{2022}".to_owned(),
    }
}

/// A list item's marker and what is drawn after it. An unordered task
/// shows its box in the bullet's place and its words without it, so
/// wrapped lines sit under the words; an ordered one keeps its number, with
/// the box before its words (`3. ☐ Docs`): one says the order, the other
/// whether it is done.
pub fn list_item(
    start: Option<u64>,
    n: usize,
    item: &[Block],
) -> (String, std::borrow::Cow<'_, [Block]>) {
    match (start, comment::task(item)) {
        (None, Some(done)) => (
            comment::task_mark(done).trim_end().to_owned(),
            comment::without_task(item),
        ),
        _ => (list_marker(start, n), std::borrow::Cow::Borrowed(item)),
    }
}

/// A suggested change's label (R33): it always says it is a suggestion,
/// and one that only removes lines says so in words, since an empty
/// replacement shows nothing else.
pub fn suggestion_label(text: &str) -> String {
    if text.is_empty() {
        format!("{}: {}", copy::SUGGESTED_CHANGE, copy::REMOVE_THESE_LINES)
    } else {
        copy::SUGGESTED_CHANGE.to_owned()
    }
}

/// Code and suggestions keep their whitespace, one row per line: tabs as
/// four spaces, an empty line as one space so it keeps its height.
pub fn code_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| {
            let line = line.replace('\t', "    ");
            if line.is_empty() {
                " ".to_owned()
            } else {
                line
            }
        })
        .collect()
}

/// A table as monospace lines, for a front end that draws it as code (the
/// iPad): cells as plain text on one line each, columns padded to their
/// widest cell and aligned as the delimiter row says, a dashed line under
/// the header. Widths count characters.
pub fn table_lines(
    align: &[comment::Align],
    header: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
) -> Vec<String> {
    let plain = |cell: &Vec<Inline>| -> String {
        flatten(cell, Marks::default())
            .text
            .replace(['\n', '\t'], " ")
    };
    let table: Vec<Vec<String>> = std::iter::once(header)
        .chain(rows.iter().map(Vec::as_slice))
        .map(|row| row.iter().map(plain).collect())
        .collect();
    let widths: Vec<usize> = (0..header.len())
        .map(|c| {
            table
                .iter()
                .map(|row| row.get(c).map_or(0, |cell| cell.chars().count()))
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();
    let line = |row: &[String]| -> String {
        let cells: Vec<String> = widths
            .iter()
            .enumerate()
            .map(|(c, &width)| {
                let cell = row.get(c).map_or("", String::as_str);
                let pad = width - cell.chars().count();
                match align.get(c).copied().unwrap_or_default() {
                    comment::Align::Right => format!("{}{cell}", " ".repeat(pad)),
                    comment::Align::Center => {
                        let left = pad / 2;
                        format!("{}{cell}{}", " ".repeat(left), " ".repeat(pad - left))
                    }
                    _ => format!("{cell}{}", " ".repeat(pad)),
                }
            })
            .collect();
        cells.join(" | ").trim_end().to_owned()
    };
    let mut out = vec![line(&table[0])];
    out.push(
        widths
            .iter()
            .map(|&width| "-".repeat(width))
            .collect::<Vec<_>>()
            .join("-|-"),
    );
    out.extend(table[1..].iter().map(|row| line(row)));
    out
}

/// A compact card's first line, and whether it says it all: one plain
/// paragraph of one line, no link to follow, nothing cut (N3). Otherwise a
/// closed card offers to open.
pub fn first_line_of(blocks: &[Block], truncated: bool) -> (String, bool) {
    let plain = comment::plain_text(blocks);
    let first = first_line(&plain);
    let plain_paragraph = match blocks {
        [Block::Paragraph(inlines)] => !inlines
            .iter()
            .any(|i| matches!(i, Inline::Link { .. } | Inline::Break)),
        _ => false,
    };
    let whole = plain_paragraph && first == plain && !truncated;
    (first, whole)
}
