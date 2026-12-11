//! The Details panel: the selected PR's fields, beside or below the board.

use super::*;

/// Details, under a lower layer the board's filter hides.
const OUTSIDE_THIS_FILTER: &str = "Outside this filter";

/// Where Details' lower-layer reference leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ParentReach {
    /// On the board (perhaps in a folded section): a Show chip selects it.
    Show { id: String, number: u64 },
    /// Loaded, but the board's filter hides it.
    OutsideFilter,
}

/// The PR `row` builds on, when it is loaded: shown on the board, or loaded
/// and filtered out. `None` when nothing is named or it is not loaded.
pub(super) fn parent_reach(
    row: &BoardRow,
    order: &prmarmot_core::stack_order::StackOrder,
    loaded: &[BoardRow],
    shown: impl Fn(&str) -> bool,
) -> Option<ParentReach> {
    let on = order.builds_on?;
    let parent = loaded
        .iter()
        .find(|other| other.repo == row.repo && other.number == on.number)?;
    Some(if shown(&parent.id) {
        ParentReach::Show {
            id: parent.id.clone(),
            number: parent.number,
        }
    } else {
        ParentReach::OutsideFilter
    })
}

/// Whether the bottom bar's title slot (`room`, from the last layout; not
/// known before the first) holds the heading `title` wide and its label chips
/// whole, the heading's `gap` apart and the chips' `chip_gap` apart.
pub(super) fn chips_fit_bar(
    room: Option<f32>,
    title: f32,
    chips: &[f32],
    gap: f32,
    chip_gap: f32,
) -> bool {
    let Some(room) = room else {
        return true;
    };
    if chips.is_empty() {
        return true;
    }
    let chips_w = chips.iter().sum::<f32>() + chip_gap * (chips.len() - 1) as f32;
    title + gap + chips_w <= room + 0.5
}

/// The bar heading's gap to its chips, and the chips' own gap (`gap_x_3`,
/// `gap_1`).
const HEADING_GAP: f32 = 12.;
const CHIP_GAP: f32 = 4.;

impl RootView {
    /// Whether the bottom Details bar shows the selected PR's label chips
    /// beside its heading this frame: only when the heading need not give
    /// way for them (Amp, hub 1562 2a); and whether the heading itself fits
    /// whole.
    pub(super) fn detail_chips_fit(&self, window: &mut Window, cx: &App) -> (bool, bool) {
        let table = self.table.read(cx);
        let Some(row) = table.selected_row().and_then(|ix| table.delegate().row(ix)) else {
            return (true, true);
        };
        let title = format!("{}{}  {}", self.noun(cx).prefix(), row.number, row.title);
        let mut style = window.text_style();
        style.font_weight = FontWeight::SEMIBOLD;
        let size = style.font_size.to_pixels(window.rem_size());
        let run = style.to_run(title.len());
        let title_w = f32::from(
            window
                .text_system()
                .layout_line(&title, size, &[run], None)
                .width,
        );
        let chips: Vec<f32> = row
            .labels
            .iter()
            .map(|label| crate::table::chip_width(window, label))
            .collect();
        let room = self.detail_bar_room.get();
        (
            chips_fit_bar(room, title_w, &chips, HEADING_GAP, CHIP_GAP),
            chips_fit_bar(room, title_w, &[0.], 0., 0.),
        )
    }

    /// The PR's labels as chips; a click filters by the label, as in the
    /// table.
    fn detail_label_chips(&self, row: &BoardRow, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (hover_border, hover_text) = (theme.muted_foreground, theme.foreground);
        h_flex()
            .flex_wrap()
            .gap_1()
            .text_size(type_size::BODY)
            .children(row.labels.iter().enumerate().map(|(ix, label)| {
                let target = FilterChip::new(Qualifier::Label, label);
                let tip = format!("Filter by {}", target.term());
                label_chip(theme, crate::skin::glacier(cx), cx)
                    .id(("detail-label", ix))
                    .role(gpui::Role::Button)
                    .aria_label(tip.clone())
                    .cursor_pointer()
                    .text_color(theme.secondary_foreground)
                    .hover(|style| style.border_color(hover_border).text_color(hover_text))
                    .child(label.clone())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.filter_by(target.clone(), window, cx)
                    }))
            }))
    }

    /// Details' rows: core's facts as a muted label beside its value (the
    /// Note first, unlabelled), a hairline between them, then the attention
    /// and snooze lines, muted. Labels are the heading's chips, so their fact
    /// is left out here unless `labels_here` (the bottom bar has no room for
    /// them): then it is a row of clickable chips. `columns` (the wide, short
    /// bottom pane) puts who is involved in one group and the PR's health in
    /// another, side by side.
    pub(super) fn detail_field_rows(
        &self,
        row: &BoardRow,
        mode: Mode,
        columns: bool,
        labels_here: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let table = self.table.read(cx).delegate();
        // The stack's reading order, as the table reads it (over every
        // loaded row, before the filters).
        let order = table.order_of(&row.id).cloned().unwrap_or_default();
        let mut fields = self.noun(cx).detail_fields_ordered(
            row,
            mode,
            crate::table::board_now(),
            crate::table::waiting_offset_secs(row),
            &order,
        );
        name_unavailable_requests(&mut fields, row, state.transport.display_name());
        #[cfg(all(test, feature = "shots"))]
        crate::app::SHOTS_DETAIL.with(|drawn| {
            *drawn.borrow_mut() = fields.iter().map(|f| (f.label, f.value.clone())).collect();
        });
        // The PR this one builds on, when it is loaded: shown on the board
        // (perhaps in a folded section), or loaded but filtered out.
        let parent = parent_reach(row, &order, &state.rows, |id| table.row_by_id(id).is_some());
        let mut parent_named = false;
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut health: Vec<AnyElement> = Vec::new();
        // Keyed by the PR, so a text selection never carries over to the
        // same field of the next PR.
        let field_key = SharedString::from(format!("detail-field-{}", row.id));
        for (ix, field) in fields.into_iter().enumerate() {
            use prmarmot_core::detail::DetailKind;
            // Author, reviewers, reviews, issue and stack say who and where;
            // CI, the checks, threads, the wait and the size say how the PR
            // stands.
            let group = if columns && field.standing {
                &mut health
            } else {
                &mut rows
            };
            match (field.kind, field.label) {
                (DetailKind::Labels, Some(label)) if labels_here => group.push(
                    h_flex()
                        .id(("detail-fact", ix))
                        .relative()
                        .role(gpui::Role::Label)
                        .aria_value(format!("{label}: {}", field.value))
                        .items_start()
                        .gap_2()
                        .pb(px(6.))
                        .border_b_1()
                        .border_color(theme.border)
                        .children(crate::app::shots_probe("detail-labels-row"))
                        .child(
                            div()
                                .w(px(DETAILS_LABEL_WIDTH))
                                .flex_shrink_0()
                                .text_size(type_size::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(label),
                        )
                        .child(self.detail_label_chips(row, cx).flex_1().min_w_0())
                        .into_any_element(),
                ),
                (DetailKind::Labels, _) => {}
                // The Note: the same tone dot as the table's Note cell, so
                // the line that explains the row keeps its severity here too.
                (DetailKind::Note, None) => {
                    let tone = self.noun(cx).note_presentation(row).tone;
                    let (dot, _) = crate::table::note_tone_colors(tone, theme);
                    rows.push(
                        h_flex()
                            .id(("detail-fact", ix))
                            .role(gpui::Role::Label)
                            .aria_value(field.value.clone())
                            .items_start()
                            .gap_1p5()
                            .pb(px(6.))
                            .border_b_1()
                            .border_color(theme.border)
                            .text_size(type_size::BODY)
                            .children(dot.map(|color| {
                                // Centred on the first line of a note that
                                // may wrap: (line height − dot) / 2.
                                crate::table::status_dot(color).mt(px(
                                    (crate::design::TABLE_TEXT_PX * 1.4
                                        - crate::design::STATUS_DOT)
                                        / 2.,
                                ))
                            }))
                            .child(
                                div().flex_1().min_w_0().child(SelectableText::new(
                                    (field_key.clone(), ix),
                                    field.value,
                                )),
                            )
                            .into_any_element(),
                    );
                }
                (_, None) => rows.push(
                    div()
                        .id(("detail-fact", ix))
                        .role(gpui::Role::Label)
                        .aria_value(field.value.clone())
                        .pb(px(6.))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(type_size::BODY)
                        .child(SelectableText::new((field_key.clone(), ix), field.value))
                        .into_any_element(),
                ),
                (_, Some(label)) => {
                    // The pages the value names (a failed check's run) as
                    // chips under the value, each opening in the browser.
                    let links = field.links;
                    use prmarmot_core::stack_order::{BASED_ON_LABEL, LOWER_LAYER_LABEL};
                    // The lower layer named first: a chip that selects it
                    // on the board, or a muted note when a filter hides it.
                    let reach = (!parent_named
                        && field.kind == DetailKind::Stack
                        && matches!(label, LOWER_LAYER_LABEL | BASED_ON_LABEL))
                    .then(|| parent.clone())
                    .flatten();
                    parent_named |= reach.is_some();
                    let reach = reach.map(|reach| {
                        let (id, number) = match reach {
                            ParentReach::OutsideFilter => {
                                return div()
                                    .text_size(type_size::SMALL)
                                    .text_color(theme.muted_foreground)
                                    .child(OUTSIDE_THIS_FILTER)
                                    .into_any_element();
                            }
                            ParentReach::Show { id, number } => (id, number),
                        };
                        let text = format!("Show {}{number}", self.noun(cx).prefix());
                        let tip = format!("Select {}{number} on the board", self.noun(cx).prefix());
                        label_chip(theme, crate::skin::glacier(cx), cx)
                            .id(("detail-reveal", ix))
                            .role(gpui::Role::Button)
                            .aria_label(tip.clone())
                            .cursor_pointer()
                            .text_color(theme.secondary_foreground)
                            .hover(|style| {
                                style
                                    .border_color(theme.muted_foreground)
                                    .text_color(theme.foreground)
                            })
                            .child(text)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reveal_pr(&id, window, cx)
                            }))
                            .into_any_element()
                    });
                    group.push(
                        h_flex()
                            .id(("detail-fact", ix))
                            .role(gpui::Role::Label)
                            .aria_value(format!("{label}: {}", field.value))
                            .items_start()
                            .gap_2()
                            .pb(px(6.))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .w(px(DETAILS_LABEL_WIDTH))
                                    .flex_shrink_0()
                                    .text_size(type_size::SMALL)
                                    .text_color(theme.muted_foreground)
                                    .child(label),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .text_size(type_size::BODY)
                                    .child(SelectableText::new(
                                        (field_key.clone(), ix),
                                        field.value,
                                    ))
                                    .when(!links.is_empty(), |value| {
                                        value.child(h_flex().flex_wrap().gap_1().children(
                                            links.into_iter().enumerate().map(|(lx, link)| {
                                                let tip = format!("Open the {} run", link.text);
                                                let url = link.url;
                                                label_chip(theme, crate::skin::glacier(cx), cx)
                                                    .id(("detail-link", ix * 64 + lx))
                                                    .role(gpui::Role::Link)
                                                    .aria_label(tip.clone())
                                                    .cursor_pointer()
                                                    .text_color(theme.secondary_foreground)
                                                    .hover(|style| {
                                                        style
                                                            .border_color(theme.muted_foreground)
                                                            .text_color(theme.foreground)
                                                    })
                                                    .child(format!("{} ↗", link.text))
                                                    .tooltip(move |window, cx| {
                                                        Tooltip::new(tip.clone()).build(window, cx)
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        crate::open::open_web_url(cx, &url);
                                                    })
                                            }),
                                        ))
                                    })
                                    .when_some(reach, |value, reach| {
                                        value.child(h_flex().child(reach))
                                    }),
                            )
                            .into_any_element(),
                    )
                }
            }
        }
        if columns {
            // The Note (unlabelled) stays above both groups.
            let people: Vec<AnyElement> = rows.drain(1.min(rows.len())..).collect();
            rows.push(
                h_flex()
                    .items_start()
                    .gap_6()
                    .child(v_flex().flex_1().min_w_0().gap_2().children(people))
                    .child(v_flex().flex_1().min_w_0().gap_2().children(health))
                    .into_any_element(),
            );
        }
        let mut closing = vec![prmarmot_core::detail::attention_line(
            state.is_changed(&row.id),
            state.is_watched(&row.id),
        )];
        closing.extend(state.snooze_description(&row.id));
        rows.extend(closing.into_iter().enumerate().map(|(ix, line)| {
            div()
                .id(("detail-closing", ix))
                .role(gpui::Role::Label)
                .aria_value(line.clone())
                .text_size(type_size::SMALL)
                .text_color(theme.muted_foreground)
                .child(line)
                .into_any_element()
        }));
        rows
    }

    /// Details at the bottom (`right` false: a 210 px pane, the facts as
    /// sentences) or on the right (a full-height panel, the facts as label and
    /// value rows). Both read core's `detail` module, so they say the same.
    pub(super) fn render_details(&self, right: bool, cx: &Context<Self>) -> impl IntoElement {
        let table = self.table.read(cx);
        let selected = table.selected_row().and_then(|ix| table.delegate().row(ix));
        let mode = self.state.read(cx).mode;
        let noun = self.noun(cx);
        let theme = cx.theme();
        // The right panel heads itself with the chips; the bottom bar only
        // when they fit whole beside the heading, else they are a row below.
        let chips_in_heading = right || self.detail_chips_in_bar;
        let field_rows: Vec<AnyElement> = selected
            .map(|row| {
                let mut rows = self.detail_field_rows(row, mode, !right, !chips_in_heading, cx);
                // Title, Note, then the description's first lines, then the
                // facts (design session, item 7).
                if let Some(preview) = self.render_description_preview(row, right, cx) {
                    rows.insert(1.min(rows.len()), preview);
                }
                rows
            })
            .unwrap_or_default();
        // The PR's title and its labels as chips, on one line when they fit;
        // a chip click filters by the label, as in the table. It heads the
        // right panel, and takes the place of "PR details" in the bottom pane
        // so the short pane keeps room for the facts.
        let heading = selected.map(|row| {
            // The title exactly as the provider has it (the board's column
            // shows the cleaned one).
            let title = format!(
                "{}{}  {}",
                noun.prefix(),
                row.number,
                super::overview::exact_title(row)
            );
            let name = div()
                .id(SharedString::from(format!("detail-heading-{}", row.id)))
                .role(gpui::Role::Heading)
                .aria_label(title.clone())
                .font_weight(FontWeight::SEMIBOLD);
            let name = if right {
                // Wrapped within the panel (design session, item 7), never
                // cut at its edge.
                name.min_w_0().max_w_full().child(SelectableText::new(
                    SharedString::from(format!("detail-title-{}", row.id)),
                    title,
                ))
            } else {
                // In the bar beside the buttons (Amp, hub 1555): the number
                // keeps its place, the title gives way with an ellipsis
                // before the buttons, and hover shows the whole heading.
                let tip = title.clone();
                name.relative()
                    .min_w_0()
                    .max_w_full()
                    .children(crate::app::shots_probe("detail-heading"))
                    // One run, cut from its end: the number leads it, so
                    // only the title's words give way, and the wide heading
                    // draws exactly as it did. Selectable only while whole;
                    // an elided heading is plain text (Copy → Copy title).
                    .child(div().min_w_0().truncate().map(|cut| {
                        if self.detail_title_whole {
                            cut.child(SelectableText::new(
                                SharedString::from(format!("detail-title-{}", row.id)),
                                title,
                            ))
                        } else {
                            cut.child(title)
                        }
                    }))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            };
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(name)
                .when(!row.labels.is_empty() && chips_in_heading, |heading| {
                    heading.child(self.detail_label_chips(row, cx))
                })
        });
        let (bar_heading, content_heading) = if right {
            (None, heading)
        } else {
            (heading, None)
        };
        v_flex()
            .map(|panel| {
                if right {
                    panel.w(px(DETAILS_PANEL_WIDTH)).h_full().border_l_1()
                } else {
                    // Glacier's wider padding and gaps (below) need the
                    // room back, or the fourth row is cut in half.
                    let height = if crate::skin::glacier(cx) { 228. } else { 210. };
                    panel.h(px(height)).border_t_1()
                }
            })
            .flex_shrink_0()
            .border_color(theme.border)
            .bg(theme.background)
            .relative()
            .children(crate::app::shots_probe("details-panel"))
            .px(px(16.))
            // Glacier: a touch more air inside the sheet.
            .map(|panel| {
                if crate::skin::glacier(cx) {
                    panel.py(px(12.)).gap(px(12.))
                } else {
                    panel.py(px(10.)).gap_2()
                }
            })
            .child({
                // In the side pane's 360 pt the actions never fit one row:
                // whole actions wrap into two short left-aligned rows, the
                // read actions together, then Copy / Open / Close (design
                // review, hub 1800 #1). The bottom bar keeps one row.
                let action = |key: &'static str, button: AnyElement| {
                    div()
                        .relative()
                        .flex_shrink_0()
                        .children(crate::app::shots_probe(key))
                        .child(button)
                        .into_any_element()
                };
                let mut reads: Vec<AnyElement> = Vec::new();
                let mut rest: Vec<AnyElement> = Vec::new();
                // Read changes: the reader for this one row (spec R1).
                if super::reader_target(
                    selected,
                    self.state.read(cx).transport.reads_changes(),
                    None,
                )
                .is_some()
                {
                    reads.push(action(
                        "detail-action-read",
                        crate::skin::quiet(Button::new("read-detail"), cx)
                            .small()
                            // A saved place reopens where you were (R37).
                            .label(
                                if selected
                                    .is_some_and(|row| self.state.read(cx).place(&row.id).is_some())
                                {
                                    crate::reader::places::CONTINUE_READING
                                } else {
                                    "Read changes"
                                },
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_reader(window, cx)),
                            )
                            .into_any_element(),
                    ));
                }
                // Read threads: the same reader at its first thread, on
                // unresolved-thread evidence only (spec R2).
                if super::threads_target(
                    selected,
                    self.state.read(cx).transport.reads_changes(),
                    None,
                )
                .is_some()
                {
                    reads.push(action(
                        "detail-action-threads",
                        crate::skin::quiet(Button::new("read-threads-detail"), cx)
                            .small()
                            .label("Read threads")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_threads(window, cx)),
                            )
                            .into_any_element(),
                    ));
                }
                if let Some(row) = selected {
                    // The menu reads the row when it opens, so a frame
                    // copies nothing for it.
                    let pr_id = row.id.clone();
                    let table = self.table.downgrade();
                    let view = cx.entity().downgrade();
                    rest.push(action(
                        "detail-action-copy",
                        crate::skin::quiet(Button::new("copy-detail"), cx)
                            .small()
                            .label("Copy")
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu, _, cx| {
                                let items = table
                                    .upgrade()
                                    .and_then(|table| {
                                        table.read(cx).delegate().row_by_id(&pr_id).map(|row| {
                                            crate::table::row_copy_items(row, mode, noun)
                                        })
                                    })
                                    .unwrap_or_default();
                                for (label, text) in items {
                                    let view = view.clone();
                                    menu = menu.item(PopupMenuItem::new(label).on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                text.clone(),
                                            ));
                                            let _ = view.update(cx, |this, cx| {
                                                this.show_feedback("Copied to clipboard", cx)
                                            });
                                        },
                                    ));
                                }
                                menu
                            })
                            .into_any_element(),
                    ));
                    let url = row.url.clone();
                    rest.push(action(
                        "detail-action-open",
                        crate::skin::quiet(Button::new("open-detail"), cx)
                            .small()
                            .label(format!(
                                "Open on {}",
                                self.state.read(cx).transport.display_name()
                            ))
                            .on_click(move |_, _, cx| {
                                crate::open::open_web_url(cx, &url);
                            })
                            .into_any_element(),
                    ));
                }
                rest.push(action(
                    "detail-action-close",
                    crate::skin::quiet(Button::new("close-details"), cx)
                        .small()
                        .label("Close · Esc")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_details_open(false, cx);
                            this.table.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                ));
                let title = div().flex_1().min_w_0().relative().map(|title| {
                    let title = title.children(crate::app::shots_probe("detail-bar-title"));
                    // The slot's width for the next frame's chip fit; a
                    // change redraws once.
                    let room = self.detail_bar_room.clone();
                    let view = cx.entity().downgrade();
                    let title = title.when(!right, |title| {
                        title.child(
                            gpui::canvas(
                                move |bounds, _, cx| {
                                    let now = f32::from(bounds.size.width);
                                    if room.get().is_none_or(|was| (was - now).abs() > 0.5) {
                                        room.set(Some(now));
                                        cx.defer(move |cx| {
                                            let _ = view.update(cx, |_, cx| cx.notify());
                                        });
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                    });
                    match bar_heading {
                        Some(heading) => title.child(heading),
                        None if !right => title
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(noun.choose("PR details", "MR details")),
                        None => title,
                    }
                });
                if right {
                    v_flex()
                        .gap_1()
                        .when(!reads.is_empty(), |rows| {
                            rows.child(h_flex().flex_wrap().gap_2().children(reads))
                        })
                        .child(h_flex().flex_wrap().gap_2().children(rest))
                        .into_any_element()
                } else {
                    h_flex()
                        .gap_2()
                        .child(title)
                        .children(reads)
                        .children(rest)
                        .into_any_element()
                }
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            // Keyed by the PR: each one opens scrolled to its
                            // top rather than where the previous one was left.
                            .id(SharedString::from(format!(
                                "pr-details-{}",
                                selected.map_or("", |row| row.id.as_str())
                            )))
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.details_scroll)
                            .gap_2()
                            .map(|content| match selected {
                                Some(_) => content.children(content_heading).children(field_rows),
                                None => content.child(noun.choose(
                                    "Select a PR to inspect its details.",
                                    "Select an MR to inspect its details.",
                                )),
                            }),
                    )
                    // When the fields go on below the pane, a fade of the
                    // pane's own colour over the last line says so; the
                    // scrollbar is still, so a cut line read as broken
                    // (critique 2026-10-21). The range is the last frame's,
                    // which is fine: the fields change with the selection.
                    .when(self.details_scroll.max_offset().y > px(0.), |pane| {
                        pane.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(18.))
                                .bg(gpui::linear_gradient(
                                    180.,
                                    gpui::linear_color_stop(theme.background.opacity(0.), 0.),
                                    gpui::linear_color_stop(theme.background, 1.),
                                )),
                        )
                    }),
            )
    }
}

/// Requested reviewers where the provider cannot see them: which provider
/// it is, rather than "this provider".
pub(crate) fn name_unavailable_requests(
    fields: &mut [prmarmot_core::detail::DetailField],
    row: &BoardRow,
    provider: &str,
) {
    if row.capabilities.reviewer_requests {
        return;
    }
    for field in fields {
        if field.kind == prmarmot_core::detail::DetailKind::RequestedReviewers {
            field.value = format!("unavailable from {provider}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prmarmot_core::board::{Category, StackInfo};

    /// Design ruling (2026-12-11): "Requested reviewers: unavailable from
    /// Pushin" in Details; GitHub's reviewers are unchanged.
    #[test]
    fn details_name_the_provider_that_cannot_see_reviewer_requests() {
        use prmarmot_core::detail::DetailKind;
        let requested = |row: &BoardRow, provider| {
            let mut fields =
                RequestNoun::Pull.detail_fields(row, Mode::Review, chrono::Utc::now(), 0);
            name_unavailable_requests(&mut fields, row, provider);
            fields
                .into_iter()
                .find(|f| f.kind == DetailKind::RequestedReviewers)
                .map(|f| (f.label, f.value))
        };
        let blind = BoardRow {
            capabilities: prmarmot_core::provider::Capabilities::PUSHIN,
            ..layer(5, 1)
        };
        assert_eq!(
            requested(&blind, "Pushin"),
            Some((
                Some("Requested reviewers"),
                "unavailable from Pushin".to_owned()
            ))
        );
        let github = BoardRow {
            requested: vec!["sam".into()],
            ..layer(5, 1)
        };
        assert_eq!(
            requested(&github, prmarmot_core::provider::GITHUB_NAME),
            Some((Some("Requested reviewers"), "sam".to_owned()))
        );
    }
    use prmarmot_core::stack_order::{stack_orders, StackOrder};

    fn layer(number: u64, position: u64) -> BoardRow {
        BoardRow {
            id: format!("PR_{number}"),
            repo: "acme/widgets".into(),
            number,
            category: Category::Await,
            stack: Some(StackInfo {
                number: 7,
                size: 2,
                base_ref_name: "main".into(),
                position: Some(position),
                branch: None,
            }),
            ..Default::default()
        }
    }

    fn upper_order(loaded: &[BoardRow]) -> StackOrder {
        stack_orders(loaded, Mode::Authored, |_| false)[1].clone()
    }

    #[test]
    fn label_chips_stay_in_the_bar_only_beside_a_whole_heading() {
        // Before the first layout, as before: in the bar.
        assert!(chips_fit_bar(None, 900., &[60.], 12., 4.));
        // No labels: nothing to move.
        assert!(chips_fit_bar(Some(100.), 900., &[], 12., 4.));
        // 300 + 12 + (50 + 4 + 60) = 426.
        assert!(chips_fit_bar(Some(426.), 300., &[50., 60.], 12., 4.));
        assert!(!chips_fit_bar(Some(425.), 300., &[50., 60.], 12., 4.));
    }

    #[test]
    fn a_shown_lower_layer_is_offered_as_show() {
        let loaded = [layer(41, 1), layer(43, 2)];
        let order = upper_order(&loaded);
        assert_eq!(
            parent_reach(&loaded[1], &order, &loaded, |_| true),
            Some(ParentReach::Show {
                id: "PR_41".into(),
                number: 41
            })
        );
    }

    #[test]
    fn a_filtered_out_lower_layer_reads_outside_this_filter() {
        let loaded = [layer(41, 1), layer(43, 2)];
        let order = upper_order(&loaded);
        assert_eq!(
            parent_reach(&loaded[1], &order, &loaded, |id| id != "PR_41"),
            Some(ParentReach::OutsideFilter)
        );
        assert_eq!(OUTSIDE_THIS_FILTER, "Outside this filter");
        // Nothing named, nothing offered.
        assert_eq!(
            parent_reach(&loaded[0], &StackOrder::default(), &loaded, |_| true),
            None
        );
    }
}
