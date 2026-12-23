//! A pull request's conversation on the overview: its comments and review
//! summaries as cards, oldest to newest, read a page at a time. The load
//! rule (when to ask, what is kept, what is folded) is core's
//! `reader::conversation`; this file runs its steps and draws what it says.

use super::*;
use prmarmot_core::reader::conversation::{self, Earlier, Entry, Page, Shown, Step};
use prmarmot_core::reader::copy;
use prmarmot_core::reader::description::{self, Failure, Key};
use std::collections::VecDeque;

/// Entries unfolded by hand, remembered while the app runs; oldest out
/// first.
const MAX_UNFOLDED: usize = 256;

/// The scroll children before the conversation's: the heading and the
/// description.
pub(super) const CONVERSATION_SECTION: usize = 2;

/// The first card's scroll child: right after the conversation's heading.
const FIRST_CARD: usize = CONVERSATION_SECTION + 1;

/// The conversation loads of one connection.
#[derive(Default)]
pub(super) struct Conversations {
    pub(super) loads: conversation::Loads,
    /// The connection the loads belong to (`AppState::connection`).
    connection: u64,
    /// The one request out (the load rule keeps one in flight).
    fetch: Option<gpui::Task<()>>,
    /// The wait for a rate limit to pass before a request held by it.
    wait: Option<gpui::Task<()>>,
    /// Opening a bot's post does not open a later GitHub-hidden version.
    unfolded: VecDeque<(String, bool)>,
    /// The first shown entry of the earlier page that came in last: where
    /// the keyboard goes when the control that asked for it is gone.
    arrived: Option<String>,
    /// An earlier page was answered and the keyboard is not placed yet:
    /// where it goes when the control that asked is gone.
    place_focus: Option<Landing>,
    /// Scenes: hold the next request instead of sending it (`Some(None)`),
    /// then the request held.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) held: Option<Option<(Key, Option<String>)>>,
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The conversation as last drawn, one line per piece: scenes read what
    /// was drawn, not the answer it came from.
    pub(crate) static SHOTS_DRAWN_CONVERSATION: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Each folded line's accessible name as drawn, by entry id.
    pub(crate) static SHOTS_FOLDED_NAMES: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// How often Load earlier's action ran (a disabled button runs none).
    pub(crate) static SHOTS_EARLIER_PRESSES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Where the keyboard goes after an earlier page, when the control that
/// asked for it is no longer drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Landing {
    /// The first entry that came in.
    Entry,
    /// The failed page's Try again.
    Retry,
}

impl Conversations {
    pub(super) fn opened(&self, id: &str, hidden: bool) -> bool {
        self.unfolded
            .iter()
            .any(|(kept, was_hidden)| kept == id && *was_hidden == hidden)
    }
}

impl RootView {
    /// The conversation the overview shows, when its provider serves one.
    pub(super) fn conversation_target(&self, cx: &App) -> Option<Key> {
        let page = self.overview.as_ref()?;
        let state = self.state.read(cx);
        state
            .transport
            .capabilities()
            .conversation
            .then(|| overview::key_for(&page.row, state.me.as_deref()))
    }

    /// Whether the overview draws cards (its provider serves the
    /// conversation) rather than the one link to it.
    pub(super) fn shows_conversation(&self, cx: &App) -> bool {
        self.state.read(cx).transport.capabilities().conversation
    }

    fn conversations_for_connection(&mut self, cx: &App) {
        let connection = self.state.read(cx).connection;
        if self.conversations.connection != connection {
            self.conversations = Conversations {
                connection,
                ..Conversations::default()
            };
        }
    }

    /// The overview opened or closed: ask for its newest page, a step the
    /// reader took.
    pub(super) fn open_conversation(&mut self, cx: &mut Context<Self>) {
        self.conversations_for_connection(cx);
        let target = self.conversation_target(cx);
        let now = self.descriptions.now(cx);
        let pause = self.descriptions.loads.pause;
        let step = self.conversations.loads.open(target, &pause, now);
        self.run_conversation_step(step, cx);
    }

    /// A refresh: the open conversation is read again when its pull request
    /// changed, in the background, inside the description's request budget.
    pub(super) fn reread_conversation(&mut self, cx: &mut Context<Self>) {
        self.conversations_for_connection(cx);
        let Some(key) = self.conversation_target(cx) else {
            return;
        };
        let now = self.descriptions.now(cx);
        let pause = self.descriptions.loads.pause;
        let step = self
            .conversations
            .loads
            .reread(key, &pause, &mut self.descriptions.loads, now);
        self.run_conversation_step(step, cx);
    }

    /// After an earlier page: the keyboard stays on Load earlier while it is
    /// still offered; when it (or Try again) went with the page, the first
    /// entry that came in takes it. Focus elsewhere is left alone.
    pub(super) fn focus_arrived_entry(&mut self, window: &mut Window, cx: &mut App) {
        let Some(landing) = self.conversations.place_focus.take() else {
            return;
        };
        let keys = &self.overview_keys;
        let on_load = keys.load_earlier.is_focused(window);
        let on_retry = keys.earlier_retry.is_focused(window);
        let still_offered = on_load && self.conversations.loads.earlier_offered();
        match landing {
            Landing::Entry if (on_load || on_retry) && !still_offered => {
                keys.arrived_entry.focus(window, cx);
            }
            // A failed page hides Load earlier for its Try again.
            Landing::Retry if on_load => keys.earlier_retry.focus(window, cx),
            _ => {}
        }
    }

    /// Load earlier.
    fn load_earlier(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(test, feature = "shots"))]
        SHOTS_EARLIER_PRESSES.with(|n| n.set(n.get() + 1));
        let now = self.descriptions.now(cx);
        let pause = self.descriptions.loads.pause;
        let step = self.conversations.loads.earlier(&pause, now);
        self.run_conversation_step(step, cx);
        cx.notify();
    }

    /// Try again, after a failed page.
    fn retry_conversation(&mut self, cx: &mut Context<Self>) {
        let now = self.descriptions.now(cx);
        let pause = self.descriptions.loads.pause;
        let step = self.conversations.loads.retry(&pause, now);
        self.run_conversation_step(step, cx);
        cx.notify();
    }

    fn run_conversation_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Nothing => {}
            Step::Wait {
                generation,
                after_ms,
            } => {
                self.tick_while_paused(cx);
                self.conversations.wait = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(after_ms))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let now = this.descriptions.now(cx);
                        let pause = this.descriptions.loads.pause;
                        let step = this.conversations.loads.due(generation, &pause, now);
                        this.run_conversation_step(step, cx);
                        cx.notify();
                    });
                }));
            }
            Step::Fetch { key, before } => {
                #[cfg(all(test, feature = "shots"))]
                if let Some(held) = self.conversations.held.as_mut() {
                    *held = Some((key, before));
                    return;
                }
                let transport = self.state.read(cx).transport.clone();
                let connection = self.conversations.connection;
                self.conversations.fetch = Some(cx.spawn(async move |this, cx| {
                    let (repo, number, cursor) = (key.repo.clone(), key.number, before.clone());
                    let answer = cx
                        .background_spawn(async move {
                            transport
                                .conversation(&repo, number, cursor.as_deref())
                                .map_err(|e| overview::failure_of(transport.as_ref(), &e))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.conversations.connection != connection {
                            return;
                        }
                        this.conversation_arrived(&key, before, answer, cx);
                    });
                }));
            }
        }
    }

    fn conversation_arrived(
        &mut self,
        key: &Key,
        before: Option<String>,
        answer: Result<Page, (Failure, Option<u64>)>,
        cx: &mut Context<Self>,
    ) {
        let now = self.descriptions.now(cx);
        let pause = self.descriptions.loads.pause;
        let restarted = |this: &Self| match this.conversations.loads.shown_for_at(key, &pause, now)
        {
            Shown::Ready { conversation, .. } => Some(conversation.restarted),
            _ => None,
        };
        let before_answer = restarted(self);
        let answer = answer.map_err(|(why, wait_secs)| {
            if let Some(secs) = wait_secs {
                self.descriptions.loads.pause.hit(now, secs * 1000);
            }
            why
        });
        let landing = match (&before, &answer) {
            (Some(_), Ok(page)) => {
                let first = page.entries.iter().find(|entry| entry.shown());
                first.map(|entry| (Landing::Entry, Some(entry.id.clone())))
            }
            (Some(_), Err(_)) => Some((Landing::Retry, None)),
            _ => None,
        };
        self.conversations.loads.arrived(key, before, answer);
        if let Some((landing, first)) = landing {
            if first.is_some() {
                self.conversations.arrived = first;
            }
            self.conversations.place_focus = Some(landing);
        }
        // A refresh's newest page that does not join what was shown: the
        // reader is put at its first card, and nothing is said.
        if before_answer.is_some_and(|was| restarted(self).is_some_and(|is| is > was)) {
            if let Some(page) = self.overview.as_ref() {
                page.scroll.scroll_to_top_of_item(FIRST_CARD);
            }
        }
        self.tick_while_paused(cx);
        let pause = self.descriptions.loads.pause;
        let step = self.conversations.loads.resume(&pause, now);
        self.run_conversation_step(step, cx);
        self.recount_overview(cx);
        cx.notify();
    }

    /// View inline thread: the reader at the thread a review's first inline
    /// comment opened, from what the conversation already read (no request
    /// of its own).
    fn view_inline_thread(&mut self, comment: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.overview.as_ref().map(|page| page.row.clone()) else {
            return;
        };
        let state = self.state.read(cx);
        let Some(mut target) = super::reader_target(
            Some(&row),
            state.transport.reads_changes(),
            state.me.as_deref(),
        ) else {
            return;
        };
        target.threads = true;
        target.thread_comment = Some(comment);
        target.resume = state.kept_place(&row.id).cloned();
        self.reader_row = Some(row.id.clone());
        self.show_reader(target, window, cx);
    }

    /// Scenes: View inline thread on an entry, as its link does.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_view_inline_thread(
        &mut self,
        comment: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_inline_thread(comment.to_owned(), window, cx);
    }

    /// Scenes: the open reader, once it shows its code: its notice and
    /// the thread it opened at.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_reader_landing(
        &self,
        cx: &App,
    ) -> Option<(Option<String>, Option<String>)> {
        let (reader, _) = self.reader.as_ref()?;
        let reader = reader.read(cx);
        (reader.shown() && !reader.target().threads).then(|| reader.shots_notice_and_thread())
    }

    /// Scenes: Back to board from the reader.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_close_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reader(window, cx);
    }

    fn unfold(&mut self, id: &str, hidden: bool, cx: &mut Context<Self>) {
        if !self.conversations.opened(id, hidden) {
            self.conversations
                .unfolded
                .push_back((id.to_owned(), hidden));
            while self.conversations.unfolded.len() > MAX_UNFOLDED {
                self.conversations.unfolded.pop_front();
            }
            self.recount_overview(cx);
        }
        cx.notify();
    }

    /// Scenes: unfold an entry, as a click on its line does.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_unfold(&mut self, id: &str, hidden: bool, cx: &mut Context<Self>) {
        self.unfold(id, hidden, cx);
    }

    /// Scenes: where the overview's scrolled area starts on screen.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_overview_viewport_top(&self) -> Option<f32> {
        self.overview
            .as_ref()
            .map(|page| f32::from(page.scroll.bounds().top()))
    }

    /// Scenes: how far the overview can scroll.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_overview_max_scroll(&self) -> Option<f32> {
        self.overview
            .as_ref()
            .map(|page| f32::from(page.scroll.max_offset().y))
    }

    /// Scenes: hold the next conversation request.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_hold_conversation(&mut self) {
        self.conversations.held = Some(None);
    }

    /// Scenes: the conversation request held, if one is.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_conversation_held(&self) -> Option<(Key, Option<String>)> {
        self.conversations.held.clone().flatten()
    }

    /// Scenes: send the request held as the app would, and stop holding.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_release_conversation(&mut self, cx: &mut Context<Self>) {
        let (key, before) = self
            .conversations
            .held
            .take()
            .flatten()
            .expect("a request is held");
        self.run_conversation_step(Step::Fetch { key, before }, cx);
    }

    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_answer_conversation(&mut self, page: Page, cx: &mut Context<Self>) {
        let (key, before) = self
            .conversations
            .held
            .take()
            .flatten()
            .expect("held request");
        self.conversation_arrived(&key, before, Ok(page), cx);
    }

    /// The conversation's scroll children, in order: its heading (with Load
    /// earlier), the cards or what stands for them, and the link to it on
    /// the provider with what the history notice says.
    pub(super) fn conversation_sections(
        &self,
        row: &BoardRow,
        provider: &str,
        pictures: &crate::reader::media::Pictures,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let theme = cx.theme().clone();
        let url = row.url.clone();
        let link = {
            let url = url.clone();
            div()
                .relative()
                .children(crate::app::shots_probe("overview-conversation"))
                .child(
                    Button::new("overview-conversation")
                        .link()
                        .small()
                        .role(gpui::Role::Link)
                        .label(description::open_conversation_on(provider))
                        .track_focus(&self.overview_keys.conversation)
                        .on_click(move |_, _, cx| {
                            crate::open::open_web_url(cx, &url);
                        }),
                )
        };
        let heading = h_flex()
            .relative()
            .children(crate::app::shots_probe("conversation-heading"))
            .pt(px(20.))
            .pb(px(12.))
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("overview-heading-Conversation")
                    .role(gpui::Role::Heading)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(description::CONVERSATION),
            );
        let Some(key) = self.conversation_target(cx) else {
            // A provider without the conversation: the one link, as before.
            return vec![heading.child(link)];
        };
        let now = self.descriptions.peek(cx);
        let pause = self.descriptions.loads.pause;
        let shown = self.conversations.loads.shown_for_at(&key, &pause, now);
        let mut drawn: Vec<String> = Vec::new();
        let quiet = |text: String| {
            div()
                .text_size(px(13.))
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let retry = |id: &'static str, earlier: bool, cx: &mut Context<Self>| {
            div()
                .relative()
                .children(crate::app::shots_probe(id))
                .child(
                    crate::skin::quiet(Button::new(id), cx)
                        .small()
                        .label(description::TRY_AGAIN)
                        .track_focus(if earlier {
                            &self.overview_keys.earlier_retry
                        } else {
                            &self.overview_keys.conversation_retry
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.retry_conversation(cx))),
                )
        };

        let earlier = match &shown {
            Shown::Ready { earlier, .. } => *earlier,
            _ => Earlier::None,
        };
        let offered = matches!(
            earlier,
            Earlier::Offered | Earlier::Loading | Earlier::Paused { .. }
        );
        let heading = heading.when(offered, |heading| {
            let loading = !matches!(earlier, Earlier::Offered);
            let words = if loading {
                copy::LOADING_EARLIER
            } else {
                copy::LOAD_EARLIER
            };
            drawn.push(format!(
                "{words}{}",
                if loading { " (disabled)" } else { "" }
            ));
            heading.child(
                div()
                    .relative()
                    .children(crate::app::shots_probe("conversation-earlier"))
                    .child(
                        Button::new("conversation-earlier")
                            .ghost()
                            .small()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .label(words)
                            .track_focus(&self.overview_keys.load_earlier)
                            .disabled(loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load_earlier(cx))),
                    ),
            )
        });
        let mut sections = vec![heading];

        // Under the heading: why earlier entries did not come, or the
        // conversation's own state before any card.
        match (&shown, earlier) {
            (_, Earlier::Failed(_)) => {
                drawn.push(copy::CONVERSATION_EARLIER_FAILED.to_owned());
                sections.push(
                    h_flex()
                        .pb(px(10.))
                        .gap_3()
                        .flex_wrap()
                        .items_center()
                        .child(quiet(copy::CONVERSATION_EARLIER_FAILED.to_owned()))
                        .child(retry("conversation-earlier-retry", true, cx)),
                );
            }
            (_, Earlier::Paused { left_ms }) => {
                let line = description::paused_line(provider, left_ms);
                drawn.push(line.clone());
                sections.push(div().pb(px(10.)).child(quiet(line)));
            }
            (Shown::Loading, _) => {
                drawn.push(copy::CONVERSATION_LOADING.to_owned());
                sections.push(div().child(quiet(copy::CONVERSATION_LOADING.to_owned())));
            }
            (
                Shown::Failed {
                    why: description::Failure::TooOld,
                },
                _,
            ) => {
                // Asking again cannot help: the sentence alone, and the
                // link to the conversation on the provider below.
                let line = description::conversation_too_old(provider);
                drawn.push(line.clone());
                sections.push(div().child(quiet(line)));
            }
            (Shown::Failed { .. }, _) => {
                drawn.push(copy::CONVERSATION_FAILED.to_owned());
                sections.push(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .items_center()
                        .child(quiet(copy::CONVERSATION_FAILED.to_owned()))
                        .child(retry("conversation-retry", false, cx)),
                );
            }
            (Shown::Paused { left_ms }, _) => {
                let line = description::paused_line(provider, *left_ms);
                drawn.push(line.clone());
                sections.push(div().child(quiet(line)));
            }
            _ => {}
        }

        let mut notice = None;
        let reads = self.state.read(cx).transport.reads_changes();
        if let Shown::Ready { conversation, .. } = &shown {
            notice = conversation.notice();
            let agents: Vec<bool> = {
                let config = &self.state.read(cx).config;
                conversation
                    .shown()
                    .map(|entry| {
                        config.is_agent(&prmarmot_core::github::query::Login {
                            login: entry.author.login.clone(),
                            typename: entry.author.bot.then(|| "Bot".to_owned()),
                        })
                    })
                    .collect()
            };
            let mut cards = 0;
            for (entry, agent) in conversation.shown().zip(agents) {
                cards += 1;
                let folded = entry.fold(agent).filter(|fold| {
                    let hidden = matches!(fold, conversation::Fold::Hidden(_));
                    let revealed = !hidden
                        && self
                            .overview
                            .as_ref()
                            .is_some_and(|page| page.reveals(&entry.id));
                    !revealed && !self.conversations.opened(&entry.id, hidden)
                });
                let arrived = (self.conversations.arrived.as_deref() == Some(entry.id.as_str()))
                    .then_some(&self.overview_keys.arrived_entry);
                let section = match folded {
                    Some(fold) => {
                        let line = entry.folded_line(&fold);
                        drawn.push(format!("folded: {line}"));
                        folded_line(
                            entry,
                            line,
                            matches!(fold, conversation::Fold::Hidden(_)),
                            &theme,
                            cx,
                        )
                        .when_some(arrived, |line, handle| {
                            line.track_focus(handle)
                                .children(crate::app::shots_probe("conversation-arrived"))
                        })
                        .into_any_element()
                    }
                    None => {
                        drawn.push(format!("card: {}", card_text(entry, reads)));
                        card(entry, reads, arrived, pictures, &theme, cx)
                    }
                };
                sections.push(
                    div()
                        .relative()
                        .when(cards == 1, |first| {
                            first.children(crate::app::shots_probe("conversation-first"))
                        })
                        .pb(px(10.))
                        .child(section),
                );
            }
            if cards == 0 && matches!(earlier, Earlier::None) && notice.is_none() {
                drawn.push(copy::CONVERSATION_EMPTY.to_owned());
                sections.push(div().child(quiet(copy::CONVERSATION_EMPTY.to_owned())));
            }
        }

        // Under the list: the one way to the whole conversation, beside
        // what the history notice says.
        drawn.push(format!(
            "footer: {}{}",
            notice.map(|n| format!("{n} | ")).unwrap_or_default(),
            description::open_conversation_on(provider)
        ));
        sections.push(
            h_flex()
                .pt(px(4.))
                .gap_3()
                .flex_wrap()
                .items_center()
                .when_some(notice, |footer, notice| {
                    footer.child(
                        div()
                            .id("conversation-notice")
                            .role(gpui::Role::Label)
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child(notice),
                    )
                })
                .child(link),
        );
        #[cfg(all(test, feature = "shots"))]
        SHOTS_DRAWN_CONVERSATION.with(|kept| *kept.borrow_mut() = drawn);
        #[cfg(not(all(test, feature = "shots")))]
        let _ = drawn;
        sections
    }
}

/// The meta line's words: "Dec 11, 09:40 · sol-reed · changes requested ·
/// edited".
fn meta_text(entry: &Entry) -> String {
    let mut parts = vec![time_of(entry), entry.author.name().to_owned()];
    if let Some(decision) = entry.decision() {
        parts.push(decision.words());
    }
    if entry.edited {
        parts.push(copy::EDITED.to_owned());
    }
    parts.join(" · ")
}

fn time_of(entry: &Entry) -> String {
    let at = entry
        .at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&chrono::Utc));
    crate::reader::time_text(at)
}

/// A card as text, for scenes: its meta line and body.
fn card_text(entry: &Entry, reads: bool) -> String {
    let mut text = format!(
        "{} | {}",
        meta_text(entry),
        prmarmot_core::reader::comment::plain_text(entry.blocks()).trim()
    );
    if inline_thread(entry, reads).is_some() {
        text.push_str(" | ");
        text.push_str(copy::VIEW_INLINE_THREAD);
    }
    text
}

/// The review's first inline comment, when it has one and the reader can
/// open it: View inline thread's target. No link without one.
fn inline_thread(entry: &Entry, reads: bool) -> Option<&str> {
    match &entry.kind {
        conversation::Kind::Review { first_inline, .. } if reads => first_inline.as_deref(),
        _ => None,
    }
}

/// One entry in full: the meta line (time, author, the decision's dot and
/// words, edited), then the body through the inert renderer, its pictures
/// drawn as the description's are.
fn card(
    entry: &Entry,
    reads: bool,
    arrived: Option<&gpui::FocusHandle>,
    pictures: &crate::reader::media::Pictures,
    theme: &gpui_component::Theme,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let decision = entry.decision();
    let author = entry.author.name().to_owned();
    let meta = h_flex()
        .gap(px(6.))
        .items_center()
        .flex_wrap()
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(time_of(entry))
        .child("·")
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(author.clone()),
        )
        .when_some(decision, |meta, decision| {
            meta.child("·")
                .child(crate::table::status_dot(crate::table::tone_color(
                    decision.tone(),
                    theme,
                )))
                .child(decision.words())
        })
        .when(entry.edited, |meta| meta.child("·").child(copy::EDITED));
    let blocks = entry.blocks();
    let body = (!blocks.is_empty()).then(|| {
        div()
            .text_size(px(13.))
            .line_height(px(20.15))
            .text_color(theme.foreground)
            .child(crate::reader::media::with_entry_pictures(
                pictures,
                &entry.id,
                || {
                    crate::reader::markdown::render_description(
                        &format!("conversation-md-{}", entry.id),
                        blocks,
                        cx,
                    )
                },
            ))
    });
    let card = v_flex()
        .id(SharedString::from(format!("conversation-{}", entry.id)))
        .px(px(14.))
        .py(px(11.))
        .gap(px(7.))
        .rounded(px(8.))
        .relative()
        .when_some(arrived, |card, handle| {
            card.track_focus(handle)
                .focus(|card| card.border_color(theme.ring))
                .children(crate::app::shots_probe("conversation-arrived"))
        })
        .bg(theme.popover)
        .border_1()
        .border_color(theme.border)
        .child(meta)
        .children(body)
        .when_some(inline_thread(entry, reads), |card, comment| {
            let comment = comment.to_owned();
            // A row, so the link is as wide as its words, at the left.
            card.child(
                h_flex().child(
                    Button::new(SharedString::from(format!(
                        "conversation-inline-{}",
                        entry.id
                    )))
                    .link()
                    .small()
                    .role(gpui::Role::Link)
                    .label(copy::VIEW_INLINE_THREAD)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view_inline_thread(comment.clone(), window, cx)
                    })),
                ),
            )
        });
    // A review is read as its author and its status, never as a sentence
    // ("Sol Reed dismissed").
    match decision {
        Some(decision) => card.aria_label(decision.spoken(&author)).into_any_element(),
        None => card.into_any_element(),
    }
}

/// A folded entry: one quiet line with a chevron, on no fill; a click, or
/// Enter or Space with the keyboard on it, unfolds it. It asks for nothing
/// and draws no picture.
fn folded_line(
    entry: &Entry,
    line: String,
    hidden: bool,
    theme: &gpui_component::Theme,
    cx: &mut Context<RootView>,
) -> gpui::Stateful<Div> {
    let id = entry.id.clone();
    let key_id = entry.id.clone();
    #[cfg(all(test, feature = "shots"))]
    SHOTS_FOLDED_NAMES.with(|names| names.borrow_mut().push((entry.id.clone(), line.clone())));
    h_flex()
        .id(SharedString::from(format!(
            "conversation-fold-{}",
            entry.id
        )))
        .tab_index(0)
        .role(gpui::Role::Button)
        .aria_expanded(false)
        .aria_label(line.clone())
        .w_full()
        .px(px(14.))
        .py(px(8.))
        .gap(px(6.))
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .hover(|row| row.bg(theme.secondary))
        .focus(|row| row.border_color(theme.ring))
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(
            gpui_component::Icon::new(gpui_component::IconName::ChevronRight)
                .size(px(12.))
                .flex_shrink_0(),
        )
        .child(div().min_w_0().truncate().child(line))
        .on_click(cx.listener(move |this, _, _, cx| this.unfold(&id, hidden, cx)))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.unfold(&key_id, hidden, cx);
                cx.stop_propagation();
            }
        }))
}
