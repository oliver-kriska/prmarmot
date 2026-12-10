//! The repository picker's section titles against the rows under them,
//! measured: with the menu open and an empty query, each title's laid-out
//! box ("Pinned", the "N repositories" count over the actions) must not
//! overlap the first row of its section. The boxes are the probed text
//! boxes inside the list's entries (`repo_list::SHOTS_PICKER`), from the
//! headless frame's layout, not from pixels.
//!
//!     cargo test -p prmarmot --features shots shots::picker_headings -- --test-threads=1 --ignored --nocapture

use std::time::Duration;

use super::*;

const W: f32 = 1200.;
const H: f32 = 800.;

fn click(cx: &mut HeadlessAppContext, any: AnyWindowHandle, at: gpui::Point<gpui::Pixels>) {
    for input in [
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        }),
    ] {
        cx.update_window(any, |_, window, cx| {
            window.dispatch_event(input, cx);
        })
        .expect("click");
        cx.run_until_parked();
    }
}

#[test]
#[ignore = "fails today: the picker's first section has no title, the list sizes every \
            section title from the first one, so each title gets a zero-height slot and \
            is drawn over the row below it; held until the fix is chosen"]
fn section_titles_do_not_overlap_their_first_row() {
    let home = isolate(&demo_config("light"));
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    crate::app::repo_list::SHOTS_PICKER.with(|map| map.borrow_mut().clear());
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
        .open_window(size(px(W), px(H)), |window, cx| {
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
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let root_read = root.clone();
    settle(&mut cx, Duration::from_secs(20), |cx| {
        let app = root_read.read(cx);
        !app.shots_discovery().0
            && app
                .shots_repo_outline(cx)
                .last()
                .is_some_and(|(title, _)| title.is_some())
    });
    let outline = cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    println!("picker outline {outline:?}");
    assert_eq!(outline[0].0, None, "the first section has no title");
    let titled: Vec<(String, String)> = outline
        .iter()
        .filter_map(|(title, rows)| Some((title.clone()?, rows.first()?.clone())))
        .collect();
    assert!(
        titled.iter().any(|(title, _)| title == "Pinned"),
        "{titled:?}"
    );
    assert!(titled.len() >= 2, "Pinned and the count: {titled:?}");

    let any: AnyWindowHandle = window.into();
    let draw = |cx: &mut HeadlessAppContext| {
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        cx.run_until_parked();
    };
    draw(&mut cx);
    let at = crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get("repo-picker").copied())
        .expect("the picker was drawn")
        .center();
    click(&mut cx, any, at);
    for _ in 0..12 {
        draw(&mut cx);
        cx.advance_clock(Duration::from_millis(250));
        std::thread::sleep(Duration::from_millis(40));
    }
    let scale = cx
        .update_window(any, |_, window, _| window.scale_factor())
        .expect("scale");
    let boxes = crate::app::repo_list::SHOTS_PICKER.with(|map| map.borrow().clone());
    shoot(&mut cx, any, "picker-headings-light");
    let _ = std::fs::remove_dir_all(home);

    let y = |b: &gpui::Bounds<gpui::Pixels>| (f32::from(b.top()), f32::from(b.size.height));
    println!("scale factor {scale}");
    let mut all: Vec<_> = boxes.iter().map(|(key, b)| (y(b), key.clone())).collect();
    all.sort_by(|a, b| a.0 .0.total_cmp(&b.0 .0));
    for ((top, height), key) in &all {
        println!("  {key} y={top:.1} h={height:.1}");
    }
    let mut overlaps = Vec::new();
    for (title, first) in &titled {
        let t = boxes
            .get(&format!("title:{title}"))
            .unwrap_or_else(|| panic!("{title:?} was drawn: {:?}", boxes.keys()));
        let r = boxes
            .get(&format!("row:{first}"))
            .unwrap_or_else(|| panic!("{first:?} was drawn: {:?}", boxes.keys()));
        let ((ty, th), (ry, rh)) = (y(t), y(r));
        println!(
            "title {title:?} y={ty:.1} h={th:.1} (to {:.1}) | first row {first:?} y={ry:.1} h={rh:.1} (to {:.1})",
            ty + th,
            ry + rh
        );
        if ty < ry + rh && ry < ty + th {
            overlaps.push(format!(
                "{title:?} y {ty:.1}..{:.1} over {first:?} y {ry:.1}..{:.1}",
                ty + th,
                ry + rh
            ));
        }
    }
    assert!(
        overlaps.is_empty(),
        "section titles drawn over their first row: {overlaps:?}"
    );
}
