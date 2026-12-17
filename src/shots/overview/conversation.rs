//! The overview's conversation (Juice cards, 2026-12-11) on the demo board's
//! #284: its comments and review summaries as cards, a bot's post and a
//! hidden comment folded, Load earlier, the states before and instead of
//! cards, a refresh that joins and one that cannot, and no request where
//! the provider has no conversation. What was drawn is read from the
//! frame, the requests from the demo `gh`'s log.

use super::*;
use prmarmot_core::github::{GhError, GithubTransport, Headers, TextBody};

mod find;

/// A transport that answers nothing, under a provider without the
/// conversation.
struct Offline;

impl GithubTransport for Offline {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("offline".into()))
    }

    fn rest_text(
        &self,
        _: &str,
        _: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        Err(GhError::Network("offline".into()))
    }
}

const HEAD_CARDS: [&str; 6] = [
    "card: Dec 10, 09:12 · ivo-lane | Does the saved map still open in airplane mode?",
    "folded: atlas-build · bot · Offline fixture passed on iOS 18 and Android 15.",
    "folded: ivo-lane · hidden as outdated",
    "card: Dec 10, 09:26 · mira-vale · edited | Yes. I tested a cold launch with the network disabled.",
    "card: Dec 10, 09:40 · sol-reed · changes requested | Please cover an interrupted download too. | View inline thread",
    "footer: Open conversation on GitHub",
];

const EARLIER_CARDS: [&str; 2] = [
    "card: Dec 9, 16:02 · mira-vale | Opened for the restore bug in MAP-42. The trail cache is the only change.",
    "card: Dec 9, 17:30 · ivo-lane · commented | Reading it now; the cache change looks small.",
];

impl Board {
    /// Whether `key`'s top is at the top of the overview's scrolled area,
    /// or the page went as far down as it goes with `key` in view.
    fn scrolled_to(&mut self, key: &'static str) -> Result<(), String> {
        let root = self.root.clone();
        let (top, max) = self.cx.update(|cx| {
            let app = root.read(cx);
            (
                app.shots_overview_viewport_top().expect("open"),
                app.shots_overview_max_scroll().expect("open"),
            )
        });
        let at = f32::from(self.probe(key).ok_or("not drawn")?.top());
        let scroll = self.overview_scroll();
        if (at - top).abs() < 1. || ((scroll - max).abs() < 0.5 && scroll > 0. && at > top) {
            Ok(())
        } else {
            Err(format!(
                "{key} at {at}, area at {top}, scroll {scroll} of {max}"
            ))
        }
    }

    /// The conversation as drawn in a frame drawn now, one line a piece.
    fn conversation(&mut self) -> Vec<String> {
        crate::app::conversation::SHOTS_DRAWN_CONVERSATION.with(|drawn| drawn.borrow_mut().clear());
        self.drawn_overview();
        crate::app::conversation::SHOTS_DRAWN_CONVERSATION.with(|drawn| drawn.borrow().clone())
    }

    /// Draw until the conversation says something other than "Loading".
    fn conversation_settled(&mut self) -> Vec<String> {
        let start = std::time::Instant::now();
        loop {
            let lines = self.conversation();
            let busy = lines.is_empty()
                || lines.iter().any(|line| {
                    line == prmarmot_core::reader::copy::CONVERSATION_LOADING
                        || line.ends_with(" (disabled)")
                });
            if !busy || start.elapsed() > Duration::from_secs(20) {
                return lines;
            }
            self.rest(Duration::from_millis(20));
        }
    }

    /// The conversation requests the demo `gh` answered, in order.
    pub(super) fn conversation_requests(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("conversation "))
            .map(str::to_owned)
            .collect()
    }

    /// Open the overview of `number` from the board, as Read overview does.
    fn open_overview_of(&mut self, number: u64) {
        self.select(number);
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        self.cx.run_until_parked();
    }

    fn hold_conversation(&mut self) {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.update(cx, |app, _| app.shots_hold_conversation()));
    }

    fn conversation_held(&mut self) -> Option<Option<String>> {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.read(cx).shots_conversation_held())
            .map(|(_, before)| before)
    }

    fn release_conversation(&mut self) {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.update(cx, |app, cx| app.shots_release_conversation(cx)));
        self.cx.run_until_parked();
    }

    pub(super) fn probe(&mut self, key: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        self.drawn_overview();
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow().get(key).copied())
    }
}

fn with_earlier(lines: &[&str]) -> Vec<String> {
    std::iter::once(prmarmot_core::reader::copy::LOAD_EARLIER)
        .chain(lines.iter().copied())
        .map(str::to_owned)
        .collect()
}

/// The cards of #284 in every look the overview ships in, one request for
/// them, and Jump to conversation from the keyboard: the seven
/// overview-page-jump pictures.
#[test]
fn the_conversation_reads_as_cards() {
    let sizes = [(1120., 820., "1120"), (900., 820., "900")];
    for (width, height, label) in sizes {
        for glacier in [false, true] {
            for theme in ["light", "dark"] {
                if label == "900" && glacier && theme == "light" {
                    continue;
                }
                let skin = if glacier { "glacier" } else { "classic" };
                let mut board = open(Setup {
                    theme,
                    glacier,
                    width,
                    height,
                    ..Setup::default()
                });
                board.open_overview_of(284);
                assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
                assert_eq!(board.conversation_requests(), vec!["conversation 284 -"]);
                assert!(board.probe("overview-jump").is_some(), "Jump is drawn");
                board.shoot(&format!("overview-conversation-{label}-{skin}-{theme}"));
                let stops = board.tab_to("jump", 12);
                assert!(stops.is_ok(), "Jump is a tab stop: {stops:?}");
                board.press("space");
                board.rest(Duration::from_millis(100));
                assert!(board.overview_scroll() > 0., "the page moved");
                assert_eq!(board.scrolled_to("conversation-heading"), Ok(()));
                board.shoot(&format!("overview-page-jump-{label}-{skin}-{theme}"));
                board.finish();
            }
        }
    }
}

/// A folded line unfolds into its card on a click, and nothing else
/// changes; a folded entry asks for nothing.
#[test]
fn a_folded_entry_unfolds_on_a_click() {
    let mut board = open(Setup {
        width: 1120.,
        height: 820.,
        ..Setup::default()
    });
    board.open_overview_of(284);
    assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
    let root = board.root.clone();
    board
        .cx
        .update(|cx| root.update(cx, |app, cx| app.shots_unfold("IC_284_3", false, cx)));
    let mut expected = with_earlier(&HEAD_CARDS);
    expected[2] =
        "card: Dec 10, 09:15 · atlas-build | Offline fixture passed on iOS 18 and Android 15."
            .into();
    assert_eq!(board.conversation(), expected);
    assert_eq!(board.conversation_requests(), vec!["conversation 284 -"]);
    board.finish();
}

/// Load earlier: the button says it is reading (still where the keyboard
/// is), the earlier entries come in above the old first card, and the
/// heading stays where it was on screen; with nothing earlier left the
/// button goes.
#[test]
fn load_earlier_keeps_the_heading_where_it_was() {
    for theme in ["light", "dark"] {
        let mut board = open(Setup {
            theme,
            width: 1120.,
            height: 820.,
            ..Setup::default()
        });
        board.open_overview_of(284);
        assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
        // The description's pictures in first, so only Load earlier moves
        // anything.
        board.settle_pictures();
        let root = board.root.clone();
        board
            .cx
            .update(|cx| root.update(cx, |app, cx| app.shots_scroll_overview(260., cx)));
        let before = board.probe("conversation-heading").expect("heading drawn");
        let scroll = board.overview_scroll();
        board.shoot(&format!("overview-conversation-earlier-before-{theme}"));
        assert!(board.tab_to("load-earlier", 14).is_ok());
        board.hold_conversation();
        board.press("space");
        assert_eq!(board.conversation_held(), Some(Some("c-284-1".into())));
        let lines = board.conversation();
        assert_eq!(
            lines[0],
            format!(
                "{} (disabled)",
                prmarmot_core::reader::copy::LOADING_EARLIER
            )
        );
        assert_eq!(board.focused(), "load-earlier", "the keyboard stays");
        // Disabled while it reads: a second press does nothing.
        let presses = || crate::app::conversation::SHOTS_EARLIER_PRESSES.with(|n| n.get());
        let pressed = presses();
        board.press("space");
        assert_eq!(
            presses(),
            pressed,
            "Load earlier is disabled while it reads"
        );
        assert!(board.probe("conversation-earlier").is_some());
        board.shoot(&format!("overview-conversation-earlier-loading-{theme}"));
        board.release_conversation();
        let lines = board.conversation_settled();
        let expected: Vec<String> = EARLIER_CARDS
            .iter()
            .chain(HEAD_CARDS.iter())
            .map(|line| (*line).to_owned())
            .collect();
        assert_eq!(lines, expected);
        assert_eq!(
            board.conversation_requests(),
            vec!["conversation 284 -", "conversation 284 c-284-1"]
        );
        let after = board.probe("conversation-heading").expect("heading drawn");
        assert!(
            (f32::from(after.top()) - f32::from(before.top())).abs() < 0.5,
            "the heading stays: {:?} then {:?}",
            before.top(),
            after.top()
        );
        assert!((board.overview_scroll() - scroll).abs() < 0.5);
        // The button went with the last page: the keyboard is on the first
        // entry that came in, which is drawn.
        assert_eq!(board.focused(), "arrived-entry");
        let arrived = board
            .probe("conversation-arrived")
            .expect("the entry is drawn");
        let first = board.probe("conversation-first").expect("first card");
        // The card inside its border, in the first card's place.
        assert!(
            (f32::from(arrived.top()) - f32::from(first.top())).abs() <= 1.0,
            "{arrived:?} vs {first:?}"
        );
        board.shoot(&format!("overview-conversation-earlier-after-{theme}"));
        board.finish();
    }
}

/// What stands for the cards: reading, a failure (with Try again, which
/// reads it), a failed earlier page beside the cards already read, no
/// comments, a history that may be incomplete, and a rate limit.
#[test]
fn the_conversation_says_what_it_has() {
    use prmarmot_core::reader::copy;
    let footer = "footer: Open conversation on GitHub".to_owned();
    for theme in ["light", "dark"] {
        // Reading.
        let mut board = open(Setup {
            theme,
            width: 1120.,
            height: 820.,
            ..Setup::default()
        });
        board.hold_conversation();
        board.open_overview_of(284);
        assert_eq!(board.conversation_held(), Some(None));
        assert_eq!(
            board.conversation(),
            vec![copy::CONVERSATION_LOADING.to_owned(), footer.clone()]
        );
        board.shoot(&format!("overview-conversation-loading-{theme}"));
        board.finish();

        // Failed, then Try again from the keyboard.
        let mut board = open(Setup {
            theme,
            width: 1120.,
            height: 820.,
            ..Setup::default()
        });
        std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "fail");
        board.open_overview_of(284);
        assert_eq!(
            board.conversation_settled(),
            vec![copy::CONVERSATION_FAILED.to_owned(), footer.clone()]
        );
        board.shoot(&format!("overview-conversation-failed-{theme}"));
        std::env::remove_var("PRMARMOT_DEMO_CONVERSATION");
        assert!(board.tab_to("conversation-retry", 14).is_ok());
        board.press("space");
        assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
        assert_eq!(board.conversation_requests().len(), 2);
        board.finish();

        // Partial: the earlier page fails, the cards read stay.
        let mut board = open(Setup {
            theme,
            width: 1120.,
            height: 820.,
            ..Setup::default()
        });
        std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "earlier-fail");
        board.open_overview_of(284);
        assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
        assert!(board.tab_to("load-earlier", 14).is_ok());
        board.press("space");
        let mut expected = vec![copy::CONVERSATION_EARLIER_FAILED.to_owned()];
        expected.extend(HEAD_CARDS.iter().map(|line| (*line).to_owned()));
        assert_eq!(board.conversation_settled(), expected);
        // Load earlier went for the failure's Try again, and so did the
        // keyboard.
        assert_eq!(board.focused(), "earlier-retry");
        board.shoot(&format!("overview-conversation-partial-{theme}"));
        // Its Try again reads the page; Try again goes, and the keyboard
        // with it to the first entry that came in.
        std::env::remove_var("PRMARMOT_DEMO_CONVERSATION");
        board.press("space");
        assert_eq!(
            board.conversation_settled().len(),
            EARLIER_CARDS.len() + HEAD_CARDS.len()
        );
        assert_eq!(board.focused(), "arrived-entry");
        assert!(board.probe("conversation-arrived").is_some());
        board.finish();

        // No comments.
        let mut board = open(Setup {
            theme,
            width: 1120.,
            height: 820.,
            ..Setup::default()
        });
        board.open_overview_of(418);
        assert_eq!(
            board.conversation_settled(),
            vec![copy::CONVERSATION_EMPTY.to_owned(), footer.clone()]
        );
        board.shoot(&format!("overview-conversation-empty-{theme}"));
        board.finish();
    }

    // The answer did not say whether there is more: said beside the link.
    let mut board = open(Setup::default());
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "unknown");
    board.open_overview_of(284);
    let mut expected: Vec<String> = HEAD_CARDS[..5].iter().map(|l| (*l).to_owned()).collect();
    expected.push(format!(
        "footer: {} | Open conversation on GitHub",
        copy::HISTORY_MAY_BE_INCOMPLETE
    ));
    assert_eq!(board.conversation_settled(), expected);
    board.shoot("overview-conversation-incomplete-light");
    board.finish();

    // A rate limit: the pause, no card, nothing asked again meanwhile.
    let mut board = open(Setup::default());
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "ratelimit");
    board.open_overview_of(284);
    let lines = board.conversation_settled();
    assert!(lines[0].starts_with("GitHub rate limited"), "{lines:?}");
    assert_eq!(board.conversation_requests().len(), 1);
    board.finish();
}

/// A refresh that moved the pull request reads its newest page again: when
/// it joins what was shown, the old tail is replaced from the matched entry
/// on and the page stays where it was.
#[test]
fn a_refresh_joins_the_newest_page_to_the_cards_shown() {
    let mut board = open(Setup {
        height: 420.,
        ..Setup::default()
    });
    board.open_overview_of(284);
    assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
    let root = board.root.clone();
    board
        .cx
        .update(|cx| root.update(cx, |app, cx| app.shots_scroll_overview(300., cx)));
    std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "newer");
    board.refresh_board();
    let start = std::time::Instant::now();
    let lines = loop {
        let lines = board.conversation();
        if lines.iter().any(|l| l.contains("Added a test")) {
            break lines;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{lines:?}");
        board.rest(Duration::from_millis(20));
    };
    let mut expected = with_earlier(&HEAD_CARDS[..5]);
    expected
        .push("card: Dec 10, 10:02 · mira-vale | Added a test for an interrupted download.".into());
    expected.push(HEAD_CARDS[5].into());
    assert_eq!(lines, expected, "the first card kept, the tail replaced");
    assert_eq!(
        board.conversation_requests(),
        vec!["conversation 284 -", "conversation 284 -"]
    );
    assert!(
        (board.overview_scroll() - 300.).abs() < 0.5,
        "the page stays"
    );
    board.shoot("overview-conversation-joined");
    board.finish();
}

/// When the newest page shares no entry with the cards shown, they are
/// replaced and the reader is put at the new first card, without a word.
#[test]
fn a_refresh_that_cannot_join_starts_at_the_first_card() {
    let mut board = open(Setup {
        height: 420.,
        ..Setup::default()
    });
    board.open_overview_of(284);
    assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
    std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "restart");
    board.refresh_board();
    let start = std::time::Instant::now();
    let lines = loop {
        let lines = board.conversation();
        if lines.iter().any(|l| l.contains("Rebased on main")) {
            break lines;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{lines:?}");
        board.rest(Duration::from_millis(20));
    };
    assert_eq!(
        lines,
        with_earlier(&[
            "card: Dec 10, 11:05 · mira-vale | Rebased on main; the earlier discussion is on the old branch.",
            "footer: Open conversation on GitHub",
        ])
    );
    board.rest(Duration::from_millis(50));
    assert!(board.overview_scroll() > 0., "the page moved");
    assert_eq!(board.scrolled_to("conversation-first"), Ok(()));
    board.shoot("overview-conversation-restarted");
    board.finish();
}

/// A provider without the conversation keeps the overview's one link and
/// asks for nothing: no request is even made ready.
#[test]
fn a_provider_without_the_conversation_asks_for_nothing() {
    let mut board = open(Setup::default());
    let provider: std::sync::Arc<dyn prmarmot_core::provider::Provider> = std::sync::Arc::new(
        prmarmot_core::gitlab::GitlabProvider::new(std::sync::Arc::new(Offline)),
    );
    let state = board.state.clone();
    board
        .cx
        .update(|cx| state.update(cx, |state, _| state.transport = provider));
    board.hold_conversation();
    board.open_overview_of(284);
    assert_eq!(board.conversation_held(), None, "nothing was asked");
    assert!(board.conversation().is_empty(), "no cards drawn");
    assert!(
        board.probe("overview-conversation").is_some(),
        "the one link"
    );
    assert!(board.probe("overview-jump").is_none(), "no Jump");
    assert!(board.conversation_requests().is_empty());
    board.finish();
}

/// View inline thread: on a review with inline comments only, it opens the
/// reader at that review's thread (Read threads, named), and asks for
/// nothing more of the conversation.
#[test]
fn view_inline_thread_opens_the_reader_at_the_review_thread() {
    let mut board = open(Setup::default());
    board.open_overview_of(284);
    let lines = board.conversation_settled();
    let links: Vec<&String> = lines
        .iter()
        .filter(|line| line.ends_with("View inline thread"))
        .collect();
    assert_eq!(
        links.len(),
        1,
        "only the review with inline comments: {lines:?}"
    );
    assert!(links[0].contains("sol-reed"));
    // The reader reads the hand-written fixture, whose one thread starts
    // with PRRC_turns_1; the demo review's own comment is not in it.
    std::env::set_var(
        "PRMARMOT_DEMO_READER",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128"),
    );
    let root = board.root.clone();
    let land = |board: &mut Board, comment: &'static str| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.shots_view_inline_thread(comment, window, cx)
                })
            })
            .expect("view inline thread");
        let start = std::time::Instant::now();
        loop {
            board.rest(Duration::from_millis(50));
            let landing = board.cx.update(|cx| root.read(cx).shots_reader_landing(cx));
            if landing.is_some() || start.elapsed() > Duration::from_secs(30) {
                board
                    .cx
                    .update_window(board.any, |_, window, cx| {
                        root.update(cx, |app, cx| app.shots_close_reader(window, cx))
                    })
                    .expect("back");
                board.cx.run_until_parked();
                return landing;
            }
        }
    };
    // Found: at that thread, nothing said.
    assert_eq!(
        land(&mut board, "PRRC_turns_1"),
        Some((None, Some("PRRT_turns".to_owned())))
    );
    // Not among the threads read: Read threads' entry, and it says so.
    let (notice, _) = land(&mut board, "PRRC_284_1").expect("the reader opened");
    assert_eq!(
        notice.as_deref(),
        Some(prmarmot_core::reader::copy::INLINE_THREAD_NOT_LOADED)
    );
    // No conversation request of its own.
    assert_eq!(board.conversation_requests(), vec!["conversation 284 -"]);
    std::env::remove_var("PRMARMOT_DEMO_READER");
    board.finish();
}

/// A page before that has one more before it: Load earlier stays, and so
/// does the keyboard; the last page takes the button, and the keyboard goes
/// to the first entry that came in.
#[test]
fn the_keyboard_stays_on_load_earlier_while_it_is_offered() {
    let mut board = open(Setup {
        width: 1120.,
        height: 820.,
        ..Setup::default()
    });
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "deeper");
    board.open_overview_of(284);
    assert_eq!(board.conversation_settled(), with_earlier(&HEAD_CARDS));
    assert!(board.tab_to("load-earlier", 14).is_ok());
    board.press("space");
    let lines = board.conversation_settled();
    assert_eq!(lines[0], prmarmot_core::reader::copy::LOAD_EARLIER);
    assert_eq!(lines.len(), 1 + EARLIER_CARDS.len() + HEAD_CARDS.len());
    assert_eq!(board.focused(), "load-earlier", "the button stays");
    board.press("space");
    let lines = board.conversation_settled();
    assert!(
        lines[0].contains("mira-vale") && lines[0].contains("Opening this"),
        "{lines:?}"
    );
    assert_eq!(board.focused(), "arrived-entry");
    let arrived = board
        .probe("conversation-arrived")
        .expect("the entry is drawn");
    let first = board.probe("conversation-first").expect("first card");
    // The card inside its border, in the first card's place.
    assert!(
        (f32::from(arrived.top()) - f32::from(first.top())).abs() <= 1.0,
        "{arrived:?} vs {first:?}"
    );
    assert_eq!(
        board.conversation_requests(),
        vec![
            "conversation 284 -",
            "conversation 284 c-284-1",
            "conversation 284 c-284-0"
        ]
    );
    board.finish();
}

/// Every conversation entry the demo serves is dated before the scenes'
/// pinned now, so no picture shows a comment from the future.
#[test]
fn the_demo_conversation_is_dated_before_the_pinned_now() {
    let now = chrono::DateTime::parse_from_rfc3339(crate::shots::SHOTS_NOW).expect("now");
    let gh = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/gh"),
    )
    .expect("demo gh");
    let mut seen = 0;
    let mut entry = false;
    for line in gh.lines() {
        // An entry's call names its id, and its time is on that line or
        // the next (an edited time follows its body).
        entry = line.contains("_284_") || (entry && !line.contains(')'));
        if !(entry || line.contains("edited=")) {
            continue;
        }
        for part in line.split('"').filter(|part| part.starts_with("2026-")) {
            let at = chrono::DateTime::parse_from_rfc3339(part).expect("a time");
            assert!(at < now, "{part} is after {}", crate::shots::SHOTS_NOW);
            seen += 1;
        }
    }
    assert!(seen >= 11, "the conversation's times were found: {seen}");
}

/// A comment GitHub hid folds to who and why: none of its words are drawn
/// or in its accessible name until it is opened. A bot's post keeps its
/// first words, unless GitHub hid it too.
#[test]
fn a_hidden_comment_shows_none_of_its_words_until_opened() {
    let names = || crate::app::conversation::SHOTS_FOLDED_NAMES.with(|n| n.borrow().clone());
    let none_of = |text: &str, body: &str| {
        for word in body
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 3)
        {
            assert!(!text.contains(word), "{text:?} says {word:?}");
        }
    };
    let hidden_body = "The first run above was flaky; ignore it.";
    let bot_body = "Offline fixture passed on iOS 18 and Android 15.";

    let mut board = open(Setup::default());
    board.open_overview_of(284);
    let lines = board.conversation_settled();
    crate::app::conversation::SHOTS_FOLDED_NAMES.with(|n| n.borrow_mut().clear());
    let lines_now = board.conversation();
    assert_eq!(lines, lines_now);
    let hidden = lines
        .iter()
        .find(|l| l.contains("hidden as"))
        .expect("folded");
    assert_eq!(hidden, "folded: ivo-lane · hidden as outdated");
    none_of(hidden, hidden_body);
    let drawn_names = names();
    let name = |id: &str| {
        drawn_names
            .iter()
            .find(|(entry, _)| entry == id)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| panic!("{id} is not folded"))
    };
    assert_eq!(name("IC_284_4"), "ivo-lane · hidden as outdated");
    none_of(&name("IC_284_4"), hidden_body);
    assert_eq!(
        name("IC_284_3"),
        format!("atlas-build · bot · {bot_body}"),
        "a bot's line keeps its first words"
    );
    // Opened, its words are there.
    let root = board.root.clone();
    board
        .cx
        .update(|cx| root.update(cx, |app, cx| app.shots_unfold("IC_284_4", true, cx)));
    assert!(board
        .conversation()
        .iter()
        .any(|line| line.starts_with("card: ") && line.contains(hidden_body)));
    board.finish();

    // GitHub hid the bot's post too: the hidden rule wins.
    let mut board = open(Setup::default());
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "bot-hidden");
    board.open_overview_of(284);
    let lines = board.conversation_settled();
    assert!(
        lines.contains(&"folded: atlas-build · hidden as spam".to_owned()),
        "{lines:?}"
    );
    for line in &lines {
        if line.starts_with("folded: atlas-build") {
            none_of(line, bot_body);
        }
    }
    let spam = names()
        .into_iter()
        .rev()
        .find(|(entry, _)| entry == "IC_284_3")
        .map(|(_, name)| name)
        .expect("folded");
    assert_eq!(spam, "atlas-build · hidden as spam");
    none_of(&spam, bot_body);
    board.shoot("overview-conversation-hidden-bot");
    board.finish();
}
