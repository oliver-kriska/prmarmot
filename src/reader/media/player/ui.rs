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
use super::{Clip, MediaCache, Phase, Player};

pub(in crate::reader::media) fn play(
    clip: Clip,
    cache: &Entity<MediaCache>,
    panel: &mut Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let selected = cache
        .read(cx)
        .active
        .as_ref()
        .filter(|a| a.clip.id == clip.id && a.clip.media.url == clip.media.url);
    if let Some(active) = selected {
        active.drawn.set(true);
        *panel = Some(active.view.clone().into_any_element());
    }
    Play {
        clip,
        cache: cache.clone(),
        selected: selected.is_some(),
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct Play {
    clip: Clip,
    cache: Entity<MediaCache>,
    selected: bool,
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
        let label = if self.selected {
            "Close player"
        } else {
            "Play"
        };
        Button::new(id)
            .small()
            .label(label)
            .track_focus(&focus)
            .accessibility_label(format!("{label}: {}", self.clip.name))
            .when(!self.selected, |button| button.tooltip(DISCLOSURE))
            .when(self.clip.sheet_scroll.is_some(), |button| {
                button.on_key_down(keep_sheet_position)
            })
            .on_click(move |_, w, cx| {
                self.cache.update(cx, |cache, cx| {
                    if self.selected {
                        cache.close_video(w, cx);
                    } else {
                        cache.start_video(self.clip.clone(), focus.clone(), w, cx);
                    }
                })
            })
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
        let in_sheet = self.sheet_scroll.is_some();
        // The sheet reserves 180 pt for window and dialog chrome. Leave
        // another 200 for the upload row, notice, title and controls.
        let height = if in_sheet {
            (window.viewport_size().height - px(380.)).min(px(MAX_HEIGHT))
        } else {
            px(MAX_HEIGHT)
        };
        let view = cx.weak_entity();
        let visibility = canvas(
            move |bounds, w, cx| {
                let visible = bounds.intersects(&w.content_mask().bounds);
                let _ = view.update(cx, |p, cx| {
                    // Reveal Cancel and then the expanded controls once. A
                    // later scroll away must pause, never pull the user back.
                    if std::mem::take(&mut p.reveal) {
                        if let Some(scroll) = &p.sheet_scroll {
                            let bottom = bounds.bottom() + px(60.); // scrubber and buttons
                            let dy = bottom - scroll.bounds().bottom();
                            if dy > px(0.) {
                                let offset = scroll.offset();
                                scroll.set_offset(gpui::point(offset.x, offset.y - dy));
                                w.defer(cx, |w, _| w.refresh());
                                return;
                            }
                        }
                    }
                    if visible {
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
            .when(in_sheet, |panel| panel.on_key_down(keep_sheet_position))
            .w_full()
            .max_w(px(MAX_WIDTH))
            .gap(px(4.))
            .pt(px(6.))
            .text_size(px(13.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .justify_between()
                    .child(self.name.clone())
                    .child(div().text_color(theme.muted_foreground).child(title)),
            )
            .child(
                div()
                    .id("video-picture")
                    .relative()
                    .w_full()
                    .when(picture, |d| {
                        d.role(Role::Button)
                            .tab_index(0)
                            .aria_label(format!("{action}: {}", self.name))
                            .cursor_pointer()
                            .bg(gpui::black())
                            .h(height)
                            .border_1()
                            .border_color(theme.border)
                            .focus_visible(|s| s.border_color(theme.ring))
                            .on_click(cx.listener(|p, _, w, cx| p.toggle(w, cx)))
                            .children(frame)
                    })
                    .when(!picture, |d| d.h(px(1.)))
                    .child(visibility),
            )
            .when(picture, |d| {
                d.when_some(self.duration, |d, duration| {
                    d.child(self.scrubber(duration, cx))
                })
            })
            .child(
                h_flex()
                    .flex_wrap()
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
