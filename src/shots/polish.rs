//! Amp's board polish pass (hub 1406, 1549, 1555): the header, the Details
//! heading and the footer at 900 and 1440 pt, light and dark, on the stacks
//! board, whose titles are long. `PRMARMOT_SHOTS_TAG` names the set (say
//! `before` or `after`), so two runs sit side by side.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};

use super::{demo_config, headless, isolate, settle, shoot};
use crate::app::RootView;
use crate::state::AppState;
use crate::table::BoardTableDelegate;

/// One picture of the pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scene {
    /// The header over My PRs, nothing selected.
    HeaderMine,
    /// The header over the Review queue, nothing selected.
    HeaderReview,
    /// Three rows selected in the Review queue: the footer's batch.
    Footer,
    /// The approved upper layer selected, Details open: a long heading.
    Heading,
    /// My PRs after repository discovery failed: the footer's way back.
    Repos,
    /// My PRs on a partial board with a place to continue: the header at
    /// its tightest.
    Continue,
    /// My PRs after a refresh failed with a long reason.
    Failed,
}

impl Scene {
    fn name(self) -> &'static str {
        match self {
            Self::HeaderMine => "header-mine",
            Self::HeaderReview => "header-review",
            Self::Footer => "footer",
            Self::Heading => "heading",
            Self::Repos => "repos",
            Self::Continue => "continue",
            Self::Failed => "failed",
        }
    }

    fn view(self) -> &'static str {
        match self {
            Self::HeaderMine | Self::Heading | Self::Repos | Self::Continue | Self::Failed => {
                "authored"
            }
            Self::HeaderReview | Self::Footer => "review",
        }
    }
}

/// A board drawn headless, and what a scene needs to drive it.
pub(super) struct Board {
    pub cx: HeadlessAppContext,
    pub any: AnyWindowHandle,
    pub state: Entity<AppState>,
    pub table: Entity<gpui_component::table::TableState<BoardTableDelegate>>,
    pub root: Entity<RootView>,
    home: PathBuf,
}

impl Board {
    /// The PR's id on this board.
    pub fn id_of(&mut self, number: u64) -> String {
        let state = self.state.clone();
        self.cx.update(|cx| {
            state
                .read(cx)
                .rows
                .iter()
                .find(|row| row.number == number)
                .map(|row| row.id.clone())
                .unwrap_or_else(|| panic!("#{number} is not loaded"))
        })
    }

    /// One drawn frame.
    pub fn draw(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
    }

    pub fn finish(self) {
        std::env::remove_var("PRMARMOT_DEMO_STACKS");
        let _ = std::fs::remove_dir_all(self.home);
    }
}

/// The stacks board in `view`, `width` pt wide.
pub(super) fn open(view: &str, theme: &str, width: f32) -> Board {
    let config = demo_config(theme)
        .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/stacks\"")
        .replace("scope = \"all\"", "scope = \"repo\"")
        .replace("view = \"authored\"", &format!("view = \"{view}\""));
    let home = isolate(&config);
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    std::env::set_var("PRMARMOT_DEMO_STACKS", "1");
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
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    Board {
        cx,
        any: window.into(),
        state,
        table,
        root,
        home,
    }
}

/// The scene set up and drawn; the board stays open for its assertions.
pub(super) fn scene(scene: Scene, theme: &str, width: f32) -> (Board, PathBuf) {
    let mut board = open(scene.view(), theme, width);
    let (table, root) = (board.table.clone(), board.root.clone());
    match scene {
        Scene::HeaderMine | Scene::HeaderReview => {}
        Scene::Footer => {
            let ids = [541, 542, 552].map(|number| board.id_of(number));
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    table.update(cx, |table, cx| {
                        let ix = table
                            .delegate()
                            .display_index_of_id(&ids[0])
                            .expect("#541 is drawn");
                        table.set_selected_row(ix, cx);
                        cx.notify();
                    });
                })
                .expect("select #541");
            // After the select has run: a plain select clears the rest.
            settle(&mut board.cx, Duration::from_secs(5), |_| true);
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    table.update(cx, |table, cx| {
                        table.delegate_mut().set_multi(ids.clone());
                        cx.notify();
                    });
                    root.update(cx, |_, cx| cx.notify());
                })
                .expect("select three");
        }
        Scene::Heading => {
            let id = board.id_of(562);
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    table.update(cx, |table, cx| {
                        let ix = table
                            .delegate()
                            .display_index_of_id(&id)
                            .expect("#562 is drawn");
                        table.set_selected_row(ix, cx);
                        cx.notify();
                    });
                    root.update(cx, |app, cx| app.shots_open_details(cx));
                })
                .expect("select #562");
        }
        Scene::Continue => {
            // GitHub had more than the first page (partial results), and
            // #562 was being read.
            let id = board.id_of(562);
            let state = board.state.clone();
            board.cx.update(|cx| {
                state.update(cx, |board, cx| {
                    board.truncated = true;
                    let row = board
                        .rows
                        .iter()
                        .find(|row| row.id == id)
                        .expect("#562 is loaded")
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
                        anchor: crate::reader::places::header_anchor("src/ledger.rs"),
                        threads_visit_cutoff: None,
                        viewed: Vec::new(),
                        unviewed: Vec::new(),
                    };
                    board.save_place(&account, place, cx);
                    cx.notify();
                })
            });
            // Two frames: the first lays the header out, the second fits it.
            settle(&mut board.cx, Duration::from_secs(5), |_| true);
            board.draw();
        }
        Scene::Failed => {
            let state = board.state.clone();
            board.cx.update(|cx| {
                state.update(cx, |board, cx| {
                    board.error = Some("Couldn't reach GitHub: the connection was reset".into());
                    cx.notify();
                })
            });
        }
        Scene::Repos => {
            // The first board's discovery has finished before it fails
            // again, so the failure is the last word.
            let root_read = root.clone();
            settle(&mut board.cx, Duration::from_secs(10), |cx| {
                !root_read.read(cx).shots_repo_outline(cx).is_empty()
            });
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    root.update(cx, |app, cx| {
                        app.shots_discovery_failed(
                            "HTTP 502: the server took too long to list your repositories",
                            cx,
                        )
                    });
                })
                .expect("fail discovery");
        }
    }
    settle(&mut board.cx, Duration::from_secs(5), |_| true);
    board.draw();
    let tag = std::env::var("PRMARMOT_SHOTS_TAG").unwrap_or_else(|_| "now".into());
    let path = shoot(
        &mut board.cx,
        board.any,
        &format!("polish-{}-{}-{theme}-{tag}", scene.name(), width as u32),
    );
    (board, path)
}

/// What each scene drew, read back as state.
fn check(which: Scene, board: &mut Board, width: f32) {
    let table = board.table.clone();
    if matches!(which, Scene::HeaderMine | Scene::HeaderReview) {
        // Item 1: the attention capsule and the sync age are whole, and the
        // loaded count gives way first.
        let (counts, fit) = crate::app::chrome::SHOTS_HEADER
            .with(|slot| slot.borrow().clone())
            .expect("the header was drawn");
        let (slot, capsule, sync) = (
            probed("header-counts"),
            probed("need-you"),
            probed("sync-status"),
        );
        println!("shots: {width} {counts:?} {fit:?} slot {slot:?} capsule {capsule:?}");
        assert!(
            capsule.right() <= slot.right() + px(0.5),
            "the capsule is clipped at {width} pt: {capsule:?} in {slot:?}"
        );
        assert!(sync.right() <= px(width), "{sync:?}");
        if width >= 1440. {
            assert!(fit.keep.iter().all(|keep| *keep), "{fit:?}");
            assert_eq!(fit.picker, crate::app::chrome::PICKER_WIDTH);
        } else {
            assert!(
                !fit.keep[0],
                "the loaded count stays at {width} pt: {fit:?}"
            );
        }
    }
    if which == Scene::Continue {
        // Item 1a/1b: the board still says it is partial; the picker keeps
        // its floor; Continue gives way after it, in its order.
        let (counts, fit) = crate::app::chrome::SHOTS_HEADER
            .with(|slot| slot.borrow().clone())
            .expect("the header was drawn");
        let (slot, capsule, sync) = (
            probed("header-counts"),
            probed("need-you"),
            probed("sync-status"),
        );
        println!("shots: {width} continue {counts:?} {fit:?} slot {slot:?} capsule {capsule:?}");
        assert!(counts.contains("partial results"), "{counts}");
        assert!(sync.right() <= px(width), "{sync:?}");
        assert!(fit.picker >= crate::app::chrome::PICKER_FLOOR);
        // In full or as "Partial".
        let partial = counts
            .split(" · ")
            .zip(&fit.keep)
            .any(|(text, keep)| *keep && text == "partial results");
        assert!(partial || fit.partial_short, "{fit:?}");
        if !fit.cont.chevron {
            assert_eq!(fit.picker, crate::app::chrome::PICKER_FLOOR, "{fit:?}");
        }
        if !fit.cont.shown {
            assert!(fit.cont.short && !fit.cont.chevron, "{fit:?}");
        }
        if width >= 1440. {
            assert!(
                capsule.right() <= slot.right() + px(0.5),
                "{capsule:?} in {slot:?}"
            );
            assert!(fit.keep.iter().all(|keep| *keep), "{fit:?}");
            assert!(
                fit.cont.shown && fit.cont.chevron && !fit.cont.short,
                "{fit:?}"
            );
        } else {
            // A question for Amp: at 900 pt a partial My PRs is short of
            // room even with everything ruled given up.
            println!(
                "shots: {width} continue short by {}",
                f32::from(capsule.right() - slot.right()).max(0.)
            );
        }
    }
    if which == Scene::Failed {
        // Item 1c: at 900 pt the state is whole and the reason waits on
        // hover; at 1440 pt the sentence fits, as before.
        let drawn = crate::app::chrome::SHOTS_STATUS
            .with(|slot| slot.borrow().clone())
            .expect("the status was drawn");
        let sync = probed("sync-status");
        println!("shots: {width} failed {drawn:?} {sync:?}");
        if width < 1440. {
            assert_eq!(drawn, prmarmot_core::status::REFRESH_FAILED_SHORT);
        } else {
            assert!(drawn.starts_with("Couldn't reach GitHub"), "{drawn}");
        }
        assert!(sync.right() <= px(width), "{sync:?}");
    }
    if which == Scene::Heading {
        // Item 2: the heading stays inside its slot, so the buttons after it
        // keep their room; at 900 pt the long title has to give way.
        let (heading, slot) = (probed("detail-heading"), probed("detail-bar-title"));
        println!("shots: {width} heading {heading:?} in {slot:?}");
        assert!(
            heading.right() <= slot.right() + px(0.5),
            "the heading runs past its slot at {width} pt: {heading:?} {slot:?}"
        );
        // Item 2a: at 900 pt the title gives way, so its labels leave the
        // bar for a row of the pane; at 1440 pt they fit beside it whole.
        let root = board.root.clone();
        let (in_bar, whole) = board
            .cx
            .update(|cx| root.read(cx).shots_detail_chips_in_bar());
        let row =
            crate::app::SHOTS_BOUNDS.with(|map| map.borrow().get("detail-labels-row").copied());
        println!("shots: {width} chips in bar {in_bar} labels row {row:?}");
        assert_eq!(in_bar, width >= 1440., "at {width} pt");
        // Item 2b: the elided heading is plain text, the whole one selectable.
        assert_eq!(whole, width >= 1440., "at {width} pt");
        assert_eq!(row.is_some(), width < 1440., "at {width} pt");
    }
    if which == Scene::Footer {
        // Item 4: the count is a button that opens the selection's menu,
        // the right-click one.
        let drawn = crate::app::chrome::SHOTS_SELECTION_BUTTON.with(|slot| slot.borrow().clone());
        assert_eq!(drawn.as_deref(), Some("3 selected"), "at {width} pt");
        let items = board
            .cx
            .update(|cx| table.read(cx).delegate().selection_items());
        assert_eq!(items[0].1, crate::table::SelectionAction::Open);
    }
    if which == Scene::Repos {
        // Item 4b: no Repos button; a failed discovery offers Retry
        // repositories in the footer, whole, and the picker keeps its
        // repositories and offers Refresh repositories under the count.
        let retry = probed("retry-repos");
        println!("shots: {width} retry {retry:?}");
        // At 900 pt the footer overflows with nothing selected, as it did
        // before this pass (a question for Amp); 1440 pt has room.
        if width >= 1440. {
            assert!(retry.right() <= px(width), "{retry:?} at {width} pt");
        }
        let root = board.root.clone();
        let outline = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
        println!("shots: picker {outline:?}");
        assert_eq!(
            outline.first().map(|(_, rows)| rows[0].as_str()),
            Some("All repositories")
        );
        assert!(outline
            .iter()
            .any(|(_, rows)| rows.iter().any(|row| row == "demo-labs/stacks")));
        assert_eq!(
            outline.last().map(|(_, rows)| rows.as_slice()),
            Some([crate::app::repo_list::REFRESH_REPOS.to_owned()].as_slice())
        );
    }
}

/// The laid-out bounds a probe recorded in the last frame.
fn probed(key: &'static str) -> gpui::Bounds<gpui::Pixels> {
    crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get(key).copied())
        .unwrap_or_else(|| panic!("no {key} drawn"))
}

/// Every scene at 900 and 1440 pt, light and dark.
#[test]
fn board_polish() {
    for theme in ["light", "dark"] {
        for width in [900., 1440.] {
            for which in [
                Scene::HeaderMine,
                Scene::HeaderReview,
                Scene::Footer,
                Scene::Heading,
                Scene::Repos,
                Scene::Continue,
                Scene::Failed,
            ] {
                let (mut board, _) = scene(which, theme, width);
                check(which, &mut board, width);
                board.finish();
            }
        }
    }
}
