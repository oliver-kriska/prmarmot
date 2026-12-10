//! Settings > Reading changes in its dialog, opened the way More > Reading
//! settings opens it: Classic and Glacier, light and dark, in the app's
//! first window and in its least one. The order the section's parts are
//! drawn in, their controls' right edges and where focus lands are read
//! back, not judged from pixels.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    div, px, size, AnyWindowHandle, AppContext, Bounds, Context, Entity, HeadlessAppContext,
    IntoElement, ParentElement, Pixels, Render, Styled, Window,
};
use gpui_component::{ActiveTheme, WindowExt};

use super::{demo_config, headless, isolate, let_time_pass, settle, shoot};
use crate::settings::SettingsView;

/// What the dialog sits over: the window's own colour, nothing else.
struct Backdrop;

impl Render for Backdrop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(cx.theme().background)
    }
}

/// The section's parts in the order the design draws them.
const ORDER: [&str; 7] = [
    "reading-sample",
    "reading-syntax",
    "reading-colours",
    "reading-reader-heading",
    "reading-layout",
    "reading-resolved",
    "reading-comments",
];

/// Each row's control, for the right-edge readback.
const CONTROLS: [&str; 5] = [
    "reading-syntax-control",
    "reading-colours-control",
    "reading-layout-control",
    "reading-resolved-control",
    "reading-comments-control",
];

pub(super) struct Opened {
    pub(super) cx: HeadlessAppContext,
    pub(super) window: AnyWindowHandle,
    pub(super) view: Entity<SettingsView>,
    pub(super) home: std::path::PathBuf,
    /// The app's LookChanged route, kept while the dialog is open.
    _applies: gpui::Subscription,
}

/// The Settings dialog as the app builds it (560 wide, titled, no close
/// button) over a plain window. `prepare` writes into the isolated config
/// directory before the look is read; `act` changes the draft as a click
/// would, then More > Reading settings' call opens the section.
pub(super) fn open(
    skin: &str,
    theme: &str,
    width: f32,
    height: f32,
    prepare: impl FnOnce(&std::path::Path),
    act: impl FnOnce(&mut SettingsView, &mut Window, &mut Context<SettingsView>),
) -> Opened {
    let home =
        isolate(&demo_config(theme).replace("skin = \"classic\"", &format!("skin = \"{skin}\"")));
    prepare(&home);
    let (file, _) = crate::config::ConfigWarnings::load();
    let look = crate::skin::Look::from_file(&file);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(look);
    });
    let mut view = None;
    let window = cx
        .open_window(size(px(width), px(height)), |window, cx| {
            let pref = crate::theme::ThemePref::resolve(Some(theme));
            pref.apply(window, cx);
            view = Some(cx.new(|cx| SettingsView::new(None, pref, window, cx)));
            let backdrop = cx.new(|_| Backdrop);
            cx.new(|cx| gpui_component::Root::new(backdrop, window, cx))
        })
        .expect("headless window");
    let view = view.expect("settings");
    let window: AnyWindowHandle = window.into();
    // The app's LookChanged route (apply_look): the draft's look as the
    // global, the theme re-applied, so the preview's colours are the ones
    // a real picker click shows.
    let applies = cx.update(|cx| {
        cx.subscribe(&view, move |settings, event, cx| {
            if let crate::settings::SettingsEvent::LookChanged = event {
                let (look, theme) = settings.read(cx).preview();
                cx.set_global(look);
                let _ = window.update(cx, |_, window, cx| theme.apply(window, cx));
            }
        })
    });
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    // As the kit's own dialog tests: reduced motion settles the entrance on
    // its first frame (headless, no animation clock).
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update_window(window, |_, window, cx| {
        let settings = view.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Settings")
                .w(px(560.))
                .close_button(false)
                .child(settings.clone())
        });
        view.update(cx, |settings, cx| {
            act(settings, window, cx);
            settings.shots_reading(window, cx);
        });
    })
    .expect("open");
    settle(&mut cx, Duration::from_secs(2), |_| true);
    let_time_pass(&mut cx, window, Duration::from_millis(800));
    Opened {
        cx,
        window,
        view,
        home,
        _applies: applies,
    }
}

/// Presses `key` in the window, as the keyboard does, and lets it settle.
fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &'static str) {
    // Down, then up: Space activates a button on its release.
    cx.update_window(window, |_, window, cx| {
        let keystroke = gpui::Keystroke::parse(key).expect("key");
        window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    })
    .expect("press");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("draw");
}

/// The two On/Off settings from the keyboard: each one Tab stop that Space
/// switches, Tab going on to the next row's control. What went wrong, if
/// anything.
fn keyboard(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    view: &Entity<SettingsView>,
) -> Vec<String> {
    let mut failures = Vec::new();
    let focused = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| {
            view.read(cx).shots_reading_focus(window, cx).0
        })
        .expect("focus")
    };
    let switches =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).shots_reading_switches());
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |settings, cx| {
            settings.shots_focus_reading_first(window, cx)
        });
    })
    .expect("first");
    cx.run_until_parked();
    let before = switches(cx);
    press(cx, window, "space");
    if switches(cx).0 == before.0 {
        failures.push("Space on Syntax colouring left it as it was".to_owned());
    }
    press(cx, window, "tab");
    if focused(cx) != Some("reading-colours") {
        failures.push(format!(
            "Tab from Syntax colouring landed in {:?}, not Diff colours",
            focused(cx)
        ));
    }
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |settings, cx| {
            settings.shots_focus_reading_row("reading-resolved", window, cx)
        });
    })
    .expect("resolved row");
    cx.run_until_parked();
    press(cx, window, "tab");
    if focused(cx) != Some("reading-resolved") {
        failures.push(format!(
            "Tab into Include resolved threads landed in {:?}",
            focused(cx)
        ));
    }
    press(cx, window, "space");
    if switches(cx).1 == before.1 {
        failures.push("Space on Include resolved threads left it as it was".to_owned());
    }
    press(cx, window, "tab");
    if focused(cx) != Some("reading-comments") {
        failures.push(format!(
            "Tab from Include resolved threads landed in {:?}, not Comments",
            focused(cx)
        ));
    }
    failures
}

fn drawn() -> HashMap<&'static str, Bounds<Pixels>> {
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow().clone())
}

/// Reading changes as the design lays it out: the working sample sits
/// directly above Syntax colouring and Diff colours; under a hairline and
/// the "Reader" sub-heading come Layout, Include resolved threads and
/// Comments; every control sits on its label's line, right edges aligned;
/// More > Reading settings still lands on the section's first control,
/// now Syntax colouring. Pictures first, readbacks after, so a failing
/// layout still leaves its pictures.
#[test]
fn reading_settings_sample_sits_above_its_controls() {
    let mut failures = Vec::new();
    for skin in ["classic", "glacier"] {
        for theme in ["light", "dark"] {
            for (width, height, tag) in [(1440., 860., "1440"), (900., 560., "900x560")] {
                let Opened {
                    mut cx,
                    window,
                    view,
                    home,
                    ..
                } = open(skin, theme, width, height, |_| {}, |_, _, _| {});
                let name = format!("reading-settings-{tag}-{skin}-{theme}");
                assert!(shoot(&mut cx, window, &name).exists());
                let bounds = drawn();
                let (focused, first) = cx
                    .update_window(window, |_, window, cx| {
                        view.read(cx).shots_reading_focus(window, cx)
                    })
                    .expect("focus");
                // The rest of the section at the least window: Tab's
                // focus-follow brings Comments into view.
                if tag == "900x560" {
                    cx.update_window(window, |_, window, cx| {
                        view.update(cx, |settings, cx| {
                            settings.shots_focus_reading_last(window, cx)
                        });
                    })
                    .expect("focus last");
                    let_time_pass(&mut cx, window, Duration::from_millis(100));
                    let _ = shoot(&mut cx, window, &format!("{name}-end"));
                    // Comments came into view with its one-line help, above
                    // the footer.
                    let caption = drawn().get("reading-comments-caption").copied();
                    let form_bottom = cx.update(|cx| view.read(cx).shots_form_bottom());
                    match caption {
                        Some(caption) if f32::from(caption.bottom()) <= form_bottom + 0.5 => {}
                        _ => failures.push(format!(
                            "{name}-end: Comments help at {:?}, the form ends at {form_bottom}",
                            caption.map(|c| f32::from(c.bottom()))
                        )),
                    }
                }
                failures.extend(
                    keyboard(&mut cx, window, &view)
                        .into_iter()
                        .map(|failure| format!("{name}: {failure}")),
                );
                let mut order: Vec<(&str, f32)> = ORDER
                    .iter()
                    .filter_map(|key| bounds.get(key).map(|b| (*key, f32::from(b.top()))))
                    .collect();
                order.sort_by(|a, b| a.1.total_cmp(&b.1));
                let order: Vec<&str> = order.into_iter().map(|(key, _)| key).collect();
                if order != ORDER {
                    failures.push(format!("{name}: drawn in the order {order:?}"));
                }
                if focused != Some("reading-syntax") || !first {
                    failures.push(format!(
                        "{name}: focus on {focused:?} (first control: {first})"
                    ));
                }
                let rights: Vec<f32> = CONTROLS
                    .iter()
                    .filter_map(|key| bounds.get(key).map(|b| f32::from(b.right())))
                    .collect();
                if rights.len() != CONTROLS.len()
                    || rights.iter().any(|right| (right - rights[0]).abs() > 0.5)
                {
                    failures.push(format!("{name}: control right edges {rights:?}"));
                }
                for (row, control) in ORDER[1..3].iter().chain(&ORDER[4..]).zip(CONTROLS) {
                    let (Some(row), Some(control)) = (bounds.get(row), bounds.get(control)) else {
                        continue;
                    };
                    // One line: the control inside its label's row.
                    if control.top() < row.top() || control.bottom() > row.bottom() {
                        failures.push(format!("{name}: {control:?} outside its row {row:?}"));
                    }
                }
                let _ = std::fs::remove_dir_all(home);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
