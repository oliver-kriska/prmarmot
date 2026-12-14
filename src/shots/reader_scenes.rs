//! The diff reader's pictures on the fictional demo-labs/atlas#128
//! (scripts/demo/reader, hand-written; see make-atlas.py there), each in
//! the light and the dark theme at 1440×900 (hub 1539).
//!
//! `readme_reader` draws the README's two pictures, named as they are kept:
//!
//!     TZ=UTC PRMARMOT_SHOTS_DIR=assets/screenshots \
//!       cargo test -p prmarmot --features shots \
//!       shots::reader_scenes::readme_reader -- --test-threads=1
//!
//! The thread card shows its comment's time in the local zone, hence
//! `TZ`: the kept pictures are drawn in UTC.
//!
//! The other scenes (syntax colouring in Rust and Elixir, Open PR…, Load
//! remaining files, a comment's Markdown) draw into the usual shots directory with `make shots`.

use std::path::PathBuf;
use std::time::Duration;

use super::*;

const W: f32 = 1440.;
const H: f32 = 900.;
const THEMES: [&str; 2] = ["light", "dark"];

/// The fixture directory `name` under scripts/demo/reader.
fn atlas(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/demo/reader")
        .join(name)
}

fn scene(theme: &'static str, act: Act, name: String) -> Reader {
    Reader {
        theme,
        colors: "app",
        split: false,
        comments: crate::reader::Comments::Expanded,
        act,
        width: W,
        height: H,
        name,
    }
}

/// The README's name for a theme's picture: `reader.png`,
/// `reader-dark.png`.
fn readme_name(theme: &str) -> String {
    match theme {
        "light" => "reader".into(),
        other => format!("reader-{other}"),
    }
}

/// The README's "Reading changes" picture: the Files tree, a Rust file in
/// colour and an unresolved thread under its line, one file viewed.
#[test]
fn readme_reader() {
    for theme in THEMES {
        let act = Act::Tree(&[TreeOp::Jump("src/turns.rs")]);
        reader(scene(theme, act, readme_name(theme)), &atlas("atlas-128"));
    }
}

/// One shifted edit, two shifted edits, then two equally plausible
/// replacements. Only the first block should have word marks.
#[test]
fn shifted_word_marks() {
    let diff = "diff --git a/src/client.rs b/src/client.rs
index 1110010..1110011 100644
--- a/src/client.rs
+++ b/src/client.rs
@@ -1 +1,2 @@
-let timeout_ms = 1500;
+let retries = 3;
+let timeout_ms = 2000;
@@ -12,2 +13,3 @@
-let timeout_ms = 1500;
-let backoff_ms = 100;
+let retries = 3;
+let timeout_ms = 2000;
+let backoff_ms = 250;
@@ -24 +26,2 @@
-set_limit(10);
+set_limit(20);
+set_limit(30);
";
    let fixture = fixture_variant(
        &atlas("atlas-128"),
        "shifted-words",
        |pull| {
            pull["title"] = "Retry slow requests".into();
            pull["changed_files"] = 1.into();
            pull["additions"] = 7.into();
            pull["deletions"] = 4.into();
        },
        Some(diff),
    );
    std::fs::write(fixture.join("threads.json"), "[]").expect("threads");
    for (layout, split) in [("unified", false), ("split", true)] {
        let mut view = scene("light", Act::Nothing, format!("reader-shifted-{layout}"));
        view.split = split;
        reader(view, &fixture);
    }
    let _ = std::fs::remove_dir_all(fixture);
}

#[test]
fn reader_syntax_rust_and_elixir() {
    for theme in THEMES {
        let rust = Act::Tree(&[TreeOp::Jump("src/board/group.rs")]);
        reader(
            scene(theme, rust, format!("reader-syntax-rust-{theme}")),
            &atlas("atlas-128"),
        );
        let elixir = Act::Tree(&[TreeOp::Jump("lib/atlas/board.ex")]);
        reader(
            scene(theme, elixir, format!("reader-syntax-elixir-{theme}")),
            &atlas("atlas-128"),
        );
    }
}

/// A thread whose comments use what comment bodies use beyond plain
/// words (atlas-128-markdown): a template's HTML comment (not shown), raw
/// HTML read for what it means, bare addresses as links, a task list, an
/// alert, a table and a details block, closed.
#[test]
fn reader_comment_markdown() {
    for theme in THEMES {
        let act = Act::Open("src/turns.rs", &["PRRT_turns"]);
        reader(
            tall(scene(theme, act, format!("reader-markdown-{theme}"))),
            &atlas("atlas-128-markdown"),
        );
    }
}

/// The same thread with its details block opened, as a click on its
/// summary does (the second reply's third block).
#[test]
fn reader_comment_details_open() {
    for theme in THEMES {
        let act = Act::OpenDetails("src/turns.rs", &["PRRT_turns"], &["PRRT_turns-r1-2"]);
        reader(
            tall(scene(
                theme,
                act,
                format!("reader-markdown-details-{theme}"),
            )),
            &atlas("atlas-128-markdown"),
        );
    }
}

/// The same thread in a narrow window: the table's cells wrap inside
/// their columns rather than run past the card.
#[test]
fn reader_comment_markdown_narrow() {
    for theme in THEMES {
        let act = Act::OpenDetails("src/turns.rs", &["PRRT_turns"], &["PRRT_turns-r1-2"]);
        let scene = tall(scene(theme, act, format!("reader-markdown-narrow-{theme}")));
        reader(
            Reader {
                width: 900.,
                height: 1500.,
                ..scene
            },
            &atlas("atlas-128-markdown"),
        );
    }
}

/// Room for the whole Markdown thread under its line.
fn tall(scene: Reader) -> Reader {
    Reader {
        height: 1200.,
        ..scene
    }
}

/// Two lock files held back: the Load remaining files offer.
#[test]
fn reader_load_remaining() {
    for theme in THEMES {
        reader(
            scene(
                theme,
                Act::Nothing,
                format!("reader-load-remaining-{theme}"),
            ),
            &atlas("atlas-128-kept"),
        );
    }
}

/// Open PR… with the demo pull request's address typed in.
#[test]
fn reader_open_pr_sheet() {
    for theme in THEMES {
        let mut board = themed_board(&atlas("atlas-128"), theme);
        board.dispatch(Box::new(crate::app::OpenPr));
        let _ = board.sheet();
        board.type_and_read("https://github.com/demo-labs/atlas/pull/128");
        let window = board.window;
        let_time_pass(&mut board.cx, window, Duration::from_millis(400));
        shoot(&mut board.cx, window, &format!("reader-open-pr-{theme}"));
        board.finish();
    }
}

/// `open_pr_board_at` in `theme` at 1440×900, here so these scenes need
/// nothing changed in shots.rs.
fn themed_board(fixture: &Path, theme: &str) -> OpenPrBoard {
    let home = isolate(&demo_config(theme));
    let log = home.join("gh-reader.log");
    std::env::set_var("PRMARMOT_DEMO_READER", fixture);
    std::env::set_var("PRMARMOT_DEMO_GH_LOG", &log);
    std::env::remove_var("PRMARMOT_DEMO_READER_MISSING");
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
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
    let state = state.expect("board state");
    settle(&mut cx, Duration::from_secs(30), |cx| {
        let board = state.read(cx);
        !board.rows.is_empty() && board.last_synced.is_some()
    });
    OpenPrBoard {
        cx,
        window: window.into(),
        state,
        home,
        log,
    }
}
