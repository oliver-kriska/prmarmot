//! The Files tree follows the code (Oliver, 2026-12-11: "selected folder in
//! diff tree should move when scrolling section is moved to that file").
//!
//! Each scene reads a fictional pull request of 241 small files in folders
//! (more than `tree::EXPAND_ALL_UP_TO`, so it opens with only the folders on
//! the way to the first file open), scrolls the code passively, by the wheel
//! or as the code's own keys do, and checks where the tree's current mark is
//! and whether the list brought it into view. They pin what the reader does
//! today in each case named in the request's notes: the current file inside
//! a closed folder, the pointer resting on the list, Find file by path, and
//! Unviewed only.

use std::path::PathBuf;
use std::time::Duration;

use super::*;

/// One step of a follow scene.
#[derive(Clone, Copy)]
pub(crate) enum Follow {
    Do(TreeOp),
    /// Where the mark must be now: the current file starts with `current`;
    /// the mark is on `mark`; `shown` says whether the marked row is in the
    /// list's view (`None`: not checked).
    Expect {
        label: &'static str,
        current: &'static str,
        mark: Want,
        shown: Option<bool>,
    },
    /// Mark (`on`) or unmark every file of `folder` in one step: `changed`
    /// files change and `refused` are refused; `viewed` are viewed after.
    MarkFolder {
        folder: &'static str,
        on: bool,
        changed: usize,
        refused: usize,
        viewed: usize,
    },
    /// The notice's words now, offering Undo; and how many files are
    /// folded in the code.
    Notice {
        text: &'static str,
        folded: usize,
    },
    /// The notice's Undo; then `viewed` files are viewed and `folded`
    /// folded, the line at the top where it was.
    Undo {
        viewed: usize,
        folded: usize,
    },
    /// The reader finishes the pull request.
    Finish,
    /// Whether the reader has a place to save now.
    Saves(bool),
    /// How many files are viewed now.
    Viewed(usize),
    /// Wheel the code down `count` steps of `step` points; at every step
    /// the mark is on the row the tree shows the current file on, and that
    /// row is in view.
    Probe {
        step: f32,
        count: usize,
    },
}

/// Which row carries the tree's current mark.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Want {
    /// The current file's own row.
    Own,
    /// The closed folder row of this real path ("Reading").
    Folder(&'static str),
    /// No row.
    Unmarked,
}

/// The folders and how many files each holds, in the code's order.
const FOLDERS: [(&str, &str, usize); 6] = [
    ("docs", "guide", 5),
    ("lib/atlas/board", "b", 40),
    ("lib/atlas/turns", "t", 40),
    ("src/board", "g", 50),
    ("src/turns", "r", 50),
    ("web/src", "w", 55),
];

/// The fictional 240-file pull request, written beside the pictures.
fn fixture() -> PathBuf {
    let dir = out_dir().join("fixture-tree-follow");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let atlas = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    let mut pull: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(atlas.join("pull.json")).expect("pull.json"))
            .expect("pull");
    let mut diff = String::new();
    let mut n = 0usize;
    for (folder, stem, count) in FOLDERS {
        for i in 1..=count {
            n += 1;
            let ext = match folder.split('/').next() {
                Some("lib") => "ex",
                Some("web") => "ts",
                Some("docs") => "md",
                _ => "rs",
            };
            let path = format!("{folder}/{stem}{i:03}.{ext}");
            diff.push_str(&format!(
                "diff --git a/{path} b/{path}\nindex 1111111..{:07x} 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,3 +1,3 @@\n line one of {path}\n-line two\n+line two, changed\n line three\n",
                0x2_000_000 + n
            ));
        }
        if folder == "docs" {
            // A lock file the reader holds back behind Load file.
            n += 1;
            diff.push_str(
                "diff --git a/docs/yarn.lock b/docs/yarn.lock\nindex 1111111..3333333 100644\n--- a/docs/yarn.lock\n+++ b/docs/yarn.lock\n@@ -1,1 +1,1 @@\n-left-pad@1.0.0:\n+left-pad@1.3.0:\n",
            );
        }
    }
    pull["changed_files"] = serde_json::json!(n);
    pull["additions"] = serde_json::json!(n);
    pull["deletions"] = serde_json::json!(n);
    std::fs::write(dir.join("pull.json"), pull.to_string()).expect("pull.json");
    std::fs::write(dir.join("compare.diff"), diff).expect("compare.diff");
    std::fs::write(dir.join("threads.json"), "[]").expect("threads.json");
    std::fs::write(dir.join("viewed.json"), "[]").expect("viewed.json");
    dir
}

fn draw(cx: &mut HeadlessAppContext, any: AnyWindowHandle) {
    for _ in 0..3 {
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        cx.advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
    }
}

fn wheel(cx: &mut HeadlessAppContext, any: AnyWindowHandle, points: f32) {
    cx.update_window(any, |_, window, cx| {
        let event = gpui::ScrollEvent {
            position: gpui::point(gpui::px(800.), gpui::px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(points))),
            modifiers: gpui::Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        window.dispatch_event(gpui::PlatformInput::Scroll(event), cx);
    })
    .expect("wheel");
    cx.run_until_parked();
}

/// Runs a follow scene's steps on the loaded reader.
pub(super) fn run(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    view: &gpui::Entity<crate::reader::ReaderView>,
    steps: &[Follow],
    name: &str,
) {
    let mark = |cx: &mut HeadlessAppContext| {
        cx.update_window(any, |_, _, cx| view.read(cx).shots_tree_mark())
            .expect("mark")
    };
    for step in steps {
        match *step {
            Follow::Do(TreeOp::Hover(x, y)) => {
                cx.update_window(any, |_, window, cx| {
                    let event = gpui::MouseMoveEvent {
                        position: gpui::point(gpui::px(x), gpui::px(y)),
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                })
                .expect("hover");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Do(TreeOp::Wheel(points)) => {
                wheel(cx, any, points);
                draw(cx, any);
            }
            Follow::Do(op) => {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| reader.shots_tree(op, window, cx));
                })
                .expect("tree");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Expect {
                label,
                current,
                mark: want,
                shown,
            } => {
                let now = mark(cx);
                println!("follow {name} {label}: {now:?}");
                shoot(cx, any, &format!("{name}-{label}"));
                let file = now.current.clone().unwrap_or_default();
                assert!(
                    file.starts_with(current),
                    "{label}: current {file:?}, wanted under {current:?}"
                );
                match want {
                    Want::Own => assert_eq!(
                        now.marked,
                        Some((file.clone(), false)),
                        "{label}: the mark is on the file's own row"
                    ),
                    Want::Folder(folder) => assert_eq!(
                        now.marked,
                        Some((folder.to_owned(), true)),
                        "{label}: the mark is on the closed folder"
                    ),
                    Want::Unmarked => {
                        assert_eq!(now.marked, None, "{label}: no row carries the mark")
                    }
                }
                if let Some(shown) = shown {
                    assert_eq!(now.shown, Some(shown), "{label}: the marked row in view");
                }
            }
            Follow::MarkFolder {
                folder,
                on,
                changed,
                refused,
                viewed,
            } => {
                let top = |cx: &mut HeadlessAppContext| {
                    cx.update_window(any, |_, _, cx| view.read(cx).shots_top_line(cx))
                        .expect("top line")
                };
                let before = top(cx);
                let done = cx
                    .update_window(any, |_, _, cx| {
                        view.update(cx, |reader, cx| reader.mark_folder(folder, on, cx))
                    })
                    .expect("mark folder");
                cx.run_until_parked();
                draw(cx, any);
                let (batch, _) = done.expect("the code is in");
                let now = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_viewed().len())
                    .expect("viewed");
                let after = top(cx);
                println!(
                    "follow {name} mark {folder} {on}: {batch:?}, {now} viewed, top {before:?} -> {after:?}"
                );
                shoot(
                    cx,
                    any,
                    &format!("{name}-mark-{}", folder.replace('/', "-")),
                );
                assert_eq!(
                    (batch.changed, batch.refused, now),
                    (changed, refused, viewed),
                    "{folder}"
                );
                // The file being read is not in these folders: the line at
                // the top holds while dozens of files fold above or below.
                assert_eq!(after, before, "{folder}: the line at the top holds");
            }
            Follow::Notice { text, folded } => {
                let (notice, n) = cx
                    .update_window(any, |_, _, cx| {
                        let reader = view.read(cx);
                        (reader.shots_notice(), reader.shots_folded(cx).len())
                    })
                    .expect("notice");
                println!("follow {name} notice: {notice:?}, {n} folded");
                assert_eq!(notice, Some((text.to_owned(), true)));
                assert_eq!(n, folded, "files folded");
            }
            Follow::Undo { viewed, folded } => {
                let top = |cx: &mut HeadlessAppContext| {
                    cx.update_window(any, |_, _, cx| view.read(cx).shots_top_line(cx))
                        .expect("top line")
                };
                let before = top(cx);
                cx.update_window(any, |_, _, cx| {
                    view.update(cx, |reader, cx| reader.shots_undo_marks(cx))
                })
                .expect("undo");
                cx.run_until_parked();
                draw(cx, any);
                let (v, f, notice) = cx
                    .update_window(any, |_, _, cx| {
                        let reader = view.read(cx);
                        (
                            reader.shots_viewed().len(),
                            reader.shots_folded(cx).len(),
                            reader.shots_notice(),
                        )
                    })
                    .expect("after undo");
                shoot(cx, any, &format!("{name}-undo"));
                assert_eq!((v, f), (viewed, folded), "after Undo: viewed, folded");
                assert_eq!(notice, None, "the notice goes with its Undo");
                assert_eq!(top(cx), before, "the line at the top holds");
            }
            Follow::Finish => {
                cx.update_window(any, |_, _, cx| {
                    view.update(cx, |reader, cx| reader.finish_review(cx))
                })
                .expect("finish");
                cx.run_until_parked();
            }
            Follow::Saves(saves) => {
                let place = cx
                    .update_window(any, |_, _, cx| view.read(cx).place(cx))
                    .expect("place");
                assert_eq!(place.is_some(), saves, "a place to save: {place:?}");
            }
            Follow::Viewed(want) => {
                let now = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_viewed().len())
                    .expect("viewed");
                assert_eq!(now, want, "files viewed");
            }
            Follow::Probe { step, count } => {
                let mut wrong = Vec::new();
                let mut seen: Vec<String> = Vec::new();
                for n in 0..count {
                    wheel(cx, any, -step);
                    draw(cx, any);
                    let now = mark(cx);
                    let file = now.current.clone().unwrap_or_default();
                    if seen.last() != Some(&file) {
                        seen.push(file.clone());
                    }
                    let follows = now.marked.is_some()
                        && now.marked == now.located
                        && (now.hovered || now.shown == Some(true));
                    if !follows {
                        println!("follow {name} probe {n}: {now:?}");
                        wrong.push(n);
                    }
                }
                println!(
                    "follow {name} probe: {} files current in turn: {}",
                    seen.len(),
                    seen.join(" ")
                );
                shoot(cx, any, &format!("{name}-probe"));
                assert!(seen.len() > 1, "the probe never left its first file");
                assert!(
                    wrong.is_empty(),
                    "the tree did not follow the code at steps {wrong:?}"
                );
            }
        }
    }
}

/// `place` finished (Done reading), with the Viewed marks of `viewed` at
/// the fixture's versions.
pub(super) fn finished_place(
    mut place: prmarmot_core::reader::place::Place,
    viewed: &[&str],
) -> prmarmot_core::reader::place::Place {
    let mut n = 0usize;
    let mut version = std::collections::HashMap::new();
    for (folder, stem, count) in FOLDERS {
        let ext = match folder.split('/').next() {
            Some("lib") => "ex",
            Some("web") => "ts",
            Some("docs") => "md",
            _ => "rs",
        };
        for i in 1..=count {
            n += 1;
            version.insert(
                format!("{folder}/{stem}{i:03}.{ext}"),
                format!("{:07x}", 0x2_000_000 + n),
            );
        }
        if folder == "docs" {
            n += 1;
        }
    }
    place.viewed = viewed
        .iter()
        .map(|path| {
            prmarmot_core::reader::viewed::mark(path, version.get(*path).map(String::as_str))
                .expect("a version")
        })
        .collect();
    place.finished_at = Some(chrono::Utc::now());
    place
}

fn follow_scene(theme: &'static str, steps: &'static [Follow], name: &str) {
    reader(
        Reader {
            theme,
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Follow(steps),
            width: 1200.,
            height: 640.,
            name: format!("tree-follow-{name}-{theme}"),
        },
        &fixture(),
    );
}

/// A passive scroll into files of closed folders: the mark goes to the
/// closed folder holding the current file ("Reading"); the folder stays
/// closed and the list keeps that row in view.
#[test]
fn tree_follow_into_a_closed_folder() {
    const STEPS: &[Follow] = &[
        Follow::Expect {
            label: "start",
            current: "docs/guide001.md",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Do(TreeOp::Wheel(-900.)),
        Follow::Expect {
            label: "closed",
            current: "lib/atlas/board/",
            mark: Want::Folder("lib/atlas"),
            shown: Some(true),
        },
        Follow::Do(TreeOp::CodeTo("web/src/w050.ts", 1)),
        Follow::Expect {
            label: "far",
            current: "web/src/w050.ts",
            mark: Want::Folder("web/src"),
            shown: Some(true),
        },
    ];
    follow_scene("light", STEPS, "closed");
}

/// Every folder opened by hand: the wheel through 240 files keeps the mark
/// on the current file's own row, in view, at every step.
#[test]
fn tree_follow_open_folders_probe() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Fold("lib", true)),
        Follow::Do(TreeOp::Fold("lib/atlas/board", true)),
        Follow::Do(TreeOp::Fold("lib/atlas/turns", true)),
        Follow::Do(TreeOp::Fold("src", true)),
        Follow::Do(TreeOp::Fold("src/board", true)),
        Follow::Do(TreeOp::Fold("src/turns", true)),
        Follow::Do(TreeOp::Fold("web", true)),
        Follow::Probe {
            step: 240.,
            count: 60,
        },
    ];
    follow_scene("light", STEPS, "open-probe");
}

/// The pointer resting on the list while the code moves by its keys: the
/// mark moves to the current file's row, but the list does not scroll to
/// it (ruling 1234), and it does not catch up once the pointer leaves.
#[test]
fn tree_follow_under_the_pointer() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Fold("web", true)),
        Follow::Do(TreeOp::Hover(120., 300.)),
        Follow::Do(TreeOp::CodeTo("web/src/w050.ts", 1)),
        Follow::Expect {
            label: "hovered",
            current: "web/src/w050.ts",
            mark: Want::Own,
            shown: Some(false),
        },
        Follow::Do(TreeOp::Hover(800., 300.)),
        Follow::Expect {
            label: "left",
            current: "web/src/w050.ts",
            mark: Want::Own,
            shown: Some(false),
        },
    ];
    follow_scene("light", STEPS, "pointer");
}

/// Find file by path keeps only matching files: a current file the query
/// leaves out carries no mark anywhere, and no folder says "Reading".
#[test]
fn tree_follow_under_find_file() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Filter("board")),
        Follow::Do(TreeOp::CodeTo("src/turns/r010.rs", 1)),
        Follow::Expect {
            label: "filtered-out",
            current: "src/turns/r010.rs",
            mark: Want::Unmarked,
            shown: None,
        },
        Follow::Do(TreeOp::CodeTo("src/board/g020.rs", 1)),
        Follow::Expect {
            label: "matching",
            current: "src/board/g020.rs",
            mark: Want::Own,
            shown: Some(true),
        },
    ];
    follow_scene("light", STEPS, "find");
}

/// Unviewed only: a viewed current file has left the tree, so no row
/// carries the mark.
#[test]
fn tree_follow_under_unviewed_only() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::View("docs/guide002.md")),
        Follow::Do(TreeOp::View("docs/guide003.md")),
        Follow::Do(TreeOp::UnviewedOnly),
        Follow::Do(TreeOp::CodeTo("docs/guide004.md", 1)),
        Follow::Do(TreeOp::Wheel(40.)),
        Follow::Expect {
            label: "viewed-current",
            current: "docs/guide00",
            mark: Want::Unmarked,
            shown: None,
        },
    ];
    follow_scene("light", STEPS, "unviewed");
}

/// Folded viewed files and a file behind Load file pass under the wheel
/// like any other: at every step the mark is on the row the tree shows the
/// current file on (its own, or the closed folder holding it), in view.
#[test]
fn tree_follow_folded_and_held_back_probe() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::View("docs/guide002.md")),
        Follow::Do(TreeOp::View("docs/guide003.md")),
        Follow::Do(TreeOp::View("docs/guide004.md")),
        Follow::Probe {
            step: 40.,
            count: 30,
        },
    ];
    follow_scene("light", STEPS, "folded-probe");
}

/// A folder marked in one step: its 40 files viewed and folded in one
/// batch, one save of the place, the line at the top held, and a notice
/// with Undo; marking it again changes nothing (the lock file held back
/// behind Load file is folded from the start). A 100-file folder marks
/// whole. Unmarking clears the ticks without unfolding, and Undo puts
/// back exactly that step's ticks and folds.
#[test]
fn folder_marked_viewed_in_one_step() {
    const STEPS: &[Follow] = &[
        Follow::MarkFolder {
            folder: "lib/atlas/board",
            on: true,
            changed: 40,
            refused: 0,
            viewed: 40,
        },
        Follow::Notice {
            text: "40 files marked viewed",
            folded: 41,
        },
        Follow::MarkFolder {
            folder: "lib/atlas/board",
            on: true,
            changed: 0,
            refused: 0,
            viewed: 40,
        },
        // Reading below the folder: 100 files fold above the line at the
        // top, which holds.
        Follow::Do(TreeOp::CodeTo("web/src/w010.ts", 3)),
        Follow::MarkFolder {
            folder: "src",
            on: true,
            changed: 100,
            refused: 0,
            viewed: 140,
        },
        Follow::Notice {
            text: "100 files marked viewed",
            folded: 141,
        },
        Follow::Undo {
            viewed: 40,
            folded: 41,
        },
        Follow::MarkFolder {
            folder: "lib",
            on: false,
            changed: 40,
            refused: 0,
            viewed: 0,
        },
        Follow::Notice {
            text: "40 files marked unviewed",
            folded: 41,
        },
        Follow::Undo {
            viewed: 40,
            folded: 41,
        },
    ];
    follow_scene("light", STEPS, "mark-folder");
}

/// Under Find file by path the command covers only the matching files;
/// under Unviewed only, the files it keeps, taken before any of them
/// leaves the list.
#[test]
fn folder_mark_under_a_filter_covers_the_matching_files() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::View("web/src/w001.ts")),
        Follow::Do(TreeOp::View("web/src/w002.ts")),
        Follow::Do(TreeOp::Filter("w01")),
        Follow::MarkFolder {
            folder: "web",
            on: true,
            changed: 10,
            refused: 0,
            viewed: 12,
        },
        Follow::Do(TreeOp::Filter("")),
        Follow::Do(TreeOp::UnviewedOnly),
        Follow::MarkFolder {
            folder: "web",
            on: false,
            changed: 0,
            refused: 0,
            viewed: 12,
        },
        Follow::MarkFolder {
            folder: "web/src",
            on: true,
            changed: 43,
            refused: 0,
            viewed: 55,
        },
    ];
    follow_scene("light", STEPS, "mark-filtered");
}

/// Finishing saves nothing more in this visit; moving the code reads the
/// pull request again, and a place is saved once more.
#[test]
fn finishing_stops_saves_until_the_reader_moves() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Wheel(-300.)),
        Follow::Saves(true),
        Follow::Finish,
        Follow::Saves(false),
        Follow::Do(TreeOp::Wheel(-300.)),
        Follow::Saves(true),
    ];
    follow_scene("light", STEPS, "finish");
}

/// Opened again after Done reading: the read starts at the first file, not
/// the saved line, with its Viewed marks; opening and leaving save nothing
/// until the reader moves.
#[test]
fn a_finished_read_reopens_with_its_marks_and_saves_nothing_until_a_move() {
    const STEPS: &[Follow] = &[
        Follow::Expect {
            label: "reopened",
            current: "docs/guide001.md",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Viewed(2),
        Follow::Saves(false),
        Follow::Do(TreeOp::Wheel(-300.)),
        Follow::Saves(true),
    ];
    reader(
        Reader {
            theme: "light",
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::FollowFinished(STEPS, &["docs/guide002.md", "lib/atlas/board/b001.ex"]),
            width: 1200.,
            height: 640.,
            name: "tree-follow-finished-reopen-light".into(),
        },
        &fixture(),
    );
}
