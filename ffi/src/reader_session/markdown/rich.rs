//! A flat reading order like `ReaderBlock`, with foldable details, grid
//! tables and standalone media. Disclosure state belongs to the reader.

use super::{comment, comment_view, copy, text, text_of, Block, Marks, ReaderText, HEADING};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderTableAlign {
    Unspecified,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderTableRow {
    pub cells: Vec<ReaderText>,
}

/// Each start is paired with an end, including empty and nested containers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderRichBlock {
    Paragraph {
        text: ReaderText,
    },
    Heading {
        text: ReaderText,
    },
    /// One block entry in `text.media`, with its fallback words or link.
    Media {
        text: ReaderText,
    },
    Code {
        lines: Vec<String>,
    },
    Suggestion {
        label: String,
        lines: Vec<String>,
        note: Option<String>,
    },
    Rule,
    QuoteStart,
    QuoteEnd,
    ListStart,
    /// `task_done` is absent for a plain item. The box is already in the
    /// marker (unordered) or before the first words (ordered).
    ItemStart {
        marker: String,
        task_done: Option<bool>,
    },
    ItemEnd,
    ListEnd,
    DetailsStart {
        summary: ReaderText,
    },
    DetailsEnd,
    /// One alignment per retained column. `more` explains any omissions.
    Table {
        align: Vec<ReaderTableAlign>,
        header: ReaderTableRow,
        rows: Vec<ReaderTableRow>,
        more_rows: u32,
        more_columns: u32,
        more: Option<String>,
    },
}

/// `truncated` means the body was cut at the reader's byte ceiling.
#[uniffi::export]
pub fn reader_rich_blocks(body: String, truncated: bool) -> Vec<ReaderRichBlock> {
    rich_blocks(&comment::parse(&body, truncated))
}

pub(crate) fn rich_blocks(blocks: &[Block]) -> Vec<ReaderRichBlock> {
    let mut out = Vec::new();
    append(blocks, &mut out);
    out
}

fn row(cells: &[Vec<comment::Inline>], marks: Marks) -> ReaderTableRow {
    ReaderTableRow {
        cells: cells
            .iter()
            .map(|cell| text(comment_view::flatten(cell, marks)))
            .collect(),
    }
}

fn append(blocks: &[Block], out: &mut Vec<ReaderRichBlock>) {
    use ReaderRichBlock as Rich;

    for block in blocks {
        match block {
            Block::Paragraph(inlines) => out.push(Rich::Paragraph {
                text: text(comment_view::flatten(inlines, Marks::default())),
            }),
            Block::Heading(inlines) => out.push(Rich::Heading {
                text: text(comment_view::flatten(inlines, HEADING)),
            }),
            Block::Media {
                media,
                kind,
                joined,
            } => {
                let mut text = text_of(comment_view::flatten_media(media, *kind), true);
                for entry in &mut text.media {
                    entry.joined = *joined;
                }
                out.push(Rich::Media { text });
            }
            Block::Code(code) => out.push(Rich::Code {
                lines: comment_view::code_lines(code),
            }),
            Block::Suggestion { text, complete } => out.push(Rich::Suggestion {
                label: comment_view::suggestion_label(text),
                lines: if text.is_empty() {
                    Vec::new()
                } else {
                    comment_view::code_lines(text)
                },
                note: (!complete).then(|| copy::PART_OF_COMMENT.to_owned()),
            }),
            Block::Rule => out.push(Rich::Rule),
            Block::Quote(inner) => {
                out.push(Rich::QuoteStart);
                append(inner, out);
                out.push(Rich::QuoteEnd);
            }
            Block::List { start, items } => {
                out.push(Rich::ListStart);
                for (n, item) in items.iter().enumerate() {
                    let task_done = comment::task(item);
                    let (marker, body) = comment_view::list_item(*start, n, item);
                    out.push(Rich::ItemStart { marker, task_done });
                    append(&body, out);
                    out.push(Rich::ItemEnd);
                }
                out.push(Rich::ListEnd);
            }
            Block::Details { summary, blocks } => {
                out.push(Rich::DetailsStart {
                    summary: text(comment_view::flatten(summary, HEADING)),
                });
                append(blocks, out);
                out.push(Rich::DetailsEnd);
            }
            Block::Table {
                align,
                header,
                rows,
                more_rows,
                more_columns,
            } => out.push(Rich::Table {
                align: align
                    .iter()
                    .map(|a| match a {
                        comment::Align::Default => ReaderTableAlign::Unspecified,
                        comment::Align::Left => ReaderTableAlign::Left,
                        comment::Align::Center => ReaderTableAlign::Center,
                        comment::Align::Right => ReaderTableAlign::Right,
                    })
                    .collect(),
                header: row(header, HEADING),
                rows: rows
                    .iter()
                    .map(|cells| row(cells, Marks::default()))
                    .collect(),
                more_rows: *more_rows as u32,
                more_columns: *more_columns as u32,
                more: copy::table_more(*more_rows, *more_columns),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ReaderRichBlock::*;

    #[test]
    fn nested_details_and_tasks_close_before_the_next_paragraph() {
        let got = reader_rich_blocks(
            "<details><summary>[Log](https://logs.example)</summary>\n<details>\n> - [x] done\n</details>\n</details>\nafter".into(),
            false,
        );
        let [DetailsStart { summary }, DetailsStart { summary: inner }, QuoteStart, ListStart, ItemStart {
            marker,
            task_done: Some(true),
        }, Paragraph { text: item }, ItemEnd, ListEnd, QuoteEnd, DetailsEnd, DetailsEnd, Paragraph { text: after }] =
            got.as_slice()
        else {
            panic!("{got:?}")
        };
        assert_eq!(summary.links[0].url, "https://logs.example");
        assert!(summary.spans[0].strong);
        assert_eq!(inner.text, copy::DETAILS);
        assert_eq!(marker, comment::task_mark(true).trim_end());
        assert_eq!(item.text, "done");
        assert_eq!(after.text, "after");

        let got = reader_rich_blocks("3. [ ] check\n4. plain".into(), false);
        assert!(matches!(&got[1], ItemStart { marker, task_done: Some(false) } if marker == "3."));
        assert!(
            matches!(&got[2], Paragraph { text } if text.text == format!("{}check", comment::task_mark(false)))
        );
        assert!(matches!(
            &got[4],
            ItemStart {
                task_done: None,
                ..
            }
        ));
    }

    #[test]
    fn grid_keeps_cell_styles_links_media_and_alignment() {
        use ReaderTableAlign::{Center, Left, Right, Unspecified};
        let got = reader_rich_blocks(
            "| Name | Link | Image | Other |\n|:--|:-:|--:|---|\n| `id` | [文](https://docs.example) | ![plot](https://img.example/p.png) |".into(),
            false,
        );
        let [Table {
            align,
            header,
            rows,
            more: None,
            ..
        }] = got.as_slice()
        else {
            panic!("{got:?}")
        };
        assert_eq!(align.as_slice(), [Left, Center, Right, Unspecified]);
        assert!(header.cells[0].spans[0].strong);
        let cells = &rows[0].cells;
        assert!(cells[0].spans[0].code);
        assert_eq!(cells[1].links[0].range.end, 3);
        assert_eq!(cells[2].media[0].alt, "plot");
        assert!(!cells[2].media[0].block);
        assert!(cells[3].text.is_empty());
    }

    #[test]
    fn grid_counts_and_names_omitted_rows_and_columns() {
        let columns = comment::MAX_TABLE_COLUMNS + 2;
        let body = format!(
            "|{}\n|{}{}",
            " h |".repeat(columns),
            " - |".repeat(columns),
            "\n| x |".repeat(comment::MAX_TABLE_ROWS + 1)
        );
        let got = reader_rich_blocks(body, false);
        let [Table {
            header,
            rows,
            more_rows: 1,
            more_columns: 2,
            more,
            ..
        }] = got.as_slice()
        else {
            panic!("expected one bounded table")
        };
        assert_eq!(header.cells.len(), comment::MAX_TABLE_COLUMNS);
        assert_eq!(rows.len(), comment::MAX_TABLE_ROWS);
        assert_eq!(*more, copy::table_more(1, 2));
    }

    #[test]
    fn joined_pictures_and_a_cut_suggestion_keep_their_fallbacks() {
        let got = reader_rich_blocks(
            "![a](https://img.example/a.png) ![b](https://img.example/b.png)\n\n```suggestion\na\tb".into(),
            true,
        );
        let [Media { text: a }, Media { text: b }, Suggestion { lines, note, .. }] = got.as_slice()
        else {
            panic!("{got:?}")
        };
        assert!(a.media[0].block && !a.media[0].joined);
        assert!(b.media[0].block && b.media[0].joined);
        assert_eq!(b.text, copy::image_not_loaded("b"));
        assert_eq!(lines.as_slice(), ["a    b"]);
        assert_eq!(note.as_deref(), Some(copy::PART_OF_COMMENT));
    }
}
