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
    fn edit_find(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::FocusSearch), cx);
            })
            .unwrap();
        self.cx.run_until_parked();
        self.drawn_overview();
    }

    fn type_query(&mut self, query: &str) {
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
            let top = self
                .cx
                .update(|cx| self.root.read(cx).shots_overview_viewport_top())
                .unwrap();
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
    board.shoot("overview-find-empty");
    board.type_query("trail");
    board.press("shift-enter");
    board
        .result(
            "trail",
            Some("Match 1000 of 1000 · First 1000 matches shown"),
            "Match 1000 of 1000, description",
        )
        .unwrap();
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
    board.press("backspace");
    assert_eq!(board.result("", None, ""), None);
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
