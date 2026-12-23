//! Load unchanged lines (Oliver, 2026-12-23): a shown file's header offers
//! the lines its patch leaves out; one read of the file at the head commit
//! puts them in, and the widget's fold rows open them a few at a time.
//!
//! Each scene writes its own fictional pull request: `src/board/turns.rs`
//! (130 lines, changed at 60, 90 and 110, a thread on new line 60, the word
//! "quokka" only on unchanged line 55) and `src/board/votes.rs` after it,
//! with the files at the head commit under `contents/` for the demo `gh`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::tree_follow::{click, draw, wheel};
use super::*;

pub(super) const TURNS: &str = "src/board/turns.rs";
const NOTES: &str = "src/board/votes.rs";

/// One step of a scene.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    /// Take a picture now, named after this label.
    Shoot(&'static str),
    /// Take a picture of this very frame, letting nothing under way finish
    /// first (a settled draw would let a read in flight land).
    ShootNow(&'static str),
    /// The demo `gh` holds every reader answer a second (or no longer does).
    HoldReads(bool),
    /// Press the header's Load unchanged lines (or Try again) on this file.
    Press(&'static str),
    /// Press `e` with focus in the code: the current file's lines.
    Key,
    /// Let the read run and its outcome go in.
    Settle,
    /// What this file's header offers now (a prefix of its words), or none.
    Offer(&'static str, Option<&'static str>),
    /// Click the top fold's first button (a step of 20), or its label
    /// (`true`: the whole gap).
    ClickTopFold(&'static str, bool),
    /// Remember where this file's header is drawn.
    Remember(&'static str),
    /// This file's header moved down by between these many points since
    /// it was remembered.
    MovedDown(&'static str, f32, f32),
    /// Whether the code holds this new line of this file, shown or folded.
    HasLine(&'static str, usize, bool),
    /// Find this text: this many matches, the first one revealed.
    Find(&'static str, usize),
    /// The code's top line is in this file, at most this far from a line.
    TopNear(&'static str, usize, usize),
    /// Remember the review progress and Viewed marks.
    RememberProgress,
    /// They are as remembered.
    SameProgress,
    /// Mark this file Viewed, as its header checkbox does.
    View(&'static str),
    /// Room for this many more lines than the reader has used.
    Budget(usize),
    /// The demo `gh` gives up on file reads (or no longer does).
    FailReads(bool),
    /// No file was read since the scene opened.
    NoReads,
    /// What the reader has used grew by at least this many lines since
    /// the scene opened.
    UsedGrew(usize),
}

/// Head line `i` of a fixture file; the old side differs only where
/// changed.
fn head_line(path: &str, i: usize) -> String {
    if path == TURNS && i == 55 {
        "    // quokka: the one line Find looks for\n".to_owned()
    } else {
        format!("    let step_{i} = turn({i});\n")
    }
}

/// A file of `n` lines changed at `changes` (each at least seven lines
/// from the next): its patch, three unchanged lines around each change as
/// Git writes them, and its text at the head commit.
pub(super) fn patch_and_head(path: &str, n: usize, changes: &[usize]) -> (String, String) {
    let head: String = (1..=n).map(|i| head_line(path, i)).collect();
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n"
    );
    for &c in changes {
        let start = c.saturating_sub(3).max(1);
        let end = (c + 3).min(n);
        let count = end - start + 1;
        patch.push_str(&format!("@@ -{start},{count} +{start},{count} @@\n"));
        for i in start..=end {
            if i == c {
                patch.push_str(&format!(
                    "-    let step_{i} = wait({i});\n+{}",
                    head_line(path, i)
                ));
            } else {
                patch.push(' ');
                patch.push_str(&head_line(path, i));
            }
        }
    }
    (patch, head)
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The fixture: these files, by path, length and changed lines.
fn fixture(files: &[(&str, usize, &[usize])]) -> Fixture {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("prmarmot-more-lines-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let atlas = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    let mut pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(atlas.join("pull.json")).expect("pull.json"))
            .expect("pull");
    let mut diff = String::new();
    let mut changed = 0;
    for &(path, lines, changes) in files {
        let (patch, head) = patch_and_head(path, lines, changes);
        diff.push_str(&patch);
        changed += changes.len();
        let target = dir.join("contents").join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("contents dir");
        std::fs::write(target, head).expect("head file");
    }
    pull["changed_files"] = serde_json::json!(files.len());
    pull["additions"] = serde_json::json!(changed);
    pull["deletions"] = serde_json::json!(changed);
    std::fs::write(dir.join("pull.json"), pull.to_string()).expect("pull.json");
    std::fs::write(dir.join("compare.diff"), diff).expect("compare.diff");
    // A thread on a changed line: it must stay on that line.
    let thread = serde_json::json!([{
        "id": "PRRT_turns_60", "path": TURNS, "diffSide": "RIGHT", "line": 60, "originalLine": 60,
        "diffHunk": "@@ -57,4 +57,4 @@\n+    let step_60 = turn(60);",
        "comments": [{"id": "PRRC_turns_60", "author": "alex", "createdAt": "2026-12-09T10:12:00Z",
            "body": "Does step 60 still wait for the checks?",
            "url": "https://github.com/demo-labs/atlas/pull/128#discussion_r60"}]
    }]);
    std::fs::write(dir.join("threads.json"), thread.to_string()).expect("threads.json");
    std::fs::write(dir.join("viewed.json"), "[]").expect("viewed.json");
    Fixture(dir)
}

/// The two-file pull request every picture scene reads.
fn two_files() -> Fixture {
    fixture(&[(TURNS, 130, &[60, 90, 110]), (NOTES, 40, &[20])])
}

fn scene(
    fixture: &Fixture,
    theme: &'static str,
    split: bool,
    height: f32,
    steps: &'static [Step],
    name: &str,
) {
    reader(
        Reader {
            theme,
            colors: "app",
            split,
            comments: crate::reader::Comments::Expanded,
            act: Act::MoreLines(steps),
            width: 1100.,
            height,
            name: format!("more-lines-{name}-{theme}"),
        },
        &fixture.0,
    );
}

pub(super) fn run(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    view: &gpui::Entity<crate::reader::ReaderView>,
    steps: &[Step],
    name: &str,
) {
    let log = std::env::temp_dir().join(format!("prmarmot-more-lines-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    std::env::set_var("PRMARMOT_DEMO_GH_LOG", &log);
    let used_at_start = cx.update(|cx| view.read(cx).shots_used());
    let mut remembered: Option<f32> = None;
    let mut progress: Option<(String, Vec<String>)> = None;
    draw(cx, any);
    for step in steps {
        match *step {
            Step::Shoot(label) => {
                draw(cx, any);
                shoot(cx, any, &format!("{name}-{label}"));
            }
            Step::ShootNow(label) => {
                shoot(cx, any, &format!("{name}-{label}"));
            }
            Step::HoldReads(on) => {
                if on {
                    std::env::set_var("PRMARMOT_DEMO_READER_DELAY", "1");
                } else {
                    std::env::remove_var("PRMARMOT_DEMO_READER_DELAY");
                }
            }
            Step::Press(path) => {
                // No run until parked: the read is seen under way.
                cx.update(|cx| view.update(cx, |r, cx| r.shots_more_lines(path, cx)));
            }
            Step::Key => {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |r, cx| r.shots_press("e", window, cx));
                })
                .expect("key");
            }
            Step::Settle => {
                settle(cx, Duration::from_secs(30), |cx| {
                    let offers = [TURNS, NOTES].map(|p| view.read(cx).shots_more_offer(p));
                    !offers.iter().any(|o| o.as_deref() == Some("loading"))
                });
                draw(cx, any);
            }
            Step::Offer(path, want) => {
                let now = cx.update(|cx| view.read(cx).shots_more_offer(path));
                match want {
                    None => assert_eq!(now, None, "{path} offers nothing"),
                    Some(want) => assert!(
                        now.as_deref().is_some_and(|now| now.starts_with(want)),
                        "{path}: {now:?}, wanted {want:?}"
                    ),
                }
            }
            Step::ClickTopFold(path, whole) => {
                draw(cx, any);
                let (left, top, _, height) = cx
                    .update(|cx| view.read(cx).shots_header_box(path))
                    .expect("header drawn");
                // The painted box is the header's title row. Below it the
                // spliced file's one hunk heading, then the fold row: its
                // step button under the header's chevron, about 12 points
                // left of the title, and its label from about 14 points
                // right of it.
                let x = if whole { left + 40. } else { left - 12. };
                let at = gpui::point(gpui::px(x), gpui::px(top + height + 35.));
                click(cx, any, at);
                draw(cx, any);
            }
            Step::Remember(path) => {
                draw(cx, any);
                remembered = cx
                    .update(|cx| view.read(cx).shots_header_box(path))
                    .map(|b| b.1);
            }
            Step::MovedDown(path, least, most) => {
                draw(cx, any);
                let now = cx
                    .update(|cx| view.read(cx).shots_header_box(path))
                    .map(|b| b.1)
                    .expect("header drawn");
                let moved = now - remembered.expect("remembered");
                println!("more-lines {name}: {path} moved {moved:.1}");
                assert!(
                    (least..=most).contains(&moved),
                    "{path} moved {moved}, wanted {least}..={most}"
                );
                remembered = Some(now);
            }
            Step::HasLine(path, line, want) => {
                let has = cx.update(|cx| view.read(cx).shots_has_new_line(path, line, cx));
                assert_eq!(has, want, "{path}:{line}");
            }
            Step::Find(query, hits) => {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |r, cx| r.shots_find(query, window, cx));
                })
                .expect("find");
                draw(cx, any);
                let state = cx.update(|cx| view.read(cx).shots_find_state(cx));
                println!("more-lines {name}: find {query:?}: {state:?}");
                let found = cx.update(|cx| view.read(cx).shots_find_hits());
                assert_eq!(found, hits, "matches for {query:?}");
            }
            Step::TopNear(path, line, within) => {
                draw(cx, any);
                let (file, top) = cx
                    .update(|cx| view.read(cx).shots_top_line(cx))
                    .expect("a top line");
                assert_eq!(file, path);
                assert!(
                    top.abs_diff(line) <= within,
                    "top line {top}, wanted near {line}"
                );
            }
            Step::RememberProgress => {
                progress = Some(cx.update(|cx| {
                    let r = view.read(cx);
                    (r.shots_progress(), r.shots_viewed())
                }));
            }
            Step::SameProgress => {
                let now = cx.update(|cx| {
                    let r = view.read(cx);
                    (r.shots_progress(), r.shots_viewed())
                });
                assert_eq!(
                    Some(now),
                    progress,
                    "progress and Viewed marks are as they were"
                );
            }
            Step::View(path) => {
                cx.update(|cx| view.update(cx, |r, cx| r.shots_toggle_viewed(path, cx)));
                draw(cx, any);
            }
            Step::Budget(more) => {
                let used = cx.update(|cx| view.read(cx).shots_used());
                crate::reader::SHOTS_BUDGET.with(|budget| {
                    budget.set(Some(prmarmot_core::reader::admission::Budget {
                        max_total_lines: used.lines + more,
                        ..prmarmot_core::reader::admission::Budget::DEFAULT
                    }))
                });
            }
            Step::FailReads(on) => {
                if on {
                    std::env::set_var("PRMARMOT_DEMO_READER_FILE_FAIL", "1");
                } else {
                    std::env::remove_var("PRMARMOT_DEMO_READER_FILE_FAIL");
                }
            }
            Step::NoReads => {
                let read = std::fs::read_to_string(&log).unwrap_or_default();
                assert!(
                    !read.lines().any(|line| line.contains("/contents/")),
                    "no file read: {read}"
                );
            }
            Step::UsedGrew(lines) => {
                let used = cx.update(|cx| view.read(cx).shots_used());
                assert!(
                    used.lines >= used_at_start.lines + lines,
                    "used {used:?}, at start {used_at_start:?}"
                );
            }
        }
    }
    crate::reader::SHOTS_BUDGET.with(|budget| budget.set(None));
    std::env::remove_var("PRMARMOT_DEMO_READER_FILE_FAIL");
    std::env::remove_var("PRMARMOT_DEMO_READER_DELAY");
    std::env::remove_var("PRMARMOT_DEMO_GH_LOG");
    let _ = std::fs::remove_file(&log);
}

/// The header with its button; the read under way; the lines in, with the
/// fold rows above, between and below the changes (56, 23, 13 and 17
/// lines), the thread still on its line; the top fold opened by a step of
/// 20, then the rest of it at once. Progress and Viewed marks never change.
const LOADED: &[Step] = &[
    Step::View(NOTES),
    Step::RememberProgress,
    Step::Offer(TURNS, Some("load")),
    Step::HasLine(TURNS, 55, false),
    Step::Shoot("header"),
    Step::HoldReads(true),
    Step::Press(TURNS),
    Step::Offer(TURNS, Some("loading")),
    Step::ShootNow("loading"),
    // The picture is of the read under way: it has not landed.
    Step::Offer(TURNS, Some("loading")),
    Step::HasLine(TURNS, 55, false),
    // The demo gh reads the hold when it starts, which may be only once the
    // scene lets work run: keep it until the read has landed.
    Step::Settle,
    Step::HoldReads(false),
    Step::Offer(TURNS, None),
    Step::HasLine(TURNS, 55, true),
    Step::HasLine(TURNS, 1, true),
    Step::HasLine(TURNS, 130, true),
    Step::UsedGrew(100),
    Step::SameProgress,
    Step::Shoot("loaded"),
    Step::Remember(NOTES),
    Step::ClickTopFold(TURNS, false),
    Step::MovedDown(NOTES, 300., 450.),
    Step::Shoot("step"),
    Step::ClickTopFold(TURNS, true),
    Step::MovedDown(NOTES, 550., 750.),
    Step::Shoot("whole-gap"),
    Step::SameProgress,
];

#[test]
fn more_lines_loaded_and_opened() {
    let fixture = two_files();
    for theme in ["light", "dark"] {
        scene(&fixture, theme, false, 2000., LOADED, "unified");
    }
}

/// The same in Split: the thread stays on its line there too.
const SPLIT: &[Step] = &[
    Step::Press(TURNS),
    Step::Settle,
    Step::Offer(TURNS, None),
    Step::Shoot("loaded"),
];

#[test]
fn more_lines_in_split() {
    let fixture = two_files();
    scene(&fixture, "light", true, 1500., SPLIT, "split");
}

/// GitHub gives up: the sentence and Try again; Try again brings the lines.
const FAILED: &[Step] = &[
    Step::FailReads(true),
    Step::Press(TURNS),
    Step::Settle,
    Step::Offer(
        TURNS,
        Some("failed: Couldn\u{2019}t load this file\u{2019}s unchanged lines."),
    ),
    Step::HasLine(TURNS, 55, false),
    Step::Shoot("failed"),
    Step::FailReads(false),
    Step::Press(TURNS),
    Step::Settle,
    Step::Offer(TURNS, None),
    Step::HasLine(TURNS, 55, true),
];

#[test]
fn more_lines_failed_then_tried_again() {
    let fixture = two_files();
    scene(&fixture, "light", false, 900., FAILED, "failed");
}

/// No room left in this reader: said at once, and nothing is read.
const NO_ROOM: &[Step] = &[
    Step::Budget(0),
    Step::Press(TURNS),
    Step::Offer(
        TURNS,
        Some("refused: Loading this file\u{2019}s unchanged lines would exceed"),
    ),
    Step::Settle,
    Step::NoReads,
    Step::Shoot("no-room"),
];

#[test]
fn more_lines_with_no_room_left() {
    let fixture = two_files();
    scene(&fixture, "light", false, 900., NO_ROOM, "no-room");
}

/// `e` loads the current file's lines; Find then finds the word only an
/// unchanged line holds, inside a closed fold, and opens it there.
const KEY_AND_FIND: &[Step] = &[
    Step::Find("quokka", 0),
    Step::Key,
    Step::Settle,
    Step::Offer(TURNS, None),
    Step::Find("quokka", 1),
    Step::TopNear(TURNS, 55, 12),
    Step::Shoot("found"),
];

#[test]
fn more_lines_by_key_then_find() {
    let fixture = two_files();
    scene(&fixture, "light", false, 900., KEY_AND_FIND, "key-find");
}

/// Past the colouring bound once its lines are in: the file is drawn
/// plain and its header says so in the reader's own words.
const PLAIN: &[Step] = &[
    Step::Press(TURNS),
    Step::Settle,
    Step::Offer(TURNS, Some("plain")),
    Step::Shoot("plain"),
];

#[test]
fn more_lines_past_the_colouring_bound() {
    let fixture = fixture(&[(TURNS, 2_400, &[60, 90, 110])]);
    scene(&fixture, "light", false, 700., PLAIN, "plain");
}

/// Time and memory of loading the lines of a 20,000-line file and
/// scrolling after (debug, headless: comparable only with itself), plain
/// as the bound draws it and with colour kept, for what keeping it costs.
#[test]
fn more_lines_measure_a_large_file() {
    let changes: &[usize] = &[30, 5_000, 10_000, 15_000, 19_990];
    for keep in [false, true] {
        crate::reader::SHOTS_KEEP_COLOUR.store(keep, std::sync::atomic::Ordering::Relaxed);
        let fixture = fixture(&[(TURNS, 20_000, changes)]);
        measure_once(&fixture.0, keep);
    }
    crate::reader::SHOTS_KEEP_COLOUR.store(false, std::sync::atomic::Ordering::Relaxed);
}

fn rss() -> u64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        * 1024
}

/// Frames drawn after a wheel step each, timed.
fn scroll_frames(cx: &mut HeadlessAppContext, any: AnyWindowHandle, steps: usize) -> (f64, f64) {
    let mut times = Vec::with_capacity(steps);
    for _ in 0..steps {
        wheel(cx, any, -240.);
        let start = Instant::now();
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    (mean, times[times.len() * 9 / 10])
}

/// One measured run on its own reader, opened as the scene runner does.
fn measure_once(fixture: &Path, keep: bool) {
    let label = if keep { "coloured" } else { "plain" };
    let home = isolate(&demo_config("light"));
    std::env::set_var("PRMARMOT_DEMO_READER", fixture);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(crate::skin::Look::from_file(
            &crate::config::ConfigWarnings::load().0,
        ));
    });
    let pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fixture.join("pull.json")).expect("pull"))
            .expect("pull.json");
    let target = crate::reader::ReaderTarget {
        repo: "demo-labs/atlas".to_owned(),
        number: pull["number"].as_u64().unwrap_or(1),
        title: String::new(),
        url: pull["html_url"].as_str().unwrap_or("").to_owned(),
        me: Some("demo-user".into()),
        author: None,
        threads: false,
        resume: None,
        layers: None,
        came_from: None,
        known: None,
        thread_comment: None,
    };
    let defaults = crate::reader::Defaults {
        mode: gpui_component::diff::DiffMode::Unified,
        syntax: true,
        resolved: false,
        comments: crate::reader::Comments::Expanded,
    };
    let theme = crate::theme::ThemePref::resolve(Some("light"));
    let mut view = None;
    let window = cx
        .open_window(size(px(1100.), px(900.)), |window, cx| {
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
    let any: AnyWindowHandle = window.into();
    draw(&mut cx, any);
    let (before_mean, before_p90) = scroll_frames(&mut cx, any, 40);
    let rss_before = rss();
    let start = Instant::now();
    cx.update(|cx| view.update(cx, |r, cx| r.shots_more_lines(TURNS, cx)));
    settle(&mut cx, Duration::from_secs(120), |cx| {
        view.read(cx).shots_more_offer(TURNS).as_deref() != Some("loading")
    });
    draw(&mut cx, any);
    let loaded = start.elapsed().as_secs_f64() * 1000.0;
    let offer = cx.update(|cx| view.read(cx).shots_more_offer(TURNS));
    let rss_loaded = rss();
    let (folded_mean, folded_p90) = scroll_frames(&mut cx, any, 40);
    cx.update(|cx| view.update(cx, |r, cx| r.shots_open_folds(cx)));
    draw(&mut cx, any);
    let (open_mean, open_p90) = scroll_frames(&mut cx, any, 40);
    let rss_open = rss();
    let used = cx.update(|cx| view.read(cx).shots_used());
    println!(
        "shots: more-lines measure {label} (debug, headless): load+install {loaded:.0} ms; offer after {offer:?}; \
         rss before {:.1} MB, loaded {:.1} MB, all open {:.1} MB; used {} lines / {} B; \
         scroll frame mean/p90 before {before_mean:.2}/{before_p90:.2} ms, folded {folded_mean:.2}/{folded_p90:.2} ms, \
         all open {open_mean:.2}/{open_p90:.2} ms",
        rss_before as f64 / 1_048_576.0,
        rss_loaded as f64 / 1_048_576.0,
        rss_open as f64 / 1_048_576.0,
        used.lines,
        used.bytes,
    );
    std::env::remove_var("PRMARMOT_DEMO_READER");
    let _ = std::fs::remove_dir_all(home);
}
