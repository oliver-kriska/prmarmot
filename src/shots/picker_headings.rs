//! The repository picker's section titles against the rows under them,
//! measured: with the menu open, each title's laid-out box must not overlap
//! the first row of its section, both unfiltered and with a query that
//! hides the All row (so another group is the first one the list measures).
//! The boxes are the probed text boxes inside the list's entries
//! (`repo_list::SHOTS_PICKER`), from the headless frame's layout, not from
//! pixels.
//!
//!     cargo test -p prmarmot --features shots shots::picker_headings -- --test-threads=1 --nocapture

use std::time::Duration;

use super::*;

const W: f32 = 1200.;
const H: f32 = 800.;

/// Matches every demo name (they all hold a `-`) and none of the All rows
/// or actions.
pub(super) const HIDES_ALL: &str = "-";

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

/// Boots `config`, waits for discovery, opens the picker, types `query`
/// into its search, saves the picture as `name`, and returns every title
/// that overlaps the first row of its section (empty when none does).
pub(super) fn measure(config: &str, query: &str, name: &str) -> Vec<String> {
    let home = isolate(config);
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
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
    // Discovery has counted: the actions sit under the count.
    let root_read = root.clone();
    settle(&mut cx, Duration::from_secs(20), |cx| {
        let app = root_read.read(cx);
        !app.shots_discovery().0
            && app
                .shots_repo_outline(cx)
                .last()
                .and_then(|(title, _)| title.as_deref())
                .is_some_and(|title| title.chars().next().is_some_and(|c| c.is_ascii_digit()))
    });
    let unfiltered = cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    // As the list's own search: rows whose title holds the query, and only
    // the groups that kept a row.
    let lower = query.to_lowercase();
    let shown: Vec<(Option<String>, Vec<String>)> = unfiltered
        .into_iter()
        .filter_map(|(title, rows)| {
            let kept: Vec<String> = rows
                .into_iter()
                .filter(|row| row.to_lowercase().contains(&lower))
                .collect();
            (!kept.is_empty()).then_some((title, kept))
        })
        .collect();
    println!("{name}: shown {shown:?}");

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
    for _ in 0..6 {
        draw(&mut cx);
        cx.advance_clock(Duration::from_millis(250));
    }
    for ch in query.chars() {
        let key = ch.to_string();
        cx.update_window(any, |_, window, cx| {
            window.dispatch_keystroke(
                gpui::Keystroke {
                    modifiers: gpui::Modifiers::default(),
                    key: key.clone(),
                    key_char: Some(key),
                },
                cx,
            );
        })
        .expect("type");
        cx.run_until_parked();
    }
    // Only boxes from frames after the query.
    crate::app::repo_list::SHOTS_PICKER.with(|map| map.borrow_mut().clear());
    for _ in 0..8 {
        draw(&mut cx);
        cx.advance_clock(Duration::from_millis(250));
        std::thread::sleep(Duration::from_millis(40));
    }
    let boxes = crate::app::repo_list::SHOTS_PICKER.with(|map| map.borrow().clone());
    shoot(&mut cx, any, name);
    let _ = std::fs::remove_dir_all(home);

    let y = |b: &gpui::Bounds<gpui::Pixels>| (f32::from(b.top()), f32::from(b.size.height));
    let mut all: Vec<_> = boxes.iter().map(|(key, b)| (y(b), key.clone())).collect();
    all.sort_by(|a, b| a.0 .0.total_cmp(&b.0 .0));
    for ((top, height), key) in &all {
        println!("  {key} y={top:.1} h={height:.1}");
    }
    // The query reached the list: exactly the expected rows were drawn.
    let drawn_rows = all
        .iter()
        .filter(|(_, key)| key.starts_with("row:"))
        .count();
    let expected_rows: usize = shown.iter().map(|(_, rows)| rows.len()).sum();
    assert_eq!(drawn_rows, expected_rows, "{name}: rows drawn {all:?}");

    let mut overlaps = Vec::new();
    for (title, rows) in &shown {
        let (Some(title), Some(first)) = (title, rows.first()) else {
            continue;
        };
        let t = boxes
            .get(&format!("title:{title}"))
            .unwrap_or_else(|| panic!("{name}: {title:?} was drawn: {:?}", boxes.keys()));
        let r = boxes
            .get(&format!("row:{first}"))
            .unwrap_or_else(|| panic!("{name}: {first:?} was drawn: {:?}", boxes.keys()));
        let ((ty, th), (ry, rh)) = (y(t), y(r));
        if ty < ry + rh && ry < ty + th {
            overlaps.push(format!(
                "{name}: {title:?} y {ty:.1}..{:.1} over {first:?} y {ry:.1}..{:.1}",
                ty + th,
                ry + rh
            ));
        }
    }
    overlaps
}

/// The demo board with one pin, so the picker has every group: All, Pinned,
/// the remaining repositories, and the count over the actions.
fn config(theme: &str) -> String {
    demo_config(theme).replace(
        r#"pinned_repos = ["demo-labs/atlas", "demo-labs/mobile"]"#,
        r#"pinned_repos = ["demo-labs/mobile"]"#,
    )
}

#[test]
fn section_titles_do_not_overlap_their_first_row() {
    let mut overlaps = Vec::new();
    for theme in ["light", "dark"] {
        for (query, case) in [("", "all"), (HIDES_ALL, "filtered")] {
            overlaps.extend(measure(
                &config(theme),
                query,
                &format!("picker-headings-{case}-{theme}"),
            ));
        }
    }
    assert!(
        overlaps.is_empty(),
        "section titles drawn over their first row: {overlaps:#?}"
    );
}
