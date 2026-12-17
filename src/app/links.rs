//! Content clicks and macOS URL deliveries meet at Open PR. Neither the
//! system browser opener nor the paste parser guesses what a click meant.

use super::*;
use gpui::{InteractiveText, RenderOnce, StyledText};
use gpui_component::dialog::DialogId;
use prmarmot_core::reader::{comparison::PullIdentity, copy, open};
use prmarmot_local::config::ProviderKind;
use std::time::Instant;

type Inbox = async_channel::Receiver<Option<String>>;

/// One slot even before the window exists. A malformed last delivery also
/// supersedes an earlier one, without retaining the raw input.
pub(crate) fn inbox() -> (impl Fn(Vec<String>), Inbox) {
    let (tx, rx) = async_channel::bounded(1);
    let receive = move |urls: Vec<String>| {
        let _ = tx.force_send(urls.last().and_then(|url| open::app_link(url)));
    };
    (receive, rx)
}

pub(crate) fn listen(
    root: &Entity<gpui_component::Root>,
    rx: Inbox,
    window: &mut Window,
    cx: &mut App,
) {
    let view = root
        .read(cx)
        .view()
        .clone()
        .downcast::<RootView>()
        .expect("board root");
    view.update(cx, |_, cx| {
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(url) = rx.recv().await {
                if view
                    .update_in(cx, |this, window, cx| this.receive_link(url, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    });
}

#[derive(Default)]
pub(super) struct Links {
    launch: Option<(u64, String)>,
    pending: Option<(u64, open::PullRef)>,
    scheduled: Option<gpui::Task<()>>,
    last: Option<Instant>,
    pub(super) opening: Option<(u64, DialogId)>,
    pub(super) back: Option<Origin>,
    paragraph: Option<(SharedString, FocusHandle)>,
}

/// Only the window holds a return target. A second hop releases the first
/// diff, including its subscription, even if that PR had its own Back label.
pub(super) struct Origin {
    pub(super) reader: Option<Reader>,
    row: Option<String>,
    sheet: Option<gpui::ScrollHandle>,
    focus: Option<FocusHandle>,
    paragraph: Option<(SharedString, FocusHandle)>,
    connection: u64,
}

fn board(window: &Window, cx: &App) -> Option<Entity<RootView>> {
    window
        .root::<gpui_component::Root>()??
        .read(cx)
        .view()
        .clone()
        .downcast()
        .ok()
}

pub(crate) fn follow(url: &str, window: &mut Window, cx: &mut App) {
    if !window.modifiers().secondary(cx) {
        if let Some(root) = board(window, cx).filter(|root| root.read(cx).reads_link(url, cx)) {
            root.update(cx, |this, cx| {
                this.present_open_pr(Some(url.to_owned()), true, window, cx)
            });
            return;
        }
    }
    crate::open::open_web_url(cx, url);
}

impl RootView {
    pub(super) fn can_follow(&self, connection: u64, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.connection == connection
            && state.setup == SetupStatus::Ready
            && state.reading.is_some()
            && self.onboarding.read(cx).provider() == ProviderKind::Github
            && self.opens_links(cx)
    }

    fn reads_link(&self, url: &str, cx: &App) -> bool {
        let state = self.state.read(cx);
        self.can_follow(state.connection, cx) && open::reader_link(url, &web_host(state))
    }

    fn receive_link(&mut self, url: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.links.scheduled = None;
        self.links.launch = None;
        let Some(url) = url else { return };
        let state = self.state.read(cx);
        let connection = state.connection;
        // Only wait for the initial automatic check. A failed check, Retry
        // or a user sign-in must not pick up an earlier account's link.
        if state.setup == SetupStatus::Checking && connection == 1 {
            self.links.launch = Some((connection, url));
            return;
        }
        if !self.can_follow(connection, cx) {
            return;
        }
        if let Some((_, id)) = self.links.opening.take() {
            window.close_dialog_by_id(id, cx);
        }
        // Check now as well as after the throttle: a chooser closed during
        // the wait must never have its selection replaced by an OS delivery.
        if window.has_active_dialog(cx) {
            self.offer_link(connection, &url, cx);
            return;
        }
        if self.links.pending.take().is_some() {
            cx.notify();
        }
        // Wait for a quiet quarter second and start at most once every five
        // seconds. A newer delivery replaces the pending wait or sheet.
        let delay = self
            .links
            .last
            .map_or(Duration::ZERO, |last| {
                Duration::from_secs(5).saturating_sub(last.elapsed())
            })
            .max(Duration::from_millis(250));
        self.links.scheduled = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(delay).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.can_follow(connection, cx) {
                    return;
                }
                if window.has_active_dialog(cx) {
                    this.offer_link(connection, &url, cx);
                    return;
                }
                this.links.last = Some(Instant::now());
                if !this.reads_link(&url, cx) {
                    let host = url.split('/').nth(2).unwrap_or_default();
                    let text = copy::other_host(host, &web_host(this.state.read(cx)));
                    let id = window.open_dialog(cx, move |dialog, _, _| {
                        dialog.title("Open PR").child(text.clone())
                    });
                    this.links.opening = Some((connection, id));
                    return;
                }
                this.present_open_pr(Some(url), true, window, cx);
            });
        }));
    }

    fn offer_link(&mut self, connection: u64, url: &str, cx: &mut Context<Self>) {
        if let Ok(target) = open::parse(url, &web_host(self.state.read(cx)), None) {
            self.links.pending = Some((connection, target));
            cx.notify();
        }
    }

    pub(super) fn pending_link(&self) -> Option<String> {
        let (_, target) = self.links.pending.as_ref()?;
        Some(format!("Open {}?", target.label()))
    }

    pub(super) fn answer_link(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((connection, target)) = self.links.pending.take() else {
            return;
        };
        cx.notify();
        if open && self.can_follow(connection, cx) {
            let url = target.url(&web_host(self.state.read(cx)));
            self.present_open_pr(Some(url), true, window, cx);
        }
    }

    pub(super) fn link_connection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .links
            .pending
            .as_ref()
            .is_some_and(|(connection, _)| !self.can_follow(*connection, cx))
        {
            self.links.pending = None;
            cx.notify();
        }
        if self
            .links
            .back
            .as_ref()
            .is_some_and(|origin| !self.can_follow(origin.connection, cx))
        {
            self.links.back = None;
            self.state
                .update(cx, |state, _| state.set_return_target(None));
            if let Some((reader, _)) = &self.reader {
                reader.update(cx, |reader, cx| {
                    reader.link_back = None;
                    cx.notify();
                });
            }
        }
        if let Some((connection, id)) = self.links.opening {
            if !self.can_follow(connection, cx) {
                self.links.opening = None;
                window.close_dialog_by_id(id, cx);
            }
        }
        let state = self.state.read(cx);
        if let Some((checking, _)) = self.links.launch.as_ref() {
            if state.connection != *checking || state.setup != SetupStatus::Checking {
                let (checking, url) = self.links.launch.take().unwrap();
                if state.connection == checking + 1 && state.setup == SetupStatus::Ready {
                    self.receive_link(Some(url), window, cx);
                }
            }
        }
    }

    pub(super) fn follow_pull(
        &mut self,
        pull: PullIdentity,
        focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Following a self-reference must not create two independent sets
        // of Viewed marks for the same PR or consume the previous hop.
        if let Some((reader, _)) = &self.reader {
            let target = reader.read(cx).target();
            if target.number == pull.number && target.repo.eq_ignore_ascii_case(&pull.repo) {
                self.leave_reader_description(window, cx);
                self.focus_target(cx).focus(window, cx);
                return;
            }
        }
        self.leave_reading(false, cx);
        let from = self.reader.as_ref().map(|(reader, _)| {
            reader.update(cx, |reader, cx| {
                reader.suspend();
                let id = reader.pull().map(|pull| pull.node_id.clone());
                self.state
                    .update(cx, |state, _| state.set_return_target(id));
                let target = reader.target();
                format!("{}#{}", target.repo, target.number)
            })
        });
        let origin = Origin {
            reader: self.reader.take(),
            row: self.reader_row.clone(),
            focus,
            sheet: self
                .reader_description
                .as_ref()
                .map(|(_, scroll)| scroll.clone()),
            paragraph: self.links.paragraph.take(),
            connection: self.state.read(cx).connection,
        };
        self.open_pulled(pull, window, cx);
        if let (Some((reader, _)), Some(label)) = (&self.reader, from) {
            reader.update(cx, |reader, _| reader.link_back = Some(label.into()));
        }
        self.links.back = Some(origin);
    }

    pub(super) fn return_from_link(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(origin) = self
            .links
            .back
            .take()
            .filter(|from| self.can_follow(from.connection, cx))
        else {
            return false;
        };
        self.reader_row = origin.row;
        self.reader = origin.reader;
        self.links.paragraph = origin.paragraph;
        if let Some((reader, _)) = &self.reader {
            reader.update(cx, |reader, cx| {
                reader.link_back = None;
                reader.resume_after_link(window, cx);
                if let Some(pull) = reader.pull() {
                    self.state.update(cx, |state, _| {
                        state.reading_started(&pull.node_id, reader.closed_id().is_some())
                    });
                }
                cx.notify();
            });
        }
        if let Some(scroll) = origin.sheet {
            self.description_at(scroll, window, cx);
        } else {
            self.refresh_description(false, cx);
        }
        let focus = origin.focus.unwrap_or_else(|| self.focus_target(cx));
        focus.focus(window, cx);
        self.sync_menus(cx);
        cx.notify();
        true
    }
}

/// InteractiveText supplies pointer ranges, but no individual tab stops.
/// Keep wrapping intact and give the paragraph one keyboard/VoiceOver stop.
#[derive(IntoElement)]
pub(crate) struct LinkedText {
    pub id: SharedString,
    pub styled: StyledText,
    pub text: String,
    pub links: Vec<(std::ops::Range<usize>, String)>,
}

struct Choice {
    label: String,
    url: String,
    reader: bool,
}

impl Choice {
    fn tip(&self) -> String {
        if !self.reader {
            return self.url.clone();
        }
        let key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        format!(
            "{}\nOpen in PR Marmot · {key}-click to open in browser",
            self.url
        )
    }
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    pub(crate) static LINK_FOCUS: std::cell::RefCell<Option<FocusHandle>> = const { std::cell::RefCell::new(None) };
}

impl RenderOnce for LinkedText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let root = board(window, cx);
        let id = self.id;
        let mut ranges = Vec::new();
        let choices: Rc<Vec<_>> = Rc::new(
            self.links
                .into_iter()
                .map(|(range, url)| {
                    let label = self.text[range.clone()].to_owned();
                    ranges.push(range);
                    let reader = root
                        .as_ref()
                        .is_some_and(|root| root.read(cx).reads_link(&url, cx));
                    Choice { label, url, reader }
                })
                .collect(),
        );
        let tips = ranges.clone();
        let targets = choices.clone();
        let text =
            InteractiveText::new(id.clone(), self.styled).tooltip(move |index, window, cx| {
                let n = tips.iter().position(|range| range.contains(&index))?;
                Some(Tooltip::new(targets[n].tip()).build(window, cx))
            });
        let Some(root) = root.filter(|_| choices.iter().any(|link| link.reader)) else {
            let urls: Vec<_> = choices.iter().map(|link| link.url.as_str()).collect();
            return div()
                .id("external-links")
                .role(gpui::Role::Paragraph)
                .aria_description(copy::links_description(&urls))
                .child(text.on_click(ranges, move |n, _, cx| {
                    crate::open::open_web_url(cx, &choices[n].url);
                }))
                .into_any_element();
        };
        let (focus, down) = window
            .use_keyed_state(id.clone(), cx, |_, cx| {
                let restored = root
                    .read(cx)
                    .links
                    .paragraph
                    .as_ref()
                    .filter(|(key, _)| *key == id)
                    .map(|(_, focus)| focus.clone());
                (
                    restored.unwrap_or_else(|| cx.focus_handle().tab_stop(true)),
                    Rc::new(Cell::new(None::<gpui::Point<Pixels>>)),
                )
            })
            .read(cx)
            .clone();
        #[cfg(all(test, feature = "shots"))]
        LINK_FOCUS.with_borrow_mut(|slot| *slot = Some(focus.clone()));
        let origin = (id.clone(), focus.clone());
        let remember = move |window: &mut Window, cx: &mut App| {
            origin.1.focus(window, cx);
            root.update(cx, |root, _| root.links.paragraph = Some(origin.clone()));
        };
        // InteractiveText supplies the whole paragraph as a Label child.
        // Let the control take its name from it, without a second copy.
        let action = if choices.len() == 1 {
            format!("Open in PR Marmot: {}", choices[0].url)
        } else {
            "Choose link".to_owned()
        };
        let pointer = choices.clone();
        let start = down.clone();
        let mouse = remember.clone();
        let text = text.on_click(ranges, move |n, window, cx| {
            if down
                .take()
                .is_some_and(|p| (window.mouse_position() - p).magnitude() <= 4.)
            {
                mouse(window, cx);
                follow(&pointer[n].url, window, cx);
            }
        });
        let menu = choices.clone();
        let keyboard = remember.clone();
        let activate = move |window: &mut Window, cx: &mut App| {
            remember(window, cx);
            if choices.len() == 1 {
                follow(&choices[0].url, window, cx);
            } else {
                choose(choices.clone(), window, cx);
            }
        };
        let accessible = activate.clone();
        div()
            .id(SharedString::from(format!("links-{id}")))
            .relative()
            .children(shots_probe("pr-link"))
            .track_focus(&focus)
            .role(if menu.len() == 1 {
                gpui::Role::Link
            } else {
                gpui::Role::Button
            })
            .aria_description(format!("{action}. Shift+F10 for links and browser actions"))
            .on_a11y_action(gpui::accesskit::Action::Click, move |_, window, cx| {
                accessible(window, cx)
            })
            .when(
                focus.is_focused(window) && window.last_input_was_keyboard(),
                |p| p.bg(cx.theme().accent),
            )
            .capture_any_mouse_down(move |ev, _, _| {
                start.set((ev.button == gpui::MouseButton::Left).then_some(ev.position))
            })
            .on_key_down(move |ev, window, cx| {
                if ev.keystroke.key == "f10" && ev.keystroke.modifiers.shift {
                    cx.stop_propagation();
                    if !ev.is_held {
                        keyboard(window, cx);
                        choose(menu.clone(), window, cx);
                    }
                }
            })
            .on_click(move |ev, window, cx| {
                if ev.is_keyboard() {
                    activate(window, cx);
                }
            })
            .child(text)
            .into_any_element()
    }
}

fn choose(links: Rc<Vec<Choice>>, window: &mut Window, cx: &mut App) {
    let focus = window.focused(cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let mut list = v_flex()
            .id("link-choices")
            .gap_3()
            .max_h(px(360.))
            .overflow_y_scroll();
        for (i, link) in links.iter().enumerate() {
            let mut actions = h_flex().gap_2();
            for reader in [true, false] {
                if reader && !link.reader {
                    continue;
                }
                let label = if reader {
                    "Open in PR Marmot"
                } else {
                    "Open in browser"
                };
                let url = link.url.clone();
                let source = focus.clone();
                actions = actions.child(
                    Button::new((label, i))
                        .small()
                        .label(label)
                        .accessibility_label(format!("{label}: {} · {url}", link.label))
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            if let Some(handle) = &source {
                                handle.focus(window, cx);
                            }
                            if reader {
                                follow(&url, window, cx);
                            } else {
                                crate::open::open_web_url(cx, &url);
                            }
                        }),
                );
            }
            list = list.child(
                v_flex()
                    .gap_1()
                    .child(link.label.clone())
                    .when(link.label != link.url, |row| {
                        row.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(link.url.clone()),
                        )
                    })
                    .child(actions),
            );
        }
        dialog
            .title("Choose link")
            .keyboard(false)
            .child(list.on_key_down(|ev, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    window.close_dialog(cx);
                }
            }))
    });
}
