//! A pull request's description in Details and the PR overview (Juice,
//! 2026-12-11), on the demo board with its overview example
//! (`PRMARMOT_DEMO_OVERVIEW`, demo-labs/atlas#284). Pictures of Details'
//! preview (side and bottom, light and dark, loading, empty and failed) and
//! of the overview (1120×820 and 900 wide, Classic and Glacier), and the
//! load rule's behaviour counted in the demo `gh`'s request log.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};
use prmarmot_core::reader::description::{self, Failure, Shown};

use super::{demo_config, headless, isolate, settle, shoot};

mod links;
mod peek;
mod pictures;
mod readme;
use crate::app::RootView;
use crate::state::AppState;
use crate::table::BoardTableDelegate;

// GPUI samples this process-wide flag once, before the first window.
fn run_with_accessibility() -> bool {
    if std::env::var("GPUI_A11Y_ACTIVE").as_deref() == Ok("1") {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env("GPUI_A11Y_ACTIVE", "1")
        .args(["--exact", std::thread::current().name().unwrap()])
        .status()
        .unwrap();
    assert!(status.success());
    false
}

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
    /// The pictures' fetcher, in place of one that never reaches the
    /// network.
    fetcher: Option<std::sync::Arc<dyn prmarmot_core::reader::media::fetch::client::MediaFetch>>,
}

impl Default for Setup<'_> {
    fn default() -> Self {
        Self {
            theme: "light",
            glacier: false,
            bottom: false,
            width: 1440.,
            height: 800.,
            fetcher: None,
        }
    }
}

fn open(setup: Setup) -> Board {
    open_with_links(setup, None)
}

fn open_with_links(setup: Setup, inbox: Option<async_channel::Receiver<Option<String>>>) -> Board {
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
    // One clock for the demo's timestamps and the board's ages, and no zone
    // (Details' "Waiting … (since …)" is a wall-clock time): the same
    // pictures on every run, as the board scenes.
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
    std::env::set_var("PRMARMOT_DEMO_GH_LOG", &log);
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    std::env::remove_var("PRMARMOT_DEMO_EDITED");
    std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION");
    std::env::remove_var("PRMARMOT_DEMO_DESCRIPTION_DELAY");
    std::env::remove_var("PRMARMOT_DEMO_CONVERSATION");
    std::env::remove_var("PRMARMOT_DEMO_CONVERSATION_FILE");
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
        if let Some(fetcher) = setup.fetcher.clone() {
            cx.set_global(crate::reader::media::MediaFetcher(fetcher));
        }
    });
    let mut state = None;
    let window = cx
        .open_window(size(px(setup.width), px(setup.height)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            if let Some(inbox) = inbox {
                crate::app::links::listen(&root, inbox, window, cx);
            }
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
    fn accessibility_tree(&mut self) -> serde_json::Value {
        let tree = self
            .cx
            .update_window(self.any, |_, window, _| {
                window.debug_a11y_tree_json().unwrap()
            })
            .unwrap();
        serde_json::from_str(&tree).unwrap()
    }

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

    /// A real key press, down then up (Space activates a button on its
    /// release), as the person's keyboard sends it.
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
        self.cx.run_until_parked();
        self.cx
            .update_window(self.any, |_, window, _| window.refresh())
            .expect("refresh");
        self.cx.run_until_parked();
    }

    fn focused(&mut self) -> &'static str {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.read(cx).shots_focused(window, cx)
            })
            .expect("focus")
    }

    /// Tab until `target` has the keyboard, at most `limit` presses; the
    /// stops passed on the way.
    fn tab_to(
        &mut self,
        target: &str,
        limit: usize,
    ) -> Result<Vec<&'static str>, Vec<&'static str>> {
        let mut path = Vec::new();
        for _ in 0..limit {
            self.press("tab");
            let now = self.focused();
            path.push(now);
            if now == target {
                return Ok(path);
            }
        }
        Err(path)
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
            "PRMARMOT_DEMO_NOW",
            "PRMARMOT_DEMO_EDITED",
            "PRMARMOT_DEMO_OVERVIEW",
            "PRMARMOT_DEMO_READER",
            "PRMARMOT_DEMO_GH_LOG",
            "PRMARMOT_DEMO_DESCRIPTION",
            "PRMARMOT_DEMO_DESCRIPTION_DELAY",
            "PRMARMOT_DEMO_BODY_FILE",
            "PRMARMOT_DEMO_CONVERSATION",
            "PRMARMOT_DEMO_CONVERSATION_FILE",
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
            assert!(matches!(board.wait_for(418), Shown::Ready(_)));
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

/// The side pane's actions stay inside its 360 pt (design review, hub 1800
/// #1): whole actions on at most two left-aligned rows, the read actions
/// first, then Copy / Open / Close; nothing widened or abbreviated. With the
/// longer "Continue reading" and Read threads (#284, a saved place and an
/// unresolved thread) and without threads (#412).
#[test]
fn side_details_actions_stay_inside_the_pane() {
    let mut failures = Vec::new();
    for glacier in [false, true] {
        let skin = if glacier { "glacier" } else { "classic" };
        let mut board = open(Setup {
            glacier,
            ..Setup::default()
        });
        // A saved place on #284: its read action says "Continue reading".
        let state = board.state.clone();
        board.cx.update(|cx| {
            state.update(cx, |board, cx| {
                let row = board
                    .rows
                    .iter()
                    .find(|row| row.number == 284)
                    .expect("#284")
                    .clone();
                let account = board.reading_account().expect("a places store");
                let place = prmarmot_core::reader::place::Place {
                    pr_id: row.id.clone(),
                    repo: row.repo.clone(),
                    number: row.number,
                    inserted: 0,
                    visited_at: chrono::Utc::now(),
                    base_ref: row.base_ref_name.clone().unwrap_or_else(|| "main".into()),
                    base_oid: None,
                    head_oid: None,
                    anchor: crate::reader::places::header_anchor("lib/sync/reconcile.ex"),
                    threads_visit_cutoff: None,
                    viewed: Vec::new(),
                    unviewed: Vec::new(),
                    finished_at: None,
                };
                board.save_place(&account, place, cx);
                cx.notify();
            })
        });
        board.select(284);
        board.open_details();
        for (number, keys) in [
            (
                284,
                &[
                    "detail-action-read",
                    "detail-action-threads",
                    "detail-action-copy",
                    "detail-action-open",
                    "detail-action-close",
                ][..],
            ),
            (
                412,
                &[
                    "detail-action-read",
                    "detail-action-copy",
                    "detail-action-open",
                    "detail-action-close",
                ][..],
            ),
        ] {
            board.select(number);
            board.rest(Duration::from_millis(600));
            board.shoot(&format!("overview-details-actions-{number}-{skin}"));
            let drawn = crate::app::SHOTS_BOUNDS.with(|map| map.borrow().clone());
            let panel = drawn["details-panel"];
            // The probe sits inside the pane's 1 pt left border.
            if (f32::from(panel.size.width) - crate::app::DETAILS_PANEL_WIDTH).abs() > 1.5 {
                failures.push(format!(
                    "{skin} #{number}: the pane is {:?} wide",
                    panel.size.width
                ));
            }
            let mut tops = Vec::new();
            for key in keys {
                let Some(action) = drawn.get(key) else {
                    failures.push(format!("{skin} #{number}: {key} not drawn"));
                    continue;
                };
                if action.right() > panel.right() - px(15.) || action.left() < panel.left() {
                    failures.push(format!(
                        "{skin} #{number}: {key} runs past the pane ({:?} > {:?})",
                        action.right(),
                        panel.right() - px(16.)
                    ));
                }
                if !tops.contains(&action.top()) {
                    tops.push(action.top());
                }
            }
            if tops.len() > 2 {
                failures.push(format!("{skin} #{number}: {} rows of actions", tops.len()));
            }
            let top = |key: &str| drawn.get(key).map(|b| b.top());
            if top("detail-action-read") >= top("detail-action-copy") {
                failures.push(format!(
                    "{skin} #{number}: the read actions are not the first row"
                ));
            }
            if keys.contains(&"detail-action-threads")
                && top("detail-action-threads") != top("detail-action-read")
            {
                failures.push(format!(
                    "{skin} #{number}: Read threads left Read changes' row"
                ));
            }
        }
        board.finish();
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The description and the overview from the keyboard alone (design review,
/// hub 1800 #3): from the board, Tab reaches Read overview and Enter opens
/// the overview; Tab reaches PR facts, Space opens and closes it; the next
/// Tab is the conversation link (no Jump while Conversation is a link, #7);
/// Esc returns to the board with the keyboard on the same selected row.
#[test]
fn the_overview_works_from_the_keyboard() {
    let mut board = open(Setup::default());
    board.select(284);
    board.open_details();
    board.rest(Duration::from_millis(600));
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_focus_board(window, cx))
        })
        .expect("board");
    assert_eq!(board.focused(), "table");
    let path = board.tab_to("read-overview", 12);
    assert!(path.is_ok(), "Tab never reached Read overview: {path:?}");
    board.shoot("overview-keys-read-overview");
    board.press("enter");
    let id = board.id_of(284);
    assert_eq!(
        board.cx.update(|cx| root.read(cx).shots_overview_open()),
        Some(id.clone()),
        "Enter on Read overview opens it"
    );
    board.rest(Duration::from_millis(300));
    // #284's map in, so the picture and the Tab path below are the same
    // every run.
    board.settle_pictures();
    board.shoot("overview-keys-open");
    let drawn = crate::app::SHOTS_BOUNDS.with(|map| map.borrow().clone());
    // #5: Open on GitHub ends with the external-link mark, inside the button
    // and after its words.
    let open = drawn["overview-open"];
    let mark = drawn
        .get("overview-open-mark")
        .copied()
        .expect("the external-link mark is drawn");
    assert!(
        mark.left() > open.left() + px(40.) && mark.right() <= open.right(),
        "the mark trails the words: {mark:?} in {open:?}"
    );
    assert!((f32::from(mark.size.width) - 11.).abs() < 0.5, "{mark:?}");
    let overview_back = drawn["overview-back"].size;
    // #7: Jump to conversation comes back with the cards.
    assert!(
        drawn.contains_key("overview-jump"),
        "Jump to conversation is drawn"
    );
    let path = board.tab_to("facts", 8);
    assert!(path.is_ok(), "Tab never reached PR facts: {path:?}");
    let facts = |board: &mut Board| {
        board
            .cx
            .update(|cx| root.read(cx).shots_overview_facts_open())
    };
    assert_eq!(facts(&mut board), Some(false));
    board.press("space");
    assert_eq!(facts(&mut board), Some(true), "Space opens PR facts");
    board.shoot("overview-keys-facts-open");
    board.press("space");
    assert_eq!(facts(&mut board), Some(false), "Space closes PR facts");
    board.press("enter");
    assert_eq!(facts(&mut board), Some(true), "Enter opens PR facts");
    board.press("enter");
    assert_eq!(facts(&mut board), Some(false));
    board.press("tab");
    assert_eq!(board.focused(), "jump", "the next stop after PR facts");
    // Then the description's map (a loaded picture is a tab stop) and Load
    // image for its second picture; then the conversation: Load earlier,
    // the folded lines and the inline thread link, and the way to it on
    // GitHub under the cards.
    let path = board.tab_to("conversation", 12);
    assert!(
        path.as_ref()
            .is_ok_and(|path| path.starts_with(&["picture", "elsewhere", "load-earlier"])),
        "{path:?}"
    );
    board.shoot("overview-keys-conversation");
    board.press("escape");
    assert_eq!(
        board.cx.update(|cx| root.read(cx).shots_overview_open()),
        None
    );
    assert_eq!(
        board.focused(),
        "table",
        "Esc gives the board the keyboard back"
    );
    let table = board.table.clone();
    let selected = board.cx.update(|cx| {
        let table = table.read(cx);
        table
            .selected_row()
            .and_then(|ix| table.delegate().row(ix))
            .map(|row| row.number)
    });
    assert_eq!(selected, Some(284));
    // #5: the overview's way out is the reader's own, chevron and all: the
    // same words, style and width.
    board.press("d");
    board.rest(Duration::from_millis(300));
    let reader_back = crate::app::SHOTS_BOUNDS.with(|map| map.borrow().get("reader-back").copied());
    let reader_back = reader_back
        .expect("the reader's Back to board is drawn")
        .size;
    assert!(
        (f32::from(reader_back.width) - f32::from(overview_back.width)).abs() < 0.5
            && (f32::from(reader_back.height) - f32::from(overview_back.height)).abs() < 0.5,
        "overview {overview_back:?} vs reader {reader_back:?}"
    );
    board.finish();
}

/// How many lines `text` takes at `size` in `width`, as GPUI wraps it.
fn lines_at(
    window: &mut gpui::Window,
    cx: &gpui::App,
    text: &str,
    size: gpui::Pixels,
    width: gpui::Pixels,
) -> usize {
    use gpui_component::ActiveTheme as _;
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(cx.theme().font_family.clone()),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(text.to_owned().into(), size, &[run], Some(width), None)
        .expect("shaped")
        .iter()
        .map(|line| line.wrap_boundaries().len() + 1)
        .sum()
}

/// The overview's prose keeps the 13.5 pt its column sets (design review,
/// hub 1800 #6); the comment's small size no longer overrides it. At a
/// 448 pt window the description's first paragraph wraps to three lines at
/// 13.5 pt and to two at the old 12.25, so the drawn height tells them apart.
#[test]
fn overview_prose_keeps_its_size() {
    const TEXT: &str = "Downloaded maps used to disappear from the library after a restart. Atlas now restores them before checking for a connection.";
    let mut board = open(Setup {
        width: 448.,
        ..Setup::default()
    });
    // The page this was measured on, which does not scroll: no cards.
    std::env::set_var("PRMARMOT_DEMO_CONVERSATION", "fail");
    board.select(284);
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_open_overview(window, cx))
        })
        .expect("overview");
    assert!(matches!(board.wait_for(284), Shown::Ready(_)));
    // The description's upload decodes in the background: wait until it is
    // drawn, so the picture never catches it still loading.
    board.settle_pictures();
    assert!(
        board.ready(
            "https://github.com/user-attachments/assets/5f3c9a2e-8b1d-4c7a-9e6f-2d4b8a1c3e70"
        ),
        "the upload is drawn before the picture"
    );
    board.shoot("overview-prose-448");
    let first = crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get("overview-description-first").copied())
        .expect("the first paragraph is drawn");
    let (now, old) = board
        .cx
        .update_window(board.any, |_, window, cx| {
            let old = gpui::rems(0.875).to_pixels(window.rem_size());
            (
                lines_at(window, cx, TEXT, px(13.5), first.size.width),
                lines_at(window, cx, TEXT, old, first.size.width),
            )
        })
        .expect("measure");
    assert_ne!(now, old, "the width no longer tells the sizes apart");
    let drawn = f32::from(first.size.height) / 21.6;
    assert!(
        (drawn - now as f32).abs() < 0.1,
        "{drawn} lines drawn; {now} at 13.5 pt, {old} at the comment size"
    );
    board.finish();
}

/// Inline code reads as code on a thread card, whose fill is the muted
/// colour the old code fill used (hub 1800 follow-up): the fill differs
/// from the card and from the page in every look.
#[test]
fn inline_code_stands_out_on_a_card() {
    fn luminance(c: gpui::Hsla) -> f32 {
        let c = gpui::Rgba::from(c);
        let f = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }
    fn over(top: gpui::Hsla, under: gpui::Hsla) -> gpui::Hsla {
        let (t, u) = (gpui::Rgba::from(top), gpui::Rgba::from(under));
        let a = t.a;
        gpui::Rgba {
            r: t.r * a + u.r * (1. - a),
            g: t.g * a + u.g * (1. - a),
            b: t.b * a + u.b * (1. - a),
            a: 1.,
        }
        .into()
    }
    fn ratio(a: gpui::Hsla, b: gpui::Hsla) -> f32 {
        let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
        x.max(y) / x.min(y)
    }
    let mut failures = Vec::new();
    for theme in ["light", "dark"] {
        for glacier in [false, true] {
            let mut board = open(Setup {
                theme,
                glacier,
                ..Setup::default()
            });
            let (card, page) = board.cx.update(|cx| {
                use gpui_component::ActiveTheme as _;
                let colors = cx.theme();
                let fill = crate::reader::markdown::inline_code_fill(colors);
                (
                    ratio(over(fill, colors.secondary), colors.secondary),
                    ratio(over(fill, colors.background), colors.background),
                )
            });
            eprintln!("{theme} glacier={glacier}: card {card:.3} page {page:.3}");
            if card < 1.12 || page < 1.12 {
                failures.push(format!(
                    "{theme} glacier={glacier}: card {card:.3}, page {page:.3}"
                ));
            }
            board.finish();
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    // The picture: a reply with inline code on its card, light and dark.
    let fixture = std::env::temp_dir().join(format!("prmarmot-inline-code-{}", std::process::id()));
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    std::fs::create_dir_all(&fixture).expect("fixture dir");
    for entry in std::fs::read_dir(&source).expect("atlas-128") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), fixture.join(entry.file_name())).expect("copy");
    }
    let threads = std::fs::read_to_string(fixture.join("threads.json")).expect("threads");
    let threads = threads.replace(
        "Should running checks really make",
        "Should `checks_running` really make",
    );
    assert!(threads.contains("`checks_running`"));
    std::fs::write(fixture.join("threads.json"), threads).expect("threads");
    for theme in ["light", "dark"] {
        let scene = super::Reader {
            theme,
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            // Tall enough for the whole diff, the thread's card open.
            act: super::Act::Open("src/turns.rs", &["PRRT_turns"]),
            width: 1120.,
            height: 2400.,
            name: format!("overview-inline-code-card-{theme}"),
        };
        assert!(super::reader(scene, &fixture).exists());
    }
    let _ = std::fs::remove_dir_all(&fixture);
}
/// A template's HTML comments (design review, hub 1800 #2), read from what
/// is drawn, not from the response: a comment is never the preview and
/// never shows in the overview; the preview is the first authored content
/// below it; a description that is only a comment is the empty state; a
/// literal example inside code stays.
#[test]
fn template_comments_are_never_shown() {
    let mut board = open(Setup::default());
    board.open_details();
    let mut failures = Vec::new();
    let drawn = |board: &mut Board, number: u64| -> (String, String) {
        board.select(number);
        board.rest(Duration::from_millis(600));
        assert!(
            matches!(board.wait_for(number), Shown::Ready(_)),
            "#{number}"
        );
        board.rest(Duration::from_millis(100));
        let id = board.id_of(number);
        let preview = crate::app::overview::SHOTS_DRAWN_PREVIEW
            .with(|drawn| drawn.borrow().get(&id).cloned())
            .unwrap_or_else(|| panic!("#{number}: no preview drawn"));
        let root = board.root.clone();
        crate::app::overview::SHOTS_DRAWN_OVERVIEW.with(|drawn| drawn.borrow_mut().take());
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        board.rest(Duration::from_millis(300));
        board.shoot(&format!("overview-template-{number}"));
        let overview = crate::app::overview::SHOTS_DRAWN_OVERVIEW
            .with(|drawn| drawn.borrow().clone())
            .unwrap_or_else(|| panic!("#{number}: no overview drawn"));
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_close_overview(window, cx))
            })
            .expect("back");
        board.rest(Duration::from_millis(100));
        (preview, overview)
    };
    // A hint, then a heading, then the first authored paragraph.
    let (preview, overview) = drawn(&mut board, 418);
    let expected =
        "The cache now reconciles after a dropped connection instead of keeping both copies.";
    if preview != expected {
        failures.push(format!("#418 preview: {preview:?}"));
    }
    if overview.contains("<!--") || overview.contains("Describe the change") {
        failures.push(format!("#418 overview shows the hint: {overview:?}"));
    }
    // Only a hint, over several lines (#409): nothing authored.
    let (preview, overview) = drawn(&mut board, 409);
    let empty = prmarmot_core::reader::description::EMPTY;
    if preview != empty || overview != empty {
        failures.push(format!("#409: preview {preview:?}, overview {overview:?}"));
    }
    // A literal comment inside code is the author's example: it stays.
    let (preview, overview) = drawn(&mut board, 410);
    if preview != "Templates now open with a hint for the author:" {
        failures.push(format!("#410 preview: {preview:?}"));
    }
    if !overview.contains("<!-- Describe the change -->") {
        failures.push(format!(
            "#410 overview lost the code's example: {overview:?}"
        ));
    }
    board.finish();
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The longest run of pixels in one row of `key`'s probe bounds that are
/// `color`, in device pixels, against the bounds' width in device pixels.
fn longest_run_in(board: &mut Board, key: &str, color: gpui::Hsla, width: f32) -> (u32, u32) {
    let bounds = crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get(key).copied())
        .unwrap_or_else(|| panic!("{key} is drawn"));
    let image = board
        .cx
        .capture_screenshot(board.any)
        .expect("render to image");
    let scale = image.width() as f32 / width;
    let want = color.to_rgb();
    let want = [want.r, want.g, want.b].map(|c| (c * 255.).round() as i32);
    let x0 = (f32::from(bounds.origin.x) * scale) as u32;
    let x1 = ((f32::from(bounds.origin.x) + f32::from(bounds.size.width)) * scale) as u32;
    let y0 = (f32::from(bounds.origin.y) * scale) as u32;
    let y1 = ((f32::from(bounds.origin.y) + f32::from(bounds.size.height)) * scale) as u32;
    let mut best = 0;
    for y in y0..y1.min(image.height()) {
        let mut run = 0;
        for x in x0..x1.min(image.width()) {
            let p = image.get_pixel(x, y).0;
            let near = (0..3).all(|c| (i32::from(p[c]) - want[c]).abs() <= 48);
            run = if near { run + 1 } else { 0 };
            best = best.max(run);
        }
    }
    (best, x1 - x0)
}

/// Description links are the kit's: underlined at rest in the link colour,
/// never colour alone (design answer, 2026-12-11). A glyph is never wider
/// than a letter, so a link-coloured run across half the link is its line.
#[test]
fn description_links_are_underlined_at_rest() {
    for theme in ["light", "dark"] {
        let mut board = open(Setup {
            theme,
            ..Setup::default()
        });
        board.select(284);
        board.open_details();
        assert!(matches!(board.wait_for(284), Shown::Ready(_)));
        board.shoot(&format!("overview-link-details-{theme}"));
        let link = board
            .cx
            .update(|cx| gpui_component::ActiveTheme::theme(cx).link);
        let (run, width) = longest_run_in(&mut board, "detail-read-overview", link, 1440.);
        assert!(
            run * 2 >= width,
            "{theme}: Read overview is underlined at rest ({run} of {width} px)"
        );
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        board.rest(Duration::from_millis(300));
        board.settle_pictures();
        board.shoot(&format!("overview-link-page-{theme}"));
        // The link sits under the cards: scrolled to.
        board
            .cx
            .update(|cx| root.update(cx, |app, cx| app.shots_scroll_overview(5000., cx)));
        board.rest(Duration::from_millis(100));
        let (run, width) = longest_run_in(&mut board, "overview-conversation", link, 1440.);
        assert!(
            run * 2 >= width,
            "{theme}: the conversation link is underlined at rest ({run} of {width} px)"
        );
        board.finish();
    }
}

/// Every paragraph of the Overview's description drawn since the map was
/// cleared, by id, and the font size it was laid out with.
fn prose_sizes() -> Vec<(String, f32)> {
    let mut sizes: Vec<(String, f32)> = crate::app::SHOTS_TEXT_SIZE
        .with(|map| map.borrow().iter().map(|(k, v)| (k.clone(), *v)).collect());
    sizes.sort_by(|a, b| a.0.cmp(&b.0));
    sizes
}

/// A description holding a details block and a table (#411): Details
/// previews the block's summary only; on the Overview the summary, the
/// table's cells and, once a key opens it, the block's insides are laid
/// out at the prose size (13.5 pt), not the comment size, at 1120 and 900.
#[test]
fn a_details_block_and_a_table_read_as_prose() {
    for width in [1120., 900.] {
        let mut board = open(Setup {
            width,
            ..Setup::default()
        });
        board.select(411);
        board.open_details();
        assert!(matches!(board.wait_for(411), Shown::Ready(_)));
        let id = board.id_of(411);
        let preview = crate::app::overview::SHOTS_DRAWN_PREVIEW
            .with(|drawn| drawn.borrow().get(&id).cloned());
        assert_eq!(preview.as_deref(), Some("Why a steady connection"));
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        board.rest(Duration::from_millis(300));
        crate::app::SHOTS_TEXT_SIZE.with(|map| map.borrow_mut().clear());
        board.shoot(&format!("overview-details-table-closed-{width}"));
        let closed = prose_sizes();
        // The summary, the paragraph, a header and two rows of three cells.
        assert_eq!(closed.len(), 1 + 1 + 9, "{width}: {closed:?}");
        assert!(
            closed.iter().all(|(_, size)| (size - 13.5).abs() < 0.01),
            "{width}: {closed:?}"
        );
        // From the page to the block's chevron, then Space opens it.
        assert_eq!(board.tab_to("facts", 6).map(|_| ()), Ok(()));
        board.press("tab");
        assert_eq!(board.focused(), "jump", "Jump to conversation follows");
        board.press("tab");
        assert_eq!(board.focused(), "elsewhere", "the chevron is the next stop");
        board.press("space");
        board.rest(Duration::from_millis(100));
        crate::app::SHOTS_TEXT_SIZE.with(|map| map.borrow_mut().clear());
        board.shoot(&format!("overview-details-table-open-{width}"));
        let open = prose_sizes();
        assert_eq!(
            open.len(),
            closed.len() + 1,
            "{width}: Space opened the block"
        );
        assert!(
            open.iter().all(|(_, size)| (size - 13.5).abs() < 0.01),
            "{width}: {open:?}"
        );
        board.finish();
    }
}

impl Board {
    /// Draw one frame and return the overview's description as drawn in
    /// it, or `None` when this frame drew none (a loading or blank page).
    fn drawn_overview(&mut self) -> Option<String> {
        crate::app::overview::SHOTS_DRAWN_OVERVIEW.with(|drawn| drawn.borrow_mut().take());
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |_, cx| cx.notify());
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
        crate::app::overview::SHOTS_DRAWN_OVERVIEW.with(|drawn| drawn.borrow().clone())
    }

    /// Hold the next description request: it counts as sent, and stays
    /// out until [`Board::answer_held`] (a request on the wire, without
    /// a subprocess the headless executor would wait for).
    fn hold_descriptions(&mut self) {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.update(cx, |root, _| root.shots_hold_descriptions()));
    }

    fn holding(&mut self) -> bool {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_holding())
    }

    fn answer_held(&mut self, answer: Result<description::Description, Failure>) {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.update(cx, |root, cx| root.shots_answer_held(answer, cx)));
        self.cx.run_until_parked();
    }

    /// How often the app's one-second mark told the overview to draw.
    fn updating_marks(&self) -> usize {
        crate::app::overview::SHOTS_UPDATING_MARKS.with(std::cell::Cell::get)
    }

    /// The kept description's line in a frame drawn now; `""` for none.
    fn kept_line(&mut self) -> String {
        self.drawn_overview();
        crate::app::overview::SHOTS_DRAWN_KEPT_LINE
            .with(|kept| kept.borrow().clone())
            .expect("the overview rendered")
    }

    fn overview_scroll(&mut self) -> f32 {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.read(cx).shots_overview_scroll())
            .expect("the overview is open")
    }

    /// The overview of #284, read, in a short window scrolled `down`.
    fn overview_scrolled(&mut self, down: f32) -> String {
        self.select(284);
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        assert!(matches!(self.wait_for(284), Shown::Ready(_)));
        self.rest(Duration::from_millis(300));
        self.cx
            .update(|cx| root.update(cx, |app, cx| app.shots_scroll_overview(down, cx)));
        let old = self.drawn_overview().expect("the description is drawn");
        assert!(
            (self.overview_scroll() - down).abs() < 0.5,
            "the page scrolls to {down}: {}",
            self.overview_scroll()
        );
        old
    }

    /// A board refresh, as the timer's; waits until its answer is in.
    fn refresh_board(&mut self) {
        let state = self.state.clone();
        let before = self.cx.update(|cx| state.read(cx).last_synced);
        self.cx
            .update(|cx| state.update(cx, |board, cx| board.refresh(cx)));
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(20)
            && self.cx.update(|cx| state.read(cx).last_synced) == before
        {
            self.rest(Duration::from_millis(20));
        }
    }
}

/// Second-author read, 2: a refresh that moves the open pull request's
/// `updated_at` (a comment, a push) leaves its page as it was, at the same
/// place, while the newer description settles and loads, and replaces it
/// in place when it comes: no frame without the description.
#[test]
fn an_edited_pull_request_keeps_its_page_while_it_is_read_again() {
    let mut board = open(Setup {
        height: 420.,
        ..Setup::default()
    });
    let old = board.overview_scrolled(120.);
    std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
    std::env::set_var("PRMARMOT_DEMO_DESCRIPTION_DELAY", "1");
    board.refresh_board();
    let mut frames = 0;
    let start = std::time::Instant::now();
    let new = loop {
        let drawn = board.drawn_overview();
        frames += 1;
        assert!(
            (board.overview_scroll() - 120.).abs() < 0.5,
            "frame {frames}: the page stays where it was ({})",
            board.overview_scroll()
        );
        match drawn {
            Some(text) if text.contains("Edited since") => break text,
            Some(text) => assert_eq!(text, old, "frame {frames}: the old description"),
            None => panic!("frame {frames} drew no description"),
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the edit never came"
        );
        board.rest(Duration::from_millis(50));
    };
    assert!(frames > 5, "the re-read was watched ({frames} frames)");
    assert!(new.starts_with(old.lines().next().unwrap_or_default()));
    assert_eq!(
        board.requests(),
        vec!["description 284", "description 284"],
        "read once, and once more for the edit"
    );
    board.shoot("overview-edited-replaced");
    board.finish();
}

/// Second-author read, 2: when the newer version cannot be read, the page
/// keeps the version it has, with one quiet line saying it may be out of
/// date, and Try again.
#[test]
fn an_edited_pull_request_that_cannot_be_read_again_keeps_its_page() {
    let mut board = open(Setup {
        height: 420.,
        ..Setup::default()
    });
    let old = board.overview_scrolled(120.);
    std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
    std::env::set_var("PRMARMOT_DEMO_DESCRIPTION", "fail");
    board.refresh_board();
    let start = std::time::Instant::now();
    while board.requests().len() < 2 && start.elapsed() < Duration::from_secs(20) {
        assert_eq!(board.drawn_overview().as_deref(), Some(old.as_str()));
        board.rest(Duration::from_millis(50));
    }
    board.rest(Duration::from_millis(200));
    assert!(
        matches!(board.shown(284), Shown::Outdated { .. }),
        "{:?}",
        board.shown(284)
    );
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    assert_eq!(board.drawn_overview().as_deref(), Some(old.as_str()));
    assert!(
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow().contains_key("overview-outdated")),
        "the quiet line is drawn"
    );
    assert!((board.overview_scroll() - 120.).abs() < 0.5);
    assert_eq!(board.kept_line(), description::REFRESH_FAILED);
    board.shoot("overview-edited-outdated");

    // Try again: the body stays, the same line says it is updating, and
    // the keyboard stays on Try again (design answer on the kept line).
    board
        .tab_to("kept-retry", 12)
        .expect("Try again is a tab stop");
    board.hold_descriptions();
    board.press("space");
    assert!(board.holding(), "Try again asked");
    assert_eq!(
        board.kept_line(),
        description::UPDATING,
        "at once for Try again"
    );
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    board.drawn_overview();
    assert!(
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow().contains_key("overview-kept-retry")),
        "Try again stays drawn where the keyboard is"
    );
    assert_eq!(board.focused(), "kept-retry", "focus did not move");
    assert_eq!(
        board.drawn_overview().as_deref(),
        Some(old.as_str()),
        "the body stays"
    );
    board.shoot("overview-edited-retrying");
    board.answer_held(Ok(description::Description::new(
        format!("{old}\n\nEdited since."),
        false,
        None,
    )));
    assert!(board
        .drawn_overview()
        .unwrap_or_default()
        .contains("Edited since"));
    assert_eq!(board.kept_line(), "", "the line goes with the new version");
    board.finish();
}

/// Design answer on the kept line: a background re-read says nothing for
/// its first second and "Updating description…" after it, the app drawing
/// that by itself (its own one timer, no spinner); the line goes when the
/// newer version comes.
#[test]
fn a_slow_re_read_says_it_is_updating_after_a_second() {
    for (answer_after, says) in [(900, false), (1_100, true)] {
        let mut board = open(Setup {
            height: 420.,
            ..Setup::default()
        });
        let old = board.overview_scrolled(0.);
        board.hold_descriptions();
        std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
        board.refresh_board();
        let start = std::time::Instant::now();
        while !board.holding() {
            assert!(start.elapsed() < Duration::from_secs(20), "no re-read");
            board.rest(Duration::from_millis(20));
        }
        let marks = board.updating_marks();
        assert_eq!(board.kept_line(), "", "nothing at once");
        board.advance(Duration::from_millis(answer_after - 200));
        assert_eq!(board.kept_line(), "", "nothing under a second");
        assert_eq!(board.updating_marks(), marks, "and no redraw asked yet");
        board.advance(Duration::from_millis(200));
        assert_eq!(
            board.updating_marks() - marks,
            usize::from(says),
            "the app asks for one redraw at the second, by itself"
        );
        assert_eq!(
            board.kept_line(),
            if says { description::UPDATING } else { "" },
            "at {answer_after} ms"
        );
        if says {
            board.shoot("overview-edited-updating");
        }
        assert_eq!(board.drawn_overview().as_deref(), Some(old.as_str()));
        board.answer_held(Ok(description::Description::new(
            format!("{old}\n\nEdited since."),
            false,
            None,
        )));
        assert!(board
            .drawn_overview()
            .unwrap_or_default()
            .contains("Edited since"));
        assert_eq!(board.kept_line(), "", "the line goes with the new version");
        board.advance(Duration::from_millis(1_000));
        assert_eq!(
            board.updating_marks() - marks,
            usize::from(says),
            "an answer before the second drops the mark"
        );
        board.finish();
    }
}

/// Second-author read, 4: what was read for one connection is never shown
/// on the next, even when the next one's provider sits at the same address
/// as the last one did (a freed and reused allocation): the loads follow
/// the board's connection count, not the provider's address.
#[test]
fn a_new_connection_reads_descriptions_again() {
    let mut board = open(Setup::default());
    board.select(284);
    board.open_details();
    assert!(matches!(board.wait_for(284), Shown::Ready(_)));
    // A sign-in that kept the very same provider object.
    let state = board.state.clone();
    board
        .cx
        .update(|cx| state.update(cx, |state, _| state.connection += 1));
    board.close_details();
    board.open_details_now();
    assert!(
        !matches!(board.shown(284), Shown::Ready(_)),
        "the last connection's description is not shown"
    );
    assert!(matches!(board.wait_for(284), Shown::Ready(_)));
    assert_eq!(
        board.requests(),
        vec!["description 284", "description 284"],
        "read again for the new connection"
    );
    board.finish();
}

mod conversation;

/// The kept description's line in Details' side pane, its narrowest place
/// (360 pt at any window width): a failed refresh's line with Try again,
/// and a slow one's "Updating description…", each inside the pane.
#[test]
fn the_kept_line_fits_the_details_side_pane() {
    let inside = |what: &str, outer: gpui::Bounds<gpui::Pixels>| {
        let drawn = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get(what).copied())
            .unwrap_or_else(|| panic!("{what} is not drawn"));
        assert!(
            drawn.left() >= outer.left() - px(0.5) && drawn.right() <= outer.right() + px(0.5),
            "{what} {drawn:?} is outside the description {outer:?}"
        );
        drawn
    };
    let kept = || crate::app::overview::SHOTS_DRAWN_DETAIL_KEPT.with(|k| k.borrow().clone());
    for theme in ["light", "dark"] {
        // A refresh that could not read the newer version.
        let mut board = open(Setup {
            theme,
            ..Setup::default()
        });
        board.select(284);
        board.open_details();
        assert!(matches!(board.wait_for(284), Shown::Ready(_)));
        std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
        std::env::set_var("PRMARMOT_DEMO_DESCRIPTION", "fail");
        board.refresh_board();
        let start = std::time::Instant::now();
        while !matches!(board.shown(284), Shown::Outdated { .. }) {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{:?}",
                board.shown(284)
            );
            board.rest(Duration::from_millis(50));
        }
        board.rest(Duration::from_millis(200));
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        assert_eq!(board.drawn_overview(), None, "Details, not the overview");
        assert_eq!(kept(), description::REFRESH_FAILED);
        let block = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get("detail-description").copied())
            .expect("the description block is drawn");
        assert!(
            (f32::from(block.size.width) - 340.).abs() < 40.,
            "the side pane: {block:?}"
        );
        let line = inside("detail-kept-line", block);
        let retry = inside("detail-description-retry", block);
        assert!(
            retry.top() >= line.bottom() - px(0.5),
            "Try again under the line"
        );
        board.shoot(&format!("overview-details-kept-side-{theme}"));
        board.finish();

        // A slow re-read: "Updating description…" after a second.
        let mut board = open(Setup {
            theme,
            ..Setup::default()
        });
        board.select(284);
        board.open_details();
        assert!(matches!(board.wait_for(284), Shown::Ready(_)));
        board.hold_descriptions();
        std::env::set_var("PRMARMOT_DEMO_EDITED", "284");
        board.refresh_board();
        let start = std::time::Instant::now();
        while !board.holding() {
            assert!(start.elapsed() < Duration::from_secs(20), "no re-read");
            board.rest(Duration::from_millis(20));
        }
        board.advance(Duration::from_millis(1_100));
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        board.drawn_overview();
        assert_eq!(kept(), description::UPDATING);
        let block = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get("detail-description").copied())
            .expect("the description block is drawn");
        inside("detail-kept-line", block);
        board.shoot(&format!("overview-details-updating-side-{theme}"));
        board.finish();
    }
}

/// `i` opens the selected row's overview, Details open or not, and Back
/// leaves the board as it was: the same row, Details closed, the keyboard
/// on the table. View → Read Selected PR's Overview is enabled exactly
/// then. Nothing opens for a section header, several rows, the search
/// field's typing, or under a dialog.
#[test]
fn i_opens_the_selected_rows_overview_and_only_then() {
    let mut board = open(Setup::default());
    let root = board.root.clone();
    let overview = |board: &mut Board| board.cx.update(|cx| root.read(cx).shots_overview_open());
    let menu = |board: &mut Board| {
        board
            .cx
            .update(|cx| root.read(cx).shots_menu_offers_overview())
    };
    let details = |board: &mut Board| board.cx.update(|cx| root.read(cx).shots_details_open());
    let selected = |board: &mut Board| board.cx.update(|cx| root.read(cx).shots_selected_id(cx));
    let focus_board = |board: &mut Board| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_focus_board(window, cx))
            })
            .expect("focus");
        board.cx.run_until_parked();
    };

    // Details closed: `i` opens the page, which reads the description.
    board.select(284);
    focus_board(&mut board);
    let id = board.id_of(284);
    assert!(!details(&mut board), "Details starts closed");
    assert_eq!(
        menu(&mut board),
        Some(true),
        "the menu offers one selected row"
    );
    board.press("i");
    assert_eq!(overview(&mut board).as_deref(), Some(id.as_str()));
    assert_eq!(board.focused(), "overview");
    assert!(
        matches!(board.wait_for(284), Shown::Ready(_)),
        "the page asked for it"
    );
    assert_eq!(menu(&mut board), Some(false), "not over an open overview");
    // Back, as Esc: the same row, Details still closed, the table focused.
    board.press("escape");
    assert_eq!(overview(&mut board), None);
    assert!(!details(&mut board), "Back leaves Details closed");
    assert_eq!(selected(&mut board).as_deref(), Some(id.as_str()));
    assert_eq!(board.focused(), "table");
    assert_eq!(menu(&mut board), Some(true));

    // Two rows: nothing, and the menu is off.
    board.press("shift-down");
    assert_eq!(menu(&mut board), Some(false), "several rows");
    board.press("i");
    assert_eq!(overview(&mut board), None, "several rows open no overview");
    // Esc over several rows clears the selection: nothing is selected.
    board.press("escape");
    assert_eq!(selected(&mut board), None);
    assert_eq!(menu(&mut board), Some(false), "nothing selected");
    board.press("i");
    assert_eq!(overview(&mut board), None, "nothing selected opens nothing");
    board.select(284);
    focus_board(&mut board);
    assert_eq!(menu(&mut board), Some(true), "one row again");

    // Under a dialog (the snooze menu): nothing.
    board.press("s");
    let dialog = board
        .cx
        .update_window(board.any, |_, window, cx| {
            use gpui_component::WindowExt as _;
            window.has_active_dialog(cx)
        })
        .expect("dialog");
    assert!(dialog, "the snooze choices are a dialog");
    board.press("i");
    assert_eq!(overview(&mut board), None, "a dialog keeps the key");
    // The menu's action, sent to the window while the dialog is up.
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            window.dispatch_action(Box::new(crate::app::ReadOverview), cx)
        })
        .expect("dispatch");
    board.cx.run_until_parked();
    assert_eq!(overview(&mut board), None, "nor the menu under a dialog");
    board.press("escape");
    focus_board(&mut board);

    // Typing in search: the letter is typed, nothing opens.
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_search("", window, cx))
        })
        .expect("search");
    board.cx.run_until_parked();
    board.press("i");
    assert_eq!(overview(&mut board), None, "search owns its letters");
    board.press("escape");
    board.press("escape");
    board.select(284);
    focus_board(&mut board);

    // A section header: fold the row's section, which selects its header.
    board.press("c");
    assert_eq!(selected(&mut board), None, "the folded header is selected");
    assert_eq!(menu(&mut board), Some(false), "a header is no row");
    board.press("i");
    assert_eq!(overview(&mut board), None, "a header opens no overview");
    board.finish();
}
