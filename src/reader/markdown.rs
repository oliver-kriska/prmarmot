//! Drawing a comment's parsed Markdown (core `reader::comment`) as native,
//! inert text (spec R32, R33). Links are the only actions, and they only
//! ever open an `http(s)` URL in the browser on a click; images show their
//! alt text; nothing here loads anything.

use std::collections::VecDeque;
use std::ops::Range;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, App, FontStyle, FontWeight, HighlightStyle, InteractiveElement,
    InteractiveText, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledText, UnderlineStyle,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable;
use gpui_component::{h_flex, v_flex, ActiveTheme};
use prmarmot_core::reader::comment::{self, Align, Block, Inline};
use prmarmot_core::reader::comment_view;
use prmarmot_core::reader::copy;
use prmarmot_core::reader::media::MediaKind;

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
/// link targets of its clickable ranges.
#[derive(Debug, Default, PartialEq, Eq)]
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
                    if let Some(host) = prmarmot_core::reader::comment::disguised_host(&words, url)
                    {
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
            Inline::Image { alt, .. } => push(
                flat,
                &copy::image_not_loaded(alt),
                Marks {
                    image: true,
                    ..marks
                },
            ),
            Inline::Break => push(flat, "\n", Marks::default()),
            Inline::Task { done } => push(flat, &comment::task_mark(*done), marks),
        }
    }
}

/// A comment's blocks. `id` must be unique in the window (a comment ID).
pub fn render_blocks(id: &str, blocks: &[Block], cx: &App) -> AnyElement {
    blocks_at(id, blocks, false, cx)
}

/// `prose`: the overview's description, whose text keeps the size its
/// column sets; a comment's text is small (design review, hub 1800 #6).
fn blocks_at(id: &str, blocks: &[Block], prose: bool, cx: &App) -> AnyElement {
    if prose {
        return v_flex()
            .gap_1p5()
            .children(super::media::runs(blocks).into_iter().map(|(n, run)| {
                let id = format!("{id}-{n}");
                super::media::picture_run(&id, run, cx)
                    .unwrap_or_else(|| render_block(&id, &run[0], prose, cx))
            }))
            .into_any_element();
    }
    v_flex()
        .gap_1p5()
        .children(
            blocks
                .iter()
                .enumerate()
                .map(|(n, block)| render_block(&format!("{id}-{n}"), block, prose, cx)),
        )
        .into_any_element()
}

/// A pull request's description on the overview: the same inert drawing as
/// a comment, wider spaced, and a paragraph that is only images as the
/// overview's dashed placeholder, "Image not loaded: ALT", one per image.
pub fn render_description(id: &str, blocks: &[Block], cx: &App) -> AnyElement {
    v_flex()
        .gap(px(10.))
        .children(super::media::runs(blocks).into_iter().map(|(n, run)| {
            let id = format!("{id}-{n}");
            if let Some(pictures) = super::media::picture_run(&id, run, cx) {
                return pictures;
            }
            let block = &run[0];
            match image_alts(block) {
                Some(alts) => v_flex()
                    .gap(px(6.))
                    .children(
                        alts.into_iter()
                            .enumerate()
                            .map(|(k, alt)| image_placeholder(&format!("{id}-{k}"), &alt, cx)),
                    )
                    .into_any_element(),
                None if n == 0 => div()
                    .relative()
                    .children(crate::app::shots_probe("overview-description-first"))
                    .child(render_block(&id, block, true, cx))
                    .into_any_element(),
                None => render_block(&id, block, true, cx),
            }
        }))
        .into_any_element()
}

/// The alt texts of an image block, or of a paragraph that holds only
/// images (and the spaces and breaks between them); `None` for anything
/// else.
pub fn image_alts(block: &Block) -> Option<Vec<String>> {
    let inlines = match block {
        Block::Paragraph(inlines) => inlines,
        Block::Media {
            media,
            kind: MediaKind::Image,
            ..
        } => return Some(vec![media.alt.clone()]),
        _ => return None,
    };
    let mut alts = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Image { alt, .. } => alts.push(alt.clone()),
            Inline::Break => {}
            Inline::Text(text) if text.trim().is_empty() => {}
            _ => return None,
        }
    }
    (!alts.is_empty()).then_some(alts)
}

fn image_placeholder(id: &str, alt: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let text = copy::image_not_loaded(alt);
    div()
        .id(SharedString::from(format!("mdi-{id}")))
        .role(gpui::Role::Image)
        .aria_label(text.clone())
        .px(px(12.))
        .py(px(9.))
        .rounded(px(6.))
        .bg(theme.muted)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(text)
        .into_any_element()
}

fn render_block(id: &str, block: &Block, prose: bool, cx: &App) -> AnyElement {
    if prose {
        if let Some(pictures) = super::media::picture_run(id, std::slice::from_ref(block), cx) {
            return pictures;
        }
    }
    let theme = cx.theme();
    match block {
        Block::Paragraph(inlines) => paragraph(id, inlines, Marks::default(), prose, cx),
        Block::Media { media, kind, .. } => {
            let link = paragraph(
                id,
                &comment::media_inlines(media, *kind),
                Marks::default(),
                prose,
                cx,
            );
            if *kind == MediaKind::Attachment && prose {
                super::media::attachment(id, media, link, None, cx)
            } else {
                link
            }
        }
        Block::Heading(inlines) => paragraph(
            id,
            inlines,
            Marks {
                strong: true,
                ..Marks::default()
            },
            prose,
            cx,
        ),
        Block::Quote(blocks) => div()
            .id(SharedString::from(format!("mdq-{id}")))
            .role(gpui::Role::Blockquote)
            .pl_2()
            .border_l_2()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .child(blocks_at(id, blocks, prose, cx))
            .into_any_element(),
        Block::List { start, items } => v_flex()
            .gap_0p5()
            .children(items.iter().enumerate().map(|(n, item)| {
                // An unordered task's box stands where the bullet would.
                let (marker, item) = comment_view::list_item(*start, n, item);
                h_flex()
                    .items_start()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(14.))
                            .when(!prose, |marker| marker.text_sm())
                            .text_color(theme.muted_foreground)
                            .child(marker),
                    )
                    .child(div().flex_1().min_w_0().child(blocks_at(
                        &format!("{id}-{n}"),
                        &item,
                        prose,
                        cx,
                    )))
            }))
            .into_any_element(),
        Block::Code(text) => code_box(id, text, cx),
        Block::Suggestion { text, complete } => {
            // Read-only replacement text: never an Apply, never the
            // clipboard on its own (R33).
            let label = suggestion_label(text);
            v_flex()
                .id(SharedString::from(format!("mds-{id}")))
                .role(gpui::Role::Group)
                .aria_label(label.clone())
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .when(!text.is_empty(), |c| c.child(code_box(id, text, cx)))
                .when(!complete, |c| {
                    c.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(copy::PART_OF_COMMENT),
                    )
                })
                .into_any_element()
        }
        Block::Rule => div().h(px(1.)).w_full().bg(theme.border).into_any_element(),
        Block::Details { summary, blocks } => details(id, summary, blocks, prose, cx),
        Block::Table {
            align,
            header,
            rows,
            more_rows,
            more_columns,
        } => table(
            id,
            align,
            header,
            rows,
            (*more_rows, *more_columns),
            prose,
            cx,
        ),
    }
}

/// Only a lone upload link may become a video, never a link in prose or
/// a picture that happens to link to an upload.
fn cell_upload(cell: &[Inline]) -> Option<prmarmot_core::reader::media::MediaRef> {
    use prmarmot_core::reader::media;
    let [Inline::Link { label, url }] = cell else {
        return None;
    };
    media::attachment_uuid(url)?;
    let words = flatten(label, Marks::default());
    if words.spans.iter().any(|(_, marks)| marks.image) {
        return None;
    }
    let alt = if words.text == *url {
        String::new()
    } else {
        words.text
    };
    media::media_ref(url, alt, None, None)
}

/// A table as a grid that wraps: each column's share of the width follows
/// its widest cell (3 to 40 characters' worth), and a cell too long for its
/// share wraps inside it, so nothing is cut off or scrolled. The header is
/// bold; cells sit as the delimiter row says. What it has past its bounds
/// is said below it.
fn table(
    id: &str,
    align: &[Align],
    header: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    (more_rows, more_columns): (usize, usize),
    prose: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let all = || std::iter::once(header).chain(rows.iter().map(Vec::as_slice));
    // A promoted cell can change column widths and rewrap other rows.
    let mut table_stage = None;
    let shares: Vec<f32> = (0..header.len())
        .map(|c| {
            all()
                .map(|row| {
                    row.get(c).map_or(0, |cell| {
                        // A video needs the same room whether the author
                        // wrote a bare address or a short caption.
                        if prose {
                            if let Some(media) = cell_upload(cell) {
                                let stage = super::media::video_stage(&media.url, cx);
                                *table_stage.get_or_insert(0) += stage;
                                if stage > 0 {
                                    return 40;
                                }
                            }
                        }
                        flatten(cell, Marks::default()).text.chars().count()
                    })
                })
                .max()
                .unwrap_or(0)
                .clamp(3, 40) as f32
        })
        .collect();
    let mut player = None;
    let grid = v_flex()
        .id(SharedString::from(format!("mdt-{id}")))
        .role(gpui::Role::Table)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .children(all().enumerate().map(|(r, cells)| {
            let head = r == 0;
            let row = h_flex()
                .id(SharedString::from(format!("mdt-{id}-{r}")))
                .role(gpui::Role::Row)
                .items_start()
                .when(!head, |row| row.border_t_1().border_color(theme.border))
                .children(cells.iter().enumerate().map(|(c, cell)| {
                    let mut slot = div()
                        .id(SharedString::from(format!("mdt-{id}-{r}-{c}")))
                        .role(if head {
                            gpui::Role::ColumnHeader
                        } else {
                            gpui::Role::Cell
                        })
                        .min_w_0()
                        .px_2()
                        .py_1();
                    slot.style().flex_grow = Some(shares.get(c).copied().unwrap_or(3.));
                    slot.style().flex_shrink = Some(1.);
                    slot.style().flex_basis = Some(px(0.).into());
                    let slot = match align.get(c) {
                        Some(Align::Right) => slot.text_right(),
                        Some(Align::Center) => slot.text_center(),
                        _ => slot,
                    };
                    let id = format!("{id}-{r}-{c}");
                    let text = paragraph(
                        &id,
                        cell,
                        Marks {
                            strong: head,
                            ..Marks::default()
                        },
                        prose,
                        cx,
                    );
                    if prose {
                        if let Some(media) = cell_upload(cell) {
                            let column = header
                                .get(c)
                                .filter(|_| !head)
                                .map(|cell| flatten(cell, Marks::default()).text)
                                .unwrap_or_default();
                            return slot.child(super::media::attachment(
                                &id,
                                &media,
                                text,
                                Some((&column, &mut player)),
                                cx,
                            ));
                        }
                    }
                    slot.child(text)
                }))
                .into_any_element();
            match table_stage {
                Some(stage) => super::media::upload_row(&format!("{id}-{r}"), stage, row),
                None => row,
            }
        }));
    let playing = player.is_some();
    let table = v_flex()
        .gap_0p5()
        .child(grid)
        .children(player)
        .when_some(copy::table_more(more_rows, more_columns), |column, more| {
            column.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(more),
            )
        })
        .into_any_element();
    if table_stage.is_some() {
        super::media::player_row(id, playing, table)
    } else {
        table
    }
}

/// The most details blocks kept open at once; opening one more closes the
/// one opened longest ago.
pub const MAX_OPEN_DETAILS: usize = 64;

/// Which details blocks are open, by where each is drawn: its element id,
/// unique in the window (a comment's or a description's id and the block's
/// place in it), so the Overview and the thread reader each keep their
/// own. Closed is the default. A global, so every view that drew a
/// details block draws again when one opens or closes.
#[derive(Debug, Default)]
pub struct OpenDetails(VecDeque<String>);

impl gpui::Global for OpenDetails {}

impl OpenDetails {
    pub fn is_open(&self, id: &str) -> bool {
        self.0.iter().any(|open| open == id)
    }

    /// Open it if closed, close it if open; bounded by
    /// [`MAX_OPEN_DETAILS`].
    pub fn toggle(&mut self, id: &str) {
        if let Some(at) = self.0.iter().position(|open| open == id) {
            self.0.remove(at);
            return;
        }
        if self.0.len() >= MAX_OPEN_DETAILS {
            self.0.pop_front();
        }
        self.0.push_back(id.to_owned());
    }
}

/// What a click on a details block's summary or chevron does.
pub(crate) fn toggle_details(id: &str, window: &mut gpui::Window, cx: &mut App) {
    if !cx.has_global::<OpenDetails>() {
        cx.set_global(OpenDetails::default());
    }
    gpui::BorrowAppContext::update_global::<OpenDetails, _>(cx, |open, _| open.toggle(id));
    window.refresh();
}

/// A details block: a chevron and its summary, which open and close it on
/// a click (or Space and Return on the chevron), and what it holds below
/// when open. Nothing else about it does anything.
fn details(id: &str, summary: &[Inline], blocks: &[Block], prose: bool, cx: &App) -> AnyElement {
    let open = cx
        .try_global::<OpenDetails>()
        .is_some_and(|details| details.is_open(id));
    let name = prmarmot_core::reader::comment::plain_text(&[Block::Paragraph(summary.to_vec())]);
    let tip = if open {
        copy::HIDE_DETAILS
    } else {
        copy::SHOW_DETAILS
    };
    let key = id.to_owned();
    let chevron = Button::new(SharedString::from(format!("mdd-toggle-{id}")))
        .xsmall()
        .ghost()
        .icon(if open {
            gpui_component::IconName::ChevronDown
        } else {
            gpui_component::IconName::ChevronRight
        })
        .accessibility_label(name)
        .tooltip(tip)
        .aria_expanded(open)
        .on_click(move |_, window, cx| toggle_details(&key, window, cx));
    let key = id.to_owned();
    let header = h_flex()
        .id(SharedString::from(format!("mdd-{id}")))
        .items_center()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| toggle_details(&key, window, cx))
        .child(chevron)
        .child(div().flex_1().min_w_0().child(paragraph(
            &format!("{id}-s"),
            summary,
            Marks {
                strong: true,
                ..Marks::default()
            },
            prose,
            cx,
        )));
    v_flex()
        .gap_1()
        .child(header)
        .when(open, |column| {
            column.child(
                div()
                    .pl(px(22.))
                    .child(blocks_at(&format!("{id}-d"), blocks, prose, cx)),
            )
        })
        .into_any_element()
}

/// Code and suggestions keep their whitespace, one row per line.
fn code_box(id: &str, text: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .id(SharedString::from(format!("mdc-{id}")))
        .role(gpui::Role::Code)
        .px_2()
        .py_1()
        .rounded(theme.radius)
        .bg(theme.muted)
        .text_xs()
        .font_family(theme.mono_font_family.clone())
        .children(text.split('\n').map(|line| {
            // Tabs as four spaces; an empty line keeps its height.
            let line = line.replace('\t', "    ");
            div().child(if line.is_empty() {
                " ".to_owned()
            } else {
                line
            })
        }))
        .into_any_element()
}

/// Inline code's fill: a wash of the ink, so code reads as code on the
/// page and on a card alike (a thread card is the muted colour itself).
pub(crate) fn inline_code_fill(theme: &gpui_component::Theme) -> gpui::Hsla {
    theme.foreground.opacity(INLINE_CODE_WASH)
}

const INLINE_CODE_WASH: f32 = 0.1;

fn paragraph(id: &str, inlines: &[Inline], base: Marks, prose: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let flat = flatten(inlines, base);
    let link = theme.link;
    let code_bg = inline_code_fill(theme);
    let quiet = theme.muted_foreground;
    let highlights: Vec<(Range<usize>, HighlightStyle)> = flat
        .spans
        .iter()
        .map(|(range, marks)| {
            (
                range.clone(),
                HighlightStyle {
                    font_weight: marks.strong.then_some(FontWeight::BOLD),
                    font_style: (marks.emphasis || marks.image).then_some(FontStyle::Italic),
                    background_color: marks.code.then_some(code_bg),
                    color: if marks.link {
                        Some(link)
                    } else if marks.image {
                        Some(quiet)
                    } else {
                        None
                    },
                    underline: marks.link.then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(link),
                        wavy: false,
                    }),
                    ..HighlightStyle::default()
                },
            )
        })
        .collect();
    let styled = StyledText::new(flat.text).with_highlights(highlights);
    let (ranges, urls): (Vec<_>, Vec<String>) = flat.links.into_iter().unzip();
    let described = (!urls.is_empty()).then(|| {
        let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
        copy::links_description(&urls)
    });
    let text = if ranges.is_empty() {
        styled.into_any_element()
    } else {
        // Every link names its exact target before it is clicked (P9).
        let tips: Vec<(Range<usize>, SharedString)> = ranges
            .iter()
            .cloned()
            .zip(urls.iter().map(|url| SharedString::from(url.clone())))
            .collect();
        InteractiveText::new(SharedString::from(format!("md-{id}")), styled)
            .tooltip(move |index, window, cx| {
                tips.iter()
                    .find(|(range, _)| range.contains(&index))
                    .map(|(_, url)| Tooltip::new(url.clone()).build(window, cx))
            })
            .on_click(ranges, move |index, _, cx| {
                if let Some(url) = urls.get(index) {
                    // A deliberate click on an http(s) link, nothing else.
                    crate::open::open_web_url(cx, url);
                }
            })
            .into_any_element()
    };
    div()
        .id(SharedString::from(format!("mdp-{id}")))
        .role(gpui::Role::Paragraph)
        .when_some(described, |p, text| p.aria_description(text))
        .when(!prose, |p| p.text_sm())
        .whitespace_normal()
        .children(crate::app::shots_text_size(id))
        .child(text)
        .into_any_element()
}

/// A suggested change's label (R33): it always says it is a suggestion,
/// and one that only removes lines says so in words, since an empty
/// replacement shows nothing else. Only the replacement is drawn; the
/// original is the verified line the card sits on, never a copy.
fn suggestion_label(text: &str) -> String {
    if text.is_empty() {
        format!("{}: {}", copy::SUGGESTED_CHANGE, copy::REMOVE_THESE_LINES)
    } else {
        copy::SUGGESTED_CHANGE.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The open set is bounded: opening one past the cap closes the one
    /// opened longest ago; a second toggle closes.
    #[test]
    fn open_details_are_bounded_and_toggle() {
        let mut open = OpenDetails::default();
        assert!(!open.is_open("a"));
        open.toggle("a");
        assert!(open.is_open("a"));
        open.toggle("a");
        assert!(!open.is_open("a"));
        for n in 0..=MAX_OPEN_DETAILS {
            open.toggle(&format!("d{n}"));
        }
        assert_eq!(open.0.len(), MAX_OPEN_DETAILS);
        assert!(!open.is_open("d0"));
        assert!(open.is_open(&format!("d{MAX_OPEN_DETAILS}")));
    }
    use prmarmot_core::reader::comment::parse;

    fn first(body: &str) -> Vec<Inline> {
        match parse(body, false).into_iter().next() {
            Some(Block::Paragraph(inlines)) => inlines,
            other => panic!("{other:?}"),
        }
    }

    /// R33: a suggestion is labelled as one, and a removal says so.
    #[test]
    fn a_suggestion_is_labelled_and_a_removal_says_so_in_words() {
        assert_eq!(suggestion_label("let x = 1;"), "Suggested change");
        assert_eq!(suggestion_label(""), "Suggested change: Remove these lines");
    }

    #[test]
    fn spans_do_not_overlap_and_nested_marks_combine() {
        let flat = flatten(&first("a **b _c_ d** `e`"), Marks::default());
        assert_eq!(flat.text, "a b c d e");
        let strong = Marks {
            strong: true,
            ..Marks::default()
        };
        assert_eq!(
            flat.spans,
            vec![
                (2..4, strong),
                (
                    4..5,
                    Marks {
                        emphasis: true,
                        ..strong
                    }
                ),
                (5..7, strong),
                (
                    8..9,
                    Marks {
                        code: true,
                        ..Marks::default()
                    }
                ),
            ]
        );
        for pair in flat.spans.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }
    }

    /// P9: words that read as another address show where the link goes,
    /// outside the clickable range.
    #[test]
    fn a_disguised_link_shows_its_real_host() {
        let flat = flatten(
            &first("[https://github.com/a](https://evil.example/x) and [docs](https://e.org)"),
            Marks::default(),
        );
        assert_eq!(flat.text, "https://github.com/a (evil.example) and docs");
        assert_eq!(flat.links[0].0, 0..20);
    }

    #[test]
    fn links_are_clickable_ranges_and_images_are_words() {
        let flat = flatten(
            &first("see [the docs](https://e.org/x) and ![chart](https://t.example/p.png)"),
            Marks::default(),
        );
        assert_eq!(flat.text, "see the docs and Image not loaded: chart");
        assert_eq!(flat.links, vec![(4..12, "https://e.org/x".to_owned())]);
        // Nothing the image pointed at survives into what is drawn.
        assert!(!format!("{flat:?}").contains("t.example"));
    }

    /// Bodies for the parity test: the ones these tests use, every block
    /// and inline kind, links that disguise their host, images, breaks,
    /// cut fences and nesting.
    const BODIES: &[&str] = &[
        "a **b _c_ d** `e`",
        "[https://github.com/a](https://evil.example/x) and [docs](https://e.org)",
        "see [the docs](https://e.org/x) and ![chart](https://t.example/p.png)",
        "# Title *em*\n\nPara with  \nhard break and\\\nbackslash break.",
        "> quote **strong**\n> > nested `code`\n\n- a\n- b\n  - c\n\n3. three\n4. four",
        "```rust\nfn main() {\n\tlet x = 1;\n\n}\n```",
        "```suggestion\nlet x = 2;\n```\n\n```suggestion\n```",
        "```suggestion\nlet x = 2;",
        "***\n\n---\n\n___",
        "<img src=\"https://x.example/a.png\" alt=\"shot\"> and [javascript](javascript:alert(1))",
        "**[bold link](https://e.org/b)** _[em link](http://e.org/e)_ `[not](https://e.org)`",
        "[www.github.com](https://github.com.evil.example) [e.org](https://e.org/)",
        "unclosed **strong and _em",
        "",
        "\n\n  \n",
        "ü*é*ñ **日本** `語`",
        "**bold  \nbroken** and _em\\\nbreak_",
        "[link  \nover two lines](https://e.org/l)",
        "- [ ] open **task**\n- [x] done\n\n3. [ ] Docs",
        "2<sup>n+1</sup> and H<sub>2</sub>O",
        "![one](https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b) ![two](https://img.example/b.png)\n\n[demo.mov](https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b)\n\n<video src=\"https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b\"></video>",
    ];

    fn core_marks(m: prmarmot_core::reader::comment_view::Marks) -> Marks {
        Marks {
            strong: m.strong,
            emphasis: m.emphasis,
            code: m.code,
            link: m.link,
            image: m.image,
        }
    }

    fn flats(blocks: &[Block], out: &mut Vec<(Vec<Inline>, bool)>) {
        for block in blocks {
            match block {
                Block::Paragraph(i) => out.push((i.clone(), false)),
                Block::Media { media, kind, .. } => out.push((
                    prmarmot_core::reader::comment::media_inlines(media, *kind),
                    false,
                )),
                Block::Heading(i) => out.push((i.clone(), true)),
                Block::Quote(inner) => flats(inner, out),
                Block::List { items, .. } => items.iter().for_each(|item| flats(item, out)),
                _ => {}
            }
        }
    }

    /// Core's copy for the iPad (`comment_view`) draws what this file
    /// draws: the same text, stretches and links for every paragraph and
    /// heading, the same suggestion labels.
    #[test]
    fn core_flattens_alike() {
        use prmarmot_core::reader::comment_view as core;
        let mut checked = 0;
        for body in BODIES {
            for truncated in [false, true] {
                let mut paragraphs = Vec::new();
                flats(&parse(body, truncated), &mut paragraphs);
                for (inlines, heading) in paragraphs {
                    let (base, core_base) = if heading {
                        (
                            Marks {
                                strong: true,
                                ..Marks::default()
                            },
                            core::HEADING,
                        )
                    } else {
                        (Marks::default(), core::Marks::default())
                    };
                    let desktop = flatten(&inlines, base);
                    let ours = core::flatten(&inlines, core_base);
                    assert_eq!(desktop.text, ours.text, "{body:?}");
                    assert_eq!(desktop.links, ours.links, "{body:?}");
                    let spans: Vec<_> = ours
                        .spans
                        .iter()
                        .map(|(r, m)| (r.clone(), core_marks(*m)))
                        .collect();
                    assert_eq!(desktop.spans, spans, "{body:?}");
                    checked += 1;
                }
            }
        }
        assert!(checked >= 30, "{checked}");
        // Shapes the parser does not make today (a break inside a mark, a
        // link inside a link's words), built by hand so the rules hold
        // for any tree.
        let t = |s: &str| Inline::Text(s.into());
        let built = [
            vec![Inline::Strong(vec![t("a"), Inline::Break, t("b")])],
            vec![Inline::Emphasis(vec![Inline::Link {
                label: vec![t("x"), Inline::Code("y".into())],
                url: "https://e.org".into(),
            }])],
            vec![Inline::Link {
                label: vec![],
                url: "https://e.org".into(),
            }],
            vec![
                Inline::Image {
                    alt: String::new(),
                    src: None,
                },
                Inline::Code(String::new()),
            ],
        ];
        for inlines in built {
            let desktop = flatten(&inlines, Marks::default());
            let ours = core::flatten(&inlines, core::Marks::default());
            assert_eq!(desktop.text, ours.text);
            assert_eq!(desktop.links, ours.links);
            let spans: Vec<_> = ours
                .spans
                .iter()
                .map(|(r, m)| (r.clone(), core_marks(*m)))
                .collect();
            assert_eq!(desktop.spans, spans, "{inlines:?}");
        }
        for text in ["", "x", "\n", "  "] {
            assert_eq!(suggestion_label(text), core::suggestion_label(text));
        }
    }

    #[test]
    fn a_heading_is_bold_throughout() {
        let flat = flatten(
            &[Inline::Text("Title".into())],
            Marks {
                strong: true,
                ..Marks::default()
            },
        );
        assert_eq!(flat.spans.len(), 1);
        assert!(flat.spans[0].1.strong);
    }
}
