use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    canvas, div, px, relative, AccessibleAction, AnyElement, App, Bounds, Context, Entity,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Role, SharedString, Window,
};
use gpui_component::{button::Button, h_flex, v_flex, ActiveTheme, Sizable};

use super::super::{
    draw::{DISCLOSURE, LARGE},
    MAX_HEIGHT, MAX_WIDTH,
};
use super::{Clip, MediaCache, Phase, Player, Reveal};

const TRIANGLE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 3Q6 1 8 2L22 11Q24 12 22 13L8 22Q6 23 6 21Z"/></svg>"#;
const CONTROLS_HEIGHT: f32 = 60.;

struct Stage {
    width: Pixels,
    height: Pixels,
    ratio: Option<f32>,
}

impl Stage {
    fn new(dimensions: Option<(u32, u32)>, in_sheet: bool, window: &Window) -> Self {
        // Leave room for the sheet chrome, notice, caption and controls.
        let height = if in_sheet {
            (window.viewport_size().height - px(380.)).clamp(px(112.), px(MAX_HEIGHT))
        } else {
            px(MAX_HEIGHT)
        };
        let ratio = dimensions.map(|(w, h)| w as f32 / h as f32);
        let width = ratio.map_or(px(MAX_WIDTH), |r| {
            (height * r).clamp(px(320.), px(MAX_WIDTH))
        });
        Self {
            width,
            height,
            ratio,
        }
    }

    fn fit<S: Styled>(&self, element: S, cx: &App) -> S {
        let element = element.w_full().max_w(self.width).bg(cx.theme().muted);
        match self.ratio {
            Some(ratio) => element
                .aspect_ratio(ratio)
                .min_h(px(112.))
                .max_h(self.height),
            None => element.h(self.height),
        }
    }
}

pub(in crate::reader::media) fn play(
    clip: Clip,
    cache: &Entity<MediaCache>,
    table_panel: Option<&mut Option<AnyElement>>,
    cx: &App,
) -> AnyElement {
    let in_table = table_panel.is_some();
    let selected = cache
        .read(cx)
        .active
        .as_ref()
        .filter(|a| a.clip.id == clip.id && a.clip.media.url == clip.media.url);
    if let Some(active) = selected {
        active.drawn.set(true);
        if let Some(panel) = table_panel {
            *panel = Some(
                v_flex()
                    .w_full()
                    .pt(px(6.))
                    .gap(px(4.))
                    .text_size(px(13.))
                    .child(clip.name.clone())
                    .child(active.view.clone())
                    .into_any_element(),
            );
        }
    }
    let button = Play {
        clip,
        cache: cache.clone(),
        in_table,
        selected: selected.map(|a| a.view.clone()),
    };
    if in_table {
        button.into_any_element()
    } else {
        let id = button.clip.id.clone();
        super::super::player_row(&id, selected.is_some(), button.into_any_element())
    }
}

#[derive(IntoElement)]
struct Play {
    clip: Clip,
    cache: Entity<MediaCache>,
    in_table: bool,
    selected: Option<Entity<Player>>,
}

// The scrubber gets first refusal. Don't page the sheet out from under
// a focused control, including the row's Play and Close player button.
fn keep_sheet_position(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if matches!(
        event.keystroke.key.as_str(),
        "left" | "right" | "up" | "down" | "pageup" | "pagedown" | "home" | "end"
    ) {
        cx.stop_propagation();
    }
}

impl RenderOnce for Play {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("play-{}", self.clip.id));
        let focus = window
            .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        #[cfg(all(test, feature = "shots"))]
        super::super::SHOTS_FOCUS.with(|map| {
            map.borrow_mut()
                .insert(self.clip.media.url.clone(), focus.clone())
        });
        // Keep the source's keyed focus alive while the player occupies its slot.
        let close = self.selected.is_some();
        if let Some(view) = self.selected.filter(|_| !self.in_table) {
            return view.into_any_element();
        }
        let theme = cx.theme();
        let (height, disc) = if self.in_table {
            (96., 44.)
        } else {
            (112., 52.)
        };
        let label = if close { "Close player" } else { "Play" };
        let frame = self.cache.read(cx).stills.picture(&self.clip.media.url);
        let over_image = frame.is_some();
        let reserved = !self.in_table && self.cache.read(cx).stills.reserved(&self.clip.media.url);
        let stage =
            reserved.then(|| Stage::new(self.clip.video.dimensions, self.clip.in_sheet, window));
        let button = gpui_base::Button::new(id)
            .track_focus(&focus)
            .accessibility_label(format!("{label}: {}", self.clip.name))
            .relative()
            .when_some(stage.as_ref(), |b, s| s.fit(b, cx))
            .when(!reserved, |b| b.w_full().h(px(height)).bg(theme.muted))
            .flex_none()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|s| s.bg(theme.list_hover))
            .focus_visible(|s| s.border_color(theme.ring))
            .when(self.clip.in_sheet, |b| b.on_key_down(keep_sheet_position))
            .when(close, |b| b.text_size(px(13.)).child(label))
            .when(!close, |b| {
                b.aria_description(DISCLOSURE)
                    .tooltip(|w, cx| gpui_component::tooltip::Tooltip::new(DISCLOSURE).build(w, cx))
                    .when(self.cache.read(cx).stills.busy(), |b| {
                        let cache = self.cache.clone();
                        let url = self.clip.media.url.clone();
                        let scroll = self.clip.scroll.clone();
                        b.child(
                            canvas(
                                move |bounds, w, cx| {
                                    let visible =
                                        scroll.bounds().intersect(&w.content_mask().bounds);
                                    if bounds.intersects(&visible) {
                                        cache.update(cx, |c, _| {
                                            c.stills.visible(
                                                &url,
                                                bounds.size.width.into(),
                                                bounds.size.height.into(),
                                                w.scale_factor(),
                                            )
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
                    })
                    .when_some(frame, |b, image| {
                        b.overflow_hidden().child(
                            gpui::img(gpui::ImageSource::Render(image))
                                .object_fit(gpui::ObjectFit::Contain)
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        )
                    })
                    .child(
                        h_flex()
                            .size(px(disc))
                            .justify_center()
                            .rounded_full()
                            .bg(theme.primary)
                            .when(over_image, |d| {
                                d.bg(gpui::rgba(0x121416ed))
                                    .border_1()
                                    .border_color(gpui::white())
                            })
                            .child(gpui::svg().data(TRIANGLE).size(px(disc * 0.5)).text_color(
                                if over_image {
                                    gpui::white()
                                } else {
                                    theme.primary_foreground
                                },
                            )),
                    )
                    .children(crate::app::shots_probe("video-play"))
            })
            .on_click(move |_, w, cx| {
                self.cache.update(cx, |cache, cx| {
                    if close {
                        cache.close_video(w, cx);
                    } else {
                        cache.start_video(self.clip.clone(), focus.clone(), w, cx);
                    }
                })
            });
        // Give the aspect ratio the same containing width as the player.
        // Otherwise the row centres it in space measured at the full column width.
        match stage {
            Some(s) => v_flex()
                .w_full()
                .max_w(s.width)
                .child(button)
                .into_any_element(),
            None => button.into_any_element(),
        }
    }
}

fn time(seconds: f64) -> String {
    let seconds = seconds as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Player {
    fn scrubber(&self, duration: f64, cx: &Context<Self>) -> AnyElement {
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let rect = bounds.clone();
        let target = move |x: Pixels| {
            let rect = bounds.get();
            f64::from((x - rect.left()) / rect.size.width) * duration
        };
        let drag = target.clone();
        let theme = cx.theme();
        div()
            .id("video-seek")
            .role(Role::Slider)
            .track_focus(&self.seek_focus)
            .aria_label(format!("Position: {}", self.name))
            .aria_value(format!("{} / {}", time(self.elapsed), time(duration)))
            .aria_numeric_value(self.elapsed)
            .aria_numeric_value_step(5.)
            .on_a11y_action(AccessibleAction::Increment, {
                let view = cx.weak_entity();
                move |_, w, cx| {
                    let _ = view.update(cx, |p, cx| p.seek(p.elapsed + 5., w, cx));
                }
            })
            .on_a11y_action(AccessibleAction::Decrement, {
                let view = cx.weak_entity();
                move |_, w, cx| {
                    let _ = view.update(cx, |p, cx| p.seek(p.elapsed - 5., w, cx));
                }
            })
            .on_key_down(cx.listener(|p, event: &KeyDownEvent, w, cx| {
                let delta = match event.keystroke.key.as_str() {
                    "left" => -5.,
                    "right" => 5.,
                    _ => return,
                };
                cx.stop_propagation();
                p.seek(p.elapsed + delta, w, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, w, cx| {
                    p.seek_focus.focus(w, cx);
                    p.seek(target(e.position.x), w, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |p, e: &MouseMoveEvent, w, cx| {
                if e.dragging() && p.seek_focus.is_focused(w) {
                    p.seek(drag(e.position.x), w, cx);
                }
            }))
            .relative()
            .w_full()
            .h(px(22.))
            .flex()
            .items_center()
            .cursor_pointer()
            .rounded(px(4.))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.border)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(theme.primary)
                            .w(relative((self.elapsed / duration).clamp(0., 1.) as f32)),
                    ),
            )
            .child(
                canvas(move |b, _, _| rect.set(b), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .into_any_element()
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = Stage::new(self.dimensions, self.in_sheet, window);
        let view = cx.weak_entity();
        let visibility = canvas(
            move |bounds, w, cx| {
                let _ = view.update(cx, |p, cx| {
                    let viewport = p.scroll.bounds();
                    // Reveal once, on explicit Play. Finishing a download must
                    // never pull a reader back after they scrolled away.
                    match p.reveal {
                        Reveal::Pending => {
                            p.reveal = Reveal::Done;
                            let dy = bounds.bottom() + px(CONTROLS_HEIGHT) - viewport.bottom();
                            if dy > px(0.) && p.primary.is_focused(w) {
                                p.reveal = Reveal::Shifted {
                                    top: bounds.top() - dy,
                                    dy,
                                };
                                let offset = p.scroll.offset();
                                p.scroll.set_offset(gpui::point(offset.x, offset.y - dy));
                                w.defer(cx, |w, _| w.refresh());
                                return;
                            }
                        }
                        // Anchored picture growth changes the scroll offset but
                        // keeps the player here. A reader's scroll moves it.
                        Reveal::Shifted { top, .. } if (bounds.top() - top).abs() >= px(1.) => {
                            p.reveal = Reveal::Done;
                        }
                        _ => {}
                    }
                    if bounds.intersects(&viewport.intersect(&w.content_mask().bounds)) {
                        p.visible = true;
                        // A small download may finish before the first layout.
                        if p.phase == Phase::Ready && p.armed {
                            let view = cx.weak_entity();
                            w.defer(cx, move |w, cx| {
                                let _ = view.update(cx, |p, cx| {
                                    if p.phase == Phase::Ready {
                                        p.ready(w, cx);
                                    }
                                });
                            });
                        }
                    } else {
                        p.hide(cx);
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let (status, action) = match self.phase {
            Phase::Downloading => ("Downloading…", "Cancel"),
            Phase::Ready => ("Ready", "Play"),
            Phase::Preparing => ("Preparing…", "Pause"),
            Phase::Playing => ("Playing", "Pause"),
            Phase::Paused => ("Paused", "Resume"),
            Phase::Ended => ("Ended", "Replay"),
            Phase::Failed => ("Couldn’t download video", "Try again"),
            Phase::Unsupported => ("Couldn’t play video", "Close"),
            Phase::Large => (LARGE, "Close"),
            Phase::Closed => return div().into_any_element(),
        };
        let owner = self.owner.clone();
        let phase = self.phase;
        let close = matches!(
            phase,
            Phase::Downloading | Phase::Unsupported | Phase::Large
        );
        let main = Button::new("video-action")
            .small()
            .label(action)
            .track_focus(&self.primary)
            .children(crate::app::shots_probe("video-action"))
            .accessibility_label(format!("{status}. {action}: {}", self.name))
            .when(matches!(phase, Phase::Ready | Phase::Failed), |button| {
                button.tooltip(DISCLOSURE)
            })
            .on_click(move |_, w, cx| {
                let _ = owner.update(cx, |cache, cx| {
                    let Some(active) = &cache.active else { return };
                    match phase {
                        _ if close => {
                            cache.close_video(w, cx);
                        }
                        Phase::Failed => {
                            cache.start_video(active.clip.clone(), active.source.clone(), w, cx)
                        }
                        _ => active.view.update(cx, |p, cx| p.toggle(w, cx)),
                    }
                });
            });
        let picture = matches!(
            self.phase,
            Phase::Playing | Phase::Preparing | Phase::Paused | Phase::Ended
        );
        let title = if self.phase == Phase::Downloading {
            self.percent
                .map_or_else(|| status.to_owned(), |n| format!("{status} {n}%"))
        } else {
            status.to_owned()
        };
        let mute = if self.muted { "Unmute" } else { "Mute" };
        let owner = self.owner.clone();
        let theme = cx.theme();
        let clock = self.duration.map_or_else(
            || time(self.elapsed),
            |d| format!("{} / {}", time(self.elapsed), time(d)),
        );
        let frame = self.native.as_ref().and_then(|n| n.frame());
        let has_frame = frame.is_some();
        v_flex()
            .when(self.in_sheet, |panel| {
                panel.on_key_down(keep_sheet_position)
            })
            .w_full()
            .max_w(stage.width)
            .gap(px(4.))
            .text_size(px(13.))
            .child(
                stage
                    .fit(div(), cx)
                    .id("video-picture")
                    .relative()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .children(crate::app::shots_probe("video-picture"))
                    .when(picture, |d| {
                        d.role(Role::Button)
                            .tab_index(0)
                            .aria_label(format!("{action}: {}", self.name))
                            .cursor_pointer()
                            .focus_visible(|s| s.border_color(theme.ring))
                            .on_click(cx.listener(|p, _, w, cx| p.toggle(w, cx)))
                            .children(frame)
                    })
                    .when(!has_frame, |d| {
                        d.flex().items_center().justify_center().child(title)
                    })
                    .child(visibility),
            )
            .child(
                div()
                    .w_full()
                    .h(px(22.))
                    .when_some(self.duration.filter(|_| picture), |d, duration| {
                        d.child(self.scrubber(duration, cx))
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .min_h(px(CONTROLS_HEIGHT - 30.))
                    .gap(px(8.))
                    .items_center()
                    .child(main)
                    .when(has_frame, |row| {
                        row.child(div().text_color(theme.muted_foreground).child(clock))
                            .child(
                                Button::new("video-mute")
                                    .small()
                                    .label(mute)
                                    .accessibility_label(format!("{mute}: {}", self.name))
                                    .on_click(cx.listener(|p, _, _, cx| {
                                        p.muted = !p.muted;
                                        if let Some(native) = &mut p.native {
                                            native.mute(p.muted);
                                        }
                                        cx.notify();
                                    })),
                            )
                    })
                    .when(!close, |row| {
                        row.child(
                            Button::new("video-close")
                                .small()
                                .label("Close")
                                .children(crate::app::shots_probe("video-close"))
                                .accessibility_label(format!("Close: {}", self.name))
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |cache, cx| cache.close_video(w, cx));
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}
