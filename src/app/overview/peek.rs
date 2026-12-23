//! A description over the live diff. Only the sheet scrolls; the reader
//! stays mounted, even when it was opened over a different PR's Overview.

use super::*;
use gpui_component::dialog::DialogEntrance;

struct DescriptionSheet {
    root: Entity<RootView>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    reference: String,
    url: String,
}

impl RootView {
    pub(crate) fn show_reader_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.description_at(ScrollHandle::new(), window, cx);
    }

    pub(in crate::app) fn description_at(
        &mut self,
        scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) || !self.reads_descriptions(cx) {
            return;
        }
        let Some((reader, _)) = &self.reader else {
            return;
        };
        // The kit clears gutter selections when focus moves into a dialog.
        // Restore only on the same diff, never on a replacement after reload.
        let selection = reader.read(cx).diff_state().and_then(|diff| {
            let lines = diff.upgrade()?.read(cx).selected_lines()?;
            Some((diff, lines))
        });
        let target = reader.read(cx).target();
        let reference = format!("{}{}{}", target.repo, self.noun(cx).prefix(), target.number);
        let url = target.url.clone();
        let same_pr = self
            .overview
            .as_ref()
            .is_some_and(|page| page.row.repo == target.repo && page.row.number == target.number);
        let source = self.body_source(target.repo.clone(), target.number, cx);
        self.media
            .update(cx, |media, cx| media.open_sheet(same_pr, source, cx));
        let root = cx.entity();
        let sheet = cx.new(|cx| {
            // Loads, including a delayed or retried read, belong to the window.
            cx.observe(&root, |_, _, cx| cx.notify()).detach();
            cx.observe(&self.media, |_, _, cx| cx.notify()).detach();
            DescriptionSheet {
                root,
                focus: cx.focus_handle().tab_stop(true),
                scroll: scroll.clone(),
                reference,
                url,
            }
        });
        let focus = self.return_focus(cx);
        let view = cx.weak_entity();
        let id = window.open_dialog(cx, move |dialog, _, _| {
            let focus = focus.clone();
            let view = view.clone();
            let selection = selection.clone();
            dialog
                .title(description::DESCRIPTION)
                .entrance(DialogEntrance::None)
                .w(px(READING_COLUMN + 48.))
                .close_button(false)
                // Leave Return to the focused picture or button instead of
                // confirming the dialog. Handle Escape alongside i below.
                .keyboard(false)
                .child(sheet.clone())
                .on_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if this.reader_description.take().is_some() {
                            this.media
                                .update(cx, |media, cx| media.close_sheet(window, cx));
                            this.refresh_description(false, cx);
                        }
                    });
                    focus.focus(window, cx);
                    if let Some((diff, lines)) = selection.clone() {
                        window.defer(cx, move |window, cx| {
                            if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
                                return;
                            }
                            // Switching back to the window scope clears selection
                            // once more. Do it before restoring the gutter range.
                            gpui_base::TextSelection::activate_scope(
                                Default::default(),
                                window,
                                cx,
                            );
                            let _ = diff.update(cx, |state, cx| {
                                state.set_selected_lines(Some(lines), cx);
                            });
                        });
                    }
                })
        });
        self.reader_description = Some((id, scroll));
        self.refresh_description(true, cx);
    }

    /// An account change can close the reader while the sheet is still up.
    /// Closing by ID skips on_close, so discard the sheet's permissions here
    /// before restoring the overview. The departing diff needs no focus back.
    pub(in crate::app) fn leave_reader_description(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((id, _)) = self.reader_description.take() {
            window.close_dialog_by_id(id, cx);
            self.media
                .update(cx, |media, cx| media.close_sheet(window, cx));
        }
        self.media.update(cx, |media, _| media.leave_reader(window));
    }
}

impl Render for DescriptionSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.root.read(cx);
        let provider = root.state.read(cx).transport.display_name();
        let descriptions = &root.descriptions;
        let shown = descriptions.loads.shown_at(descriptions.peek(cx));
        let line = match &shown {
            // Waiting for the one in-flight request or the request budget.
            Shown::Idle => Some(description::LOADING.to_owned()),
            _ => description::standing_line(&shown, provider),
        };
        let pictures = crate::reader::media::Pictures {
            cache: root.media.clone(),
            provider: provider.into(),
            scroll: self.scroll.clone(),
            #[cfg(target_os = "macos")]
            page_focus: self.focus.clone(),
            in_sheet: true,
            rows: Default::default(),
            page: Default::default(),
        };
        let body = match &shown {
            Shown::Ready(found) | Shown::Outdated { found, .. } | Shown::Updating { found, .. } => {
                Some(crate::reader::media::with_pictures(&pictures, || {
                    render_description(&self.reference, found, provider, cx)
                }))
            }
            _ => None,
        };
        let retry = matches!(shown, Shown::Failed { .. } | Shown::Outdated { .. });
        let url = self.url.clone();
        let scroll = self.scroll.clone();
        #[cfg(all(test, feature = "shots"))]
        chrome::SHOTS_SHEET_SCROLL.with_borrow_mut(|slot| *slot = Some(scroll.clone()));
        let notices = root.reading_notices(self.root.downgrade(), cx);
        let media = root.media.clone();
        #[cfg(target_os = "macos")]
        media.update(cx, |media, cx| media.check_video_drawn(cx));
        let page = v_flex()
            .id("reader-description-body")
            // Enter should not launch the browser when the sheet first opens.
            .track_focus(&self.focus)
            .role(gpui::Role::ScrollView)
            .aria_label(format!("{} {}", self.reference, description::DESCRIPTION))
            .track_scroll(&scroll)
            .overflow_y_scroll()
            .map(|page| crate::reader::media::watch_scroll(page, &media))
            .min_h_0()
            .pr(px(14.))
            .gap_2()
            .when_some(line, |page, line| {
                page.child(div().text_color(cx.theme().muted_foreground).child(line))
            })
            .children(body);
        v_flex()
            .on_key_down(move |event, window, cx| {
                let key = &event.keystroke;
                if matches!(key.key.as_str(), "i" | "escape") && !key.modifiers.modified() {
                    cx.stop_propagation();
                    if !event.is_held {
                        #[cfg(target_os = "macos")]
                        if key.key == "escape"
                            && media.update(cx, |m, cx| m.close_video(window, cx))
                        {
                            return;
                        }
                        window.dispatch_action(Box::new(gpui_base::actions::Cancel), cx);
                    }
                } else if chrome::sheet_scroll_key(&scroll, key) {
                    cx.stop_propagation();
                    window.refresh();
                }
            })
            .child(
                v_flex()
                    .max_h((window.viewport_size().height - px(180.)).min(px(640.)))
                    .children(notices)
                    .child(
                        v_flex()
                            .relative()
                            .min_h_0()
                            .child(pictures.anchor())
                            .child(page)
                            .child(chrome::sheet_scrollbar(&self.scroll, cx)),
                    )
                    .children(pictures.notice(cx)),
            )
            .child(
                h_flex()
                    .mt_3()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(type_size::SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child(self.reference.clone()),
                    )
                    .when(retry, |footer| {
                        footer.child(
                            crate::skin::quiet(Button::new("retry-description"), cx)
                                .label(description::TRY_AGAIN)
                                .children(crate::app::shots_probe("retry-description"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.root.update(cx, |app, cx| app.retry_description(cx));
                                })),
                        )
                    })
                    .child(
                        Button::new("description-browser")
                            .ghost()
                            .label(prmarmot_core::reader::copy::OPEN_IN_BROWSER)
                            .on_click(move |_, _, cx| {
                                crate::open::open_web_url(cx, &url);
                            }),
                    )
                    .child(
                        crate::skin::quiet(Button::new("description-done"), cx)
                            .label("Done")
                            .children(crate::app::shots_probe("description-done"))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(gpui_base::actions::Cancel), cx);
                            }),
                    ),
            )
    }
}
