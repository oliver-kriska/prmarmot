//! The signed-out screen of a Pushin or GitLab configuration. Pushin: a
//! missing token and a token Pushin refused (HTTP 401). GitLab: no usable
//! sign-in, and `glab` not signed in to the host. Each reads "Sign-in
//! required" with its own step, the commands without backticks. The screen
//! is set from the error the session would return; nothing reads a token
//! store or reaches a network. Light and dark at 1100×600:
//!
//!     cargo test -p prmarmot --features shots shots::pushin_setup -- --test-threads=1

use std::time::Duration;

use prmarmot_core::github::GhError;

use super::*;

fn signed_out(
    theme: &str,
    provider: prmarmot_local::config::ProviderKind,
    error: GhError,
    name: &str,
) -> PathBuf {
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
    assert!(!detail.contains('`'), "{detail}");
    cx.update_window(any, |_, window, cx| {
        root.update(cx, |app, cx| app.shots_boot_as(provider, window, cx));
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
    use prmarmot_local::config::ProviderKind::Pushin;
    let missing = GhError::Network(prmarmot_local::session::PUSHIN_NEEDS_TOKEN.into());
    for theme in ["light", "dark"] {
        assert!(signed_out(theme, Pushin, missing.clone(), "pushin-no-token").exists());
        assert!(signed_out(
            theme,
            Pushin,
            GhError::PushinTokenRejected,
            "pushin-token-rejected"
        )
        .exists());
    }
}

#[test]
fn gitlab_signed_out() {
    use prmarmot_local::config::ProviderKind::Gitlab;
    let glab = GhError::GlabNotAuthenticated("gitlab.example".into());
    for theme in ["light", "dark"] {
        assert!(signed_out(
            theme,
            Gitlab,
            GhError::GitlabNotAuthenticated,
            "gitlab-not-signed-in"
        )
        .exists());
        assert!(signed_out(theme, Gitlab, glab.clone(), "gitlab-glab-not-signed-in").exists());
    }
}
