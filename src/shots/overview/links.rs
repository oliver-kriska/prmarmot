//! App deliveries use the very same callback as macOS, without registering
//! a scheme or opening anything on the host system.
use super::*;
use crate::app::links::{inbox, LINK_FOCUS};
use crate::open::SHOTS_OPENED;

const ATLAS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/demo/reader/atlas-128");
const APP: &str = "prmarmot://github.com/demo-labs/atlas/pull/128";
const WEB: &str = "https://github.com/demo-labs/atlas/pull/128/files";

#[test]
fn linked_paragraphs_read_once() {
    // GPUI samples this process-wide flag once, before the first window.
    if std::env::var("GPUI_A11Y_ACTIVE").as_deref() != Ok("1") {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env("GPUI_A11Y_ACTIVE", "1")
            .args(["--exact", std::thread::current().name().unwrap()])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut board = open(Setup::default());
    let file = board.home.join("body.md");
    let body = format!(
        "Before [the cache change]({WEB}) after testing.\n\n\
         Compare [atlas]({WEB}) with [maps]({WEB}#diff-abc) tomorrow."
    );
    std::fs::write(&file, body).unwrap();
    std::env::set_var("PRMARMOT_DEMO_BODY_FILE", file);
    board.select(284);
    board.open_details();
    board.wait_for(284);
    for overview in [false, true] {
        if overview {
            board
                .cx
                .update_window(board.any, |_, window, cx| {
                    board
                        .root
                        .update(cx, |root, cx| root.shots_open_overview(window, cx));
                })
                .unwrap();
            board.rest(Duration::from_millis(300));
        }
        let tree = board
            .cx
            .update_window(board.any, |_, window, _| {
                window.debug_a11y_tree_json().unwrap()
            })
            .unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes = tree["nodes"].as_object().unwrap();
        let spoken = nodes
            .values()
            .map(|node| node["aria"].to_string())
            .collect::<String>();
        for (role, sentence, action) in [
            (
                "Link",
                "Before the cache change after testing.",
                "Open in PR Marmot",
            ),
            ("Button", "Compare atlas with maps tomorrow.", "Choose link"),
        ]
        .into_iter()
        .take(if overview { 2 } else { 1 })
        {
            assert_eq!(spoken.matches(sentence).count(), 1, "{sentence}");
            let control = nodes
                .values()
                .find(|node| {
                    node["aria"]["role"] == role
                        && node["aria"]["description"]
                            .as_str()
                            .is_some_and(|s| s.starts_with(action))
                })
                .expect("actionable paragraph");
            // An explicit label would override the child's words in AccessKit.
            assert!(control["aria"]["label"].is_null());
            let child = control["children"][0].as_str().unwrap();
            assert_eq!(nodes[child]["aria"]["value"], sentence);
            assert!(control["aria"]["on_action"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a == "Click"));
        }
    }
    board.finish();
}

impl Board {
    fn linked_reader(&mut self) -> Option<Entity<crate::reader::ReaderView>> {
        self.cx.update(|cx| self.root.read(cx).shots_reader())
    }

    fn linked_reads(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("/pulls/") && !line.ends_with("/files"))
            .map(str::to_owned)
            .collect()
    }

    fn open_link_chord(&mut self, modifier: bool, drag: bool) {
        let bounds = self.probe("pr-link").expect("linked paragraph");
        let mut position = gpui::point(bounds.left() + px(14.), bounds.center().y);
        for down in [true, false] {
            self.cx
                .update_window(self.any, |_, window, cx| {
                    let modifiers = if modifier {
                        gpui::Modifiers::secondary_key(cx)
                    } else {
                        Default::default()
                    };
                    let input = if down {
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: gpui::MouseButton::Left,
                            position,
                            modifiers,
                            click_count: 1,
                            first_mouse: false,
                        })
                    } else {
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button: gpui::MouseButton::Left,
                            position,
                            modifiers,
                            click_count: 1,
                        })
                    };
                    window.dispatch_event(input, cx);
                })
                .unwrap();
            self.cx.run_until_parked();
            if drag {
                position.x += px(20.);
            }
        }
    }
}

#[test]
fn cold_and_running_deliveries_coalesce_and_keep_the_board() {
    let (send, rx) = inbox();
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    send(vec![APP.replace("128", "42"), APP.into()]);
    let mut board = open_with_links(Setup::default(), Some(rx));
    board.rest(Duration::from_millis(350));
    let reader = board.linked_reader().expect("launch delivery");
    assert_eq!(board.linked_reads(), ["repos/demo-labs/atlas/pulls/128"]);
    board.shoot("pr-link-launch");
    board.press("escape");
    assert!(board.linked_reader().is_none());
    board.select(284);
    for n in 1..=100 {
        send(vec![APP.replace("128", &n.to_string())]);
    }
    send(vec![APP.into()]);
    board.cx.run_until_parked();
    board.advance(Duration::from_millis(300));
    assert!(board.linked_reader().is_none(), "rate limited");
    board.advance(Duration::from_secs(5));
    let next = board.linked_reader().expect("running delivery");
    assert_ne!(reader, next);
    assert_eq!(board.linked_reads(), ["repos/demo-labs/atlas/pulls/128"; 2]);
    board.shoot("pr-link-running");
    board.press("escape");
    assert!(board.linked_reader().is_none());
    assert_eq!(
        board.cx.update(|cx| {
            let table = board.table.read(cx);
            table
                .delegate()
                .row(table.selected_row().unwrap())
                .unwrap()
                .number
        }),
        284
    );
    board.finish();
}

#[test]
fn a_dialog_keeps_focus_and_offers_only_the_latest_delivery() {
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    let shortcuts = |board: &mut Board| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx);
            })
            .unwrap();
        board.cx.run_until_parked();
        assert!(board.has_sheet());
    };
    shortcuts(&mut board);
    let focus = board
        .cx
        .update_window(board.any, |_, window, cx| window.focused(cx).unwrap())
        .unwrap();
    for url in [APP.replace("128", "42"), APP.into()] {
        send(vec![url]);
        board.cx.run_until_parked();
    }
    assert!(board
        .cx
        .update_window(board.any, |_, window, _| focus.is_focused(window))
        .unwrap());
    board.press("escape");
    board.advance(Duration::from_secs(6));
    assert!(!board.has_sheet() && board.linked_reads().is_empty());
    board.shoot("pr-link-offer");
    let dismiss = board.probe("pending-link-dismiss").unwrap();
    board.click(dismiss);
    assert!(board.probe("pending-link-open").is_none());
    shortcuts(&mut board);
    send(vec![APP.into()]);
    board.rest(Duration::from_millis(350));
    board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            state.connection += 1;
            cx.notify();
        })
    });
    board.press("escape");
    assert!(board.probe("pending-link-open").is_none());
    shortcuts(&mut board);
    for url in [APP.replace("128", "42"), APP.into()] {
        send(vec![url]);
        board.cx.run_until_parked();
    }
    board.press("escape");
    let open = board.probe("pending-link-open").unwrap();
    board.click(open);
    board.rest(Duration::from_millis(350));
    assert_eq!(board.linked_reads(), ["repos/demo-labs/atlas/pulls/128"]);
    assert!(board.linked_reader().is_some());
    board.finish();
}

#[test]
fn refusal_and_sign_out_do_not_follow_or_forward() {
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    SHOTS_OPENED.with_borrow_mut(Vec::clear);
    send(vec![APP.replace("github.com", "www.github.com")]);
    board.rest(Duration::from_millis(350));
    assert!(board.has_sheet());
    board.shoot("pr-link-other-host");
    board.press("escape");
    board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            state.setup = crate::state::SetupStatus::MissingGh;
            cx.notify();
        })
    });
    send(vec![APP.into()]);
    board.cx.run_until_parked();
    board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            state.setup = crate::state::SetupStatus::Ready;
            cx.notify();
        })
    });
    board.advance(Duration::from_secs(10));
    assert!(board.linked_reads().is_empty());
    assert!(board.linked_reader().is_none() && !board.has_sheet());
    assert!(SHOTS_OPENED.with_borrow(Vec::is_empty));
    board.finish();
}

#[test]
fn details_distinguishes_click_drag_and_browser_and_keeps_an_unreadable_pr_in_place() {
    let mut board = open(Setup::default());
    let file = board.home.join("body.md");
    std::fs::write(
        &file,
        format!("[Review the offline cache]({WEB}) before testing this change."),
    )
    .unwrap();
    std::env::set_var("PRMARMOT_DEMO_BODY_FILE", file);
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    board.select(284);
    board.open_details();
    board.wait_for(284);
    board.shoot("pr-link-details");
    SHOTS_OPENED.with_borrow_mut(Vec::clear);
    board.open_link_chord(false, true);
    assert!(SHOTS_OPENED.with_borrow(Vec::is_empty));
    board.open_link_chord(true, false);
    assert_eq!(SHOTS_OPENED.with_borrow_mut(std::mem::take), [WEB]);
    assert!(board.linked_reads().is_empty());
    std::env::set_var("PRMARMOT_DEMO_READER_MISSING", "1");
    board.open_link_chord(false, false);
    std::env::remove_var("PRMARMOT_DEMO_READER_MISSING");
    assert!(board.has_sheet() && board.linked_reader().is_none());
    let sheet =
        crate::app::SHOTS_OPEN_PR.with_borrow(|slot| slot.as_ref().unwrap().1.upgrade().unwrap());
    assert!(board.cx.update(|cx| sheet
        .read(cx)
        .shots_state(cx)
        .2
        .contains(&"Open in browser")));
    board.shoot("pr-link-not-found");
    board.press("escape");
    board.open_link_chord(false, false);
    assert!(board.linked_reader().is_some());
    board.press("escape");
    assert!(board.probe("pr-link").is_some());
    board.finish();
}

#[test]
fn overview_offers_both_destinations_before_opening_a_mixed_paragraph() {
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    let file = board.home.join("body.md");
    std::fs::write(
        &file,
        format!("[Read the cache change]({WEB}) or [see the discussion]({WEB}#diff-abc)."),
    )
    .unwrap();
    std::env::set_var("PRMARMOT_DEMO_BODY_FILE", file);
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    board.select(284);
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            board
                .root
                .update(cx, |root, cx| root.shots_open_overview(window, cx));
        })
        .unwrap();
    board.rest(Duration::from_millis(300));
    let focus = LINK_FOCUS.with_borrow(|slot| slot.clone().expect("keyboard link"));
    board
        .cx
        .update_window(board.any, |_, window, cx| focus.focus(window, cx))
        .unwrap();
    board.cx.run_until_parked();
    SHOTS_OPENED.with_borrow_mut(Vec::clear);
    board.press("enter");
    assert!(board.has_sheet());
    assert!(board.linked_reads().is_empty());
    assert!(SHOTS_OPENED.with_borrow(Vec::is_empty));
    board.shoot("pr-link-choose");
    send(vec![APP.replace("128", "42")]);
    board.cx.run_until_parked();
    board.press("enter");
    board.advance(Duration::from_secs(6));
    let chosen = board.linked_reader().unwrap();
    assert_eq!(board.cx.update(|cx| chosen.read(cx).target().number), 128);
    assert_eq!(board.linked_reads(), ["repos/demo-labs/atlas/pulls/128"]);
    assert!(board.probe("pending-link-open").is_some());
    board.press("escape");
    board.rest(Duration::from_millis(100));
    assert!(board
        .cx
        .update_window(board.any, |_, window, _| focus.is_focused(window))
        .unwrap());
    board.press("shift-f10");
    assert!(board.has_sheet());
    board.press("tab");
    board.press("enter");
    assert_eq!(SHOTS_OPENED.with_borrow_mut(std::mem::take), [WEB]);
    board.press("shift-f10");
    board.press("tab");
    board.press("tab");
    board.press("enter");
    assert_eq!(
        SHOTS_OPENED.with_borrow_mut(std::mem::take),
        [format!("{WEB}#diff-abc")]
    );
    board.finish();
}

#[test]
fn deliveries_save_the_place_and_keep_only_one_return_target() {
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    let (first, place) = {
        let reader = board.read_atlas();
        board.cx.update(|cx| {
            reader.update(cx, |view, cx| {
                view.shots_toggle_viewed("lib/atlas/board.ex", cx)
            });
        });
        (
            reader.downgrade(),
            board.cx.update(|cx| reader.read(cx).place(cx).unwrap()),
        )
    };
    let fixture = crate::shots::fixture_variant(
        ATLAS.as_ref(),
        "link-hop",
        |pull| {
            pull["number"] = 284.into();
            pull["node_id"] = "PR_demoAtlas284".into();
            pull["html_url"] = "https://github.com/demo-labs/atlas/pull/284".into();
        },
        None,
    );
    std::env::set_var("PRMARMOT_DEMO_READER", &fixture);
    send(vec![APP.replace("128", "284")]);
    board.rest(Duration::from_millis(350));
    let second = board.linked_reader().unwrap();
    board.cx.update(|cx| {
        assert_eq!(second.read(cx).target().number, 284);
        let saved = board.state.read(cx).kept_place(&place.pr_id).unwrap();
        assert_eq!(saved.anchor, place.anchor);
        assert_eq!(saved.viewed, place.viewed);
    });
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    for _ in 0..2 {
        send(vec![APP.into()]);
        board.cx.run_until_parked();
        board.advance(Duration::from_secs(6));
    }
    assert!(first.upgrade().is_none(), "no stack of suspended readers");
    let third = board.linked_reader().unwrap();
    assert_eq!(board.cx.update(|cx| third.read(cx).target().number), 128);
    board.press("escape");
    assert_eq!(board.linked_reader(), Some(second), "self-link kept Back");
    board.press("escape");
    assert!(board.linked_reader().is_none());
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn only_the_front_reader_can_request_an_off_board_check() {
    use crate::state::freshness::ReaderRefresh;
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    let first = board.read_atlas();
    board.cx.update(|cx| {
        first.update(cx, |view, cx| {
            view.shots_toggle_viewed("lib/atlas/board.ex", cx)
        })
    });
    let fixture = crate::shots::fixture_variant(
        ATLAS.as_ref(),
        "off-board",
        |pull| {
            pull["number"] = 42.into();
            pull["node_id"] = "PR_demoAtlas42".into();
            pull["html_url"] = "https://github.com/demo-labs/atlas/pull/42".into();
        },
        None,
    );
    std::env::set_var("PRMARMOT_DEMO_READER", &fixture);
    send(vec![APP.replace("128", "42")]);
    board.rest(Duration::from_millis(350));
    let asks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let capture = asks.clone();
    let _subscription = board.cx.update(|cx| {
        cx.subscribe(&board.state, move |_, event: &ReaderRefresh, _| {
            if event.revision.is_none() {
                capture.borrow_mut().push(event.id.clone());
            }
        })
    });
    board.refresh_board();
    assert_eq!(*asks.borrow(), ["PR_demoAtlas42"]);
    board.press("escape");
    assert_eq!(board.linked_reader(), Some(first));
    board.refresh_board();
    assert_eq!(*asks.borrow(), ["PR_demoAtlas42", "PR_demoAtlas128"]);
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn back_offers_changes_seen_by_the_board_during_a_hop() {
    let (send, rx) = inbox();
    let mut board = open_with_links(Setup::default(), Some(rx));
    board.select(284);
    let fixture = peek::read_selected_atlas(&mut board);
    let first = board.linked_reader().unwrap();
    assert!(board.probe("reader-latest").is_none());
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    send(vec![APP.into()]);
    board.rest(Duration::from_millis(350));
    assert_ne!(board.linked_reader(), Some(first.clone()));
    // The demo board has a different head for #284 than its reader fixture.
    board.refresh_board();
    assert!(board.probe("reader-latest").is_none());
    let reads = board.linked_reads();
    board.press("escape");
    assert_eq!(board.linked_reader(), Some(first));
    assert!(board.probe("reader-latest").is_some());
    assert_eq!(board.linked_reads(), reads, "Back did not reload the diff");
    board.shoot("pr-link-latest");
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn back_restores_the_live_reader_and_the_scrolled_description() {
    let mut board = open(Setup::default());
    board.select(284);
    let fixture = peek::read_selected_atlas(&mut board);
    let reader = board.linked_reader().unwrap();
    board.hold_descriptions();
    board.press("i");
    let body = format!(
        "{}[Review the cache implementation]({WEB})",
        "Offline maps.\n\n".repeat(32)
    );
    board.answer_held(Ok(description::Description::new(body, false, None)));
    board.press("end");
    let offset = || {
        crate::app::chrome::SHOTS_SHEET_SCROLL
            .with_borrow(|scroll| scroll.as_ref().unwrap().offset())
    };
    let before = offset();
    assert!(before.y < px(0.));
    let link = board.probe("pr-link").unwrap();
    let focus = LINK_FOCUS.with_borrow(|slot| slot.clone().unwrap());
    board
        .cx
        .update_window(board.any, |_, window, cx| focus.focus(window, cx))
        .unwrap();
    board.cx.run_until_parked();
    std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
    board.press("enter");
    let next = board.linked_reader().unwrap();
    assert_ne!(next, reader);
    assert!(!board.has_sheet());
    assert_eq!(
        board
            .cx
            .update(|cx| next.read(cx).link_back.clone())
            .as_deref(),
        Some("demo-labs/atlas#284")
    );
    board.shoot("pr-link-reader");
    board.press("escape");
    board.rest(Duration::from_millis(150));
    assert_eq!(board.linked_reader(), Some(reader.clone()));
    assert!(board.has_sheet());
    board.shoot("pr-link-back");
    assert_eq!(offset(), before);
    assert!(board
        .cx
        .update_window(board.any, |_, window, _| focus.is_focused(window))
        .unwrap());
    board.press("enter");
    let next = board.linked_reader().unwrap();
    board.cx.update(|cx| {
        next.update(cx, |view, cx| {
            view.shots_toggle_viewed("lib/atlas/board.ex", cx)
        })
    });
    board.cx.run_until_parked();
    board.click(crate::reader::ReaderView::shots_done_at().unwrap());
    board.rest(Duration::from_millis(150));
    assert_eq!(board.linked_reader(), Some(reader.clone()));
    assert!(board.has_sheet());
    // The notice takes space above the viewport. The focused last line
    // must stay in the same place on screen, including after Undo.
    assert_eq!(board.probe("pr-link").unwrap(), link);
    assert!(board
        .cx
        .update_window(board.any, |_, window, _| focus.is_focused(window))
        .unwrap());
    board.shoot("pr-link-done");
    board.cx.update(|cx| {
        assert_eq!(
            board.root.read(cx).shots_done_notice().as_deref(),
            Some("Removed demo-labs/atlas#128 from Continue and Recent reads.")
        );
        assert!(board.state.read(cx).place("PR_demoAtlas128").is_none());
    });
    let undo = board.probe("board-done-undo").unwrap();
    board.click(undo);
    assert!(board
        .cx
        .update(|cx| board.state.read(cx).place("PR_demoAtlas128").is_some()));
    assert_eq!(board.linked_reader(), Some(reader));
    assert_eq!(board.probe("pr-link").unwrap(), link);
    assert_eq!(offset(), before);
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}
