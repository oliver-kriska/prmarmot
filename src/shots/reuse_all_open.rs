//! After All open of one repository, a switch to My PRs or the review queue
//! shows the rows All open read for that view at once, with All open's sync
//! time, while the view's own refresh runs; that refresh then replaces them
//! (Oliver, 2026-12-22). The rows read from All open count nothing in the
//! Dock badge and are not written to the board file.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};
use prmarmot_core::board::{BoardRow, Mode};

use super::{demo_config, headless, isolate, let_time_pass, settle, shoot};
use crate::app::RootView;
use crate::state::AppState;

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: Entity<AppState>,
    root: Entity<RootView>,
    _home: PathBuf,
}

/// The demo's atlas repository on All open, its count given, so its
/// refresh is one of the whole repository.
fn open(theme: &str) -> Board {
    let config = demo_config(theme)
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", "view = \"all\"");
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_ALL_OPEN_COUNT", "1");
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
        .open_window(size(px(1440.), px(800.)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
    cx.update(|cx| cx.set_reduce_motion(true));
    settle(&mut cx, Duration::from_secs(30), |cx| {
        let board = state.read(cx);
        board.mode == Mode::AllOpen
            && board.last_synced.is_some()
            && !board.syncing()
            && board.shots_derived(Mode::Authored).is_some()
    });
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    Board {
        cx,
        any: window.into(),
        state,
        root,
        _home: home,
    }
}

impl Board {
    fn select(&mut self, mode: Mode) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_select_mode(mode, cx))
            })
            .expect("the board");
        // No parking: that would wait out the view's own refresh, whose
        // answers the demo `gh` holds back.
        self.cx
            .update_window(self.any, |_, window, _| window.refresh())
            .expect("refresh");
    }

    fn read<R>(&mut self, f: impl FnOnce(&AppState) -> R) -> R {
        let state = self.state.clone();
        self.cx.update(|cx| f(state.read(cx)))
    }

    fn until_synced(&mut self) {
        let state = self.state.clone();
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            !state.read(cx).syncing()
        });
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(150));
    }
}

fn as_json(rows: &[BoardRow]) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|row| serde_json::to_value(row).unwrap())
        .collect()
}

#[test]
fn a_switch_after_all_open_shows_its_rows_at_once_and_the_view_s_refresh_replaces_them() {
    let mut board = open("light");
    let all_open_synced = board.read(|state| state.last_synced).unwrap();
    // Each answer of the demo `gh` waits, so the views' own refreshes are
    // still running when the switch is looked at.
    std::env::set_var("PRMARMOT_DEMO_GRAPHQL_DELAY", "2");
    for (mode, name) in [(Mode::Authored, "my-prs"), (Mode::Review, "review")] {
        let derived = board
            .read(|state| state.shots_derived(mode))
            .expect("All open read this view");
        assert!(!derived.is_empty(), "{name}: the demo has rows for it");
        assert!(
            derived.iter().any(prmarmot_core::status::row_needs_you),
            "{name}: a row the badge would count, were it counted"
        );
        let badge = board.read(|state| state.badge_count);

        board.select(mode);
        let (shown, synced, syncing, derived_on, saved, badge_now) = board.read(|state| {
            (
                state.rows.clone(),
                state.last_synced,
                state.syncing(),
                state.showing_derived(),
                state.shots_saved_modes(),
                state.badge_count,
            )
        });
        let debug = board.read(|state| {
            format!(
                "mode {:?} rows {} synced {:?} (All open {all_open_synced:?}) still kept {}",
                state.mode,
                state.rows.len(),
                state.last_synced,
                state.shots_derived(mode).is_some()
            )
        });
        assert!(derived_on, "{name}: All open's rows are shown: {debug}");
        assert!(syncing, "{name}: the view's own refresh runs all the same");
        assert_eq!(
            synced,
            Some(all_open_synced),
            "{name}: with All open's time"
        );
        assert_eq!(as_json(&shown), as_json(&derived), "{name}");
        assert_eq!(badge_now, badge, "{name}: the badge counts none of them");
        // A recount while they are shown (a preference saved, a snooze)
        // still counts the view's own board only.
        let state = board.state.clone();
        let recounted = board.cx.update(|cx| {
            state.update(cx, |state, _| {
                let preferences = state.attention_preferences.clone();
                state.apply_attention_preferences(preferences);
                state.badge_count
            })
        });
        assert_eq!(recounted, badge, "{name}: nor does a recount");
        assert!(
            !saved.contains(&mode),
            "{name}: not written to the board file"
        );
        shoot(
            &mut board.cx,
            board.any,
            &format!("reuse-all-open-{name}-updating-light"),
        );

        board.until_synced();
        let (own, synced, derived_on, saved) = board.read(|state| {
            (
                state.rows.clone(),
                state.last_synced,
                state.showing_derived(),
                state.shots_saved_modes(),
            )
        });
        assert!(!derived_on, "{name}: the view's own answer replaced them");
        assert!(synced.unwrap() > all_open_synced);
        assert!(saved.contains(&mode), "{name}: its own board is saved");
        assert_eq!(
            as_json(&own),
            as_json(&derived),
            "{name}: its own refresh found the same rows"
        );
        assert!(
            board.read(|state| state.shots_derived(mode)).is_none(),
            "{name}: rows older than the view's own answer are dropped"
        );
        shoot(
            &mut board.cx,
            board.any,
            &format!("reuse-all-open-{name}-synced-light"),
        );
    }
    std::env::remove_var("PRMARMOT_DEMO_GRAPHQL_DELAY");
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}

#[test]
fn a_switch_and_back_before_the_view_s_refresh_keeps_both_boards() {
    let mut board = open("light");
    let all_open_synced = board.read(|state| state.last_synced).unwrap();
    std::env::set_var("PRMARMOT_DEMO_GRAPHQL_DELAY", "2");
    board.select(Mode::Authored);
    assert!(board.read(AppState::showing_derived));
    // Back to All open while My PRs' refresh runs, then to My PRs again:
    // the rows read from All open come back, still with All open's time.
    board.select(Mode::AllOpen);
    assert!(!board.read(AppState::showing_derived));
    assert!(board
        .read(|state| state.shots_derived(Mode::Authored))
        .is_some());
    assert!(!board
        .read(|state| state.shots_saved_modes())
        .contains(&Mode::Authored));
    board.select(Mode::Authored);
    assert!(board.read(AppState::showing_derived));
    assert_eq!(board.read(|state| state.last_synced), Some(all_open_synced));
    board.until_synced();
    assert!(!board.read(AppState::showing_derived));
    std::env::remove_var("PRMARMOT_DEMO_GRAPHQL_DELAY");
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}
