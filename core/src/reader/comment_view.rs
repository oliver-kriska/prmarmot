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
            Inline::Image { alt } => push(
                flat,
                &copy::image_not_loaded(alt),
                Marks {
                    image: true,
                    ..marks
                },
            ),
            Inline::Break => push(flat, "\n", Marks::default()),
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
