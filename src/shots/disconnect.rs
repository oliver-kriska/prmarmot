//! Settings > Disconnect against the demo `gh`: the question, the answer, the
//! sign-in screen after it, and what must not come back: rows read from All
//! open, answers still out, the account's files, its repositories in the
//! picker. The state directory and token file are the scene's own.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Context, Entity, HeadlessAppContext, Window};
use prmarmot_core::board::Mode;
use prmarmot_core::github::device_flow::TokenSet;
use prmarmot_local::auth::{token_store, StoreKind, StoredAuth};

use super::{demo_config, headless, isolate, let_time_pass, shoot};
use crate::app::repo_list::RepoAction;
use crate::app::RootView;
use crate::settings::SettingsView;
use crate::state::{AppState, SetupStatus};

const WAIT: Duration = Duration::from_secs(30);

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: Entity<AppState>,
    root: Entity<RootView>,
    home: PathBuf,
}

/// Atlas alone is configured, on All open; discovery would add mobile.
fn open(theme: &str, prepare: impl FnOnce()) -> Board {
    let config = demo_config(theme)
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", "view = \"all\"")
        .replace(", \"demo-labs/mobile\"]", "]");
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_ALL_OPEN_COUNT", "1");
    prepare();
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
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let mut board = Board {
        cx,
        any: window.into(),
        state,
        root,
        home,
    };
    board.until("All open loaded", |board| {
        board.read(|state| !state.syncing() && state.shots_derived(Mode::Authored).is_some())
    });
    board
}

impl Board {
    fn read<R>(&mut self, f: impl FnOnce(&AppState) -> R) -> R {
        let state = self.state.clone();
        self.cx.update(|cx| f(state.read(cx)))
    }

    fn root<R>(
        &mut self,
        f: impl FnOnce(&mut RootView, &mut Window, &mut Context<RootView>) -> R,
    ) -> R {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| f(app, window, cx))
            })
            .expect("the board")
    }

    fn settings<R>(
        &mut self,
        f: impl FnOnce(&mut SettingsView, &mut Context<SettingsView>) -> R,
    ) -> R {
        let root = self.root.clone();
        self.cx.update(|cx| {
            let view = root.read(cx).shots_settings_view().expect("Settings");
            view.update(cx, f)
        })
    }

    /// Work runs and frames are drawn until `done`.
    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let start = std::time::Instant::now();
        while !done(self) {
            assert!(start.elapsed() < WAIT, "{what}");
            let_time_pass(&mut self.cx, self.any, Duration::from_millis(50));
        }
    }

    fn rest(&mut self) {
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(300));
    }

    fn shoot(&mut self, name: &str) {
        self.rest();
        shoot(&mut self.cx, self.any, name);
    }

    fn open_settings(&mut self) {
        self.root(|app, window, cx| app.shots_show_settings(window, cx));
        self.rest();
    }

    /// Presses the button and returns the question.
    fn ask(&mut self, unused_token: bool) -> String {
        self.settings(|view, cx| view.shots_ask_removal(unused_token, cx));
        self.until("the question", |board| {
            board.settings(|view, _| !view.shots_account().2)
        });
        self.settings(|view, _| view.shots_account().0)
            .expect("a question")
    }

    /// Answers it with yes and returns how it ended.
    fn confirm(&mut self) -> String {
        self.settings(|view, cx| view.shots_confirm_removal(cx));
        self.until("the removal", |board| {
            board.settings(|view, _| !view.shots_account().2)
        });
        self.settings(|view, _| view.shots_account().1)
            .expect("a message")
    }

    fn picker(&mut self) -> Vec<String> {
        let root = self.root.clone();
        self.cx.update(|cx| {
            let outline = root.read(cx).shots_repo_outline(cx);
            outline.into_iter().flat_map(|(_, rows)| rows).collect()
        })
    }

    /// The delayed saves' moment, on the headless clock.
    fn saves(&mut self) {
        self.cx.advance_clock(Duration::from_secs(5));
        self.rest();
    }

    fn has_board_file(&self) -> bool {
        account_files(&self.state_dir())
            .iter()
            .any(|name| name.starts_with("board"))
    }

    fn state_dir(&self) -> PathBuf {
        self.home.join("state/prmarmot")
    }
}

/// The account's files, by name: everything under the state directory but
/// what belongs to no account.
fn account_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            ["attention", "reading", "board"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .collect();
    names.sort();
    names
}

fn signed_out(board: &mut Board, when: &str) {
    board.read(|state| {
        assert!(
            matches!(state.setup, SetupStatus::NotAuthenticated(_)),
            "{when}: {:?}",
            state.setup
        );
        assert!(state.rows.is_empty() && !state.showing_derived(), "{when}");
        for mode in [Mode::Authored, Mode::Review] {
            assert!(state.shots_derived(mode).is_none(), "{when}: {mode:?}");
        }
        assert!(state.shots_saved_modes().is_empty(), "{when}");
        assert_eq!(state.badge_count, 0, "{when}");
    });
    assert!(
        !board.root(|app, _, cx| app.shots_opens_links(cx)),
        "{when}"
    );
}

#[test]
fn a_disconnect_ends_on_the_sign_in_screen_with_its_files_gone_until_retry() {
    let mut board = open("light", || {});
    board.saves();
    assert!(board.has_board_file(), "something to remove");
    assert!(board.root(|app, _, cx| app.shots_opens_links(cx)));

    board.open_settings();
    assert_eq!(
        board.settings(|view, _| view.shots_account_offers()),
        (true, false)
    );
    board.shoot("disconnect-settings-light");
    let question = board.ask(false);
    assert!(question.contains("demo-user on github.com"), "{question}");
    assert!(question.contains("GitHub CLI login"), "{question}");
    board.shoot("disconnect-question-light");
    let ended = board.confirm();
    assert!(
        ended.contains("demo-user on github.com is disconnected"),
        "{ended}"
    );
    signed_out(&mut board, "at once");
    assert_eq!(account_files(&board.state_dir()), Vec::<String>::new());
    assert_eq!(
        board.settings(|view, _| view.shots_account_offers()),
        (false, false)
    );
    board.shoot("disconnect-done-light");
    board.root(|app, window, cx| app.shots_cancel_settings(window, cx));
    board.shoot("disconnect-signed-out-light");
    board.saves();
    signed_out(&mut board, "later");
    assert_eq!(account_files(&board.state_dir()), Vec::<String>::new());

    // Retry signs in with the GitHub CLI login that stayed, and the account
    // keeps files again.
    let state = board.state.clone();
    board
        .cx
        .update(|cx| state.update(cx, |state, cx| state.validate_setup(cx)));
    board.until("the board again", |board| {
        board.read(|state| state.setup == SetupStatus::Ready && !state.rows.is_empty())
    });
    assert!(board.root(|app, _, cx| app.shots_opens_links(cx)));
    board.saves();
    assert!(board.has_board_file());
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}

#[test]
fn answers_still_out_at_a_disconnect_bring_nothing_back() {
    let mut board = open("light", || {});
    let mobile = |names: &[String]| names.iter().any(|name| name.contains("mobile"));
    board.until("the first search", |board| mobile(&board.picker()));

    // My PRs shows the rows All open read, its own refresh and a new search
    // for repositories asked for; the account goes before either answers.
    board.root(|app, window, cx| {
        app.shots_select_mode(Mode::Authored, cx);
        app.shots_repo_action(RepoAction::Refresh, window, cx);
    });
    assert!(board.read(|state| state.showing_derived() && state.syncing()));
    assert!(board.root(|app, _, _| app.shots_discovery().0));
    board.root(|app, window, cx| app.shots_forget_account(window, cx));
    signed_out(&mut board, "before the answers");
    let left = board.picker();
    assert!(!mobile(&left), "{left:?}");

    board.until("the answers", |board| {
        !board.root(|app, _, _| app.shots_discovery().0)
    });
    board.saves();
    signed_out(&mut board, "after them");
    assert_eq!(board.picker(), left);
    // Nor does a new search sign in by itself.
    board.root(|app, window, cx| app.shots_repo_action(RepoAction::Refresh, window, cx));
    assert!(!board.root(|app, _, _| app.shots_discovery().0));
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}

#[test]
fn a_field_in_edit_neither_stops_a_disconnect_nor_brings_anything_back() {
    let mut board = open("light", || {});
    board.saves();
    assert!(board.has_board_file(), "something to remove");
    let config = board.home.join("prmarmot/config.toml");
    let before = std::fs::read_to_string(&config).ok();
    let typed = |board: &mut Board, text: &str| {
        board.root(|app, window, cx| {
            let view = app.shots_settings_view().expect("Settings");
            view.update(cx, |view, cx| view.shots_edit_refresh(text, window, cx));
        });
        board.rest();
    };

    // A value Save would refuse, focus still in the field.
    board.open_settings();
    typed(&mut board, "5");
    board.ask(false);
    let ended = board.confirm();
    assert!(ended.contains("is disconnected"), "{ended}");
    signed_out(&mut board, "at once");
    board.saves();
    assert_eq!(std::fs::read_to_string(&config).ok(), before, "unsaved");
    assert_eq!(account_files(&board.state_dir()), Vec::<String>::new());

    // The draft is still there to save. Settings stay, the account does not.
    typed(&mut board, "120");
    board.root(|app, window, cx| {
        let view = app.shots_settings_view().expect("Settings");
        view.update(cx, |view, cx| view.shots_save(window, cx));
    });
    board.saves();
    let after = std::fs::read_to_string(&config).expect("saved settings");
    assert!(after.contains("120"), "{after}");
    signed_out(&mut board, "after Save");
    assert_eq!(account_files(&board.state_dir()), Vec::<String>::new());
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}

#[test]
fn an_unused_token_goes_alone_and_the_board_stays() {
    let mut board = open("dark", || {
        token_store(StoreKind::File)
            .save(
                // Not a pasted one: that would be used before the GitHub CLI.
                &StoredAuth::device("github.com", "id", TokenSet::from_pat("demo-token"))
                    .with_login("demo-user"),
            )
            .expect("the scene's token file");
    });
    board.saves();
    assert!(board.has_board_file(), "something to keep");
    board.open_settings();
    board.until("the token read", |board| {
        board.settings(|view, _| view.shots_account_offers().1)
    });
    board.shoot("disconnect-unused-token-dark");
    let rows = board.read(|state| state.rows.len());
    board.ask(true);
    board.shoot("disconnect-unused-token-question-dark");
    board.confirm();
    board.shoot("disconnect-unused-token-removed-dark");
    assert_eq!(
        board.settings(|view, _| view.shots_account_offers()),
        (true, false)
    );
    assert_eq!(token_store(StoreKind::File).load("github.com"), Ok(None));
    assert!(board.read(|state| state.setup == SetupStatus::Ready && state.rows.len() == rows));
    assert!(board.has_board_file(), "its files stay");
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}

#[test]
fn a_disconnect_that_fails_keeps_the_board_and_says_what_stayed() {
    use std::os::unix::fs::PermissionsExt;
    let mut board = open("dark", || {});
    let dir = board.state_dir();
    board.saves();
    assert!(board.has_board_file(), "something to remove");
    let mode = |bits| {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(bits)).expect("chmod")
    };
    board.open_settings();
    board.ask(false);
    mode(0o500);
    let ended = board.confirm();
    mode(0o700);
    assert!(ended.contains("still connected"), "{ended}");
    assert!(board.read(|state| state.setup == SetupStatus::Ready && !state.rows.is_empty()));
    board.shoot("disconnect-failed-dark");
    // The same again, now that the files can go.
    board.ask(false);
    let ended = board.confirm();
    assert!(ended.contains("is disconnected"), "{ended}");
    assert_eq!(account_files(&dir), Vec::<String>::new());
    std::env::remove_var("PRMARMOT_DEMO_ALL_OPEN_COUNT");
}
