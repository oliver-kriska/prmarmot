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
    Held(&'static str),
    Collapsed(&'static str, bool),
    FoldFile(&'static str),
    RememberLine(&'static str),
    RevealedOrigin,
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
    /// The notice, Undo and steps fit below the code; progress stays above.
    FooterSlot,
    /// The row drawn with the keyboard ring, by its real path.
    Ring(Option<&'static str>),
    /// The reader finishes the pull request.
    Finish,
    /// Press the toolbar's Done reading where it was drawn; it must be.
    ClickDone,
    /// Whether the toolbar draws Done reading now.
    DoneShown(bool),
    /// Rest the pointer on the toolbar's Done reading until its tooltip
    /// is up (0.5 s and its 0.15 s entrance).
    HoverDone,
    HoverViewed,
    /// Choose Done reading in More.
    MoreDone,
    /// Whether this visit was finished.
    Finished(bool),
    /// Whether the reader has a place to save now.
    Saves(bool),
    /// How many files are viewed now.
    Viewed(usize),
    /// The folders the reading holds open now, sorted.
    Opened(&'static [&'static str]),
    /// Whether the folder kept by this path is open.
    IsOpen(&'static str, bool),
    /// Whether the list says the current file is hidden by its filter.
    Hidden(bool),
    /// Remember the tree as it is now.
    Snapshot,
    /// Take a picture now, named after this label.
    Shoot(&'static str),
    /// The folder menu is open on this folder with these rows, in order
    /// (`None`: no menu open).
    Menu(Option<(&'static str, &'static [&'static str])>),
    /// Choose the open menu's row, as a click on it does.
    MenuPick(usize),
    /// This folder row's tally: its listed files and how many are viewed.
    Tally(&'static str, usize, usize),
    /// The tree's keyboard cursor is on this real path's row.
    Cursor(&'static str),
    /// Whether keyboard focus is on the tree itself.
    TreeFocused(bool),
    /// Since the snapshot, the folds changed this many times and the list
    /// moved (or not).
    Since {
        folds: u64,
        list_moved: bool,
    },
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

/// A scene's own copy of the fixture, in a temporary directory of its
/// own (never among the pictures), removed when the scene is done with it.
struct Fixture(PathBuf);

impl std::ops::Deref for Fixture {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The fictional 240-file pull request, written for one scene.
fn fixture() -> Fixture {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("prmarmot-tree-follow-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let fixture = Fixture(dir);
    let dir: &Path = &fixture;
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
    fixture
}

/// A left click at `at`, the pointer moved there first.
pub(super) fn click(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    at: gpui::Point<gpui::Pixels>,
) {
    cx.update_window(any, |_, window, cx| {
        let moved = gpui::MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        };
        window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
    })
    .expect("hover");
    // Hit tests read the frame drawn under the pointer.
    draw(cx, any);
    cx.update_window(any, |_, window, cx| {
        let down = gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
    })
    .expect("click");
    cx.run_until_parked();
}

pub(super) fn draw(cx: &mut HeadlessAppContext, any: AnyWindowHandle) {
    // A probe not drawn again leaves no stale bounds behind.
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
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

pub(super) fn wheel(cx: &mut HeadlessAppContext, any: AnyWindowHandle, points: f32) {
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

/// Where a probed element was last drawn.
fn probe(key: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow().get(key).copied())
}

/// The tabs' and the code's bounds as last drawn.
fn layout() -> (
    Option<gpui::Bounds<gpui::Pixels>>,
    Option<gpui::Bounds<gpui::Pixels>>,
) {
    (probe("reader-tabs"), probe("reader-code"))
}

/// The middle of a shown tree row, in window points.
fn row_center(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    view: &gpui::Entity<crate::reader::ReaderView>,
    path: &str,
) -> gpui::Point<gpui::Pixels> {
    cx.update_window(any, |_, _, cx| view.read(cx).shots_row_center(path))
        .expect("row")
        .unwrap_or_else(|| panic!("{path}'s row is not shown"))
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
    let mut snap: Option<crate::shots::TreeMark> = None;
    let top = |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).shots_top_line(cx));
    let mut origin = None;
    for step in steps {
        match *step {
            Follow::FoldFile(path) => {
                cx.update(|cx| view.update(cx, |r, cx| r.shots_fold_file(path, true, cx)));
                draw(cx, any);
            }
            Follow::RememberLine(path) => {
                let (file, line) = top(cx).expect("reading code");
                assert_eq!(file, path);
                assert!(line > 1);
                origin = Some(TreeOp::CodeTo(path, line));
            }
            Follow::RevealedOrigin => {
                // As for Jump back, revealing a line puts it below the
                // pinned bar. Compare with a direct jump to that line.
                let returned = top(cx).expect("back in the code");
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |r, cx| r.shots_tree(origin.unwrap(), window, cx));
                })
                .expect("reveal the origin");
                cx.run_until_parked();
                draw(cx, any);
                assert_eq!(top(cx), Some(returned));
            }
            Follow::Opened(want) => {
                let now = mark(cx);
                assert_eq!(now.opened, want, "folders the reading holds open");
            }
            Follow::IsOpen(key, open) => {
                let now = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_folder_open(key))
                    .expect("open");
                assert_eq!(now, open, "{key} open");
            }
            Follow::Collapsed(path, folded) => {
                let now = cx.update(|cx| view.read(cx).shots_collapsed(path, cx));
                assert_eq!(now, folded, "{path} folded in the diff");
            }
            Follow::Hidden(hidden) => {
                let now = mark(cx);
                assert_eq!(now.hidden, hidden, "hidden by filter: {now:?}");
            }
            Follow::Snapshot => snap = Some(mark(cx)),
            Follow::Shoot(label) => {
                draw(cx, any);
                shoot(cx, any, &format!("{name}-{label}"));
            }
            Follow::Menu(want) => {
                let now = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_menu())
                    .expect("menu");
                let want = want.map(|(folder, rows)| {
                    (
                        folder.to_owned(),
                        rows.iter().map(|row| (*row).to_owned()).collect::<Vec<_>>(),
                    )
                });
                assert_eq!(now, want, "the folder menu");
            }
            Follow::MenuPick(at) => {
                cx.update_window(any, |_, _, cx| {
                    view.update(cx, |reader, cx| reader.shots_menu_pick(at, cx));
                })
                .expect("pick");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Tally(path, files, viewed) => {
                let tally = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_folder_tally(path))
                    .expect("tally")
                    .expect("a folder row");
                assert_eq!((tally.files, tally.viewed), (files, viewed), "{path} tally");
            }
            Follow::TreeFocused(want) => {
                let now = cx
                    .update_window(any, |_, window, cx| {
                        view.read(cx).shots_tree_focused(window)
                    })
                    .expect("focus");
                assert_eq!(now, want, "focus on the tree");
            }
            Follow::Cursor(path) => {
                let cursor = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_tree_cursor())
                    .expect("cursor");
                assert_eq!(cursor.as_deref(), Some(path), "the tree's cursor");
            }
            Follow::Do(TreeOp::HoverRow(path)) => {
                let at = row_center(cx, any, view, path);
                cx.update_window(any, |_, window, cx| {
                    let moved = gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
                })
                .expect("hover");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Do(TreeOp::ClickRow(path)) => {
                let at = row_center(cx, any, view, path);
                click(cx, any, at);
                draw(cx, any);
            }
            Follow::Do(TreeOp::ClickMore(path)) => {
                let center = row_center(cx, any, view, path);
                let width = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_rail_width())
                    .expect("width");
                // The button sits 4 pt in from the row's end, about 20 wide.
                let at = gpui::point(center.x + width / 2. - gpui::px(14.), center.y);
                cx.update_window(any, |_, window, cx| {
                    let moved = gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
                })
                .expect("hover");
                draw(cx, any);
                cx.update_window(any, |_, window, cx| {
                    let down = gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position: at,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                    let up = gpui::MouseUpEvent {
                        button: gpui::MouseButton::Left,
                        position: at,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                })
                .expect("click");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Do(TreeOp::RightClick(path)) => {
                let at = row_center(cx, any, view, path);
                cx.update_window(any, |_, window, cx| {
                    let moved = gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
                    let down = gpui::MouseDownEvent {
                        button: gpui::MouseButton::Right,
                        position: at,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                    let up = gpui::MouseUpEvent {
                        button: gpui::MouseButton::Right,
                        position: at,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                })
                .expect("right-click");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Do(TreeOp::Press(keys)) | Follow::Held(keys) => {
                draw(cx, any);
                cx.update_window(any, |_, window, cx| {
                    let event = gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke::parse(keys).expect("a keystroke"),
                        is_held: matches!(step, Follow::Held(_)),
                        prefer_character_input: false,
                    };
                    window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx);
                })
                .expect("press");
                cx.run_until_parked();
                draw(cx, any);
            }
            Follow::Since { folds, list_moved } => {
                let then = snap.clone().expect("a snapshot");
                let now = mark(cx);
                println!("follow {name} since: {then:?} -> {now:?}");
                assert_eq!(now.folds_gen - then.folds_gen, folds, "fold updates");
                assert_eq!(now.list_top != then.list_top, list_moved, "the list moved");
            }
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
                let before = top(cx);
                draw(cx, any);
                let layout_before = layout();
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
                // The notice comes up in the footer's slot: the tabs and the
                // code stay where they were (design).
                assert_eq!(layout(), layout_before, "{folder}: nothing moves");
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
                // In the footer, its Undo directly after the words.
                draw(cx, any);
                let slot = probe("reader-footer-notice").expect("the notice in the footer");
                let undo = probe("reader-footer-undo").expect("Undo beside it");
                let code = probe("reader-code").expect("code drawn");
                println!("follow {name} notice slot {slot:?}, undo {undo:?}");
                assert!(slot.top() >= code.bottom(), "below the code, in the footer");
                assert!(
                    undo.left() > slot.left() && undo.right() <= slot.right() + gpui::px(0.5),
                    "Undo ends the slot"
                );
            }
            Follow::Undo { viewed, folded } => {
                let before = top(cx);
                draw(cx, any);
                let layout_before = layout();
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
                assert_eq!(layout(), layout_before, "nothing moves as it goes");
                assert_eq!(probe("reader-footer-notice"), None, "the slot is empty");
            }
            Follow::FooterSlot => {
                draw(cx, any);
                let slot = probe("reader-footer-notice").expect("the notice in the footer");
                let steps = probe("reader-footer-steps").expect("the steps stay");
                let width = cx
                    .update_window(any, |_, window, _| window.viewport_size().width)
                    .expect("width");
                let progress = probe("reader-top-count").expect("progress beside the navigation");
                let undo = probe("reader-footer-undo").expect("Undo stays with the notice");
                assert!(progress.bottom() <= slot.top());
                assert!(undo.left() > slot.left() && undo.right() <= slot.right() + gpui::px(0.5));
                assert!(
                    slot.right() <= steps.left(),
                    "the notice never crowds the steps"
                );
                assert!(steps.right() <= width, "the steps inside the window");
                assert!(
                    probe("reader-footer-shown").is_none(),
                    "all six files are shown"
                );
                assert!(probe("reader-footer-count").is_none());
            }
            Follow::Ring(want) => {
                draw(cx, any);
                let ring = cx
                    .update_window(any, |_, window, cx| {
                        view.read(cx).shots_tree_ring(window, cx)
                    })
                    .expect("ring");
                println!("follow {name} ring: {ring:?}");
                assert_eq!(ring.as_deref(), want, "the keyboard ring");
            }
            Follow::Finish => {
                cx.update_window(any, |_, _, cx| {
                    view.update(cx, |reader, cx| reader.finish_review(cx))
                })
                .expect("finish");
                cx.run_until_parked();
            }
            Follow::ClickDone => {
                draw(cx, any);
                let at = crate::reader::ReaderView::shots_done_at()
                    .expect("Done reading drawn")
                    .center();
                click(cx, any, at);
            }
            Follow::HoverDone | Follow::HoverViewed => {
                draw(cx, any);
                let at = if matches!(step, Follow::HoverViewed) {
                    probe("first-viewed").expect("Viewed drawn")
                } else {
                    crate::reader::ReaderView::shots_done_at().expect("Done reading drawn")
                }
                .center();
                cx.update_window(any, |_, window, cx| {
                    let event = gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                })
                .expect("hover");
                let_time_pass(cx, any, Duration::from_millis(800));
                draw(cx, any);
            }
            Follow::DoneShown(want) => {
                draw(cx, any);
                let drawn = crate::reader::ReaderView::shots_done_at().is_some();
                assert_eq!(drawn, want, "Done reading in the toolbar");
            }
            Follow::MoreDone => {
                cx.update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| {
                        reader.shots_more(crate::reader::more::MoreItem::DoneReading, window, cx)
                    })
                })
                .expect("more");
                cx.run_until_parked();
            }
            Follow::Finished(want) => {
                let finished = cx
                    .update_window(any, |_, _, cx| view.read(cx).shots_finished())
                    .expect("finished");
                assert_eq!(finished, want, "the visit finished");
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
                    // At most the current file's own chain is held open
                    // by the reading.
                    let chain = now
                        .opened
                        .iter()
                        .all(|folder| file.starts_with(&format!("{folder}/")));
                    let follows = now.marked.is_some()
                        && now.marked == now.located
                        && (now.hovered || now.shown == Some(true))
                        && chain;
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

/// The owner's ruling: a passive scroll into files of closed folders opens
/// them, so the file's own row carries the mark, in view; leaving them for
/// another folder closes again what the reading opened.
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
            label: "opened",
            current: "lib/atlas/board/",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Opened(&["lib", "lib/atlas", "lib/atlas/board"]),
        Follow::Do(TreeOp::CodeTo("web/src/w050.ts", 1)),
        Follow::Expect {
            label: "far",
            current: "web/src/w050.ts",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Opened(&["web", "web/src"]),
        Follow::IsOpen("lib", false),
        Follow::IsOpen("lib/atlas/board", false),
        Follow::IsOpen("docs", true),
    ];
    follow_scene("light", STEPS, "closed");
}

/// Between sibling folders: src stays open, the folder left closes.
#[test]
fn tree_follow_between_sibling_folders() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::CodeTo("src/board/g010.rs", 1)),
        Follow::Opened(&["src", "src/board"]),
        Follow::Do(TreeOp::CodeTo("src/turns/r010.rs", 1)),
        Follow::Expect {
            label: "sibling",
            current: "src/turns/r010.rs",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Opened(&["src", "src/turns"]),
        Follow::IsOpen("src/board", false),
    ];
    follow_scene("light", STEPS, "sibling");
}

/// A folder opened by hand stays open when the reading leaves it; only
/// what the reading opened inside it closes.
#[test]
fn tree_follow_leaves_hand_opened_folders_open() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Fold("lib", true)),
        Follow::Do(TreeOp::FocusCode),
        Follow::Do(TreeOp::CodeTo("lib/atlas/board/b010.ex", 1)),
        Follow::Opened(&["lib/atlas/board"]),
        Follow::Do(TreeOp::CodeTo("web/src/w010.ts", 1)),
        Follow::IsOpen("lib", true),
        Follow::IsOpen("lib/atlas/board", false),
        Follow::Expect {
            label: "left",
            current: "web/src/w010.ts",
            mark: Want::Own,
            shown: Some(true),
        },
    ];
    follow_scene("light", STEPS, "hand-opened");
}

/// Closed by hand while reading inside it: src stays closed, "Reading",
/// while the reading moves between its files; leaving and coming back
/// opens it again.
#[test]
fn tree_follow_keeps_a_hand_closed_folder_closed() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::CodeTo("src/board/g010.rs", 1)),
        Follow::Do(TreeOp::Fold("src", false)),
        Follow::Do(TreeOp::FocusCode),
        Follow::Do(TreeOp::CodeTo("src/turns/r010.rs", 1)),
        Follow::Expect {
            label: "held",
            current: "src/turns/r010.rs",
            mark: Want::Folder("src"),
            shown: Some(true),
        },
        Follow::IsOpen("src", false),
        Follow::Do(TreeOp::CodeTo("web/src/w010.ts", 1)),
        Follow::Do(TreeOp::CodeTo("src/board/g020.rs", 1)),
        Follow::Expect {
            label: "back",
            current: "src/board/g020.rs",
            mark: Want::Own,
            shown: Some(true),
        },
    ];
    follow_scene("light", STEPS, "hand-closed");
}

/// The 241-file tree opens compact; the wheel through three folders keeps
/// the mark on the current file's own row, in view, with at most that
/// file's chain held open by the reading at every step.
#[test]
fn tree_follow_compact_probe() {
    const STEPS: &[Follow] = &[Follow::Probe {
        step: 240.,
        count: 90,
    }];
    follow_scene("light", STEPS, "compact-probe");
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
/// mark stays live (on the closed folder holding the file), but nothing
/// opens, closes or scrolls (ruling 1234); once the pointer leaves, the
/// tree follows the current file once, in one update, without opening the
/// folders passed meanwhile.
#[test]
fn tree_follow_under_the_pointer() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Hover(120., 300.)),
        Follow::Snapshot,
        Follow::Do(TreeOp::CodeTo("lib/atlas/board/b010.ex", 1)),
        Follow::Do(TreeOp::CodeTo("src/board/g010.rs", 1)),
        Follow::Do(TreeOp::CodeTo("web/src/w050.ts", 1)),
        Follow::Expect {
            label: "hovered",
            current: "web/src/w050.ts",
            mark: Want::Folder("web/src"),
            shown: None,
        },
        Follow::Since {
            folds: 0,
            list_moved: false,
        },
        Follow::Do(TreeOp::Hover(800., 300.)),
        Follow::Expect {
            label: "released",
            current: "web/src/w050.ts",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Opened(&["web", "web/src"]),
        Follow::Since {
            folds: 1,
            list_moved: true,
        },
    ];
    follow_scene("light", STEPS, "pointer");
}

/// The tree in use by the keyboard: the same wait, and one catch-up when
/// focus leaves it.
#[test]
fn tree_follow_waits_for_keyboard_focus() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Focus),
        Follow::Snapshot,
        Follow::Do(TreeOp::CodeTo("src/turns/r020.rs", 1)),
        Follow::Do(TreeOp::CodeTo("web/src/w030.ts", 1)),
        Follow::Since {
            folds: 0,
            list_moved: false,
        },
        Follow::Do(TreeOp::FocusCode),
        Follow::Expect {
            label: "released",
            current: "web/src/w030.ts",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Since {
            folds: 1,
            list_moved: true,
        },
    ];
    follow_scene("light", STEPS, "focus");
}

/// A click in the tree is deliberate input to it: a passive follow waits,
/// with the pointer gone from the list and keyboard focus still on the
/// tree. A wheel over the code is the next deliberate input: the tree
/// follows at once, focus left where it was.
#[test]
fn tree_follow_resumes_when_the_code_is_wheeled_after_a_click() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::ClickRow("docs")),
        Follow::TreeFocused(true),
        Follow::Do(TreeOp::Hover(800., 300.)),
        Follow::Snapshot,
        Follow::Do(TreeOp::CodeTo("src/turns/r020.rs", 1)),
        Follow::Since {
            folds: 0,
            list_moved: false,
        },
        Follow::Do(TreeOp::Wheel(-300.)),
        Follow::Expect {
            label: "wheeled",
            current: "src/turns/r0",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::TreeFocused(true),
    ];
    follow_scene("light", STEPS, "click-then-wheel");
}

/// A folder's menu open on the tree: the same wait, with the pointer gone
/// from the list, and one catch-up when the menu closes.
#[test]
fn tree_follow_waits_for_a_folder_menu() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::RightClick("docs")),
        Follow::Menu(Some(("docs", &["Mark 6 files as viewed"]))),
        Follow::Do(TreeOp::Hover(800., 300.)),
        Follow::Snapshot,
        Follow::Do(TreeOp::CodeTo("web/src/w050.ts", 1)),
        Follow::Since {
            folds: 0,
            list_moved: false,
        },
        Follow::Do(TreeOp::Press("escape")),
        Follow::Menu(None),
        Follow::Expect {
            label: "closed",
            current: "web/src/w050.ts",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Since {
            folds: 1,
            list_moved: true,
        },
    ];
    follow_scene("light", STEPS, "menu");
}

/// Find file by path keeps only matching files: a current file the query
/// leaves out carries no mark anywhere, the list says so with Clear
/// filters and stays still; a matching file is followed as ever.
#[test]
fn tree_follow_under_find_file() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Filter("board")),
        Follow::Snapshot,
        Follow::Do(TreeOp::CodeTo("src/turns/r010.rs", 1)),
        Follow::Expect {
            label: "filtered-out",
            current: "src/turns/r010.rs",
            mark: Want::Unmarked,
            shown: None,
        },
        Follow::Hidden(true),
        Follow::Since {
            folds: 0,
            list_moved: false,
        },
        Follow::Do(TreeOp::CodeTo("src/board/g020.rs", 1)),
        Follow::Expect {
            label: "matching",
            current: "src/board/g020.rs",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Hidden(false),
    ];
    follow_scene("light", STEPS, "find");
}

/// The file keys cross a folder excluded by the path filter and skip a
/// viewed file. Marking the destination Viewed hides it, but Previous
/// still starts there. Clearing the query restores the intervening folder.
#[test]
fn file_keys_follow_both_files_filters() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::View("src/board/g001.rs")),
        Follow::Do(TreeOp::UnviewedOnly),
        Follow::Do(TreeOp::Filter("board")),
        Follow::Do(TreeOp::FocusCode),
        Follow::Do(TreeOp::CodeTo("lib/atlas/board/b040.ex", 1)),
        Follow::Do(TreeOp::Press(".")),
        Follow::Expect {
            label: "next",
            current: "src/board/g002.rs",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Do(TreeOp::Press("v")),
        Follow::Hidden(true),
        Follow::Do(TreeOp::Press(",")),
        Follow::Expect {
            label: "previous",
            current: "lib/atlas/board/b040.ex",
            mark: Want::Own,
            shown: Some(true),
        },
        Follow::Do(TreeOp::Filter("no-such-path")),
        Follow::Do(TreeOp::Press(".")),
        Follow::Expect {
            label: "empty",
            current: "lib/atlas/board/b040.ex",
            mark: Want::Unmarked,
            shown: None,
        },
        Follow::Do(TreeOp::Filter("")),
        Follow::Do(TreeOp::Press(".")),
        Follow::Expect {
            label: "cleared",
            current: "lib/atlas/turns/t001.ex",
            mark: Want::Own,
            shown: Some(true),
        },
    ];
    follow_scene("light", STEPS, "file-keys");
}

/// Unviewed only: a viewed current file has left the tree, so no row
/// carries the mark, and the list says the filter hides it.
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
        Follow::Hidden(true),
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
        Follow::Do(TreeOp::Fold("lib", true)),
        Follow::Do(TreeOp::Fold("lib/atlas/board", true)),
        Follow::Do(TreeOp::Fold("lib/atlas/turns", true)),
        Follow::Do(TreeOp::ScrollRail(52.)),
        Follow::Snapshot,
        Follow::MarkFolder {
            folder: "lib/atlas/board",
            on: true,
            changed: 40,
            refused: 0,
            viewed: 40,
        },
        Follow::IsOpen("lib/atlas/board", false),
        Follow::Since {
            folds: 1,
            list_moved: false,
        },
        Follow::Notice {
            text: "40 files marked viewed",
            folded: 41,
        },
        Follow::Do(TreeOp::Fold("lib/atlas/board", true)),
        Follow::MarkFolder {
            folder: "lib/atlas/board",
            on: true,
            changed: 0,
            refused: 0,
            viewed: 40,
        },
        Follow::IsOpen("lib/atlas/board", true),
        // Reading below the folder: 100 files fold above the line at the
        // top, which holds.
        Follow::Do(TreeOp::CodeTo("web/src/w010.ts", 3)),
        Follow::Do(TreeOp::Fold("src", true)),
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
        Follow::IsOpen("src", false),
        Follow::Undo {
            viewed: 40,
            folded: 41,
        },
        Follow::IsOpen("src", true),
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
        Follow::Do(TreeOp::Fold("web", true)),
        Follow::Do(TreeOp::View("web/src/w001.ts")),
        Follow::Do(TreeOp::View("web/src/w002.ts")),
        Follow::Do(TreeOp::Filter("w01")),
        Follow::MarkFolder {
            folder: "web/src",
            on: true,
            changed: 10,
            refused: 0,
            viewed: 12,
        },
        Follow::IsOpen("web", false),
        Follow::Tally("web/src", 55, 12),
        Follow::Do(TreeOp::Filter("")),
        Follow::IsOpen("web", true),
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
        Follow::IsOpen("web", true),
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

/// A scene on the demo pull request's six files (demo-labs/atlas#128), in
/// a skin.
fn folder_scene(
    theme: &'static str,
    skin: &'static str,
    width: f32,
    steps: &'static [Follow],
    name: &str,
) {
    READER_SKIN.with(|cell| cell.set(skin));
    let atlas = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/demo/reader/atlas-128");
    reader(
        Reader {
            theme,
            colors: "app",
            split: false,
            comments: crate::reader::Comments::Expanded,
            act: Act::Follow(steps),
            width,
            height: 640.,
            name: format!("folder-row-{name}-{skin}-{theme}"),
        },
        &atlas,
    );
    READER_SKIN.with(|cell| cell.set("classic"));
}

/// The closed src folder of three with one viewed, the reading inside it:
/// the some-viewed slot, "3 files · 1 viewed", "Reading"; a right-click
/// opens its counted menu ("Mark 2 files as viewed", "Mark 1 file as
/// unviewed"), and choosing the first marks the rest: the all-viewed
/// slot. In both appearances and both skins.
const FOLDER_MENU: &[Follow] = &[
    Follow::Do(TreeOp::Jump("src/turns.rs")),
    Follow::Do(TreeOp::View("src/lib.rs")),
    Follow::Tally("src", 3, 1),
    Follow::Do(TreeOp::Fold("src", false)),
    Follow::Do(TreeOp::FocusCode),
    Follow::Shoot("closed"),
    Follow::Do(TreeOp::RightClick("src")),
    Follow::Menu(Some((
        "src",
        &["Mark 2 files as viewed", "Mark 1 file as unviewed"],
    ))),
    Follow::Shoot("menu"),
    Follow::MenuPick(0),
    Follow::Menu(None),
    Follow::Tally("src", 3, 3),
    Follow::Shoot("all"),
];

#[test]
fn folder_row_counts_and_menu() {
    for skin in ["classic", "glacier"] {
        for theme in ["light", "dark"] {
            folder_scene(theme, skin, 1200., FOLDER_MENU, "menu");
        }
    }
}

/// The narrow window's file list: the same row, the count shortened only
/// if the width runs out.
#[test]
fn folder_row_narrow() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Jump("src/turns.rs")),
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::Do(TreeOp::Fold("src", false)),
        Follow::Do(TreeOp::Picker),
        Follow::Shoot("picker"),
    ];
    folder_scene("light", "classic", 900., STEPS, "narrow");
}

/// The keyboard's way: Shift+F10 on the cursor's folder opens its menu,
/// Escape closes it; `v` on a folder marks the rest, or unmarks all once
/// all is viewed; the More button opens the same menu; under Unviewed only
/// a folder marked by `v` leaves, and the cursor goes to the next row
/// that stays.
#[test]
fn folder_row_keys_and_more() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Jump("src/turns.rs")),
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::Do(TreeOp::Focus),
        Follow::Do(TreeOp::CursorTo("src")),
        Follow::Do(TreeOp::Press("shift-f10")),
        Follow::Menu(Some((
            "src",
            &["Mark 2 files as viewed", "Mark 1 file as unviewed"],
        ))),
        Follow::Shoot("keyboard"),
        Follow::Do(TreeOp::Press("escape")),
        Follow::Menu(None),
        // Escape closed the menu, not the reader: focus is back on the tree.
        Follow::TreeFocused(true),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 3),
        Follow::IsOpen("src", false),
        Follow::Expect {
            label: "closed-around-reading",
            current: "src/turns.rs",
            mark: Want::Folder("src"),
            shown: Some(true),
        },
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 0),
        Follow::IsOpen("src", false),
        // On a file, `v` is that file's tick.
        Follow::Do(TreeOp::CursorTo("lib/atlas/board.ex")),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("lib/atlas", 1, 1),
        Follow::Cursor("lib/atlas"),
        Follow::IsOpen("lib", false),
        Follow::Held("v"),
        Follow::Tally("lib/atlas", 1, 1),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("lib/atlas", 1, 0),
        Follow::Cursor("lib/atlas/board.ex"),
        Follow::IsOpen("lib", true),
        Follow::Collapsed("lib/atlas/board.ex", false),
        Follow::Do(TreeOp::HoverRow("lib/atlas")),
        Follow::Shoot("hover"),
        Follow::Do(TreeOp::ClickMore("lib/atlas")),
        Follow::Menu(Some(("lib/atlas", &["Mark 1 file as viewed"]))),
        Follow::Shoot("more"),
        Follow::Do(TreeOp::Press("escape")),
        Follow::Menu(None),
        Follow::Do(TreeOp::UnviewedOnly),
        Follow::Do(TreeOp::Focus),
        Follow::Do(TreeOp::CursorTo("src")),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("web/src", 1, 0),
        Follow::Cursor("web/src"),
    ];
    folder_scene("light", "classic", 1200., STEPS, "keys");
}

#[test]
fn folder_second_v_undoes_just_the_file_until_the_reader_moves() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Jump("src/turns.rs")),
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::Do(TreeOp::View("src/board/group.rs")),
        Follow::Do(TreeOp::CodeTo("src/turns.rs", 17)),
        Follow::Do(TreeOp::Focus),
        Follow::Do(TreeOp::CursorTo("src/turns.rs")),
        Follow::RememberLine("src/turns.rs"),
        Follow::Shoot("before"),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 3),
        Follow::Cursor("src"),
        Follow::Collapsed("src/turns.rs", true),
        Follow::Shoot("closed"),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 2),
        Follow::Cursor("src/turns.rs"),
        Follow::Collapsed("src/turns.rs", false),
        Follow::Collapsed("src/lib.rs", true),
        Follow::IsOpen("src/board", false),
        Follow::Shoot("restored"),
        Follow::RevealedOrigin,
        Follow::FoldFile("src/turns.rs"),
        Follow::Do(TreeOp::Press("v")),
        Follow::Cursor("src"),
        Follow::Do(TreeOp::Press("v")),
        Follow::Cursor("src/turns.rs"),
        Follow::Collapsed("src/turns.rs", true),
        Follow::Do(TreeOp::Press("v")),
        Follow::Cursor("src"),
        Follow::Do(TreeOp::Press("down")),
        Follow::Do(TreeOp::Press("up")),
        Follow::Cursor("src"),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 0),
        Follow::IsOpen("src", false),
        Follow::Collapsed("src/turns.rs", true),
    ];
    folder_scene("light", "classic", 1200., STEPS, "second-v");
}

/// A last match is not the last file. Completing a nested folder from
/// the code closes just that row, even when its parent is now done too.
#[test]
fn folder_last_tick_keeps_code_focus_and_respects_a_reopen() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Filter("turns.rs")),
        Follow::Do(TreeOp::View("src/turns.rs")),
        Follow::IsOpen("src", true),
        Follow::Do(TreeOp::Filter("")),
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::Do(TreeOp::Jump("src/board/group.rs")),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 3),
        Follow::IsOpen("src", true),
        Follow::IsOpen("src/board", false),
        Follow::Cursor("src/board"),
        Follow::TreeFocused(false),
        Follow::Expect {
            label: "last-file",
            current: "src/board/group.rs",
            mark: Want::Folder("src/board"),
            shown: Some(true),
        },
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 2),
        Follow::IsOpen("src/board", false),
        Follow::Do(TreeOp::Fold("src/board", true)),
        Follow::Do(TreeOp::Press("v")),
        Follow::Tally("src", 3, 3),
        Follow::IsOpen("src/board", true),
    ];
    folder_scene("light", "classic", 1200., STEPS, "last-tick");
}

#[test]
fn folder_cursor_skips_a_removed_branch_under_unviewed_only() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Jump("src/turns.rs")),
        Follow::Do(TreeOp::UnviewedOnly),
        Follow::Do(TreeOp::Focus),
        Follow::Do(TreeOp::CursorTo("src/board")),
        Follow::Do(TreeOp::Press("v")),
        Follow::Cursor("src/lib.rs"),
        Follow::Do(TreeOp::CursorTo("web/src/board.ts")),
        Follow::Do(TreeOp::Press("v")),
        Follow::Cursor("src/turns.rs"),
        Follow::Expect {
            label: "unchanged",
            current: "src/turns.rs",
            mark: Want::Own,
            shown: Some(true),
        },
    ];
    folder_scene("light", "classic", 1200., STEPS, "cursor");
}

/// A folder's menu opened from the keyboard: the ring leaves the folder's
/// row and the focus shows on the menu's first row, which Enter chooses;
/// Escape closes it and the ring is back on the folder. The Reading
/// stroke stays on the file being read throughout.
#[test]
fn folder_menu_takes_the_focus_ring() {
    const STEPS: &[Follow] = &[
        Follow::Do(TreeOp::Jump("src/turns.rs")),
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::Do(TreeOp::Focus),
        Follow::Do(TreeOp::CursorTo("src")),
        Follow::Ring(Some("src")),
        Follow::Do(TreeOp::Press("shift-f10")),
        Follow::Menu(Some((
            "src",
            &["Mark 2 files as viewed", "Mark 1 file as unviewed"],
        ))),
        Follow::Ring(None),
        Follow::Shoot("open"),
        Follow::Do(TreeOp::Press("escape")),
        Follow::Menu(None),
        Follow::Ring(Some("src")),
        Follow::Shoot("closed"),
        // Again; Enter takes the active row: the first one.
        Follow::Do(TreeOp::Press("shift-f10")),
        Follow::Do(TreeOp::Press("enter")),
        Follow::Menu(None),
        Follow::Tally("src", 3, 3),
        Follow::Ring(Some("src")),
    ];
    for theme in ["light", "dark"] {
        folder_scene(theme, "classic", 1200., STEPS, "menu-ring");
    }
}

/// Two files viewed, then all six: the check replaces the track beside
/// Files and Threads. Keep the existing shot names for comparison.
const PROGRESS: &[Follow] = &[
    Follow::Do(TreeOp::Jump("src/turns.rs")),
    Follow::Do(TreeOp::View("src/lib.rs")),
    Follow::Viewed(2),
    Follow::Shoot("two"),
    Follow::Finished(false),
    Follow::Do(TreeOp::View("lib/atlas/board.ex")),
    Follow::Do(TreeOp::View("src/board/group.rs")),
    Follow::Do(TreeOp::View("src/turns.rs")),
    Follow::Do(TreeOp::View("web/src/board.ts")),
    Follow::Viewed(6),
    Follow::Shoot("all"),
];

#[test]
fn review_progress_beside_navigation() {
    for skin in ["classic", "glacier"] {
        for theme in ["light", "dark"] {
            folder_scene(theme, skin, 1200., PROGRESS, "footer");
        }
    }
    folder_scene("light", "classic", 900., PROGRESS, "footer-900");
    folder_scene("light", "classic", 740., PROGRESS, "footer-740");
    folder_scene("light", "classic", 470., PROGRESS, "footer-470");
}

/// The notice and Undo never displace progress, even at 470 pt.
#[test]
fn folder_mark_notice_in_the_footer() {
    const MARK: &[Follow] = &[
        Follow::MarkFolder {
            folder: "web",
            on: true,
            changed: 1,
            refused: 0,
            viewed: 2,
        },
        Follow::FooterSlot,
        Follow::DoneShown(true),
        Follow::Shoot("noticed"),
    ];
    folder_scene("light", "classic", 1200., MARK, "notice");
    folder_scene("light", "classic", 740., MARK, "notice-740");
    folder_scene("light", "classic", 470., MARK, "notice-470");
}

#[test]
fn viewed_hint_without_the_filter() {
    folder_scene(
        "light",
        "classic",
        900.,
        &[Follow::HoverViewed],
        "viewed-hint",
    );
    folder_scene(
        "light",
        "classic",
        900.,
        &[Follow::Do(TreeOp::UnviewedOnly), Follow::HoverViewed],
        "viewed-filtered",
    );
}

/// The toolbar offers Done reading even at partial progress and at the
/// smallest width. More still explains what the command keeps.
#[test]
fn done_reading_from_the_toolbar_and_from_more() {
    const FOOTER_DONE: &[Follow] = &[
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::DoneShown(true),
        Follow::Finished(false),
        Follow::ClickDone,
        Follow::Finished(true),
    ];
    folder_scene("light", "classic", 1200., FOOTER_DONE, "done-footer");
    folder_scene("light", "classic", 740., FOOTER_DONE, "done-footer-740");
    folder_scene("light", "classic", 470., FOOTER_DONE, "done-footer-470");
    const MORE_DONE: &[Follow] = &[
        Follow::DoneShown(true),
        Follow::Finished(false),
        Follow::MoreDone,
        Follow::Finished(true),
    ];
    folder_scene("light", "classic", 460., MORE_DONE, "done-more");
    // Last, in scenes of their own: the pointer resting on the button,
    // its tooltip up.
    const HINT: &[Follow] = &[
        Follow::Do(TreeOp::View("src/lib.rs")),
        Follow::DoneShown(true),
        Follow::HoverDone,
    ];
    folder_scene("light", "classic", 1200., HINT, "done-hint");
    folder_scene("light", "classic", 740., HINT, "done-hint-740");
    folder_scene("light", "classic", 470., HINT, "done-hint-470");
}
