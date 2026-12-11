//! The same failure states on the default host (GitHub, through the demo
//! `gh`) and on GitLab (through the whole-path fixture and its `glab`
//! stand-in), for the owner to rule on:
//!
//! - a 401 for one request while the board is up;
//! - a repository or project the account cannot read;
//! - a failed first load, and what the table's undrawn empty sentence holds
//!   until a load succeeds.
//!
//! The GitHub board runs the demo `gh` behind a wrapper this scene writes
//! into its own temporary `bin`: the wrapper logs every call, answers a 401
//! or a missing repository when asked, and hands everything else to
//! `scripts/demo/gh`, which fails closed on anything it does not know. PATH
//! holds that `bin` and the system directories only, after asserting none of
//! them has a `gh`, and the token store is the file under the temporary
//! home, so neither the real `gh` nor the keychain is reached.
//!
//! `make shots` runs these; the pictures land in `$TMPDIR/prmarmot-shots`.

use std::path::Path;
use std::time::Duration;

use prmarmot_core::board::Mode;

use super::gitlab_whole_path::{self as path, Board, Fixture, Via};
use super::*;
use crate::state::SetupStatus;

const SYSTEM: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
const SECRET: &str = "demo-labs/secret";
/// A missing repository whose sentence fits the header's status box.
const SHORT: &str = "d/x";

/// The GitHub board's `gh`: the demo stand-in, with a 401 and a missing
/// repository it can be asked for.
fn wrapper(home: &Path) -> String {
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/gh");
    format!(
        r##"#!/usr/bin/python3
import json, os, sys
DEMO = {demo:?}
HOME = {home:?}
args = sys.argv[1:]
with open(os.path.join(HOME, "gh-calls.log"), "a") as log:
    log.write(" ".join(a for a in args if not a.startswith("query="))[:300] + "\n")
graphql = args[:2] == ["api", "graphql"]
refuse = os.path.join(HOME, "refuse-next-graphql")
if graphql and os.path.exists(refuse):
    os.remove(refuse)
    sys.stderr.write("gh: Bad credentials (HTTP 401)\n")
    sys.exit(1)
if graphql and ("scopeName=secret" in args or "scopeName=x" in args):
    sys.stdout.write(json.dumps({{"data": {{"scopeRepository": None}}, "errors": [
        {{"type": "NOT_FOUND", "path": ["scopeRepository"],
          "message": "Could not resolve to a Repository."}}]}}))
    sys.stderr.write("gh: Could not resolve to a Repository.\n")
    sys.exit(1)
os.execv(DEMO, [DEMO] + args)
"##,
        demo = demo.display().to_string(),
        home = home.display().to_string(),
    )
}

/// A GitHub board on `repo` through the wrapped demo `gh`.
fn github(theme: &str, repo: &str, before: impl FnOnce(&Path)) -> Board {
    let home = isolate(&format!(
        r#"repo = "{repo}"
refresh_secs = 300
theme = "{theme}"
colors = "classic"
skin = "classic"
view = "authored"
automatic_update_checks = false

[auth]
store = "file"
"#
    ));
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    {
        use std::os::unix::fs::PermissionsExt as _;
        let script = bin.join("gh");
        std::fs::write(&script, wrapper(&home)).expect("wrapper");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
    }
    for dir in SYSTEM {
        assert!(!Path::new(dir).join("gh").exists(), "a gh in {dir}");
    }
    let mut paths = vec![bin];
    paths.extend(SYSTEM.iter().map(PathBuf::from));
    std::env::set_var("PATH", std::env::join_paths(paths).expect("PATH"));
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    for key in [
        "PRMARMOT_HOST",
        "PRMARMOT_AUTH",
        "PRMARMOT_GITLAB_TOKEN",
        "PRMARMOT_PUSHIN_TOKEN",
        "GH_HOST",
        "GH_TOKEN",
        "GITHUB_TOKEN",
    ] {
        std::env::remove_var(key);
    }
    before(&home);
    path::open_board(home, |settings| {
        assert_eq!(
            settings.provider,
            prmarmot_local::config::ProviderKind::Github
        );
        assert_eq!(
            settings.store,
            prmarmot_local::auth::StoreKind::File,
            "never the keychain"
        );
    })
}

/// What a person sees: the header's counts line, its status, the centred
/// body, whether Details can be pressed, and the table's empty sentence
/// (drawn or not).
#[derive(Debug)]
struct Seen {
    setup: SetupStatus,
    counts: Option<String>,
    status: Option<String>,
    body: &'static str,
    details_enabled: bool,
    empty: String,
    /// The table is mounted only for a loaded board (`src/app.rs`, the
    /// body's `BodyState::Loaded` arm); every other body draws instead of it.
    table_drawn: bool,
}

fn seen(board: &mut Board) -> Seen {
    use gpui_component::table::TableDelegate as _;
    board.draw();
    let state = board.state.clone();
    let table = board.table.clone();
    let (setup, body, visible, empty) = board.cx.update(|cx| {
        let s = state.read(cx);
        let body = if s.setup != SetupStatus::Ready {
            "setup"
        } else if s.last_synced.is_some() || s.showing_preview() {
            "table"
        } else if s.pause_text().is_some() {
            "paused"
        } else if s.error_text().is_some() {
            "failed"
        } else {
            "loading"
        };
        let delegate = table.read(cx).delegate();
        (
            s.setup.clone(),
            body,
            delegate.rows_count(cx),
            delegate.shots_empty().0,
        )
    });
    Seen {
        setup,
        counts: crate::app::chrome::SHOTS_HEADER.with(|slot| slot.borrow().clone().map(|(t, _)| t)),
        status: crate::app::chrome::SHOTS_STATUS.with(|slot| slot.borrow().clone()),
        body,
        details_enabled: visible > 0,
        empty,
        table_drawn: body == "table",
    }
}

fn wait(board: &mut Board, done: impl Fn(&crate::state::AppState) -> bool) {
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        done(state.read(cx))
    });
    for _ in 0..5 {
        board.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// What the failed body's Retry button does.
fn retry(board: &mut Board) {
    let state = board.state.clone();
    board
        .cx
        .update(|cx| state.update(cx, |state, cx| state.refresh(cx)));
    board.cx.run_until_parked();
}

fn calls(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("gh-calls.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn github_failures(theme: &str) {
    // Before any connection: the demo `gh` is not signed in and there is
    // no token, so the board never connects. The default host still offers
    // everything, as it did before offers followed the configured provider.
    let mut board = github(theme, "demo-labs/atlas", |home| {
        std::fs::write(home.join("unauthenticated"), "").expect("marker");
    });
    let setup = board.connected();
    let me = board.cx.update(|cx| board.state.read(cx).me.clone());
    println!("shots: github before connecting {setup:?}");
    assert_eq!(me, None);
    assert_ne!(setup, SetupStatus::Ready);
    assert_eq!(path::offers(&mut board), crate::app::chrome::Offers::ALL);
    // Its sign-in detail is one text, never laid out word by word.
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    board.draw();
    let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
    assert!(words.is_empty(), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-github-signed-out-{theme}"),
    );
    board.finish();

    // (a) A 401 for one request while the board is up.
    let mut board = github(theme, "demo-labs/atlas", |_| {});
    board.loaded(Mode::Authored);
    let before = seen(&mut board);
    println!("shots: github up {before:?}");
    assert_eq!(
        (before.setup.clone(), before.body),
        (SetupStatus::Ready, "table")
    );
    std::fs::write(board.home.join("refuse-next-graphql"), "").expect("marker");
    let _ = board.act(Box::new(crate::app::RefreshBoard));
    wait(&mut board, |s| s.setup != SetupStatus::Ready);
    let after = seen(&mut board);
    println!("shots: github 401 while up {after:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-github-401-{theme}"),
    );
    assert!(
        matches!(after.setup, SetupStatus::NotAuthenticated(_)),
        "{after:?}"
    );
    assert_eq!(after.body, "setup");
    // What the owner is asked about: the old board's counts stay up.
    assert_eq!(
        after.counts, before.counts,
        "the header keeps the old counts"
    );
    assert!(after.details_enabled, "Details stays enabled");
    assert!(!after.table_drawn);
    board.finish();

    // (b) A repository the account cannot read.
    let mut board = github(theme, SECRET, |_| {});
    wait(&mut board, |s| s.error.is_some() && !s.syncing());
    let missing = seen(&mut board);
    println!("shots: github not found {missing:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-github-not-found-{theme}"),
    );
    let error = board.cx.update(|cx| board.state.read(cx).error.clone());
    assert_eq!(
        error.as_deref(),
        Some("repository demo-labs/secret not found, or the gh account can't access it")
    );
    assert_eq!(missing.body, "failed");
    // The status line keeps the whole error when it fits in its box (28 %
    // of the window), else the short form: this sentence does not fit.
    assert_eq!(
        missing.status.as_deref(),
        Some(prmarmot_core::status::REFRESH_FAILED_SHORT)
    );
    board.finish();
    // A shorter name fits, and then the same error is drawn twice.
    let mut board = github(theme, SHORT, |_| {});
    wait(&mut board, |s| s.error.is_some() && !s.syncing());
    let short = seen(&mut board);
    println!("shots: github not found, short name {short:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-github-not-found-short-{theme}"),
    );
    let error = board.cx.update(|cx| board.state.read(cx).error.clone());
    assert_eq!(
        error.as_deref(),
        Some("repository d/x not found, or the gh account can't access it")
    );
    assert_eq!(short.body, "failed");
    assert_eq!(
        short.status, error,
        "the header and the centre say the same"
    );
    board.finish();

    // (c) A failed first load: the table is not mounted, and its empty
    // sentence is the default host's own until a load succeeds.
    let mut board = github(theme, "demo-labs/atlas", |home| {
        std::fs::write(home.join("fail-next-graphql"), "").expect("marker");
    });
    wait(&mut board, |s| s.error.is_some() && !s.syncing());
    let failed = seen(&mut board);
    println!("shots: github first load failed {failed:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-github-first-load-{theme}"),
    );
    assert_eq!(failed.body, "failed");
    assert!(!failed.table_drawn);
    assert_eq!(failed.empty, "You have no open PRs");
    retry(&mut board);
    board.loaded(Mode::Authored);
    let retried = seen(&mut board);
    println!("shots: github first load retried {retried:?}");
    assert_eq!(retried.body, "table");
    assert!(retried.table_drawn);
    assert!(calls(&board.home)
        .iter()
        .all(|call| call.starts_with("api ") || call.starts_with("auth token")));
    board.finish();
}

fn gitlab_failures(theme: &str) {
    // (c) on GitLab: a failed first load, then a retry that loads.
    let fixture = Fixture::start(Via::Glab);
    fixture.control().fail_authored = true;
    let mut board = path::boot(theme, &fixture);
    wait(&mut board, |s| s.error.is_some() && !s.syncing());
    let failed = seen(&mut board);
    println!("shots: gitlab first load failed {failed:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("provider-failures-gitlab-first-load-{theme}"),
    );
    assert_eq!(failed.body, "failed");
    assert!(
        !failed.table_drawn,
        "the empty sentence is neither drawn nor in the tree"
    );
    let undrawn = failed.empty.clone();
    retry(&mut board);
    board.loaded(Mode::Authored);
    let loaded = seen(&mut board);
    println!("shots: gitlab first load retried {loaded:?} (undrawn before: {undrawn:?})");
    assert_eq!(loaded.body, "table");
    assert!(loaded.table_drawn);
    // By the first frame the table is mounted, it holds this provider's noun.
    assert!(loaded.empty.contains("MRs"), "{:?}", loaded.empty);
    assert!(fixture.seen().iter().all(|s| s.fault.is_none()));
    board.finish();
    fixture.stop();
}

/// A watched merge request whose read GitLab fails inside a refresh: the
/// board loads, and the app keeps that watch's last state (no "unavailable"
/// notice can follow, since nothing about it changed). The next refresh
/// reads it again. Before, the whole refresh failed.
fn gitlab_watched_read_left_out() {
    use prmarmot_local::attention_state::TrackedStatus;
    let fixture = Fixture::start(Via::Glab);
    let mut board = path::boot("light", &fixture);
    board.loaded(Mode::Authored);
    wait(&mut board, |s| s.attention.is_some());
    let state = board.state.clone();
    let id = board.cx.update(|cx| {
        state.update(cx, |state, cx| {
            let row = state.rows.first().expect("a loaded row").clone();
            state.toggle_watch(&row, cx).expect("watching");
            // A last state GitLab would not give now: a refresh that read
            // the merge request would say open.
            let attention = state
                .attention
                .as_mut()
                .map(std::sync::Arc::make_mut)
                .unwrap();
            attention.apply_tracked_status(&row.id, TrackedStatus::Closed);
            row.id
        })
    });
    let watch_status = |board: &mut Board| {
        let state = board.state.clone();
        let id = id.clone();
        board.cx.update(|cx| {
            let s = state.read(cx);
            let watch = s.attention.as_ref().unwrap().watch(&id).cloned();
            (watch.map(|w| w.status), s.tracked_loaded, s.error.clone())
        })
    };
    let tracked = |fixture: &Fixture| {
        fixture
            .api()
            .into_iter()
            .filter(|s| s.what == "query GitlabTracked")
            .map(|s| s.status)
            .collect::<Vec<_>>()
    };
    let before = tracked(&fixture).len();

    fixture.control().fail_tracked = true;
    retry(&mut board);
    wait(&mut board, |s| !s.syncing());
    let (status, loaded, error) = watch_status(&mut board);
    let asked = tracked(&fixture);
    println!("shots: gitlab watched read refused {status:?} loaded {loaded} {asked:?}");
    assert_eq!(asked[before..], [500], "one watched read, refused");
    assert_eq!(error, None, "the refresh loads");
    assert_eq!(
        status,
        Some(TrackedStatus::Closed),
        "the last state is kept"
    );
    assert_eq!(loaded, 0);

    retry(&mut board);
    wait(&mut board, |s| !s.syncing());
    let (status, loaded, error) = watch_status(&mut board);
    println!("shots: gitlab watched read again {status:?} loaded {loaded}");
    assert_eq!(tracked(&fixture)[before + 1..], [200]);
    assert_eq!(error, None);
    assert_eq!(status, Some(TrackedStatus::Open), "read again, and open");
    assert_eq!(loaded, 1);
    assert!(fixture.seen().iter().all(|s| s.fault.is_none()));
    board.finish();
    fixture.stop();
}

#[test]
fn a_watched_read_gitlab_fails_is_left_out_of_the_apps_refresh() {
    gitlab_watched_read_left_out();
}

#[test]
fn provider_failure_states() {
    for theme in ["light", "dark"] {
        github_failures(theme);
        gitlab_failures(theme);
    }
}
