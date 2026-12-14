//! The repository picker on a GitLab board, which says "project" (design
//! ruling, hub 1690), from hand-written demo data: the demo `glab`
//! (scripts/demo/glab) answers the board and project discovery for the
//! fictional demo-labs/platform/atlas; nothing reaches a network. The menu
//! open after discovery, light and dark at 1200×800, into the usual shots
//! directory:
//!
//!     cargo test -p prmarmot --features shots shots::gitlab_picker -- --test-threads=1

use std::time::Duration;

use super::*;
use crate::app::repo_list::PickerWords;

const W: f32 = 1200.;
const H: f32 = 800.;

fn config(theme: &str) -> String {
    format!(
        r#"repo = "demo-labs/platform/atlas"
scope = "repo"
refresh_secs = 300
theme = "{theme}"
colors = "classic"
skin = "classic"
view = "authored"
automatic_update_checks = false

[auth]
provider = "gitlab"
store = "file"
"#
    )
}

fn picker(theme: &str) {
    let home = isolate(&config(theme));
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
    assert_eq!(
        cx.update(|cx| state.read(cx).rows.len()),
        3,
        "the demo board"
    );
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    // Discovery runs after the first board: five projects, the current one
    // among them, the actions under their count.
    let root_read = root.clone();
    settle(&mut cx, Duration::from_secs(20), |cx| {
        let app = root_read.read(cx);
        !app.shots_discovery().0
            && app
                .shots_repo_outline(cx)
                .last()
                .and_then(|(title, _)| title.as_deref())
                .is_some_and(|title| title.starts_with(|c: char| c.is_ascii_digit()))
    });
    let outline = cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    println!("shots: gitlab picker {outline:?}");
    let words = PickerWords::PROJECT;
    assert_eq!(
        outline[0],
        (
            Some(crate::app::repo_list::BOARD_SCOPE.to_owned()),
            vec![words.all.to_owned()]
        )
    );
    assert!(outline
        .iter()
        .any(|(_, rows)| rows.iter().any(|row| row == "demo-labs/design/tokens")));
    assert_eq!(
        outline.last(),
        Some(&(
            Some("5 projects".to_owned()),
            vec![words.refresh.to_owned(), words.pin_current.to_owned()]
        ))
    );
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
    // Open the menu as a person would: a click on the picker.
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
    shoot(&mut cx, any, &format!("gitlab-picker-{theme}"));

    // A failed discovery leads with the project word and offers Retry
    // projects.
    cx.update_window(any, |_, _, cx| {
        root.update(cx, |app, cx| {
            app.shots_discovery_failed("HTTP 502: the server took too long", cx)
        });
    })
    .expect("fail discovery");
    draw(&mut cx);
    let (_, error) = cx.update(|cx| root.read(cx).shots_discovery());
    assert!(error.is_some());
    let status = cx.update(|cx| root.read(cx).shots_repo_status());
    assert!(status.starts_with(words.failed), "{status}");
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn gitlab_picker() {
    for theme in ["light", "dark"] {
        picker(theme);
    }
}

/// The same menu on the GitHub demo board, for comparison: it keeps
/// "repository".
#[test]
fn github_picker_keeps_repositories() {
    for theme in ["light", "dark"] {
        let mut board = super::polish::open_with("authored", theme, W, false, false);
        let root = board.root.clone();
        let root_read = root.clone();
        settle(&mut board.cx, Duration::from_secs(20), |cx| {
            let app = root_read.read(cx);
            !app.shots_discovery().0
                && app
                    .shots_repo_outline(cx)
                    .last()
                    .and_then(|(title, _)| title.as_deref())
                    .is_some_and(|title| title.starts_with(|c: char| c.is_ascii_digit()))
        });
        let outline = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
        println!("shots: github picker {outline:?}");
        let words = PickerWords::REPOSITORY;
        assert_eq!(
            outline[0],
            (
                Some(crate::app::repo_list::BOARD_SCOPE.to_owned()),
                vec![words.all.to_owned()]
            )
        );
        let (title, actions) = outline.last().expect("actions");
        assert!(
            title
                .as_deref()
                .is_some_and(|t| t.ends_with(" repositories")),
            "{title:?}"
        );
        assert_eq!(actions[0], words.refresh);
        board.draw();
        let at = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get("repo-picker").copied())
            .expect("the picker was drawn")
            .center();
        click(&mut board.cx, board.any, at);
        for _ in 0..12 {
            board.draw();
            board.cx.advance_clock(Duration::from_millis(250));
            std::thread::sleep(Duration::from_millis(40));
        }
        shoot(&mut board.cx, board.any, &format!("github-picker-{theme}"));
        board.finish();
    }
}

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

/// The picker's group headings on a GitLab board, measured as
/// `picker_headings` measures them: no heading over the first row under
/// it, unfiltered and with the All row filtered out.
#[test]
fn gitlab_picker_headings_do_not_overlap() {
    let mut overlaps = Vec::new();
    for theme in ["light", "dark"] {
        let config =
            config(theme).replace("[auth]", "pinned_repos = [\"demo-labs/docs\"]\n\n[auth]");
        for (query, case) in [("", "all"), (super::picker_headings::HIDES_ALL, "filtered")] {
            overlaps.extend(super::picker_headings::measure(
                &config,
                query,
                &format!("gitlab-picker-headings-{case}-{theme}"),
            ));
        }
    }
    assert!(
        overlaps.is_empty(),
        "headings drawn over their first row: {overlaps:#?}"
    );
}
