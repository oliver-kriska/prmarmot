//! A pull request's description, read on demand: a short preview in Details
//! and the PR overview, a reading page in the same window with the title,
//! the Note, the full description and a way to the conversation. The load
//! rule (when to ask, what is kept) is core's `reader::description::Loads`;
//! this file only runs its steps and draws what it says.

use super::*;
use gpui::{KeyDownEvent, ScrollHandle};
use prmarmot_core::reader::description::{self, Description, Key, Loads, Shown, Step};

mod find;
mod peek;

/// The open overview: which row, whether its facts are shown, and where it
/// is scrolled. The board under it is kept as it was.
pub(super) struct OverviewPage {
    pub(super) row_id: String,
    /// The row as last seen, so a refresh that drops it leaves the page
    /// readable until Back.
    pub(super) row: BoardRow,
    pub(super) facts_open: bool,
    pub(super) scroll: ScrollHandle,
    pub(super) focus: FocusHandle,
    find: Option<find::Search>,
    pub(super) landed_bot: Option<String>,
    /// The pictures this visit draws, bounded for the whole page.
    media: std::rc::Rc<crate::reader::media::PageMedia>,
}

/// The description loads of one connection.
#[derive(Default)]
pub(super) struct Descriptions {
    pub(super) loads: Loads,
    /// The connection the loads belong to (`AppState::connection`): every
    /// sign-in starts over, so one account's descriptions never show to
    /// another.
    connection: u64,
    /// The wait before a resting selection asks; replacing it drops it.
    settle: Option<gpui::Task<()>>,
    /// The one request out. Never replaced while it runs (the load rule
    /// keeps one in flight); dropped with the connection's loads. The `gh`
    /// it started finishes either way and its answer is dropped.
    fetch: Option<gpui::Task<()>>,
    /// Redraws a rate limit's countdown; dropped with the loads.
    pause_tick: Option<gpui::Task<()>>,
    /// Draws once more when a slow re-read starts saying "Updating
    /// description…" (a view keeps its frame until told); one task.
    updating_mark: Option<gpui::Task<()>>,
    /// Scenes: hold the next request instead of sending it (`Some(None)`),
    /// then the request held, answered by `shots_answer_held`.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) held: Option<Option<description::Key>>,
    /// The clock the load rule's budget is counted on.
    origin: Option<std::time::Instant>,
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The text each drawn description preview shows, by row; and the
    /// overview's description as drawn, in plain text. Scenes read what was
    /// drawn, not the response it came from.
    /// Details' kept-description line as last drawn: `""` for none.
    pub(crate) static SHOTS_DRAWN_DETAIL_KEPT: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
    pub(crate) static SHOTS_DRAWN_PREVIEW: std::cell::RefCell<std::collections::HashMap<String, String>> =
        Default::default();
    pub(crate) static SHOTS_DRAWN_OVERVIEW: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// The overview's line over a kept description as last rendered: `""`
    /// for none; untouched when the page was not rendered again.
    pub(crate) static SHOTS_DRAWN_KEPT_LINE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// How often the one-second mark told the view to draw again.
    pub(crate) static SHOTS_UPDATING_MARKS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Lucide's external-link mark (ISC), after the overview's Open on GitHub.
pub(crate) const EXTERNAL_LINK_ICON: &str = "icons/external-link.svg";

/// The focus handles of the description's and the overview's controls:
/// each is a real tab stop that Enter and Space activate (design review,
/// hub 1800 #3); scenes read where the keyboard is from them.
pub(crate) struct Keys {
    pub(crate) read_overview: gpui::FocusHandle,
    pub(crate) find: gpui::FocusHandle,
    pub(crate) facts: gpui::FocusHandle,
    pub(crate) conversation: gpui::FocusHandle,
    pub(crate) retry: gpui::FocusHandle,
    /// The overview page's Try again over a kept description.
    pub(crate) kept_retry: gpui::FocusHandle,
    pub(crate) jump: gpui::FocusHandle,
    pub(crate) load_earlier: gpui::FocusHandle,
    /// Try again after the newest page failed, and after an earlier one.
    pub(crate) conversation_retry: gpui::FocusHandle,
    pub(crate) earlier_retry: gpui::FocusHandle,
    /// The first entry of an earlier page, when the control that asked for
    /// it is gone (not a tab stop).
    pub(crate) arrived_entry: gpui::FocusHandle,
}

impl Keys {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            read_overview: cx.focus_handle(),
            find: cx.focus_handle(),
            facts: cx.focus_handle(),
            conversation: cx.focus_handle(),
            retry: cx.focus_handle(),
            kept_retry: cx.focus_handle(),
            jump: cx.focus_handle(),
            load_earlier: cx.focus_handle(),
            conversation_retry: cx.focus_handle(),
            earlier_retry: cx.focus_handle(),
            arrived_entry: cx.focus_handle(),
        }
    }
}

/// How often a rate limit's countdown is redrawn.
const PAUSE_TICK_MS: u64 = 30_000;

/// Why a description request failed, and how long a rate limit asks to wait
/// (GitHub's retry-after or reset, clamped by core).
pub(super) fn failure_of(
    transport: &dyn prmarmot_core::provider::Provider,
    error: &prmarmot_core::github::GhError,
) -> (description::Failure, Option<u64>) {
    use prmarmot_core::github::{rate_limit::rate_limited_wait_secs, GhError};
    match error {
        GhError::RateLimited {
            reset_epoch,
            retry_after_secs,
        }
        | GhError::ProviderRateLimited {
            reset_epoch,
            retry_after_secs,
            ..
        } => {
            let now = chrono::Local::now().timestamp().max(0) as u64;
            (
                description::Failure::RateLimited,
                Some(rate_limited_wait_secs(*reset_epoch, *retry_after_secs, now)),
            )
        }
        error if transport.gave_up(error) => (description::Failure::GaveUp, None),
        error if transport.too_old_for(error) => (description::Failure::TooOld, None),
        _ => (description::Failure::Refused, None),
    }
}

impl Descriptions {
    /// [`Descriptions::now`] without starting the clock (0 before it starts).
    pub(super) fn peek(&self, cx: &App) -> u64 {
        self.origin.map_or(0, |origin| {
            let now = cx.background_executor().now();
            u64::try_from(now.saturating_duration_since(origin).as_millis()).unwrap_or(u64::MAX)
        })
    }

    /// Milliseconds on the executor's clock, the one its timers run on.
    pub(super) fn now(&mut self, cx: &App) -> u64 {
        let now = cx.background_executor().now();
        let origin = *self.origin.get_or_insert(now);
        u64::try_from(now.saturating_duration_since(origin).as_millis()).unwrap_or(u64::MAX)
    }
}

/// The design's reading column (Juice, 2026-12-11): 660 px at most, so a
/// line stays within about 80 characters at 13.5 px.
const READING_COLUMN: f32 = 660.;

fn description_host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Which description a row is, for the signed-in account.
pub(super) fn key_for(row: &BoardRow, me: Option<&str>) -> Key {
    Key {
        account: me.unwrap_or_default().to_owned(),
        host: description_host(&row.url),
        repo: row.repo.clone(),
        number: row.number,
        updated_at: row.updated_at.clone(),
    }
}

/// The title as the provider has it; the board's cleaned one on a row saved
/// before rows kept it.
pub(super) fn exact_title(row: &BoardRow) -> &str {
    if row.authored_title.is_empty() {
        &row.title
    } else {
        &row.authored_title
    }
}

impl RootView {
    /// The topmost description: the reader's sheet, Overview or Details.
    fn description_target(&self, cx: &App) -> Option<Key> {
        let state = self.state.read(cx);
        if !state.transport.reads_descriptions() {
            return None;
        }
        let me = state.me.as_deref();
        if self.reader_description.is_some() {
            // A layer switch or Open PR can leave a different row selected.
            let target = self.reader.as_ref()?.0.read(cx).target();
            let row = state
                .rows
                .iter()
                .find(|row| row.number == target.number && row.repo == target.repo);
            return Some(match row {
                Some(row) => key_for(row, me),
                None => Key {
                    account: me.unwrap_or_default().to_owned(),
                    host: description_host(&target.url),
                    repo: target.repo.clone(),
                    number: target.number,
                    updated_at: None,
                },
            });
        }
        if let Some(page) = &self.overview {
            return Some(key_for(&page.row, me));
        }
        if !self.details_open || self.reader.is_some() {
            return None;
        }
        let table = self.table.read(cx);
        if table.delegate().multi_active() {
            return None;
        }
        let row = table
            .selected_row()
            .and_then(|ix| table.delegate().row(ix))?;
        Some(key_for(row, me))
    }

    /// The selection, Details or the board changed: ask for the description
    /// now (`explicit`), after the selection rests, or not at all.
    pub(super) fn refresh_description(&mut self, explicit: bool, cx: &mut Context<Self>) {
        let connection = self.state.read(cx).connection;
        if self.descriptions.connection != connection {
            if let Some(page) = &mut self.overview {
                page.find = None;
                page.landed_bot = None;
            }
            self.descriptions = Descriptions {
                connection,
                ..Descriptions::default()
            };
        }
        let target = self.description_target(cx);
        let now = self.descriptions.now(cx);
        let step = self.descriptions.loads.select(target, explicit, now);
        self.run_description_step(step, cx);
    }

    /// Try again, after a failed read.
    pub(super) fn retry_description(&mut self, cx: &mut Context<Self>) {
        let now = self.descriptions.now(cx);
        let step = self.descriptions.loads.retry(now);
        self.run_description_step(step, cx);
        cx.notify();
    }

    fn run_description_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Nothing => {}
            Step::Wait {
                generation,
                after_ms,
            } => {
                // As the board's filter debounce: one stored timer, replaced
                // by the next change.
                self.descriptions.settle = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(after_ms))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let now = this.descriptions.now(cx);
                        let step = this.descriptions.loads.due(generation, now);
                        this.run_description_step(step, cx);
                        cx.notify();
                    });
                }));
            }
            Step::Fetch(key) => {
                self.mark_when_updating(&key, cx);
                #[cfg(all(test, feature = "shots"))]
                if let Some(held) = self.descriptions.held.as_mut() {
                    *held = Some(key);
                    return;
                }
                let transport = self.state.read(cx).transport.clone();
                let connection = self.descriptions.connection;
                // An answer for a row no longer shown is kept, not shown
                // (core's rule).
                self.descriptions.fetch = Some(cx.spawn(async move |this, cx| {
                    let (repo, number) = (key.repo.clone(), key.number);
                    let answer = cx
                        .background_spawn(async move {
                            transport
                                .description(&repo, number)
                                .map_err(|e| failure_of(transport.as_ref(), &e))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.descriptions.connection != connection {
                            return;
                        }
                        this.description_arrived(&key, answer, cx);
                    });
                }));
            }
        }
    }

    fn description_arrived(
        &mut self,
        key: &description::Key,
        answer: Result<Description, (description::Failure, Option<u64>)>,
        cx: &mut Context<Self>,
    ) {
        let now = self.descriptions.now(cx);
        let answer = answer.map_err(|(why, wait_secs)| {
            if let Some(secs) = wait_secs {
                self.descriptions.loads.pause.hit(now, secs * 1000);
            }
            why
        });
        let step = self.descriptions.loads.arrived(key, answer, now);
        // An answer before the mark: nothing to say any more.
        if self.descriptions.loads.updating_at(key).is_none() {
            self.descriptions.updating_mark = None;
        }
        self.tick_while_paused(cx);
        self.run_description_step(step, cx);
        self.recount_overview(cx);
        // GPUI Fast keeps the last frame of a view until something it read
        // changes: the loads are read in render, so the view that draws
        // them is told.
        cx.notify();
    }

    /// Scenes: hold the next description request (see `Descriptions::held`).
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_hold_descriptions(&mut self) {
        self.descriptions.held = Some(None);
    }

    /// Scenes: a description request is held.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_holding(&self) -> bool {
        matches!(self.descriptions.held, Some(Some(_)))
    }

    /// Scenes: answer the request held (`Descriptions::held`) and stop
    /// holding.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_answer_held(
        &mut self,
        answer: Result<Description, description::Failure>,
        cx: &mut Context<Self>,
    ) {
        let key = self
            .descriptions
            .held
            .take()
            .flatten()
            .expect("a request is held");
        self.description_arrived(&key, answer.map_err(|why| (why, None)), cx);
    }

    /// A newer version read over a kept one says so after a second: one
    /// redraw then, replaced by the next request's.
    fn mark_when_updating(&mut self, key: &description::Key, cx: &mut Context<Self>) {
        let now = self.descriptions.now(cx);
        self.descriptions.updating_mark = match self.descriptions.loads.updating_at(key) {
            Some(at) if at > now => Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(at - now))
                    .await;
                let _ = this.update(cx, |_, cx| {
                    #[cfg(all(test, feature = "shots"))]
                    SHOTS_UPDATING_MARKS.with(|marks| marks.set(marks.get() + 1));
                    cx.notify();
                });
            })),
            _ => None,
        };
    }

    pub(super) fn description_shown(&self, row: &BoardRow, cx: &App) -> Shown {
        let me = self.state.read(cx).me.clone();
        let now = self.descriptions.peek(cx);
        self.descriptions
            .loads
            .shown_for_at(&key_for(row, me.as_deref()), now)
    }

    /// While a rate limit pauses requests, its line counts down: the view
    /// that reads the clock in render is told every half minute, and once
    /// more at the end (GPUI Fast keeps a frame until told). One task.
    pub(super) fn tick_while_paused(&mut self, cx: &mut Context<Self>) {
        let now = self.descriptions.now(cx);
        if self.descriptions.loads.pause.left(now).is_none() {
            return;
        }
        self.descriptions.pause_tick = Some(cx.spawn(async move |this, cx| loop {
            let left = this
                .update(cx, |this, cx| {
                    let now = this.descriptions.now(cx);
                    this.descriptions.loads.pause.left(now)
                })
                .ok()
                .flatten();
            let Some(left) = left else {
                let _ = this.update(cx, |_, cx| cx.notify());
                break;
            };
            cx.background_executor()
                .timer(Duration::from_millis(left.min(PAUSE_TICK_MS)))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }));
    }

    /// Details' description: up to four lines of its first meaningful block
    /// and Read overview, or what stands in for it. `None` where the
    /// provider has no descriptions.
    pub(super) fn render_description_preview(
        &self,
        row: &BoardRow,
        right: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.state.read(cx).transport.reads_descriptions() {
            return None;
        }
        let theme = cx.theme();
        let shown = self.description_shown(row, cx);
        let quiet_line = |text: String| {
            div()
                .text_size(type_size::SMALL)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let lines = if right { description::PREVIEW_LINES } else { 2 };
        let provider_name = self.state.read(cx).transport.display_name();
        let body: AnyElement = match &shown {
            // The space stays reserved, saying nothing, while the selection
            // settles; "Loading description…" once the request went out.
            Shown::Idle => div().h(type_size::BODY * 1.4).into_any_element(),
            Shown::Ready(found) | Shown::Outdated { found, .. } | Shown::Updating { found, .. } => {
                match description::preview_text(found.blocks()) {
                    None => {
                        #[cfg(all(test, feature = "shots"))]
                        SHOTS_DRAWN_PREVIEW.with(|drawn| {
                            drawn
                                .borrow_mut()
                                .insert(row.id.clone(), description::EMPTY.into())
                        });
                        quiet_line(description::EMPTY.into()).into_any_element()
                    }
                    Some(preview) => {
                        #[cfg(all(test, feature = "shots"))]
                        SHOTS_DRAWN_PREVIEW.with(|drawn| {
                            drawn
                                .borrow_mut()
                                .insert(row.id.clone(), preview.text.clone())
                        });
                        let linked = description::preview(found.blocks()).and_then(|block| {
                            crate::reader::markdown::linked_preview(
                                &format!("detail-{}", row.id),
                                block,
                                cx,
                            )
                        });
                        div()
                            .id(SharedString::from(format!("detail-description-{}", row.id)))
                            .role(gpui::Role::Paragraph)
                            .when(linked.is_none(), |p| p.aria_label(preview.text.clone()))
                            .text_size(type_size::BODY)
                            .when(preview.code, |text| {
                                text.font_family(theme.mono_font_family.clone())
                                    .text_size(type_size::SMALL)
                            })
                            .text_ellipsis()
                            .line_clamp(lines)
                            .child(linked.unwrap_or_else(|| preview.text.into_any_element()))
                            .into_any_element()
                    }
                }
            }
            standing => {
                quiet_line(description::standing_line(standing, provider_name).unwrap_or_default())
                    .into_any_element()
            }
        };
        let failed = matches!(
            shown,
            Shown::Failed { .. } | Shown::Paused { .. } | Shown::Outdated { .. }
        );
        // A kept version's line: the refresh failed, or it is read again.
        let kept_line = match &shown {
            Shown::Outdated { .. } | Shown::Updating { .. } => {
                description::standing_line(&shown, provider_name)
            }
            _ => None,
        };
        #[cfg(all(test, feature = "shots"))]
        SHOTS_DRAWN_DETAIL_KEPT
            .with(|kept| *kept.borrow_mut() = kept_line.clone().unwrap_or_default());
        // Link-styled buttons: tab stops with visible focus that Enter and
        // Space activate, named by their words.
        // The kit's link: underlined at rest, never colour alone (design
        // answer, 2026-12-11).
        let link = |id: &'static str, label: SharedString| {
            Button::new(SharedString::from(format!("{id}-{}", row.id)))
                .link()
                .small()
                .label(label)
        };
        let url = row.url.clone();
        let provider = self.state.read(cx).transport.display_name();
        // Try again stays where it was while the read it asked runs.
        let retrying = matches!(shown, Shown::Updating { asked: true, .. });
        let actions = h_flex()
            .gap_3()
            .when(failed || retrying, |actions| {
                actions
                    .child(
                        div()
                            .relative()
                            .children(crate::app::shots_probe("detail-description-retry"))
                            .child(
                                link("detail-description-retry", description::TRY_AGAIN.into())
                                    .track_focus(&self.overview_keys.retry)
                                    .disabled(retrying)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.retry_description(cx)),
                                    ),
                            ),
                    )
                    .child(
                        link(
                            "detail-description-open",
                            format!("Open on {provider}").into(),
                        )
                        .role(gpui::Role::Link)
                        .on_click(move |_, _, cx| {
                            crate::open::open_web_url(cx, &url);
                        }),
                    )
            })
            .child(
                div()
                    .relative()
                    .children(crate::app::shots_probe("detail-read-overview"))
                    .child(
                        link("detail-read-overview", description::READ_OVERVIEW.into())
                            .role(gpui::Role::Link)
                            .track_focus(&self.overview_keys.read_overview)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_overview(window, cx)),
                            ),
                    ),
            );
        Some(
            v_flex()
                .id(SharedString::from(format!(
                    "detail-description-block-{}",
                    row.id
                )))
                .role(gpui::Role::Group)
                .aria_label(description::DESCRIPTION)
                .gap_1()
                .pb(px(6.))
                .border_b_1()
                .border_color(theme.border)
                .children(crate::app::shots_probe("detail-description"))
                .when_some(kept_line, |block, line| {
                    block.child(
                        div()
                            .relative()
                            .children(crate::app::shots_probe("detail-kept-line"))
                            .child(quiet_line(line)),
                    )
                })
                .child(body)
                .child(actions)
                .into_any_element(),
        )
    }

    /// Open the overview of the selected row.
    pub(super) fn open_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row(cx) else {
            return;
        };
        self.open_overview_for(row, window, cx);
    }

    /// `i` and View → Read Selected PR's Overview: the selected row's
    /// overview, when [`super::overview_opens`] says so. Details may be
    /// closed: the page asks for the description itself, and Back leaves
    /// Details as it was.
    pub(super) fn read_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || window.has_active_dialog(cx) || !self.overview_offered(cx) {
            return;
        }
        self.open_overview(window, cx);
    }

    /// Whether the selected row's overview can open now (the View menu's
    /// enabled state and the key's guard).
    pub(super) fn overview_offered(&self, cx: &App) -> bool {
        super::overview_opens(
            self.reader.is_none() && self.overview.is_none(),
            self.selected_row(cx).is_some(),
            self.multi_selection_active(cx),
            self.reads_descriptions(cx),
        )
    }

    /// Open `row`'s overview: the selected row's, or one a row menu names.
    pub(super) fn open_overview_for(
        &mut self,
        row: prmarmot_core::board::BoardRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let source = self.body_source(row.repo.clone(), row.number, cx);
        self.overview = Some(OverviewPage {
            row_id: row.id.clone(),
            row,
            facts_open: false,
            scroll: ScrollHandle::new(),
            focus,
            find: None,
            landed_bot: None,
            media: Default::default(),
        });
        self.media
            .update(cx, |media, cx| media.open_body(source, cx));
        self.refresh_description(true, cx);
        self.open_conversation(cx);
        self.sync_menus(cx);
        cx.notify();
    }

    /// Where a description's pictures come from beside the window's fetcher:
    /// GitHub's rendered body, or on another provider's board the host it is
    /// signed in to and that provider's own read of an upload.
    fn body_source(&self, repo: String, number: u64, cx: &App) -> crate::reader::media::BodySource {
        use prmarmot_core::reader::media::fetch::client::own::OwnUploads;
        let state = self.state.read(cx);
        let provider = state.transport.clone();
        let elsewhere =
            (provider.display_name() != prmarmot_core::provider::GITHUB_NAME).then(|| {
                crate::reader::media::Elsewhere {
                    host: super::web_host(state),
                    uploads: std::sync::Arc::new(OwnUploads::new(move |upload, max, within| {
                        provider.upload(upload, max, within)
                    })),
                }
            });
        crate::reader::media::BodySource {
            asker: self.rendered_body_asker(repo, number, cx),
            elsewhere,
        }
    }

    /// Where the current description's rendered body is read from, and on the
    /// overview its comments', for a private repository's uploads: the
    /// provider's reader request (GitHub only; another provider answers
    /// without sending anything).
    fn rendered_body_asker(
        &self,
        repo: String,
        number: u64,
        cx: &App,
    ) -> crate::reader::media::Asker {
        #[cfg(all(test, feature = "shots"))]
        let asker = {
            let _ = cx;
            crate::reader::media::shots_asker(repo, number)
        };
        #[cfg(not(all(test, feature = "shots")))]
        let asker: crate::reader::media::Asker = {
            use prmarmot_core::reader::media::{bodies, rendered};
            let transport = self.state.read(cx).transport.clone();
            std::sync::Arc::new(move |ask| {
                let graphql = |query: &str, vars: &[(&str, &str)]| {
                    transport.reader_graphql(query, vars, rendered::MAX_RESPONSE_BYTES)
                };
                bodies::fetch(&graphql, &repo, number, ask)
            })
        };
        asker
    }

    /// Back to the board as it was: selection, filters, scroll and Details
    /// are the board's own and were never changed; focus returns to it.
    pub(super) fn close_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.take().is_none() {
            return;
        }
        self.media.update(cx, |media, cx| media.clear(window, cx));
        self.table.focus_handle(cx).focus(window, cx);
        self.refresh_description(false, cx);
        self.open_conversation(cx);
        self.sync_menus(cx);
        cx.notify();
    }

    /// The overview's row, kept current through refreshes.
    pub(super) fn update_overview_row(&mut self, cx: &App) {
        let Some(page) = self.overview.as_mut() else {
            return;
        };
        if let Some(row) = self.table.read(cx).delegate().row_by_id(&page.row_id) {
            page.row = row.clone();
        }
    }

    pub(super) fn render_overview_window(
        &self,
        glacier: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let find = self.overview.as_ref().and_then(|page| page.find.as_ref());
        crate::reader::markdown::matches::during(find.map(|bar| bar.marks.clone()), || {
            self.overview_content(glacier, cx)
        })
    }

    fn overview_content(&self, glacier: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let theme = cx.theme().clone();
        let page = self.overview.as_ref().expect("an open overview");
        let row = page.row.clone();
        let noun = self.noun(cx);
        let state = self.state.read(cx);
        let provider = state.transport.display_name();
        let reads_changes = state.transport.reads_changes();
        let mode = state.mode;
        let continue_reading = state.place(&row.id).is_some();
        let url = row.url.clone();
        let identity = format!("{}{}{}", row.repo, noun.prefix(), row.number);
        let pictures = crate::reader::media::Pictures {
            cache: self.media.clone(),
            provider: provider.into(),
            scroll: page.scroll.clone(),
            #[cfg(target_os = "macos")]
            page_focus: page.focus.clone(),
            in_sheet: false,
            rows: Default::default(),
            page: page.media.clone(),
        };

        let toolbar = h_flex()
            .h(px(40.))
            .px(px(12.))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .relative()
                            .children(crate::app::shots_probe("overview-back"))
                            .child(
                                // The reader's own way out (design review, hub
                                // 1800 #5): bordered, a leading chevron, the same
                                // words and tooltip.
                                Button::new("overview-back")
                                    .small()
                                    .icon(gpui_component::IconName::ChevronLeft)
                                    .border_color(crate::design::way_out_border(&cx.theme().colors))
                                    .label(prmarmot_core::reader::copy::BACK_TO_BOARD)
                                    .tooltip(prmarmot_core::reader::copy::BACK_TOOLTIP)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_overview(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.muted_foreground)
                            .child(identity),
                    ),
            )
            .child({
                let url = url.clone();
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        crate::skin::quiet(Button::new("overview-find"), cx)
                            .small()
                            .track_focus(&self.overview_keys.find)
                            .label("Find")
                            .tooltip(format!(
                                "{} ({})",
                                crate::reader::FIND_OVERVIEW,
                                if cfg!(target_os = "macos") {
                                    "⌘F"
                                } else {
                                    "Ctrl+F"
                                }
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.overview_keys.find.focus(window, cx);
                                this.find_overview(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .relative()
                            .children(crate::app::shots_probe("overview-open"))
                            .child(
                                crate::skin::quiet(Button::new("overview-open"), cx)
                                    .small()
                                    .label(format!("Open on {provider}"))
                                    // The mark trails the words (design review,
                                    // hub 1800 #5); Details' button has none.
                                    .child(
                                        div()
                                            .relative()
                                            .children(crate::app::shots_probe("overview-open-mark"))
                                            .child(
                                                gpui_component::Icon::empty()
                                                    .path(EXTERNAL_LINK_ICON)
                                                    .size(px(11.)),
                                            ),
                                    )
                                    .on_click(move |_, _, cx| {
                                        crate::open::open_web_url(cx, &url);
                                    }),
                            ),
                    )
            });

        // Heading: the exact title, state and author, the Note, and what to
        // do next.
        let tone = noun.note_presentation(&row).tone;
        let (note_dot, _) = crate::table::note_tone_colors(tone, &theme);
        let order = self
            .table
            .read(cx)
            .delegate()
            .order_of(&row.id)
            .cloned()
            .unwrap_or_default();
        let mut fields = noun.detail_fields_ordered(
            &row,
            mode,
            crate::table::board_now(),
            crate::table::waiting_offset_secs(&row),
            &order,
        );
        details::name_unavailable_requests(&mut fields, &row, provider);
        let note = fields
            .first()
            .filter(|f| f.kind == prmarmot_core::detail::DetailKind::Note)
            .map(|f| f.value.clone())
            .unwrap_or_default();
        let selected = Some(&row);
        let read = super::reader_target(selected, reads_changes, None).is_some();
        let threads = super::threads_target(selected, reads_changes, None).is_some();
        let facts_open = page.facts_open;
        let actions = h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .when(read, |row_| {
                row_.child(
                    crate::skin::quiet(Button::new("overview-read"), cx)
                        .small()
                        .label(if continue_reading {
                            crate::reader::places::CONTINUE_READING
                        } else {
                            "Read changes"
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.open_reader(window, cx))),
                )
            })
            .when(threads, |row_| {
                row_.child(
                    crate::skin::quiet(Button::new("overview-threads"), cx)
                        .small()
                        .label("Read threads")
                        .on_click(cx.listener(|this, _, window, cx| this.open_threads(window, cx))),
                )
            })
            .child(
                // A disclosure: a tab stop that Enter and Space open and
                // close, saying whether it is open.
                Button::new("overview-facts")
                    .ghost()
                    .small()
                    .icon(if facts_open {
                        gpui_component::IconName::ChevronDown
                    } else {
                        gpui_component::IconName::ChevronRight
                    })
                    .label(description::facts_label(noun.choose("PR", "MR")))
                    .aria_expanded(facts_open)
                    .track_focus(&self.overview_keys.facts)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(page) = this.overview.as_mut() {
                            page.facts_open = !page.facts_open;
                        }
                        cx.notify();
                    })),
            );
        // "Jump to conversation" with the cards only: while Conversation is
        // only the browser link there is nothing to jump to (design review,
        // hub 1800 #7).
        let actions = actions.when(self.shows_conversation(cx), |actions| {
            actions.child(
                div()
                    .ml_auto()
                    .relative()
                    .children(crate::app::shots_probe("overview-jump"))
                    .child(
                        Button::new("overview-jump")
                            .link()
                            .small()
                            .role(gpui::Role::Link)
                            .label(description::JUMP_TO_CONVERSATION)
                            .track_focus(&self.overview_keys.jump)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(page) = this.overview.as_ref() {
                                    page.scroll.scroll_to_top_of_item(
                                        super::conversation::CONVERSATION_SECTION,
                                    );
                                }
                                cx.notify();
                            })),
                    ),
            )
        });
        let facts = facts_open.then(|| {
            // The labelled facts Details shows, the Note (already above)
            // left out.
            let rows = self.detail_field_rows(&row, mode, false, true, cx);
            v_flex()
                .id("overview-facts-list")
                .pt(px(14.))
                .gap_2()
                .children(rows.into_iter().skip(1))
        });
        let heading = v_flex()
            .pb(px(20.))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("overview-title")
                    .role(gpui::Role::Heading)
                    .mb(px(8.))
                    .text_size(px(20.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SelectableText::new(
                        SharedString::from(format!("overview-title-{}", row.id)),
                        exact_title(&row).to_owned(),
                    )),
            )
            .child(
                h_flex()
                    .mb(px(4.))
                    .gap(px(7.))
                    .items_center()
                    .text_size(px(12.5))
                    .text_color(theme.secondary_foreground)
                    .child(crate::table::status_dot(if row.draft {
                        theme.muted_foreground
                    } else {
                        theme.success
                    }))
                    .child(description::state_line(row.draft, row.author.as_deref())),
            )
            .when(!note.is_empty(), |heading| {
                heading.child(
                    h_flex()
                        .mb(px(14.))
                        .gap(px(7.))
                        .items_center()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .children(note_dot.map(crate::table::status_dot))
                        .child(note),
                )
            })
            .child(actions)
            .children(facts);

        let section_heading = |text: &'static str| {
            div()
                .id(SharedString::from(format!("overview-heading-{text}")))
                .role(gpui::Role::Heading)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let shown = self.description_shown(&row, cx);
        let quiet = |text: String| {
            div()
                .text_size(px(13.5))
                .text_color(theme.muted_foreground)
                .child(text)
        };
        #[cfg(all(test, feature = "shots"))]
        SHOTS_DRAWN_KEPT_LINE.with(|kept| {
            *kept.borrow_mut() = Some(match &shown {
                Shown::Outdated { .. } | Shown::Updating { .. } => {
                    description::standing_line(&shown, provider).unwrap_or_default()
                }
                _ => String::new(),
            })
        });
        let with_pictures = |found: &Description| {
            crate::reader::media::with_pictures(&pictures, || {
                render_description(&row.id, found, provider, cx)
            })
        };
        let description_body: AnyElement = match &shown {
            Shown::Idle | Shown::Loading => {
                quiet(description::standing_line(&shown, provider).unwrap_or_default())
                    .into_any_element()
            }
            Shown::Failed { .. } | Shown::Paused { .. } => {
                let url = url.clone();
                v_flex()
                    .gap_2()
                    .child(quiet(
                        description::standing_line(&shown, provider).unwrap_or_default(),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::skin::quiet(Button::new("overview-retry"), cx)
                                    .small()
                                    .label(description::TRY_AGAIN)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.retry_description(cx)),
                                    ),
                            )
                            .child(
                                crate::skin::quiet(Button::new("overview-retry-open"), cx)
                                    .small()
                                    .label(format!("Open on {provider}"))
                                    .on_click(move |_, _, cx| {
                                        crate::open::open_web_url(cx, &url);
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            Shown::Ready(found) => with_pictures(found),
            // The version already read, as it was, under the heading's one
            // quiet line: the refresh failed (with Try again), or it is read
            // again. Try again stays where it was while its read runs, so
            // focus does not move (design answer on the kept line).
            Shown::Outdated { found, .. } | Shown::Updating { found, .. } => {
                let failed = matches!(shown, Shown::Outdated { .. });
                let retrying = matches!(shown, Shown::Updating { asked: true, .. });
                let line = description::standing_line(&shown, provider).unwrap_or_default();
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                // Announce a Try again's result here once GPUI Fast has an announcement (live region) API; 0.1.22 has none.
                                div()
                                    .id("overview-kept-line")
                                    .relative()
                                    .role(gpui::Role::Label)
                                    .children(crate::app::shots_probe("overview-outdated"))
                                    .text_size(type_size::SMALL)
                                    .text_color(theme.muted_foreground)
                                    .child(line),
                            )
                            .when(failed || retrying, |line| {
                                line.child(
                                    div()
                                        .relative()
                                        .children(crate::app::shots_probe("overview-kept-retry"))
                                        .child(
                                            Button::new("overview-outdated-retry")
                                                .small()
                                                .label(description::TRY_AGAIN)
                                                .track_focus(&self.overview_keys.kept_retry)
                                                .disabled(retrying)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.retry_description(cx)
                                                })),
                                        ),
                                )
                            }),
                    )
                    .child(with_pictures(found))
                    .into_any_element()
            }
        };
        let description_section = v_flex()
            .py(px(20.))
            .border_b_1()
            .border_color(theme.border)
            .child(section_heading(description::DESCRIPTION).mb(px(10.)))
            .child(description_body);
        let conversation_sections = self.conversation_sections(&row, provider, &pictures, cx);
        // Once every body is drawn: a clip may play in a comment.
        #[cfg(target_os = "macos")]
        self.media
            .update(cx, |media, cx| media.check_video_drawn(cx));
        let column = |section: Div| {
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(px(24.))
                .child(div().w_full().max_w(px(READING_COLUMN)).child(section))
        };

        v_flex()
            .id("overview-window")
            .size_full()
            .relative()
            .bg(if glacier {
                crate::skin::Chrome::background(cx)
            } else {
                theme.background
            })
            .text_color(theme.foreground)
            .key_context("PrmarmotOverview")
            .track_focus(&page.focus)
            .on_action(
                cx.listener(|this, _: &FocusSearch, window, cx| this.find_overview(window, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !window.has_active_dialog(cx) {
                    cx.stop_propagation();
                    #[cfg(target_os = "macos")]
                    if this
                        .media
                        .update(cx, |media, cx| media.close_video(window, cx))
                    {
                        return;
                    }
                    if !this.close_overview_find(window, cx) {
                        this.close_overview(window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_config(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                if !window.has_active_dialog(cx) {
                    this.show_shortcuts(window, cx);
                }
            }))
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .child(TitleBar::new().when(glacier, |bar| bar.bg(gpui::transparent_black())))
            .child(toolbar)
            .children(page.find.as_ref().map(|bar| bar.row(cx)))
            .children(self.reading_notices(cx.weak_entity(), cx))
            .children(pictures.notice(cx))
            .child(pictures.anchor())
            .child(
                v_flex()
                    .id(SharedString::from(format!("overview-scroll-{}", row.id)))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&page.scroll)
                    .map(|page| crate::reader::media::watch_scroll(page, &self.media))
                    .pt(px(28.))
                    .pb(px(56.))
                    .child(column(heading))
                    .child(column(description_section))
                    .children(conversation_sections.into_iter().map(column)),
            )
    }
}

/// The whole description, with a note when GitHub's body was longer than kept.
fn render_description(id: &str, found: &Description, provider: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let blocks = found.blocks();
    #[cfg(all(test, feature = "shots"))]
    SHOTS_DRAWN_OVERVIEW.with(|drawn| {
        *drawn.borrow_mut() = Some(if blocks.is_empty() {
            description::EMPTY.to_owned()
        } else {
            prmarmot_core::reader::comment::plain_text(blocks)
        })
    });
    if blocks.is_empty() {
        return div()
            .text_size(px(13.5))
            .text_color(theme.muted_foreground)
            .child(description::EMPTY)
            .into_any_element();
    }
    v_flex()
        .id(SharedString::from(format!("overview-description-{id}")))
        .gap(px(10.))
        .text_size(px(13.5))
        .line_height(px(21.6))
        .child(crate::reader::markdown::render_description(
            &format!("overview-md-{id}"),
            blocks,
            cx,
        ))
        .when(found.truncated, |body| {
            body.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(description::cut_note(provider)),
            )
        })
        .into_any_element()
}
