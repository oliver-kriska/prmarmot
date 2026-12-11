//! A comment's Markdown as the iPad draws it (hub 1560 point 1): core's
//! parsed blocks (`core::reader::comment`) put in the desktop's terms
//! (`core::reader::comment_view`), flat, so Swift draws the same blocks
//! the desktop draws without parsing Markdown itself.

use prmarmot_core::reader::comment::{self, Block};
use prmarmot_core::reader::comment_view::{self, Flat, Marks, HEADING};
use prmarmot_core::reader::copy;

use super::ReaderTextRange;

/// One styled stretch of a paragraph. Stretches never overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSpan {
    pub range: ReaderTextRange,
    pub strong: bool,
    pub emphasis: bool,
    /// Inline code: a quiet background.
    pub code: bool,
    pub link: bool,
    /// "Image not loaded: alt": quiet and italic.
    pub image: bool,
}

/// A clickable range and the `http(s)` address it opens; show the address
/// before it opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLink {
    pub range: ReaderTextRange,
    pub url: String,
}

/// A paragraph's text, its stretches and links, in UTF-8 bytes of `text`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderText {
    pub text: String,
    pub spans: Vec<ReaderSpan>,
    pub links: Vec<ReaderLink>,
    /// For accessibility: where the paragraph's links go.
    pub description: Option<String>,
}

/// A comment's blocks in reading order. Containers open and close around
/// what they hold: a quote (`QuoteStart` … `QuoteEnd`) and a list
/// (`ListStart`, then each item `ItemStart` … `ItemEnd`, then `ListEnd`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderBlock {
    Paragraph {
        text: ReaderText,
    },
    /// Bold throughout.
    Heading {
        text: ReaderText,
    },
    /// Monospaced, one row per line, whitespace kept.
    Code {
        lines: Vec<String>,
    },
    /// A suggested change, read-only: never an Apply. `lines` is empty for
    /// a removal, which the label says in words. `note` when the body was
    /// cut inside it.
    Suggestion {
        label: String,
        lines: Vec<String>,
        note: Option<String>,
    },
    Rule,
    QuoteStart,
    QuoteEnd,
    ListStart,
    /// `marker`: "3.", a bullet, or an unordered task's box ("\u{2610}"
    /// open, "\u{2611}" done) in the bullet's place.
    ItemStart {
        marker: String,
    },
    ItemEnd,
    ListEnd,
}

fn range(r: &std::ops::Range<usize>) -> ReaderTextRange {
    ReaderTextRange {
        start: r.start as u32,
        end: r.end as u32,
    }
}

fn text(flat: Flat) -> ReaderText {
    let urls: Vec<&str> = flat.links.iter().map(|(_, url)| url.as_str()).collect();
    let description = (!urls.is_empty()).then(|| copy::links_description(&urls));
    ReaderText {
        spans: flat
            .spans
            .iter()
            .map(|(r, m)| ReaderSpan {
                range: range(r),
                strong: m.strong,
                emphasis: m.emphasis,
                code: m.code,
                link: m.link,
                image: m.image,
            })
            .collect(),
        links: flat
            .links
            .iter()
            .map(|(r, url)| ReaderLink {
                range: range(r),
                url: url.clone(),
            })
            .collect(),
        description,
        text: flat.text,
    }
}

fn blocks(blocks: &[Block], out: &mut Vec<ReaderBlock>) {
    for block in blocks {
        match block {
            Block::Paragraph(inlines) => out.push(ReaderBlock::Paragraph {
                text: text(comment_view::flatten(inlines, Marks::default())),
            }),
            Block::Heading(inlines) => out.push(ReaderBlock::Heading {
                text: text(comment_view::flatten(inlines, HEADING)),
            }),
            Block::Quote(inner) => {
                out.push(ReaderBlock::QuoteStart);
                self::blocks(inner, out);
                out.push(ReaderBlock::QuoteEnd);
            }
            Block::List { start, items } => {
                out.push(ReaderBlock::ListStart);
                for (n, item) in items.iter().enumerate() {
                    // An unordered task's box is its marker (core's rule).
                    let (marker, item) = comment_view::list_item(*start, n, item);
                    out.push(ReaderBlock::ItemStart { marker });
                    self::blocks(&item, out);
                    out.push(ReaderBlock::ItemEnd);
                }
                out.push(ReaderBlock::ListEnd);
            }
            Block::Code(code) => out.push(ReaderBlock::Code {
                lines: comment_view::code_lines(code),
            }),
            Block::Suggestion { text, complete } => out.push(ReaderBlock::Suggestion {
                label: comment_view::suggestion_label(text),
                lines: if text.is_empty() {
                    Vec::new()
                } else {
                    comment_view::code_lines(text)
                },
                note: (!complete).then(|| copy::PART_OF_COMMENT.to_owned()),
            }),
            Block::Rule => out.push(ReaderBlock::Rule),
            // No record of its own: the summary, then what it holds, always
            // open.
            Block::Details { summary, blocks } => {
                out.push(ReaderBlock::Paragraph {
                    text: text(comment_view::flatten(summary, HEADING)),
                });
                self::blocks(blocks, out);
            }
            // No record of its own: monospace lines, cells as plain text,
            // then how much more it has.
            Block::Table {
                align,
                header,
                rows,
                more_rows,
                more_columns,
            } => {
                out.push(ReaderBlock::Code {
                    lines: comment_view::table_lines(align, header, rows),
                });
                if let Some(more) = copy::table_more(*more_rows, *more_columns) {
                    out.push(ReaderBlock::Paragraph {
                        text: text(comment_view::flatten(
                            &[comment::Inline::Text(more)],
                            Marks::default(),
                        )),
                    });
                }
            }
        }
    }
}

/// A comment body's blocks, as the desktop draws them. `truncated`: the
/// body was cut at the reader's bound (`bodyTruncated`), so an open fence
/// at its end is incomplete.
#[uniffi::export]
pub fn reader_comment_blocks(body: String, truncated: bool) -> Vec<ReaderBlock> {
    let mut out = Vec::new();
    blocks(&comment::parse(&body, truncated), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: u32, end: u32) -> ReaderTextRange {
        ReaderTextRange { start, end }
    }

    #[test]
    fn blocks_cross_flat_with_containers_opened_and_closed() {
        let got = reader_comment_blocks(
            "# Title\n\n> quoted *word*\n\n3. one\n4. two\n\n```\na\tb\n\n```\n\n---".into(),
            false,
        );
        let heading = ReaderText {
            text: "Title".into(),
            spans: vec![ReaderSpan {
                range: r(0, 5),
                strong: true,
                emphasis: false,
                code: false,
                link: false,
                image: false,
            }],
            links: vec![],
            description: None,
        };
        assert_eq!(got[0], ReaderBlock::Heading { text: heading });
        assert_eq!(got[1], ReaderBlock::QuoteStart);
        assert!(matches!(&got[2], ReaderBlock::Paragraph { text } if text.text == "quoted word"));
        assert_eq!(got[3], ReaderBlock::QuoteEnd);
        assert_eq!(got[4], ReaderBlock::ListStart);
        assert_eq!(
            got[5],
            ReaderBlock::ItemStart {
                marker: "3.".into()
            }
        );
        assert_eq!(
            got[8],
            ReaderBlock::ItemStart {
                marker: "4.".into()
            }
        );
        assert_eq!(got[10], ReaderBlock::ItemEnd);
        assert_eq!(got[11], ReaderBlock::ListEnd);
        assert_eq!(
            got[12],
            ReaderBlock::Code {
                lines: vec!["a    b".into(), " ".into()]
            }
        );
        assert_eq!(got[13], ReaderBlock::Rule);
        assert_eq!(got.len(), 14);
    }

    /// A details block reaches the iPad through the records it has: its
    /// summary in bold as a paragraph, then what it holds, always open.
    #[test]
    fn details_arrive_as_their_summary_then_their_blocks() {
        let got = reader_comment_blocks(
            "<details><summary>Build log</summary>\n\n- one\n</details>\nafter".into(),
            false,
        );
        let ReaderBlock::Paragraph { text } = &got[0] else {
            panic!("{got:?}");
        };
        assert_eq!(text.text, "Build log");
        assert!(text.spans.iter().all(|s| s.strong));
        assert_eq!(got[1], ReaderBlock::ListStart);
        assert!(matches!(&got[3], ReaderBlock::Paragraph { text } if text.text == "one"));
        assert_eq!(got[5], ReaderBlock::ListEnd);
        assert!(matches!(&got[6], ReaderBlock::Paragraph { text } if text.text == "after"));
        assert_eq!(got.len(), 7);
    }

    /// An unordered task reaches the iPad with its box as the marker and
    /// its words after it; an ordered one keeps its number, the box before
    /// its words. Sub- and superscripts read as `_x` and `^x`.
    #[test]
    fn task_boxes_arrive_as_markers_and_exponents_keep_their_place() {
        let got = reader_comment_blocks("- [ ] tests\n- [x] docs\n\n3. [ ] Docs".into(), false);
        let items: Vec<(String, String)> = got
            .windows(2)
            .filter_map(|pair| match pair {
                [ReaderBlock::ItemStart { marker }, ReaderBlock::Paragraph { text }] => {
                    Some((marker.clone(), text.text.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                ("\u{2610}".into(), "tests".into()),
                ("\u{2611}".into(), "docs".into()),
                ("3.".into(), "\u{2610} Docs".into()),
            ]
        );
        let got = reader_comment_blocks("2<sup>n+1</sup> and H<sub>2</sub>O".into(), false);
        assert!(
            matches!(&got[..], [ReaderBlock::Paragraph { text }] if text.text == "2^(n+1) and H_2O"),
            "{got:?}"
        );
    }

    /// A nested list reaches the iPad inside its item, between the item's
    /// words and its end; a task nested under a plain item keeps its box.
    #[test]
    fn nested_lists_arrive_inside_their_item() {
        let got = reader_comment_blocks("- a\n  - [ ] b\n- c".into(), false);
        let shape: Vec<String> = got
            .iter()
            .map(|block| match block {
                ReaderBlock::ListStart => "[".to_owned(),
                ReaderBlock::ListEnd => "]".to_owned(),
                ReaderBlock::ItemStart { marker } => marker.clone(),
                ReaderBlock::ItemEnd => ";".to_owned(),
                ReaderBlock::Paragraph { text } => text.text.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shape.join(" "),
            "[ \u{2022} a [ \u{2610} b ; ] ; \u{2022} c ; ]"
        );
    }

    /// A table reaches the iPad as code lines, padded and aligned, cells
    /// as plain text, then how much more it has.
    #[test]
    fn tables_arrive_as_padded_code_lines() {
        let got = reader_comment_blocks(
            "| Name | Count | Mid |\n|:--|--:|:-:|\n| **alpha** | 3 | x |\n| b | 12345 | yy |"
                .into(),
            false,
        );
        assert_eq!(
            got,
            vec![ReaderBlock::Code {
                lines: vec![
                    "Name  | Count | Mid".into(),
                    "------|-------|----".into(),
                    "alpha |     3 |  x".into(),
                    "b     | 12345 | yy".into(),
                ]
            }]
        );
        let mut many = "| a |\n| - |".to_owned();
        for n in 0..=comment::MAX_TABLE_ROWS {
            many.push_str(&format!("\n| {n} |"));
        }
        let got = reader_comment_blocks(many, false);
        assert!(
            matches!(&got[1], ReaderBlock::Paragraph { text } if text.text == "1 more row not shown"),
            "{got:?}"
        );
    }

    #[test]
    fn links_name_their_target_and_suggestions_their_kind() {
        let got = reader_comment_blocks(
            "[https://github.com/a](https://evil.example/x)\n\n```suggestion\n```".into(),
            false,
        );
        let ReaderBlock::Paragraph { text } = &got[0] else {
            panic!("{got:?}");
        };
        assert_eq!(text.text, "https://github.com/a (evil.example)");
        assert_eq!(
            text.links,
            vec![ReaderLink {
                range: r(0, 20),
                url: "https://evil.example/x".into()
            }]
        );
        assert!(text.description.is_some());
        assert_eq!(
            got[1],
            ReaderBlock::Suggestion {
                label: "Suggested change: Remove these lines".into(),
                lines: vec![],
                note: None
            }
        );
        let cut = reader_comment_blocks("```suggestion\nlet x = 1;".into(), true);
        assert_eq!(
            cut,
            vec![ReaderBlock::Suggestion {
                label: "Suggested change".into(),
                lines: vec!["let x = 1;".into()],
                note: Some("Only part of this comment is shown.".into())
            }]
        );
    }
}
