//! The window's chrome around the board: the tools bar, the header with its
//! counts, the footer, the search box and the shortcuts sheet.

use super::*;
use prmarmot_core::board::FetchStep;

/// The visible count belongs to the current board, even when the incoming
/// search is further ahead. Its progress is a separate detail.
fn loading_labels(
    noun: RequestNoun,
    age: Option<i64>,
    visible: bool,
    loaded: usize,
    total: Option<u64>,
    step: Option<FetchStep>,
) -> Option<(String, String)> {
    let request = noun.short();
    if let Some(age) = age {
        let saved = format!("Saved {}", relative(age));
        let short = format!("{saved} · Updating…");
        let full = if visible {
            format!("{saved} · You can open {request}s while we update.")
        } else {
            short.clone()
        };
        return Some((full, short));
    }
    if loaded == 0 {
        return None;
    }
    let action = match step? {
        FetchStep::MorePages { .. } => "Loading more…",
        FetchStep::Turns => "Checking open threads…",
        FetchStep::ReviewAvailable => "Checking available reviews (2 of 2)…",
        FetchStep::ReviewRequested | FetchStep::Search => return None,
    };
    let count = match total {
        Some(n) if n > loaded as u64 => format!("{loaded} of {n} {request}s"),
        _ if loaded == 1 => format!("1 {request}"),
        _ => format!("{loaded} {request}s"),
    };
    Some((
        format!("{count} loaded · {action}"),
        format!("{loaded} loaded · {action}"),
    ))
}

impl RootView {
    pub(super) fn render_tools(&self, window: &mut Window, cx: &Context<Self>) -> impl IntoElement {
        let fit = self.fit_tools(window, cx);
        let compact = fit.compact;
        #[cfg(all(test, feature = "shots"))]
        SHOTS_TOOLS.with(|slot| *slot.borrow_mut() = Some(fit));
        let state = self.state.read(cx);
        let noun = self.noun(cx);
        // The pill and the Snoozed header's chevron are one switch.
        let snoozed_shown = !self.collapsed_here(state).contains(&SectionKind::Snoozed);
        let offers = self.offers(cx);
        let sort = self.sort_here(state);
        let current_repo = state.scope.repository();
        let pinned = self
            .pinned_repos
            .iter()
            .any(|pin| current_repo.is_some_and(|repo| pin.eq_ignore_ascii_case(repo)));
        let glacier = crate::skin::glacier(cx);
        h_flex()
            .px(px(16.))
            .py(px(6.))
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            // The app root paints Glacier's chrome once, including its tint.
            .when(!self.search_open && !compact, |bar| {
                bar.child(
                    h_flex()
                        .id("pinned-repos")
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .gap_2()
                        .when(self.pinned_repos.is_empty(), |pins| {
                            pins.child(
                                div()
                                    .text_size(type_size::SMALL)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(self.picker_words(cx).frequent),
                            )
                        })
                        .children(self.pinned_repos.iter().enumerate().map(|(ix, repo)| {
                            let target = repo.clone();
                            let current = current_repo
                                .is_some_and(|current| repo.eq_ignore_ascii_case(current));
                            Button::new(("pinned-repo", ix))
                                .small()
                                // A child element, not a label: name it.
                                .accessibility_label(repo.clone())
                                .child(div().max_w(px(160.)).truncate().child(repo.clone()))
                                // Ghosts, the current repository in the one
                                // "on" recipe (both skins since the
                                // 2026-10-21 critique).
                                .map(|button| crate::skin::on_control(button, current, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_scope(BoardScope::Repository(target.clone()), cx);
                                    this.repo_select.update(cx, |select, cx| {
                                        select.set_selected_value(&target, window, cx);
                                    });
                                    this.table.focus_handle(cx).focus(window, cx);
                                }))
                        })),
                )
                // With all repositories there is nothing to pin, so the
                // toggle is not drawn rather than drawn disabled (critique
                // 2026-10-21: an empty grey box in the toolbar).
                .when(current_repo.is_some(), |bar| {
                    bar.child(
                        Button::new("pin-current")
                            .small()
                            .toggled(pinned)
                            // A toggle in the "on" recipe, with its mark.
                            .map(|button| {
                                crate::skin::on_control(button, pinned, cx)
                                    .accessibility_label(if pinned { "Pinned" } else { "Pin" })
                                    .child(
                                        h_flex()
                                            .gap_1p5()
                                            .items_center()
                                            .when(pinned, |row| {
                                                row.child(
                                                    div().text_size(type_size::CAPTION).child("✓"),
                                                )
                                            })
                                            .child(if pinned { "Pinned" } else { "Pin" }),
                                    )
                            })
                            .tooltip(if pinned {
                                self.picker_words(cx).unpin_this.to_owned()
                            } else if self.pinned_repos.len() >= crate::config::MAX_PINNED_REPOS {
                                self.picker_words(cx).pin_limit()
                            } else {
                                self.picker_words(cx).pin_this.to_owned()
                            })
                            .disabled(
                                !pinned
                                    && self.pinned_repos.len() >= crate::config::MAX_PINNED_REPOS,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_pin(cx);
                                this.table.focus_handle(cx).focus(window, cx);
                            })),
                    )
                })
            })
            .when(!self.search_open, |bar| {
                bar.child(
                    Button::new("open-search")
                        .small()
                        // The key as a keycap beside the word, in both skins
                        // (one keycap everywhere, 2026-10-21).
                        .when(glacier, |button| button.outline())
                        .child(hinted_label("Search", "/", cx))
                        .accessibility_label("Search")
                        .map(|button| crate::skin::quiet(button, cx))
                        .tooltip(search_tooltip(
                            noun,
                            state.mode == Mode::AllOpen,
                            if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" },
                        ))
                        .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                )
            })
            .when(self.search_open, |bar| {
                bar.child(self.render_search_box(fit.search, cx))
            })
            // Save filter… at the search's trailing edge, while it filters
            // by something; the bookmark alone where the row is tight.
            .when(self.search_can_be_saved(), |bar| {
                bar.child(save_filter_button(compact || !self.save_labelled.get(), cx))
            })
            // Open PR…'s pointer route, beside Search and apart from what it
            // filters (hub 1411, Task 4). Typing here never fetches; the
            // text only prefills the sheet when it already names a PR.
            .when(self.search_open && self.opens_links(cx), |bar| {
                bar.child(
                    // The short name on the button (900 pt keeps the quick
                    // filters in view); the full sentence is its tooltip
                    // (hub 1467). The kit's Button takes no separate
                    // accessible name, so it is announced as Open PR…, the
                    // menu item's name.
                    Button::new("open-pr-route")
                        .xsmall()
                        .ghost()
                        .label(prmarmot_core::reader::copy::open_request(noun))
                        .tooltip(prmarmot_core::reader::copy::open_request_route(noun))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_pr_route(window, cx)),
                        ),
                )
            })
            .when(
                self.filtering() || self.changed_only || self.needs_you_only,
                |bar| {
                bar.child(
                    div()
                        .text_size(type_size::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} of {} loaded",
                            self.visible_count,
                            state.rows.len()
                        )),
                )
            })
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .bg(cx.theme().border),
            )
            // The Needs you filter is the header's "N need you" itself
            // (`needs_you_control`): one number in the chrome, not three.
            .child(
                view_toggle(
                    "changed-filter",
                    "Changed",
                    self.counts.changed,
                    self.changed_only,
                    Some(cx.theme().link),
                    cx,
                )
                .tooltip(noun.changed_toggle_tooltip(
                    self.changed_only,
                    self.counts.changed,
                ))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.changed_only = !this.changed_only;
                    this.sync_table(cx);
                    this.table.focus_handle(cx).focus(window, cx);
                })),
            )
            // Compact (Amp, hub 1562 3b–3d): Stale, Agents and Approved under
            // Filters, the orders under Sort, and Snoozed's own chevron.
            .when(compact, |bar| {
                bar.child(self.render_filters_menu(cx))
                    .child(self.render_sort_menu(fit.sort_named, cx))
            })
            .when(!compact && offers.stale, |bar| bar.child({
                crate::app::shots_drawn("stale-filter");
                let stale_on = self.stale_filtering();
                view_toggle(
                    "stale-filter",
                    STALE_TOGGLE_LABEL,
                    self.counts.stale,
                    stale_on,
                    None,
                    cx,
                )
                .tooltip(noun.stale_toggle_tooltip(
                    stale_on,
                    self.counts.stale,
                    state.config.stale_after_days,
                ))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_stale_filter(window, cx);
                }))
            }))
            .when(!compact && offers.agents, |bar| bar.child({
                crate::app::shots_drawn("agent-filter");
                let agent_on = self.agent_filtering();
                view_toggle(
                    "agent-filter",
                    AGENT_TOGGLE_LABEL,
                    self.counts.agent,
                    agent_on,
                    None,
                    cx,
                )
                .tooltip(self.agent_tooltip(offers, noun))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_agent_filter(window, cx);
                }))
            }))
            .when(!compact, |bar| bar.child({
                let approved_on = self.approved_filtering();
                view_toggle(
                    "approved-filter",
                    APPROVED_TOGGLE_LABEL,
                    self.counts.approved,
                    approved_on,
                    None,
                    cx,
                )
                .tooltip(noun.approved_toggle_tooltip(approved_on, self.counts.approved))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_approved_filter(window, cx);
                }))
            }))
            // Saved filters, in saved order: the whole search, not one chip.
            .when(!compact, |bar| {
                bar.children(
                    self.saved_buttons(cx)
                        .into_iter()
                        .map(|button| saved_filter_button(button, cx)),
                )
            })
            .when(!compact, |bar| bar.child(
                view_toggle(
                    "snoozed-toggle",
                    "Snoozed",
                    self.counts.snoozed,
                    snoozed_shown,
                    None,
                    cx,
                )
                .tooltip(noun.snoozed_toggle_tooltip(snoozed_shown, self.counts.snoozed))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_section(SectionKind::Snoozed, cx);
                    this.table.focus_handle(cx).focus(window, cx);
                })),
            ))
            .when(!compact, |bar| bar.child(
                view_toggle(
                    "recent-first",
                    RECENT_FIRST_TOGGLE_LABEL,
                    0,
                    sort == Sort::Updated,
                    None,
                    cx,
                )
                .tooltip(noun.recent_first_toggle_tooltip(sort == Sort::Updated))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_sort(Sort::Updated, cx);
                    this.table.focus_handle(cx).focus(window, cx);
                })),
            ))
            .when(state.mode == Mode::Review && !compact && offers.smallest, |bar| {
                crate::app::shots_drawn("smallest-first");
                bar.child(
                    view_toggle(
                        "smallest-first",
                        SMALLEST_FIRST,
                        0,
                        sort == Sort::Smallest,
                        None,
                        cx,
                    )
                    .tooltip(if sort == Sort::Smallest {
                        "Listing the smallest changes first. Click to list the longest wait first."
                    } else {
                        "List requested and available reviews by size: Small, then Medium, then Large"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sort(Sort::Smallest, cx);
                        this.table.focus_handle(cx).focus(window, cx);
                    })),
                )
            })
            .when(self.search_open || compact, |bar| bar.child(div().flex_1()))
            .when(state.truncated, |bar| {
                bar.child(
                    Button::new("load-more")
                        .small()
                        .map(|button| {
                            if crate::skin::glacier(cx) {
                                button.ghost()
                            } else {
                                crate::skin::quiet(button, cx)
                            }
                        })
                        .label(if state.syncing() {
                            "Loading…"
                        } else if state.backoff_remaining().is_some() {
                            "Paused"
                        } else if state.can_load_more() {
                            "Load more"
                        } else if state.page_limit_reached() {
                            "Page limit reached"
                        } else {
                            "Refresh to retry"
                        })
                        .disabled(!state.can_load_more())
                        .tooltip(REFRESH_NOTE)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.state.update(cx, |state, cx| state.load_more(cx));
                            this.table.focus_handle(cx).focus(window, cx);
                        })),
                )
            })
            // Details changes the layout, not the rows: set apart from the
            // filters.
            .child(
                div()
                    .w(px(1.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .bg(cx.theme().border),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .children(crate::app::shots_probe("tools-details"))
                    .child(
                Button::new("show-details")
                    .small()
                    .when(glacier, |button| button.outline())
                    .map(|button| {
                        if self.details_open {
                            button.label("Hide details")
                        } else {
                            button
                                .child(hinted_label("Details", "Space", cx))
                                .accessibility_label("Details")
                        }
                    })
                    .map(|button| crate::skin::quiet(button, cx))
                    .disabled(self.visible_count == 0)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_details(window, cx);
                    })),
                    ),
            )
    }

    /// Draw on the visible surface, including a restored Description sheet.
    pub(super) fn reading_notices(
        &self,
        root: gpui::WeakEntity<Self>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let done = self
            .done_notice
            .as_ref()
            .map(|notice| (notice.text.clone(), false));
        let pending = self.pending_link().map(|text| (text.into(), true));
        done.into_iter()
            .chain(pending)
            .map(|(text, offer)| {
                let (id, action, dismiss, label) = if offer {
                    (
                        "pending-link",
                        "pending-link-open",
                        "pending-link-dismiss",
                        "Open",
                    )
                } else {
                    (
                        "board-done-notice",
                        "board-done-undo",
                        "board-done-dismiss",
                        prmarmot_core::reader::copy::UNDO,
                    )
                };
                let accept = root.clone();
                let dismiss_root = root.clone();
                h_flex()
                    .id(id)
                    .role(gpui::Role::Status)
                    .aria_label(text.clone())
                    .flex_shrink_0()
                    .px(px(crate::design::HEADER_PAD_X))
                    .py_1()
                    .gap_2()
                    .bg(theme.muted)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .relative()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .text_size(type_size::SMALL)
                            .text_color(theme.foreground)
                            .child(text)
                            .when(!offer, |line| line.children(shots_probe("board-done-text"))),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(Button::new(action).small().ghost().label(label).on_click(
                                move |_, window, cx| {
                                    let _ = accept.update(cx, |this, cx| {
                                        if offer {
                                            this.answer_link(true, window, cx);
                                        } else {
                                            this.undo_done_reading(cx);
                                        }
                                    });
                                },
                            ))
                            .children(shots_probe(action)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(dismiss)
                            .small()
                            .ghost()
                            .label(prmarmot_core::reader::copy::DISMISS)
                            .children(shots_probe(dismiss))
                            .on_click(move |_, window, cx| {
                                let _ = dismiss_root.update(cx, |this, cx| {
                                    if offer {
                                        this.answer_link(false, window, cx);
                                    } else {
                                        this.done_notice = None;
                                        cx.notify();
                                    }
                                });
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn render_freshness_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let state = self.state.read(cx);
        if state.setup != SetupStatus::Ready {
            return None;
        }
        let age = (Local::now() - state.last_synced?).num_seconds();
        let mut title =
            prmarmot_core::status::stale_board_notice(Some(age), self.refresh.as_secs())?;
        let paused = state.pause_text();
        let syncing = state.syncing();
        let can_refresh = !syncing && paused.is_none();
        let progress = if syncing {
            RefreshProgress::Syncing
        } else if let Some(paused) = paused.as_deref() {
            RefreshProgress::Paused(paused)
        } else if state.error.is_some() {
            RefreshProgress::Failed {
                retry_in_secs: state.retry_remaining(),
            }
        } else {
            RefreshProgress::Idle
        };
        let noun = self.noun(cx);
        let provider = state.transport.display_name();
        let message = if syncing && self.visible_count > 0 {
            let request = noun.short();
            title = format!("Showing saved {request}s · synced {}", relative(age));
            format!("You can open these {request}s while {provider} updates. Some may have changed or merged.")
        } else {
            noun.stale_board_detail(provider, progress)
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .id("board-freshness-notice")
                .role(gpui::Role::Status)
                .aria_label(format!("{title}. {message}"))
                .flex_shrink_0()
                .px(px(crate::design::HEADER_PAD_X))
                .py_2()
                .gap_3()
                .border_l(px(3.))
                .border_color(theme.warning)
                .bg(theme.muted)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_size(type_size::BODY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(type_size::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(message),
                        ),
                )
                .when(can_refresh, |notice| {
                    notice.child(
                        Button::new("refresh-older-data")
                            .small()
                            .label(REFRESH_NOW_LABEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.refresh(cx));
                            })),
                    )
                }),
        )
    }

    /// The header's row, and the quiet line below it that holds the sync
    /// age and budget when the row has no room left for them.
    pub(super) fn render_header(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> (impl IntoElement, Option<gpui::AnyElement>) {
        let state = self.state.read(cx);
        let noun = self.noun(cx);
        let words = self.picker_words(cx);
        let theme = cx.theme();
        let awaits = state.awaits_repository();
        // Just the total: the section headers already carry the per-category
        // breakdown, so repeating "N need action · N awaiting…" here is
        // redundant and truncates at narrow widths (design review). This frees
        // titlebar room. "Loaded", not "shown": search, Changed, and a
        // collapsed Snoozed group hide rows; the tools bar says how many.
        let header_counts = HeaderCounts {
            loaded: state.rows.len(),
            truncated: state.truncated,
            mode: state.mode,
            all_repos: state.scope.is_all(),
            need_you: self.counts.needs_you,
            badge: state.badge_count,
            badge_complete: state.badge_coverage_complete,
            followed: self.counts.followed,
            tracked_loaded: state.tracked_loaded,
            tracked_total: state.tracked_total,
            total: state.total,
            filtered: !state.rows_filter.is_empty(),
        };
        let (counts, counts_tip) = noun.header_counts_for(
            &header_counts,
            BadgeName::Dock,
            state.transport.display_name(),
            state.pagination_can_load_more(),
        );
        // Status priority: a hard error wins; then a rate-limit back-off (so a
        // switch into a paused window shows "paused", not a permanent
        // "Loading…"); otherwise the queue-specific sync line. Static text only
        // — a spinner would defeat the idle-GPU half of the spike gate.
        let github =
            self.onboarding.read(cx).provider() == prmarmot_local::config::ProviderKind::Github;
        // The queue's sync age is kept whole (Amp, hub 1549 E); an error,
        // a pause or progress may be long and still shortens.
        let mut sync_age = false;
        // A failure or a pause also has a whole short state for when its
        // sentence has no room (Amp, hub 1562 1c).
        let mut short_state: Option<String> = None;
        let age = state.last_synced.map(|t| (Local::now() - t).num_seconds());
        let stale =
            prmarmot_core::status::stale_board_notice(age, self.refresh.as_secs()).is_some();
        let mut detail = None;
        let mut invite = false;
        let (status_text, status_color) = if state.setup == SetupStatus::Checking {
            (
                if github {
                    "Checking GitHub CLI…"
                } else {
                    "Checking sign-in…"
                }
                .to_owned(),
                theme.muted_foreground,
            )
        } else if state.setup != SetupStatus::Ready {
            (
                if github {
                    "GitHub setup required"
                } else {
                    "Setup required"
                }
                .to_owned(),
                theme.warning,
            )
        } else if state.awaits_repository() {
            // Nothing was asked, so nothing failed, waits or is synced.
            (String::new(), theme.muted_foreground)
        } else if let Some(err) = state.error_text() {
            short_state = Some(prmarmot_core::status::REFRESH_FAILED_SHORT.to_owned());
            (err, theme.danger)
        } else if let Some(paused) = state.pause_text() {
            short_state = state
                .backoff_remaining()
                .map(prmarmot_core::status::paused_short_text);
            (paused, theme.warning)
        } else if state.syncing() {
            let progress = state.fetch_progress_text();
            let labels = loading_labels(
                noun,
                age,
                self.visible_count > 0 && !stale,
                state.rows.len(),
                state.total,
                state.fetch_step(),
            );
            let text = if let Some((wide, compact)) = labels {
                sync_age = true;
                invite = age.is_some() && self.visible_count > 0 && !stale;
                short_state = Some(compact);
                detail = progress;
                wide
            } else {
                progress.unwrap_or_else(|| {
                    noun.queue_loading_text(state.mode, state.scope.is_all())
                        .to_owned()
                })
            };
            (text, theme.muted_foreground)
        } else {
            sync_age = true;
            (
                age.map_or_else(
                    || {
                        noun.queue_loading_text(state.mode, state.scope.is_all())
                            .to_owned()
                    },
                    |secs| format!("Synced {}", relative(secs)),
                ),
                theme.muted_foreground,
            )
        };
        let prefix = if short_state.is_some() && !sync_age {
            if state.showing_preview() {
                Some("Partial results".to_owned())
            } else {
                age.map(|secs| format!("Saved {}", relative(secs)))
            }
        } else {
            None
        };
        let status_text = if let Some(prefix) = prefix {
            sync_age = true;
            short_state = short_state.map(|text| format!("{prefix} · {text}"));
            format!("{prefix} · {status_text}")
        } else {
            status_text
        };
        // Under a tenth of the budget left, the readout turns the
        // warning colour well before fetching pauses at the reserve.
        let budget = state.rate.as_ref().map(|r| {
            let tip = if github {
                prmarmot_core::status::api_budget_tooltip(r.remaining, r.limit)
            } else {
                format!(
                    "{} API requests remaining in the current window. Resets at {}.",
                    state.transport.display_name(),
                    r.reset_at
                )
            };
            div()
                .id("api-budget")
                .flex_shrink_0()
                .when(r.is_low(), |this| this.text_color(theme.warning))
                .child(r.label())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        });
        // The queue is a primary scope, not a hidden preference. A compact
        // toolbar tab view keeps every choice visible and the selected state
        // persistent (Apple HIG); equal widths prevent any queue from
        // appearing subordinate. Keyboard 1/2/3 and v remain accelerators.
        // All open needs one repository, so with all of them it stays in
        // place, disabled, and says why on hover rather than disappearing.
        // What the count line needs, segment by segment, measured as drawn:
        // the words at BODY, the capsule at SMALL (semibold when lit) with
        // its padding and, while on, its check mark.
        let style = window.text_style();
        let measure = |text: &str, size: Pixels, weight: FontWeight| -> f32 {
            let mut run_style = style.clone();
            run_style.font_weight = weight;
            let run = run_style.to_run(text.len());
            f32::from(
                window
                    .text_system()
                    .layout_line(text, size, &[run], None)
                    .width,
            )
        };
        let capsule_w = {
            let count = self.counts.needs_you;
            let phrase = match count {
                0 => "nothing needs you".to_owned(),
                1 => "1 needs you".to_owned(),
                n => format!("{n} need you"),
            };
            let weight = if count > 0 {
                FontWeight::SEMIBOLD
            } else {
                style.font_weight
            };
            let mut w =
                measure(&phrase, type_size::SMALL, weight) + 2. * crate::skin::CAPSULE_PAD_X;
            if self.needs_you_only {
                w += measure("✓", type_size::CAPTION, style.font_weight) + 6.;
            }
            w
        };
        let segments: Vec<(Segment, f32)> = counts
            .split(" · ")
            .map(|text| match Segment::of(text) {
                Segment::NeedYou => (Segment::NeedYou, capsule_w),
                kind => (kind, measure(text, type_size::BODY, style.font_weight)),
            })
            .collect();
        let sep_w = measure(" · ", type_size::BODY, style.font_weight);
        // Shorten the wording before moving the whole age/state and budget
        // to the quiet line. Only unstructured messages can be clipped.
        let status_full = match (&detail, age) {
            (Some(step), Some(age)) if !invite => format!("Saved {} · {step}", relative(age)),
            (Some(step), _) => format!("{status_text} · {step}"),
            (None, _) => status_text.clone(),
        };
        let mut show_invitation = false;
        let status_text = {
            let budget_w = state.rate.as_ref().map_or(0., |r| {
                measure(&r.label(), type_size::SMALL, style.font_weight) + HEADER_GAP
            });
            let room = self.viewport_width * if sync_age { 0.4 } else { 0.28 } - budget_w;
            let width = |text: &str| measure(text, type_size::SMALL, style.font_weight);
            // A preview already names the page or thread check. Keep the
            // expanded step and timer on hover rather than saying it twice.
            if !state.showing_preview() && width(&status_full) <= room {
                status_full.clone()
            } else {
                let wide = width(&status_text);
                show_invitation = invite && wide > room;
                header_status_text(status_text, short_state, wide, room)
            }
        };
        #[cfg(all(test, feature = "shots"))]
        SHOTS_STATUS.with(|slot| *slot.borrow_mut() = Some(status_text.clone()));
        // The sync age and budget as a group, in the row: its width as drawn
        // (an error or pause no wider than its box) and the gap before it.
        let status_w = {
            let budget_w = state.rate.as_ref().map_or(0., |r| {
                measure(&r.label(), type_size::SMALL, style.font_weight) + HEADER_GAP
            });
            let text_w = measure(&status_text, type_size::SMALL, style.font_weight);
            let group = text_w + budget_w;
            HEADER_GAP
                + if sync_age {
                    group
                } else {
                    group.min(self.viewport_width * 0.28)
                }
        };
        // The view tabs at their labels' widths, each measured at the
        // selected weight (Amp, hub 1580).
        let all_repos = state.scope.is_all();
        let tab_widths = {
            let text = gpui::rems(0.875).to_pixels(window.rem_size());
            [
                self.first_view_title(all_repos, cx),
                "Review queue",
                "All open",
            ]
            .map(|label| tab_content_width(measure(label, text, FontWeight::SEMIBOLD)))
        };
        let tabs_given = (3. * TAB_WIDTH - tab_widths.iter().sum::<f32>()).max(0.);
        // A partial board keeps a short "Partial" beside the capsule when
        // the words that said so go (Amp, hub 1562 1a).
        let partial_short = header_counts.is_partial().then(|| {
            measure(
                prmarmot_core::status::HEADER_PARTIAL_SHORT,
                type_size::BODY,
                style.font_weight,
            )
        });
        // Continue as a small button draws it: the label at text_sm, its
        // padding and border; the chevron a square small icon button.
        let sign = state.transport.noun().prefix();
        let cont = state.recent_places().first().map(|last| {
            let rem = window.rem_size();
            let text = gpui::rems(0.875).to_pixels(rem);
            let chrome = 2. * f32::from(gpui::rems(0.5).to_pixels(rem)) + 2.;
            ContinueWidths {
                full: measure(
                    &continue_label(sign, last.number, false),
                    text,
                    style.font_weight,
                ) + chrome,
                short: measure(
                    &continue_label(sign, last.number, true),
                    text,
                    style.font_weight,
                ) + chrome,
                chevron: f32::from(gpui::rems(1.5).to_pixels(rem)),
            }
        });
        let fit = fit_header(
            self.header_room.get(),
            &HeaderParts {
                segments: &segments,
                sep: sep_w,
                partial_short,
                cont,
                tabs: tabs_given,
                status: status_w,
            },
            &header_gives(menu_bar()),
        );
        #[cfg(all(test, feature = "shots"))]
        SHOTS_HEADER.with(|slot| *slot.borrow_mut() = Some((counts.clone(), fit.clone())));
        // The line as drawn: the kept parts, and "Partial" before the
        // capsule when the count that said so went.
        let drawn: Vec<String> = {
            let mut drawn = Vec::new();
            for (text, keep) in counts.split(" · ").zip(&fit.keep) {
                if fit.partial_short && is_need_you_segment(text) {
                    drawn.push(prmarmot_core::status::HEADER_PARTIAL_SHORT.to_owned());
                }
                if *keep {
                    drawn.push(text.to_owned());
                }
            }
            drawn
        };
        // Whatever the line gave up is still in its tooltip.
        let counts_tip = if fit.keep.iter().all(|keep| *keep) {
            counts_tip
        } else {
            format!("{counts}\n{counts_tip}")
        };
        // The slot's laid-out width, with the picker and Continue at full
        // size, for the next frame's fit; a change redraws the header once.
        let room_probe = {
            let room = self.header_room.clone();
            let view = cx.entity().downgrade();
            let laid = fit.clone();
            gpui::canvas(
                move |bounds, _, cx| {
                    let now =
                        laid.room_from(f32::from(bounds.size.width), cont, tabs_given, status_w);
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
            .size_full()
        };
        let widths = if fit.tabs_fit {
            tab_widths
        } else {
            [TAB_WIDTH; 3]
        };
        let view_switcher = if crate::skin::glacier(cx) {
            self.render_view_segments(state.mode, all_repos, widths, cx)
                .into_any_element()
        } else {
            self.render_view_tabs(state.mode, all_repos, widths, cx)
                .into_any_element()
        };

        let mut status_group = Some(
            h_flex()
                .flex_shrink_0()
                .when(!sync_age, |status| {
                    status.max_w(px(self.viewport_width * 0.28))
                })
                .gap_3()
                .text_size(type_size::SMALL)
                .text_color(theme.muted_foreground)
                .font_features(crate::design::tabular_numbers())
                .child(
                    div()
                        .id("sync-status")
                        .relative()
                        .children(crate::app::shots_probe("sync-status"))
                        .map(|sync| {
                            if sync_age {
                                sync.flex_shrink_0().whitespace_nowrap()
                            } else {
                                sync.min_w_0().truncate()
                            }
                        })
                        .text_color(status_color)
                        // The whole reason, however short the state.
                        .aria_label(status_full.clone())
                        .child(status_text)
                        .tooltip(move |window, cx| {
                            Tooltip::new(format!("{status_full}\n{SYNC_STATUS_NOTE}"))
                                .build(window, cx)
                        }),
                )
                .when_some(budget, |this, b| this.child(b)),
        );
        let show_counts =
            !awaits && (!state.syncing() || !state.rows.is_empty() || self.needs_you_only);
        // One-line toolbar living INSIDE the transparent titlebar: repository
        // identity, primary queue scope, flexible counts, then sync status.
        // An error replaces the sync text — it IS the sync status then.
        let row = h_flex()
            .flex_1()
            .min_w_0()
            // TitleBar's inner container does not shrink to its viewport in 0.6.
            // Reserve its platform chrome and bound our flexible content explicitly.
            .max_w(px(
                self.viewport_width - if cfg!(target_os = "macos") { 80. } else { 114. }
            ))
            .pr(px(crate::design::HEADER_PAD_X))
            .gap_3()
            .items_center()
            .child(
                div()
                    .id("repo-picker")
                    .relative()
                    .w(px(fit.picker))
                    .flex_shrink_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(crate::app::shots_probe("repo-picker"))
                    .child(
                        Select::new(&self.repo_select)
                            .small()
                            .menu_width(px(420.))
                            // Shown only with nothing chosen: where the
                            // provider has no All row (design ruling,
                            // 2026-12-11).
                            .when(state.awaits_repository(), |select| {
                                select.placeholder(words.choose)
                            })
                            .search_placeholder(words.search)
                            .accessibility_label(if fit.picker < PICKER_WIDTH {
                                format!("{}, {}", words.label, scope_label(&state.scope, words))
                            } else {
                                words.label.to_owned()
                            }),
                    )
                    // A narrowed picker may cut the name: whole on hover.
                    .when(fit.picker < PICKER_WIDTH, |picker| {
                        let name = scope_label(&state.scope, words);
                        picker
                            .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                    }),
            )
            .child(view_switcher)
            .children(self.render_continue(fit.cont, cx))
            .child(
                div()
                    .id("header-counts")
                    .relative()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(room_probe)
                    .text_size(type_size::BODY)
                    .text_color(theme.muted_foreground)
                    .font_features(crate::design::tabular_numbers())
                    .children(crate::app::shots_probe("header-counts"))
                    // Don't promise “nothing needs you” before a page arrives.
                    // Keep an active filter available to turn off.
                    .when(show_counts, |counts| {
                        counts
                            .child(counts_line(
                                &drawn,
                                needs_you_control(
                                    self.counts.needs_you,
                                    self.needs_you_only,
                                    self.needs_you_danger,
                                    noun,
                                    cx,
                                )
                                .relative()
                                .children(crate::app::shots_probe("need-you"))
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.needs_you_only = !this.needs_you_only;
                                        this.sync_table(cx);
                                        this.table.focus_handle(cx).focus(window, cx);
                                    },
                                )),
                                cx,
                            ))
                            .tooltip(move |window, cx| {
                                Tooltip::new(counts_tip.clone()).build(window, cx)
                            })
                    }),
            )
            .when(!fit.status_below, |row| {
                row.child(status_group.take().expect("the status"))
            });
        let below = (status_group.is_some() || show_invitation).then(|| {
            // A quiet line directly below the header, at the header's right
            // edge (Amp, hub 1580).
            h_flex()
                .id("status-line")
                .relative()
                .flex_shrink_0()
                .justify_end()
                .px(px(crate::design::HEADER_PAD_X))
                .pb(px(4.))
                .children(crate::app::shots_probe("status-line"))
                .gap_3()
                .text_size(type_size::SMALL)
                .text_color(theme.muted_foreground)
                .when(show_invitation, |line| {
                    line.child(format!("You can open {}s.", noun.short()))
                })
                .children(status_group)
                .into_any_element()
        });
        (row, below)
    }

    /// Continue and Recent reads (spec §2 slot D, R35-R36, R45): the last
    /// deliberately visited place of this account, and the menu of every
    /// saved one. Hidden while there is none.
    fn render_continue(&self, fit: ContinueFit, cx: &Context<Self>) -> Option<impl IntoElement> {
        if !fit.shown {
            return None;
        }
        let recent = self.state.read(cx).recent_places();
        let last = recent.first()?.clone();
        let sign = self.noun(cx).prefix();
        let label = continue_label(sign, last.number, fit.short);
        // The whole destination, however short the label.
        let name = format!("Continue reading {} {sign}{}", last.repo, last.number);
        let view = cx.entity().downgrade();
        let open_last = {
            let view = view.clone();
            let last = last.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                let last = last.clone();
                let _ = view.update(cx, |this, cx| this.open_place(last, window, cx));
            }
        };
        let menu_view = view.clone();
        Some(
            h_flex()
                .flex_shrink_0()
                .child(
                    Button::new("continue-reading")
                        .small()
                        .label(label)
                        .accessibility_label(name.clone())
                        .tooltip(name.clone())
                        .on_click(open_last),
                )
                .when(fit.chevron, |cont| {
                    cont.child(
                        Button::new("recent-reads")
                            .small()
                            .ghost()
                            .icon(gpui_component::IconName::ChevronDown)
                            .tooltip(prmarmot_core::reader::copy::RECENT_READS)
                            .dropdown_menu(move |menu, window, cx| {
                                recent_reads_menu(menu_view.clone(), menu, window, cx)
                            }),
                    )
                }),
        )
    }

    /// Clear reading history: confirmed once; this account's places only,
    /// never watches or snoozes (R45).
    pub(super) fn confirm_clear_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.return_focus(cx);
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let focus = focus.clone();
            let view = view.clone();
            dialog
                .w(px(400.))
                .close_button(false)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Clear reading history for this account?"),
                )
                .child(
                    div()
                        .mt_2()
                        .child("Saved places will be removed. Watches and snoozes will stay."),
                )
                .child(
                    h_flex()
                        .mt_3()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("clear-places-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("clear-places")
                                .danger()
                                .label("Clear history")
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.state.update(cx, |state, cx| state.clear_places(cx));
                                    });
                                    window.close_dialog(cx);
                                }),
                        ),
                )
                .on_close(move |_, window, cx| focus.focus(window, cx))
        });
    }

    /// GitLab's personal connection contains authored PRs only; the broader
    /// GitHub search is the one called Involving me.
    pub(super) fn first_view_title(&self, all_repos: bool, cx: &Context<Self>) -> &'static str {
        let authored_only =
            self.onboarding.read(cx).provider() == prmarmot_local::config::ProviderKind::Gitlab;
        self.noun(cx)
            .view_title(Mode::Authored, all_repos, authored_only)
    }

    /// Classic's view switcher: gpui-component's segmented tab bar.
    fn render_view_tabs(
        &self,
        mode: Mode,
        all_repos: bool,
        widths: [f32; 3],
        cx: &Context<Self>,
    ) -> TabBar {
        #[cfg(all(test, feature = "shots"))]
        SHOTS_TABS.with(|slot| *slot.borrow_mut() = Some(widths));
        let noun = self.noun(cx);
        let selected_mode = match mode {
            Mode::Authored => 0,
            Mode::Review => 1,
            Mode::AllOpen => 2,
        };
        TabBar::new("view-switcher")
            .small()
            .segmented()
            .selected_index(selected_mode)
            .child(
                Tab::new()
                    .label(self.first_view_title(all_repos, cx))
                    .w(px(widths[0]))
                    .font_weight(if mode == Mode::Authored {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    }),
            )
            .child(
                Tab::new()
                    .label("Review queue")
                    .w(px(widths[1]))
                    .font_weight(if mode == Mode::Review {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    }),
            )
            .child(
                Tab::new()
                    .label("All open")
                    .w(px(widths[2]))
                    .disabled(all_repos)
                    .when(all_repos, |tab| {
                        tab.tooltip(move |window, cx| {
                            Tooltip::new(noun.all_open_needs_repository()).build(window, cx)
                        })
                    })
                    .font_weight(if mode == Mode::AllOpen {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    }),
            )
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                let mode = match index {
                    0 => Mode::Authored,
                    1 => Mode::Review,
                    _ => Mode::AllOpen,
                };
                this.select_mode(mode, cx);
                this.table.focus_handle(cx).focus(window, cx);
            }))
    }

    /// Glacier's view switcher: a track with three segments, the selected one
    /// raised — a lighter fill and a small shadow — in every colour set
    /// (critique C2: the framework's segmented tab paints the sheet's colour,
    /// which is darker than its track in the dark and reads sunken).
    fn render_view_segments(
        &self,
        mode: Mode,
        all_repos: bool,
        widths: [f32; 3],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        #[cfg(all(test, feature = "shots"))]
        SHOTS_TABS.with(|slot| *slot.borrow_mut() = Some(widths));
        let theme = cx.theme();
        let noun = self.noun(cx);
        let segment =
            |id: &'static str, label: SharedString, target: Mode, disabled: bool, width: f32| {
                let selected = mode == target;
                Button::new(id)
                    .small()
                    .ghost()
                    .toggled(selected)
                    .w(px(width))
                    .label(label)
                    .disabled(disabled)
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if selected {
                        theme.tab_active_foreground
                    } else {
                        theme.tab_foreground
                    })
                    .when(selected, |button| {
                        button
                            .bg(crate::skin::raised_tab_bg(cx))
                            .rounded(px(crate::skin::CONTROL_RADIUS - 2.))
                            .shadow_sm()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_mode(target, cx);
                        this.table.focus_handle(cx).focus(window, cx);
                    }))
            };
        h_flex()
            .id("view-switcher")
            .p(px(2.))
            .gap(px(2.))
            .items_center()
            .rounded(px(crate::skin::CONTROL_RADIUS))
            .bg(theme.tab_bar_segmented)
            .child(segment(
                "view-authored",
                self.first_view_title(all_repos, cx).into(),
                Mode::Authored,
                false,
                widths[0],
            ))
            .child(segment(
                "view-review",
                "Review queue".into(),
                Mode::Review,
                false,
                widths[1],
            ))
            .child(
                segment(
                    "view-all-open",
                    "All open".into(),
                    Mode::AllOpen,
                    all_repos,
                    widths[2],
                )
                .when(all_repos, |button| {
                    button.tooltip(noun.all_open_needs_repository())
                }),
            )
    }

    pub(super) fn render_footer(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        // With several rows selected, the keys act on all of them, and the
        // first "key" is the count.
        let selected = self.table.read(cx).delegate().multi_len();
        let reads = self.state.read(cx).transport.reads_changes();
        let noun = self.noun(cx);
        let row = (selected <= 1).then(|| self.selected_row(cx)).flatten();
        let caret = match (&row, self.table.read(cx).selected_row()) {
            (Some(row), _) => Caret::Pr {
                saved: self.state.read(cx).place(&row.id).is_some(),
            },
            (None, Some(_)) => Caret::Other,
            (None, None) => Caret::Nothing,
        };
        let reader = reader_footer(reads, selected > 1, caret);
        let hints: Vec<(String, String)> = if selected > 1 {
            multi_select_hints(selected)
        } else {
            single_row_hints()
        };
        // The row measured as drawn (Amp, hub 1574): what is never given up,
        // each hint whole, the disabled reader's sentence and the selection
        // menu's legend; then the fit sheds whole hints in the ruled order.
        let glacier = crate::skin::glacier(cx);
        let fit = {
            let style = window.text_style();
            let measure = |text: &str, size: Pixels, weight: FontWeight| -> f32 {
                let mut run_style = style.clone();
                run_style.font_weight = weight;
                let run = run_style.to_run(text.len());
                f32::from(
                    window
                        .text_system()
                        .layout_line(text, size, &[run], None)
                        .width,
                )
            };
            let rem = window.rem_size();
            let text_sm = gpui::rems(0.875).to_pixels(rem);
            let pad = 2. * f32::from(gpui::rems(0.5).to_pixels(rem)) + 2.;
            let normal = style.font_weight;
            let button = |label: &str| measure(label, text_sm, normal) + pad;
            let key_w = |key: &str| measure(key, type_size::CAPTION, FontWeight::MEDIUM) + 10.;
            let gap = FOOTER_GAP;
            let widths: Vec<(String, f32)> = hints
                .iter()
                .enumerate()
                .map(|(ix, (key, label))| {
                    let w = if ix == 0 && selected > 1 {
                        button(&format!("{key}\u{2009}\u{25be}"))
                    } else {
                        key_w(key) + 4. + measure(label, type_size::SMALL, normal)
                    };
                    (key.clone(), w + gap)
                })
                .collect();
            let legend = if selected > 1 {
                2. + measure(&hints[0].1, type_size::SMALL, normal)
            } else {
                0.
            };
            let (control, reason) = match reader {
                ReaderFooter::Hidden => (0., None),
                ReaderFooter::Disabled => (
                    button(prmarmot_core::reader::entry::footer_action(false)) + 4. + gap,
                    Some((
                        measure(
                            prmarmot_core::reader::entry::footer_none(noun),
                            type_size::SMALL,
                            normal,
                        ),
                        measure(
                            prmarmot_core::reader::entry::footer_none_short(noun),
                            type_size::SMALL,
                            normal,
                        ),
                    )),
                ),
                ReaderFooter::Ready { saved } => (
                    button(prmarmot_core::reader::entry::footer_action(saved))
                        + 4.
                        + key_w("d")
                        + gap,
                    None,
                ),
            };
            let state = self.state.read(cx);
            // Shortcuts, the spacer, then what the right end holds.
            let mut fixed = control + button("Shortcuts") + gap + gap;
            if let Some(message) = &self.feedback {
                fixed += measure(message, type_size::SMALL, normal) + gap;
            }
            if let Some(error) = state
                .attention
                .as_ref()
                .and_then(|attention| attention.storage_error.as_deref())
            {
                fixed += measure(error, type_size::CAPTION, normal).min(260.) + gap;
            }
            if state.notification_error.is_some() {
                fixed += button("Enable notifications\u{2026}") + gap;
            }
            if self.repo_status != self.repo_count {
                // A failure keeps its state whole; its reason may elide.
                if self.repo_error.is_some() {
                    fixed += measure(self.picker_words(cx).failed, type_size::CAPTION, normal);
                }
                fixed += gap;
            }
            if self.repo_error.is_some() {
                fixed += button(self.picker_words(cx).retry) + gap;
            }
            fixed += button("Settings");
            if glacier {
                // The keys' tray and its padding.
                fixed += 16.;
            }
            fit_footer(
                self.viewport_width - 2. * crate::design::HEADER_PAD_X,
                &FooterParts {
                    hints: &widths,
                    reason,
                    legend,
                    fixed,
                },
                &footer_gives(selected > 1),
            )
        };
        #[cfg(all(test, feature = "shots"))]
        SHOTS_FOOTER.with(|slot| *slot.borrow_mut() = Some(fit.clone()));
        let hints: Vec<(String, String)> = hints
            .into_iter()
            .zip(&fit.keep)
            .filter(|(_, keep)| **keep)
            .map(|(hint, _)| hint)
            .collect();
        // Keycap legend (spec §6): reference material lives at the bottom,
        // status at the top — the gh-dash/native pattern. Glacier groups
        // the keycaps in one tray.
        let mut bar = h_flex()
            .flex_shrink_0()
            .px(px(crate::design::HEADER_PAD_X))
            .py(px(crate::design::FOOTER_PAD_Y))
            .gap_3()
            .items_center()
            .when(!glacier, |bar| bar.bg(theme.title_bar))
            .border_t_1()
            .border_color(theme.title_bar_border);
        let hint = |key: String, label: String| {
            h_flex()
                .gap_1()
                .items_center()
                .child(keycap(key, cx))
                .child(
                    div()
                        .text_size(type_size::SMALL)
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
        };
        // Hub 1241 #2: the reader's control in the slot the `d` hint had,
        // after Space; one Tab stop, Enter/Space on it reads.
        let control = match reader {
            ReaderFooter::Hidden => None,
            ReaderFooter::Disabled => Some(
                h_flex()
                    .id("footer-reader")
                    .relative()
                    .children(crate::app::shots_probe("footer-reader"))
                    .gap_1()
                    .items_center()
                    // Short, the whole sentence is the group's description
                    // and its tooltip (Amp, hub 1574).
                    .when(fit.short_reason, |group| {
                        let full = prmarmot_core::reader::entry::footer_none(noun);
                        group
                            .aria_description(full)
                            .tooltip(move |window, cx| Tooltip::new(full).build(window, cx))
                    })
                    .child(
                        Button::new("footer-read-changes")
                            .small()
                            .map(|button| crate::skin::quiet(button, cx))
                            .label(prmarmot_core::reader::entry::footer_action(false))
                            .disabled(true),
                    )
                    .child(
                        div()
                            .text_size(type_size::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(if fit.short_reason {
                                SharedString::from(prmarmot_core::reader::entry::footer_none_short(
                                    noun,
                                ))
                            } else {
                                prmarmot_core::reader::entry::footer_none(noun).into()
                            }),
                    ),
            ),
            ReaderFooter::Ready { saved } => {
                let name = row.as_ref().map(|row| {
                    prmarmot_core::reader::entry::accessible_name(
                        saved, &row.repo, noun, row.number,
                    )
                });
                Some(
                    h_flex()
                        .id("footer-reader")
                        .gap_1()
                        .items_center()
                        .child(
                            Button::new("footer-read-changes")
                                .small()
                                .map(|button| crate::skin::quiet(button, cx))
                                .label(prmarmot_core::reader::entry::footer_action(saved))
                                .when_some(name, |button, name| button.accessibility_label(name))
                                .tooltip(prmarmot_core::reader::entry::tooltip(saved, noun))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.open_reader(window, cx)),
                                ),
                        )
                        .child(keycap("d", cx)),
                )
            }
        };
        let mut control = control;
        // After Space, where the `d` hint was: after however many of
        // select, open and details are drawn.
        let split = if selected > 1 {
            usize::MAX
        } else {
            hints
                .iter()
                .position(|(key, _)| key == "Space")
                .map_or_else(
                    || {
                        hints
                            .iter()
                            .position(|(key, _)| key == "⏎")
                            .map_or(0, |ix| ix + 1)
                    },
                    |ix| ix + 1,
                )
        };
        // The count opens the selection's menu, the right-click one, so the
        // batch actions are a click away (Amp, hub 1406).
        let selection_button = selection_button_label(selected);
        #[cfg(all(test, feature = "shots"))]
        SHOTS_SELECTION_BUTTON.with(|slot| *slot.borrow_mut() = selection_button.clone());
        let mut selection_button = selection_button.map(|label| {
            let table = self.table.downgrade();
            // A small button like the footer's others, its caret a
            // character ("3 selected ▾", Amp's words, hub 1574).
            Button::new("selection-menu")
                .small()
                .map(|button| crate::skin::quiet(button, cx))
                .label(format!("{label}\u{2009}\u{25be}"))
                .accessibility_label(label)
                .dropdown_menu(move |menu, _, cx| match table.upgrade() {
                    Some(table) => table.read(cx).delegate().selection_menu(menu),
                    None => menu,
                })
        });
        let legend = fit.legend;
        let mut hint = |key: String, label: String| match selection_button.take() {
            Some(button) => h_flex()
                .gap_0p5()
                .items_center()
                .child(button)
                .when(legend, |hint| {
                    hint.child(
                        div()
                            .text_size(type_size::SMALL)
                            .text_color(theme.muted_foreground)
                            .child(label),
                    )
                }),
            None => hint(key, label),
        };
        if glacier {
            let mut tray = h_flex()
                .h(px(crate::skin::CONTROL_HEIGHT))
                .px(px(8.))
                .gap_3()
                .items_center()
                .rounded(px(crate::skin::CONTROL_RADIUS))
                .bg(theme.secondary);
            for (ix, (key, label)) in hints.into_iter().enumerate() {
                if ix == split {
                    if let Some(control) = control.take() {
                        tray = tray.child(control);
                    }
                }
                tray = tray.child(hint(key, label));
            }
            // After the last hint drawn, when those after it were shed.
            if let Some(control) = control.take() {
                tray = tray.child(control);
            }
            bar = bar.child(tray);
        } else {
            for (ix, (key, label)) in hints.into_iter().enumerate() {
                if ix == split {
                    if let Some(control) = control.take() {
                        bar = bar.child(control);
                    }
                }
                bar = bar.child(hint(key, label));
            }
            if let Some(control) = control.take() {
                bar = bar.child(control);
            }
        }
        bar.child(
            Button::new("shortcuts")
                .small()
                .ghost()
                .label("Shortcuts")
                .on_click(cx.listener(|this, _, window, cx| this.show_shortcuts(window, cx))),
        )
        .child(div().flex_1())
        .when_some(self.feedback.clone(), |bar, message| {
            bar.child(
                div()
                    .text_size(type_size::SMALL)
                    .text_color(theme.foreground)
                    .child(message),
            )
        })
        .when_some(
            self.state
                .read(cx)
                .attention
                .as_ref()
                .and_then(|attention| attention.storage_error.clone()),
            |bar, error| {
                bar.child(
                    div()
                        .id("attention-storage-error")
                        .max_w(px(260.))
                        .truncate()
                        .text_size(type_size::CAPTION)
                        .text_color(theme.warning)
                        .child(error.clone())
                        .tooltip(move |window, cx| Tooltip::new(error.clone()).build(window, cx)),
                )
            },
        )
        .when_some(
            self.state.read(cx).notification_error.clone(),
            |bar, error| {
                bar.child(
                    Button::new("notification-help")
                        .small()
                        .map(|button| crate::skin::quiet(button, cx))
                        .label("Enable notifications…")
                        .tooltip(error)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notification_help_shown = false;
                            this.state.read(cx).check_notification_permission();
                        })),
                )
            },
        )
        // The repository count heads the picker's Refresh repositories;
        // the status text says only what the picker can't ("Finding…", a
        // failure, a pin). A failure may elide here; its whole reason is
        // on hover (Amp, hub 1562 4b).
        .when(self.repo_status != self.repo_count, |bar| {
            let status = self.repo_status.clone();
            // A failure's state stays whole; its reason may elide (Amp,
            // hub 1574).
            let reason = self
                .repo_error
                .is_some()
                .then(|| status.strip_prefix(self.picker_words(cx).failed))
                .flatten()
                .map(str::to_owned);
            bar.child(
                h_flex()
                    .id("repo-status")
                    .min_w_0()
                    .text_size(type_size::CAPTION)
                    .text_color(theme.muted_foreground)
                    .map(|line| match reason {
                        Some(reason) => line
                            .child(div().flex_shrink_0().child(self.picker_words(cx).failed))
                            .child(div().min_w_0().truncate().child(reason)),
                        None => line.child(div().min_w_0().truncate().child(status.clone())),
                    })
                    .when(self.repo_error.is_some(), |text| {
                        text.aria_label(status.clone()).tooltip(move |window, cx| {
                            Tooltip::new(status.clone()).build(window, cx)
                        })
                    }),
            )
        })
        .when_some(self.repo_error.clone(), |bar, error| {
            bar.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .children(crate::app::shots_probe("retry-repos"))
                    .child(
                        Button::new("retry-repos")
                            .small()
                            .map(|button| crate::skin::quiet(button, cx))
                            .label(self.picker_words(cx).retry)
                            .tooltip(error)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.discover_repos(window, cx)),
                            ),
                    ),
            )
        })
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .children(crate::app::shots_probe("footer-settings"))
                .child(
                    Button::new("configuration")
                        .small()
                        .map(|button| crate::skin::quiet(button, cx))
                        .label("Settings")
                        .tooltip("Reviewer suggestions, refresh interval and appearance")
                        .on_click(cx.listener(|this, _, window, cx| this.show_config(window, cx))),
                ),
        )
    }

    /// One search box: a search glyph, the label tokens (each removable),
    /// the typed words, and one × that clears everything and closes it.
    /// The filter row measured as drawn and fitted (Amp, hub 1562 3a).
    fn fit_tools(&self, window: &mut Window, cx: &Context<Self>) -> ToolsFit {
        let state = self.state.read(cx);
        let style = window.text_style();
        let measure = |text: &str, size: Pixels, weight: FontWeight| -> f32 {
            let mut run_style = style.clone();
            run_style.font_weight = weight;
            let run = run_style.to_run(text.len());
            f32::from(
                window
                    .text_system()
                    .layout_line(text, size, &[run], None)
                    .width,
            )
        };
        let rem = window.rem_size();
        let text_sm = gpui::rems(0.875).to_pixels(rem);
        let text_xs = gpui::rems(0.75).to_pixels(rem);
        let normal = style.font_weight;
        let pad = 2. * f32::from(gpui::rems(0.5).to_pixels(rem)) + 2.;
        let gap = 8.;
        let button = |label: &str| measure(label, text_sm, normal) + pad;
        let key = |key: &str| measure(key, type_size::CAPTION, FontWeight::MEDIUM) + 10.;
        let check = measure("✓", type_size::CAPTION, normal) + 6.;
        // A pill as `view_toggle` draws it. A count that changes by a digit
        // is absorbed by the row's hysteresis, not reserved.
        let pill = |label: &str, count: usize, on: bool, dot: bool| {
            pad + if on { check } else { 0. }
                + measure(label, text_sm, normal)
                + if dot && count > 0 {
                    crate::design::STATUS_DOT + 6.
                } else {
                    0.
                }
                + if count > 0 {
                    6. + measure(&count.to_string(), type_size::CAPTION, normal)
                } else {
                    0.
                }
        };
        let caret = "\u{2009}\u{25be}";
        let reads = state.transport.reads_changes();
        let open_pr = if reads {
            let noun = state.transport.noun();
            measure(
                prmarmot_core::reader::copy::open_request(noun),
                text_xs,
                normal,
            ) + 10.
                + gap
        } else {
            0.
        };
        let search_button = pad + measure("Search", text_sm, normal) + 6. + key("/") + gap;
        let rows = state.rows.len();
        // "N of M loaded" while anything filters; with Search open it may at
        // any keystroke, so the open row always counts it.
        let loaded_w = measure(
            &format!("{rows} of {rows} loaded"),
            type_size::SMALL,
            normal,
        ) + gap;
        let loaded = if self.filtering() || self.changed_only || self.needs_you_only {
            loaded_w
        } else {
            0.
        };
        let sep = 1. + gap;
        // Paging while GitHub has more, at its widest everyday label, so a
        // refresh's "Loading…" never changes the row.
        let paging = if state.truncated {
            let mut labels = vec!["Load more", "Loading\u{2026}", "Refresh to retry"];
            if state.page_limit_reached() {
                labels.push("Page limit reached");
            }
            labels.into_iter().map(button).fold(0., f32::max) + gap
        } else {
            0.
        };
        let details = button("Hide details")
            .max(pad + measure("Details", text_sm, normal) + 6. + key("Space"));
        let box_wide = search_box_width(self.filter_chips.len());
        // The wide row, with Search open or not, whichever is wider; the pin
        // shortcuts are not counted.
        let pinned = state.scope.repository().is_some_and(|repo| {
            self.pinned_repos
                .iter()
                .any(|pin| pin.eq_ignore_ascii_case(repo))
        });
        let closed = if state.scope.repository().is_some() {
            pad + if pinned { check } else { 0. }
                + measure(if pinned { "Pinned" } else { "Pin" }, text_sm, normal)
                + gap
        } else {
            0.
        } + search_button
            + loaded;
        // The open search box counts at its floor: where there is more room
        // it widens up to its full width, so a chip added while typing
        // scrolls inside the box rather than switch the row.
        let box_floor = SEARCH_FLOOR.min(box_wide);
        // Save filter… beside the open box, kept whether or not the search
        // filters yet, so typing the first term never switches the row:
        // labelled in the wide row, the bookmark alone in the compact one.
        let bookmark_w = 11. + 4.;
        let save_wide = bookmark_w
            + measure(prmarmot_core::saved_filter::SAVE_BUTTON, text_xs, normal)
            + 10.
            + gap;
        let save_compact = bookmark_w + 10. + gap;
        let open = box_floor + gap + save_wide + open_pr + loaded_w;
        let sort = self.sort_here(state);
        let snoozed_shown = !self.collapsed_here(state).contains(&SectionKind::Snoozed);
        let changed = pill("Changed", self.counts.changed, self.changed_only, true) + gap;
        let mut wide = sep + sep + paging + details + 8. + changed;
        let offers = self.offers(cx);
        // Stale, Agents and Approved count here without their check marks;
        // the marks are added below, as many as the most any state of the
        // search would show.
        for (label, count, offered) in [
            (STALE_TOGGLE_LABEL, self.counts.stale, offers.stale),
            (AGENT_TOGGLE_LABEL, self.counts.agent, offers.agents),
            (APPROVED_TOGGLE_LABEL, self.counts.approved, true),
        ] {
            if offered {
                wide += pill(label, count, false, false) + gap;
            }
        }
        wide += pill("Snoozed", self.counts.snoozed, snoozed_shown, false) + gap;
        // The built-ins `chips` turn on, of those the row offers.
        let marks = |chips: &[prmarmot_core::search::FilterChip]| {
            [
                (crate::app::stale_chip(), offers.stale),
                (crate::app::agent_chip(), offers.agents),
                (crate::app::approved_chip(), true),
            ]
            .into_iter()
            .filter(|(chip, offered)| *offered && chips.iter().any(|held| held.same_as(chip)))
            .count() as f32
        };
        // Check marks reserved for the widest state (design, hub 2003): the
        // search as it is, or any saved filter applied, its own mark and the
        // built-ins its search turns on (a saved `state:approved` is two). A
        // click on a saved button never switches the row between its forms.
        let mut reserved = marks(&self.filter_chips) * check;
        // Saved filters after Approved: a bookmark beside each name. The
        // names are fitted last, to the room the rest leaves them.
        let capabilities = self.capabilities(cx);
        let agent_patterns = !state.config.agent_authors.is_empty();
        for filter in &self.saved_filters {
            wide += pad + bookmark_w + 2. + gap;
            if filter
                .unavailable_terms(capabilities, agent_patterns)
                .is_empty()
            {
                reserved = reserved.max((1. + marks(&filter.search().0)) * check);
            }
        }
        wide += reserved;
        wide += pill(RECENT_FIRST_TOGGLE_LABEL, 0, sort == Sort::Updated, false) + gap;
        if state.mode == Mode::Review && offers.smallest {
            wide += pill(SMALLEST_FIRST, 0, sort == Sort::Smallest, false) + gap;
        }
        // The row's controls without the first group, then with it: Search
        // closed (Pin, Search, the loaded count) or open at its floor.
        // The saved names take what is left (design, hubs 2000 and 2003):
        // first Save filter… gives up its text (its bookmark, tooltip and
        // name stay), then the widest name is shortened, down to ten
        // characters; past that, or if two would read alike, the row goes
        // compact and the menu names them in full. Without saved filters
        // Save filter… still gives up its text before the row goes compact.
        let room = self.viewport_width - 32.;
        let names: Vec<&str> = self.saved_filters.iter().map(|f| f.name.as_str()).collect();
        let margin = if self.tools_compact.get() {
            TOOLS_HYSTERESIS
        } else {
            0.
        };
        let measured = |label: &str| measure(label, text_sm, normal);
        let whole: f32 = names
            .iter()
            .map(|name| measured(&super::saved_filters::button_label(name)))
            .sum();
        let save_labelled = wide + closed.max(open) + whole + margin <= room;
        self.save_labelled.set(save_labelled);
        let open = if save_labelled {
            open
        } else {
            open - save_wide + save_compact
        };
        let wide_open = wide + open;
        let wide = wide + closed.max(open);
        let labels = if names.is_empty() {
            Some(Vec::new())
        } else {
            super::saved_filters::fit_labels(&names, room - margin - wide, measured)
        };
        let named: f32 = labels.as_ref().map_or(f32::INFINITY, |labels| {
            labels
                .iter()
                .map(|label| measure(label, text_sm, normal))
                .sum()
        });
        *self.saved_labels.borrow_mut() = labels;
        let wide_open = wide_open + named;
        let wide = wide + named;
        // The compact row: Search (its box apart), Changed, Filters, Sort,
        // the spacer, paging and Details.
        let sort_w = |label: &str| button(&format!("{label}{caret}"));
        let compact = if self.search_open {
            save_compact + open_pr + loaded_w
        } else {
            search_button + loaded
        } + sep
            + changed
            + button(&format!("{}{caret}", filters_label(3)))
            + gap
            + sort_w(SORT)
            + gap
            + gap
            + paging
            + sep
            + details
            + 8.;
        let sort_name = sort_choices(state.mode, offers)
            .into_iter()
            .find(|(choice, _)| *choice == sort && sort != Sort::Wait)
            .map_or(0., |(_, name)| sort_w(name) - sort_w(SORT));
        let fit = fit_tools(
            room,
            &ToolsParts {
                wide,
                wide_open,
                compact,
                sort_name,
                search: self.search_open.then_some((box_wide, box_floor)),
            },
            self.tools_compact.get(),
        );
        self.tools_compact.set(fit.compact);
        fit
    }

    /// Compact: Stale, Agents and Approved as checked choices under one
    /// trigger that counts those on (Amp, hub 1562 3b). The search's chips
    /// stay the one place they are removed from the row.
    fn render_filters_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let on = crate::app::quick_filters_on(&self.filter_chips);
        let label = filters_label(on);
        let entries = self.filters_menu_entries(cx);
        let view = cx.entity().downgrade();
        Button::new("filters-menu")
            .small()
            .toggled(on > 0)
            .map(|button| crate::skin::on_control(button, on > 0, cx))
            .label(format!("{label}\u{2009}\u{25be}"))
            .accessibility_label(label)
            .dropdown_menu(move |menu, _, _| fill_filters_menu(menu, &entries, Some(view.clone())))
    }

    /// What Filters lists: the quick filters this view offers, then, when
    /// any are saved, the saved filters as their own group with the exact
    /// match checked. Only the quick filters count in "Filters N".
    pub(crate) fn filters_menu_entries(&self, cx: &App) -> Vec<FiltersEntry> {
        let offered = self.offers(cx).quick_filters();
        let mut entries: Vec<FiltersEntry> = [
            (
                STALE_TOGGLE_LABEL,
                self.counts.stale,
                self.stale_filtering(),
                QuickFilter::Stale,
            ),
            (
                AGENT_TOGGLE_LABEL,
                self.counts.agent,
                self.agent_filtering(),
                QuickFilter::Agent,
            ),
            (
                APPROVED_TOGGLE_LABEL,
                self.counts.approved,
                self.approved_filtering(),
                QuickFilter::Approved,
            ),
        ]
        .into_iter()
        .filter(|(.., filter)| offered.contains(filter))
        .map(|(name, count, checked, filter)| FiltersEntry::Quick {
            // As the pill's own accessible name: "Stale (3)".
            text: if count > 0 {
                format!("{name} ({count})")
            } else {
                name.to_owned()
            },
            checked,
            filter,
        })
        .collect();
        let saved = self.saved_buttons(cx);
        if !saved.is_empty() {
            entries.push(FiltersEntry::Group(prmarmot_core::saved_filter::MENU_GROUP));
            entries.extend(saved.into_iter().map(|button| FiltersEntry::Saved {
                // The menu has the room: the whole name.
                text: prmarmot_core::saved_filter::menu_item_text(
                    &self.saved_filters[button.index].name,
                    !button.unavailable.is_empty(),
                ),
                checked: button.applied,
                index: button.index,
            }));
        }
        entries
    }

    /// Compact: the orders as one choice under Sort (Amp, hub 1562 3c),
    /// named on the trigger where it fits.
    fn render_sort_menu(&self, named: bool, cx: &Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let sort = self.sort_here(state);
        let choices = sort_choices(state.mode, self.offers(cx));
        let name = choices
            .iter()
            .find(|(choice, _)| *choice == sort)
            .map_or(DEFAULT_ORDER, |(_, name)| name);
        let label = if named && sort != Sort::Wait {
            name
        } else {
            SORT
        };
        let view = cx.entity().downgrade();
        Button::new("sort-menu")
            .small()
            .toggled(sort != Sort::Wait)
            .map(|button| crate::skin::on_control(button, sort != Sort::Wait, cx))
            .label(format!("{label}\u{2009}\u{25be}"))
            .accessibility_label(if label == SORT {
                format!("{SORT}, {name}")
            } else {
                name.to_owned()
            })
            .dropdown_menu(move |mut menu, _, _| {
                for (choice, name) in choices.clone() {
                    let view = view.clone();
                    menu = menu.item(
                        gpui_component::menu::PopupMenuItem::new(name)
                            .checked(choice == sort)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.set_sort(choice, cx);
                                    this.table.focus_handle(cx).focus(window, cx);
                                });
                            }),
                    );
                }
                menu
            })
    }

    /// `width` is the box's width as the filter row fits it.
    pub(super) fn render_search_box(
        &self,
        width: Option<f32>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover_bg, hover_text) =
            (theme.muted_foreground, theme.secondary, theme.foreground);
        let icon = |path: &'static str, size: f32| {
            gpui::svg()
                .path(path)
                .size(px(size))
                .flex_shrink_0()
                .text_color(muted)
        };
        let width = width.unwrap_or_else(|| search_box_width(self.filter_chips.len()));
        let tokens = h_flex()
            .id("filter-chips")
            // The chips scroll; the words keep a usable typing area.
            // On the wide row as before; narrower, the words keep a usable
            // typing area.
            .max_w(px(if width >= search_box_width(self.filter_chips.len()) {
                360.
            } else {
                360f32.min(width - SEARCH_TYPING - 40.).max(0.)
            }))
            .overflow_x_scroll()
            .gap_1()
            .children(self.filter_chips.iter().enumerate().map(|(ix, chip)| {
                let tip = format!("Stop filtering by {}", chip.term());
                // "label:" as typed, so the chip teaches the syntax.
                label_chip(theme, crate::skin::glacier(cx), cx)
                    .flex_shrink_0()
                    .gap(px(3.))
                    .pr(px(2.))
                    .text_color(theme.secondary_foreground)
                    .child(
                        h_flex()
                            .child(
                                div()
                                    .text_color(muted)
                                    .child(format!("{}:", chip.qualifier.key())),
                            )
                            .child(div().max_w(px(140.)).truncate().child(chip.value.clone())),
                    )
                    .child(
                        div()
                            .id(("remove-filter-chip", ix))
                            .size(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|style| style.bg(hover_bg))
                            .child(icon("icons/close.svg", 9.))
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_filter_chip(ix, window, cx)
                            })),
                    )
            }));
        let close = div()
            .id("close-search")
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|style| style.bg(hover_bg).text_color(hover_text))
            .child(icon("icons/close.svg", 11.))
            .tooltip(|window, cx| Tooltip::new("Clear and close search").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)));
        // Nothing to clear in an empty box; leaving it closes it.
        let has_content = self.filtering() || !self.search.read(cx).value().is_empty();
        let frame = div()
            .w(px(width))
            .flex_shrink_0()
            .relative()
            .children(crate::app::shots_probe("search-box"));
        frame.child(
            Input::new(&self.search)
                .small()
                .aria_label(
                    self.noun(cx)
                        .choose("Filter loaded PRs", "Filter loaded MRs"),
                )
                .prefix(
                    h_flex()
                        .gap_1p5()
                        .child(icon("icons/search.svg", 13.))
                        .when(!self.filter_chips.is_empty(), |prefix| prefix.child(tokens)),
                )
                .when(has_content, |input| input.suffix(close)),
        )
    }

    pub(super) fn show_shortcuts(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.return_focus(cx);
        let first_view = self.first_view_title(self.state.read(cx).scope.is_all(), cx);
        let noun = self.noun(cx);
        let reading = self.reader.is_some();
        let reads_changes = self.sheet_reads_changes(cx);
        let reads_descriptions = self.reads_descriptions(cx);
        let opens_links = self.opens_links(cx);
        let offers = self.offers(cx);
        // The list's place, kept between the dialog's frames: its standing
        // thumb and the keys read and move it.
        let scroll = gpui::ScrollHandle::new();
        #[cfg(all(test, feature = "shots"))]
        SHOTS_SHEET_SCROLL.with(|slot| *slot.borrow_mut() = Some(scroll.clone()));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(FILTER_SHORTCUTS));
        let field = input.clone();
        let body_focus = cx.focus_handle();
        let changes = window.subscribe(&input, cx, {
            let scroll = scroll.clone();
            move |_, event: &InputEvent, window, _| {
                if matches!(event, InputEvent::Change) {
                    scroll.set_offset(gpui::Point::default());
                    window.refresh();
                }
            }
        });
        // The input's own bindings consume page and arrow keys before a
        // key-down listener sees them. Limit interception to this sheet.
        let keys = cx.intercept_keystrokes({
            let scroll = scroll.clone();
            let input = input.clone();
            let body = body_focus.clone();
            move |event, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.modified()
                    || event.input_preference == gpui::InputPreference::CharacterInput
                    || !body.contains_focused(window, cx)
                    || input.read(cx).is_composing()
                {
                    return;
                }
                let editing = input.focus_handle(cx).is_focused(window);
                let empty = input.read(cx).value().is_empty();
                match key.key.as_str() {
                    "escape" if !empty => clear_shortcuts(&input, window, cx),
                    "enter" if editing => {}
                    "home" | "end" if editing && !empty => return,
                    _ if sheet_scroll_key(&scroll, key) => window.refresh(),
                    _ => return,
                }
                cx.stop_propagation();
            }
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            // Drop both subscriptions with the dialog. Only the rows scroll;
            // reserve the title, field, notes and Done even at 560 pt.
            let _subscriptions = (&changes, &keys);
            let max_h = (window.viewport_size().height - px(300.)).max(px(120.));
            let mut rows = v_flex()
                .id("shortcut-list")
                .role(gpui::Role::ScrollView)
                .aria_label("Keyboard shortcuts list")
                .track_scroll(&scroll)
                .overflow_y_scroll()
                .h(max_h)
                // The thumb's own lane (gpui-base: 6 pt, 8 pt while dragged,
                // 4 pt from the edge), so it never covers a keycap.
                .pr(px(14.))
                .gap(px(5.))
                .text_size(type_size::BODY);
            let views = format!("{first_view} / Review queue / All open");
            let mut lines = offers.sheet_lines(board_sheet_lines(
                noun,
                cfg!(target_os = "macos"),
                &views,
                reads_changes,
                reads_descriptions,
            ));
            // The reader's keys have their own section, first while reading
            // (spec §4: the sheet takes focus ahead of the reader).
            let mut reader_lines =
                crate::reader::more::shortcut_lines(cfg!(target_os = "macos"), noun);
            if reads_descriptions {
                reader_lines.insert(0, ("Toggle description", "i"));
            } else {
                reader_lines.retain(|(what, _)| *what != crate::reader::FIND_OVERVIEW);
            }
            // Open PR… only where the provider's links open.
            let open_pr = prmarmot_core::reader::copy::open_request(noun);
            lines.retain(|(what, _)| opens_links || *what != open_pr);
            reader_lines.retain(|(what, _)| opens_links || *what != open_pr);
            let mut sections = sheet_sections(reading, reads_changes, lines, reader_lines);
            let query = field.read(cx).value();
            filter_shortcuts(&mut sections, &query);
            if sections.is_empty() {
                rows = rows.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("No matching shortcuts."),
                );
            }
            #[cfg(all(test, feature = "shots"))]
            crate::app::SHOTS_SHEET.with(|sheet| {
                *sheet.borrow_mut() = sections
                    .iter()
                    .flat_map(|(heading, lines)| {
                        lines
                            .iter()
                            .map(move |(what, keys)| (*heading, what.to_string(), keys.to_string()))
                    })
                    .collect();
            });
            for (heading, lines) in sections {
                if let Some(heading) = heading {
                    rows = rows.child(
                        div()
                            .pt_1()
                            .text_size(type_size::SMALL)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(cx.theme().muted_foreground)
                            .child(heading),
                    );
                }
                for (label, keys) in lines {
                    // A key is drawn as the footer's keycap; search grammar is
                    // typed, not pressed, so it is drawn as text (Amp,
                    // 2026-10-21: `is:agent is:human` is syntax, not a chord).
                    let grammar = keys.contains(':');
                    let keys: String = keys.to_owned();
                    rows = rows.child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(div().min_w_0().truncate().child(label.to_owned()))
                            .child(if grammar {
                                div()
                                    .flex_shrink_0()
                                    .text_size(type_size::SMALL)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(keys)
                            } else {
                                keycap(keys, cx).flex_shrink_0()
                            }),
                    );
                }
            }
            let focus = focus.clone();
            // A thumb that stands while the list is longer than the sheet,
            // so a cut line reads as more below; none when it all fits.
            let list = div()
                .relative()
                .child(rows)
                .child(sheet_scrollbar(&scroll, cx))
                .children(crate::app::shots_probe("shortcut-list"));
            let filter = Input::new(&field)
                .small()
                .aria_label(FILTER_SHORTCUTS)
                .prefix(
                    gpui::svg()
                        .path("icons/search.svg")
                        .size(px(13.))
                        .text_color(cx.theme().muted_foreground),
                )
                .when(!query.is_empty(), |input| {
                    let field = field.clone();
                    input.suffix(
                        Button::new("clear-shortcuts")
                            .xsmall()
                            .ghost()
                            .tab_stop(false)
                            .icon(gpui_component::IconName::Close)
                            .accessibility_label("Clear filter")
                            .tooltip("Clear filter")
                            .on_click(move |_, window, cx| clear_shortcuts(&field, window, cx)),
                    )
                });
            let body = v_flex()
                .track_focus(&body_focus)
                .child(div().mb_2().child(filter))
                .child(list)
                .child(
                    div()
                        .mt_3()
                        .text_size(type_size::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child(shortcut_notes(noun)[0]),
                )
                .child(
                    div()
                        .mt_2()
                        .text_size(type_size::SMALL)
                        .text_color(cx.theme().muted_foreground)
                        .child(shortcut_notes(noun)[1]),
                )
                .child(
                    h_flex().mt_3().justify_end().child(
                        crate::skin::quiet(Button::new("close-shortcuts"), cx)
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                );
            dialog
                .title("Keyboard shortcuts")
                .w(px(460.))
                .close_button(false)
                .child(body)
                .on_close(move |_, window, cx| focus.focus(window, cx))
        });
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// PR Marmot → About PR Marmot: the version, and where the project lives.
    pub(super) fn show_about(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.return_focus(cx);
        let provider = self.onboarding.read(cx).provider();
        window.open_dialog(cx, move |dialog, _, cx| {
            let link = |id: &'static str, label: &'static str, url: &'static str, cx: &App| {
                crate::skin::quiet(Button::new(id), cx)
                    .label(label)
                    .on_click(move |_, _, cx| {
                        crate::open::open_web_url(cx, url);
                    })
            };
            let focus = focus.clone();
            dialog
                .w(px(380.))
                .close_button(false)
                .child(
                    h_flex()
                        .gap_4()
                        .child(
                            gpui::img("branding/mascot.png")
                                .w(px(58.))
                                .h(px(64.))
                                .flex_shrink_0(),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(type_size::DISPLAY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("PR Marmot"),
                                )
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
                                ),
                        ),
                )
                .child(div().mt_3().text_size(type_size::BODY).child(format!(
                    "A desktop dashboard for {} {}s. Free and open source under the MIT licence.",
                    provider.display_name(),
                    provider.noun().long()
                )))
                .child(
                    h_flex()
                        .mt_3()
                        .gap_2()
                        .flex_wrap()
                        .child(link("about-website", "Website", crate::WEBSITE_URL, cx))
                        .child(link(
                            "about-source",
                            "Source code",
                            "https://github.com/oliver-kriska/prmarmot",
                            cx,
                        ))
                        .child(link(
                            "about-notes",
                            "Release notes",
                            crate::RELEASE_NOTES_URL,
                            cx,
                        )),
                )
                .child(
                    h_flex().mt_3().justify_end().child(
                        Button::new("about-done")
                            .primary()
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
                .on_close(move |_, window, cx| focus.focus(window, cx))
        });
    }
}

/// A toolbar toggle with a fixed label, the count it applies to, and an
/// optional dot. When on it takes the accent, like the current pinned repo.
/// A keycap, as the footer and Glacier's hinted buttons draw one.
pub(super) fn keycap(key: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let glacier = crate::skin::glacier(cx);
    div()
        .px_1()
        .rounded(px(3.))
        .bg(if glacier {
            theme.background
        } else {
            theme.muted
        })
        .border_1()
        .border_color(theme.border)
        .text_size(type_size::CAPTION)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.secondary_foreground)
        .child(key.into())
}

/// A command's name with its key as a keycap beside it.
pub(crate) fn hinted_label(label: &'static str, key: &'static str, cx: &App) -> Div {
    h_flex()
        .gap_1p5()
        .items_center()
        .child(label)
        .child(keycap(key, cx))
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The view tabs' widths as last drawn (headless shots).
    pub(crate) static SHOTS_TABS: std::cell::RefCell<Option<[f32; 3]>> =
        const { std::cell::RefCell::new(None) };
    /// The header's count line and its fit as last drawn (headless shots).
    pub(crate) static SHOTS_HEADER: std::cell::RefCell<Option<(String, HeaderFit)>> =
        const { std::cell::RefCell::new(None) };
}

/// What a segment of the header's count line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Segment {
    /// "4 loaded", or All open's "60 of 759 open".
    Count,
    /// "partial results".
    Partial,
    /// The "N need you" capsule: never given up.
    NeedYou,
    /// "2 watched/snoozed".
    Followed,
}

impl Segment {
    pub(crate) fn of(text: &str) -> Self {
        if is_need_you_segment(text) {
            Self::NeedYou
        } else if text == "partial results" {
            Self::Partial
        } else if text.ends_with("watched/snoozed") {
            Self::Followed
        } else {
            Self::Count
        }
    }
}

/// What the header gives up, in order, when its line doesn't fit (Amp, hub
/// 1549 E, hub 1406 and hub 1562 1a/1b): a count segment with its
/// separator, room from the repository picker down to [`PICKER_FLOOR`], then
/// Continue step by step. The attention capsule, the sync age and the API
/// budget are never on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Give {
    Segment(Segment),
    Picker,
    /// The view tabs leave their equal widths for their labels' (Amp, hub
    /// 1580).
    Tabs,
    /// Continue's separate Recent reads chevron (View → Recent Reads has
    /// them too).
    Chevron,
    /// "Continue #123" becomes "Continue", the PR in its tooltip and name.
    ShortContinue,
    /// Continue leaves the header for View → Continue Last Read.
    DropContinue,
    /// The sync age and API budget move together to a quiet line below
    /// the header, when nothing else is left to give.
    StatusBelow,
}

/// The order the header gives way in (Amp, hub 1562 1a/1b, hub 1580): the
/// loaded count, and with it "partial results" (a short "Partial" stays by
/// the capsule), then watched/snoozed, then the picker down to its floor,
/// then the view tabs' equal widths, then Continue, which keeps "Continue
/// #123" longest, and last the sync age and budget move below. Without a
/// visible menu bar Recent reads and Continue have no other pointer route,
/// so the chevron stays and Continue only shortens.
pub(crate) fn header_gives(menu_bar: bool) -> Vec<Give> {
    let mut gives = vec![
        Give::Segment(Segment::Count),
        Give::Segment(Segment::Partial),
        Give::Segment(Segment::Followed),
        Give::Picker,
        Give::Tabs,
    ];
    if menu_bar {
        gives.push(Give::Chevron);
    }
    gives.push(Give::ShortContinue);
    if menu_bar {
        gives.push(Give::DropContinue);
    }
    gives.push(Give::StatusBelow);
    gives
}

/// A view tab's width while the tabs share their room equally.
pub(crate) const TAB_WIDTH: f32 = 104.;
/// A view tab's side padding at its label's width (the framework's own for
/// a small tab).
const TAB_PAD_X: f32 = 10.;

/// A view tab's width at its label's: the label measured at the selected
/// weight, so choosing a tab never moves its neighbours, the same padding
/// on each side, and the border.
pub(crate) fn tab_content_width(label: f32) -> f32 {
    (label + 2. * TAB_PAD_X + 2.).ceil()
}

/// Whether this platform shows the app's menu bar (macOS does; elsewhere the
/// View menu is not on screen).
pub(crate) const MENU_BAR: bool = cfg!(target_os = "macos");

/// [`MENU_BAR`], which a headless picture may turn off to draw the header of
/// a host without one.
fn menu_bar() -> bool {
    #[cfg(all(test, feature = "shots"))]
    if SHOTS_NO_MENU_BAR.with(|cell| cell.get()) {
        return false;
    }
    MENU_BAR
}

/// The repository picker's width when there is room.
pub(crate) const PICKER_WIDTH: f32 = 220.;
/// The narrowest the picker gets.
pub(crate) const PICKER_FLOOR: f32 = 140.;
/// The header's gap between its children (`gap_3`).
const HEADER_GAP: f32 = 12.;

/// The header's status: the whole sentence (`full`, `full_w` wide) where it
/// fits `room`, else the whole short state when there is one; the sentence
/// then lives in the tooltip and the accessible name.
pub(crate) fn header_status_text(
    full: String,
    short: Option<String>,
    full_w: f32,
    room: f32,
) -> String {
    match short {
        Some(short) if full_w > room => short,
        _ => full,
    }
}

/// Continue's label: "Continue #123" (`!123` on GitLab), or "Continue" when
/// the header is tight.
pub(crate) fn continue_label(sign: char, number: u64, short: bool) -> String {
    if short {
        "Continue".to_owned()
    } else {
        format!("Continue {sign}{number}")
    }
}

/// The footer's way back after repository discovery failed.
pub(crate) const RETRY_REPOS: &str = "Retry repositories";
/// A failed repository discovery's state, which the footer keeps whole.
pub(crate) const REPO_DISCOVERY_FAILED: &str = "Repo discovery failed";
/// The footer's gap between its children (`gap_3`).
const FOOTER_GAP: f32 = 12.;

/// Continue's widths as drawn: its button with "Continue #123", with
/// "Continue", and the Recent reads chevron beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ContinueWidths {
    pub full: f32,
    pub short: f32,
    pub chevron: f32,
}

/// How Continue is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContinueFit {
    pub shown: bool,
    pub short: bool,
    pub chevron: bool,
}

impl ContinueFit {
    pub(crate) const FULL: Self = Self {
        shown: true,
        short: false,
        chevron: true,
    };

    /// The room Continue takes in the header, its gap included.
    fn width(self, widths: Option<ContinueWidths>) -> f32 {
        let Some(w) = widths.filter(|_| self.shown) else {
            return 0.;
        };
        HEADER_GAP
            + if self.short { w.short } else { w.full }
            + if self.chevron { w.chevron } else { 0. }
    }
}

/// What the count line holds and what sits beside it.
pub(crate) struct HeaderParts<'a> {
    /// The line's parts with their widths.
    pub segments: &'a [(Segment, f32)],
    /// The " · " between two drawn parts.
    pub sep: f32,
    /// The short "Partial" mark's width, on a partial board: it stays
    /// beside the capsule when the line's sign of it goes ("partial
    /// results", or All open's "60 of 119 open" when that is the only one).
    pub partial_short: Option<f32>,
    /// Continue, when there is a place to continue.
    pub cont: Option<ContinueWidths>,
    /// What the view tabs give at their labels' widths.
    pub tabs: f32,
    /// The sync age and budget's width in the row, its gap included.
    pub status: f32,
}

/// The header as it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HeaderFit {
    /// The repository picker's width.
    pub picker: f32,
    /// Per segment of the line, whether it is drawn.
    pub keep: Vec<bool>,
    /// Whether the short "Partial" mark is drawn before the capsule.
    pub partial_short: bool,
    pub cont: ContinueFit,
    /// Whether the view tabs are at their labels' widths.
    pub tabs_fit: bool,
    /// Whether the sync age and budget are on the line below.
    pub status_below: bool,
}

impl HeaderFit {
    /// What this fit has given the counts slot beyond the full header.
    fn given(&self, cont: Option<ContinueWidths>, tabs: f32, status: f32) -> f32 {
        PICKER_WIDTH - self.picker + ContinueFit::FULL.width(cont) - self.cont.width(cont)
            + if self.tabs_fit { tabs } else { 0. }
            + if self.status_below { status } else { 0. }
    }

    /// The counts slot's width with the header at full size, from `slot`,
    /// its width as laid out with this fit.
    pub(crate) fn room_from(
        &self,
        slot: f32,
        cont: Option<ContinueWidths>,
        tabs: f32,
        status: f32,
    ) -> f32 {
        slot - self.given(cont, tabs, status)
    }
}

/// Fits the header into `room`, the width the count line's slot would have
/// with the picker at [`PICKER_WIDTH`] and Continue whole (`None` before the
/// first layout: everything, as before). Whole segments are dropped, never
/// cut; what still doesn't fit is clipped by the slot as before.
pub(crate) fn fit_header(room: Option<f32>, parts: &HeaderParts, gives: &[Give]) -> HeaderFit {
    let segments = parts.segments;
    let mut fit = HeaderFit {
        picker: PICKER_WIDTH,
        keep: vec![true; segments.len()],
        partial_short: false,
        cont: ContinueFit::FULL,
        tabs_fit: false,
        status_below: false,
    };
    let Some(room) = room else {
        return fit;
    };
    let need = |fit: &HeaderFit| -> f32 {
        let mut drawn: Vec<f32> = segments
            .iter()
            .zip(&fit.keep)
            .filter(|(_, keep)| **keep)
            .map(|((_, w), _)| *w)
            .collect();
        if fit.partial_short {
            drawn.extend(parts.partial_short);
        }
        drawn.iter().sum::<f32>() + parts.sep * drawn.len().saturating_sub(1) as f32
    };
    // The slot's width under `fit`, a point spared for rounding between
    // measuring and layout.
    let short =
        |fit: &HeaderFit| need(fit) + 1. - (room + fit.given(parts.cont, parts.tabs, parts.status));
    for give in gives {
        // A hundredth of a point: what the picker gave exactly may leave a
        // float's residue, which must not narrow the tabs.
        if short(&fit) <= 0.01 {
            break;
        }
        match give {
            Give::Segment(kind) => {
                for (keep, (segment, _)) in fit.keep.iter_mut().zip(segments) {
                    if segment == kind && *segment != Segment::NeedYou {
                        *keep = false;
                    }
                }
                let said_partial = *kind == Segment::Partial
                    || (*kind == Segment::Count
                        && !segments
                            .iter()
                            .any(|(segment, _)| *segment == Segment::Partial));
                if said_partial && parts.partial_short.is_some() {
                    fit.partial_short = true;
                }
            }
            Give::Picker => {
                fit.picker = (fit.picker - short(&fit).max(0.)).max(PICKER_FLOOR);
            }
            Give::Tabs => fit.tabs_fit = parts.tabs > 0.,
            Give::StatusBelow => fit.status_below = true,
            Give::Chevron if parts.cont.is_some() => fit.cont.chevron = false,
            Give::ShortContinue if parts.cont.is_some() => fit.cont.short = true,
            Give::DropContinue if parts.cont.is_some() => fit.cont.shown = false,
            Give::Chevron | Give::ShortContinue | Give::DropContinue => {}
        }
    }
    fit
}

/// Whether a segment of the header's count line is its "need you" phrase
/// (`nothing needs you`, `1 needs you`, `N need you`; core writes them).
fn is_need_you_segment(segment: &str) -> bool {
    segment.ends_with("need you") || segment.ends_with("needs you")
}

/// The header's "N need you" as the Needs you filter itself: a capsule in
/// the warning tone — the rows it counts are mostly amber — or the danger
/// tone while one of them is a danger row (critique D3), and when the
/// filter is on a mark and the link's edge, so "on" never rides on the
/// urgency colour alone. Built from the count, not the sentence, so "1
/// needs you" is a control too (Amp, 2026-10-21). With nothing needing
/// you it is plain muted text, still a control while the filter is on so
/// it can be cleared.
pub(super) fn needs_you_control(
    count: usize,
    on: bool,
    danger: bool,
    noun: RequestNoun,
    cx: &App,
) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let tone = if danger { theme.danger } else { theme.warning };
    let name: SharedString = format!("{NEEDS_YOU_TOGGLE_LABEL} ({count})").into();
    let phrase: SharedString = match count {
        0 => "nothing needs you".into(),
        1 => "1 needs you".into(),
        n => format!("{n} need you").into(),
    };
    let lit = count > 0;
    let tip = noun.needs_you_toggle_tooltip(on, count);
    // A div, not a Button: the framework's button paints its variant's
    // text colour over the content, so the capsule's tone would be lost.
    h_flex()
        .id("needs-you-filter")
        .h(px(crate::skin::CAPSULE_HEIGHT))
        .px(px(crate::skin::CAPSULE_PAD_X))
        .gap_1p5()
        .items_center()
        .rounded(px(crate::skin::CAPSULE_RADIUS))
        .text_size(type_size::SMALL)
        .flex_shrink_0()
        .cursor_pointer()
        .when(lit, |capsule| {
            capsule
                .bg(crate::skin::capsule_bg(tone, cx))
                .text_color(tone)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!lit, |capsule| capsule.text_color(theme.muted_foreground))
        .when(on, |capsule| capsule.border_1().border_color(theme.link))
        .hover(|style| style.bg(theme.muted))
        // Exposed as the toggle it is, like the quick filters beside it.
        .role(gpui::Role::CheckBox)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .aria_label(name)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .when(on, |capsule| {
            capsule.child(div().text_size(type_size::CAPTION).child("✓"))
        })
        .child(phrase)
}

/// The header's count line with its "need you" segment replaced by the
/// control that filters to those rows, the other counts as text around it.
/// The control keeps its width; the words around it shorten with an
/// ellipsis.
fn counts_line(segments: &[String], control: impl IntoElement, cx: &App) -> Div {
    let _ = cx;
    let control_at = segments
        .iter()
        .position(|segment| is_need_you_segment(segment));
    let mut control = Some(control);
    let mut line = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .whitespace_nowrap();
    for (ix, segment) in segments.iter().enumerate() {
        if ix > 0 {
            line = line.child(div().flex_shrink_0().child(" · "));
        }
        // The control is taken only at its own segment: taking it for every
        // segment would drop it on the first and leave the words in its place.
        let control_here = (control_at == Some(ix)).then(|| control.take()).flatten();
        match control_here {
            Some(control) => line = line.child(control),
            // The words give way before the control does.
            None => line = line.child(div().min_w_0().truncate().child(segment.to_string())),
        }
    }
    line
}

pub(super) fn view_toggle(
    id: &'static str,
    label: &'static str,
    count: usize,
    on: bool,
    dot: Option<gpui::Hsla>,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    // The one "on" recipe (`skin::on_control`: a ghost at rest, the link's
    // tint under the text's own ink when on — link ink on that fill falls
    // under AA in the light sets), in both skins since the 2026-10-21
    // critique (Classic's ten bordered boxes ranked nothing).
    let count_color = if on {
        theme.foreground
    } else {
        theme.muted_foreground
    };
    // The content is a row, not a label, so name it for screen readers.
    let name: SharedString = if count > 0 {
        format!("{label} ({count})").into()
    } else {
        label.into()
    };
    Button::new(id)
        .small()
        .toggled(on)
        // Below the row, as before gpui-component 0.13: its automatic
        // placement puts it above, over the header's counts and sync time.
        .tooltip_placement(gpui_component::Placement::Bottom)
        .map(|button| crate::skin::on_control(button, on, cx))
        .accessibility_label(name)
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                // On is said by a mark too, not by colour alone.
                .when(on, |row| {
                    row.child(div().text_size(type_size::CAPTION).child("✓"))
                })
                .when_some(dot.filter(|_| count > 0), |row, color| {
                    row.child(
                        div()
                            .size(px(crate::design::STATUS_DOT))
                            .rounded_full()
                            .bg(color),
                    )
                })
                .child(label)
                .children(crate::app::shots_probe(id))
                .when(count > 0, |row| {
                    row.child(
                        div()
                            .text_size(type_size::CAPTION)
                            .text_color(count_color)
                            .child(count.to_string()),
                    )
                }),
        )
}

/// One line of the compact Filters menu.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FiltersEntry {
    /// Stale, Agents or Approved, with its count.
    Quick {
        text: String,
        checked: bool,
        filter: QuickFilter,
    },
    /// A group's name, after a separator.
    Group(&'static str),
    /// A saved filter, by its place in the list.
    Saved {
        text: String,
        checked: bool,
        index: usize,
    },
}

/// Fill the Filters menu from its entries; a choice acts on `view` (the
/// scenes draw it with none).
pub(crate) fn fill_filters_menu(
    mut menu: gpui_component::menu::PopupMenu,
    entries: &[FiltersEntry],
    view: Option<gpui::WeakEntity<RootView>>,
) -> gpui_component::menu::PopupMenu {
    use gpui_component::menu::PopupMenuItem;
    for entry in entries {
        let view = view.clone();
        menu = match entry.clone() {
            FiltersEntry::Group(name) => menu.separator().label(name),
            FiltersEntry::Quick {
                text,
                checked,
                filter,
            } => menu.item(PopupMenuItem::new(text).checked(checked).on_click(
                move |_, window, cx| {
                    if let Some(view) = &view {
                        let _ = view
                            .update(cx, |this, cx| this.toggle_quick_filter(filter, window, cx));
                    }
                },
            )),
            FiltersEntry::Saved {
                text,
                checked,
                index,
            } => menu.item(PopupMenuItem::new(text).checked(checked).on_click(
                move |_, window, cx| {
                    if let Some(view) = &view {
                        let _ =
                            view.update(cx, |this, cx| this.apply_saved_filter(index, window, cx));
                    }
                },
            )),
        };
    }
    menu
}

/// The bookmark that marks a saved filter and Save filter….
fn bookmark(size: f32, color: gpui::Hsla) -> impl IntoElement {
    gpui::svg()
        .path("icons/bookmark.svg")
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

/// Save filter…: labelled, or the bookmark alone in the compact row; named
/// for screen readers either way.
fn save_filter_button(compact: bool, cx: &Context<RootView>) -> Button {
    use prmarmot_core::saved_filter as saved;
    let muted = cx.theme().muted_foreground;
    Button::new("save-filter")
        .xsmall()
        .ghost()
        .accessibility_label(saved::SAVE_BUTTON_NAME)
        .tooltip(saved::SAVE_BUTTON_NAME)
        .tooltip_placement(gpui_component::Placement::Bottom)
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(bookmark(11., muted))
                .when(!compact, |row| row.child(saved::SAVE_BUTTON)),
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_save_filter(window, cx)))
}

/// A saved filter's button: the quick filters' pressed look, a quiet
/// bookmark, the name (elided when long), and no count. Its tooltip, also
/// its accessible description, says the query and what a click does or
/// why it cannot.
fn saved_filter_button(
    button: super::saved_filters::SavedButton,
    cx: &Context<RootView>,
) -> Button {
    let theme = cx.theme();
    let unavailable = !button.unavailable.is_empty();
    let ink = if unavailable {
        theme.muted_foreground
    } else {
        theme.foreground
    };
    let index = button.index;
    Button::new(("saved-filter", index))
        .small()
        .toggled(button.applied)
        .tooltip_placement(gpui_component::Placement::Bottom)
        .map(|b| crate::skin::on_control(b, button.applied, cx))
        .accessibility_label(button.name)
        .tooltip(button.description)
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .text_color(ink)
                .when(button.applied, |row| {
                    row.child(div().text_size(type_size::CAPTION).child("✓"))
                })
                .child(bookmark(11., theme.muted_foreground))
                .child(button.label)
                .children(crate::app::shots_probe(match index {
                    0 => "saved-filter-0",
                    1 => "saved-filter-1",
                    _ => "saved-filter-2",
                })),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_saved_filter(index, window, cx);
        }))
}

/// One row of Forget reading position and viewed marks: "owner/repo #N",
/// and in full what it clears as its tooltip and its spoken name (design).
pub(crate) fn forget_row(
    ix: usize,
    place: &prmarmot_core::reader::place::Place,
    sign: char,
) -> PopupMenuItem {
    let label = SharedString::from(format!("{} {sign}{}", place.repo, place.number));
    let full = SharedString::from(prmarmot_core::reader::copy::forget_reading_position_of(
        &place.repo,
        sign,
        place.number,
    ));
    let tip = full.clone();
    PopupMenuItem::element(move |_, _| {
        let tip = tip.clone();
        div()
            .id(("forget-place", ix))
            .child(label.clone())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    })
    .accessibility_label(full)
}

/// The Recent reads menu (R36, R45): every saved place newest first, then
/// Forget reading position and viewed marks, and Clear. The board's
/// chevron and the reader's Recent reads both draw this one.
pub(crate) fn recent_reads_menu(
    view: gpui::WeakEntity<RootView>,
    menu: gpui_component::menu::PopupMenu,
    window: &mut Window,
    cx: &mut Context<gpui_component::menu::PopupMenu>,
) -> gpui_component::menu::PopupMenu {
    let Some(root) = view.upgrade() else {
        return menu;
    };
    let places = root.read(cx).state.read(cx).recent_places();
    let sign = root.read(cx).noun(cx).prefix();
    let now = chrono::Utc::now();
    let mut menu = menu.label(prmarmot_core::reader::copy::RECENT_READS);
    if root.read(cx).state.read(cx).reading_session_only {
        // A failed write keeps places in memory only (§6).
        menu = menu.label(crate::reader::places::SESSION_ONLY);
    }
    for place in &places {
        let label = crate::reader::places::recent_label(
            place,
            sign,
            &crate::reader::places::age(place.visited_at, now),
        );
        let view = view.clone();
        let place = place.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let place = place.clone();
            let _ = view.update(cx, |this, cx| this.open_place(place, window, cx));
        }));
    }
    let forget_view = view.clone();
    let forget = places.clone();
    menu.separator()
        // Its title says the Viewed marks go too (design); each row keeps
        // "owner/repo #N" and says in full what it clears, as its tooltip
        // and its spoken name.
        .submenu(
            prmarmot_core::reader::copy::FORGET_READING_POSITION,
            window,
            cx,
            move |mut sub, _, _| {
                for (ix, place) in forget.iter().enumerate() {
                    let view = forget_view.clone();
                    let id = place.pr_id.clone();
                    sub = sub.item(forget_row(ix, place, sign).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.state
                                .update(cx, |state, cx| state.forget_place(&id, cx))
                        });
                    }));
                }
                sub
            },
        )
        .item(
            PopupMenuItem::new("Clear reading history for this account\u{2026}").on_click(
                move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.confirm_clear_places(window, cx));
                },
            ),
        )
}

/// The footer's "3 selected" button with several rows selected, which opens
/// the selection's menu (the right-click one; Amp, hub 1406): its label.
pub(crate) fn selection_button_label(selected: usize) -> Option<String> {
    (selected > 1).then(|| prmarmot_core::status::selected_count_text(selected))
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The footer's selection button as last drawn, for the headless shots.
    pub(crate) static SHOTS_SELECTION_BUTTON: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// The footer's fit as last drawn.
    pub(crate) static SHOTS_FOOTER: std::cell::RefCell<Option<FooterFit>> =
        const { std::cell::RefCell::new(None) };
    /// Draw the header as on a host without a visible menu bar.
    pub(crate) static SHOTS_NO_MENU_BAR: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// The filter row's fit as last drawn.
    pub(crate) static SHOTS_TOOLS: std::cell::RefCell<Option<ToolsFit>> =
        const { std::cell::RefCell::new(None) };
    /// The header's status text as last drawn.
    pub(crate) static SHOTS_STATUS: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// The open search box's width on the wide row: wider with tokens, so the
/// words keep room to type.
pub(crate) fn search_box_width(chips: usize) -> f32 {
    300. + 110. * chips.min(3) as f32
}

/// The least a search box leaves for typing.
pub(crate) const SEARCH_TYPING: f32 = 120.;

/// The open search box's floor: the typing area, the icon, clear button and
/// one chip's room.
pub(crate) const SEARCH_FLOOR: f32 = 240.;

/// The filter row's trigger for Stale, Agents and Approved (Amp, hub 1562
/// 3b): "Filters", or "Filters 2" with two of them on. Changed, Needs you
/// and other search terms are not counted.
pub(crate) fn filters_label(on: usize) -> String {
    if on == 0 {
        "Filters".to_owned()
    } else {
        format!("Filters {on}")
    }
}

impl RootView {
    /// The Agents pill's tooltip: where only `agent_authors` names agents,
    /// what the setting matches; otherwise who opened the PRs it shows.
    pub(crate) fn agent_tooltip(&self, offers: Offers, noun: RequestNoun) -> String {
        let on = self.agent_filtering();
        if offers.humans {
            noun.agent_toggle_tooltip(on, self.counts.agent)
        } else {
            noun.agent_authors_toggle_tooltip(on)
        }
    }
}

/// What the filter row, its compact menus and the shortcut sheet offer on
/// the board's provider: only what it can serve (design ruling, 2026-12-11).
/// Read from the provider's capabilities, never its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Offers {
    /// Stale and `is:stale`: a review request's time.
    pub stale: bool,
    /// Agents and `is:agent`: who is a bot, or `agent_authors` names.
    pub agents: bool,
    /// `is:human`: who is a bot, which says who is a person.
    pub humans: bool,
    /// Smallest first: the change's size.
    pub smallest: bool,
    /// `is:conflict`: mergeability.
    pub conflict: bool,
}

impl Offers {
    /// Everything, as on GitHub.
    #[cfg(test)]
    pub(crate) const ALL: Self = Self {
        stale: true,
        agents: true,
        humans: true,
        smallest: true,
        conflict: true,
    };

    /// `agent_patterns`: `agent_authors` names someone, which serves the
    /// Agents filter where the provider cannot tell a bot.
    pub(crate) fn for_capabilities(
        capabilities: prmarmot_core::provider::Capabilities,
        agent_patterns: bool,
    ) -> Self {
        Self {
            stale: capabilities.review_request_times,
            agents: capabilities.bot_identity || agent_patterns,
            humans: capabilities.bot_identity,
            smallest: capabilities.change_size,
            conflict: capabilities.mergeability,
        }
    }

    /// Filters' choices offered, in their order.
    pub(crate) fn quick_filters(self) -> Vec<QuickFilter> {
        [
            (QuickFilter::Stale, self.stale),
            (QuickFilter::Agent, self.agents),
            (QuickFilter::Approved, true),
        ]
        .into_iter()
        .filter_map(|(filter, offered)| offered.then_some(filter))
        .collect()
    }

    /// The shortcut sheet's lines this provider can serve: the search
    /// grammar it cannot is left out, and of the mixed drafts-or-conflict
    /// row only drafts stays.
    pub(crate) fn sheet_lines<'a>(self, lines: SheetLines<'a>) -> SheetLines<'a> {
        lines
            .into_iter()
            .filter_map(|(what, keys)| match keys {
                "is:stale" if !self.stale => None,
                "is:agent is:human" if !self.agents => None,
                "is:agent is:human" if !self.humans => Some((
                    "Search PRs whose author matches your agent_authors setting",
                    "is:agent",
                )),
                "is:draft is:conflict" if !self.conflict => Some(("Search drafts", "is:draft")),
                _ => Some((what, keys)),
            })
            .collect()
    }
}

/// The Sort menu's choices for a view (Amp, hub 1562 3c): Smallest first
/// in the Review queue only, where the provider knows a change's size.
pub(crate) fn sort_choices(mode: Mode, offers: Offers) -> Vec<(Sort, &'static str)> {
    let mut choices = vec![
        (Sort::Wait, DEFAULT_ORDER),
        (Sort::Updated, RECENT_FIRST_TOGGLE_LABEL),
    ];
    if mode == Mode::Review && offers.smallest {
        choices.push((Sort::Smallest, SMALLEST_FIRST));
    }
    choices
}

/// The Sort menu's first choice: each section's own order.
pub(crate) const DEFAULT_ORDER: &str = "Default order";
/// The Review queue's size order, as its toggle and menu choice say.
pub(crate) const SMALLEST_FIRST: &str = "Smallest first";
/// The filter row's Sort trigger at the default order, or when the
/// choice's name has no room.
pub(crate) const SORT: &str = "Sort";

/// The filter row measured (Amp, hub 1562 3a): what the wide row needs
/// with Search expanded, and what the compact one needs without its
/// optional parts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToolsParts {
    /// The wide row: every pill, Search open at its floor with Open PR…
    /// (or closed, whichever is wider), paging and Details. The pin
    /// shortcuts are not counted.
    pub wide: f32,
    /// The wide row with Search open, its box at the floor: the room past
    /// it widens the box.
    pub wide_open: f32,
    /// The compact row with the Sort trigger reading "Sort" and, while
    /// Search is open, without the search box.
    pub compact: f32,
    /// What naming a chosen order on the Sort trigger adds.
    pub sort_name: f32,
    /// The open search box: its wide width, and the least that leaves a
    /// usable typing area.
    pub search: Option<(f32, f32)>,
}

/// How the filter row is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToolsFit {
    pub compact: bool,
    /// Whether the Sort trigger names a chosen order.
    pub sort_named: bool,
    /// The open search box's width.
    pub search: Option<f32>,
}

/// How much more room the wide row needs to come back once compact, so a
/// count that grows or shrinks by a digit never toggles the row.
const TOOLS_HYSTERESIS: f32 = 24.;

/// Fits the filter row into `room`: wide where it fits, else compact, its
/// Sort trigger named and its search box widened where there is room.
pub(crate) fn fit_tools(room: f32, parts: &ToolsParts, was_compact: bool) -> ToolsFit {
    let margin = if was_compact { TOOLS_HYSTERESIS } else { 0. };
    if parts.wide + margin <= room {
        // The box takes the room left after the wide controls, up to its
        // full width; its chips scroll inside it.
        let spare = (room - parts.wide_open).max(0.);
        return ToolsFit {
            compact: false,
            sort_named: false,
            search: parts
                .search
                .map(|(wide, least)| (least + spare).min(wide.max(least))),
        };
    }
    let mut left = room - parts.compact;
    if let Some((_, least)) = parts.search {
        left -= least;
    }
    let sort_named = parts.sort_name > 0. && parts.sort_name <= left;
    if sort_named {
        left -= parts.sort_name;
    }
    ToolsFit {
        compact: true,
        sort_named,
        search: parts
            .search
            .map(|(wide, least)| (least + left.max(0.)).min(wide.max(least))),
    }
}

/// What the footer gives up, in order, when its row doesn't fit (Amp, hub
/// 1574). Settings, Shortcuts, Retry repositories, the Enter hint, Esc and
/// the reader's control or the selection menu are never on it; every key
/// still works and Shortcuts lists them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterGive {
    /// With nothing selected, "Select one PR to read its changes." reads
    /// "Select one PR".
    ShortReason,
    /// The selection menu's "Shift+↑↓ extend" beside it.
    Legend,
    /// A key with its label, whole: a bare key teaches nothing.
    Hint(&'static str),
}

/// The footer's order of giving way: with several rows selected the
/// legend, then copy list, watch, snooze and copy URLs; otherwise the
/// disabled reader's sentence shortens before watch, snooze, refresh,
/// details and select go.
pub(crate) fn footer_gives(multi: bool) -> Vec<FooterGive> {
    use FooterGive::*;
    if multi {
        vec![Legend, Hint("Shift+Y"), Hint("w"), Hint("s"), Hint("y")]
    } else {
        vec![
            ShortReason,
            Hint("w"),
            Hint("s"),
            Hint("r"),
            Hint("Space"),
            Hint("↑↓"),
        ]
    }
}

/// What the footer's row holds, measured as drawn.
pub(crate) struct FooterParts<'a> {
    /// Each hint's key and its width with the gap after it.
    pub hints: &'a [(String, f32)],
    /// The disabled reader's sentence and its short form, when drawn.
    pub reason: Option<(f32, f32)>,
    /// The selection menu's legend, its gap included.
    pub legend: f32,
    /// Everything else the row draws, whatever its width, gaps included.
    pub fixed: f32,
}

/// The footer as it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FooterFit {
    /// Per hint, whether it is drawn.
    pub keep: Vec<bool>,
    pub short_reason: bool,
    pub legend: bool,
}

/// Fits the footer's row into `room`, giving up `gives` in order until it
/// fits. A window that never fits keeps what is never given up.
pub(crate) fn fit_footer(room: f32, parts: &FooterParts, gives: &[FooterGive]) -> FooterFit {
    let mut fit = FooterFit {
        keep: vec![true; parts.hints.len()],
        short_reason: false,
        legend: true,
    };
    let need = |fit: &FooterFit| -> f32 {
        let hints: f32 = parts
            .hints
            .iter()
            .zip(&fit.keep)
            .filter(|(_, keep)| **keep)
            .map(|((_, w), _)| *w)
            .sum();
        let reason = parts.reason.map_or(
            0.,
            |(full, short)| if fit.short_reason { short } else { full },
        );
        parts.fixed + hints + reason + if fit.legend { parts.legend } else { 0. } + 1.
    };
    for give in gives {
        if need(&fit) <= room {
            break;
        }
        match give {
            FooterGive::ShortReason => fit.short_reason = parts.reason.is_some(),
            FooterGive::Legend => fit.legend = false,
            FooterGive::Hint(key) => {
                for (keep, (held, _)) in fit.keep.iter_mut().zip(parts.hints) {
                    if held == key {
                        *keep = false;
                    }
                }
            }
        }
    }
    fit
}

/// The footer's keys with several rows selected; the first "key" is the
/// count, drawn as the selection menu's button.
pub(crate) fn multi_select_hints(selected: usize) -> Vec<(String, String)> {
    vec![
        (
            prmarmot_core::status::selected_count_text(selected),
            "Shift+↑↓ extend".into(),
        ),
        // Enter opens at most ten (Amp, hub 1562 4a): never "all" of more.
        (
            "⏎".into(),
            if selected > prmarmot_core::status::MAX_OPEN_TOGETHER {
                format!(
                    "open first {} in browser",
                    prmarmot_core::status::MAX_OPEN_TOGETHER
                )
            } else {
                "open all in browser".into()
            },
        ),
        ("y".into(), "copy URLs".into()),
        ("Shift+Y".into(), "copy list".into()),
        ("w".into(), "watch".into()),
        ("s".into(), "snooze".into()),
        ("Esc".into(), "clear".into()),
    ]
}

/// The footer's keys with one row (or none) selected. Where the provider
/// reads changes, the reader's labelled control stands after Space (hub
/// 1241 #2, [`reader_footer`]), where the `d` hint was.
pub(crate) fn single_row_hints() -> Vec<(String, String)> {
    vec![
        ("↑↓".into(), "select".into()),
        // Where it opens (Amp, hub 1406): Enter never opens the reader.
        ("⏎".into(), "open in browser".into()),
        ("Space".into(), "details".into()),
        ("w".into(), "watch".into()),
        ("s".into(), "snooze".into()),
        ("r".into(), "refresh".into()),
    ]
}

/// Where the caret is, for the footer's reader control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Caret {
    Nothing,
    Pr {
        saved: bool,
    },
    /// A section row or a placeholder.
    Other,
}

/// The footer's reader control (hub 1241 #2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReaderFooter {
    Hidden,
    /// Nothing selected: "Select one PR to read its changes."
    Disabled,
    Ready {
        saved: bool,
    },
}

/// Hidden without a reader, under a multi-selection (a click must never
/// break it) and on a section row or placeholder; disabled with nothing
/// selected; else Read changes, or Continue reading on a saved place. No
/// fetch decides it: a supported pull request whose first fetch may fail
/// still gets the control.
pub(crate) fn reader_footer(reads_changes: bool, multi: bool, caret: Caret) -> ReaderFooter {
    match caret {
        _ if !reads_changes || multi => ReaderFooter::Hidden,
        Caret::Nothing => ReaderFooter::Disabled,
        Caret::Pr { saved } => ReaderFooter::Ready { saved },
        Caret::Other => ReaderFooter::Hidden,
    }
}

/// One section's rows of the shortcut sheet: what, then its keys.
pub(crate) type SheetLines<'a> = Vec<(&'a str, &'a str)>;

const FILTER_SHORTCUTS: &str = "Filter shortcuts";

fn clear_shortcuts(field: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    field.update(cx, |input, cx| {
        input.clean(window, cx);
        input.focus(window, cx);
    });
}

fn filter_shortcuts(sections: &mut Vec<(Option<&str>, SheetLines<'_>)>, query: &str) {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return;
    }
    let chord = |text: &str| {
        text.replace("command", "cmd")
            .replace('⌘', "cmd")
            .replace("control", "ctrl")
            .replace("escape", "esc")
            .replace("return", "enter")
            .replace('⏎', "enter")
            .replace('←', "left")
            .replace('→', "right")
            .replace('↑', "up")
            .replace('↓', "down")
            .replace('⌫', "backspace")
            .replace("delete", "backspace")
            .replace(['+', ' '], "")
    };
    let key = chord(&query);
    sections.retain_mut(|(_, rows)| {
        rows.retain(|(label, keys)| {
            let keys = keys.to_lowercase();
            label.to_lowercase().contains(&query)
                || keys.contains(&query)
                || (!key.is_empty() && chord(&keys).contains(&key))
        });
        !rows.is_empty()
    });
}

#[test]
fn shortcut_filter_finds_symbols_by_key_name() {
    let rows = [("", "←"), ("", "→"), ("", "↑"), ("", "↓"), ("", "⌫")];
    for (name, symbol) in [
        ("left", "←"),
        ("right", "→"),
        ("up", "↑"),
        ("down", "↓"),
        ("backspace", "⌫"),
        ("delete", "⌫"),
    ] {
        let mut sections = vec![(None, rows.to_vec())];
        filter_shortcuts(&mut sections, name);
        assert_eq!(sections, [(None, vec![("", symbol)])], "{name}");
    }
}

/// In a sheet the standing thumb is the cue that more follows, so it
/// stands at 3:1 against the sheet even when the pointer is elsewhere.
/// Keep it easy to grab even on a long description in a short window.
pub(super) fn sheet_scrollbar(scroll: &gpui::ScrollHandle, cx: &App) -> impl IntoElement {
    let (rest, hover) = crate::design::sheet_thumb(cx.theme());
    gpui_component::scroll::Scrollbar::vertical(scroll)
        .mode(gpui_component::scroll::ScrollbarMode::Always)
        .styles(|styles| {
            styles
                .thumb(|thumb| thumb.bg(rest).min_length(px(72.)))
                .thumb_hover(|thumb| thumb.bg(hover))
                .thumb_active(|thumb| thumb.bg(hover))
        })
}

/// Scroll a sheet by a key: a line with ↑ and ↓, a
/// page with Page Up and Page Down, the ends with Home and End. True when
/// the key is one of them (even at an end, so it does nothing else).
pub(crate) fn sheet_scroll_key(scroll: &gpui::ScrollHandle, key: &gpui::Keystroke) -> bool {
    if key.modifiers.modified() {
        return false;
    }
    let max = f32::from(scroll.max_offset().y).max(0.);
    let page = (f32::from(scroll.bounds().size.height) - SHEET_LINE).max(SHEET_LINE);
    let down = -f32::from(scroll.offset().y);
    let to = match key.key.as_str() {
        "up" => down - SHEET_LINE,
        "down" => down + SHEET_LINE,
        "pageup" => down - page,
        "pagedown" => down + page,
        "home" => 0.,
        "end" => max,
        _ => return false,
    };
    let offset = scroll.offset();
    scroll.set_offset(gpui::point(offset.x, px(-to.clamp(0., max))));
    true
}

/// One step of the sheet's keys: about one line and its gap.
const SHEET_LINE: f32 = 32.;

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The open shortcut sheet's list, for the scenes.
    pub(crate) static SHOTS_SHEET_SCROLL: std::cell::RefCell<Option<gpui::ScrollHandle>> =
        const { std::cell::RefCell::new(None) };
}

/// The shortcut sheet's sections in order, each under its heading (none for
/// the board's own when it comes first): the reader's keys first while
/// reading, after the board's otherwise, and not at all where the provider
/// has no reader (its board lines already leave out the ways in).
pub(crate) fn sheet_sections<'a>(
    reading: bool,
    reads_changes: bool,
    board: SheetLines<'a>,
    reader: SheetLines<'a>,
) -> Vec<(Option<&'static str>, SheetLines<'a>)> {
    if reading {
        vec![(Some("Reader"), reader), (Some("Board"), board)]
    } else if reads_changes {
        vec![(None, board), (Some("Reader"), reader)]
    } else {
        vec![(None, board)]
    }
}

/// The board's rows of the shortcut sheet. Keys as typed (Amp, hub 1364):
/// a bare letter in lowercase, Shift spelled out as `Shift+`, never a
/// capital to mean Shift; ⌘ stays on macOS, `Ctrl+` elsewhere.
pub(crate) fn board_sheet_lines(
    noun: prmarmot_core::provider::RequestNoun,
    mac: bool,
    views: &str,
    reads_changes: bool,
    reads_descriptions: bool,
) -> Vec<(&str, &str)> {
    let mut lines: Vec<(&str, &str)> = vec![
        (noun.choose("Select a PR", "Select an MR"), "↑ / ↓"),
        (
            noun.choose("Select several PRs", "Select several MRs"),
            if mac {
                "Shift-click, ⌘-click, Shift+↑ / Shift+↓, ⌘A"
            } else {
                "Shift-click, Ctrl-click, Shift+↑ / Shift+↓, Ctrl+A"
            },
        ),
        (
            noun.choose("Open selected PRs", "Open selected MRs"),
            "Enter / o",
        ),
        (
            noun.choose("Copy selected PR URLs", "Copy selected MR URLs"),
            "y",
        ),
        (
            noun.choose(
                "Copy selected PRs as a list (one PR: its group)",
                "Copy selected MRs as a list (one MR: its group)",
            ),
            "Shift+Y",
        ),
        (
            noun.choose(
                "Watch / unwatch selected PRs",
                "Watch / unwatch selected MRs",
            ),
            "w",
        ),
        (
            noun.choose("Snooze selected PRs", "Snooze selected MRs"),
            "s",
        ),
        ("Pick a snooze choice in its dialog", "1 2 3 …"),
        ("Fold / unfold the selected section", "c"),
        (views, "1 / 2 / 3"),
        ("Switch queue", "v"),
        ("Refresh", "r"),
        (
            noun.choose("Search loaded PRs", "Search loaded MRs"),
            if mac { "/ or ⌘F" } else { "/ or Ctrl+F" },
        ),
    ];
    // The overview's `i` beside `d` (design): right under the changes
    // line, before Continue last read and Open PR….
    let mut reader = reader_entry_lines(noun, mac, reads_changes);
    let beside_d = reader.len().min(1);
    reader.splice(
        beside_d..beside_d,
        overview_entry_lines(noun, reads_descriptions),
    );
    lines.extend(reader);
    // The grammar's lines are core's, so the iPad teaches the same.
    lines.extend(noun.search_help());
    lines.extend([
        ("Remove the last search filter", "⌫ in empty search"),
        (
            noun.choose("Toggle selected PR details", "Toggle selected MR details"),
            "Space",
        ),
        ("Cycle theme", "t"),
        ("Settings", if mac { "⌘," } else { "Ctrl+," }),
        ("Close dialog or details", "Esc"),
        ("Quit", if mac { "⌘Q" } else { "Ctrl+Q" }),
    ]);
    lines
}

/// The board sheet's reader entries, where the provider reads changes:
/// `d` and Mod-Enter read the selected row's changes, Shift+D continues.
pub(crate) fn reader_entry_lines(
    noun: prmarmot_core::provider::RequestNoun,
    mac: bool,
    reads_changes: bool,
) -> Vec<(&'static str, &'static str)> {
    if !reads_changes {
        return Vec::new();
    }
    vec![
        (
            noun.choose(
                "Read the selected PR's changes",
                "Read the selected MR's changes",
            ),
            if mac { "d / ⌘⏎" } else { "d / Ctrl+Enter" },
        ),
        // The command's name, as View → Continue Last Read (Amp, hub 1562 6a).
        ("Continue last read", "Shift+D"),
        // Hub 1411 Task 4: one PR by link or number, from anywhere.
        (
            prmarmot_core::reader::copy::open_request(noun),
            if mac { "⌘O" } else { "Ctrl+O" },
        ),
    ]
}

/// The board sheet's overview entry, where the provider reads descriptions
/// (not where it reads changes): `i` opens the selected row's overview.
pub(crate) fn overview_entry_lines(
    noun: prmarmot_core::provider::RequestNoun,
    reads_descriptions: bool,
) -> Vec<(&'static str, &'static str)> {
    if !reads_descriptions {
        return Vec::new();
    }
    vec![(
        noun.choose(
            "Read the selected PR's overview",
            "Read the selected MR's overview",
        ),
        "i",
    )]
}

/// The Search button's tooltip. GitLab's unit is a project; the grammar
/// keeps `repo:`.
pub(crate) fn search_tooltip(noun: RequestNoun, all_open: bool, key: &str) -> String {
    let request = noun.short();
    let place = noun.choose("repository", "project");
    if all_open {
        format!("Filter open {request}s (/ or {key}). Click a label or author, or type label: or author:, to search the whole {place}; other words filter the loaded {request}s.")
    } else {
        format!("Filter loaded {request}s (/ or {key}). Type label:, author:, repo:, is:, state:approved, or ci:fail, or click a label, author, or {place}.")
    }
}

/// The two notes under the Shortcuts list, in the provider's words.
pub(crate) fn shortcut_notes(noun: RequestNoun) -> [&'static str; 2] {
    [
        noun.choose(
            "Clicking a label, author, or repository in the table adds it to the search. Quote values with spaces: label:\"help wanted\".",
            "Clicking a label, author, or project in the table adds it to the search. Quote values with spaces: label:\"help wanted\".",
        ),
        "Dashboard shortcuts pause while you type. Arrow keys, Enter, and Space act on the focused control.",
    ]
}

#[cfg(test)]
mod forget_row_tests {
    use super::forget_row;
    use gpui_component::menu::PopupMenuItem;
    use prmarmot_core::reader::place::{Anchor, AnchorKind, Place};

    /// Design: a Forget row reads "owner/repo #N" and is named in full,
    /// with what it clears, for VoiceOver (its tooltip says the same).
    #[test]
    fn a_forget_row_is_named_with_what_it_clears() {
        let place = Place {
            pr_id: "PR_128".into(),
            repo: "demo-labs/atlas".into(),
            number: 128,
            inserted: 0,
            visited_at: chrono::Utc::now(),
            base_ref: "main".into(),
            base_oid: None,
            head_oid: None,
            anchor: Anchor {
                kind: AnchorKind::Line,
                path: "src/turns.rs".into(),
                side: None,
                line: Some(1),
                blob: None,
                renamed_from: None,
                thread_id: None,
            },
            threads_visit_cutoff: None,
            viewed: Vec::new(),
            unviewed: Vec::new(),
            finished_at: None,
        };
        let PopupMenuItem::ElementItem {
            accessibility_label,
            ..
        } = forget_row(0, &place, '#')
        else {
            panic!("a Forget row draws its own element");
        };
        assert_eq!(
            accessibility_label.as_deref(),
            Some(
                "Clear the saved reading position and viewed marks for demo-labs/atlas#128 on this computer."
            )
        );
    }
}

#[cfg(test)]
mod project_word_tests {
    use super::{search_tooltip, shortcut_notes};
    use prmarmot_core::provider::RequestNoun;

    #[test]
    fn saved_and_incoming_counts_are_distinct() {
        use super::{loading_labels, FetchStep};
        let page = Some(FetchStep::MorePages {
            loaded: 60,
            total: Some(119),
        });
        let saved = loading_labels(RequestNoun::Pull, Some(180), true, 20, None, page).unwrap();
        assert_eq!(saved.0, "Saved 3m ago · You can open PRs while we update.");
        assert_eq!(saved.1, "Saved 3m ago · Updating…");
        let empty = loading_labels(RequestNoun::Merge, Some(180), false, 20, None, page).unwrap();
        assert_eq!(empty.0, saved.1);
        let first = loading_labels(RequestNoun::Pull, None, true, 60, Some(119), page).unwrap();
        assert_eq!(first.0, "60 of 119 PRs loaded · Loading more…");
        assert_eq!(first.1, "60 loaded · Loading more…");
        let turns = loading_labels(
            RequestNoun::Merge,
            None,
            true,
            1,
            None,
            Some(FetchStep::Turns),
        )
        .unwrap();
        assert_eq!(turns.0, "1 MR loaded · Checking open threads…");
    }

    /// GitHub's (and Pushin's) words are what they were; GitLab's name a
    /// project. The `repo:` syntax is the same on both.
    #[test]
    fn gitlab_tooltips_and_notes_name_the_project() {
        assert_eq!(
            search_tooltip(RequestNoun::Pull, true, "⌘F"),
            "Filter open PRs (/ or ⌘F). Click a label or author, or type label: or author:, to search the whole repository; other words filter the loaded PRs."
        );
        assert_eq!(
            search_tooltip(RequestNoun::Pull, false, "⌘F"),
            "Filter loaded PRs (/ or ⌘F). Type label:, author:, repo:, is:, state:approved, or ci:fail, or click a label, author, or repository."
        );
        assert_eq!(
            search_tooltip(RequestNoun::Merge, true, "⌘F"),
            "Filter open MRs (/ or ⌘F). Click a label or author, or type label: or author:, to search the whole project; other words filter the loaded MRs."
        );
        assert_eq!(
            search_tooltip(RequestNoun::Merge, false, "⌘F"),
            "Filter loaded MRs (/ or ⌘F). Type label:, author:, repo:, is:, state:approved, or ci:fail, or click a label, author, or project."
        );
        assert_eq!(
            shortcut_notes(RequestNoun::Pull),
            [
                "Clicking a label, author, or repository in the table adds it to the search. Quote values with spaces: label:\"help wanted\".",
                "Dashboard shortcuts pause while you type. Arrow keys, Enter, and Space act on the focused control.",
            ]
        );
        let gitlab = shortcut_notes(RequestNoun::Merge);
        assert!(gitlab[0].starts_with("Clicking a label, author, or project in the table"));
        assert_eq!(gitlab[1], shortcut_notes(RequestNoun::Pull)[1]);
    }
}
