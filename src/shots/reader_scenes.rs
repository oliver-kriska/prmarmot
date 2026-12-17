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

fn long_deletion(name: &str) -> PathBuf {
    let atlas = atlas("atlas-128");
    let mut diff = std::fs::read_to_string(atlas.join("compare.diff")).unwrap();
    diff.push_str("@@ -20,81 +29,1 @@\n // Old thresholds\n");
    for i in 1..=80 {
        diff.push_str(&format!("-export const LIMIT_{i} = {i};\n"));
    }
    fixture_variant(
        &atlas,
        name,
        |pull| pull["deletions"] = 105.into(),
        Some(&diff),
    )
}

fn board_root() -> gpui::Entity<crate::app::RootView> {
    crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("board")
}

fn resume(
    board: &mut OpenPrBoard,
    place: prmarmot_core::reader::place::Place,
) -> gpui::Entity<crate::reader::ReaderView> {
    let view = open_place(board, place);
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        let reader = view.read(cx);
        reader.shown() && reader.shots_review_loaded()
    });
    assert!(board.cx.update(|cx| view.read(cx).shots_review_loaded()));
    HoldProbe {
        any: board.window,
        view: &view,
    }
    .draw(&mut board.cx);
    view
}

fn open_place(
    board: &mut OpenPrBoard,
    place: prmarmot_core::reader::place::Place,
) -> gpui::Entity<crate::reader::ReaderView> {
    let root = board_root();
    board
        .cx
        .update_window(board.window, |_, window, cx| {
            root.update(cx, |app, cx| {
                app.open_place(place, window, cx);
                app.shots_reader().unwrap()
            })
        })
        .unwrap()
}

impl HoldProbe<'_> {
    fn step(&self, cx: &mut HeadlessAppContext, op: TreeOp) {
        cx.update_window(self.any, |_, window, cx| {
            self.view
                .update(cx, |reader, cx| reader.shots_tree(op, window, cx));
        })
        .unwrap();
        self.draw(cx);
    }
}

/// A logical first line can stay the same while it slides under the pinned
/// header. Measure where the next header actually lands after the short file.
#[test]
fn viewed_keeps_the_reading_position() {
    let fixture = atlas("atlas-128");
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    let mut board = open_pr_board_at(&fixture, false, 1100.);
    let any = board.window;
    let short = "src/lib.rs";
    let group = "src/board/group.rs";
    let view = resume(&mut board, saved_place(&pull, short));
    let cx = &mut board.cx;
    let probe = HoldProbe { any, view: &view };
    let next_header = |cx: &mut HeadlessAppContext| {
        let (top, headers) = cx.update(|cx| view.read(cx).shots_headers());
        headers
            .iter()
            .find(|h| h.0 == "src/turns.rs")
            .expect("next header")
            .1
            - top
    };
    probe.step(cx, TreeOp::Jump(short));
    let before = next_header(cx);
    shoot(cx, any, "reader-fold-start");
    for (path, name) in [
        ("web/src/board.ts", "reader-fold-below"),
        (group, "reader-fold-above"),
    ] {
        probe.step(cx, TreeOp::View(path));
        assert!(cx.update(|cx| view.read(cx).shots_collapsed(path, cx)));
        shoot(cx, any, name);
        assert_eq!(next_header(cx), before, "folding {path}");
        probe.step(cx, TreeOp::View(path));
        assert_eq!(next_header(cx), before, "unfolding {path}");
    }
    board.finish();
}

/// The tree can still hold a chosen file while the pane shows another.
/// Folding the visible code must keep its header, without changing the hold.
#[test]
fn viewed_keeps_the_folded_header() {
    let fixture = atlas("atlas-128");
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    let mut board = open_pr_board_at(&fixture, false, 1100.);
    let any = board.window;
    let held = "web/src/board.ts";
    let group = "src/board/group.rs";
    let view = resume(&mut board, saved_place(&pull, held));
    let cx = &mut board.cx;
    let probe = HoldProbe { any, view: &view };
    probe.step(cx, TreeOp::Jump(held));
    probe.step(cx, TreeOp::CodeTo(group, 10));
    let before = cx.update(|cx| view.read(cx).shots_top_line(cx)).unwrap();
    assert!(before.0 == group && before.1 > 1, "{before:?}");
    probe.step(cx, TreeOp::View("src/lib.rs"));
    assert_eq!(
        cx.update(|cx| view.read(cx).shots_top_line(cx)),
        Some(before)
    );
    shoot(cx, any, "reader-fold-middle");
    probe.step(cx, TreeOp::View(group));
    assert!(cx.update(|cx| view.read(cx).shots_collapsed(group, cx)));
    shoot(cx, any, "reader-fold-current");
    let (hold, current, top) = probe.state(cx);
    assert_eq!(hold.as_deref(), Some(held));
    assert_eq!(current.as_deref(), Some(held));
    assert_eq!(top.as_deref(), Some(group));
    board.finish();
}

/// Last mark, away from the file being read: the unresolved discussion
/// stays on screen, and losing a mark immediately brings the track back.
#[test]
fn review_progress_at_the_last_file() {
    use crate::app::{SHOTS_BOUNDS, SHOTS_DRAWN};
    let fixture = find_fixture(50, 1);
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    let diff = std::fs::read_to_string(fixture.join("compare.diff")).unwrap();
    let last = "web/src/board.ts";
    let viewed: Vec<_> = diff
        .lines()
        .filter_map(|line| {
            line.strip_prefix("diff --git ")?
                .split_once(" b/")
                .map(|(_, path)| path)
        })
        .filter(|path| *path != last)
        .collect();
    assert_eq!(viewed.len(), 55);
    std::fs::write(
        fixture.join("viewed.json"),
        serde_json::to_vec(&viewed).unwrap(),
    )
    .unwrap();
    for (width, name) in [(1100., "rail"), (1099., "launcher")] {
        let mut board = open_pr_board_at(&fixture, false, width);
        let any = board.window;
        let view = resume(&mut board, saved_place(&pull, "src/turns.rs"));
        let cx = &mut board.cx;
        settle(cx, Duration::from_secs(30), |cx| {
            view.read(cx).shots_viewed().len() == 55
        });
        let probe = HoldProbe { any, view: &view };
        probe.step(cx, TreeOp::Jump("src/turns.rs"));
        assert!(!cx.update(|cx| view.read(cx).shots_collapsed(last, cx)));
        let before = cx.update(|cx| view.read(cx).shots_follow(cx));
        assert!(before.1.starts_with("turns.rs:"), "{before:?}");
        let capture = |cx: &mut HeadlessAppContext, suffix, done| {
            SHOTS_DRAWN.with(|set| set.borrow_mut().clear());
            SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
            probe.draw(cx);
            cx.update(|cx| {
                let reader = view.read(cx);
                assert_eq!(reader.shots_viewed().len(), if done { 56 } else { 55 });
                assert!(!reader.shots_finished());
            });
            SHOTS_DRAWN.with(|set| {
                let set = set.borrow();
                assert_eq!(set.contains("progress-top-check"), done);
                assert_eq!(set.contains("progress-top-track"), !done);
                assert!(!set.contains("progress-footer-check"));
                assert!(!set.contains("progress-footer-track"));
            });
            SHOTS_BOUNDS.with(|map| {
                let map = map.borrow();
                assert!(!map.contains_key("reader-footer-count"));
                assert_eq!(
                    map.contains_key("reader-filter-count"),
                    suffix == "filtered",
                    "Unviewed only keeps the count even at zero matches"
                );
                let top = map["reader-top-count"];
                let right = if width == 1100. { 280. } else { width };
                assert!(
                    (f32::from(top.right()) - (right - 8.)).abs() <= 1.,
                    "{top:?}"
                );
            });
            shoot(cx, any, &format!("reader-progress-{name}-{suffix}"));
        };
        capture(cx, "55", false);
        probe.step(cx, TreeOp::View(last));
        assert_eq!(cx.update(|cx| view.read(cx).shots_follow(cx)), before);
        capture(cx, "56", true);
        probe.step(cx, TreeOp::Changed(last));
        assert_eq!(cx.update(|cx| view.read(cx).shots_follow(cx)), before);
        capture(cx, "changed", false);
        probe.step(cx, TreeOp::View(last));
        if width < 1100. {
            probe.step(cx, TreeOp::Picker);
        }
        probe.step(cx, TreeOp::UnviewedOnly);
        capture(cx, "filtered", true);
        cx.update_window(any, |_, window, cx| {
            view.update(cx, |reader, cx| reader.shots_show_threads(window, cx));
        })
        .unwrap();
        capture(cx, "threads", true);
        board.finish();
    }
    let _ = std::fs::remove_dir_all(fixture);
}

#[test]
fn review_progress_without_a_rail() {
    use crate::app::{SHOTS_BOUNDS, SHOTS_DRAWN};
    let diff = "diff --git a/label.rs b/label.rs\nindex 1111111..2222222 100644\n--- a/label.rs\n+++ b/label.rs\n@@ -1 +1 @@\n-const OPEN: bool = false;\n+const OPEN: bool = true;\n";
    for count in [0, 1] {
        let fixture = fixture_variant(
            &atlas("atlas-128"),
            "one-or-none",
            |pull| {
                pull["changed_files"] = count.into();
                pull["additions"] = count.into();
                pull["deletions"] = count.into();
            },
            Some(if count == 0 { "" } else { diff }),
        );
        for file in ["threads.json", "viewed.json"] {
            std::fs::write(fixture.join(file), "[]").unwrap();
        }
        let pull =
            serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
        let mut board = open_pr_board(&fixture, false);
        let any = board.window;
        let place = saved_place(&pull, "label.rs");
        SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        if count == 0 {
            let view = open_place(&mut board, place);
            settle(&mut board.cx, Duration::from_secs(30), |cx| {
                view.read(cx).shots_settled()
            });
            assert!(board
                .cx
                .update(|cx| view.read(cx).shots_empty_sentence().is_some()));
            shoot(&mut board.cx, any, "reader-progress-empty");
            SHOTS_BOUNDS.with(|map| {
                assert!(!map.borrow().contains_key("reader-top-count"));
                assert!(!map.borrow().contains_key("reader-footer-count"));
            });
        } else {
            let view = resume(&mut board, place);
            let probe = HoldProbe { any, view: &view };
            SHOTS_DRAWN.with(|set| set.borrow_mut().clear());
            probe.draw(&mut board.cx);
            SHOTS_DRAWN.with(|set| assert!(set.borrow().contains("progress-top-track")));
            SHOTS_BOUNDS.with(|map| {
                let map = map.borrow();
                assert!(map.contains_key("reader-top-count"));
                assert!(!map.contains_key("reader-footer-shown"));
                assert!(!map.contains_key("reader-footer-count"));
            });
            shoot(&mut board.cx, any, "reader-progress-single");
            SHOTS_DRAWN.with(|set| set.borrow_mut().clear());
            board
                .cx
                .update_window(any, |_, window, cx| {
                    view.update(cx, |reader, cx| {
                        reader.shots_tree(TreeOp::View("label.rs"), window, cx)
                    });
                })
                .unwrap();
            probe.draw(&mut board.cx);
            SHOTS_DRAWN.with(|set| assert!(set.borrow().contains("progress-top-check")));
            shoot(&mut board.cx, any, "reader-progress-single-viewed");
        }
        board.finish();
        let _ = std::fs::remove_dir_all(fixture);
    }
}

/// The same thousand marks on a complete manifest and on one where the
/// next page failed. A faint custom accent should still show against its track.
#[test]
fn review_progress_on_a_paged_comparison() {
    use crate::app::{SHOTS_BOUNDS, SHOTS_DRAWN};
    let paths: Vec<_> = (0..1000).map(|n| format!("labels/file{n:04}.rs")).collect();
    let diff: String = paths
        .iter()
        .map(|path| format!("diff --git a/{path} b/{path}\n"))
        .collect();
    for (total, name) in [(1000, "long"), (3000, "partial")] {
        let fixture = fixture_variant(
            &atlas("atlas-128"),
            name,
            |pull| {
                pull["changed_files"] = total.into();
            },
            Some(&diff),
        );
        std::fs::write(fixture.join("threads.json"), "[]").unwrap();
        std::fs::write(
            fixture.join("viewed.json"),
            serde_json::to_vec(&paths).unwrap(),
        )
        .unwrap();
        for (i, page) in paths.chunks(100).enumerate() {
            let files: Vec<_> = page
                .iter()
                .map(|path| {
                    serde_json::json!({
                        "filename": path, "sha": "a".repeat(40), "additions": 1, "deletions": 1,
                        "patch": "@@ -1 +1 @@\n-// Old label\n+// New label"
                    })
                })
                .collect();
            std::fs::write(
                fixture.join(format!("files-{}.json", i + 1)),
                serde_json::to_vec(&files).unwrap(),
            )
            .unwrap();
        }
        let pull =
            serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
        let mut board = open_pr_board(&fixture, false);
        let any = board.window;
        if total > 1000 {
            std::env::set_var("PRMARMOT_DEMO_READER_FAIL_PAGE", "11");
        }
        let view = resume(&mut board, saved_place(&pull, &paths[0]));
        std::env::remove_var("PRMARMOT_DEMO_READER_FAIL_PAGE");
        let cx = &mut board.cx;
        settle(cx, Duration::from_secs(30), |cx| {
            view.read(cx).shots_viewed().len() == 1000
        });
        assert_eq!(cx.update(|cx| view.read(cx).shots_viewed().len()), 1000);
        SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        SHOTS_DRAWN.with(|set| set.borrow_mut().clear());
        cx.update(|cx| {
            gpui_component::Theme::update(cx, |theme| {
                theme.colors.primary = theme.colors.border;
                theme.colors.success = theme.colors.background;
            })
        });
        let probe = HoldProbe { any, view: &view };
        probe.draw(cx);
        SHOTS_DRAWN.with(|set| {
            assert_eq!(set.borrow().contains("progress-top-check"), total == 1000);
            assert!(!set.borrow().contains("progress-top-track"));
        });
        SHOTS_BOUNDS.with(|map| {
            let map = map.borrow();
            assert!(
                map.contains_key("reader-top-count"),
                "even a long partial value stays"
            );
            assert!(!map.contains_key("reader-footer-count"));
            assert_eq!(map.contains_key("reader-filter-count"), total > 1000);
            if total > 1000 {
                assert!(map.contains_key("reader-footer-shown"));
            }
        });
        shoot(cx, any, &format!("reader-progress-{name}"));
        if total == 1000 {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_tree(TreeOp::Changed("labels/file0999.rs"), window, cx)
                });
            })
            .unwrap();
            probe.draw(cx);
            shoot(cx, any, "reader-progress-long-changed");
        }
        board.finish();
        let _ = std::fs::remove_dir_all(fixture);
    }
}

fn deletion_place(start: u32, limit: u32) {
    use prmarmot_core::reader::place::Side;
    use prmarmot_local::reading_state::ReadingState;

    let fixture = long_deletion("deletion-place");
    let mut board = open_pr_board(&fixture, false);
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    let path = "web/src/board.ts";
    let mut place = saved_place(&pull, path);
    let id = place.pr_id.clone();
    place.anchor = crate::reader::places::line_anchor(path, Side::Old, start, None);
    let old_top = |cx: &mut HeadlessAppContext, view: &gpui::Entity<crate::reader::ReaderView>| {
        let (_, _, old) = cx.update(|cx| view.read(cx).shots_follow(cx));
        old.strip_prefix("board.ts:")
            .unwrap()
            .parse::<u32>()
            .unwrap()
    };
    // A known-good place, including one the viewport cannot bring to its top.
    let view = resume(&mut board, place);
    let top = old_top(&mut board.cx, &view);
    if start == 60 {
        assert!((57..=60).contains(&top), "middle: {top}");
    } else {
        assert!((61..90).contains(&top), "clamped end: {top}");
    }

    // A deliberate move replaces the supplied place, even on the same file.
    let any = board.window;
    board
        .cx
        .update_window(any, |_, window, cx| {
            view.update(cx, |r, cx| {
                r.shots_find(&format!("LIMIT_{limit}"), window, cx)
            });
        })
        .unwrap();
    HoldProbe { any, view: &view }.draw(&mut board.cx);
    let visible = old_top(&mut board.cx, &view);
    assert_ne!(visible, top, "Find moved to the other part of the deletion");
    let root = board_root();
    board
        .cx
        .update_window(any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_close_reader(window, cx));
        })
        .unwrap();
    let saved = board.cx.update(|cx| {
        board.state.update(cx, |state, _| {
            let store = state.reading.as_mut().unwrap();
            let now = chrono::Utc::now();
            let restored = ReadingState::from_bytes(
                store.namespace().clone(),
                &store.to_bytes().unwrap(),
                now,
            )
            .unwrap();
            restored.places.get(&id, now).unwrap().clone()
        })
    });
    assert_eq!(saved.anchor.path, path);
    assert_eq!(
        (saved.anchor.side, saved.anchor.line),
        (Some(Side::Old), Some(visible))
    );
    let reopened = resume(&mut board, saved);
    // scroll_to_line leaves up to three rows for the pinned header.
    assert!((visible - 3..=visible).contains(&old_top(&mut board.cx, &reopened)));
    board.finish();
    let _ = std::fs::remove_dir_all(fixture);
}

#[test]
fn resume_deletion_in_the_middle() {
    deletion_place(100, 40);
}

#[test]
fn resume_deletion_at_the_clamped_end() {
    deletion_place(60, 80);
}

#[test]
fn your_turn_only_steps_from_a_filtered_out_thread() {
    let fixture = fixture_variant(&atlas("atlas-128"), "your-turn", |_| {}, None);
    let mut threads = Vec::new();
    for (line, id, latest, body) in [
        (5, "first", Some("alex"), "Can we check the empty queue?"),
        (8, "current", Some("demo-user"), "I added the missing case."),
        (12, "unknown", None, "Please check the order."),
        (14, "resolved", Some("alex"), "Looks good now."),
        (20, "last", Some("sam"), "Should we count pending checks?"),
    ] {
        threads.push(serde_json::json!({
            "id": id, "path": "src/turns.rs", "diffSide": "RIGHT", "line": line,
            "isResolved": id == "resolved", "isOutdated": matches!(id, "unknown" | "last"),
            "comments": [
                {"id": format!("root-{id}"), "author": "demo-user", "body": body, "createdAt": "2026-12-09T10:00:00Z"},
                {"id": format!("reply-{id}"), "author": latest, "body": "Updated.", "createdAt": "2026-12-09T11:00:00Z"}
            ]
        }));
    }
    std::fs::write(
        fixture.join("threads.json"),
        serde_json::to_vec(&threads).unwrap(),
    )
    .unwrap();
    for (name, width) in [("wide", W), ("narrow", 680.)] {
        let mut view = scene("light", Act::YourTurn, format!("reader-your-turn-{name}"));
        view.width = width;
        view.height = 640.;
        reader(view, &fixture);
    }
    let _ = std::fs::remove_dir_all(fixture);
}

pub(super) fn your_turn(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    view: &gpui::Entity<crate::reader::ReaderView>,
    scene: &Reader,
) {
    // Capture the checkmark, not the first frame of its fade-in.
    cx.update(|cx| cx.set_reduce_motion(true));
    let probe = HoldProbe { any, view };
    settle(cx, Duration::from_secs(30), |cx| {
        view.read(cx).shots_review_loaded()
    });
    let press = |cx: &mut HeadlessAppContext, key, expected| {
        cx.update_window(any, |_, window, cx| {
            view.update(cx, |reader, cx| reader.shots_press(key, window, cx));
        })
        .unwrap();
        probe.draw(cx);
        assert_eq!(
            cx.update(|cx| view.read(cx).shots_notice_and_thread().1)
                .as_deref(),
            Some(expected)
        );
    };
    let toggle = |cx: &mut HeadlessAppContext| {
        let before = cx.update(|cx| view.read(cx).shots_follow(cx));
        let row = crate::app::SHOTS_BOUNDS.with(|map| map.borrow()["reader-your-turn-only"]);
        tree_follow::click(cx, any, gpui::point(row.left() + px(20.), row.center().y));
        probe.draw(cx);
        assert_eq!(cx.update(|cx| view.read(cx).shots_follow(cx)), before);
    };
    press(cx, "shift-n", "first");
    press(cx, "shift-n", "current");
    cx.update_window(any, |_, window, cx| {
        view.update(cx, |reader, cx| {
            assert!(!reader.your_turn_only);
            reader.set_include_resolved(true, cx);
            reader.shots_show_threads(window, cx);
        })
    })
    .unwrap();
    probe.draw(cx);
    shoot(cx, any, &format!("{}-all", scene.name));
    toggle(cx);
    cx.update(|cx| {
        view.update(cx, |reader, cx| {
            assert!(reader.your_turn_only);
            reader.set_include_resolved(false, cx);
            assert!(reader.include_resolved());
            assert_eq!(
                reader.shots_notice_and_thread().1.as_deref(),
                Some("current")
            );
            assert_eq!(reader.shots_thread_steps(cx), (true, true));
        })
    });
    if scene.width == W {
        shoot(cx, any, &format!("{}-filtered", scene.name));
        press(cx, "shift-n", "last");
        assert_eq!(
            cx.update(|cx| view.read(cx).shots_thread_steps(cx)),
            (true, false)
        );
        press(cx, "shift-p", "first");
        assert_eq!(
            cx.update(|cx| view.read(cx).shots_thread_steps(cx)),
            (false, true)
        );
        toggle(cx);
        assert!(cx.update(|cx| view.read(cx).include_resolved()));
        press(cx, "shift-n", "current");
        toggle(cx);
        let before = cx.update(|cx| view.read(cx).shots_follow(cx));
        for (id, stays_filtered) in [("last", true), ("unknown", false)] {
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| reader.hide_card(id, window, cx));
            })
            .unwrap();
            probe.draw(cx);
            cx.update_window(any, |_, window, cx| {
                view.update(cx, |reader, cx| {
                    reader.shots_show_hidden(&[id.into()], window, cx)
                });
            })
            .unwrap();
            probe.draw(cx);
            cx.update_window(any, |_, window, cx| {
                let reader = view.read(cx);
                assert_eq!(reader.your_turn_only, stays_filtered);
                assert!(reader.include_resolved());
                assert_eq!(reader.shots_notice_and_thread().1.as_deref(), Some(id));
                assert_eq!(reader.shots_focus(window, cx), "thread entry");
                assert_eq!(reader.shots_follow(cx), before);
            })
            .unwrap();
        }
    }
}

#[test]
fn jump_back_after_following_threads() {
    let fixture = long_deletion("jump-back");
    let file = fixture.join("threads.json");
    let mut threads: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for (id, path, question) in [
        (
            "group",
            "src/board/group.rs",
            "Can we test the order of the groups?",
        ),
        ("gone", "src/gone.rs", "Is this still in use?"),
    ] {
        threads.push(serde_json::json!({
            "id": id, "path": path, "diffSide": "RIGHT", "line": 7,
            "comments": [{"id": format!("comment-{id}"), "author": "alex",
                "createdAt": "2026-12-09T10:00:00Z", "body": question}]
        }));
    }
    std::fs::write(file, serde_json::to_vec(&threads).unwrap()).unwrap();
    for (name, width) in [("wide", W), ("narrow", 680.)] {
        let mut view = scene("light", Act::JumpBack, format!("reader-jump-back-{name}"));
        view.width = width;
        view.height = 640.;
        view.split = width == W;
        reader(view, &fixture);
    }
    let _ = std::fs::remove_dir_all(fixture);
}

pub(super) fn jump_back(
    cx: &mut HeadlessAppContext,
    any: AnyWindowHandle,
    view: &gpui::Entity<crate::reader::ReaderView>,
    scene: &Reader,
) {
    use crate::reader::more::MoreItem;
    let probe = HoldProbe { any, view };
    let press = |cx: &mut HeadlessAppContext, key| {
        cx.update_window(any, |_, window, cx| {
            view.update(cx, |reader, cx| reader.shots_press(key, window, cx));
        })
        .unwrap();
        probe.draw(cx);
    };
    let top = |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).shots_top_line(cx));
    let offered =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).shots_can_jump_back(cx));
    let thread =
        |cx: &mut HeadlessAppContext| cx.update(|cx| view.read(cx).shots_notice_and_thread().1);
    let wait_for_review = |cx: &mut HeadlessAppContext| {
        settle(cx, Duration::from_secs(30), |cx| {
            view.read(cx).shots_review_loaded()
        });
        assert!(cx.update(|cx| view.read(cx).shots_review_loaded()));
        probe.draw(cx);
    };
    wait_for_review(cx);
    let path = "lib/atlas/board.ex";
    let scroll = |cx: &mut HeadlessAppContext, path, line| {
        cx.update_window(any, |_, window, cx| {
            view.update(cx, |reader, cx| {
                reader.shots_tree(TreeOp::CodeTo(path, line), window, cx)
            });
        })
        .unwrap();
        probe.draw(cx);
    };
    // scroll_to_line clears the pinned header. The first row in the
    // viewport can precede its target by several lines.
    scroll(cx, path, 14);
    let before = top(cx).unwrap();
    assert_eq!(before.0, path);
    assert!(before.1 > 1 && before.1 <= 14);
    assert!(!offered(cx));
    press(cx, "shift-n");
    assert_eq!(thread(cx).as_deref(), Some("group"));
    let first = top(cx);
    assert_eq!(first.as_ref().unwrap().0, "src/board/group.rs");
    press(cx, "shift-n");
    assert_eq!(thread(cx).as_deref(), Some("PRRT_turns"));
    let second = top(cx);
    assert_ne!(second, first);
    assert!(offered(cx));
    shoot(cx, any, &format!("{}-away", scene.name));
    press(cx, "shift-n");
    assert_eq!(thread(cx).as_deref(), Some("gone"));
    assert_eq!(top(cx), second, "a list-only thread leaves the code alone");
    scroll(cx, "src/turns.rs", 12);
    assert!(offered(cx), "scrolling keeps the return");
    cx.update(|cx| view.update(cx, |r, cx| r.shots_fold_file(path, true, cx)));
    probe.draw(cx);
    if scene.width == W {
        press(cx, "cmd-[");
    } else {
        cx.update_window(any, |_, window, cx| {
            view.update(cx, |reader, cx| {
                reader.shots_more(MoreItem::JumpBack, window, cx)
            });
        })
        .unwrap();
        probe.draw(cx);
    }
    let returned = top(cx).unwrap();
    assert_eq!(returned.0, path);
    assert_eq!(probe.state(cx).0.as_deref(), Some(path));
    assert!(!offered(cx));
    assert_eq!(
        cx.update_window(any, |_, window, cx| view.read(cx).shots_focus(window, cx))
            .unwrap(),
        "code"
    );
    press(cx, "cmd-[");
    assert_eq!(top(cx).unwrap(), returned, "one return only");
    shoot(cx, any, &format!("{}-returned", scene.name));
    scroll(cx, path, before.1);
    assert_eq!(
        top(cx).unwrap(),
        returned,
        "same as revealing the exact origin"
    );
    press(cx, "shift-p");
    assert!(offered(cx));
    press(cx, ",");
    assert!(!offered(cx), "choosing a file ends the trip");
    press(cx, "shift-n");
    assert!(!offered(cx), "a list-only thread cannot start a trip");
    scroll(cx, "src/turns.rs", 23);
    press(cx, "shift-p");
    assert_eq!(thread(cx).as_deref(), Some("PRRT_turns"));
    assert!(!offered(cx), "the thread was already at the top");
    press(cx, "shift-p");
    assert!(offered(cx));
    // Only deleted lines are on screen. The kit's new-side fallback
    // names a context line well above the text we were reading.
    cx.update_window(any, |_, window, cx| {
        view.update(cx, |r, cx| r.shots_find("LIMIT_40", window, cx));
    })
    .unwrap();
    probe.draw(cx);
    press(cx, "escape");
    assert!(!offered(cx), "a Find match ends the trip");
    let old_line = |cx: &mut HeadlessAppContext| {
        let (_, _, old) = cx.update(|cx| view.read(cx).shots_follow(cx));
        old.strip_prefix("board.ts:")
            .unwrap()
            .parse::<usize>()
            .unwrap()
    };
    let removed = old_line(cx);
    assert!((57..=60).contains(&removed));
    press(cx, "shift-n");
    assert!(offered(cx));
    press(cx, "cmd-[");
    assert!(
        (removed - 3..=removed).contains(&old_line(cx)),
        "return to the deletion"
    );
    press(cx, "shift-p");
    assert!(offered(cx));
    cx.update_window(any, |_, window, cx| {
        view.update(cx, |reader, cx| {
            reader.shots_more(MoreItem::Reload, window, cx)
        });
    })
    .unwrap();
    assert!(
        !offered(cx),
        "reload forgets the old comparison immediately"
    );
    wait_for_review(cx);
    assert!(!offered(cx));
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

/// The same card with and without the root's permalink. The reply still
/// has its own link in both cases, but it isn't the thread link.
#[test]
fn thread_menu_with_and_without_a_permalink() {
    use crate::app::{SHOTS_BOUNDS, SHOTS_DRAWN};

    let atlas = atlas("atlas-128");
    let missing = fixture_variant(&atlas, "no-thread-link", |_| {}, None);
    let file = missing.join("threads.json");
    let mut threads: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    threads[0]["comments"][0]["url"] = serde_json::Value::Null;
    std::fs::write(file, serde_json::to_vec(&threads).unwrap()).unwrap();
    let pull = serde_json::from_slice(&std::fs::read(atlas.join("pull.json")).unwrap()).unwrap();

    for (fixture, linked, name) in [
        (&atlas, true, "with-link"),
        (&missing, false, "without-link"),
    ] {
        for theme in THEMES {
            let mut board = themed_board(fixture, theme);
            let any = board.window;
            SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
            let view = resume(&mut board, saved_place(&pull, "src/turns.rs"));
            let probe = HoldProbe { any, view: &view };
            let focus = board
                .cx
                .update_window(any, |_, window, cx| {
                    window
                        .focused(cx)
                        .expect("reader has focus before opening the menu")
                })
                .unwrap();
            let before = board.cx.update(|cx| view.read(cx).shots_follow(cx));
            let button = SHOTS_BOUNDS.with(|map| {
                let bounds = map.borrow();
                assert_eq!(bounds.contains_key("thread-open"), linked);
                bounds["thread-menu"].center()
            });
            SHOTS_DRAWN.with(|drawn| drawn.borrow_mut().clear());
            tree_follow::click(&mut board.cx, any, button);
            probe.draw(&mut board.cx);
            SHOTS_DRAWN.with(|drawn| {
                let drawn = drawn.borrow();
                assert!(drawn.contains("thread-menu-hide"));
                assert_eq!(drawn.contains("thread-menu-copy"), linked);
            });
            shoot(
                &mut board.cx,
                any,
                &format!("reader-thread-menu-{name}-{theme}"),
            );
            if linked {
                // Up selects the last action, Copy. Check its notice and the
                // reading position, never the contents of the clipboard.
                board.dispatch(Box::new(gpui_base::actions::SelectUp));
                probe.draw(&mut board.cx);
                board.dispatch(Box::new(gpui_base::actions::Confirm { secondary: false }));
                probe.draw(&mut board.cx);
                board
                    .cx
                    .update_window(any, |_, window, cx| {
                        assert!(focus.is_focused(window), "Copy restores the reader's focus");
                        let reader = view.read(cx);
                        assert_eq!(
                            reader.shots_notice(),
                            Some(("Thread link copied.".into(), false))
                        );
                        assert_eq!(reader.shots_follow(cx), before);
                    })
                    .unwrap();
                shoot(&mut board.cx, any, &format!("reader-thread-copied-{theme}"));
            }
            board.finish();
        }
    }
    let _ = std::fs::remove_dir_all(missing);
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

#[test]
fn reader_load_remaining_from_the_narrow_shown_count() {
    use crate::app::SHOTS_BOUNDS;
    let fixture = atlas("atlas-128-kept");
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    let mut board = open_pr_board_at(&fixture, false, 900.);
    let any = board.window;
    let view = resume(&mut board, saved_place(&pull, "src/turns.rs"));
    let probe = HoldProbe { any, view: &view };
    let cx = &mut board.cx;
    SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    probe.draw(cx);
    let shown = SHOTS_BOUNDS.with(|map| map.borrow()["reader-footer-shown"]);
    tree_follow::click(cx, any, shown.center());
    SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    probe.draw(cx);
    SHOTS_BOUNDS.with(|map| {
        let map = map.borrow();
        assert!(map.contains_key("reader-picker-load-remaining"));
        assert!(map.contains_key("reader-top-count"));
        assert!(!map.contains_key("reader-filter-count"));
    });
    shoot(cx, any, "reader-load-remaining-picker");
    board.finish();
}

#[test]
fn find_reveals_a_folded_match_without_unmarking_or_fetching() {
    let fixture = atlas("atlas-128");
    let mut board = open_pr_board(&fixture, false);
    let pull = serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
    // Count both REST and GraphQL reads in the same log.
    let previous = std::env::var_os("PRMARMOT_DEMO_ANSWERED");
    std::env::set_var("PRMARMOT_DEMO_ANSWERED", &board.log);
    let view = resume(&mut board, saved_place(&pull, "src/turns.rs"));
    let path = "docs/turns.md";
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        view.read(cx).shots_viewed() == [path]
    });
    assert_eq!(board.cx.update(|cx| view.read(cx).shots_folded(cx)), [path]);
    let before = std::fs::read_to_string(&board.log).unwrap();
    assert!(before.contains("/compare/") && before.contains("graphql"));
    let any = board.window;
    board
        .cx
        .update_window(any, |_, window, cx| {
            view.update(cx, |r, cx| {
                r.shots_find("groups rows by that turn", window, cx)
            });
        })
        .unwrap();
    HoldProbe { any, view: &view }.draw(&mut board.cx);
    let after = std::fs::read_to_string(&board.log).unwrap();
    match previous {
        Some(value) => std::env::set_var("PRMARMOT_DEMO_ANSWERED", value),
        None => std::env::remove_var("PRMARMOT_DEMO_ANSWERED"),
    }
    board.cx.update(|cx| {
        let reader = view.read(cx);
        assert_eq!(reader.shots_follow(cx).0.as_deref(), Some(path));
        assert!(reader.shots_folded(cx).is_empty());
        assert_eq!(reader.shots_viewed(), [path]);
    });
    assert_eq!(before, after);
    board.finish();
}

/// Add Rust and TypeScript to Atlas, with both ASCII and non-ASCII lines.
/// Successive prefixes of `turnsx` narrow the results all the way to a miss.
/// Even the large case fits automatic admission, without a budget override.
fn find_fixture(files: usize, lines: usize) -> PathBuf {
    let base = atlas("atlas-128");
    let mut diff = std::fs::read_to_string(base.join("compare.diff")).unwrap();
    for file in 0..files {
        let (ext, ty) = if file % 2 == 0 {
            ("rs", ": &str")
        } else {
            ("ts", "")
        };
        let path = format!("labels/regions_{file}.{ext}");
        diff.push_str(&format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\nindex 0000000..ab{file:05x}\n\
             --- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{lines} @@\n"
        ));
        for n in 0..lines {
            let label = match n % 100 {
                0 => "İzmir Turns",
                1 => "東京 turn",
                2 => "München turbine",
                3 => "tuple",
                4..=51 => "Málaga",
                _ => "London",
            };
            diff.push_str(&format!("+const LABEL_{n}{ty} = \"{label}\";\n"));
        }
    }
    fixture_variant(
        &base,
        "find-typing",
        |pull| {
            pull["changed_files"] = (pull["changed_files"].as_u64().unwrap() + files as u64).into();
            pull["additions"] =
                (pull["additions"].as_u64().unwrap() + (files * lines) as u64).into();
        },
        Some(&diff),
    )
}

/// GPUI's test mode flushes InputEvent::Change and draws dirty windows
/// before update_window returns. An explicit draw would time a second frame.
fn find_key(
    board: &mut OpenPrBoard,
    key: &str,
    query: &str,
    status: Option<&str>,
) -> (Duration, Duration) {
    use crate::reader::SHOTS_FIND;
    let stroke = gpui::Keystroke {
        modifiers: Default::default(),
        key: key.into(),
        key_char: (key.len() == 1).then(|| key.into()),
    };
    SHOTS_FIND.set(None);
    let start = std::time::Instant::now();
    let dispatch = board
        .cx
        .update_window(board.window, |_, window, cx| {
            window.dispatch_keystroke(stroke, cx);
            start.elapsed()
        })
        .expect("dispatch Find key");
    let drawn = start.elapsed();
    let (text, shown) = SHOTS_FIND.take().expect("Find was not painted with focus");
    assert_eq!(text, query, "after {key}");
    assert_eq!(shown.as_deref(), status, "Find {query:?} after {key}");
    board.cx.run_until_parked();
    (dispatch, drawn)
}

/// `cargo test -p prmarmot --features shots shots::reader_scenes::find_typing -- --exact --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "headless Find input-to-draw measurement; run alone by name"]
fn find_typing() {
    use prmarmot_core::reader::{admission::MAX_FIND_HITS, find};

    const QUERY: &str = "turnsx";
    println!(
        "Find wall ms: key dispatch / through GPUI update and draw, including the paint probe. \
         No frame wait, GPU present or readback. One warm-up round excluded."
    );
    for (case, files, lines) in [("ordinary", 2, 100), ("large", 10, 1_900)] {
        let fixture = find_fixture(files, lines);
        let mut board = themed_board(&fixture, "light");
        let pull =
            serde_json::from_slice(&std::fs::read(fixture.join("pull.json")).unwrap()).unwrap();
        let view = resume(&mut board, saved_place(&pull, "src/turns.rs"));
        let used = board.cx.update(|cx| view.read(cx).shots_used());
        // Independent oracle for these fixtures: only hunk source lines, no
        // file headers. The ASCII needle never splits a folded character.
        let diff = std::fs::read_to_string(fixture.join("compare.diff")).unwrap();
        let source: Vec<_> = diff
            .lines()
            .filter(|s| {
                s.starts_with(['+', '-', ' ']) && !s.starts_with("+++ ") && !s.starts_with("--- ")
            })
            .map(str::to_lowercase)
            .collect();
        assert_eq!(used.lines, source.len(), "all patch lines admitted");
        println!(
            "{case}: {} lines, {} patch bytes, {W}x{H}",
            used.lines, used.bytes
        );
        let mut statuses = vec![None];
        for end in 1..=QUERY.len() {
            let prefix = &QUERY[..end];
            let count: usize = source.iter().map(|line| line.matches(prefix).count()).sum();
            println!("  {prefix}: {count} hits before cap");
            statuses.push(find::status_text(
                count.min(MAX_FIND_HITS),
                count > MAX_FIND_HITS,
                None,
                (count > 0).then_some(0),
            ));
        }
        assert!(
            statuses.windows(2).all(|pair| pair[0] != pair[1]),
            "each key must change the displayed status"
        );
        board.dispatch(Box::new(crate::app::FocusSearch));
        HoldProbe {
            any: board.window,
            view: &view,
        }
        .draw(&mut board.cx);
        assert_eq!(
            crate::reader::SHOTS_FIND.take(),
            Some((String::new(), None)),
            "Find opened empty and focused"
        );
        let mut typed = Vec::new();
        let mut erased = Vec::new();
        for round in 0..=20 {
            for (end, status) in statuses.iter().enumerate().skip(1) {
                let sample = find_key(
                    &mut board,
                    &QUERY[end - 1..end],
                    &QUERY[..end],
                    status.as_deref(),
                );
                if round > 0 {
                    typed.push(sample);
                }
            }
            for (end, status) in statuses.iter().enumerate().rev().skip(1) {
                let sample = find_key(&mut board, "backspace", &QUERY[..end], status.as_deref());
                if round > 0 {
                    erased.push(sample);
                }
            }
        }
        for (action, samples) in [("type", typed), ("backspace", erased)] {
            let (dispatch, drawn): (Vec<_>, Vec<_>) = samples.into_iter().unzip();
            for (metric, mut times) in [("dispatch", dispatch), ("dispatch_to_draw", drawn)] {
                times.sort_unstable();
                let n = times.len();
                let ms = |p: usize| times[(n * p).div_ceil(100) - 1].as_secs_f64() * 1000.;
                println!(
                    "{case} {action} {metric}_ms n={n} p50={:.3} p95={:.3} p99={:.3} max={:.3}",
                    ms(50),
                    ms(95),
                    ms(99),
                    ms(100)
                );
            }
        }
        board.finish();
        std::fs::remove_dir_all(fixture).unwrap();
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
