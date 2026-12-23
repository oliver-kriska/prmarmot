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
//! directory). The tests assert state, never pixels. The scenes set
//! process environment variables (`PATH`, `XDG_CONFIG_HOME`), so they must
//! run one at a time: `make shots` passes `--test-threads=1`, and a bare
//! `cargo test --features shots` has to as well.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, AppContext as _, HeadlessAppContext};

mod disconnect;
mod gitlab_board;
mod gitlab_connecting;
mod gitlab_picker;
mod gitlab_reader;
mod gitlab_whole_path;
mod languages;
mod more_lines;
mod more_menu;
mod overview;
mod picker_headings;
mod polish;
mod provider_failures;
mod pushin_board;
mod pushin_setup;
mod reader_scenes;
mod reading_settings;
mod reuse_all_open;
mod review_host_port;
mod row_menu;
mod saved_filters;
mod shortcuts_sheet;
mod tree_follow;

/// Five digits like the fixture's ephemeral port, for display only. No
/// listener binds this address and no request uses it.
const PICTURE_HOST: &str = "127.0.0.1:41234";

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
/// Panics unless the config keeps its token store in that directory.
/// The moment every scene's clock reads, unless the scene pins its own.
pub(crate) const SHOTS_NOW: &str = "2026-12-10T12:00:00Z";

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
    // One clock and one zone for every picture, on any machine and any
    // day: the demo's own clock (the board's ages, the demo `gh`'s
    // timestamps), and times of day in UTC. A scene may pin another after
    // this.
    std::env::set_var("PRMARMOT_DEMO_NOW", SHOTS_NOW);
    std::env::set_var("TZ", "UTC");
    std::env::remove_var("PRMARMOT_TOKEN");
    // Never a real `glab` from a standard install location, and the sign-in
    // check's usual wait: a scene that wants either sets it after this.
    prmarmot_core::gitlab::http::set_glab_lookup_for_scenes(Some(Vec::new()), None);
    for key in [
        "PRMARMOT_REPO",
        "PRMARMOT_REFRESH_SECS",
        "PRMARMOT_THEME",
        "PRMARMOT_ISSUE_PATTERN",
        "PRMARMOT_ISSUE_URL_TEMPLATE",
        "PRMARMOT_DEFAULT_REVIEWERS",
        "PRMARMOT_DEMO_UPDATE_AVAILABLE",
        "PRMARMOT_DEMO_GRAPHQL_DELAY",
        "PRMARMOT_DEMO_ALL_OPEN_COUNT",
    ] {
        std::env::remove_var(key);
    }
    // Every scene's token store is the file under this home, never this
    // machine's, checked before anything can open it.
    let (file, _) = crate::config::ConfigWarnings::load();
    let store = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new()).store;
    assert_eq!(
        store,
        prmarmot_local::auth::StoreKind::File,
        "a scene config must set [auth] store = \"file\""
    );
    home
}

/// The demo board's config, as `scripts/demo.sh` writes it (update
/// checks off: no network), with its token store in the scene's temporary
/// home rather than this machine's. `[auth]` is the last table, so a scene
/// adds its own sign-in lines by appending them.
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

[auth]
store = "file"
"#
    )
}

/// The demo config resolves its token store to the file under the scene's
/// temporary home, so no scene reads a token stored on this machine. Only
/// parses the config: it opens no window and reads no store.
#[test]
fn demo_scenes_keep_their_token_store_in_the_temp_home() {
    for theme in ["light", "dark"] {
        let home = isolate(&demo_config(theme));
        let (file, warnings) = crate::config::ConfigWarnings::load();
        assert!(warnings.values.is_empty(), "{:?}", warnings.values);
        let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
        assert_eq!(settings.store, prmarmot_local::auth::StoreKind::File);
        let _ = std::fs::remove_dir_all(home);
    }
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

/// Real time for an animation (a dialog's fade-in, a scroll's settle),
/// redrawing as it goes: `settle` with nothing to wait for returns at once.
fn let_time_pass(cx: &mut HeadlessAppContext, window: AnyWindowHandle, time: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < time {
        cx.update_window(window, |_, window, _| window.refresh())
            .expect("refresh");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Hub 1318, the probe's own reading of a painted frame: of the headers
/// whose name can be read (at least half of each shown), the one nearest
/// the pane's top; the later painted (the pinned copy, painted over the
/// rows) on a tie. `headers` holds each painted instance as path, top,
/// height, visible top, visible bottom.
fn painted_top(headers: &[crate::reader::ShotHeader]) -> Option<String> {
    let mut readable: Vec<(usize, &crate::reader::ShotHeader)> = headers
        .iter()
        .enumerate()
        .filter(|(_, h)| h.4 - h.3 > 0. && 2. * (h.4 - h.3) >= h.2)
        .collect();
    readable.sort_by(|a, b| a.1 .3.total_cmp(&b.1 .3).then(b.0.cmp(&a.0)));
    readable.first().map(|(_, h)| h.0.clone())
}

/// Draws the window's current frame and writes it as `<name>.png`.
fn shoot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) -> PathBuf {
    cx.update_window(window, |_, window, cx| {
        // The scrollbar checks real time, not the test clock. Draw just this
        // frame at rest, leaving hovered, dragged and always-on thumbs alone.
        let scrollbar = &mut gpui_base::Theme::global_mut(cx).scrollbar;
        let motion = scrollbar.motion().with_idle(Duration::ZERO);
        let saved = std::mem::replace(scrollbar, scrollbar.clone().with_motion(motion));
        window.refresh();
        let arena = window.draw(cx);
        arena.clear(cx);
        gpui_base::Theme::global_mut(cx).scrollbar = saved;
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
    board_scene(&BoardScene {
        theme,
        skin: "classic",
        width: 1440.,
        select: None,
        hover: None,
        reading: None,
        waiting: false,
        name: format!("board-classic-{theme}"),
        then: Then::Nothing,
    })
}

/// One board frame: which row is selected and which is under the pointer,
/// by their place among the PR rows.
struct BoardScene<'a> {
    theme: &'a str,
    skin: &'a str,
    width: f32,
    select: Option<usize>,
    hover: Option<usize>,
    /// The row with a saved reading place.
    reading: Option<usize>,
    /// All open on the demo's waiting rows alone (hub 1345).
    waiting: bool,
    name: String,
    /// What happens before the picture (hub 1364).
    then: Then,
}

/// A board scene's last step before the picture.
#[derive(Clone, Copy, Default)]
enum Then {
    #[default]
    Nothing,
    CheckTitles(&'static [u64]),
    Details {
        two_line: bool,
    },
    /// Several PRs selected, by their place among the PR rows.
    Select(&'static [usize]),
    /// The shortcut sheet open over the board.
    Sheet,
    /// The selected PR's changes open, then the sheet: the reader's section
    /// comes first while reading.
    ReaderSheet,
    /// Done reading from the saved-place row's menu: the board's notice is
    /// drawn (`{name}-notice`), then its Undo is pressed.
    DoneReading,
}

fn board_scene(scene: &BoardScene) -> PathBuf {
    board_scene_in(scene, demo_config(scene.theme))
}

fn board_scene_in(scene: &BoardScene, config: String) -> PathBuf {
    let mut config = config.replace("skin = \"classic\"", &format!("skin = \"{}\"", scene.skin));
    if scene.waiting {
        config = config
            .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/waiting\"")
            .replace("scope = \"all\"", "scope = \"repo\"")
            .replace("view = \"authored\"", "view = \"all\"");
    }
    let home = isolate(&config);
    if scene.waiting {
        std::env::set_var("PRMARMOT_DEMO_WAITING", "1");
        // Every row in view, none snoozed or marked by the demo's seed.
        std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    } else {
        std::env::remove_var("PRMARMOT_DEMO_WAITING");
    }
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
    });
    let mut state = None;
    let height = if matches!(scene.then, Then::Details { .. }) {
        560.
    } else {
        800.
    };
    let window = cx
        .open_window(size(px(scene.width), px(height)), |window, cx| {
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
    let any: gpui::AnyWindowHandle = window.into();
    if let Some(n) = scene.reading {
        // A saved place through the places store, as a reader leaves one.
        let table = crate::table::SHOTS_TABLE
            .with(|slot| slot.borrow().clone())
            .and_then(|weak| weak.upgrade())
            .expect("the board's table");
        let id = cx.update(|cx| table.read(cx).delegate().shots_pr_id(n));
        cx.update(|cx| {
            state.update(cx, |board, cx| {
                let row = board
                    .rows
                    .iter()
                    .find(|row| row.id == id)
                    .expect("the row on display")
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
                    anchor: crate::reader::places::header_anchor("src/retry.rs"),
                    threads_visit_cutoff: None,
                    viewed: Vec::new(),
                    unviewed: Vec::new(),
                    finished_at: None,
                };
                board.save_place(&account, place, cx);
            })
        });
        assert!(
            cx.update(|cx| state.read(cx).place(&id).is_some()),
            "the place was not saved"
        );
        settle(&mut cx, Duration::from_secs(5), |_| true);
    }
    if scene.select.is_some() || scene.hover.is_some() {
        let table = crate::table::SHOTS_TABLE
            .with(|slot| slot.borrow().clone())
            .and_then(|weak| weak.upgrade())
            .expect("the board's table");
        cx.update_window(any, |_, _, cx| {
            table.update(cx, |table, cx| {
                let prs = table.delegate().shots_pr_rows();
                if let Some(n) = scene.select {
                    table.set_selected_row(prs[n], cx);
                }
                table
                    .delegate_mut()
                    .shots_hover(scene.hover.map(|n| prs[n]));
                cx.notify();
            });
        })
        .expect("select");
        settle(&mut cx, Duration::from_secs(5), |_| true);
    }
    if scene.waiting {
        // Hub 1345: what the rows say and the dot each one is drawn with.
        let notes = cx.update(|cx| {
            state
                .read(cx)
                .rows
                .iter()
                .map(|row| {
                    let tone = prmarmot_core::cells::note_presentation(row).tone;
                    (row.number, row.note.clone(), tone)
                })
                .collect::<Vec<_>>()
        });
        for (number, note, tone) in &notes {
            println!("shots: #{number} {note:?} -> {tone:?}");
        }
        let tone_of = |n: u64| notes.iter().find(|r| r.0 == n).map(|r| r.2);
        use prmarmot_core::cells::Tone;
        for n in [531, 532, 533] {
            assert_eq!(tone_of(n), Some(Tone::Routine), "#{n}");
        }
        assert_eq!(tone_of(534), Some(Tone::Success), "#534");
        // Hub 1402, X: an agent PR whose threads wait on it says so, grey.
        assert_eq!(tone_of(535), Some(Tone::Routine), "#535");
        // Nothing against it and no review: "no human has looked yet",
        // routine grey (hub 1402, Y).
        assert_eq!(tone_of(536), Some(Tone::Routine), "#536");
    }
    match scene.then {
        Then::Nothing | Then::ReaderSheet => {}
        Then::Details { two_line } => {
            use gpui_component::table::TableDelegate;
            let table = crate::table::SHOTS_TABLE
                .with(|slot| slot.borrow().clone())
                .and_then(|weak| weak.upgrade())
                .unwrap();
            let root = crate::app::SHOTS_ROOT
                .with(|slot| slot.borrow().clone())
                .and_then(|weak| weak.upgrade())
                .unwrap();
            let identity = |cx: &mut gpui::App| {
                let table = table.read(cx);
                let selected = table.selected_row().unwrap();
                (
                    root.read(cx).shots_selected_id(cx).unwrap(),
                    table.delegate().row_label(selected, cx).unwrap(),
                )
            };
            let before = cx.update(identity);
            let mut widths = cx.update(|cx| table.read(cx).delegate().column_widths());
            // Cross the 849 boundary with a manual layout, a range, and a
            // partially scrolled first row. The three share a single caret.
            let exercise_resize = two_line && scene.width > 900.;
            if exercise_resize {
                widths[0] += px(5.);
                widths[1] -= px(5.);
                cx.update(|cx| {
                    table.update(cx, |table, cx| {
                        let ids = [1, 2].map(|i| table.delegate().shots_pr_id(i));
                        table.delegate_mut().set_multi(ids);
                        table
                            .vertical_scroll_handle
                            .0
                            .borrow()
                            .base_handle
                            .set_offset(gpui::point(px(0.), px(-45.)));
                        cx.emit(gpui_component::table::TableEvent::ColumnWidthsChanged(
                            widths.clone(),
                        ));
                    })
                });
            }
            for open in [true, false, true] {
                cx.update(|cx| {
                    root.update(cx, |app, cx| {
                        if open {
                            app.shots_open_details(cx)
                        } else {
                            app.shots_close_details(cx)
                        }
                    })
                });
                settle(&mut cx, Duration::from_secs(5), |_| true);
                cx.update(|cx| {
                    let (id, label) = identity(cx);
                    assert_eq!(id, before.0, "{}", scene.name);
                    // Medium also speaks Labels, which move to Details in Compact.
                    if scene.width == 900. || !open {
                        assert_eq!(label, before.1, "{}", scene.name);
                    }
                    let current = table.read(cx).delegate().column_widths();
                    assert_eq!(current.len() == 3, open && two_line, "{}", scene.name);
                    if open && two_line {
                        assert_compact_notes(
                            table.read(cx).delegate(),
                            state.read(cx).mode,
                            scene.skin,
                            cx,
                        );
                    }
                    if exercise_resize {
                        let table = table.read(cx);
                        assert_eq!(table.delegate().multi_len(), 2);
                        let y = table
                            .vertical_scroll_handle
                            .0
                            .borrow()
                            .base_handle
                            .offset()
                            .y;
                        assert_eq!(y, px(if open { -72. } else { -45. }));
                    }
                    if !open {
                        assert_eq!(current, widths);
                    }
                });
            }
        }
        Then::CheckTitles(numbers) => {
            let table = crate::table::SHOTS_TABLE
                .with(|slot| slot.borrow().clone())
                .unwrap()
                .upgrade()
                .unwrap();
            cx.update(|cx| {
                let d = table.read(cx).delegate();
                assert_compact_notes(d, state.read(cx).mode, scene.skin, cx);
                for &n in numbers {
                    let row = state
                        .read(cx)
                        .rows
                        .iter()
                        .find(|row| row.number == n)
                        .unwrap();
                    assert_eq!(
                        d.shots_drawn[&row.id].title, row.title,
                        "{} #{n}",
                        scene.name
                    );
                }
            });
        }
        Then::DoneReading => done_reading_on_the_board(&mut cx, any, &state, scene),
        Then::Select(places) => {
            let table = crate::table::SHOTS_TABLE
                .with(|slot| slot.borrow().clone())
                .and_then(|weak| weak.upgrade())
                .expect("the board's table");
            cx.update_window(any, |_, _, cx| {
                table.update(cx, |table, cx| {
                    let prs = table.delegate().shots_pr_rows();
                    let ids: Vec<String> = places
                        .iter()
                        .map(|&n| table.delegate().shots_pr_id(n))
                        .collect();
                    // As select_all_rows does: the multi-set first, then the
                    // caret with an intent that keeps it.
                    table.delegate_mut().set_multi(ids);
                    table
                        .delegate()
                        .set_click_intent(prs[places[0]], crate::table::ClickIntent::Keep);
                    table.set_selected_row(prs[places[0]], cx);
                    cx.notify();
                });
            })
            .expect("select several");
            let selected = cx.update(|cx| table.read(cx).delegate().multi_len());
            assert_eq!(selected, places.len(), "the multi-selection held");
            let_time_pass(&mut cx, any, Duration::from_millis(600));
        }
        Then::Sheet => {
            // As the kit's own dialog tests: reduced motion settles the
            // entrance on its first frame (headless, no animation clock).
            cx.update(|cx| cx.set_reduce_motion(true));
            cx.update_window(any, |_, window, cx| {
                window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx)
            })
            .expect("open the sheet");
            assert!(
                cx.update_window(any, |_, window, cx| {
                    use gpui_component::WindowExt as _;
                    window.has_active_dialog(cx)
                })
                .expect("dialog state"),
                "the sheet opened"
            );
            let_time_pass(&mut cx, any, Duration::from_millis(800));
        }
    }
    if let Then::ReaderSheet = scene.then {
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update_window(any, |_, window, cx| {
            window.dispatch_action(Box::new(crate::app::ReadChanges), cx)
        })
        .expect("read changes");
        let_time_pass(&mut cx, any, Duration::from_millis(1500));
        cx.update_window(any, |_, window, cx| {
            window.dispatch_action(Box::new(crate::app::ShowShortcuts), cx)
        })
        .expect("open the sheet");
        assert!(
            cx.update_window(any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.has_active_dialog(cx)
            })
            .expect("dialog state"),
            "the sheet opened over the reader"
        );
        let_time_pass(&mut cx, any, Duration::from_millis(800));
    }
    let path = shoot(&mut cx, any, &scene.name);
    std::env::remove_var("PRMARMOT_DEMO_WAITING");
    let _ = std::fs::remove_dir_all(home);
    path
}

/// At 900 pt the Glacier Review queue needs both short forms, with or
/// without right Details. Only the painted text can change.
fn assert_compact_notes(
    d: &crate::table::BoardTableDelegate,
    mode: prmarmot_core::board::Mode,
    skin: &str,
    cx: &gpui::App,
) {
    use gpui_component::table::TableDelegate;
    use prmarmot_core::board::{compact_note_primary, Mode};

    let numbers: &[u64] = match mode {
        Mode::Review => &[527, 529],
        Mode::AllOpen => &[527],
        Mode::Authored => return,
    };
    for &number in numbers {
        let ix = d
            .shots_pr_rows()
            .into_iter()
            .find(|&i| d.row(i).unwrap().number == number)
            .unwrap();
        let row = d.row(ix).unwrap();
        let drawn = &d.shots_drawn[&row.id];
        let long = d.noun.note_presentation(row).primary;
        let short = compact_note_primary(&long);
        assert_ne!(short, long);
        if (mode == Mode::Review && skin == "glacier") || drawn.note_primary != long {
            assert_eq!(drawn.note_primary, short, "#{number}");
        }
        assert_eq!(drawn.note_tooltip.lines().next(), Some(long.as_str()));
        assert!(d.row_label(ix, cx).unwrap().contains(long.as_str()));
        let (_, details) = crate::table::row_copy_items(row, mode, d.noun)
            .into_iter()
            .find(|(label, _)| *label == "Copy all details")
            .unwrap();
        assert!(details.lines().any(|line| line == long));
    }
}

/// Then::DoneReading: only the row with a saved place offers Done
/// reading; choosing it takes the place out of Continue and Recent reads
/// and says so with Undo; Undo puts it back where it stood without opening
/// the reader. A row with no place records nothing and says nothing.
fn done_reading_on_the_board(
    cx: &mut HeadlessAppContext,
    any: gpui::AnyWindowHandle,
    state: &gpui::Entity<crate::state::AppState>,
    scene: &BoardScene,
) {
    let n = scene.reading.expect("a row with a saved place");
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let other = if n == 0 { 1 } else { 0 };
    let (id, other_id, offers, other_offers) = cx.update(|cx| {
        let delegate = table.read(cx).delegate();
        let (id, other_id) = (delegate.shots_pr_id(n), delegate.shots_pr_id(other));
        let offers = |id: &str| {
            let row = delegate.row_by_id(id).expect("the row").clone();
            let (actions, groups) = delegate.row_actions(&row);
            let done = actions
                .iter()
                .position(|(_, action)| matches!(action, crate::table::RowAction::DoneReading));
            if let Some(at) = done {
                assert!(groups.contains(&at), "Done reading heads its own group");
            }
            done.map(|at| actions[at].0.clone())
        };
        (id.clone(), other_id.clone(), offers(&id), offers(&other_id))
    });
    assert_eq!(
        offers.as_deref(),
        Some(prmarmot_core::reader::copy::DONE_READING)
    );
    assert_eq!(
        other_offers, None,
        "a row with no place offers no Done reading"
    );
    let recent = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| {
            state
                .read(cx)
                .recent_places()
                .into_iter()
                .map(|place| place.pr_id)
                .collect::<Vec<_>>()
        })
    };
    let before = recent(cx);
    assert!(before.contains(&id), "the place is in Recent reads");
    let choose = |cx: &mut HeadlessAppContext, id: &str| {
        let id = id.to_owned();
        cx.update_window(any, |_, window, cx| {
            root.update(cx, |root, cx| {
                root.shots_row_action(&id, crate::table::RowAction::DoneReading, window, cx)
            })
        })
        .expect("done reading");
        settle(cx, Duration::from_secs(5), |_| true);
    };
    // No place: nothing recorded, nothing said.
    choose(cx, &other_id);
    assert_eq!(cx.update(|cx| root.read(cx).shots_done_notice()), None);
    assert_eq!(recent(cx), before);
    choose(cx, &id);
    let place = cx.update(|cx| {
        state
            .read(cx)
            .kept_place(&id)
            .map(|place| (place.repo.clone(), place.number))
    });
    let (repo, number) = place.expect("the place is kept, finished");
    // The demo board is across repositories: the notice says which one.
    assert_eq!(
        cx.update(|cx| root.read(cx).shots_done_notice()),
        Some(prmarmot_core::reader::copy::done_reading_removed(
            Some(&repo),
            '#',
            number
        ))
    );
    assert!(!recent(cx).contains(&id), "out of Recent reads");
    assert_eq!(
        cx.update(|cx| state.read(cx).place(&id).cloned()),
        None,
        "out of Continue"
    );
    assert_eq!(
        cx.update(|cx| root.read(cx).shots_reader()).map(|_| ()),
        None,
        "the reader did not open"
    );
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    let_time_pass(cx, any, Duration::from_millis(300));
    // Undo directly after the sentence, not across the band (design).
    let (text, undo) = crate::app::SHOTS_BOUNDS.with(|map| {
        let map = map.borrow();
        (
            map.get("board-done-text").copied().expect("the sentence"),
            map.get("board-done-undo").copied().expect("its Undo"),
        )
    });
    println!("done notice: text {text:?}, undo {undo:?}");
    let gap = f32::from(undo.left() - text.right());
    assert!(
        (0. ..=12.).contains(&gap),
        "Undo right after the sentence: {gap}"
    );
    // The sentence takes its own width, not the band's: at this width
    // Undo sits in the band's first half, far from Dismiss.
    assert!(
        f32::from(undo.right()) < scene.width / 2.,
        "Undo beside the words, not at the far edge: {undo:?}"
    );
    shoot(cx, any, &format!("{}-notice", scene.name));
    cx.update_window(any, |_, _, cx| {
        root.update(cx, |root, cx| root.shots_undo_done(cx))
    })
    .expect("undo");
    settle(cx, Duration::from_secs(5), |_| true);
    assert_eq!(recent(cx), before, "back where it stood");
    assert!(
        cx.update(|cx| state.read(cx).place(&id).cloned()).is_some(),
        "back in Continue"
    );
    assert_eq!(cx.update(|cx| root.read(cx).shots_done_notice()), None);
    assert!(
        cx.update(|cx| root.read(cx).shots_reader()).is_none(),
        "Undo opens nothing"
    );
    let_time_pass(cx, any, Duration::from_millis(300));
    // On that repository's own board the number alone.
    cx.update(|cx| {
        root.update(cx, |root, cx| {
            root.shots_select_scope(
                prmarmot_core::board::BoardScope::Repository(repo.clone()),
                cx,
            )
        })
    });
    settle(cx, Duration::from_secs(30), |cx| {
        table.read(cx).delegate().row_by_id(&id).is_some()
    });
    choose(cx, &id);
    assert_eq!(
        cx.update(|cx| root.read(cx).shots_done_notice()),
        Some(prmarmot_core::reader::copy::done_reading_removed(
            None, '#', number
        ))
    );
    // Clear reading history takes a finished place too: nothing is left
    // for Undo to bring back.
    assert!(cx.update(|cx| state.read(cx).kept_place(&id).is_some()));
    cx.update(|cx| state.update(cx, |state, cx| state.clear_places(cx)));
    assert_eq!(
        cx.update(|cx| state.read(cx).kept_place(&id).map(|place| place.number)),
        None,
        "cleared, finished or not"
    );
}

/// Done reading from a resumable row's menu: the board's notice with
/// Undo, in both skins; Undo puts the place back without opening it.
#[test]
fn done_reading_from_a_board_row() {
    // Done reading from a resumable row's menu, its notice and Undo.
    for (skin, theme) in [("classic", "light"), ("glacier", "dark")] {
        board_scene(&BoardScene {
            theme,
            skin,
            width: 1200.,
            select: None,
            hover: None,
            reading: Some(1),
            waiting: false,
            name: format!("done-reading-{skin}-{theme}"),
            then: Then::DoneReading,
        });
    }
}

/// Done reading in the reader after a deliberate move (a Viewed mark):
/// the board comes back saying "Removed #128 from Continue and Recent
/// reads." with Undo; Undo puts the place back in Recent reads without
/// opening the reader again. Opened and left with no move, Done reading
/// records nothing and the board says nothing.
#[test]
fn done_reading_in_the_reader_tells_the_board() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    for moved in [true, false] {
        let mut board = open_pr_board(&fixture, false);
        let (root, _) = {
            board.dispatch(Box::new(crate::app::OpenPr));
            board.sheet()
        };
        board.type_and_read("demo-labs/atlas#128");
        board.press_open();
        settle(&mut board.cx, Duration::from_secs(30), |cx| {
            root.read(cx)
                .shots_reader()
                .is_some_and(|reader| reader.read(cx).shown())
        });
        let reader = board
            .cx
            .update(|cx| root.read(cx).shots_reader())
            .expect("the reader opened");
        let any = board.window;
        if moved {
            board
                .cx
                .update_window(any, |_, window, cx| {
                    reader.update(cx, |reader, cx| {
                        reader.shots_tree(TreeOp::View("src/lib.rs"), window, cx)
                    })
                })
                .expect("view");
        }
        board
            .cx
            .update_window(any, |_, _, cx| {
                reader.update(cx, |reader, cx| reader.finish_review(cx))
            })
            .expect("done reading");
        settle(&mut board.cx, Duration::from_secs(5), |cx| {
            root.read(cx).shots_reader().is_none()
        });
        let notice = board.cx.update(|cx| root.read(cx).shots_done_notice());
        let recent = |board: &mut OpenPrBoard| {
            board.cx.update(|cx| {
                board
                    .state
                    .read(cx)
                    .recent_places()
                    .iter()
                    .map(|place| place.number)
                    .collect::<Vec<_>>()
            })
        };
        if !moved {
            assert_eq!(notice, None, "nothing recorded, nothing said");
            assert_eq!(recent(&mut board), Vec::<u64>::new());
            board.finish();
            continue;
        }
        assert_eq!(
            notice,
            Some(prmarmot_core::reader::copy::done_reading_removed(
                Some("demo-labs/atlas"),
                '#',
                128
            ))
        );
        assert_eq!(recent(&mut board), Vec::<u64>::new(), "out of Recent reads");
        let_time_pass(&mut board.cx, any, Duration::from_millis(300));
        shoot(&mut board.cx, any, "done-reading-from-the-reader-light");
        board
            .cx
            .update_window(any, |_, _, cx| {
                root.update(cx, |root, cx| root.shots_undo_done(cx))
            })
            .expect("undo");
        settle(&mut board.cx, Duration::from_secs(5), |_| true);
        assert_eq!(recent(&mut board), vec![128], "back in Recent reads");
        assert!(
            board.cx.update(|cx| root.read(cx).shots_reader()).is_none(),
            "Undo opens nothing"
        );
        board.finish();
    }
}

/// The fixture directory for the reader scenes (`pull.json`,
/// `compare.diff`, `threads.json`, captured from a real pull request);
/// `PRMARMOT_SHOTS_READER` names it. Unset, the reader scenes are skipped.
fn reader_fixture() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("PRMARMOT_SHOTS_READER")?);
    assert!(
        dir.join("pull.json").exists(),
        "no pull.json in {}",
        dir.display()
    );
    Some(dir)
}

/// One reader scene: the reader alone in a window, loaded from the
/// fixture through the real provider and the offline demo `gh`.
struct Reader {
    theme: &'static str,
    /// `reader_colors`, as the config file says it.
    colors: &'static str,
    split: bool,
    /// How comments start (`reader_comments`).
    comments: crate::reader::Comments,
    /// Done to the loaded reader before the frame is drawn.
    act: Act,
    width: f32,
    height: f32,
    name: String,
}

/// One step on the Files tree (hub 1238).
#[derive(Clone, Copy)]
pub(crate) enum TreeOp {
    /// Type this in the path field.
    Filter(&'static str),
    /// Tick Unviewed only.
    UnviewedOnly,
    /// Mark this file viewed, as its header checkbox does.
    View(&'static str),
    /// Open or close the folder kept by this outer path.
    Fold(&'static str, bool),
    /// Give the tree keyboard focus.
    Focus,
    /// Give the code keyboard focus, as a click in it does.
    FocusCode,
    /// Open the narrow picker.
    Picker,
    /// A key in the tree.
    Key(prmarmot_core::reader::tree::Key),
    /// Read this file, as Threads or `,` `.` would.
    Jump(&'static str),
    /// Scroll the list so this many pixels are above its top.
    ScrollRail(f32),
    /// Scroll the code to this new line of the file being read.
    ScrollCode(usize),
    /// Render again with nothing changed.
    Rerender,
    /// This file changed since it was marked viewed.
    Changed(&'static str),
    /// Rest the pointer here (window points), as a hover.
    Hover(f32, f32),
    /// Scroll the code to this new line of this file, as the code's own
    /// keys do: a passive move, nothing held.
    CodeTo(&'static str, usize),
    /// Wheel the code by this many points (down is negative) at a point
    /// over the code.
    Wheel(f32),
    /// A right-click on the middle of this real path's tree row.
    RightClick(&'static str),
    /// A key press, as typed (`v`, `shift-f10`), to whatever has focus.
    Press(&'static str),
    /// Put the tree's keyboard cursor on this real path's row.
    CursorTo(&'static str),
    /// Rest the pointer on this real path's tree row.
    HoverRow(&'static str),
    /// Click this real path's row's More button (at the row's end).
    ClickMore(&'static str),
    /// A left click on the middle of this real path's tree row.
    ClickRow(&'static str),
}

thread_local! {
    /// The skin the next reader scene draws in (`classic` unless a scene
    /// sets it around its call).
    pub(crate) static READER_SKIN: std::cell::Cell<&'static str> =
        const { std::cell::Cell::new("classic") };
}

/// Where the Files tree's current mark is (`ReaderView::shots_tree_mark`).
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct TreeMark {
    /// The current file.
    pub current: Option<String>,
    /// The row carrying the mark, by real path, and whether it is a
    /// (closed) folder.
    pub marked: Option<(String, bool)>,
    /// Whether that row's middle is inside the list's view.
    pub shown: Option<bool>,
    /// The row the current file is shown on (`tree::locate`): its own, or
    /// its nearest displayed folder.
    pub located: Option<(String, bool)>,
    /// A pointer is over the list.
    pub hovered: bool,
    /// The tree holds keyboard focus, as the reader knows it.
    pub focused: bool,
    /// The folders the reading opened and holds open, sorted.
    pub opened: Vec<String>,
    /// How many changes the folds have seen.
    pub folds_gen: u64,
    /// The list says the current file is hidden by its filter.
    pub hidden: bool,
    /// The list's scroll offset, in points from its top.
    pub list_top: f32,
}

/// What a scene does once the changes are shown.
#[derive(Clone, Copy)]
enum Act {
    Nothing,
    /// Hub 1437 follow-up: page 2 fails, the reader moves, Try again
    /// brings the rest in and the line at the top stays at the top.
    TryAgainPage,
    /// Find this text; the first match is current.
    Find(&'static str),
    /// Select these new-side lines of the file at this path.
    Select(&'static str, usize, usize),
    /// Hide these threads by hand, as each card's Hide does.
    Hide(&'static [&'static str]),
    /// Read the file at this path from the tree, then open these threads'
    /// cards, as each card's Show replies does.
    Open(&'static str, &'static [&'static str]),
    /// As [`Act::Open`], then open these details blocks (by where each is
    /// drawn), as a click on each summary does.
    OpenDetails(
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    ),
    /// Steps on the Files tree, in order (hub 1238).
    Tree(&'static [TreeOp]),
    /// Hub 1245 #1, #4: the tree's cache and the list's top, asserted.
    TreeAudit,
    /// The tree follows a passive scroll of the code: steps, each checked
    /// against where the tree's current mark must be.
    Follow(&'static [tree_follow::Follow]),
    /// The same, opened from a finished place (Done reading) that holds
    /// these files' Viewed marks.
    FollowFinished(&'static [tree_follow::Follow], &'static [&'static str]),
    /// Review b8ef629 #8: focus this thread's chevron, Collapse all (the
    /// chevron still draws, so it keeps focus), then Hide all (the card
    /// goes, so the code takes focus). Asserts both.
    CollapseThenHide(&'static str),
    /// Review 0c5ed7a L4: hide this thread, then its header's Show; for a
    /// thread with no place on the code, focus lands on its Threads entry.
    HideThenShow(&'static str),
    /// Hub 1302, 1318: wheel the code down `count` steps of `step` points,
    /// then back up. At every step the current file (the tree's, `v`'s) must
    /// be the file whose header the painted top shows; `frames` saves each.
    ScrollProbe {
        step: f32,
        count: usize,
        frames: bool,
    },
    /// Hub 1302, 1318: read this file, as the tree, Threads or `,` `.`
    /// would; it stays the current file once drawn, wherever the code could
    /// bring it.
    JumpFollows(&'static str),
    /// Hub 1318 (Amp's ruling b): read `file`, the last and short, from the
    /// tree. It stays current where the code cannot bring it to the top, a
    /// wheel at the end stop keeps it, `v` marks it alone, Previous goes to
    /// `before`; a wheel that moves the code lets the top's file lead again.
    HoldAtEnd {
        file: &'static str,
        before: &'static str,
    },
    /// Review 8, finding 1 and nit 4 (Amp, hub 1363): read `file`, the
    /// last and short, then: a wheel at the end stop followed by Collapse
    /// loaded files keeps the hold; a press on the code or the scrollbar's
    /// thumb keeps it; a track click and a thumb drag that move the code let
    /// the painted top lead.
    HoldScrollbar {
        file: &'static str,
    },
    /// Review 8, finding 2 (Amp, hub 1363): Shift+N to the thread in the
    /// last, short `file` holds it where the code clamps short of it; so
    /// does its header's Show after the card was hidden.
    HoldThread {
        file: &'static str,
        thread: &'static str,
    },
    JumpBack,
    YourTurn,
    /// Hub 1401, item 4: the holds with no test of their own. `via` reads
    /// `file`, last in the list and short, which must be held where the
    /// code clamps short of it.
    HoldVia {
        file: &'static str,
        via: Via,
    },
    /// Hub 1363 (Amp): open at a saved place on `path`'s header. A file
    /// that resolves is held (`held`); one that does not leaves the
    /// painted top to lead.
    Resume {
        path: &'static str,
        held: Option<&'static str>,
    },
    /// Hub 1318: wheel down `steps` steps of `step` points, then press `v`
    /// with focus in the code and say which file's Viewed mark changed.
    WheelThenView {
        step: f32,
        steps: usize,
    },
    /// R16 (hub 1296): change steps, `true` forward, each with the notice
    /// it must leave (`None`: an ordinary step says nothing).
    StepChanges(&'static [(bool, Option<&'static str>)]),
    /// Hub 1411, Task 3: Load remaining files on [`with_kept_files`], with
    /// room for 60 more lines, read from line 150 of src/zz_long.rs.
    LoadRemaining,
    /// Hub 1411, Task 3: this process's resident memory before and after
    /// one Load remaining files at the reader's own ceilings. A debug,
    /// headless figure: only comparable with itself.
    MeasureRemaining,
    /// Load unchanged lines (Oliver, 2026-12-23): steps, in order.
    MoreLines(&'static [more_lines::Step]),
}

/// Hub 1411, Task 3: the kinds fixture with three lockfiles kept for
/// Load file (30, 400 and 20 changed lines) and a 200-line file after them.
const KEPT_LOCKFILES: [(&str, usize); 3] = [
    ("pkg/a/yarn.lock", 30),
    ("pkg/b/yarn.lock", 400),
    ("pkg/c/yarn.lock", 20),
];

/// How a hold scene reaches its file (hub 1401, item 4).
#[derive(Clone, Copy)]
pub(crate) enum Via {
    /// `.` pressed this many times from the start of the code.
    Next(usize),
    /// The path field's Enter on this query (the picker's, R12).
    Picker(&'static str),
    /// The first Find match for this query.
    Find(&'static str),
    /// The header's Load file on a deferred file.
    Load,
}

/// What a hold scene reads after each move: the held file, the current
/// file, and the file whose header the painted top shows.
struct HoldProbe<'a> {
    any: AnyWindowHandle,
    view: &'a gpui::Entity<crate::reader::ReaderView>,
}

impl HoldProbe<'_> {
    fn draw(&self, cx: &mut HeadlessAppContext) {
        for _ in 0..2 {
            cx.update_window(self.any, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
            cx.run_until_parked();
        }
    }

    fn state(
        &self,
        cx: &mut HeadlessAppContext,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let view = self.view;
        cx.update_window(self.any, |_, _, cx| {
            let reader = view.read(cx);
            (
                reader.shots_held(),
                reader.shots_follow(cx).0,
                painted_top(&reader.shots_headers().1),
            )
        })
        .expect("hold state")
    }

    /// `how` read `file`: it is held and current where the code could not
    /// bring it to the top.
    fn check(&self, cx: &mut HeadlessAppContext, file: &str, name: &str, how: &str) {
        self.draw(cx);
        let (held, current, top) = self.state(cx);
        println!("shots: {how}: held {held:?}, current {current:?}, top header painted {top:?}");
        shoot(cx, self.any, name);
        assert_eq!(held.as_deref(), Some(file), "{how} holds its file");
        assert_eq!(current.as_deref(), Some(file), "{how} makes it current");
        assert_ne!(
            top.as_deref(),
            Some(file),
            "{how}: the code could not bring it to the top"
        );
    }
}

/// The kinds fixture with a short lockfile added last, which the reader
/// defers until Load file.
fn with_lockfile(fixture: &Path) -> PathBuf {
    let dir = out_dir().join("fixture-kinds-lockfile");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    for name in ["pull.json", "threads.json"] {
        let from = fixture.join(name);
        if from.exists() {
            std::fs::copy(&from, dir.join(name)).expect("copy fixture");
        }
    }
    let mut diff = std::fs::read_to_string(fixture.join("compare.diff")).expect("compare.diff");
    if !diff.ends_with('\n') {
        diff.push('\n');
    }
    diff.push_str(
        "diff --git a/src/yarn.lock b/src/yarn.lock\n\
         index 1111111..2222222 100644\n\
         --- a/src/yarn.lock\n\
         +++ b/src/yarn.lock\n\
         @@ -1,2 +1,2 @@\n\
         \x20# yarn lockfile v1\n\
         -left-pad@1.0.0:\n\
         +left-pad@1.3.0:\n",
    );
    std::fs::write(dir.join("compare.diff"), diff).expect("write diff");
    dir
}

/// The kinds fixture plus [`KEPT_LOCKFILES`] and `src/zz_long.rs`, whose
/// 200 added lines put the reading position below the kept files.
fn with_kept_files(fixture: &Path) -> PathBuf {
    let dir = out_dir().join("fixture-kinds-kept");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    for name in ["pull.json", "threads.json"] {
        let from = fixture.join(name);
        if from.exists() {
            std::fs::copy(&from, dir.join(name)).expect("copy fixture");
        }
    }
    let mut diff = std::fs::read_to_string(fixture.join("compare.diff")).expect("compare.diff");
    if !diff.ends_with('\n') {
        diff.push('\n');
    }
    for (path, lines) in KEPT_LOCKFILES {
        let half = lines / 2;
        diff.push_str(&format!(
            "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{half} +1,{half} @@\n"
        ));
        for i in 0..half {
            diff.push_str(&format!("-dep-{i}@1.0.0:\n"));
        }
        for i in 0..half {
            diff.push_str(&format!("+dep-{i}@1.1.0:\n"));
        }
    }
    diff.push_str(
        "diff --git a/src/zz_long.rs b/src/zz_long.rs\nnew file mode 100644\nindex 0000000..3333333\n--- /dev/null\n+++ b/src/zz_long.rs\n@@ -0,0 +1,200 @@\n",
    );
    for i in 1..=200 {
        diff.push_str(&format!("+// line {i}\n"));
    }
    std::fs::write(dir.join("compare.diff"), diff).expect("write diff");
    dir
}

/// A saved place on `path`'s header at the fixture's own commits, as a
/// visit that stopped there would have left it.
fn saved_place(pull: &serde_json::Value, path: &str) -> prmarmot_core::reader::place::Place {
    serde_json::from_value(serde_json::json!({
        "pr_id": pull["node_id"].as_str().unwrap_or("PR_demo"),
        "repo": pull["base"]["repo"]["full_name"].as_str().unwrap_or("demo-labs/atlas"),
        "number": pull["number"].as_u64().unwrap_or(1),
        "inserted": 1,
        "visited_at": chrono::Utc::now().timestamp(),
        "base_ref": pull["base"]["ref"].as_str().unwrap_or("main"),
        "base_oid": pull["base"]["sha"],
        "head_oid": pull["head"]["sha"],
        "anchor": { "kind": "header", "path": path },
    }))
    .expect("place")
}

fn reader(scene: Reader, fixture: &Path) -> PathBuf {
    let home = isolate(&format!(
        "reader_colors = {:?}\n{}",
        scene.colors,
        demo_config(scene.theme).replace(
            "skin = \"classic\"",
            &format!("skin = \"{}\"", READER_SKIN.with(|skin| skin.get()))
        )
    ));
    std::env::set_var("PRMARMOT_DEMO_READER", fixture);
    let diffs = home.join("prmarmot/themes/diffs");
    std::fs::create_dir_all(&diffs).expect("diffs dir");
    std::fs::write(diffs.join("sea-glass.json"), SEA_GLASS).expect("scheme");
    let (file, warnings) = crate::config::ConfigWarnings::load();
    assert!(warnings.values.is_empty(), "{:?}", warnings.values);
    let look = crate::skin::Look::from_file(&file);
    assert_eq!(
        look.code.key(),
        scene.colors,
        "the scheme is the one asked for"
    );
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(look);
    });
    let pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture.join("pull.json")).expect("pull"))
            .expect("pull.json");
    let target = crate::reader::ReaderTarget {
        repo: pull["base"]["repo"]["full_name"]
            .as_str()
            .unwrap_or("demo-labs/atlas")
            .to_owned(),
        number: pull["number"].as_u64().unwrap_or(1),
        title: pull["title"].as_str().unwrap_or("").to_owned(),
        url: pull["html_url"].as_str().unwrap_or("").to_owned(),
        me: Some("demo-user".into()),
        author: pull["user"]["login"].as_str().map(str::to_owned),
        threads: false,
        resume: match scene.act {
            Act::Resume { path, .. } => Some(saved_place(&pull, path)),
            Act::FollowFinished(_, viewed) => Some(tree_follow::finished_place(
                saved_place(&pull, "web/src/w050.ts"),
                viewed,
            )),
            _ => None,
        },
        layers: None,
        came_from: None,
        known: None,
        thread_comment: None,
    };
    let defaults = crate::reader::Defaults {
        mode: if scene.split {
            gpui_component::diff::DiffMode::Split
        } else {
            gpui_component::diff::DiffMode::Unified
        },
        syntax: true,
        resolved: false,
        comments: scene.comments,
    };
    let theme = crate::theme::ThemePref::resolve(Some(scene.theme));
    let mut view = None;
    let window = cx
        .open_window(size(px(scene.width), px(scene.height)), |window, cx| {
            theme.apply(window, cx);
            let provider: Arc<dyn prmarmot_core::provider::Provider> = Arc::new(
                prmarmot_core::github::provider::GithubProvider::for_cli("github.com"),
            );
            let reader =
                cx.new(|cx| crate::reader::ReaderView::new(target, provider, defaults, window, cx));
            view = Some(reader.clone());
            cx.new(|cx| gpui_component::Root::new(reader, window, cx))
        })
        .expect("headless window");
    let view = view.expect("reader");
    settle(&mut cx, Duration::from_secs(60), |cx| view.read(cx).shown());
    assert!(
        cx.update(|cx| view.read(cx).shown()),
        "the reader did not load the fixture"
    );
    // Debounced follow-ups (word marks, settled places) run on timers.
    for _ in 0..4 {
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    let any: AnyWindowHandle = window.into();
    match scene.act {
        Act::Nothing => {}
        Act::Find(query) => {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_find(query, window, cx));
            })
            .expect("find");
        }
        Act::Tree(ops) => {
            for op in ops {
                cx.update_window(any, |_, window, cx| {
                    if let TreeOp::Hover(x, y) = op {
                        let event = gpui::MouseMoveEvent {
                            position: gpui::point(gpui::px(*x), gpui::px(*y)),
                            pressed_button: None,
                            modifiers: gpui::Modifiers::default(),
                        };
                        window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                    } else {
                        view.update(cx, |reader, cx| reader.shots_tree(*op, window, cx));
                    }
                })
                .expect("tree");
                cx.run_until_parked();
            }
            // Settled: the kit animates a checkbox's tick (Amp 1244).
            for _ in 0..3 {
                cx.update_window(any, |_, window, cx| {
                    window.refresh();
                    let arena = window.draw(cx);
                    arena.clear(cx);
                })
                .expect("draw");
                cx.advance_clock(Duration::from_millis(500));
                cx.run_until_parked();
            }
            // Hub 1260: the headers share the reader's Viewed sets.
            let shared = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_viewed_shared())
                .expect("viewed");
            assert!(shared, "a render copied the Viewed sets");
        }
        Act::Follow(steps) | Act::FollowFinished(steps, _) => {
            tree_follow::run(&mut cx, any, &view, steps, &scene.name)
        }
        Act::MoreLines(steps) => more_lines::run(&mut cx, any, &view, steps, &scene.name),
        Act::TreeAudit => {
            use prmarmot_core::reader::tree::Key;
            let step = |cx: &mut HeadlessAppContext, op: Option<TreeOp>| {
                if let Some(op) = op {
                    cx.update_window(any, |_, window, cx| {
                        view.update(cx, |reader, cx| reader.shots_tree(op, window, cx));
                    })
                    .expect("tree");
                }
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
                cx.update(|cx| view.read(cx).shots_tree_state())
            };
            let (start, _) = step(&mut cx, None);
            // Scrolling the code or the list, and renders with nothing
            // changed, build nothing.
            for op in [
                TreeOp::ScrollCode(8),
                TreeOp::ScrollRail(96.),
                TreeOp::Rerender,
            ] {
                let (builds, _) = step(&mut cx, Some(op));
                assert_eq!(builds, start, "a scroll or a plain render rebuilt the tree");
            }
            // Each thing the tree shows rebuilds it, once.
            let mut last = start;
            for op in [
                TreeOp::Filter("lib"),
                TreeOp::Filter(""),
                TreeOp::UnviewedOnly,
                TreeOp::View("src/tools/rust-analyzer/Cargo.lock"),
                TreeOp::Fold("src/tools/rust-analyzer/crates/hir-ty", false),
                TreeOp::Focus,
                TreeOp::Key(Key::Down),
            ] {
                let (builds, _) = step(&mut cx, Some(op));
                let changes = !matches!(op, TreeOp::Focus | TreeOp::Key(Key::Down));
                assert_eq!(builds > last, changes, "rebuild after {}", builds - start);
                last = builds;
            }
            // A branch opening above the list's top keeps the same row on
            // top (rows are inserted above it).
            step(
                &mut cx,
                Some(TreeOp::Fold("src/tools/rust-analyzer/.github", false)),
            );
            let (_, top) = step(&mut cx, Some(TreeOp::ScrollRail(480.)));
            let (_, after) = step(
                &mut cx,
                Some(TreeOp::Fold("src/tools/rust-analyzer/.github", true)),
            );
            assert!(top.is_some());
            assert_eq!(
                after, top,
                "the list's top moved when rows came in above it"
            );
        }
        Act::CollapseThenHide(id) => {
            let step = |cx: &mut HeadlessAppContext, what: &str| {
                for _ in 0..3 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
                let at = cx
                    .update_window(any, |_, window, cx| view.read(cx).shots_focus(window, cx))
                    .expect("focus");
                println!("shots: after {what}, focus on {at}");
                at
            };
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_focus_card(id, window, cx));
            })
            .expect("focus card");
            assert_eq!(step(&mut cx, "focusing the chevron"), "chevron");
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.set_comments(crate::reader::Comments::Collapsed, window, cx)
                });
            })
            .expect("collapse");
            assert_eq!(step(&mut cx, "Collapse all"), "chevron");
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.set_comments(crate::reader::Comments::Hidden, window, cx)
                });
            })
            .expect("hide all");
            assert_eq!(step(&mut cx, "Hide all"), "code");
        }
        Act::StepChanges(steps) => {
            for (n, (forward, want)) in steps.iter().enumerate() {
                let top = cx
                    .update_window(any, |_, window, cx| {
                        view.update(cx, |reader, cx| {
                            reader.shots_step_change(*forward, window, cx)
                        })
                    })
                    .expect("step");
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
                let (drawn, said) = cx
                    .update_window(any, |_, _, cx| {
                        view.update(cx, |reader, cx| {
                            (
                                reader.shots_top_line(cx),
                                reader.shots_settle_change_step(cx),
                            )
                        })
                    })
                    .expect("settle");
                println!(
                    "shots: step {n} {} said {said:?}; top straight after the step {top:?}, once drawn {drawn:?}",
                    if *forward { "forward" } else { "back" }
                );
                assert_eq!(said.as_deref(), *want, "step {n}");
            }
        }
        Act::JumpFollows(path) => {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump(path), window, cx)
                });
            })
            .expect("jump");
            cx.run_until_parked();
            for _ in 0..2 {
                cx.update_window(any, |_, window, cx| {
                    window.refresh();
                    let arena = window.draw(cx);
                    arena.clear(cx);
                })
                .expect("draw");
                cx.run_until_parked();
            }
            let drawn = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_follow(cx))
                .expect("follow");
            let (_, headers) = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                .expect("headers");
            println!(
                "shots: jump to {path}: current {:?}; top header painted {:?}",
                drawn.0,
                painted_top(&headers)
            );
            shoot(&mut cx, any, &format!("{}-landed", scene.name));
            assert_eq!(drawn.0.as_deref(), Some(path), "the jump's file is current");
        }
        Act::HoldVia { file, via } => {
            let hold = HoldProbe { any, view: &view };
            hold.draw(&mut cx);
            let (held, current, top) = hold.state(&mut cx);
            assert_eq!(held, None, "nothing held at the start");
            assert_eq!(current, top, "the top's file leads at the start");
            let how = match via {
                Via::Next(times) => {
                    for _ in 0..times {
                        cx.update_window(any, |_, window, cx| {
                            view.update(cx, |reader, cx| reader.shots_press(".", window, cx));
                        })
                        .expect(".");
                        cx.run_until_parked();
                        hold.draw(&mut cx);
                    }
                    "`.`"
                }
                Via::Picker(query) => {
                    cx.update_window(any, |_, window, cx| {
                        view.update(cx, |reader, cx| {
                            reader.shots_picker_enter(query, window, cx)
                        });
                    })
                    .expect("picker");
                    "the picker"
                }
                Via::Find(query) => {
                    cx.update_window(any, |_, window, cx| {
                        view.update(cx, |reader, cx| reader.shots_find(query, window, cx));
                    })
                    .expect("find");
                    "a Find match"
                }
                Via::Load => {
                    let deferred = cx
                        .update_window(any, |_, window, cx| {
                            view.update(cx, |reader, cx| reader.shots_load_file(file, window, cx))
                        })
                        .expect("load");
                    assert!(deferred, "{file} was deferred, with its text kept");
                    "Load file"
                }
            };
            cx.run_until_parked();
            hold.check(&mut cx, file, &format!("{}-held", scene.name), how);
        }
        Act::TryAgainPage => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            let (first, retry) = cx.update(|cx| view.read(cx).shots_paging());
            assert!(retry, "page 2 failed and Try again is offered");
            // A deliberate move: next change, a few times.
            for _ in 0..6 {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| reader.shots_press("]", window, cx))
                })
                .expect("step");
                draw(&mut cx);
                view.update(&mut cx, |reader, cx| {
                    reader.shots_settle_change_step(cx);
                });
                draw(&mut cx);
            }
            let top = cx
                .update(|cx| view.read(cx).shots_top_line(cx))
                .expect("a top line");
            println!("shots: try again: {first} loaded, top before {top:?}");
            std::env::remove_var("PRMARMOT_DEMO_READER_FAIL_PAGE");
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_try_again_page(window, cx))
            })
            .expect("try again");
            settle(&mut cx, Duration::from_secs(60), |cx| {
                view.read(cx).shots_paging().0 > first
            });
            draw(&mut cx);
            let (after, retry) = cx.update(|cx| view.read(cx).shots_paging());
            assert!(after > first, "the remaining pages came in");
            assert!(!retry);
            let now = cx
                .update(|cx| view.read(cx).shots_top_line(cx))
                .expect("a top line");
            println!("shots: try again: {after} loaded, top after {now:?}");
            assert_eq!(now.0, top.0, "the same file at the top");
            // The kit's scroll_to_line clears the pinned header, so the
            // line can sit up to two rows lower (as Load remaining files).
            assert!(
                now.1.abs_diff(top.1) <= 2,
                "the line at the top stays: {top:?} -> {now:?}"
            );
        }
        Act::LoadRemaining => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            let state = |cx: &mut HeadlessAppContext, path: &str| {
                cx.update(|cx| view.read(cx).shots_file_state(path))
                    .unwrap_or_default()
            };
            // Room for 60 more lines: pkg/a (30) fits, pkg/b (400) does not,
            // and pkg/c (20), after it, still does.
            let used = cx.update(|cx| view.read(cx).shots_used());
            crate::reader::SHOTS_BUDGET.with(|budget| {
                budget.set(Some(prmarmot_core::reader::admission::Budget {
                    max_total_lines: used.lines + 60,
                    ..prmarmot_core::reader::admission::Budget::DEFAULT
                }))
            });
            for (path, _) in KEPT_LOCKFILES {
                assert!(
                    state(&mut cx, path).starts_with("Deferred"),
                    "{path} is kept for Load file"
                );
            }
            // The person folds one loaded file and marks a kept one Viewed.
            view.update(&mut cx, |reader, cx| {
                reader.shots_fold_file("docs/guide.md", true, cx);
                reader.shots_toggle_viewed("pkg/c/yarn.lock", cx);
            });
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_find("// line 150", window, cx)
                });
            })
            .expect("find");
            draw(&mut cx);
            let (label, note) = cx.update(|cx| view.read(cx).shots_remaining());
            assert_eq!(
                label,
                Some(("Load remaining files (2)".to_owned(), true)),
                "N counts what fits, not what is left"
            );
            assert_eq!(note, None);
            let top = cx.update(|cx| view.read(cx).shots_top_line(cx));
            let viewed = cx.update(|cx| view.read(cx).shots_viewed());
            println!("shots: load remaining: top before {top:?}, viewed {viewed:?}");
            let (path, line) = top.clone().expect("a top line");
            assert_eq!(path, "src/zz_long.rs", "reading src/zz_long.rs");
            shoot(&mut cx, any, &format!("{}-before", scene.name));
            view.update(&mut cx, |reader, cx| reader.shots_load_remaining(cx));
            cx.run_until_parked();
            draw(&mut cx);
            crate::reader::SHOTS_BUDGET.with(|budget| budget.set(None));
            assert_eq!(state(&mut cx, "pkg/a/yarn.lock"), "Shown");
            assert_eq!(
                state(&mut cx, "pkg/b/yarn.lock"),
                "Withheld(OverReaderLimit)",
                "a file that cannot fit says so and keeps the browser route"
            );
            assert_eq!(
                state(&mut cx, "pkg/c/yarn.lock"),
                "Shown",
                "a later, smaller file is still tried"
            );
            let (label, note) = cx.update(|cx| view.read(cx).shots_remaining());
            assert_eq!(label, None, "no action once nothing fits");
            assert_eq!(
                note.as_deref(),
                Some("Loaded 2 files. 1 can only be opened in the browser.")
            );
            let after = cx.update(|cx| view.read(cx).shots_top_line(cx));
            println!("shots: load remaining: top after {after:?}");
            let (after_path, after_line) = after.expect("a top line after");
            assert_eq!(after_path, path, "the reading position stays in its file");
            assert!(
                after_line <= line && line - after_line <= 3,
                "the line read stays at the top: {line} before, {after_line} after"
            );
            assert_eq!(
                cx.update(|cx| view.read(cx).shots_viewed()),
                viewed,
                "no Viewed mark changes"
            );
            let folded = |cx: &mut HeadlessAppContext, path: &str| {
                cx.update(|cx| view.read(cx).shots_collapsed(path, cx))
            };
            assert!(!folded(&mut cx, "pkg/a/yarn.lock"), "a loaded file opens");
            assert!(
                folded(&mut cx, "pkg/c/yarn.lock"),
                "a Viewed file stays folded"
            );
            assert!(
                folded(&mut cx, "docs/guide.md"),
                "a file the person folded stays folded"
            );
            shoot(&mut cx, any, &format!("{}-after", scene.name));
        }
        Act::MeasureRemaining => {
            let rss = || -> u64 {
                let out = std::process::Command::new("/bin/ps")
                    .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                    .output()
                    .expect("ps");
                String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(0)
                    * 1024
            };
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            draw(&mut cx);
            let before = rss();
            let used = cx.update(|cx| view.read(cx).shots_used());
            let (label, _) = cx.update(|cx| view.read(cx).shots_remaining());
            println!(
                "shots: rss before {:.1} MB; used {} B / {} lines; action {label:?}",
                before as f64 / 1_048_576.0,
                used.bytes,
                used.lines
            );
            view.update(&mut cx, |reader, cx| reader.shots_load_remaining(cx));
            cx.run_until_parked();
            draw(&mut cx);
            let after = rss();
            let used = cx.update(|cx| view.read(cx).shots_used());
            let (label, note) = cx.update(|cx| view.read(cx).shots_remaining());
            println!(
                "shots: rss after {:.1} MB; used {} B / {} lines; action {label:?}; {note:?}",
                after as f64 / 1_048_576.0,
                used.bytes,
                used.lines
            );
            shoot(&mut cx, any, &format!("{}-after", scene.name));
        }
        Act::HoldAtEnd { file, before } => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            let wheel = |cx: &mut HeadlessAppContext, dy: f32| {
                cx.update_window(any, |_, window, cx| {
                    let event = gpui::ScrollEvent {
                        position: gpui::point(gpui::px(800.), gpui::px(300.)),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
                        modifiers: gpui::Modifiers::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    };
                    window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
                })
                .expect("wheel");
                cx.run_until_parked();
            };
            let current = |cx: &mut HeadlessAppContext| {
                cx.update_window(any, |_, _, cx| view.read(cx).shots_follow(cx).0)
                    .expect("follow")
            };
            let top = |cx: &mut HeadlessAppContext| {
                let (_, headers) = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                    .expect("headers");
                painted_top(&headers)
            };
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump(file), window, cx)
                });
            })
            .expect("jump");
            cx.run_until_parked();
            draw(&mut cx);
            let landed = (current(&mut cx), top(&mut cx));
            println!(
                "shots: jump to {file}: current {:?}, top header painted {:?}",
                landed.0, landed.1
            );
            shoot(&mut cx, any, &format!("{}-landed", scene.name));
            assert_eq!(landed.0.as_deref(), Some(file), "the jump holds its file");
            assert_ne!(
                landed.1.as_deref(),
                Some(file),
                "the code could not bring it to the top"
            );
            // A wheel at the end stop moves nothing and keeps the hold.
            for _ in 0..3 {
                wheel(&mut cx, -40.);
                draw(&mut cx);
            }
            assert_eq!(
                current(&mut cx).as_deref(),
                Some(file),
                "a wheel at the end stop"
            );
            // `v` marks that file, and only it.
            let before_v = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_viewed())
                .expect("viewed");
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_press("v", window, cx));
            })
            .expect("v");
            cx.run_until_parked();
            draw(&mut cx);
            let after_v = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_viewed())
                .expect("viewed");
            let marked: Vec<&String> = after_v.iter().filter(|p| !before_v.contains(p)).collect();
            println!("shots: v marked {marked:?}; current {:?}", current(&mut cx));
            shoot(&mut cx, any, &format!("{}-viewed", scene.name));
            assert_eq!(marked, vec![&file.to_owned()], "v marks the held file only");
            assert_eq!(
                current(&mut cx).as_deref(),
                Some(file),
                "the fold keeps the hold"
            );
            // Previous goes to its predecessor.
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_press(",", window, cx));
            })
            .expect(",");
            cx.run_until_parked();
            draw(&mut cx);
            assert_eq!(current(&mut cx).as_deref(), Some(before), "Previous file");
            // Back to the file, then a wheel that moves the code: the top's
            // file leads again.
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump(file), window, cx)
                });
            })
            .expect("jump");
            cx.run_until_parked();
            draw(&mut cx);
            wheel(&mut cx, 120.);
            draw(&mut cx);
            let released = (current(&mut cx), top(&mut cx));
            println!(
                "shots: after a wheel up: current {:?}, top header painted {:?}",
                released.0, released.1
            );
            assert_eq!(
                released.0, released.1,
                "a moving wheel lets the top's file lead"
            );
            // Hub 1332 (Amp): a change step ends a hold; the painted top
            // leads from where it lands. Both directions.
            for key in ["]", "["] {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| {
                        reader.shots_tree(TreeOp::Jump(file), window, cx)
                    });
                })
                .expect("jump");
                cx.run_until_parked();
                draw(&mut cx);
                let held = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_held())
                    .expect("held");
                assert_eq!(held.as_deref(), Some(file), "the jump holds before {key}");
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| reader.shots_press(key, window, cx));
                })
                .expect("step");
                cx.run_until_parked();
                draw(&mut cx);
                let held = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_held())
                    .expect("held");
                let stepped = (current(&mut cx), top(&mut cx));
                println!(
                    "shots: hold on {file}, then {key}: held {held:?}, current {:?}, top header painted {:?}",
                    stepped.0, stepped.1
                );
                assert_eq!(held, None, "{key} ends the hold");
                assert_eq!(stepped.0, stepped.1, "after {key} the painted top leads");
            }
        }
        Act::HoldScrollbar { file } => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            let current = |cx: &mut HeadlessAppContext| {
                cx.update_window(any, |_, _, cx| view.read(cx).shots_follow(cx).0)
                    .expect("follow")
            };
            let top = |cx: &mut HeadlessAppContext| {
                let (_, headers) = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                    .expect("headers");
                painted_top(&headers)
            };
            // Review 8, finding 1 (Amp, hub 1363): a press alone keeps the
            // hold; a scrollbar track click or thumb drag that moves the
            // code lets it go. The vertical bar runs down the code pane's
            // right edge; held at the end, its thumb fills the lower part.
            let held = |cx: &mut HeadlessAppContext| {
                cx.update_window(any, |_, _, cx| view.read(cx).shots_held())
                    .expect("held")
            };
            let rehold = |cx: &mut HeadlessAppContext| {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| {
                        reader.shots_tree(TreeOp::Jump(file), window, cx)
                    });
                })
                .expect("jump");
                cx.run_until_parked();
                draw(cx);
                assert_eq!(held(cx).as_deref(), Some(file), "held again");
            };
            let mouse = |cx: &mut HeadlessAppContext, input: gpui::PlatformInput| {
                cx.update_window(any, |_, window, cx| {
                    window.dispatch_event(input, cx);
                })
                .expect("mouse");
                cx.run_until_parked();
                draw(cx);
            };
            let at = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
            let hover = |x: f32, y: f32| {
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at(x, y),
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                })
            };
            let down = |x: f32, y: f32| {
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position: at(x, y),
                    click_count: 1,
                    ..Default::default()
                })
            };
            let drag = |x: f32, y: f32| {
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: at(x, y),
                    pressed_button: Some(gpui::MouseButton::Left),
                    modifiers: gpui::Modifiers::default(),
                })
            };
            let up = |x: f32, y: f32| {
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position: at(x, y),
                    click_count: 1,
                    ..Default::default()
                })
            };
            // Review 8, nit 4: a wheel packet that moves nothing (its input
            // waits on the next frame), then Collapse loaded files before
            // that frame: the fold is ours and keeps the hold.
            rehold(&mut cx);
            mouse(&mut cx, hover(800., 300.));
            cx.update_window(any, |_, window, cx| {
                let event = gpui::ScrollEvent {
                    position: at(800., 300.),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(0.))),
                    modifiers: gpui::Modifiers::default(),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: gpui::ScrollSource::Pointer,
                };
                window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
            })
            .expect("wheel");
            cx.run_until_parked();
            cx.update_window(any, |_, _, cx| {
                view.update(cx, |reader, cx| reader.shots_fold_loaded(true, cx));
            })
            .expect("collapse");
            cx.run_until_parked();
            draw(&mut cx);
            println!(
                "shots: wheel then Collapse loaded files: held {:?}",
                held(&mut cx)
            );
            assert_eq!(
                held(&mut cx).as_deref(),
                Some(file),
                "the fold keeps the hold"
            );
            cx.update_window(any, |_, _, cx| {
                view.update(cx, |reader, cx| reader.shots_fold_loaded(false, cx));
            })
            .expect("expand");
            cx.run_until_parked();
            draw(&mut cx);
            let bar = scene.width - 8.;
            let thumb = scene.height * 0.62;
            let track = 100.;
            rehold(&mut cx);
            let line_before = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_top_line(cx))
                .expect("top line");
            // A press on the code, then on the thumb, each let go unmoved.
            for (x, y, what) in [(800., 300., "code"), (bar, thumb, "thumb")] {
                mouse(&mut cx, hover(x, y));
                mouse(&mut cx, down(x, y));
                mouse(&mut cx, up(x, y));
                let line = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_top_line(cx))
                    .expect("top line");
                println!(
                    "shots: a press on the {what}: held {:?}, top line {line:?}",
                    held(&mut cx)
                );
                assert_eq!(line, line_before, "a press on the {what} moved nothing");
                assert_eq!(
                    held(&mut cx).as_deref(),
                    Some(file),
                    "a press alone on the {what}"
                );
            }
            // A track click above the thumb jumps the code up.
            mouse(&mut cx, hover(bar, track));
            mouse(&mut cx, down(bar, track));
            mouse(&mut cx, up(bar, track));
            let clicked = (held(&mut cx), current(&mut cx), top(&mut cx));
            println!(
                "shots: a track click: held {:?}, current {:?}, top header painted {:?}",
                clicked.0, clicked.1, clicked.2
            );
            shoot(&mut cx, any, &format!("{}-track-click", scene.name));
            assert_eq!(clicked.0, None, "a track click that moved the code");
            assert_eq!(clicked.1, clicked.2, "after it the painted top leads");
            // A thumb drag up.
            rehold(&mut cx);
            mouse(&mut cx, hover(bar, thumb));
            mouse(&mut cx, down(bar, thumb));
            for y in [thumb - 80., thumb - 200., track] {
                mouse(&mut cx, drag(bar, y));
            }
            mouse(&mut cx, up(bar, track));
            let dragged = (held(&mut cx), current(&mut cx), top(&mut cx));
            println!(
                "shots: a thumb drag: held {:?}, current {:?}, top header painted {:?}",
                dragged.0, dragged.1, dragged.2
            );
            shoot(&mut cx, any, &format!("{}-thumb-drag", scene.name));
            assert_eq!(dragged.0, None, "a drag that moved the code");
            assert_eq!(dragged.1, dragged.2, "after it the painted top leads");
        }
        Act::JumpBack => reader_scenes::jump_back(&mut cx, any, &view, &scene),
        Act::YourTurn => reader_scenes::your_turn(&mut cx, any, &view, &scene),
        Act::HoldThread { file, thread } => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..3 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            let state = |cx: &mut HeadlessAppContext| {
                let held = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_held())
                    .expect("held");
                let current = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_follow(cx).0)
                    .expect("follow");
                let (_, headers) = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                    .expect("headers");
                (held, current, painted_top(&headers))
            };
            draw(&mut cx);
            let mut reached = None;
            for _ in 0..4 {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| reader.shots_press("shift-n", window, cx));
                })
                .expect("shift-n");
                cx.run_until_parked();
                draw(&mut cx);
                let now = state(&mut cx);
                println!(
                    "shots: Shift+N: held {:?}, current {:?}, top header painted {:?}",
                    now.0, now.1, now.2
                );
                if now.1.as_deref() == Some(file) || now.0.as_deref() == Some(file) {
                    reached = Some(now);
                    break;
                }
            }
            shoot(&mut cx, any, &format!("{}-shift-n", scene.name));
            let (held, current, top) = reached.expect("Shift+N reached the thread's file");
            assert_eq!(held.as_deref(), Some(file), "the thread's file is held");
            assert_eq!(current.as_deref(), Some(file), "and current");
            assert_ne!(top.as_deref(), Some(file), "the code clamped short of it");
            // Hidden, then its header's Show.
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump("src/copied.rs"), window, cx)
                });
            })
            .expect("jump away");
            cx.run_until_parked();
            draw(&mut cx);
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.hide_card(thread, window, cx));
            })
            .expect("hide");
            draw(&mut cx);
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_show_hidden(&[thread.to_owned()], window, cx)
                });
            })
            .expect("show");
            draw(&mut cx);
            let shown = state(&mut cx);
            println!(
                "shots: Show: held {:?}, current {:?}, top header painted {:?}",
                shown.0, shown.1, shown.2
            );
            assert_eq!(
                shown.0.as_deref(),
                Some(file),
                "Show holds the thread's file"
            );
            assert_eq!(shown.1.as_deref(), Some(file), "and it is current");
        }
        Act::Resume { path, held } => {
            for _ in 0..3 {
                cx.update_window(any, |_, window, cx| {
                    window.refresh();
                    let arena = window.draw(cx);
                    arena.clear(cx);
                })
                .expect("draw");
                cx.run_until_parked();
            }
            let now = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_held())
                .expect("held");
            let current = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_follow(cx).0)
                .expect("follow");
            let (_, headers) = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                .expect("headers");
            let top = painted_top(&headers);
            println!(
                "shots: resumed at {path}: held {now:?}, current {current:?}, top header painted {top:?}"
            );
            assert_eq!(now.as_deref(), held, "the resumed file is held");
            match held {
                Some(file) => {
                    assert_eq!(current.as_deref(), Some(file), "it is current");
                    assert_ne!(top.as_deref(), Some(file), "the code clamped short of it");
                }
                None => assert_eq!(current, top, "the painted top leads"),
            }
        }
        Act::WheelThenView { step, steps } => {
            for _ in 0..steps {
                cx.update_window(any, |_, window, cx| {
                    let event = gpui::ScrollEvent {
                        position: gpui::point(gpui::px(800.), gpui::px(300.)),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.),
                            gpui::px(-step),
                        )),
                        modifiers: gpui::Modifiers::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    };
                    window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
                })
                .expect("wheel");
                cx.run_until_parked();
                for _ in 0..2 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            }
            shoot(&mut cx, any, &format!("{}-before", scene.name));
            let (before, follow) = cx
                .update_window(any, |_, _, cx| {
                    let reader = view.read(cx);
                    (reader.shots_viewed(), reader.shots_follow(cx))
                })
                .expect("viewed");
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.shots_press("v", window, cx));
            })
            .expect("v");
            cx.run_until_parked();
            for _ in 0..2 {
                cx.update_window(any, |_, window, cx| {
                    window.refresh();
                    let arena = window.draw(cx);
                    arena.clear(cx);
                })
                .expect("draw");
                cx.run_until_parked();
            }
            let after = cx
                .update_window(any, |_, _, cx| view.read(cx).shots_viewed())
                .expect("viewed");
            let changed: Vec<&String> = after.iter().filter(|p| !before.contains(p)).collect();
            println!("shots: after {steps} steps the follow read {follow:?}; v marked {changed:?}");
            shoot(&mut cx, any, &format!("{}-after", scene.name));
        }
        Act::ScrollProbe {
            step,
            count,
            frames,
        } => {
            let dir = out_dir().join(format!("{}-probe", scene.name));
            if frames {
                std::fs::create_dir_all(&dir).expect("probe dir");
            }
            let mut wrong = Vec::new();
            let mut n = 0usize;
            for (sign, label) in [(-1f32, "down"), (1f32, "up")] {
                for _ in 0..count {
                    cx.update_window(any, |_, window, cx| {
                        let event = gpui::ScrollEvent {
                            position: gpui::point(gpui::px(800.), gpui::px(300.)),
                            delta: gpui::ScrollDelta::Pixels(gpui::point(
                                gpui::px(0.),
                                gpui::px(sign * step),
                            )),
                            modifiers: gpui::Modifiers::default(),
                            touch_phase: gpui::TouchPhase::Moved,
                            source: gpui::ScrollSource::Pointer,
                        };
                        window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
                    })
                    .expect("wheel");
                    cx.run_until_parked();
                    for _ in 0..2 {
                        cx.update_window(any, |_, window, cx| {
                            window.refresh();
                            let arena = window.draw(cx);
                            arena.clear(cx);
                        })
                        .expect("draw");
                        cx.run_until_parked();
                    }
                    let (current, new, old) = cx
                        .update_window(any, |_, _, cx| view.read(cx).shots_follow(cx))
                        .expect("follow");
                    let (top, headers) = cx
                        .update_window(any, |_, _, cx| view.read(cx).shots_headers())
                        .expect("headers");
                    let shown = painted_top(&headers);
                    let short = |p: &str| prmarmot_core::reader::files::short_name(p).to_owned();
                    // The header instances in the top slot, for the record:
                    // the pinned copy's visible height and the next one's gap.
                    let near: Vec<String> = headers
                        .iter()
                        .filter(|h| h.3 < top + 2. * h.2)
                        .map(|h| format!("{}@{:+.1}/{:.1}", short(&h.0), h.1 - top, h.4 - h.3))
                        .collect();
                    println!(
                        "probe {n:03} {label} tree={} header={} new={new} old={old} [{}]",
                        current.as_deref().map_or("-".to_owned(), short),
                        shown.as_deref().map_or("-".to_owned(), short),
                        near.join(" ")
                    );
                    if current != shown {
                        wrong.push(n);
                    }
                    if frames {
                        cx.capture_screenshot(any)
                            .expect("capture")
                            .save(dir.join(format!("{n:03}.png")))
                            .expect("probe png");
                    }
                    n += 1;
                }
            }
            assert!(
                wrong.is_empty(),
                "the current file is not the painted top header at steps {wrong:?}"
            );
        }
        Act::HideThenShow(id) => {
            let draw = |cx: &mut HeadlessAppContext| {
                for _ in 0..3 {
                    cx.update_window(any, |_, window, cx| {
                        window.refresh();
                        let arena = window.draw(cx);
                        arena.clear(cx);
                    })
                    .expect("draw");
                    cx.run_until_parked();
                }
            };
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.hide_card(id, window, cx));
            })
            .expect("hide");
            draw(&mut cx);
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_show_hidden(&[id.to_owned()], window, cx)
                });
            })
            .expect("show");
            draw(&mut cx);
            let at = cx
                .update_window(any, |_, window, cx| view.read(cx).shots_focus(window, cx))
                .expect("focus");
            println!("shots: after the header's Show, focus on {at}");
            assert_eq!(at, "thread entry");
        }
        Act::Hide(ids) => {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    for id in ids {
                        reader.hide_card(id, window, cx);
                    }
                });
            })
            .expect("hide");
        }
        Act::Open(path, ids) => {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump(path), window, cx);
                    for id in ids {
                        reader.shots_open_card(id, window, cx);
                    }
                });
            })
            .expect("open");
        }
        Act::OpenDetails(path, ids, details) => {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Jump(path), window, cx);
                    for id in ids {
                        reader.shots_open_card(id, window, cx);
                    }
                });
            })
            .expect("open");
            // Drawn closed first, so the open picture shows a drawn view
            // drawing again when the set changes.
            cx.run_until_parked();
            cx.update_window(any, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                for key in details {
                    crate::reader::markdown::toggle_details(key, window, cx);
                }
            })
            .expect("open details");
        }
        Act::Select(path, start, end) => {
            cx.update(|cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_select(
                        path,
                        gpui_component::diff::DiffSide::Modified,
                        start,
                        end,
                        cx,
                    )
                })
            });
        }
    }
    cx.run_until_parked();
    if std::env::var_os("PRMARMOT_SHOTS_TIME").is_some() {
        time_draws(&mut cx, any, &scene.name, 30);
    }
    let path = shoot(&mut cx, any, &scene.name);
    std::env::remove_var("PRMARMOT_DEMO_READER");
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn reader_unified_light_and_dark() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    let id = fixture
        .file_name()
        .map_or("fixture".into(), |n| n.to_string_lossy().into_owned());
    for theme in ["light", "dark"] {
        let scene = Reader {
            theme,
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Nothing,
            width: 1440.,
            height: 1000.,
            name: format!("reader-{id}-unified-{theme}"),
        };
        assert!(reader(scene, &fixture).exists());
    }
}

/// Every picture reads one clock and one zone, whatever the day and the
/// machine: the board's ages against the demo's moment, a time of day in
/// UTC (the reader's comment times, the conversation's).
#[test]
fn every_scene_reads_the_demo_clock_in_utc() {
    let _home = isolate(&demo_config("light"));
    let pinned = chrono::DateTime::parse_from_rfc3339(SHOTS_NOW).expect("moment");
    assert_eq!(crate::table::board_now(), pinned);
    let comment = chrono::DateTime::parse_from_rfc3339("2026-12-11T09:12:00Z").expect("time");
    assert_eq!(
        comment
            .with_timezone(&chrono::Local)
            .format("%b %-d, %H:%M")
            .to_string(),
        "Dec 11, 09:12"
    );
}

/// Hub 1345 (Oliver, 2026-12-09): someone else's PRs that wait on their
/// author alone (a conflict, a branch that cannot be rebased, open threads)
/// beside an ordinary approved one, in All open, Classic light and dark.
#[test]
fn board_waits_on_its_author() {
    for theme in ["light", "dark"] {
        board_scene(&BoardScene {
            theme,
            skin: "classic",
            width: 1440.,
            select: None,
            hover: None,
            reading: None,
            waiting: true,
            name: format!("board-waits-on-author-{theme}"),
            then: Then::Nothing,
        });
    }
}

/// Roadmap item 12: which requested review in a stack to read first, and
/// what an approved upper layer builds on.
#[derive(Clone, Copy, PartialEq)]
enum StackScene {
    /// Two layers of one native stack, both asking for your review.
    Chain,
    /// Two branches on a third nobody asked you to review.
    Siblings,
    /// Your own stack, its upper layer approved.
    Approved,
    /// The same, with a filter that hides the lower layer.
    ApprovedFiltered,
}

/// The stacks board (`PRMARMOT_DEMO_STACKS`) in one view, the scene's PR
/// selected with Details open. Asserts what the rows and Details say.
fn stack_scene(scene: StackScene, theme: &str, width: f32, position: &str) -> PathBuf {
    let view = match scene {
        StackScene::Chain | StackScene::Siblings => "review",
        StackScene::Approved | StackScene::ApprovedFiltered => "authored",
    };
    let config = format!("details_position = \"{position}\"\n{}", demo_config(theme))
        .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/stacks\"")
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", &format!("view = \"{view}\""));
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_STACKS", "1");
    // One clock for the demo's timestamps and the board's ages, and no zone:
    // Details' "Waiting … (since 2026-12-09 15:00)" is a wall-clock time.
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
    // Nothing snoozed or marked by the demo's seed.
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
        let board = state.read(cx);
        !board.rows.is_empty() && board.last_synced.is_some()
    });
    let any: gpui::AnyWindowHandle = window.into();
    let id_of = |cx: &mut HeadlessAppContext, number: u64| {
        cx.update(|cx| {
            state
                .read(cx)
                .rows
                .iter()
                .find(|row| row.number == number)
                .map(|row| row.id.clone())
                .unwrap_or_else(|| panic!("#{number} is not loaded"))
        })
    };
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    if scene == StackScene::ApprovedFiltered {
        cx.update_window(any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_search("balances", window, cx))
        })
        .expect("search");
        settle(&mut cx, Duration::from_secs(5), |_| true);
    }
    let selected = match scene {
        StackScene::Chain => 541,
        StackScene::Siblings => 552,
        StackScene::Approved | StackScene::ApprovedFiltered => 562,
    };
    let selected_id = id_of(&mut cx, selected);
    cx.update_window(any, |_, _, cx| {
        table.update(cx, |table, cx| {
            let ix = table
                .delegate()
                .display_index_of_id(&selected_id)
                .expect("the scene's PR is drawn");
            table.set_selected_row(ix, cx);
            cx.notify();
        });
        root.update(cx, |app, cx| app.shots_open_details(cx));
    })
    .expect("select");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    // What the rows say, read as a screen reader reads them.
    let first = |cx: &mut HeadlessAppContext, number: u64| {
        let id = id_of(cx, number);
        cx.update(|cx| {
            table
                .read(cx)
                .delegate()
                .order_of(&id)
                .is_some_and(prmarmot_core::stack_order::StackOrder::review_first)
        })
    };
    match scene {
        StackScene::Chain => {
            assert!(first(&mut cx, 541), "#541 reads first");
            assert!(!first(&mut cx, 542), "#542 does not");
            assert!(first(&mut cx, 571), "#571 reads first");
            assert!(!first(&mut cx, 572), "#572 does not");
            // Details' wall-clock time follows the pinned clock, not this
            // run's: the picture is the same on every run, in every zone.
            let lines = cx.update(|cx| {
                let row = state
                    .read(cx)
                    .rows
                    .iter()
                    .find(|row| row.number == 541)
                    .cloned()
                    .expect("#541 is loaded");
                prmarmot_core::detail::detail_lines(
                    &row,
                    prmarmot_core::board::Mode::Review,
                    crate::table::board_now(),
                    crate::table::waiting_offset_secs(&row),
                )
            });
            assert!(
                lines
                    .iter()
                    .any(|line| line.ends_with("21h (since 2026-12-09 15:00)")),
                "{lines:?}"
            );
        }
        StackScene::Siblings => {
            for number in [551, 552, 553] {
                assert!(!first(&mut cx, number), "#{number} has no cue");
            }
        }
        StackScene::Approved | StackScene::ApprovedFiltered => {
            let id = id_of(&mut cx, 562);
            let order = cx.update(|cx| table.read(cx).delegate().order_of(&id).cloned());
            assert_eq!(
                order.and_then(|order| order.builds_on).map(|on| on.number),
                Some(561),
                "#562 builds on #561"
            );
            let lower_shown = id_of(&mut cx, 561);
            let shown = cx.update(|cx| table.read(cx).delegate().row_by_id(&lower_shown).is_some());
            assert_eq!(shown, scene == StackScene::Approved, "#561 on the board");
        }
    }
    // Details' stack lines sit below its fold: draw once so the pane knows
    // its height, then scroll it to the end.
    cx.update_window(any, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        arena.clear(cx);
        root.update(cx, |app, cx| app.shots_details_to_bottom(cx));
    })
    .expect("scroll details");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    let path = shoot(
        &mut cx,
        any,
        &format!(
            "stack-order-{}-{}-{theme}",
            match scene {
                StackScene::Chain if position == "right" => "chain-right",
                StackScene::Chain => "chain",
                StackScene::Siblings => "siblings",
                StackScene::Approved => "approved",
                StackScene::ApprovedFiltered => "approved-filtered",
            },
            width as u32
        ),
    );
    // What the cells drew (hub 1549), read back from the last frame.
    let drawn = |cx: &mut HeadlessAppContext, number: u64| {
        let id = id_of(cx, number);
        cx.update(|cx| {
            table
                .read(cx)
                .delegate()
                .shots_drawn
                .get(&id)
                .cloned()
                .unwrap_or_default()
        })
    };
    match scene {
        StackScene::Chain => {
            let compact = width < crate::table::COMPACT_MAX || position == "right";
            let widths = cx.update(|cx| table.read(cx).delegate().column_widths());
            assert_eq!(
                widths[2] == px(36.),
                compact,
                "CI at {width} pt, {position}"
            );
            let (add, write) = (drawn(&mut cx, 541), drawn(&mut cx, 542));
            println!(
                "shots: {width} {position} #541 cue={} {:?}; #542 {:?}",
                add.cue, add.title, write.title
            );
            // Both layouts leave enough room for the cue and the words
            // that distinguish the two layers, even with Details open.
            assert!(add.cue, "#541's cue at {width} pt");
            assert!(
                add.title.starts_with("Ledger: add the entry schema"),
                "{:?}",
                add.title
            );
            assert!(!write.cue, "#542 must not read first at {width} pt");
            assert_eq!(write.title, "Ledger: write entries in batches");
            assert!(drawn(&mut cx, 571).cue, "#571's cue at {width} pt");
            // Compare selected, hovered and idle. Only the wide board
            // (1440 with Details below) can shorten a title for Diff.
            let other = id_of(&mut cx, 552);
            for hover in [true, false] {
                cx.update_window(any, |_, window, cx| {
                    table.update(cx, |table, cx| {
                        let rows = table.delegate();
                        let ix = rows.display_index_of_id(&other).expect("#552");
                        let first = rows.display_index_of_id(&selected_id).expect("#541");
                        table.set_selected_row(ix, cx);
                        table.delegate_mut().shots_hover(hover.then_some(first));
                        cx.notify();
                    });
                    window.refresh();
                    let arena = window.draw(cx);
                    arena.clear(cx);
                })
                .expect("move the selection");
                let after = drawn(&mut cx, 541);
                assert!(after.cue, "#541 lost its cue at {width} pt, hover={hover}");
                if compact {
                    assert_eq!(after.title, add.title, "{width} pt, hover={hover}");
                }
            }
        }
        StackScene::Approved => {
            let fact = drawn(&mut cx, 562).fact;
            println!("shots: {width} #562 fact {fact:?}");
            // Whole or absent, never cut; whole when there is room.
            assert!(
                fact.as_deref()
                    .is_none_or(|f| f == " · Lower layer #561 is open"),
                "{fact:?}"
            );
            if width >= 1000. {
                assert!(fact.is_some(), "the fact returns at {width} pt");
            }
        }
        StackScene::Siblings | StackScene::ApprovedFiltered => {}
    }
    // Details' Show chip: the lower layer becomes the selected row.
    if scene == StackScene::Approved {
        let lower = id_of(&mut cx, 561);
        cx.update_window(any, |_, window, cx| {
            root.update(cx, |app, cx| app.reveal_pr(&lower, window, cx))
        })
        .expect("reveal");
        settle(&mut cx, Duration::from_secs(5), |_| true);
        let now = cx.update(|cx| {
            let table = table.read(cx);
            table
                .selected_row()
                .and_then(|ix| table.delegate().row(ix))
                .map(|row| row.number)
        });
        assert_eq!(now, Some(561), "Show #561 selected the lower layer");
    }
    std::env::remove_var("PRMARMOT_DEMO_STACKS");
    std::env::remove_var("PRMARMOT_DEMO_NOW");
    let _ = std::fs::remove_dir_all(home);
    path
}

#[test]
fn stack_reading_order() {
    for theme in ["light", "dark"] {
        for width in [900., 1440.] {
            for scene in [
                StackScene::Chain,
                StackScene::Siblings,
                StackScene::Approved,
            ] {
                stack_scene(scene, theme, width, "auto");
            }
        }
        stack_scene(StackScene::Chain, theme, 1440., "right");
        stack_scene(StackScene::ApprovedFiltered, theme, 1440., "auto");
    }
}

#[test]
fn board_light_and_dark() {
    for theme in ["light", "dark"] {
        assert!(board(theme).exists());
    }
}

/// Hub 1222/1240 (c): the throwaway Blue/orange row fills. Unified and
/// Split, both appearances; the top of the fixture holds a pure addition,
/// a replacement with word fills and a pure removal. A narrow Split wraps
/// rows; Find shows its marks and current match over the fills; a
/// selected line sits over them.
#[test]
fn row_fills_blue_orange() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    let ci = "src/tools/rust-analyzer/.github/workflows/ci.yaml";
    let mut scenes = Vec::new();
    for theme in ["light", "dark"] {
        for (layout, split, width) in [
            ("unified", false, 1440.),
            ("split", true, 1440.),
            ("split-narrow", true, 1000.),
        ] {
            scenes.push(Reader {
                theme,
                colors: "blue-orange",
                split,
                comments: crate::reader::Comments::Expanded,
                act: Act::Nothing,
                width,
                height: 1000.,
                name: format!("fills-blue-orange-{layout}-{theme}"),
            });
        }
        scenes.push(Reader {
            theme,
            colors: "blue-orange",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Find("proc-macro-srv-cli"),
            width: 1440.,
            height: 1000.,
            name: format!("fills-blue-orange-find-{theme}"),
        });
        scenes.push(Reader {
            theme,
            colors: "blue-orange",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Select(ci, 78, 79),
            width: 1440.,
            height: 1000.,
            name: format!("fills-blue-orange-selected-{theme}"),
        });
    }
    for scene in scenes {
        assert!(reader(scene, &fixture).exists());
    }
}

/// Hub 1240 (e): Review beside Use app colours on the same hunks (the
/// app scenes are `reader_unified_light_and_dark`).
#[test]
fn review_scheme() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    for theme in ["light", "dark"] {
        let scene = Reader {
            theme,
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Nothing,
            width: 1440.,
            height: 1000.,
            name: format!("fills-review-unified-{theme}"),
        };
        assert!(reader(scene, &fixture).exists());
    }
}

/// Hub 1238: the Files list as a tree. Open, viewed marks and folds with
/// the keyboard cursor, a path filter, Unviewed only, an empty filter, the
/// narrow picker, and dark.
#[test]
fn files_tree() {
    use prmarmot_core::reader::tree::Key;
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };

    const MARKED: &[TreeOp] = &[
        TreeOp::View("src/tools/rust-analyzer/Cargo.lock"),
        TreeOp::View("src/tools/rust-analyzer/crates/hir-def/src/attrs.rs"),
        TreeOp::View("src/tools/rust-analyzer/crates/hir-def/src/lib.rs"),
        TreeOp::Fold("src/tools/rust-analyzer/crates/hir-ty", false),
        TreeOp::Fold("src/tools/rust-analyzer/crates/hir-expand", false),
        TreeOp::Focus,
        TreeOp::Key(Key::Down),
        TreeOp::Key(Key::Down),
        TreeOp::Key(Key::Down),
        TreeOp::Key(Key::Down),
    ];

    let scenes: Vec<(&str, f32, &'static [TreeOp])> = vec![
        ("tree-open-light", 1440., &[]),
        ("tree-marked-light", 1440., MARKED),
        ("tree-marked-dark", 1440., MARKED),
        ("tree-filter-light", 1440., &[TreeOp::Filter("lib.rs")]),
        (
            "tree-unviewed-light",
            1440.,
            &[
                TreeOp::View("src/tools/rust-analyzer/Cargo.lock"),
                TreeOp::View("src/tools/rust-analyzer/Cargo.toml"),
                TreeOp::UnviewedOnly,
            ],
        ),
        ("tree-empty-light", 1440., &[TreeOp::Filter("zzz-nothing")]),
        (
            "tree-reading-light",
            1440.,
            &[
                TreeOp::Jump("src/tools/rust-analyzer/crates/hir-ty/src/lower.rs"),
                TreeOp::Fold("src/tools/rust-analyzer/crates/hir-ty", false),
            ],
        ),
        ("tree-picker-light", 760., &[TreeOp::Picker]),
    ];
    for (name, width, ops) in scenes {
        reader(
            Reader {
                theme: if name.ends_with("dark") {
                    "dark"
                } else {
                    "light"
                },
                colors: "review",
                split: false,
                comments: crate::reader::Comments::Expanded,
                act: Act::Tree(ops),
                width,
                height: 1000.,
                name: name.into(),
            },
            &fixture,
        );
    }
}

/// Hub 1245 #1 and #4 through the real reader: scrolls and plain renders
/// reuse the tree; each thing it shows rebuilds it; a branch opening above
/// the list's top keeps that row on top.
#[test]
fn files_tree_audit() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::TreeAudit,
            width: 1440.,
            height: 1000.,
            name: "tree-audit-light".into(),
        },
        &fixture,
    );
}

/// Amp 1244 #6: every change letter (A, M, D, R, C) and a file changed
/// since it was viewed, from a small fixture named by
/// `PRMARMOT_SHOTS_KINDS`; light and dark.
#[test]
fn files_tree_kinds() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; change kinds skipped");
        return;
    };
    const MARKS: &[TreeOp] = &[TreeOp::View("docs/guide.md"), TreeOp::Changed("src/lib.rs")];
    for theme in ["light", "dark"] {
        reader(
            Reader {
                theme,
                colors: "review",
                split: false,
                comments: crate::reader::Comments::Expanded,
                act: Act::Tree(MARKS),
                width: 1200.,
                height: 520.,
                name: format!("tree-kinds-{theme}"),
            },
            &fixture,
        );
    }
}

/// Hub 1302: long names cut in the middle keep their ends at the rail's
/// width (rust-lang/rust#167106, `tests/ui/resolve`: `…packed.rs` and
/// `…packed.stderr`), from the fixture named by `PRMARMOT_SHOTS_NAMES`;
/// light and dark.
#[test]
fn files_tree_long_names() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_NAMES").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_NAMES unset; long names skipped");
        return;
    };
    for theme in ["light", "dark"] {
        reader(
            Reader {
                theme,
                colors: "app",
                split: false,
                comments: crate::reader::Comments::Expanded,
                act: Act::Tree(&[TreeOp::Jump(
                    "tests/ui/resolve/proc_macro_generated_packed.rs",
                )]),
                width: 1200.,
                height: 640.,
                name: format!("tree-long-names-{theme}"),
            },
            &fixture,
        );
    }
}

/// Hub 1302: jumping to a file below the view leaves the tree on it, not
/// on the file before it (the kit names the line above a landing until it
/// is laid out).
#[test]
fn a_jump_leaves_the_tree_on_its_file() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_NAMES").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_NAMES unset; jump follow skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::JumpFollows("tests/ui/resolve/proc_macro_generated_packed.rs"),
            width: 1200.,
            height: 640.,
            name: "jump-follows-light".into(),
        },
        &fixture,
    );
}

/// Hub 1302: a deleted file at the code's top is the file the tree names,
/// though it has no line on the new side.
#[test]
fn a_deleted_file_at_the_top_is_the_tree_s() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_DELETED").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_DELETED unset; deleted-file follow skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::JumpFollows("src/old_module.rs"),
            width: 1200.,
            height: 640.,
            name: "deleted-follows-light".into(),
        },
        &fixture,
    );
}

/// Hub 1302, 1318: across #167106's diagnostics.rs -> lib.rs boundary,
/// wheel down and back up in 6 pt steps; at every step the current file
/// must be the file whose header the painted top shows (frames saved with
/// PRMARMOT_SHOTS_PROBE_FRAMES).
#[test]
fn files_follow_probe() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_NAMES").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_NAMES unset; follow probe skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::ScrollProbe {
                step: 6.,
                count: 64,
                frames: std::env::var_os("PRMARMOT_SHOTS_PROBE_FRAMES").is_some(),
            },
            width: 1200.,
            height: 640.,
            name: "follow-probe-light".into(),
        },
        &fixture,
    );
}

/// Hub 1318 (Amp's ruling d): the tree's three states at once. Current A
/// (src/lib.rs, read from the tree: the stroke), keyboard focus C (the
/// cursor two rows on, at new_module.rs... then old_module.rs: the ring),
/// hover B (copied.rs: the fill); then the pointer on A itself, whose
/// stroke must stay. Light and dark.
#[test]
fn files_tree_states() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; tree states skipped");
        return;
    };
    use prmarmot_core::reader::tree::Key;
    const STATES: &[TreeOp] = &[
        TreeOp::Jump("src/lib.rs"),
        TreeOp::Focus,
        TreeOp::Key(Key::Down),
        TreeOp::Key(Key::Down),
        TreeOp::Hover(150., 190.),
    ];
    const ON_CURRENT: &[TreeOp] = &[TreeOp::Jump("src/lib.rs"), TreeOp::Hover(150., 214.)];
    for theme in ["light", "dark"] {
        for (ops, what) in [(STATES, "states"), (ON_CURRENT, "hover-current")] {
            reader(
                Reader {
                    theme,
                    colors: "app",
                    split: false,
                    comments: crate::reader::Comments::Expanded,
                    act: Act::Tree(ops),
                    width: 1200.,
                    height: 640.,
                    name: format!("tree-{what}-{theme}"),
                },
                &fixture,
            );
        }
    }
}

/// Hub 1318 (Amp's ruling b): the acceptance, on the fixture with every
/// change kind, whose last file (src/renamed.rs) is short.
#[test]
fn a_jump_to_the_last_short_file_holds_it() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; hold at the end skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::HoldAtEnd {
                file: "src/renamed.rs",
                before: "src/old_module.rs",
            },
            width: 1200.,
            height: 640.,
            name: "hold-at-end-light".into(),
        },
        &fixture,
    );
}

/// Hub 1401, item 4: one hold scene on the kinds fixture (or, for Load
/// file, the kinds fixture with a lockfile added last).
fn hold_via(file: &'static str, via: Via, name: &str) {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; {name} skipped");
        return;
    };
    let fixture = match via {
        Via::Load => with_lockfile(&fixture),
        _ => fixture,
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::HoldVia { file, via },
            width: 1200.,
            height: 640.,
            name: name.into(),
        },
        &fixture,
    );
}

/// `.` to the last, short file holds it.
#[test]
fn next_file_holds_the_last_short_file() {
    // docs/guide.md leads; five steps reach src/renamed.rs.
    hold_via("src/renamed.rs", Via::Next(5), "hold-next-file-light");
}

/// The picker's Enter on the last, short file holds it.
#[test]
fn the_picker_holds_the_last_short_file() {
    hold_via(
        "src/renamed.rs",
        Via::Picker("renamed"),
        "hold-picker-light",
    );
}

/// A Find match in the last, short file holds it.
#[test]
fn a_find_match_holds_the_last_short_file() {
    hold_via("src/renamed.rs", Via::Find("fn renamed"), "hold-find-light");
}

/// Hub 1411, Task 3: Load remaining files loads what fits, in diff order,
/// skips what does not and tries later smaller files, keeps the reading
/// position, the Viewed marks and the person's folds, and says what it did.
#[test]
fn load_remaining_files_loads_what_fits_and_keeps_the_place() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; load remaining skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::LoadRemaining,
            width: 1200.,
            height: 640.,
            name: "load-remaining-light".into(),
        },
        &with_kept_files(&fixture),
    );
}

/// Hub 1411, Task 3: resident memory around one Load remaining files on
/// `PRMARMOT_SHOTS_RSS` (a fixture with files kept for Load file). Debug and
/// headless: a figure to compare with itself, not a claim.
#[test]
fn load_remaining_files_rss() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_RSS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_RSS unset; load remaining RSS skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::MeasureRemaining,
            width: 1440.,
            height: 1000.,
            name: "load-remaining-rss-light".into(),
        },
        &fixture,
    );
}

/// Load file on the last, short file holds it.
#[test]
fn load_file_holds_the_last_short_file() {
    hold_via("src/yarn.lock", Via::Load, "hold-load-file-light");
}

/// Review 8, finding 1 (Amp, hub 1363): the scrollbar lets a held file go
/// when it moves the code, and a press alone does not; nit 4 on the way.
#[test]
fn a_scrollbar_move_releases_a_held_file() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; scrollbar hold skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::HoldScrollbar {
                file: "src/renamed.rs",
            },
            width: 1200.,
            height: 640.,
            name: "hold-scrollbar-light".into(),
        },
        &fixture,
    );
}

/// Review 8, finding 2 (Amp, hub 1363): a thread in the last, short file
/// holds its file, by Shift+N and by its header's Show. The fixture is the
/// change-kinds one with a thread on src/lib.rs and one on src/renamed.rs.
#[test]
fn a_thread_in_the_last_short_file_holds_it() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS_THREADS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS_THREADS unset; thread hold skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::HoldThread {
                file: "src/renamed.rs",
                thread: "PRRT_ren",
            },
            width: 1200.,
            height: 640.,
            name: "hold-thread-light".into(),
        },
        &fixture,
    );
}

/// Hub 1363 (Amp): a saved place in the last, short file holds it; one
/// whose file is gone opens at the default position and follows the top.
#[test]
fn a_resumed_place_holds_its_file_when_it_resolves() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_KINDS").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_KINDS unset; resume hold skipped");
        return;
    };
    for (path, held, name) in [
        (
            "src/renamed.rs",
            Some("src/renamed.rs"),
            "resume-held-light",
        ),
        ("src/gone.rs", None, "resume-gone-light"),
    ] {
        reader(
            Reader {
                theme: "light",
                colors: "app",
                split: false,
                comments: crate::reader::Comments::Expanded,
                act: Act::Resume { path, held },
                width: 1200.,
                height: 640.,
                name: name.into(),
            },
            &fixture,
        );
    }
}

/// Hub 1318 probe: at #167106's step 49 (lib.rs's header drawn at the
/// top), which file `v` marks.
#[test]
#[ignore = "an investigation probe (hub 1318): run by name"]
fn files_v_at_step_49() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_NAMES").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_NAMES unset; v probe skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::WheelThenView {
                step: 6.,
                steps: 50,
            },
            width: 1200.,
            height: 640.,
            name: "v-at-49-light".into(),
        },
        &fixture,
    );
}

/// Hub 1238: above 200 files only the way to the entry file opens.
#[test]
fn files_tree_compact() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_BIG").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_BIG unset; compact tree skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Nothing,
            width: 1440.,
            height: 1000.,
            // Named by its fixture: the 3,000-file synthetic one is not a
            // real pull request (Amp 1244).
            name: format!(
                "tree-compact-{}-light",
                fixture
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
        },
        &fixture,
    );
}

/// Review b8ef629 #8: Collapse all leaves focus on a chevron that still
/// draws; Hide all hands it to the code.
#[test]
fn comments_all_at_once_keep_focus_on_what_still_draws() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::CollapseThenHide("PRRT_a"),
            width: 1440.,
            height: 1000.,
            name: "focus-collapse-then-hide".into(),
        },
        &fixture,
    );
}

/// Hub 1240 (d): hidden threads. One hidden thread is the bubble in the
/// marker lane and "Show 1 hidden thread" in its file's header; two on
/// different rows are two bubbles; in a narrow Split the lane beside the
/// code; Hide all leaves the footer's "Comments hidden · Show".
#[test]
fn hidden_threads() {
    hidden_threads_scenes();
}

/// R16 (hub 1296): back from the first change wraps to the last and says
/// "Last change"; forward from there wraps to the first and says "First
/// change"; ordinary steps say nothing.
#[test]
fn change_steps_name_their_wraps() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    use prmarmot_core::reader::copy::{FIRST_CHANGE, LAST_CHANGE};
    reader(
        Reader {
            theme: "light",
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::StepChanges(&[
                (true, None),
                (false, Some(LAST_CHANGE)),
                (true, Some(FIRST_CHANGE)),
                (true, None),
                (false, None),
            ]),
            width: 1440.,
            height: 1000.,
            name: "change-steps-light".into(),
        },
        &fixture,
    );
}

/// Review 0c5ed7a L4: Show on a header for an outdated thread brings up
/// its Threads entry, and focus with it.
#[test]
fn show_for_an_unplaced_thread_focuses_its_entry() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    reader(
        Reader {
            theme: "light",
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::HideThenShow("PRRT_g"),
            width: 1440.,
            height: 1000.,
            name: "show-unplaced-thread-entry-light".into(),
        },
        &fixture,
    );
}

fn hidden_threads_scenes() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    let mut scenes = Vec::new();
    for theme in ["light", "dark"] {
        scenes.push(Reader {
            theme,
            colors: "review",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Hide(&["PRRT_a"]),
            width: 1440.,
            height: 1000.,
            name: format!("hidden-one-unified-{theme}"),
        });
    }
    scenes.push(Reader {
        theme: "light",
        colors: "review",
        split: false,
        comments: crate::reader::Comments::Expanded,
        act: Act::Hide(&["PRRT_a", "PRRT_b"]),
        width: 1440.,
        height: 1000.,
        name: "hidden-two-unified-light".into(),
    });
    scenes.push(Reader {
        theme: "light",
        colors: "review",
        split: true,
        comments: crate::reader::Comments::Expanded,
        act: Act::Hide(&["PRRT_a"]),
        width: 1000.,
        height: 1000.,
        name: "hidden-one-split-narrow-light".into(),
    });
    scenes.push(Reader {
        theme: "light",
        colors: "review",
        split: false,
        comments: crate::reader::Comments::Hidden,
        act: Act::Nothing,
        width: 1440.,
        height: 1000.,
        name: "hidden-all-unified-light".into(),
    });
    // Hub 1229 #1: the same views with nothing hidden, to compare the
    // code columns with the hidden ones above.
    for (layout, split, width) in [("unified", false, 1440.), ("split-narrow", true, 1000.)] {
        scenes.push(Reader {
            theme: "light",
            colors: "review",
            split,
            comments: crate::reader::Comments::Expanded,
            act: Act::Nothing,
            width,
            height: 1000.,
            name: format!("hidden-none-{layout}-light"),
        });
    }
    for scene in scenes {
        assert!(reader(scene, &fixture).exists());
    }
}

/// The format example of hub 1223, light only.
const SEA_GLASS: &str = r##"{ "name": "Sea glass", "inherits": "review",
  "light": { "palette": {"foam":"#E2F5EF","sea":"#A8E2CF","sand":"#FFF1E5","clay":"#FFD8B5","ink":"#263A40"},
             "highlight": { "diff.added.background":"$foam", "diff.added.word.background":"$sea",
                            "diff.removed.background":"$sand", "diff.removed.word.background":"$clay",
                            "diff.word.foreground":"$ink",
                            "syntax": {"comment":{"color":"$ink","font_style":"italic"},"comment_doc":{"color":"$ink"}} } } }"##;

/// Hub 1223: a user scheme from the diffs folder, light (its own) and dark
/// (no dark variant: Review dark).
#[test]
fn user_scheme() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; reader scenes skipped");
        return;
    };
    for theme in ["light", "dark"] {
        let scene = Reader {
            theme,
            colors: "user:sea-glass",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Nothing,
            width: 1440.,
            height: 1000.,
            name: format!("user-sea-glass-unified-{theme}"),
        };
        assert!(reader(scene, &fixture).exists());
    }
}

/// Hub 1223: Settings > Reading changes > Diff colours with a user scheme
/// in the folder, each choice's preview. The picker lists the built-ins,
/// then the file by its label; the preview follows the choice.
#[test]
fn diff_colours_picker() {
    for (theme, label, syntax_off, name) in [
        ("light", "Use app colours", false, "settings-diff-app-light"),
        ("light", "Review", false, "settings-diff-review-light"),
        (
            "light",
            "Blue/orange",
            false,
            "settings-diff-blue-orange-light",
        ),
        (
            "light",
            "Use app colours",
            true,
            "settings-diff-app-syntax-off-light",
        ),
        (
            "light",
            "Review",
            true,
            "settings-diff-review-syntax-off-light",
        ),
        ("dark", "Review", false, "settings-diff-review-dark"),
        (
            "light",
            "Sea glass · light only",
            false,
            "settings-diff-sea-glass-light",
        ),
        (
            "dark",
            "Sea glass · light only",
            false,
            "settings-diff-sea-glass-dark",
        ),
    ] {
        let reading_settings::Opened {
            mut cx,
            window: any,
            view,
            home,
            ..
        } = reading_settings::open(
            "classic",
            theme,
            1440.,
            860.,
            |home| {
                let diffs = home.join("prmarmot/themes/diffs");
                std::fs::create_dir_all(&diffs).expect("diffs dir");
                std::fs::write(diffs.join("sea-glass.json"), SEA_GLASS).expect("scheme");
            },
            |settings, window, cx| {
                settings.shots_pick_diff(label, window, cx);
                if syntax_off {
                    settings.shots_toggle_syntax(cx);
                }
            },
        );
        // The jump brings the section's heading to the top, the sample and
        // Diff colours right under it: no scrolling back to them.
        settle(&mut cx, Duration::from_secs(5), |_| true);
        let chosen = cx.update(|cx| view.read(cx).shots_diff().key());
        let expected = if label.starts_with("Sea glass") {
            "user:sea-glass"
        } else {
            match label {
                "Review" => "review",
                "Blue/orange" => "blue-orange",
                _ => "app",
            }
        };
        assert_eq!(chosen, expected);
        assert!(shoot(&mut cx, any, name).exists());
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn narrow_board() {
    for skin in ["classic", "glacier"] {
        for theme in ["light", "dark"] {
            for view in ["authored", "review", "all"] {
                let mut config = demo_config(theme)
                    .replace("view = \"authored\"", &format!("view = \"{view}\""));
                if view == "all" {
                    config = config.replace("scope = \"all\"", "scope = \"repo\"");
                }
                let mut widths = vec![900];
                if theme == "light" && view == "authored" {
                    let inset = if skin == "glacier" {
                        crate::skin::SHEET_INSET as u32
                    } else {
                        0
                    };
                    widths.extend([1000, 1119 + inset, 1120 + inset, 1440]);
                }
                for width in widths {
                    board_scene_in(
                        &BoardScene {
                            theme,
                            skin,
                            width: width as f32,
                            select: Some(1),
                            hover: Some(3),
                            reading: None,
                            waiting: false,
                            name: format!("board-{view}-{skin}-{width}-{theme}"),
                            then: match (width, view) {
                                (900, "authored") => {
                                    Then::CheckTitles(&[1842, 415, 418, 416, 414, 413, 412])
                                }
                                (900, "review") => {
                                    Then::CheckTitles(&[527, 528, 524, 529, 526, 525])
                                }
                                (900, "all") => Then::CheckTitles(&[527]),
                                _ => Then::Nothing,
                            },
                        },
                        config.clone(),
                    );
                }
            }
        }
    }
}

#[test]
fn narrow_repo_names_survive_filtering() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    let mut board = open_pr_board_at(&fixture, false, 900.);
    let table = crate::table::SHOTS_TABLE.with(|s| s.borrow().as_ref().unwrap().upgrade().unwrap());
    let root = crate::app::SHOTS_ROOT.with(|s| s.borrow().as_ref().unwrap().upgrade().unwrap());
    let paths = [
        "alpha-east/shared",
        "alpha-west/shared",
        "bravo-east/shared",
        "bravo-west/shared",
        "team/indistinguishable-a",
        "team/indistinguishable-b",
    ];
    board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            state.rows.truncate(paths.len());
            for (row, path) in state.rows.iter_mut().zip(paths) {
                // Namesakes are new PRs, outside the demo's saved snoozes.
                row.id = format!("{path}#{}", row.number);
                row.repo = path.into();
            }
            state.generation += 1;
            cx.notify();
        })
    });
    let labels = |cx: &mut gpui::App| {
        let d = table.read(cx).delegate();
        assert_eq!(d.column_widths()[1], px(76.));
        d.shots_pr_rows()
            .into_iter()
            .map(|ix| {
                let row = d.row(ix).unwrap();
                assert_eq!(d.cell_text(ix, 1).as_deref(), Some(row.repo.as_str()));
                (row.repo.clone(), d.shots_drawn[&row.id].repo.clone())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    settle(&mut board.cx, Duration::from_secs(5), |_| true);
    let all = board.cx.update(labels);
    println!("compact repo labels: {all:?}");
    assert_eq!(
        all.values().collect::<std::collections::HashSet<_>>().len(),
        paths.len()
    );
    for path in &paths[..4] {
        assert!(all[*path].starts_with(&path[..2]));
    }
    shoot(&mut board.cx, board.window, "board-namesakes");
    board
        .cx
        .update_window(board.window, |_, window, cx| {
            table.update(cx, |t, _| t.delegate_mut().shots_drawn.clear());
            root.update(cx, |app, cx| {
                app.shots_search("repo:bravo-east/shared", window, cx)
            });
        })
        .unwrap();
    settle(&mut board.cx, Duration::from_secs(5), |_| true);
    let filtered = board.cx.update(labels);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[paths[2]], all[paths[2]]);
    shoot(&mut board.cx, board.window, "board-namesakes-filtered");
}

#[test]
fn narrow_details() {
    for skin in ["classic", "glacier"] {
        let inset = if skin == "glacier" {
            crate::skin::SHEET_INSET as u32
        } else {
            0
        };
        for (view, theme, position, width) in [
            ("authored", "light", "right", 900),
            ("review", "dark", "right", 900),
            ("all", "light", "right", 900),
            ("authored", "dark", "bottom", 900),
            ("authored", "light", "right", 1209 + inset),
            ("authored", "light", "right", 1210 + inset),
        ] {
            let mut config = format!("details_position = \"{position}\"\n{}", demo_config(theme))
                .replace("view = \"authored\"", &format!("view = \"{view}\""));
            if view == "all" {
                config = config.replace("scope = \"all\"", "scope = \"repo\"");
            }
            board_scene_in(
                &BoardScene {
                    theme,
                    skin,
                    width: width as f32,
                    select: Some(1),
                    hover: Some(3),
                    reading: None,
                    waiting: false,
                    name: format!("details-{position}-{view}-{skin}-{width}-{theme}"),
                    then: Then::Details {
                        two_line: position == "right" && width < 1210 + inset,
                    },
                },
                config,
            );
        }
    }
}

/// Hub 1241: the board's way into the reader in both skins, wide and at
/// 900 pt. The second PR row is selected (its title ends in Diff, the
/// footer says Read changes), the fourth is under the pointer (Diff too);
/// every other row is as it was. Then nothing selected (the footer's
/// disabled control).
#[test]
fn board_reader_entry() {
    for skin in ["classic", "glacier"] {
        for (width, tag) in [(1440., "wide"), (900., "900")] {
            board_scene(&BoardScene {
                theme: "light",
                skin,
                width,
                select: Some(1),
                hover: Some(3),
                reading: None,
                waiting: false,
                name: format!("entry-{skin}-{tag}-light"),
                then: Then::Nothing,
            });
        }
    }
    board_scene(&BoardScene {
        theme: "dark",
        skin: "classic",
        width: 1440.,
        select: Some(1),
        hover: Some(3),
        reading: None,
        waiting: false,
        name: "entry-classic-wide-dark".into(),
        then: Then::Nothing,
    });
    board_scene(&BoardScene {
        theme: "light",
        skin: "classic",
        width: 1440.,
        select: None,
        hover: None,
        reading: None,
        waiting: false,
        name: "entry-classic-none-light".into(),
        then: Then::Nothing,
    });
    // Amp 1244 #6: "Resume" on a selected row with a saved place (the
    // footer says Continue reading), at 900 pt in both skins.
    for skin in ["classic", "glacier"] {
        board_scene(&BoardScene {
            theme: "light",
            skin,
            width: 900.,
            select: Some(1),
            hover: None,
            reading: Some(1),
            waiting: false,
            name: format!("entry-{skin}-900-resume-light"),
            then: Then::Nothing,
        });
    }
}

/// Hub 1364: both shortcut sheets and the multi-select footer, keys
/// spelled as typed.
#[test]
fn key_spelling() {
    board_scene(&BoardScene {
        theme: "light",
        skin: "classic",
        width: 1440.,
        select: Some(1),
        hover: None,
        reading: None,
        waiting: false,
        name: "keys-sheet-light".into(),
        then: Then::Sheet,
    });
    board_scene(&BoardScene {
        theme: "light",
        skin: "classic",
        width: 1440.,
        select: Some(1),
        hover: None,
        reading: None,
        waiting: false,
        name: "keys-reader-sheet-light".into(),
        then: Then::ReaderSheet,
    });
    board_scene(&BoardScene {
        theme: "light",
        skin: "classic",
        width: 1440.,
        select: None,
        hover: None,
        reading: None,
        waiting: false,
        name: "keys-multi-select-light".into(),
        then: Then::Select(&[0, 1, 2]),
    });
}

/// Review b8ef629 #5: headless draw time of the reader on
/// `PRMARMOT_SHOTS_BIG` (a fixture with thousands of files and many
/// threads). Headless Metal, offscreen: NOT comparable with windowed
/// figures, only with itself before and after a change.
#[test]
fn reader_draw_time() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_BIG").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_BIG unset; draw time skipped");
        return;
    };
    std::env::set_var("PRMARMOT_SHOTS_TIME", "1");
    let scene = Reader {
        theme: "light",
        colors: "review",
        split: false,
        comments: crate::reader::Comments::Expanded,
        act: Act::Nothing,
        width: 1440.,
        height: 1000.,
        name: "big-reader".into(),
    };
    reader(scene, &fixture);
    std::env::remove_var("PRMARMOT_SHOTS_TIME");
}

/// Draws the window `frames` times after it settled and prints the times.
fn time_draws(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str, frames: usize) {
    let mut times = Vec::with_capacity(frames);
    for _ in 0..frames {
        let start = std::time::Instant::now();
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    println!(
        "shots: {name} draw (headless, not comparable with windowed): mean {mean:.2} ms, median {:.2} ms, max {:.2} ms over {frames} frames",
        times[times.len() / 2],
        times[times.len() - 1],
    );
}

/// The demo board, with the reader's reads answered from `fixture` and
/// logged to a file, for Open PR… (hub 1411, Task 4).
struct OpenPrBoard {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    state: gpui::Entity<crate::state::AppState>,
    home: PathBuf,
    log: PathBuf,
}

fn open_pr_board(fixture: &Path, missing: bool) -> OpenPrBoard {
    open_pr_board_at(fixture, missing, 1200.)
}

fn open_pr_board_at(fixture: &Path, missing: bool, width: f32) -> OpenPrBoard {
    let home = isolate(&demo_config("light"));
    let log = home.join("gh-reader.log");
    std::env::set_var("PRMARMOT_DEMO_READER", fixture);
    std::env::set_var("PRMARMOT_DEMO_GH_LOG", &log);
    if missing {
        std::env::set_var("PRMARMOT_DEMO_READER_MISSING", "1");
    } else {
        std::env::remove_var("PRMARMOT_DEMO_READER_MISSING");
    }
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
        // As the kit's own dialog tests: the entrance settles at once.
        cx.set_reduce_motion(true);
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

impl OpenPrBoard {
    fn dispatch(&mut self, action: Box<dyn gpui::Action>) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_action(action, cx)
            })
            .expect("dispatch");
        self.cx.run_until_parked();
    }

    fn dialog(&mut self) -> bool {
        self.cx
            .update_window(self.window, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.has_active_dialog(cx)
            })
            .expect("dialog state")
    }

    fn sheet(
        &self,
    ) -> (
        gpui::Entity<crate::app::RootView>,
        gpui::Entity<crate::app::open_pr::OpenPrSheet>,
    ) {
        crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(root, sheet)| Some((root.upgrade()?, sheet.upgrade()?)))
            .expect("the Open PR sheet")
    }

    fn type_and_read(&mut self, text: &str) -> (Option<String>, bool, Vec<&'static str>) {
        let (_, sheet) = self.sheet();
        self.cx
            .update_window(self.window, |_, window, cx| {
                sheet.update(cx, |sheet, cx| sheet.shots_type(text, window, cx))
            })
            .expect("type");
        self.cx.run_until_parked();
        self.cx.update(|cx| sheet.read(cx).shots_state(cx))
    }

    fn press_open(&mut self) {
        let (_, sheet) = self.sheet();
        self.cx
            .update_window(self.window, |_, window, cx| {
                sheet.update(cx, |sheet, cx| sheet.open(window, cx))
            })
            .expect("open");
    }

    /// The open reader, read through the window (the sheet is gone once it
    /// hands the PR over).
    fn reading(&mut self) -> Option<(String, u64, Option<String>, Option<&'static str>)> {
        let root = crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(root, _)| root.upgrade())
            .expect("the window");
        self.cx.update(|cx| root.read(cx).shots_reading(cx))
    }

    /// The reader's reads of the PR's own REST resource, `pulls/N`.
    fn identity_reads(&self, number: u64) -> usize {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.ends_with(&format!("/pulls/{number}")))
            .count()
    }

    fn finish(self) {
        for key in [
            "PRMARMOT_DEMO_READER",
            "PRMARMOT_DEMO_GH_LOG",
            "PRMARMOT_DEMO_READER_MISSING",
        ] {
            std::env::remove_var(key);
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Hub 1411 Task 4 (Amp's Open PR table): from the board, ⌘O's sheet
/// refuses what isn't one PR on this host with core's sentence, takes a
/// `/files` link, reads the PR's identity once, and opens it in the reader
/// without touching the board; the header says Merged. One identity read
/// for the whole open (the sheet's read is handed to the reader).
#[test]
fn open_pr_reads_one_pr_off_the_board_once() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    let pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture.join("pull.json")).expect("pull"))
            .expect("pull.json");
    let repo = pull["base"]["repo"]["full_name"]
        .as_str()
        .expect("repo")
        .to_owned();
    let number = pull["number"].as_u64().expect("number");
    let mut board = open_pr_board(&fixture, false);
    let rows = board.cx.update(|cx| board.state.read(cx).rows.len());
    board.dispatch(Box::new(crate::app::OpenPr));
    assert!(board.dialog(), "⌘O opened the sheet");
    use prmarmot_core::reader::copy;
    // All repositories on screen: a bare number names no repository.
    let (sentence, open, _) = board.type_and_read("#5");
    assert_eq!(sentence.as_deref(), Some(copy::NEEDS_REPOSITORY));
    assert!(!open);
    let (sentence, open, _) = board.type_and_read("not a link");
    assert_eq!(sentence.as_deref(), Some(copy::NOT_A_PULL_REQUEST));
    assert!(!open);
    let (sentence, open, _) =
        board.type_and_read(&format!("https://code.example.com/{repo}/pull/{number}"));
    assert_eq!(
        sentence,
        Some(copy::other_host("code.example.com", "github.com"))
    );
    assert!(!open);
    let link = format!("https://github.com/{repo}/pull/{number}/files#diff-1");
    let (sentence, open, _) = board.type_and_read(&link);
    assert_eq!(sentence, None);
    assert!(open, "a /files link is one PR");
    let any = board.window;
    let_time_pass(&mut board.cx, any, Duration::from_millis(300));
    shoot(&mut board.cx, any, "open-pr-sheet-light");
    board.press_open();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(root, _)| root.upgrade())
            .and_then(|root| root.read(cx).shots_reading(cx))
            .is_some_and(|reading| reading.3.is_some())
    });
    let reading = board.reading().expect("the reader opened");
    assert_eq!((reading.0.as_str(), reading.1), (repo.as_str(), number));
    assert_eq!(
        reading.2, None,
        "not a board row: Back returns to the board as it was"
    );
    assert_eq!(reading.3, Some("Merged"), "the header says Merged");
    assert!(!board.dialog(), "the sheet closed");
    assert_eq!(
        board.cx.update(|cx| board.state.read(cx).rows.len()),
        rows,
        "the board is untouched"
    );
    assert_eq!(board.identity_reads(number), 1, "the identity is read once");
    assert!(
        board
            .cx
            .update(|cx| board.state.read(cx).recent_places().is_empty()),
        "opening alone leaves no place"
    );
    let_time_pass(&mut board.cx, any, Duration::from_millis(300));
    shoot(&mut board.cx, any, "open-pr-reader-merged-light");
    board.finish();
}

/// Amp's table, "missing or unreadable": the sheet says it could not read
/// the PR and offers Edit link and Open in browser; nothing else changes.
#[test]
fn open_pr_that_cannot_be_read_stays_in_the_sheet() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    let mut board = open_pr_board(&fixture, true);
    let places = board
        .cx
        .update(|cx| board.state.read(cx).recent_places().len());
    // Slow enough to see the read under way.
    std::env::set_var("PRMARMOT_DEMO_READER_DELAY", "1");
    board.dispatch(Box::new(crate::app::OpenPr));
    board.type_and_read("cli/cli#999999999");
    board.press_open();
    let (_, sheet) = board.sheet();
    let (loading, open, _) = board.cx.update(|cx| sheet.read(cx).shots_state(cx));
    assert_eq!(
        loading,
        Some(prmarmot_core::reader::copy::opening("cli/cli#999999999")),
        "the reference is named while it is read"
    );
    assert!(!open, "Open waits for the read");
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        sheet
            .read(cx)
            .shots_state(cx)
            .0
            .is_some_and(|text| text.starts_with("Couldn"))
    });
    let (sentence, _, actions) = board.cx.update(|cx| sheet.read(cx).shots_state(cx));
    assert_eq!(
        sentence,
        Some(prmarmot_core::reader::copy::could_not_read(
            "cli/cli#999999999"
        ))
    );
    assert!(actions.contains(&prmarmot_core::reader::copy::EDIT_LINK));
    assert!(actions.contains(&"Open in browser"));
    std::env::remove_var("PRMARMOT_DEMO_READER_DELAY");
    assert!(board.dialog(), "the sheet stays");
    assert_eq!(board.reading(), None, "no reader opened");
    assert_eq!(
        board
            .cx
            .update(|cx| board.state.read(cx).recent_places().len()),
        places,
        "no history entry on failure"
    );
    let any = board.window;
    let_time_pass(&mut board.cx, any, Duration::from_millis(300));
    shoot(&mut board.cx, any, "open-pr-missing-light");
    board.finish();
}

/// From a reader: Open PR… replaces it, and Back still returns to the
/// board row the first reader came from (Amp's "history and Back").
#[test]
fn open_pr_from_a_reader_keeps_the_board_return_point() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    let mut board = open_pr_board(&fixture, false);
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let any = board.window;
    board
        .cx
        .update_window(any, |_, _, cx| {
            table.update(cx, |table, cx| {
                let prs = table.delegate().shots_pr_rows();
                table.set_selected_row(prs[0], cx);
            })
        })
        .expect("select");
    let row = board
        .cx
        .update(|cx| table.read(cx).delegate().shots_pr_id(0));
    board.dispatch(Box::new(crate::app::ReadChanges));
    // A failed open leaves the reader as it was.
    std::env::set_var("PRMARMOT_DEMO_READER_MISSING", "1");
    board.dispatch(Box::new(crate::app::OpenPr));
    assert!(board.dialog(), "⌘O works in the reader");
    let first = board
        .reading()
        .map(|r| (r.0, r.1))
        .expect("the first reader");
    board.type_and_read("cli/cli#1");
    board.press_open();
    let (_, sheet) = board.sheet();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        sheet
            .read(cx)
            .shots_state(cx)
            .2
            .contains(&"Open in browser")
    });
    assert_eq!(
        board.reading().map(|r| (r.0, r.1)),
        Some(first),
        "the failed open kept the reader"
    );
    std::env::remove_var("PRMARMOT_DEMO_READER_MISSING");
    let pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture.join("pull.json")).expect("pull"))
            .expect("pull.json");
    let reference = format!(
        "{}#{}",
        pull["base"]["repo"]["full_name"].as_str().expect("repo"),
        pull["number"].as_u64().expect("number")
    );
    let (_, open, _) = board.type_and_read(&reference);
    assert!(open);
    board.press_open();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(root, _)| root.upgrade())
            .and_then(|root| root.read(cx).shots_reading(cx))
            .is_some_and(|reading| reading.3.is_some())
    });
    board.cx.run_until_parked();
    let reading = board.reading().expect("a reader");
    assert_eq!(reading.2, Some(row), "Back still returns to the first row");
    board.finish();
}

/// Board Search's route (Amp: "Open a PR by link or number…" at the bottom
/// of Search): a link already typed into Search prefills the sheet; a
/// filter does not, and nothing is read from the clipboard.
#[test]
fn open_pr_route_from_search_prefills_only_a_pull_request() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    let mut board = open_pr_board(&fixture, false);
    // ⌘O once, for the window's view; then Search's route twice.
    board.dispatch(Box::new(crate::app::OpenPr));
    let (app, _) = board.sheet();
    let window = board.window;
    let close = |board: &mut OpenPrBoard| {
        board
            .cx
            .update_window(window, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.close_dialog(cx)
            })
            .expect("close");
        board.cx.run_until_parked();
    };
    close(&mut board);
    let link = "https://github.com/cli/cli/pull/15302";
    for (typed, prefilled) in [(link, link), ("label:bug", "")] {
        board.dispatch(Box::new(crate::app::FocusSearch));
        board
            .cx
            .update_window(window, |_, window, cx| {
                app.update(cx, |app, cx| app.shots_route(typed, window, cx))
            })
            .expect("route");
        board.cx.run_until_parked();
        assert!(board.dialog(), "the route opens the sheet");
        let (_, sheet) = board.sheet();
        assert_eq!(
            board.cx.update(|cx| sheet.read(cx).shots_value(cx)),
            prefilled
        );
        close(&mut board);
    }
    board.finish();
}

/// Hub 1437 follow-up 2: a page GitHub gave up on, a move in the code,
/// then Try again: the rest comes in and the reading position holds.
#[test]
fn try_again_page_keeps_the_place() {
    let Some(fixture) = std::env::var_os("PRMARMOT_SHOTS_BIG").map(PathBuf::from) else {
        eprintln!("shots: PRMARMOT_SHOTS_BIG unset; try again skipped");
        return;
    };
    std::env::set_var("PRMARMOT_DEMO_READER_FAIL_PAGE", "2");
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::TryAgainPage,
            width: 1200.,
            height: 640.,
            name: "try-again-page-light".into(),
        },
        &fixture,
    );
    std::env::remove_var("PRMARMOT_DEMO_READER_FAIL_PAGE");
}

/// Amp's follow-up to hub 1467: board Search open at 900 pt with filter
/// chips and words, and the Open PR… route beside it; 1200 pt to compare.
#[test]
fn open_pr_route_beside_search_at_900_and_1200() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    for width in [900., 1200.] {
        let mut board = open_pr_board_at(&fixture, false, width);
        board.dispatch(Box::new(crate::app::OpenPr));
        let (app, _) = board.sheet();
        let window = board.window;
        board
            .cx
            .update_window(window, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.close_dialog(cx)
            })
            .expect("close");
        board.cx.run_until_parked();
        board
            .cx
            .update_window(window, |_, window, cx| {
                app.update(cx, |app, cx| {
                    app.shots_search("label:bug author:alex retry", window, cx)
                })
            })
            .expect("search");
        let_time_pass(&mut board.cx, window, Duration::from_millis(400));
        shoot(
            &mut board.cx,
            window,
            &format!("open-pr-route-{width}-light"),
        );
        board.finish();
    }
}

/// A copy of `fixture` with pull.json changed by `change` and, when
/// given, compare.diff replaced.
fn fixture_variant(
    fixture: &Path,
    name: &str,
    change: impl FnOnce(&mut serde_json::Value),
    diff: Option<&str>,
) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("prmarmot-shots-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("variant dir");
    for entry in std::fs::read_dir(fixture).expect("fixture") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), dir.join(entry.file_name())).expect("copy");
    }
    let mut pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("pull.json")).expect("pull"))
            .expect("pull.json");
    change(&mut pull);
    std::fs::write(dir.join("pull.json"), pull.to_string()).expect("write pull");
    if let Some(diff) = diff {
        std::fs::write(dir.join("compare.diff"), diff).expect("write diff");
    }
    dir
}

/// Amp's table, "Closed or merged": a closed PR opened by Open PR… says
/// Closed beside its name; one with no changed files says "This pull
/// request has no file changes.".
#[test]
fn open_pr_draws_closed_and_an_empty_pull_request() {
    let Some(fixture) = reader_fixture() else {
        eprintln!("shots: PRMARMOT_SHOTS_READER unset; open PR skipped");
        return;
    };
    let closed = fixture_variant(
        &fixture,
        "closed",
        |pull| pull["merged_at"] = serde_json::Value::Null,
        None,
    );
    let empty = fixture_variant(
        &fixture,
        "empty",
        |pull| {
            pull["state"] = "open".into();
            pull["merged_at"] = serde_json::Value::Null;
            pull["changed_files"] = 0.into();
        },
        Some(""),
    );
    for (dir, name) in [(&closed, "closed"), (&empty, "empty")] {
        let pull: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("pull.json")).expect("pull"))
                .expect("pull.json");
        let reference = format!(
            "{}#{}",
            pull["base"]["repo"]["full_name"].as_str().expect("repo"),
            pull["number"].as_u64().expect("number")
        );
        let mut board = open_pr_board(dir, false);
        board.dispatch(Box::new(crate::app::OpenPr));
        let (app, _) = board.sheet();
        board.type_and_read(&reference);
        board.press_open();
        settle(&mut board.cx, Duration::from_secs(30), |cx| {
            app.read(cx)
                .shots_reader()
                .is_some_and(|reader| reader.read(cx).shots_settled())
        });
        let reader = board
            .cx
            .update(|cx| app.read(cx).shots_reader())
            .expect("the reader opened");
        let (state, sentence) = board.cx.update(|cx| {
            let reader = reader.read(cx);
            (reader.shots_pull_state(), reader.shots_empty_sentence())
        });
        if name == "closed" {
            assert_eq!(state, Some("Closed"), "a closed PR says Closed");
            assert_eq!(sentence, None, "and shows its code");
        } else {
            assert_eq!(state, None, "an open PR has no state label");
            assert_eq!(
                sentence,
                Some(prmarmot_core::reader::copy::NO_PULL_REQUEST_CHANGES)
            );
        }
        let any = board.window;
        let_time_pass(&mut board.cx, any, Duration::from_millis(300));
        shoot(&mut board.cx, any, &format!("open-pr-{name}-light"));
        board.finish();
    }
    let _ = std::fs::remove_dir_all(closed);
    let _ = std::fs::remove_dir_all(empty);
}
