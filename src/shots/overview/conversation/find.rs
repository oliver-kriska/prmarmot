//! Drive the same Find action as Edit → Find, then use the field's real
//! keystrokes. The painted count is independent of the spoken location.

use super::*;
use crate::reader::SHOTS_FIND;

fn example(body: &str, theme: &str, glacier: bool, wide: bool, long: bool) -> Board {
    let mut board = open(Setup {
        theme,
        glacier,
        width: if wide { 1440. } else { 900. },
        height: if wide { 900. } else { 560. },
        ..Setup::default()
    });
    let file = board.home.join("body.md");
    std::fs::write(&file, body).unwrap();
    std::env::set_var("PRMARMOT_DEMO_BODY_FILE", file);
    if wide {
        std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "nested");
    }
    board.cx.update(|cx| {
        cx.bind_keys(crate::app_key_bindings(true));
        if long {
            board.state.update(cx, |state, cx| {
                let row = state.rows.iter_mut().find(|row| row.number == 284).unwrap();
                row.repo = "atlas-mobile-engineering/trail-maps-and-navigation-offline-storage-compatibility-tests-for-android-and-ios".into();
                state.generation += 1;
                cx.notify();
            });
        }
    });
    board.open_overview_of(284);
    assert!(matches!(board.wait_for(284), Shown::Ready(_)));
    assert!(board
        .conversation_settled()
        .iter()
        .any(|l| l.contains("atlas-build")));
    board
}

impl Board {
    pub(in crate::shots::overview) fn edit_find(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::FocusSearch), cx);
            })
            .unwrap();
        self.cx.run_until_parked();
        self.drawn_overview();
    }

    pub(in crate::shots::overview) fn type_query(&mut self, query: &str) {
        for letter in query.chars() {
            self.cx
                .update_window(self.any, |_, window, cx| {
                    window.dispatch_keystroke(
                        gpui::Keystroke {
                            modifiers: Default::default(),
                            key: letter.to_string(),
                            key_char: Some(letter.to_string()),
                        },
                        cx,
                    );
                })
                .unwrap();
            self.cx.run_until_parked();
        }
    }

    fn overview_top(&mut self) -> f32 {
        self.cx
            .update(|cx| self.root.read(cx).shots_overview_viewport_top())
            .unwrap()
    }

    fn result(&mut self, query: &str, status: Option<&str>, spoken: &str) -> Option<f32> {
        self.drawn_overview();
        self.cx.run_until_parked();
        SHOTS_FIND.set(None);
        self.drawn_overview();
        assert_eq!(
            SHOTS_FIND.take(),
            Some((query.into(), status.map(str::to_owned))),
            "focused field"
        );
        let (words, y, _) = self
            .cx
            .update(|cx| self.root.read(cx).shots_overview_find(cx))
            .unwrap();
        assert_eq!(words, spoken);
        if let Some(y) = y {
            let top = self.overview_top();
            let bottom = self
                .cx
                .update_window(self.any, |_, w, _| f32::from(w.viewport_size().height))
                .unwrap();
            assert!(y >= top && y + 16. <= bottom, "{y} outside {top}..{bottom}");
        }
        y
    }
}

#[test]
fn narrow_toolbar_and_capped_count() {
    let mut board = example(&"trail ".repeat(1001), "light", false, false, true);
    board.shoot("overview-find-closed");
    board.press("cmd-f");
    assert_eq!(board.result("", None, ""), None);
    assert_eq!(board.overview_scroll(), 0.);
    let top = board.overview_top();
    board.shoot("overview-find-empty");
    board.type_query("t");
    board
        .result(
            "t",
            Some("Match 1 of 1000 · First 1000 matches shown"),
            "Match 1 of 1000, description",
        )
        .unwrap();
    assert_eq!(board.overview_top(), top, "first letter");
    board.type_query("rail");
    board.press("shift-enter");
    board
        .result(
            "trail",
            Some("Match 1000 of 1000 · First 1000 matches shown"),
            "Match 1000 of 1000, description",
        )
        .unwrap();
    assert_eq!(board.overview_top(), top, "longest count");
    board.shoot("overview-find-overflow");
    board.press("cmd-f");
    assert_eq!(
        board
            .cx
            .update(|cx| board.root.read(cx).shots_overview_find(cx))
            .unwrap()
            .2,
        0..5
    );
    board.type_query("z");
    let none = "No matches in loaded text.";
    assert_eq!(board.result("z", Some(none), none), None);
    assert_eq!(board.overview_top(), top, "no match");
    board.press("backspace");
    assert_eq!(board.result("", None, ""), None);
    assert_eq!(board.overview_top(), top, "cleared");
    assert_eq!(board.overview_scroll(), 0.);
    board.finish();
}

#[test]
fn active_link_between_prose_and_code() {
    let mut board = example("Check the cache against [cache rules](https://example.org/cache) before calling `cache.restore()`.", "dark", true, false, false);
    board.edit_find();
    board.type_query("cache");
    for (key, n) in [("shift-enter", 3), ("enter", 1), ("enter", 2)] {
        board.press(key);
        let count = format!("Match {n} of 3");
        board
            .result("cache", Some(&count), &format!("{count}, description"))
            .unwrap();
    }
    board.shoot("overview-find-link-dark");
    board.finish();
}

#[test]
fn outline_across_a_line_break() {
    let phrase = "when the network drops the last saved copy of the trail is still available to the reader even after a restart";
    let mut board = example(
        &format!("Try turning on airplane mode before relaunching the app. Check that {phrase}."),
        "light",
        false,
        false,
        false,
    );
    board.edit_find();
    board.type_query(phrase);
    board
        .result(phrase, Some("Match 1 of 1"), "Match 1 of 1, description")
        .unwrap();
    board.shoot("overview-find-wrapped");
    board.finish();
}

#[test]
fn typing_waits_but_stepping_speaks_immediately() {
    let heard = || crate::platform::ANNOUNCEMENTS.with(|words| words.take());
    let mut board = example("Cache a tile. Cache a map. Cache the index. Cache the route. Cache the zoom level. Cache a preview. Cache the date.", "light", false, false, false);
    board.edit_find();
    heard();
    board.type_query("cac");
    board.advance(Duration::from_millis(350));
    board.type_query("he");
    board.advance(Duration::from_millis(350));
    assert!(heard().is_empty());
    board.advance(Duration::from_millis(160));
    assert_eq!(heard(), ["Match 1 of 7, description"]);
    board.press("enter");
    assert_eq!(heard(), ["Match 2 of 7, description"]);
    board.shoot("overview-find-seven");
    board.press("backspace");
    board.press("shift-enter");
    assert_eq!(heard(), ["Match 7 of 7, description"]);
    board.advance(Duration::from_secs(1));
    assert!(heard().is_empty());
    board.type_query("x");
    board.press("escape");
    board.advance(Duration::from_secs(1));
    assert!(heard().is_empty());
    board.finish();
}

/// Time a real field edit through the corresponding painted frame. The
/// fixture bypasses pagination, not parsing, indexing or card rendering.
#[test]
#[ignore = "headless input latency; run by name with --ignored --nocapture --test-threads=1"]
fn overview_typing() {
    use prmarmot_core::reader::conversation::parse_answer;
    use serde_json::json;
    for repeats in [2, 245] {
        let mut board = open(Setup {
            width: 900.,
            height: 560.,
            ..Setup::default()
        });
        let body =
            "Čaj a záznam pre GitHub. The author explains what changed in this review and why. "
                .repeat(repeats);
        let comments: Vec<_> = (0..200).map(|i| json!({"__typename":"IssueComment","id":format!("card-{i}"),"author":{"login":"alex"},"body":body})).collect();
        let page = parse_answer(
            &json!({"data":{"repository":{"pullRequest":{"timelineItems":{"nodes":comments}}}}}),
        )
        .unwrap();
        board.hold_conversation();
        board.open_overview_of(284);
        board.cx.update(|cx| {
            board
                .root
                .update(cx, |app, cx| app.shots_answer_conversation(page, cx))
        });
        assert_eq!(
            board
                .conversation_settled()
                .iter()
                .filter(|l| l.starts_with("card: "))
                .count(),
            200
        );
        board.settle_pictures();
        board.edit_find();
        board.type_query("záznam");
        let mut times = [vec![], vec![]];
        for round in 0..=20 {
            for (i, key) in ["x", "backspace"].into_iter().enumerate() {
                let stroke = gpui::Keystroke {
                    modifiers: Default::default(),
                    key: key.into(),
                    key_char: (i == 0).then(|| key.into()),
                };
                SHOTS_FIND.set(None);
                let start = std::time::Instant::now();
                board
                    .cx
                    .update_window(board.any, |_, window, cx| {
                        window.dispatch_keystroke(stroke, cx);
                    })
                    .unwrap();
                let elapsed = start.elapsed();
                let (query, status) = SHOTS_FIND.take().expect("focused field painted");
                assert_eq!(query, if i == 0 { "záznamx" } else { "záznam" });
                assert_eq!(
                    status.as_deref(),
                    Some(if i == 0 {
                        "No matches in loaded text."
                    } else if repeats == 2 {
                        "Match 1 of 400"
                    } else {
                        "Match 1 of 1000 · First 1000 matches shown"
                    })
                );
                if round > 0 {
                    times[i].push(elapsed);
                }
                board.cx.run_until_parked();
            }
        }
        for (name, mut samples) in ["miss", "hit"].into_iter().zip(times) {
            samples.sort();
            println!(
                "200 comments, {} bytes, {name}: median {:?}, p95 {:?}",
                body.len() * 200,
                (samples[9] + samples[10]) / 2,
                samples[18]
            );
        }
        board.finish();
    }
}

#[test]
fn only_the_landed_disclosures_stay_open() {
    let body = format!(
        "The trail is saved on disk.\n\n{}",
        "Keep the local copy when the network drops.\n\n".repeat(18)
    );
    let mut board = example(&body, "light", false, true, false);
    let requests = (board.requests(), board.conversation_requests());
    board.tab_to("facts", 12).unwrap();
    board.press("cmd-f");
    board.type_query("trail");
    board
        .result("trail", Some("Match 1 of 2"), "Match 1 of 2, description")
        .unwrap();
    board.shoot("overview-find-description");
    board.press("enter");
    board
        .result(
            "trail",
            Some("Match 2 of 2"),
            "Match 2 of 2, comment by atlas-build",
        )
        .unwrap();
    board.press("enter");
    assert!(board
        .conversation()
        .iter()
        .any(|l| l.starts_with("folded: atlas-build")));
    board.press("shift-enter");
    board
        .result(
            "trail",
            Some("Match 2 of 2"),
            "Match 2 of 2, comment by atlas-build",
        )
        .unwrap();
    board.shoot("overview-find-nested");
    let down = board.overview_scroll();
    assert!(down > 0.);
    board.press("escape");
    assert_eq!(board.focused(), "facts");
    let cards = board.conversation();
    assert!(!cards.iter().any(|l| l.starts_with("folded: atlas-build")));
    assert!(cards.iter().any(|l| l.contains("hidden as outdated")));
    assert!((board.overview_scroll() - down).abs() < 60.);
    assert_eq!(requests, (board.requests(), board.conversation_requests()));
    board.shoot("overview-find-landed");
    board.finish();
}

#[test]
fn hidden_until_explicitly_opened() {
    if !run_with_accessibility() {
        return;
    }
    let mut board = example(
        "Restore downloaded maps at launch.",
        "dark",
        false,
        false,
        false,
    );
    board.edit_find();
    board.type_query("flaky");
    let none = "No matches in loaded text.";
    assert_eq!(board.result("flaky", Some(none), none), None);
    assert!(board.conversation().iter().all(|l| !l.contains("flaky")));
    let tree = board.accessibility_tree();
    assert!(!tree.to_string().contains("The first run above"));
    let nodes = tree["nodes"].as_object().unwrap();
    for (role, label) in [
        ("SearchInput", "Find in overview"),
        ("Button", "Previous match"),
        ("Button", "Next match"),
        ("Button", "Close Find"),
        ("Label", none),
    ] {
        assert!(
            nodes
                .values()
                .any(|node| node["aria"]["role"] == role && node["aria"]["label"] == label),
            "missing {role} {label}"
        );
    }
    board.shoot("overview-find-hidden");
    board.cx.update(|cx| {
        board
            .root
            .update(cx, |app, cx| app.shots_unfold("IC_284_4", true, cx))
    });
    board
        .result(
            "flaky",
            Some("Match 1 of 1"),
            "Match 1 of 1, comment by ivo-lane",
        )
        .unwrap();
    assert!(board
        .accessibility_tree()
        .to_string()
        .contains("Match 1 of 1, comment by ivo-lane"));
    board.shoot("overview-find-opened");
    board.finish();
}

#[test]
fn earlier_keeps_the_same_comment_and_line() {
    let mut board = example("Restore downloads at launch.", "light", false, false, false);
    board.edit_find();
    board.type_query("map");
    let y = board
        .result(
            "map",
            Some("Match 1 of 1"),
            "Match 1 of 1, comment by ivo-lane",
        )
        .unwrap();
    board.shoot("overview-find-earlier-before");
    let earlier = board.probe("conversation-earlier").unwrap();
    board.click(earlier);
    board.conversation_settled();
    board.edit_find();
    let new_y = board
        .result(
            "map",
            Some("Match 2 of 2"),
            "Match 2 of 2, comment by ivo-lane",
        )
        .unwrap();
    assert!((new_y - y).abs() < 1., "{y} → {new_y}");
    board.shoot("overview-find-earlier-after");
    assert_eq!(
        board.conversation_requests(),
        ["conversation 284 -", "conversation 284 c-284-1"]
    );
    board.finish();
}

#[test]
fn find_follows_the_front_page_and_esc_dismisses_the_dialog_first() {
    let mut board = example("Store a local backup.", "light", false, false, false);
    board.edit_find();
    board.type_query("backup");
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx);
        })
        .unwrap();
    board.cx.run_until_parked();
    assert!(board.has_sheet());
    board.press("escape");
    board.advance(Duration::from_millis(350));
    assert!(!board.has_sheet());
    board
        .result("backup", Some("Match 1 of 1"), "Match 1 of 1, description")
        .unwrap();

    std::env::set_var(
        "PRMARMOT_DEMO_READER",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128"),
    );
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| {
                app.shots_view_inline_thread("PRRC_turns_1", window, cx)
            })
        })
        .unwrap();
    let start = std::time::Instant::now();
    while board
        .cx
        .update(|cx| root.read(cx).shots_reader_landing(cx))
        .is_none()
    {
        assert!(start.elapsed() < Duration::from_secs(20));
        board.rest(Duration::from_millis(20));
    }
    SHOTS_FIND.set(None);
    board.edit_find();
    assert_eq!(SHOTS_FIND.take(), Some((String::new(), None)));
    assert!(board
        .cx
        .update(|cx| root.read(cx).shots_overview_find(cx))
        .is_none());
    board.press("escape");
    board.press("escape");
    board.press("cmd-f");
    assert_eq!(board.result("", None, ""), None);
    board.finish();
}

#[test]
fn refresh_hiding_a_bot_removes_the_match() {
    let mut board = example("Restore downloads at launch.", "light", false, false, false);
    board.edit_find();
    board.type_query("fixture");
    board
        .result(
            "fixture",
            Some("Match 1 of 1"),
            "Match 1 of 1, comment by atlas-build",
        )
        .unwrap();
    std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "bot-hidden");
    board.refresh_board();
    let start = std::time::Instant::now();
    while !board
        .conversation()
        .iter()
        .any(|l| l.contains("hidden as spam"))
    {
        assert!(start.elapsed() < Duration::from_secs(20));
        board.rest(Duration::from_millis(20));
    }
    let none = "No matches in loaded text.";
    assert_eq!(board.result("fixture", Some(none), none), None);
    board.finish();
}
