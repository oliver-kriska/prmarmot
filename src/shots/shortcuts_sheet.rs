//! The keyboard shortcuts sheet's list: a thumb that stands while the list
//! is longer than the sheet, and keys that scroll it for a person with no
//! pointer (↑ ↓ a line, Page Up/Down a page, Home/End the ends).

use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, HeadlessAppContext, Pixels};

use super::{demo_config, headless, isolate, let_time_pass, settle, shoot};

struct Sheet {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    home: std::path::PathBuf,
}

fn open(theme: &str, height: f32) -> Sheet {
    let config = demo_config(theme).replace("scope = \"all\"", "scope = \"repo\"");
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
    });
    let mut state = None;
    let window = cx
        .open_window(size(px(1440.), px(height)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
    cx.update(|cx| cx.set_reduce_motion(true));
    settle(&mut cx, Duration::from_secs(30), |cx| {
        let board = state.read(cx);
        !board.rows.is_empty() && board.last_synced.is_some()
    });
    let any: AnyWindowHandle = window.into();
    let mut sheet = Sheet { cx, any, home };
    sheet.show();
    sheet
}

impl Sheet {
    fn show(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx)
            })
            .expect("open the sheet");
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(800));
        assert!(self.open_now(), "the sheet opened");
    }

    fn open_now(&mut self) -> bool {
        self.cx
            .update_window(self.any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.has_active_dialog(cx)
            })
            .expect("dialog state")
    }

    fn scroll(&self) -> gpui::ScrollHandle {
        crate::app::chrome::SHOTS_SHEET_SCROLL
            .with(|slot| slot.borrow().clone())
            .expect("the sheet's list")
    }

    /// How far down the list is, and how far it can go.
    fn place(&self) -> (f32, f32) {
        let scroll = self.scroll();
        (
            -f32::from(scroll.offset().y),
            f32::from(scroll.max_offset().y),
        )
    }

    /// A real key press, down then up, as the person's keyboard sends it.
    fn press(&mut self, key: &'static str) {
        self.cx
            .update_window(self.any, |_, window, cx| {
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
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(100));
    }

    /// A wheel turned over the list, down by `pt`, as a mouse sends it.
    fn wheel(&mut self, pt: f32) {
        let list = self.list();
        let at = gpui::point(list.left() + px(100.), list.top() + px(60.));
        let wheel = gpui::PlatformInput::Scroll(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-pt))),
            ..Default::default()
        });
        self.cx
            .update_window(self.any, |_, window, cx| window.dispatch_event(wheel, cx))
            .expect("wheel");
        for _ in 0..6 {
            let_time_pass(&mut self.cx, self.any, Duration::from_millis(100));
        }
    }

    /// The wheel scrolls the list itself, to its end, and the sheet around
    /// it stays put: nothing else in the dialog has room to scroll.
    fn wheel_reaches_the_end(&mut self) {
        let top = self.list().top();
        self.wheel(4000.);
        let (down, max) = self.place();
        assert_eq!(down, max, "the wheel scrolls the list to its last line");
        assert_eq!(self.list().top(), top, "the sheet itself does not scroll");
        self.press("home");
    }

    fn list(&self) -> gpui::Bounds<Pixels> {
        crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get("shortcut-list").copied())
            .expect("the list is drawn")
    }

    /// The longest upright run of pixels unlike the sheet's own background,
    /// in the list's right-hand 12 points, in points. A standing thumb is
    /// a long one; keycaps alone break at every row's gap.
    fn right_edge_run(&mut self) -> f32 {
        let list = self.list();
        let image = self
            .cx
            .capture_screenshot(self.any)
            .expect("render to image");
        let scale = image.width() as f32 / 1440.;
        let at = |x: f32, y: f32| image.get_pixel((x * scale) as u32, (y * scale) as u32).0;
        // The sheet's padding, just left of the list.
        let bg = at(f32::from(list.left()) - 6., f32::from(list.top()) + 2.);
        let y0 = (f32::from(list.top()) * scale) as u32;
        let y1 = (f32::from(list.bottom()) * scale) as u32;
        let x1 = (f32::from(list.right()) * scale) as u32;
        let x0 = ((f32::from(list.right()) - 12.) * scale) as u32;
        let mut best = 0u32;
        for x in x0..x1.min(image.width()) {
            let mut run = 0u32;
            for y in y0..y1.min(image.height()) {
                let p = image.get_pixel(x, y).0;
                let unlike = (0..3).any(|c| (i32::from(p[c]) - i32::from(bg[c])).abs() > 6);
                run = if unlike { run + 1 } else { 0 };
                best = best.max(run);
            }
        }
        best as f32 / scale
    }

    fn shoot(&mut self, name: &str) {
        shoot(&mut self.cx, self.any, name);
    }

    fn type_keys(&mut self, keys: &[&'static str]) {
        for key in keys {
            self.cx
                .update_window(self.any, |_, window, cx| {
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                })
                .expect("type into the filter");
            self.cx.run_until_parked();
        }
    }

    fn finish(self) {
        std::env::remove_var("PRMARMOT_DEMO_NOW");
        let _ = std::fs::remove_dir_all(self.home);
    }
}

#[test]
fn filtering_is_a_reference_and_never_runs_a_shortcut() {
    let mut sheet = open("light", 560.);
    let rows = || crate::app::SHOTS_SHEET.with(|slot| slot.borrow().clone());
    let all = rows();
    let list = sheet.list();
    sheet.press("end");
    sheet.type_keys(&["c", "m", "d", "space", "f"]);
    let matches = rows();
    assert_eq!(
        matches.len(),
        3,
        "board search, changes Find and overview Find: {matches:?}"
    );
    assert_eq!(matches[0].0, None);
    assert_eq!(matches[1].0, Some("Reader"));
    assert_eq!(matches[1].1, "Find in loaded changes");
    assert_eq!(matches[2].0, Some("Reader"));
    assert_eq!(matches[2].1, "Find in overview");
    assert_eq!(sheet.place().0, 0.);
    assert_eq!(sheet.list(), list);
    sheet.shoot("keys-sheet-filter-light");
    sheet.press("enter");
    assert!(sheet.open_now());
    sheet.type_keys(&["/", "?", "q", "space"]);
    assert!(sheet.open_now() && rows().is_empty());
    assert_eq!(sheet.list(), list);
    sheet.shoot("keys-sheet-empty-light");
    sheet.press("tab");
    sheet.press("escape");
    assert!(sheet.open_now() && rows() == all);
    sheet.type_keys(&["j", "u", "m", "p"]);
    assert_eq!(rows().len(), 1);
    assert_eq!(rows()[0].1, "Jump back after a thread");
    sheet.press("tab");
    sheet.press("shift-tab");
    sheet.press("enter");
    assert!(sheet.open_now());
    sheet.press("tab");
    sheet.press("space");
    assert!(!sheet.open_now());
    sheet.show();
    assert_eq!(rows(), all);
    sheet.press("escape");
    assert!(!sheet.open_now());
    let root =
        crate::app::SHOTS_ROOT.with(|slot| slot.borrow().as_ref().unwrap().upgrade().unwrap());
    sheet
        .cx
        .update_window(sheet.any, |_, window, cx| {
            assert_eq!(root.read(cx).shots_focused(window, cx), "table");
        })
        .unwrap();
    sheet.finish();
}

/// A list longer than the sheet shows a thumb at rest, light and dark,
/// so the last line drawn does not read as the list's end.
#[test]
fn the_sheet_shows_there_is_more_below() {
    for theme in ["light", "dark"] {
        let mut sheet = open(theme, 800.);
        let (down, max) = sheet.place();
        assert_eq!(down, 0., "the list opens at its top");
        assert!(max > 100., "the list is longer than the sheet: {max}");
        let run = sheet.right_edge_run();
        assert!(
            run > 150.,
            "{theme}: a thumb stands at the list's edge ({run} pt)"
        );
        sheet.wheel_reaches_the_end();
        sheet.shoot(&format!("keys-sheet-thumb-{theme}"));
        sheet.finish();
    }
    // The smallest window the app allows: 260 pt of the list, the thumb
    // shorter, the rest a key or a scroll away.
    let mut sheet = open("light", 560.);
    let list = sheet.list();
    assert_eq!(f32::from(list.size.height), 260., "260 pt of the list");
    assert!(sheet.place().1 > 600., "most of it below");
    let run = sheet.right_edge_run();
    assert!(
        run > 60.,
        "the thumb stands in the smallest window ({run} pt)"
    );
    sheet.wheel_reaches_the_end();
    sheet.shoot("keys-sheet-smallest-light");
    sheet.finish();
}

/// A window tall enough for the whole list shows all of it, with no thumb
/// and nothing for the keys to move.
#[test]
fn a_tall_window_shows_the_whole_list_without_a_thumb() {
    // With Find in overview the list needs 1,141 pt, one more than a
    // 1,440 pt window leaves after reserving 300 pt for the rest of the sheet.
    let mut sheet = open("light", 1500.);
    let (_, max) = sheet.place();
    assert_eq!(max, 0., "the whole list fits");
    let run = sheet.right_edge_run();
    assert!(run < 40., "no thumb, keycaps only ({run} pt)");
    sheet.press("end");
    assert_eq!(sheet.place().0, 0., "End has nothing to move");
    sheet.shoot("keys-sheet-whole-light");
    sheet.finish();
}

/// With no pointer, the keys reach the lines below: ↓ and ↑ a line, Page
/// Down and Page Up a page, End and Home the ends. The sheet stays open
/// through them; Tab, Enter and Esc still do what they did.
#[test]
fn the_keys_scroll_the_sheet() {
    let mut sheet = open("light", 800.);
    let (_, max) = sheet.place();
    assert!(max > 100., "the last line starts hidden: {max}");
    sheet.press("down");
    let (line, _) = sheet.place();
    assert!(line > 20. && line < 48., "↓ moves a line: {line}");
    sheet.press("up");
    assert_eq!(sheet.place().0, 0., "↑ moves it back");
    sheet.press("pagedown");
    let (page, _) = sheet.place();
    assert!(page > 400., "Page Down moves about a sheet: {page}");
    let mut presses = 1;
    while sheet.place().0 < max && presses < 5 {
        sheet.press("pagedown");
        presses += 1;
    }
    assert_eq!(sheet.place().0, max, "Page Down reaches the last line");
    assert_eq!(presses, 2, "in two pages from the top at this height");
    sheet.press("pageup");
    assert!(sheet.place().0 < max, "Page Up goes back up");
    sheet.press("home");
    assert_eq!(sheet.place().0, 0., "Home goes to the first line");
    sheet.press("end");
    assert_eq!(sheet.place().0, max, "End brings the last line into view");
    sheet.shoot("keys-sheet-end-light");
    assert!(sheet.open_now(), "the keys leave the sheet open");
    sheet.press("tab");
    assert!(sheet.open_now(), "Tab stays in the sheet");
    sheet.press("enter");
    assert!(!sheet.open_now(), "Enter on Done closes the sheet");
    sheet.show();
    assert_eq!(sheet.place().0, 0., "it opens again at its top");
    sheet.press("end");
    sheet.press("escape");
    assert!(!sheet.open_now(), "Esc closes the sheet");
    sheet.finish();
}
