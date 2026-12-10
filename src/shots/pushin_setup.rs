//! Pushin's signed-out screen: a missing token and a token Pushin refused
//! (HTTP 401) both read "Sign-in required", each with its own step. The
//! screen is set from the error the session would return; nothing reads a
//! token store or reaches a network. Light and dark at 1100×600:
//!
//!     cargo test -p prmarmot --features shots shots::pushin_setup -- --test-threads=1

use std::time::Duration;

use prmarmot_core::github::GhError;

use super::*;

fn signed_out(theme: &str, error: GhError, name: &str) -> PathBuf {
    let home = isolate(&demo_config(theme));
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
        .open_window(size(px(1100.), px(600.)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
    settle(&mut cx, Duration::from_secs(30), |cx| {
        state.read(cx).last_synced.is_some()
    });
    let any: AnyWindowHandle = window.into();
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let detail = crate::state::signed_out(&error).expect("a sign-in problem");
    cx.update_window(any, |_, window, cx| {
        root.update(cx, |app, cx| {
            app.shots_set_provider(prmarmot_local::config::ProviderKind::Pushin, cx)
        });
        state.update(cx, |state, cx| {
            state.setup = crate::state::SetupStatus::NotAuthenticated(detail);
            cx.notify();
        });
        window.refresh();
    })
    .expect("sign out");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    let path = shoot(&mut cx, any, &format!("{name}-{theme}"));
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn pushin_signed_out() {
    let missing = GhError::Network(prmarmot_local::session::PUSHIN_NEEDS_TOKEN.into());
    for theme in ["light", "dark"] {
        assert!(signed_out(theme, missing.clone(), "pushin-no-token").exists());
        assert!(signed_out(theme, GhError::PushinTokenRejected, "pushin-token-rejected").exists());
    }
}
