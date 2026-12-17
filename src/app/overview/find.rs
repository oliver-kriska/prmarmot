//! A search lives for one open overview. Only a new body or a disclosure
//! changes the index. Typing never asks for more of the conversation.

use super::*;
use crate::reader::{find_row, markdown::matches::Marks, FindAction, FIND_OVERVIEW};
use prmarmot_core::reader::{conversation, copy, find as search, overview_find::Index};

pub(super) struct Search {
    input: Entity<InputState>,
    _events: gpui::Subscription,
    index: Index,
    pub(super) marks: Rc<Marks>,
    scroll: ScrollHandle,
    original: gpui::Pixels,
    invoker: Option<FocusHandle>,
    status: Option<String>,
    spoken: String,
    #[cfg(target_os = "macos")]
    announcement: Option<gpui::Task<()>>,
    overflow: bool,
}

impl OverviewPage {
    pub(in crate::app) fn focus_target(&self, cx: &App) -> FocusHandle {
        self.find
            .as_ref()
            .map_or_else(|| self.focus.clone(), |bar| bar.input.focus_handle(cx))
    }

    pub(in crate::app) fn reveals(&self, id: &str) -> bool {
        self.landed_bot.as_deref() == Some(id)
            || self
                .find
                .as_ref()
                .and_then(|bar| bar.marks.active())
                .and_then(|hit| hit.entry.as_deref())
                == Some(id)
    }
}

impl Search {
    pub(super) fn row(&self, cx: &Context<RootView>) -> Div {
        find_row(
            &self.input,
            self.status.clone(),
            Some(&self.spoken),
            self.marks.hits.is_empty(),
            cx,
            |root, action, window, cx| match action {
                FindAction::Close => {
                    root.close_overview_find(window, cx);
                }
                FindAction::Step(forward) => {
                    if let Some(bar) = root.overview.as_ref().and_then(|page| page.find.as_ref()) {
                        bar.input.update(cx, |input, cx| input.focus(window, cx));
                    }
                    root.step_overview(forward, cx);
                }
            },
        )
    }

    fn run(&mut self, keep: bool, cx: &mut Context<RootView>) {
        let result = self.index.search(&self.input.read(cx).value());
        let refused = result.as_ref().err().copied();
        let (hits, overflow) = result.unwrap_or_default();
        let same = self.marks.active().filter(|_| keep).and_then(|old| {
            hits.iter()
                .position(|hit| hit.id == old.id && hit.span == old.span)
        });
        self.overflow = overflow;
        let old = self.marks.clone();
        self.marks = Rc::new(Marks::new(hits, self.scroll.clone()));
        if self.marks.hits.is_empty() {
            if old.active().is_some() {
                self.scroll.set_offset(gpui::point(px(0.), self.original));
            }
            self.say(match refused {
                Some(search::Refused::Empty) => None,
                Some(search::Refused::TooLong) => Some(copy::QUERY_TOO_LONG.into()),
                None => Some("No matches in loaded text.".into()),
            });
        } else {
            self.select(same.unwrap_or(0), same.map(|_| old.as_ref()));
        }
        // Replacing the task cancels the previous count. Closing Find
        // drops the task too, even if the user left before the pause.
        #[cfg(target_os = "macos")]
        {
            self.announcement = (!self.spoken.is_empty()).then(|| {
                let words = self.spoken.clone();
                cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    crate::platform::announce(&words);
                })
            });
        }
    }

    fn select(&mut self, at: usize, keep: Option<&Marks>) {
        self.marks.select(at, keep);
        let mut text = copy::match_of(at + 1, self.marks.hits.len());
        if self.overflow {
            text.push_str(" · First 1000 matches shown");
        }
        self.say(Some(text));
    }

    fn say(&mut self, status: Option<String>) {
        let mut spoken = status.clone().unwrap_or_default();
        if let Some(hit) = self.marks.active() {
            spoken = format!(
                "{}, {}",
                copy::match_of(self.marks.current.get() + 1, self.marks.hits.len()),
                hit.source
            );
        }
        self.status = status;
        self.spoken = spoken;
    }
}

impl RootView {
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_overview_find(
        &self,
        cx: &App,
    ) -> Option<(String, Option<f32>, std::ops::Range<usize>)> {
        let bar = self.overview.as_ref()?.find.as_ref()?;
        Some((
            bar.spoken.clone(),
            bar.marks.y.get().map(f32::from),
            bar.input.read(cx).selected_range(),
        ))
    }

    pub(super) fn find_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || self.reader.is_some() {
            return;
        }
        let Some(page) = self.overview.as_mut() else {
            return;
        };
        let opening = page.find.is_none();
        let bar = page.find.get_or_insert_with(|| {
            let invoker = window.focused(cx);
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(FIND_OVERVIEW));
            let events = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
                InputEvent::Change => {
                    if let Some(bar) = this.overview.as_mut().and_then(|page| page.find.as_mut()) {
                        bar.run(false, cx);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { shift, .. } => this.step_overview(!shift, cx),
                _ => {}
            });
            Search {
                input,
                _events: events,
                index: Index::default(),
                marks: Rc::default(),
                scroll: page.scroll.clone(),
                original: page.scroll.offset().y,
                invoker,
                status: None,
                spoken: String::new(),
                #[cfg(target_os = "macos")]
                announcement: None,
                overflow: false,
            }
        });
        bar.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        if opening {
            self.recount_overview(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn recount_overview(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.overview.as_ref().filter(|page| page.find.is_some()) else {
            return;
        };
        let description = match self.description_shown(&page.row, cx) {
            Shown::Ready(body)
            | Shown::Updating { found: body, .. }
            | Shown::Outdated { found: body, .. } => Some(body),
            _ => None,
        };
        let conversation = self.conversation_target(cx).and_then(|key| {
            match self.conversations.loads.shown_for_at(
                &key,
                &self.descriptions.loads.pause,
                self.descriptions.peek(cx),
            ) {
                conversation::Shown::Ready { conversation, .. } => Some(conversation),
                _ => None,
            }
        });
        let index = Index::new(
            &page.row_id,
            description.as_ref().map_or(&[], |d| d.blocks()),
            conversation.iter().flat_map(|c| &c.entries),
            |id| self.conversations.opened(id, true),
        );
        if let Some(bar) = self.overview.as_mut().and_then(|page| page.find.as_mut()) {
            bar.index = index;
            bar.run(true, cx);
        }
    }

    fn step_overview(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(bar) = self.overview.as_mut().and_then(|page| page.find.as_mut()) else {
            return;
        };
        if let Some(at) = search::step(bar.marks.hits.len(), Some(bar.marks.current.get()), forward)
        {
            bar.select(at, None);
            #[cfg(target_os = "macos")]
            {
                bar.announcement = None;
                crate::platform::announce(&bar.spoken);
            }
            cx.notify();
        }
    }

    pub(in crate::app) fn close_overview_find(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = self.overview.as_mut() else {
            return false;
        };
        let Some(bar) = page.find.take() else {
            return false;
        };
        if let Some(hit) = bar.marks.active() {
            bar.marks.keep_details(window, cx);
            page.landed_bot = hit.entry.clone();
        }
        bar.invoker
            .as_ref()
            .filter(|handle| page.focus.contains(handle, window))
            .unwrap_or(&page.focus)
            .focus(window, cx);
        cx.notify();
        true
    }
}
