//! Open MR… before a GitLab configuration's connection is ready, and after.
//!
//! Before: a GitLab configuration in token mode with an empty file store, so
//! the connection can only end at "Sign-in required" and nothing runs `glab`
//! or reads a keychain. The first frames are drawn before the connection
//! task has run (setup "Checking", the transport still boot's GitHub
//! placeholder), then again once it has failed. In both, Search is open and
//! Open MR… is not beside it, the menu bar is built with it disabled, and
//! ⌘O opens nothing. The shortcut sheet is drawn too.
//!
//! After: the demo `glab` (scripts/demo/glab) connects the same kind of
//! configuration to the fictional demo-labs/platform/atlas, and Open MR…
//! is beside Search.
//!
//! A headless run draws no menu bar: the menu's state is read from what the
//! window last handed to it. Light and dark at 1200×700:
//!
//!     cargo test -p prmarmot --features shots shots::gitlab_connecting -- --test-threads=1

use std::time::Duration;

use super::*;
use crate::state::SetupStatus;

const W: f32 = 1200.;
const H: f32 = 700.;

fn config(theme: &str, auth: &str) -> String {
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
{auth}
"#
    )
}

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: gpui::Entity<crate::state::AppState>,
    root: gpui::Entity<crate::app::RootView>,
    home: PathBuf,
}

fn boot(theme: &str, auth: &str) -> Board {
    let home = isolate(&config(theme, auth));
    // No token from an earlier scene: token mode must find none.
    std::env::remove_var("PRMARMOT_GITLAB_TOKEN");
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    assert_eq!(
        settings.provider,
        prmarmot_local::config::ProviderKind::Gitlab
    );
    let boot = crate::Boot::read(&file, warnings, settings, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
        cx.set_reduce_motion(true);
    });
    let mut state = None;
    let window = cx
        .open_window(size(px(W), px(H)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    Board {
        cx,
        any: window.into(),
        state: state.expect("board state"),
        root,
        home,
    }
}

impl Board {
    /// Draws a frame without running any task, so a connection still in
    /// flight stays in flight.
    fn draw(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
    }

    fn open_search(&mut self) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_search("", window, cx))
            })
            .expect("search");
    }

    /// Dispatches without running tasks; true when a dialog opened. The
    /// dialog state is read in a second update, after the first's effects.
    fn press(&mut self, action: Box<dyn gpui::Action>) -> bool {
        self.cx
            .update_window(self.any, |_, window, cx| window.dispatch_action(action, cx))
            .expect("dispatch");
        self.cx
            .update_window(self.any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.has_active_dialog(cx)
            })
            .expect("dialog state")
    }

    fn close_dialog(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.close_dialog(cx)
            })
            .expect("close");
    }

    /// Setup, whether Open MR… is offered, and what the menu bar got.
    fn offers(&mut self) -> (SetupStatus, bool, Option<bool>) {
        let (state, root) = (self.state.clone(), self.root.clone());
        self.cx.update(|cx| {
            let app = root.read(cx);
            (
                state.read(cx).setup.clone(),
                app.shots_opens_links(cx),
                app.shots_menu_offers_open(),
            )
        })
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// No token, a file store with nothing in it, token mode: no `glab`, no
/// keychain, and the connection ends signed out.
const NO_SIGN_IN: &str = "mode = \"token\"";

fn assert_gitlab_shortcuts() {
    crate::app::SHOTS_SHEET.with(|sheet| {
        let rows = sheet.borrow();
        let lists = |label| rows.iter().any(|(_, what, _)| what == label);
        assert!(lists("Read the selected MR's changes"), "{rows:?}");
        assert!(lists("Find in loaded changes"), "{rows:?}");
        assert!(lists("Read the selected MR's overview"), "{rows:?}");
        assert!(lists("Find in overview"), "{rows:?}");
        assert!(lists("Toggle description"), "{rows:?}");
    });
}

#[test]
fn gitlab_open_mr_waits_for_the_connection() {
    for theme in ["light", "dark"] {
        let mut board = boot(theme, NO_SIGN_IN);
        // Before the connection task has run.
        board.open_search();
        board.draw();
        let (setup, offered, menu) = board.offers();
        assert_eq!(setup, SetupStatus::Checking, "still connecting");
        assert!(!offered, "Open MR… waits for the GitLab connection");
        assert_eq!(menu, Some(false), "the menu bar has it disabled");
        assert_eq!(
            board
                .cx
                .update(|cx| board.state.read(cx).transport.display_name()),
            "GitHub",
            "boot's placeholder is still the transport"
        );
        assert!(
            !board.press(Box::new(crate::app::OpenPr)),
            "⌘O opens nothing"
        );
        shoot(
            &mut board.cx,
            board.any,
            &format!("gitlab-before-connection-checking-{theme}"),
        );
        assert!(
            board.press(Box::new(crate::app::ShowShortcuts)),
            "the sheet"
        );
        board.draw();
        // Use the configured provider's reader, not the GitHub placeholder's.
        assert_gitlab_shortcuts();
        shoot(
            &mut board.cx,
            board.any,
            &format!("gitlab-before-connection-shortcuts-{theme}"),
        );
        board.close_dialog();
        // A configured provider without a reader, still before any
        // connection: the placeholder reads changes, the sheet must not say so.
        let root = board.root.clone();
        let reconfigure = |board: &mut Board, provider| {
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    root.update(cx, |app, cx| app.shots_set_provider(provider, cx))
                })
                .expect("provider");
        };
        reconfigure(&mut board, prmarmot_local::config::ProviderKind::Pushin);
        assert!(
            board.press(Box::new(crate::app::ShowShortcuts)),
            "the sheet"
        );
        board.draw();
        let sheet = crate::app::SHOTS_SHEET.with(|sheet| sheet.borrow().clone());
        assert!(
            !sheet
                .iter()
                .any(|(heading, what, _)| what.contains("changes") || *heading == Some("Reader")),
            "{sheet:?}"
        );
        board.close_dialog();
        reconfigure(&mut board, prmarmot_local::config::ProviderKind::Gitlab);
        // The connection ends signed out: still not offered.
        let state = board.state.clone();
        settle(&mut board.cx, Duration::from_secs(10), |cx| {
            state.read(cx).setup != SetupStatus::Checking
        });
        board.open_search();
        crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
        board.draw();
        let (setup, offered, menu) = board.offers();
        // Token mode with no token: the sentence and title it draws, exactly,
        // so a wording change cannot move this picture unnoticed.
        let sentence = prmarmot_core::gitlab::sign_in_no_token("gitlab.com");
        assert_eq!(
            sentence,
            "To sign in to gitlab.com, pass a read_api token to prmarmot-cli auth login \
             --with-token on standard input, then choose Retry."
        );
        assert_eq!(setup, SetupStatus::NotAuthenticated(sentence.clone()));
        let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
        let words: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
        assert_eq!(words, sentence.split_whitespace().collect::<Vec<_>>());
        let title = crate::app::SHOTS_TITLE.with(|title| title.borrow().clone());
        assert_eq!(title, "Sign-in required");
        assert!(
            crate::app::SHOTS_RETRY.with(std::cell::Cell::get),
            "Retry offered"
        );
        assert!(!offered);
        assert_eq!(menu, Some(false));
        assert!(!board.press(Box::new(crate::app::OpenPr)));
        shoot(
            &mut board.cx,
            board.any,
            &format!("gitlab-before-connection-signed-out-{theme}"),
        );
        board.finish();
    }
}

#[test]
fn gitlab_open_mr_once_connected() {
    for theme in ["light", "dark"] {
        let mut board = boot(theme, "");
        let state = board.state.clone();
        settle(&mut board.cx, Duration::from_secs(30), |cx| {
            let board = state.read(cx);
            !board.rows.is_empty() && board.last_synced.is_some()
        });
        board.open_search();
        board.cx.run_until_parked();
        board.draw();
        let (setup, offered, menu) = board.offers();
        assert_eq!(setup, SetupStatus::Ready);
        assert!(offered, "connected: Open MR… is offered");
        assert_eq!(menu, Some(true));
        shoot(
            &mut board.cx,
            board.any,
            &format!("gitlab-connected-open-mr-{theme}"),
        );
        assert!(
            board.press(Box::new(crate::app::OpenPr)),
            "connected: ⌘O opens the sheet"
        );
        board.close_dialog();
        board.cx.run_until_parked();
        assert!(
            board.press(Box::new(crate::app::ShowShortcuts)),
            "the sheet"
        );
        board.draw();
        assert_gitlab_shortcuts();
        shoot(
            &mut board.cx,
            board.any,
            &format!("gitlab-connected-shortcuts-{theme}"),
        );
        board.finish();
    }
}
