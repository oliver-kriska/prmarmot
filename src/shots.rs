//! Windowless screenshots for eyes (hub 1240).
//!
//! GPUI's `HeadlessAppContext` runs the app on its test platform: windows
//! are plain structs, there is no NSApplication, no NSWindow, no Dock icon
//! and no activation. Text is shaped by CoreText (`AppleTextSystem`) and a
//! frame is drawn by the offscreen Metal renderer straight into a texture,
//! read back as a PNG. The views are the real ones, built by the same
//! `Boot` as `main`, with the kit's `Root`, our palette, look and assets.
//!
//! Data never leaves the machine: the board's `gh` is the offline demo
//! stand-in (`scripts/demo/gh`), and config and state live in a fresh
//! temporary directory, as `scripts/demo.sh` does. Nothing reads Oliver's
//! own config or state.
//!
//! What this does NOT prove: it is not the windowed app. Occlusion and
//! repaint, real scrolling, drag selection, focus rings under real key
//! events, VoiceOver and live timing stay hand checks. Draw times taken
//! here are not comparable with windowed figures.
//!
//! Run with `make shots`; PNGs go to `$PRMARMOT_SHOTS_DIR` (else the temp
//! directory). The tests assert state, never pixels.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, HeadlessAppContext};

/// Where the PNGs go.
fn out_dir() -> PathBuf {
    let dir = std::env::var_os("PRMARMOT_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("prmarmot-shots"));
    std::fs::create_dir_all(&dir).expect("shots directory");
    dir
}

/// A fresh config and state directory, the demo `gh` first on PATH, and
/// none of the caller's PR Marmot environment. Returns the directory.
fn isolate(config_toml: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!(
        "prmarmot-shots-home-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(home.join("prmarmot")).expect("config dir");
    std::fs::write(home.join("prmarmot/config.toml"), config_toml).expect("config");
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![demo];
    paths.extend(std::env::split_paths(&path));
    // SAFETY-adjacent: `make shots` runs these tests one at a time, and
    // nothing else in this process reads these variables meanwhile.
    std::env::set_var("PATH", std::env::join_paths(paths).expect("PATH"));
    std::env::set_var("XDG_CONFIG_HOME", &home);
    std::env::set_var("XDG_STATE_HOME", home.join("state"));
    std::env::set_var("PRMARMOT_DEMO_ATTENTION", "1");
    std::env::set_var("PRMARMOT_DEMO_NOTIFICATION_DENIED", "1");
    std::env::remove_var("PRMARMOT_TOKEN");
    for key in [
        "PRMARMOT_REPO",
        "PRMARMOT_REFRESH_SECS",
        "PRMARMOT_THEME",
        "PRMARMOT_ISSUE_PATTERN",
        "PRMARMOT_ISSUE_URL_TEMPLATE",
        "PRMARMOT_DEFAULT_REVIEWERS",
        "PRMARMOT_DEMO_UPDATE_AVAILABLE",
        "PRMARMOT_DEMO_GRAPHQL_DELAY",
    ] {
        std::env::remove_var(key);
    }
    home
}

/// The demo board's config, as `scripts/demo.sh` writes it (update
/// checks off: no network).
fn demo_config(theme: &str) -> String {
    format!(
        r#"repo = "demo-labs/atlas"
scope = "all"
repos = ["demo-labs/atlas", "demo-labs/mobile"]
pinned_repos = ["demo-labs/atlas", "demo-labs/mobile"]
refresh_secs = 300
theme = "{theme}"
colors = "classic"
skin = "classic"
view = "authored"
default_reviewers = ["alex", "sam"]
automatic_update_checks = false

[issue_link]
pattern = "DEMO-[0-9]+"
url_template = "https://example.com/issues/{{id}}"
"#
    )
}

/// A headless app: CoreText shaping, the offscreen Metal renderer, our
/// assets. Refuses to run on the main thread, where AppKit could be
/// reached; off it, every `MainThreadMarker` path in the app is a no-op.
fn headless() -> HeadlessAppContext {
    assert!(
        objc2::MainThreadMarker::new().is_none(),
        "shots must not run on the main thread"
    );
    let text = Arc::new(gpui_apple::AppleTextSystem::new());
    let cx = HeadlessAppContext::with_platform(text, Arc::new(crate::assets::Assets), || {
        Ok(Some(Box::new(
            gpui_apple::metal_renderer::MetalHeadlessRenderer::new()?,
        )))
    });
    cx.allow_parking();
    cx
}

/// Runs tasks until `done` holds or `limit` real time passes. The demo
/// `gh` is a subprocess, so a fetch can take real time.
fn settle(cx: &mut HeadlessAppContext, limit: Duration, done: impl Fn(&mut gpui::App) -> bool) {
    let start = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        if cx.update(|cx| done(cx)) || start.elapsed() > limit {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Draws the window's current frame and writes it as `<name>.png`.
fn shoot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) -> PathBuf {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        arena.clear(cx);
    })
    .expect("draw");
    let image = cx.capture_screenshot(window).expect("render to image");
    let path = out_dir().join(format!("{name}.png"));
    image.save(&path).expect("write png");
    eprintln!("shots: {}", path.display());
    path
}

/// The demo board in one appearance, as the app opens it.
fn board(theme: &str) -> PathBuf {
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
    let rows = cx.update(|cx| state.read(cx).rows.len());
    assert!(rows > 0, "the demo board loaded no rows");
    let path = shoot(&mut cx, window.into(), &format!("board-classic-{theme}"));
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn board_light_and_dark() {
    for theme in ["light", "dark"] {
        assert!(board(theme).exists());
    }
}
