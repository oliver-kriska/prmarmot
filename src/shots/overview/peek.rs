//! A description over the diff, including a PR opened outside the board.

use super::*;
use gpui_component::{diff::DiffSide, WindowExt};

const ATLAS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/demo/reader/atlas-128");

impl Board {
    /// Leave #284 selected and open a different PR by its full reference.
    pub(super) fn read_atlas(&mut self) -> Entity<crate::reader::ReaderView> {
        self.select(284);
        let reader = self.open_atlas();
        assert!(self.requests().is_empty(), "no description prefetch");
        reader
    }

    pub(super) fn open_atlas(&mut self) -> Entity<crate::reader::ReaderView> {
        std::env::set_var("PRMARMOT_DEMO_READER", ATLAS);
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::OpenPr), cx);
            })
            .expect("Open PR");
        self.cx.run_until_parked();
        let sheet = crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().as_ref()?.1.upgrade())
            .expect("Open PR sheet");
        self.cx
            .update_window(self.any, |_, window, cx| {
                sheet.update(cx, |sheet, cx| {
                    sheet.shots_type("demo-labs/atlas#128", window, cx);
                    sheet.open(window, cx);
                });
            })
            .expect("read");
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            self.root
                .read(cx)
                .shots_reader()
                .is_some_and(|reader| reader.read(cx).shots_settled())
        });
        assert!(!self.has_sheet());
        self.cx
            .update(|cx| self.root.read(cx).shots_reader().expect("reader"))
    }

    pub(super) fn has_sheet(&mut self) -> bool {
        self.cx
            .update_window(self.any, |_, window, cx| window.has_active_dialog(cx))
            .expect("dialog")
    }

    fn click_control(&mut self, key: &'static str) {
        let bounds = self.probe(key).unwrap_or_else(|| panic!("{key} is drawn"));
        self.click(bounds);
    }
}

const SUMMARY: &str = "A pull request used to appear in two groups when a reviewer asked for changes. Now each row appears once, under **whose turn it is**.\n\n\
    ## How to check\n\n\
    - Open the board with a review pending.\n\
    - Confirm the pull request appears under **Awaiting review**.\n\
    - Mark it as a draft. It should move to **Drafts**.\n\n\
    The grouping rule lives in `src/turns.rs`.";

#[test]
fn copy_identity_from_the_reader_toolbar() {
    let mut board = open(Setup::default());
    let reader = board.read_atlas();
    board.shoot("reader-copy-toolbar");
    let title = board.probe("reader-title").unwrap();
    for (key, expected) in [
        (
            "reader-copy-reference",
            "https://github.com/demo-labs/atlas/pull/128",
        ),
        ("reader-copy-head", "board/turns"),
        ("reader-copy-base", "main"),
    ] {
        if key == "reader-copy-head" {
            board.press("tab");
            board.shoot("reader-copy-focus");
            board.press("enter");
        } else {
            board.click_control(key);
        }
        let copied = board
            .cx
            .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(expected));
        assert_eq!(board.probe("reader-title"), Some(title));
        assert_eq!(
            board.cx.update(|cx| board.root.read(cx).shots_reader()),
            Some(reader.clone())
        );
        board.shoot(key);
    }
    board.finish();
}

#[test]
fn reader_toolbar_keeps_the_title_before_optional_actions() {
    for glacier in [false, true] {
        let skin = if glacier { "glacier" } else { "classic" };
        for width in [1100, 1200] {
            let mut board = open(Setup {
                width: width as f32,
                glacier,
                ..Setup::default()
            });
            let reader = board.read_atlas();
            board.shoot(&format!("reader-title-{skin}-{width}"));
            let natural = board
                .cx
                .update_window(board.any, |_, window, cx| {
                    let title = &reader.read(cx).pull().unwrap().title;
                    let run = window.text_style().to_run(title.len());
                    window
                        .text_system()
                        .layout_line(title, window.rem_size(), &[run], None)
                        .width
                })
                .unwrap();
            let shown = board.probe("reader-title").unwrap().size.width;
            assert!(
                shown >= natural.min(px(220.)),
                "{skin} {width}: {shown:?} of {natural:?}"
            );
            if width == 1200 {
                board
                    .cx
                    .update(|cx| reader.update(cx, |r, cx| r.shots_long_identity(cx)));
                board.shoot(&format!("reader-long-{skin}-{width}"));
            }
            board.finish();
        }
    }
}

#[test]
fn a_freshness_answer_never_replaces_the_open_comparison() {
    use crate::state::freshness::{ReaderRefresh, Snapshot};
    for width in [1440, 900, 740, 470] {
        let mut board = open(Setup {
            width: width as f32,
            ..Setup::default()
        });
        let before_open = std::time::Instant::now();
        let reader = board.read_atlas();
        board
            .cx
            .update(|cx| reader.update(cx, |r, cx| r.shots_long_identity(cx)));
        board.shoot(&format!("reader-long-{width}"));
        let before = board.cx.update(|cx| reader.read(cx).shots_headers());
        let send = |board: &mut Board, started| {
            let id = "PR_demoAtlas128";
            let answer = serde_json::json!({"data":{"node":{
                "id":id, "state":if width == 740 {"CLOSED"} else {"MERGED"},
                "headRefOid":"new", "baseRefName":"main", "baseRefOid":"base"
            }}});
            board.cx.update(|cx| {
                board.state.update(cx, |_, cx| {
                    cx.emit(ReaderRefresh {
                        id: id.into(),
                        started,
                        revision: Snapshot::parse(id, &answer),
                    })
                })
            });
            board.cx.run_until_parked();
        };
        send(&mut board, before_open);
        assert!(board.probe("reader-latest").is_none());
        let started = std::time::Instant::now();
        send(&mut board, started);
        board.shoot(&format!("reader-changed-{width}"));
        let latest = board.probe("reader-latest").expect("visible reload action");
        assert!(latest.left() >= px(0.) && latest.right() <= px(width as f32));
        assert_eq!(
            before,
            board.cx.update(|cx| reader.read(cx).shots_headers())
        );
        if width == 900 {
            board
                .cx
                .update(|cx| reader.update(cx, |r, cx| r.mark_folder("src", true, cx)));
            send(&mut board, std::time::Instant::now());
            assert!(board.probe("reader-footer-undo").is_some());
            board.shoot("reader-changed-undo");
            std::env::set_var("PRMARMOT_DEMO_READER_MISSING", "1");
            board.click_control("reader-latest");
            settle(&mut board.cx, Duration::from_secs(20), |cx| {
                reader
                    .read(cx)
                    .shots_notice()
                    .is_some_and(|(s, undo)| !undo && s != prmarmot_core::reader::copy::LOADING)
            });
            std::env::remove_var("PRMARMOT_DEMO_READER_MISSING");
            assert!(board.probe("reader-latest").is_some());
            board.shoot("reader-changed-failed");
            board.click_control("reader-latest");
            settle(&mut board.cx, Duration::from_secs(20), |cx| {
                reader.read(cx).shots_pull_state().is_none()
            });
            send(&mut board, started);
            assert!(board.probe("reader-latest").is_none());
        }
        board.finish();
    }
}

#[test]
fn the_description_keeps_the_live_diff_and_its_place() {
    let mut board = open(Setup::default());
    let reader = board.read_atlas();
    board.shoot("reader-description-toolbar");
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx);
        })
        .expect("shortcuts");
    board.cx.run_until_parked();
    board.shoot("reader-description-help");
    crate::app::SHOTS_SHEET.with(|sheet| {
        let rows = sheet.borrow();
        for (label, key) in [("Toggle description", "i"), ("Find in overview", "⌘F")] {
            assert!(
                rows.iter().any(|(section, what, keys)| {
                    *section == Some("Reader") && what == label && keys == key
                }),
                "{label}: {rows:?}"
            );
        }
    });
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            for key in ["e", "s", "c", "a", "p", "e"] {
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            }
        })
        .unwrap();
    board.cx.run_until_parked();
    crate::app::SHOTS_SHEET.with(|sheet| {
        let rows = sheet.borrow();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, Some("Reader"));
        assert_eq!(rows[1].0, Some("Board"));
    });
    board.press("escape");
    assert!(board.has_sheet(), "clear the filter first");
    board.press("escape");
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            assert_eq!(reader.read(cx).shots_focus(window, cx), "code");
        })
        .unwrap();
    board.press("/");
    board.press("i");
    assert!(!board.has_sheet(), "typing in Find file by path");
    board.press("escape");
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            reader.update(cx, |view, cx| {
                view.shots_toggle_viewed("lib/atlas/board.ex", cx);
                view.shots_fold_file("src/lib.rs", true, cx);
                view.shots_find("checks_running", window, cx);
            });
        })
        .expect("find");
    board.cx.run_until_parked();
    board.press("i");
    assert!(!board.has_sheet(), "typing in Find");
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            reader.update(cx, |view, cx| {
                view.code_focus(cx).focus(window, cx);
                view.shots_select("src/turns.rs", DiffSide::Modified, 18, 20, cx);
            });
        })
        .expect("select lines");
    board.cx.run_until_parked();
    let place = |board: &mut Board| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                let view = reader.read(cx);
                assert_eq!(view.shots_focus(window, cx), "code");
                let diff = view.diff_state().unwrap().upgrade().expect("live diff");
                (
                    view.shots_top_line(cx).expect("visible code"),
                    view.place(cx).expect("reading place").anchor,
                    diff.read(cx).selected_lines().expect("selected lines"),
                    view.shots_find_state(cx).expect("Find open"),
                    view.shots_folded(cx),
                    view.shots_viewed(),
                )
            })
            .expect("reader state")
    };
    let before = place(&mut board);
    assert!(before.4.iter().any(|path| path == "src/lib.rs"));
    assert!(before.5.iter().any(|path| path == "lib/atlas/board.ex"));
    board.hold_descriptions();
    board.press("i");
    assert!(board.has_sheet() && board.holding());
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            assert_ne!(reader.read(cx).shots_focus(window, cx), "code");
        })
        .expect("the sheet took focus");
    board.shoot("reader-description-loading");
    board.press("i");
    assert!(!board.has_sheet());
    assert_eq!(place(&mut board), before);
    board.answer_held(Ok(description::Description::new(
        SUMMARY.into(),
        false,
        None,
    )));
    assert!(!board.has_sheet(), "a late answer stays closed");
    board.click_control("reader-description");
    assert!(board
        .drawn_overview()
        .expect("description")
        .contains("whose turn"));
    board.advance(Duration::from_secs(10));
    assert!(board.has_sheet(), "no timer");
    board.shoot("reader-description-light");
    board.click_control("description-done");
    assert_eq!(place(&mut board), before);
    board.press("i");
    board.press("escape");
    assert_eq!(place(&mut board), before);
    assert!(board.requests().is_empty(), "one held request, no re-reads");
    assert!(board.conversation_requests().is_empty());
    board.finish();
}

#[test]
fn more_opens_a_long_description_in_a_small_window() {
    let mut board = open(Setup {
        theme: "dark",
        width: 900.,
        height: 560.,
        ..Setup::default()
    });
    let reader = board.read_atlas();
    assert!(board.probe("reader-description").is_none());
    let (diff, lines) = board.cx.update(|cx| {
        reader.update(cx, |view, cx| {
            view.shots_select("src/turns.rs", DiffSide::Modified, 18, 20, cx);
            let diff = view.diff_state().unwrap().upgrade().expect("live diff");
            let lines = diff.read(cx).selected_lines().expect("selected lines");
            (diff, lines)
        })
    });
    board.hold_descriptions();
    board.click_control("reader-more");
    // From the end: Shortcuts, Reading settings, Done reading, Open PR,
    // Open in browser, Reload changes, Description. No recent reads yet.
    for _ in 0..7 {
        board.press("up");
    }
    board.shoot("reader-description-more");
    board.click_control("more-description");
    assert!(board.has_sheet() && board.holding());
    let body = format!(
        "{SUMMARY}\n\n## Cases to review\n\n{}",
        (1..=20)
            .map(|n| format!("- [ ] Check the grouping for repository {n}.\n"))
            .collect::<String>()
    );
    board.answer_held(Ok(description::Description::new(body, false, None)));
    let first = board
        .probe("overview-description-first")
        .expect("first paragraph");
    board.shoot("reader-description-dark");
    board.press("end");
    assert!(board
        .probe("overview-description-first")
        .is_none_or(|b| b.top() < first.top()));
    board.shoot("reader-description-end");
    board.click(gpui::Bounds::new(
        gpui::point(px(28.), px(200.)),
        size(px(4.), px(4.)),
    ));
    assert!(!board.has_sheet());
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            assert_eq!(reader.read(cx).shots_focus(window, cx), "code");
            assert_eq!(diff.read(cx).selected_lines(), Some(lines));
        })
        .expect("back to the diff");
    board.finish();
}

#[test]
fn retry_reads_the_open_pr_not_the_selected_row() {
    let mut board = open(Setup::default());
    board.read_atlas();
    std::env::set_var("PRMARMOT_DEMO_DESCRIPTION", "fail");
    board.press("i");
    assert_eq!(board.requests(), ["description 128"]);
    board.shoot("reader-description-failed");
    std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION");
    board.advance(Duration::from_secs(2));
    board.click_control("retry-description");
    assert_eq!(board.drawn_overview().as_deref(), Some(description::EMPTY));
    board.shoot("reader-description-empty");
    board.press("i");
    assert!(!board.has_sheet());
    board.press("i");
    assert_eq!(board.drawn_overview().as_deref(), Some(description::EMPTY));
    assert_eq!(board.requests(), ["description 128", "description 128"]);
    assert!(board.conversation_requests().is_empty());
    board.finish();
}

pub(super) fn read_selected_atlas(board: &mut Board) -> PathBuf {
    let id = board.id_of(284);
    let fixture = crate::shots::fixture_variant(
        ATLAS.as_ref(),
        "description",
        |pull| {
            pull["number"] = 284.into();
            pull["node_id"] = id.into();
            pull["html_url"] = "https://github.com/demo-labs/atlas/pull/284".into();
            pull["title"] = "Keep offline trail maps available after restart".into();
        },
        None,
    );
    std::env::set_var("PRMARMOT_DEMO_READER", &fixture);
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            board.root.update(cx, |app, cx| app.open_reader(window, cx));
        })
        .expect("read changes");
    board.cx.run_until_parked();
    fixture
}

#[test]
fn description_already_read_in_details_needs_no_request() {
    let mut board = open(Setup {
        width: 1100.,
        ..Setup::default()
    });
    board.select(284);
    board.open_details();
    assert!(body(&board.wait_for(284)).contains("Downloaded maps"));
    let fixture = read_selected_atlas(&mut board);
    let more = board.probe("reader-more").expect("More");
    assert!(more.right() <= px(1100.));
    board.click_control("reader-description");
    assert!(board
        .drawn_overview()
        .expect("cached description")
        .contains("Downloaded maps"));
    assert_eq!(board.requests(), ["description 284"]);
    assert!(board.conversation_requests().is_empty());
    board.finish();
    std::fs::remove_dir_all(fixture).expect("remove fixture");
}
