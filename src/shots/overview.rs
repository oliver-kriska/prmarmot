//! A pull request's description in Details and the PR overview (Juice,
//! 2026-12-11), on the demo board with its overview example
//! (`PRMARMOT_DEMO_OVERVIEW`, demo-labs/atlas#284). Pictures of Details'
//! preview (side and bottom, light and dark, loading, empty and failed) and
//! of the overview (1120×820 and 900 wide, Classic and Glacier), and the
//! load rule's behaviour counted in the demo `gh`'s request log.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};
use prmarmot_core::reader::description::{Failure, Shown};

use super::{demo_config, headless, isolate, settle, shoot};
use crate::app::RootView;
use crate::state::AppState;
use crate::table::BoardTableDelegate;

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: Entity<AppState>,
    table: Entity<gpui_component::table::TableState<BoardTableDelegate>>,
    root: Entity<RootView>,
    home: PathBuf,
    log: PathBuf,
}

struct Setup<'a> {
    theme: &'a str,
    glacier: bool,
    bottom: bool,
    width: f32,
    height: f32,
}

impl Default for Setup<'_> {
    fn default() -> Self {
        Self {
            theme: "light",
            glacier: false,
            bottom: false,
            width: 1440.,
            height: 800.,
        }
    }
}

fn open(setup: Setup) -> Board {
    let mut config = demo_config(setup.theme).replace("scope = \"all\"", "scope = \"repo\"");
    if setup.glacier {
        config = config.replace("skin = \"classic\"", "skin = \"glacier\"");
    }
    config = config.replace(
        "automatic_update_checks = false",
        &format!(
            "automatic_update_checks = false\ndetails_position = \"{}\"",
            if setup.bottom { "bottom" } else { "right" }
        ),
    );
    let home = isolate(&config);
    let log = home.join("gh-requests.log");
    std::env::set_var("PRMARMOT_DEMO_OVERVIEW", "1");
    std::env::set_var("PRMARMOT_DEMO_GH_LOG", &log);
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION");
    std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION_DELAY");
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
        .open_window(size(px(setup.width), px(setup.height)), |window, cx| {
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
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    Board {
        cx,
        any: window.into(),
        state,
        table,
        root,
        home,
        log,
    }
}

impl Board {
    fn id_of(&mut self, number: u64) -> String {
        let state = self.state.clone();
        self.cx.update(|cx| {
            state
                .read(cx)
                .rows
                .iter()
                .find(|row| row.number == number)
                .map(|row| row.id.clone())
                .unwrap_or_else(|| panic!("#{number} is not loaded"))
        })
    }

    /// Select the row as a click or an arrow key does, and let what that
    /// started run.
    fn select(&mut self, number: u64) {
        self.select_now(number);
        self.cx.run_until_parked();
    }

    /// Select the row; nothing it started has run yet. The headless
    /// executor runs the demo `gh` inside `run_until_parked`, so a request
    /// is seen under way only before that.
    fn select_now(&mut self, number: u64) {
        let id = self.id_of(number);
        let table = self.table.clone();
        self.cx
            .update_window(self.any, |_, _, cx| {
                table.update(cx, |table, cx| {
                    let ix = table
                        .delegate()
                        .display_index_of_id(&id)
                        .expect("the row is drawn");
                    table.set_selected_row(ix, cx);
                    cx.notify();
                })
            })
            .expect("select");
    }

    fn open_details(&mut self) {
        self.open_details_now();
        self.cx.run_until_parked();
    }

    /// Open Details; the request it asks for at once has not run yet.
    fn open_details_now(&mut self) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_open_details(cx))
            })
            .expect("details");
    }

    fn close_details(&mut self) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_close_details(cx))
            })
            .expect("close details");
        self.cx.run_until_parked();
    }

    fn shown(&mut self, number: u64) -> Shown {
        let id = self.id_of(number);
        let root = self.root.clone();
        self.cx
            .update(|cx| root.read(cx).shots_description(&id, cx))
    }

    /// Wait until `number`'s description is in (or failed).
    fn wait_for(&mut self, number: u64) -> Shown {
        let id = self.id_of(number);
        let root = self.root.clone();
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            let done = self.cx.update(|cx| {
                matches!(
                    root.read(cx).shots_description(&id, cx),
                    Shown::Ready(_) | Shown::Failed { .. } | Shown::Paused { .. }
                )
            });
            if done {
                break;
            }
            self.rest(Duration::from_millis(20));
        }
        self.shown(number)
    }

    /// Time passing on the app's clock only (a rate limit's pause).
    fn advance(&mut self, time: Duration) {
        self.cx.advance_clock(time);
        self.cx.run_until_parked();
    }

    /// Time passing, on the app's clock (its timers: the selection's rest,
    /// the request budget) and in real time (the demo `gh`, a subprocess).
    fn rest(&mut self, time: Duration) {
        let step = Duration::from_millis(20);
        let mut passed = Duration::ZERO;
        while passed < time {
            self.cx.advance_clock(step);
            self.cx.run_until_parked();
            std::thread::sleep(step);
            passed += step;
        }
        self.cx.run_until_parked();
    }

    /// The description requests the demo `gh` answered, in order.
    fn requests(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("description "))
            .map(str::to_owned)
            .collect()
    }

    fn shoot(&mut self, name: &str) -> PathBuf {
        let root = self.root.clone();
        self.cx.update(|cx| root.update(cx, |_, cx| cx.notify()));
        shoot(&mut self.cx, self.any, name)
    }

    fn finish(self) {
        for var in [
            "PRMARMOT_DEMO_OVERVIEW",
            "PRMARMOT_DEMO_GH_LOG",
            "PRMARMOT_DEMO_DESCRIPTION",
            "PRMARMOT_DEMO_DESCRIPTION_DELAY",
        ] {
            std::env::remove_var(var);
        }
        let _ = std::fs::remove_dir_all(self.home);
    }
}

fn body(shown: &Shown) -> String {
    match shown {
        Shown::Ready(found) => found.body.clone(),
        other => panic!("not loaded: {other:?}"),
    }
}

/// Details' description: the preview after the Note, a description that is
/// empty, one still loading and one that failed, beside and below the board,
/// light and dark. The title is the provider's, issue prefix included.
#[test]
fn details_show_the_description_and_the_exact_title() {
    for theme in ["light", "dark"] {
        for bottom in [false, true] {
            let place = if bottom { "bottom" } else { "side" };
            let mut board = open(Setup {
                theme,
                bottom,
                ..Setup::default()
            });
            board.select(284);
            board.open_details();
            let shown = board.wait_for(284);
            assert!(body(&shown).starts_with("Downloaded maps"), "{shown:?}");
            let row = board.id_of(284);
            let state = board.state.clone();
            let (title, authored) = board.cx.update(|cx| {
                let row = state.read(cx).rows.iter().find(|r| r.id == row).cloned();
                let row = row.expect("#284");
                (row.title, row.authored_title)
            });
            assert_eq!(
                authored,
                "[MAP-42] Keep offline trail maps available after restart"
            );
            assert_eq!(title, authored, "no issue pattern matches MAP-42");
            board.shoot(&format!("overview-details-{place}-{theme}"));

            // A template's description: its hint and heading stay out.
            board.select(418);
            board.rest(Duration::from_millis(600));
            let shown = board.wait_for(418);
            assert!(body(&shown).contains("## Summary"));
            board.shoot(&format!("overview-details-template-{place}-{theme}"));

            // No description at all.
            board.select(417);
            board.rest(Duration::from_millis(600));
            assert_eq!(body(&board.wait_for(417)), "");
            board.shoot(&format!("overview-details-empty-{place}-{theme}"));

            // Still loading: the static line, no spinner. Opening Details
            // asks at once; the picture is taken before the answer.
            board.close_details();
            board.select(414);
            board.open_details_now();
            assert_eq!(board.shown(414), Shown::Loading);
            board.shoot(&format!("overview-details-loading-{place}-{theme}"));
            assert!(matches!(board.wait_for(414), Shown::Ready(_)));

            // GitHub gave up: the failure, Try again and Open on GitHub.
            std::env::set_var("PRMARMOT_DEMO_DESCRIPTION", "fail");
            board.select(415);
            board.rest(Duration::from_millis(600));
            assert_eq!(
                board.wait_for(415),
                Shown::Failed {
                    why: Failure::GaveUp
                }
            );
            board.shoot(&format!("overview-details-failed-{place}-{theme}"));
            std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION");
            // Not asked again by itself; Try again asks.
            let asked = board.requests().len();
            board.rest(Duration::from_millis(600));
            assert_eq!(board.requests().len(), asked);
            let root = board.root.clone();
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    root.update(cx, |app, cx| app.shots_retry_description(cx))
                })
                .expect("try again");
            assert!(matches!(board.wait_for(415), Shown::Ready(_)));
            assert_eq!(board.requests().len(), asked + 1);

            // Rate limited: every description request stops until the reset
            // (no reset sent: the one-minute floor), and the line says so.
            std::env::set_var("PRMARMOT_DEMO_DESCRIPTION", "ratelimit");
            board.select(413);
            board.rest(Duration::from_millis(600));
            let Shown::Paused { left_ms } = board.wait_for(413) else {
                panic!("{:?}", board.shown(413));
            };
            assert!((58_000..=60_000).contains(&left_ms), "{left_ms}");
            board.shoot(&format!("overview-details-ratelimited-{place}-{theme}"));
            std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION");
            let asked = board.requests().len();
            board.select(412);
            board.rest(Duration::from_millis(600));
            assert!(matches!(board.shown(412), Shown::Paused { .. }));
            assert_eq!(board.requests().len(), asked, "nothing asked while paused");
            // At the reset the row resting there is read; the rate-limited
            // one keeps its failure until Try again.
            board.advance(Duration::from_secs(61));
            assert!(matches!(board.wait_for(412), Shown::Ready(_)));
            assert_eq!(board.requests()[asked..], [String::from("description 412")]);
            board.select(413);
            board.rest(Duration::from_millis(600));
            assert_eq!(
                board.shown(413),
                Shown::Failed {
                    why: Failure::RateLimited
                }
            );
            assert_eq!(board.requests().len(), asked + 1);
            board.finish();
        }
    }
}

/// The overview at the design's 1120×820 and at 900 wide, Classic and
/// Glacier, light and dark: the exact title once, state and author, the
/// Note, the actions, the facts closed and open, the whole description with
/// its image placeholder, and the conversation's link. Back returns to the
/// board with the same row selected and Details open, and no reading place
/// was saved.
#[test]
fn the_overview_reads_the_whole_description_and_back_restores_the_board() {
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
                board.select(284);
                board.open_details();
                board.wait_for(284);
                let requests = board.requests().len();
                let root = board.root.clone();
                board
                    .cx
                    .update_window(board.any, |_, window, cx| {
                        root.update(cx, |app, cx| app.shots_open_overview(window, cx))
                    })
                    .expect("overview");
                board.rest(Duration::from_millis(200));
                let id = board.id_of(284);
                assert_eq!(
                    board.cx.update(|cx| root.read(cx).shots_overview_open()),
                    Some(id.clone())
                );
                // The description Details read is the overview's: no second
                // request.
                assert_eq!(board.requests().len(), requests);
                board.shoot(&format!("overview-page-{label}-{skin}-{theme}"));
                board
                    .cx
                    .update_window(board.any, |_, _, cx| {
                        root.update(cx, |app, cx| app.shots_overview_facts(true, cx))
                    })
                    .expect("facts");
                board.rest(Duration::from_millis(100));
                board.shoot(&format!("overview-page-facts-{label}-{skin}-{theme}"));
                board
                    .cx
                    .update_window(board.any, |_, _, cx| {
                        root.update(cx, |app, cx| app.shots_overview_jump(cx))
                    })
                    .expect("jump");
                board.rest(Duration::from_millis(100));
                board.shoot(&format!("overview-page-jump-{label}-{skin}-{theme}"));
                // Back: the board as it was.
                board
                    .cx
                    .update_window(board.any, |_, window, cx| {
                        root.update(cx, |app, cx| app.shots_close_overview(window, cx))
                    })
                    .expect("back");
                board.rest(Duration::from_millis(100));
                let table = board.table.clone();
                let state = board.state.clone();
                let (selected, place) = board.cx.update(|cx| {
                    let table = table.read(cx);
                    let selected = table
                        .selected_row()
                        .and_then(|ix| table.delegate().row(ix))
                        .map(|row| row.id.clone());
                    (selected, state.read(cx).place(&id).is_some())
                });
                assert_eq!(selected, Some(id.clone()), "the same row is selected");
                assert!(!place, "the overview saves no reading place");
                assert_eq!(
                    board.cx.update(|cx| root.read(cx).shots_overview_open()),
                    None
                );
                board.shoot(&format!("overview-page-back-{label}-{skin}-{theme}"));
                board.finish();
            }
        }
    }
}

/// The load rule, counted in the demo `gh`'s request log: arrowing through
/// 20 rows asks for one description (the row it rests on); going back to a
/// row already read asks for none; with Details closed or several rows
/// selected nothing is asked; going back while a slow request runs shows
/// the right pull request's description.
#[test]
fn descriptions_are_asked_for_only_where_the_selection_rests() {
    let mut board = open(Setup::default());
    let numbers: Vec<u64> = {
        let state = board.state.clone();
        board
            .cx
            .update(|cx| state.read(cx).rows.iter().map(|row| row.number).collect())
    };
    assert!(numbers.len() >= 8, "{numbers:?}");

    // Details closed: arrowing asks nothing.
    for &number in numbers.iter().take(6) {
        board.select(number);
        board.rest(Duration::from_millis(40));
    }
    board.rest(Duration::from_millis(800));
    assert_eq!(board.requests(), Vec::<String>::new());

    // Details open on the first row: asked at once.
    board.select(numbers[0]);
    board.open_details();
    board.wait_for(numbers[0]);
    assert_eq!(board.requests().len(), 1);

    // 20 arrow steps, 40 ms apart, down and back up: one request, for the
    // row the selection rests on.
    let down: Vec<u64> = numbers.iter().copied().skip(1).collect();
    let up: Vec<u64> = numbers.iter().rev().skip(1).copied().collect();
    let path: Vec<u64> = down.iter().chain(&up).cycle().copied().take(20).collect();
    assert_eq!(path.len(), 20, "{numbers:?}");
    for &number in &path {
        board.select(number);
        board.rest(Duration::from_millis(40));
    }
    let rested = *path.last().unwrap();
    board.rest(Duration::from_millis(800));
    board.wait_for(rested);
    let requests = board.requests();
    if rested == numbers[0] {
        assert_eq!(requests.len(), 1, "{requests:?}");
    } else {
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert_eq!(requests[1], format!("description {rested}"));
    }

    // Back to a row already read: shown at once, nothing asked.
    let before = board.requests().len();
    board.select(numbers[0]);
    assert!(matches!(board.shown(numbers[0]), Shown::Ready(_)));
    board.rest(Duration::from_millis(800));
    assert_eq!(board.requests().len(), before);

    // Reversing while a request is out: two rows not read yet; Details
    // opened on the first (asked at once), the second selected, back to the
    // first, all before the first answers. Details shows the first's, asked
    // once, and the second is never asked for. (The headless executor runs
    // a request as soon as time moves, so the second row's rest cannot end
    // while the first is out here; core's
    // `reversing_during_a_slow_request_shows_the_right_pull_request` holds
    // that case.)
    let unread: Vec<u64> = numbers
        .iter()
        .copied()
        .filter(|&n| board.shown(n) == Shown::Idle)
        .take(2)
        .collect();
    let (a, b) = (unread[0], unread[1]);
    let root = board.root.clone();
    let before = board.requests().len();
    board.close_details();
    board.select(a);
    board.open_details_now();
    assert_eq!(board.shown(a), Shown::Loading);
    board.select_now(b);
    assert_eq!(board.shown(b), Shown::Idle, "b is not asked for at once");
    board.select_now(a);
    assert_eq!(board.shown(a), Shown::Loading);
    let a_body = body(&board.wait_for(a));
    board.rest(Duration::from_millis(800));
    let selected_id = board.id_of(a);
    let shown = board
        .cx
        .update(|cx| root.read(cx).shots_description(&selected_id, cx));
    assert_eq!(body(&shown), a_body);
    assert_eq!(board.shown(b), Shown::Idle, "b was never asked for");
    assert_eq!(
        board.requests()[before..],
        [format!("description {a}")],
        "{:?}",
        board.requests()
    );
    board.shoot("overview-details-reversed");
    board.finish();
}
