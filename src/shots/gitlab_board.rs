//! The board in GitLab's words, from the offline demo data: the stacks demo
//! board read through a GitLab provider, so its headers and Details say what
//! a GitLab board says. Nothing runs `glab` or reaches a network. Light and
//! dark at 1440×800, into the usual shots directory:
//!
//!     cargo test -p prmarmot --features shots shots::gitlab_board -- --test-threads=1

use std::sync::Arc;
use std::time::Duration;

use gpui::Entity;
use gpui_component::table::TableState;
use prmarmot_core::github::{GhError, GithubTransport, Headers, TextBody};
use prmarmot_core::gitlab::GitlabProvider;

use super::*;

/// A GitLab transport that answers one read, the description of the merge
/// request Details is opened on: the scenes otherwise only draw rows that
/// are already loaded.
struct Offline;

impl GithubTransport for Offline {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("offline demo".into()))
    }

    fn rest_text(
        &self,
        path: &str,
        _: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        if path == "projects/demo-labs%2Fstacks/merge_requests/541" {
            let mr = serde_json::json!({
                "iid": 541, "description": STACK_WORDS, "updated_at": "2026-12-10T10:00:00.000Z",
            });
            return Ok((TextBody::Complete(mr.to_string()), Vec::new()));
        }
        Err(GhError::Network("offline demo".into()))
    }
}

/// !541's description, as Details shows it.
const STACK_WORDS: &str = "The first layer: the store alone, with nothing reading it yet.";

/// The stacks demo's Review queue on a GitLab board, the lower layer of a
/// native stack selected with Details open: the stack header and Details
/// name the stack from its first merge request ("Stack from !541"), not
/// with an issue's `#`.
fn stack_header(theme: &str) -> PathBuf {
    let config = demo_config(theme)
        .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/stacks\"")
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", "view = \"review\"");
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_STACKS", "1");
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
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
    settle(&mut cx, Duration::from_secs(30), |cx| {
        let board = state.read(cx);
        !board.rows.is_empty() && board.last_synced.is_some()
    });
    let any: AnyWindowHandle = window.into();
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let headers = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| table.read(cx).delegate().shots_header_labels())
    };
    let github = headers(&mut cx);
    assert!(
        github.iter().any(|label| label.starts_with("Stack #")),
        "{github:?}"
    );
    // The same rows on a GitLab board.
    let provider: Arc<dyn prmarmot_core::provider::Provider> =
        Arc::new(GitlabProvider::new(Arc::new(Offline)));
    cx.update(|cx| state.update(cx, |state, _| state.transport = provider));
    cx.update_window(any, |_, window, cx| {
        root.update(cx, |app, cx| {
            app.shots_boot_as(prmarmot_local::config::ProviderKind::Gitlab, window, cx);
            app.shots_search("", window, cx)
        })
    })
    .expect("lay out again");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    let gitlab = headers(&mut cx);
    let stacks: Vec<&String> = gitlab
        .iter()
        .filter(|label| label.starts_with("Stack"))
        .collect();
    assert!(!stacks.is_empty(), "{gitlab:?}");
    assert!(
        stacks.iter().all(|label| label.starts_with("Stack from !")),
        "{gitlab:?}"
    );
    let expected: Vec<String> = github
        .iter()
        .map(|label| {
            label.replacen("Stack #", "Stack from !", 1).replacen(
                "Branch tree #",
                "Branch tree !",
                1,
            )
        })
        .collect();
    assert_eq!(gitlab, expected, "only the request signs change");
    let lower = cx.update(|cx| {
        state
            .read(cx)
            .rows
            .iter()
            .find(|row| row.number == 541)
            .map(|row| row.id.clone())
            .expect("#541 is loaded")
    });
    cx.update_window(any, |_, _, cx| {
        table.update(cx, |table, cx| {
            let ix = table
                .delegate()
                .display_index_of_id(&lower)
                .expect("#541 is drawn");
            table.set_selected_row(ix, cx);
            cx.notify();
        });
        root.update(cx, |app, cx| app.shots_open_details(cx));
    })
    .expect("select");
    settle(&mut cx, Duration::from_secs(5), |cx| {
        use prmarmot_core::reader::description::Shown;
        let shown = root.read(cx).shots_description(&lower, cx);
        matches!(shown, Shown::Ready(found) if found.body == STACK_WORDS)
    });
    cx.update_window(any, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        arena.clear(cx);
        root.update(cx, |app, cx| app.shots_details_to_bottom(cx));
    })
    .expect("scroll details");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    let path = shoot(&mut cx, any, &format!("gitlab-stack-header-{theme}"));
    std::env::remove_var("PRMARMOT_DEMO_STACKS");
    std::env::remove_var("PRMARMOT_DEMO_NOW");
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn gitlab_stack_header() {
    for theme in ["light", "dark"] {
        assert!(stack_header(theme).exists());
    }
}

/// Boots the demo board from `config`, waits for its first sync, then
/// reads it through a GitLab provider, as a GitLab configuration would.
fn gitlab_board(
    config: &str,
    width: f32,
) -> (
    HeadlessAppContext,
    AnyWindowHandle,
    Entity<TableState<crate::table::BoardTableDelegate>>,
    PathBuf,
) {
    let home = isolate(config);
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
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
        .open_window(size(px(width), px(800.)), |window, cx| {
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
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let provider: Arc<dyn prmarmot_core::provider::Provider> =
        Arc::new(GitlabProvider::new(Arc::new(Offline)));
    cx.update(|cx| state.update(cx, |state, _| state.transport = provider));
    cx.update_window(any, |_, window, cx| {
        root.update(cx, |app, cx| {
            app.shots_boot_as(prmarmot_local::config::ProviderKind::Gitlab, window, cx);
            app.shots_search("", window, cx)
        })
    })
    .expect("lay out again");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    // The demo clock stays pinned until the caller has its picture: the
    // board's ages are drawn against it (`table::board_now`).
    (cx, any, table, home)
}

/// One project's Review queue with nothing in it, on a GitLab board: the
/// sentence and the button name a project, as the picker does.
fn empty_project(theme: &str) -> PathBuf {
    let config = demo_config(theme)
        .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/quiet\"")
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", "view = \"review\"");
    let (mut cx, any, table, home) = gitlab_board(&config, 1100.);
    let (text, label) = cx.update(|cx| table.read(cx).delegate().shots_empty());
    assert!(text.contains("open MR"), "{text}");
    assert_eq!(label, Some("Show all projects"));
    let path = shoot(&mut cx, any, &format!("gitlab-empty-project-{theme}"));
    std::env::remove_var("PRMARMOT_DEMO_NOW");
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn gitlab_empty_project() {
    for theme in ["light", "dark"] {
        assert!(empty_project(theme).exists());
    }
}

/// My MRs across every project on a GitLab board: the request column says
/// MR and the repository column says Project.
fn all_projects(theme: &str) -> PathBuf {
    let (mut cx, any, table, home) = gitlab_board(&demo_config(theme), 1440.);
    let names = cx.update(|cx| table.read(cx).delegate().shots_column_names(cx));
    assert!(names.iter().any(|name| name == "Project"), "{names:?}");
    assert!(names.iter().any(|name| name == "MR"), "{names:?}");
    assert!(
        !names.iter().any(|name| name == "Repo" || name == "PR"),
        "{names:?}"
    );
    // A row's menu reads its changes and its description here.
    let menu: Vec<String> = cx.update(|cx| {
        let delegate = table.read(cx).delegate();
        let ix = delegate.shots_pr_rows()[0];
        let row = delegate.row(ix).expect("a merge request").clone();
        delegate
            .row_actions(&row)
            .0
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    });
    assert!(menu.iter().any(|l| l == "Read changes"), "{menu:?}");
    assert!(
        menu.iter()
            .any(|l| l == prmarmot_core::reader::description::READ_OVERVIEW),
        "{menu:?}"
    );
    // Ages are drawn against the demo clock, not the day the scene runs.
    assert_eq!(
        crate::table::board_now(),
        chrono::DateTime::parse_from_rfc3339("2026-12-10T12:00:00Z").unwrap()
    );
    let path = shoot(&mut cx, any, &format!("gitlab-all-projects-{theme}"));
    std::env::remove_var("PRMARMOT_DEMO_NOW");
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn gitlab_all_projects() {
    for theme in ["light", "dark"] {
        assert!(all_projects(theme).exists());
    }
}

/// The sign-in on a GitLab configuration whose host is
/// `gitlab.example`: the token step's empty field suggests "Personal
/// access token"; the host step keeps the configured host as its value,
/// and once emptied suggests gitlab.com.
fn sign_in(theme: &str, token: bool) -> PathBuf {
    let config = format!(
        "{}provider = \"gitlab\"\nhost = \"gitlab.example\"\n",
        demo_config(theme)
    );
    let home = isolate(&config);
    let (file, _) = crate::config::ConfigWarnings::load();
    let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    assert_eq!(
        settings.provider,
        prmarmot_local::config::ProviderKind::Gitlab
    );
    assert_eq!(settings.store, prmarmot_local::auth::StoreKind::File);
    let look = crate::skin::Look::from_file(&file);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(look);
    });
    let pref = crate::theme::ThemePref::resolve(Some(theme));
    let mut view = None;
    let window = cx
        .open_window(size(px(900.), px(420.)), |window, cx| {
            pref.apply(window, cx);
            let onboarding =
                cx.new(|cx| crate::onboarding::OnboardingView::new(settings, window, cx));
            view = Some(onboarding.clone());
            cx.new(|cx| gpui_component::Root::new(onboarding, window, cx))
        })
        .expect("headless window");
    let view = view.expect("sign-in");
    let any: AnyWindowHandle = window.into();
    let host = cx
        .update_window(any, |_, window, cx| {
            view.update(cx, |view, cx| view.shots_show(token, !token, window, cx))
        })
        .expect("step");
    assert_eq!(host, "gitlab.example", "the configured host is the value");
    for _ in 0..3 {
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        cx.run_until_parked();
    }
    let step = if token { "token" } else { "host" };
    let path = shoot(&mut cx, any, &format!("gitlab-sign-in-{step}-{theme}"));
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn gitlab_sign_in_placeholders() {
    for theme in ["light", "dark"] {
        for token in [true, false] {
            assert!(sign_in(theme, token).exists());
        }
    }
}
