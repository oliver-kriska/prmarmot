//! A compact cell abbreviates the painted value only. Filtering, copying,
//! tooltips and the table's spoken labels still use the full row.

use super::*;
use prmarmot_core::board::{ReviewState, ReviewVerdict};

/// Resolve collisions *after* measuring, across the loaded scope. Only
/// indistinguishable painted labels need a short, path-ordered number.
pub(super) fn fit_repos(
    window: &mut Window,
    labels: &HashMap<String, String>,
    room: Pixels,
) -> HashMap<String, String> {
    let mut groups = HashMap::new();
    for (path, label) in labels {
        let shown = elide(window, label, room, None);
        groups.entry(shown).or_insert_with(Vec::new).push(path);
    }
    let mut result = HashMap::with_capacity(labels.len());
    let mut collisions = Vec::new();
    for (label, paths) in groups {
        if paths.len() == 1 {
            result.insert(paths[0].clone(), label);
        } else {
            collisions.extend(paths);
        }
    }
    collisions.sort_unstable();
    for (i, path) in collisions.into_iter().enumerate() {
        let numbered = format!("{}·{}", i + 1, labels[path]);
        result.insert(path.clone(), elide(window, &numbered, room, None));
    }
    result
}

/// Short forms only for these complete statuses. Owner prefixes, remedies
/// and check names can contain the same punctuation as a status.
pub(super) fn short_status(primary: &str) -> &str {
    match primary {
        "team requested, nobody responded" => "team requested, no reviews",
        "available for review · no human has looked yet" => "available · no human review",
        _ => primary,
    }
}

pub fn fit_compact(cols: &mut [Column], need: ContentNeed, number: f32) {
    let title = cols
        .iter()
        .position(|c| ColumnKind::of(c) == Some(ColumnKind::Title))
        .unwrap();
    let note = cols.len() - 1;
    let extra = (number - f32::from(cols[0].width)).max(0.);
    cols[0].width += px(extra);
    let split = f32::from(cols[title].width);
    let budget = split + f32::from(cols[note].width) - extra;
    // Keep actions and ages first. Beyond that floor, give unused room to
    // the other column rather than eliding a title next to empty space.
    let floor = need
        .note_primary
        .ceil()
        .max(240.)
        .min(budget - FIRST_MIN_TITLE);
    let mut width = split.min(budget - floor);
    if need.title_max > width {
        width = width.max(
            need.title_max
                .ceil()
                .min(budget - need.note_claim.ceil().max(floor)),
        );
    } else if need.note > budget - width {
        width = need
            .title_max
            .ceil()
            .max(budget - need.note.ceil())
            .max(FIRST_MIN_TITLE);
    }
    cols[title].width = px(width);
    cols[note].width = px(budget - width);
}

pub(super) fn ci(ci: Ci, row_ix: usize, theme: &gpui_component::Theme) -> AnyElement {
    let path = match ci {
        Ci::Pass => "icons/check.svg",
        Ci::Fail => "icons/close.svg",
        Ci::Running => "icons/clock.svg",
        Ci::Hidden => "icons/eye-off.svg",
        Ci::None => "icons/minus.svg",
    };
    let (_, tone) = prmarmot_core::cells::ci_cell(ci);
    let label = format!("CI {}", ci.as_str());
    h_flex()
        .id(("ci", row_ix))
        .h(px(20.))
        .child(
            gpui::svg()
                .path(path)
                .size(px(16.))
                .text_color(tone_color(tone, theme)),
        )
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .into_any_element()
}

pub(super) fn threads(count: &str, color: Hsla) -> Div {
    h_flex()
        .flex_shrink_0()
        .ml_1()
        .gap(px(2.))
        .text_color(color)
        .child(
            gpui::svg()
                .path("icons/message-square.svg")
                .size(px(14.))
                .text_color(color),
        )
        .child(count.to_owned())
}

pub(super) fn matching_review(row: &BoardRow) -> Option<usize> {
    row.reviews.iter().position(|review| {
        matches!(
            (row.review_state, &review.state),
            (ReviewState::Approved, ReviewVerdict::Approved)
                | (ReviewState::Changes, ReviewVerdict::ChangesRequested)
                | (ReviewState::Commented, ReviewVerdict::Commented)
        )
    })
}

impl BoardTableDelegate {
    pub(super) fn two_line_cell(
        &mut self,
        at: usize,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let column = gpui_component::v_flex()
            .text_sm()
            .w_full()
            .h(px(40.))
            .justify_center();
        let line = || h_flex().w_full().h(px(20.)).flex_shrink_0();
        match col_ix {
            0 => {
                let mut status = line().child(self.ci_cell(at, row_ix, col_ix, window, cx));
                let row = &self.rows[at];
                if self.mode == Mode::Review && row.unresolved > 0 {
                    let count = format!(
                        "{}{}",
                        row.unresolved,
                        if row.unresolved_capped { "+" } else { "" }
                    );
                    status = status.child(
                        threads(&count, cx.theme().warning)
                            .id(("thread-count", row_ix))
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("{count} unresolved threads"))
                                    .build(window, cx)
                            }),
                    );
                }
                column
                    .child(line().child(self.pr_cell(at, row_ix, col_ix, window, cx)))
                    .child(status)
            }
            1 => column
                .child(line().child(self.title_cell(at, row_ix, col_ix, window, cx)))
                .child(line().child(self.note_cell(at, row_ix, col_ix, window, cx))),
            _ => {
                let column = column.when(self.all_repos, |d| {
                    d.child(line().child(self.repo_cell(at, row_ix, col_ix, window, cx)))
                });
                let meta = if self.mode == Mode::Authored {
                    self.compact_review(at, row_ix, col_ix, window, cx.theme())
                } else {
                    self.author_cell(at, row_ix, col_ix, window, cx)
                };
                column.child(line().child(meta))
            }
        }
        .into_any_element()
    }

    pub(super) fn compact_review(
        &mut self,
        at: usize,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        theme: &gpui_component::Theme,
    ) -> AnyElement {
        let row = &self.rows[at];
        let muted = theme.muted_foreground;
        let (glyph, tone, name, more, hover) = match review_cell(row) {
            ReviewCell::Reviewed {
                marks,
                summary,
                hover,
            } => {
                if let Some(i) = matching_review(row) {
                    let mark = &marks[i];
                    (
                        mark.glyph.clone(),
                        mark.tone,
                        mark.login.clone(),
                        marks.len() - 1,
                        hover,
                    )
                } else {
                    let words = summary.trim_start_matches("— ").to_owned();
                    (
                        String::new(),
                        Tone::Muted,
                        words,
                        0,
                        format!("{hover} {summary}"),
                    )
                }
            }
            ReviewCell::Requested { arrow, hover, .. } => (
                arrow,
                Tone::Muted,
                row.requested[0].clone(),
                row.requested.len() - 1,
                hover,
            ),
            ReviewCell::NotRequested { text } => {
                let (shown, hover) = not_requested_words(row, text, self.provider);
                (String::new(), Tone::Muted, shown, 0, hover)
            }
        };
        let mut available = self.columns[col_ix].width - px(CELL_PADDING);
        let mut cell = h_flex().gap_1().whitespace_nowrap();
        let plain = glyph.is_empty();
        if !plain {
            available -=
                measure_width_weighted(window, &glyph, Some(FontWeight::SEMIBOLD)) + px(GAP_1);
            cell = cell.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone_color(tone, theme))
                    .child(glyph),
            );
        }
        let count = (more > 0).then(|| format!("+{more}"));
        if let Some(count) = &count {
            available -= measure_width(window, count) + px(GAP_1);
        }
        let name = self
            .fits
            .elide(window, (at, CellPart::ReviewNames), &name, available, None);
        cell.child(div().when(plain, |d| d.text_color(muted)).child(name))
            .when_some(count, |d, count| {
                d.child(div().text_color(muted).child(count))
            })
            .id(("review", row_ix))
            .tooltip(move |window, cx| Tooltip::new(hover.clone()).build(window, cx))
            .into_any_element()
    }
}
