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
    /// My PRs, every page loaded, with a place to continue.
    ContinueComplete,
    /// The Review queue, its shorter capsule, with a place to continue.
    ContinueReview,
    /// The partial My PRs on a host without a visible menu bar.
    ContinueNoMenu,
    /// Involving me across all repositories, the longest view name.
    ContinueAll,
    /// The partial My PRs with a place to continue, in Glacier.
    ContinueGlacier,
    /// Eleven selected across all repositories after repository discovery
    /// failed: the footer at its fullest.
    FooterMany,
    /// The Review queue with Stale and Approved on: Search open with two
    /// filters.
    SearchFilters,
    /// The Review queue in Recent first.
    SortRecent,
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
            Self::ContinueComplete => "continue-complete",
            Self::ContinueReview => "continue-review",
            Self::ContinueNoMenu => "continue-no-menu",
            Self::ContinueAll => "continue-all",
            Self::ContinueGlacier => "continue-glacier",
            Self::FooterMany => "footer-many",
            Self::SearchFilters => "search-filters",
            Self::SortRecent => "sort-recent",
        }
    }

    fn view(self) -> &'static str {
        match self {
            Self::HeaderMine
            | Self::Heading
            | Self::Repos
            | Self::Continue
            | Self::Failed
            | Self::ContinueComplete
            | Self::ContinueNoMenu
            | Self::ContinueAll
            | Self::ContinueGlacier
            | Self::FooterMany => "authored",
            Self::HeaderReview
            | Self::Footer
            | Self::ContinueReview
            | Self::SearchFilters
            | Self::SortRecent => "review",
        }
    }

    /// A scene of the header with a place saved to continue.
    fn continues(self) -> bool {
        matches!(
            self,
            Self::Continue
                | Self::ContinueComplete
                | Self::ContinueReview
                | Self::ContinueNoMenu
                | Self::ContinueAll
                | Self::ContinueGlacier
        )
    }

    /// A scene on a partial board.
    fn partial(self) -> bool {
        matches!(
            self,
            Self::Continue | Self::ContinueNoMenu | Self::ContinueGlacier
        )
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

    /// Frames over a second, so a sliding indicator (the view tabs' spring)
    /// has come to rest before the picture.
    pub fn rest(&mut self) {
        // Headless, the bar's own next-frame request never comes, and the
        // view keeps its last frame unless told: notify it each frame.
        let root = self.root.clone();
        for _ in 0..25 {
            std::thread::sleep(Duration::from_millis(40));
            self.cx.update(|cx| root.update(cx, |_, cx| cx.notify()));
            settle(&mut self.cx, Duration::from_secs(1), |_| true);
            self.draw();
        }
    }

    pub fn finish(self) {
        crate::app::chrome::SHOTS_NO_MENU_BAR.with(|cell| cell.set(false));
        std::env::remove_var("PRMARMOT_DEMO_STACKS");
        let _ = std::fs::remove_dir_all(self.home);
    }
}

/// The stacks board in `view`, `width` pt wide, in Glacier or across all
/// repositories.
pub(super) fn open_with(view: &str, theme: &str, width: f32, glacier: bool, all: bool) -> Board {
    let mut config = demo_config(theme)
        .replace("repo = \"demo-labs/atlas\"", "repo = \"demo-labs/stacks\"")
        .replace("view = \"authored\"", &format!("view = \"{view}\""));
    if !all {
        config = config.replace("scope = \"all\"", "scope = \"repo\"");
    }
    if glacier {
        config = config.replace("skin = \"classic\"", "skin = \"glacier\"");
    }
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
    // As the other pictures: an animated indicator (the view tabs') is
    // drawn where it comes to rest; the headless clock does not run.
    cx.update(|cx| cx.set_reduce_motion(true));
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
    let mut board = open_with(
        scene.view(),
        theme,
        width,
        scene == Scene::ContinueGlacier,
        matches!(scene, Scene::ContinueAll | Scene::FooterMany),
    );
    if scene == Scene::ContinueNoMenu {
        crate::app::chrome::SHOTS_NO_MENU_BAR.with(|cell| cell.set(true));
    }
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
        Scene::Continue
        | Scene::ContinueComplete
        | Scene::ContinueReview
        | Scene::ContinueNoMenu
        | Scene::ContinueAll
        | Scene::ContinueGlacier => {
            // GitHub had more than the first page (partial results), or
            // not; and a PR was being read: #562 where it is loaded.
            let partial = scene.partial();
            let state = board.state.clone();
            board.cx.update(|cx| {
                state.update(cx, |board, cx| {
                    board.truncated = partial;
                    let row = board
                        .rows
                        .iter()
                        .find(|row| row.number == 562)
                        .or(board.rows.first())
                        .expect("a row is loaded")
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
                        finished_at: None,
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
        Scene::SearchFilters => {
            board
                .cx
                .update_window(board.any, |_, window, cx| {
                    root.update(cx, |app, cx| {
                        app.shots_quick_filters(
                            &[
                                crate::app::QuickFilter::Stale,
                                crate::app::QuickFilter::Approved,
                            ],
                            window,
                            cx,
                        )
                    });
                })
                .expect("two filters");
        }
        Scene::SortRecent => {
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    root.update(cx, |app, cx| {
                        app.shots_sort(prmarmot_core::layout::Sort::Updated, cx)
                    });
                })
                .expect("recent first");
        }
        Scene::FooterMany => {
            let ids: Vec<String> = board.cx.update(|cx| {
                board
                    .state
                    .read(cx)
                    .rows
                    .iter()
                    .take(11)
                    .map(|row| row.id.clone())
                    .collect()
            });
            assert_eq!(ids.len(), 11, "eleven rows to select");
            let root_read = root.clone();
            settle(&mut board.cx, Duration::from_secs(10), |cx| {
                !root_read.read(cx).shots_repo_outline(cx).is_empty()
            });
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    table.update(cx, |table, cx| {
                        table.set_selected_row(0, cx);
                        cx.notify();
                    });
                })
                .expect("select the first");
            settle(&mut board.cx, Duration::from_secs(5), |_| true);
            board
                .cx
                .update_window(board.any, |_, _, cx| {
                    table.update(cx, |table, cx| {
                        table.delegate_mut().set_multi(ids.clone());
                        cx.notify();
                    });
                    root.update(cx, |app, cx| {
                        app.shots_discovery_failed(
                            "HTTP 502: the server took too long to list your repositories",
                            cx,
                        )
                    });
                })
                .expect("select eleven and fail discovery");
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
    board.rest();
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
    if which.continues() {
        // Item 1a/1b and hub 1580: the board still says when it is partial,
        // and the capsule is never cut; the picker keeps its floor; then the
        // tabs take their labels' widths, then Continue gives way in its
        // order (on macOS), then the sync age and budget move below.
        use crate::app::chrome::{ContinueFit, PICKER_FLOOR};
        let (counts, fit) = crate::app::chrome::SHOTS_HEADER
            .with(|slot| slot.borrow().clone())
            .expect("the header was drawn");
        let (slot, capsule) = (probed("header-counts"), probed("need-you"));
        let status = if fit.status_below {
            probed("status-line")
        } else {
            probed("sync-status")
        };
        println!("shots: {width} {} {counts:?} {fit:?} slot {slot:?} capsule {capsule:?} status {status:?}", which.name());
        assert!(
            capsule.right() <= slot.right() + px(0.5),
            "the capsule is cut at {width} pt: {capsule:?} in {slot:?}"
        );
        assert!(status.right() <= px(width), "{status:?}");
        assert!(fit.picker >= PICKER_FLOOR);
        if which.partial() {
            // In full or as "Partial".
            assert!(counts.contains("partial results"), "{counts}");
            let partial = counts
                .split(" · ")
                .zip(&fit.keep)
                .any(|(text, keep)| *keep && text == "partial results");
            assert!(partial || fit.partial_short, "{fit:?}");
        }
        if fit.tabs_fit {
            assert_eq!(fit.picker, PICKER_FLOOR, "{fit:?}");
        }
        if fit.cont != ContinueFit::FULL {
            assert!(fit.tabs_fit, "{fit:?}");
        }
        if !fit.cont.shown {
            assert!(fit.cont.short && !fit.cont.chevron, "{fit:?}");
        }
        if fit.status_below {
            assert!(!fit.cont.shown || which == Scene::ContinueNoMenu, "{fit:?}");
        }
        if which == Scene::ContinueNoMenu {
            // No other pointer route: Continue and its chevron stay.
            assert!(fit.cont.shown && fit.cont.chevron, "{fit:?}");
        }
        if width >= 1440. {
            assert!(fit.keep.iter().all(|keep| *keep), "{fit:?}");
            assert_eq!(fit.cont, ContinueFit::FULL, "{fit:?}");
            assert!(!fit.tabs_fit && !fit.status_below, "{fit:?}");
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
        let (age, reason) = drawn.split_once(" · ").expect("saved age and failure");
        assert!(age.starts_with("Saved "), "{drawn}");
        if width < 1440. {
            assert_eq!(reason, prmarmot_core::status::REFRESH_FAILED_SHORT);
        } else {
            assert!(reason.starts_with("Couldn't reach GitHub"), "{drawn}");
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
    if matches!(which, Scene::Footer | Scene::Repos | Scene::FooterMany) {
        // Hub 1574: the footer's row fits, Settings and (on a failure) Retry
        // repositories whole inside the right edge, at 900 pt too; the
        // wide footer is left alone where it fits.
        let fit = crate::app::chrome::SHOTS_FOOTER
            .with(|slot| slot.borrow().clone())
            .expect("the footer was drawn");
        let settings = probed("footer-settings");
        println!(
            "shots: {width} {} footer {fit:?} settings {settings:?}",
            which.name()
        );
        assert!(
            settings.right() <= px(width - 15.),
            "{settings:?} at {width} pt"
        );
        if which != Scene::Footer {
            let retry = probed("retry-repos");
            assert!(retry.right() <= settings.left(), "{retry:?} at {width} pt");
        }
        if which == Scene::Repos {
            // Nothing selected: the disabled reader's control is drawn.
            let reader = probed("footer-reader");
            assert!(
                reader.right() <= settings.left(),
                "{reader:?} at {width} pt"
            );
        }
        if width >= 1440. && which != Scene::FooterMany {
            assert!(
                fit.keep.iter().all(|keep| *keep) && fit.legend && !fit.short_reason,
                "{fit:?}"
            );
        }
    }
    {
        // Item 3a: the filter row is wide where it fits and compact
        // otherwise, its last control inside the window either way.
        let fit = crate::app::chrome::SHOTS_TOOLS
            .with(|slot| *slot.borrow())
            .expect("the filter row was drawn");
        let details = probed("tools-details");
        println!(
            "shots: {width} {} tools {fit:?} details {details:?}",
            which.name()
        );
        assert!(
            details.right() <= px(width - 15.5),
            "{details:?} at {width} pt"
        );
        assert_eq!(fit.compact, width < 1440., "{fit:?} at {width} pt");
        if which == Scene::SearchFilters {
            // Item 3b: Search is open with both tokens; Filters counts two;
            // the box keeps a usable typing area inside the row.
            let root = board.root.clone();
            let on = board.cx.update(|cx| root.read(cx).shots_filters_on());
            assert_eq!(on, 2);
            // Nothing matches and GitHub has no other page: the sentence
            // ends at clearing the search.
            let state = board.state.clone();
            let (more, text) = board.cx.update(|cx| {
                (
                    state.read(cx).pagination_can_load_more() && state.read(cx).truncated,
                    root.read(cx).shots_no_match_text(cx),
                )
            });
            assert!(!more);
            assert_eq!(
                text,
                "No loaded PRs match is:stale state:approved — clear the search."
            );
            let search = probed("search-box");
            println!("shots: {width} search box {search:?}");
            assert!(f32::from(search.size.width) >= 240., "{search:?}");
            assert!(search.right() <= details.left(), "{search:?}");
        }
        if which == Scene::SortRecent && width < 1440. {
            // Item 3c: the chosen order is named on Sort where it fits.
            assert!(fit.sort_named, "{fit:?}");
        }
    }
    if which == Scene::FooterMany {
        // Eleven selected: Enter promises the first ten, never all.
        let drawn = crate::app::chrome::SHOTS_SELECTION_BUTTON.with(|slot| slot.borrow().clone());
        assert_eq!(drawn.as_deref(), Some("11 selected"));
        let fit = crate::app::chrome::SHOTS_FOOTER
            .with(|slot| slot.borrow().clone())
            .expect("the footer was drawn");
        let hints = crate::app::chrome::multi_select_hints(11);
        for (key, label) in hints
            .iter()
            .zip(&fit.keep)
            .filter(|(_, k)| **k)
            .map(|(h, _)| h)
        {
            println!("shots: {width} kept {key} {label}");
        }
        assert!(hints
            .iter()
            .zip(&fit.keep)
            .any(|((_, label), keep)| *keep && label == "open first 10 in browser"));
    }
    if which == Scene::Repos {
        // Item 4b: no Repos button; a failed discovery offers Retry
        // repositories in the footer, whole, and the picker keeps its
        // repositories and offers Refresh repositories under the count.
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
        // Item 3e: the pins under Pinned after All repositories, and one
        // pin action for the open repository beside Refresh repositories.
        assert_eq!(
            outline.get(1),
            Some(&(
                Some(crate::app::repo_list::PINNED.to_owned()),
                vec!["demo-labs/atlas".to_owned(), "demo-labs/mobile".to_owned()]
            ))
        );
        assert_eq!(
            outline.last().map(|(_, rows)| rows.as_slice()),
            Some(
                [
                    crate::app::repo_list::REFRESH_REPOS.to_owned(),
                    crate::app::repo_list::PickerWords::REPOSITORY
                        .pin_label(false)
                        .to_owned()
                ]
                .as_slice()
            )
        );
        // Item 4b: a failure keeps every repository the picker had:
        // configured and discovered (demo-labs/atlas, demo-labs/mobile, also
        // pinned) and the current one (demo-labs/stacks).
        for repo in ["demo-labs/atlas", "demo-labs/mobile", "demo-labs/stacks"] {
            assert!(
                outline
                    .iter()
                    .any(|(_, rows)| rows.iter().any(|row| row == repo)),
                "{repo} in {outline:?}"
            );
        }
        let (running, error) = board.cx.update(|cx| root.read(cx).shots_discovery());
        assert!(!running && error.is_some(), "{running} {error:?}");
        // Refresh repositories runs discovery again: it starts at once and,
        // answered, clears the failure and Retry repositories with it, and
        // the picker lists what it listed during the failure.
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.shots_repo_action(crate::app::repo_list::RepoAction::Refresh, window, cx)
                });
            })
            .expect("refresh repositories");
        let (running, error) = board.cx.update(|cx| root.read(cx).shots_discovery());
        assert!(running && error.is_none(), "{running} {error:?}");
        let root_read = root.clone();
        settle(&mut board.cx, Duration::from_secs(10), |cx| {
            !root_read.read(cx).shots_discovery().0
        });
        let (running, error) = board.cx.update(|cx| root.read(cx).shots_discovery());
        assert!(!running && error.is_none(), "{running} {error:?}");
        let after = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
        assert_eq!(after, outline);
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        board.draw();
        board.rest();
        assert!(
            probed("footer-settings").right() > px(0.),
            "the footer redrew"
        );
        assert!(
            crate::app::SHOTS_BOUNDS.with(|bounds| !bounds.borrow().contains_key("retry-repos")),
            "Retry repositories outlived the failure"
        );
    }
}

/// The laid-out bounds a probe recorded in the last frame.
fn probed(key: &'static str) -> gpui::Bounds<gpui::Pixels> {
    crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get(key).copied())
        .unwrap_or_else(|| panic!("no {key} drawn"))
}

#[test]
fn switching_back_while_loading() {
    use prmarmot_core::board::{FetchStep, Mode};
    for theme in ["light", "dark"] {
        for width in [900., 1440.] {
            let mut board = open_with("all", theme, width, false, false);
            let rows = board.cx.update(|cx| board.state.read(cx).rows.clone());
            let more = FetchStep::MorePages {
                loaded: rows.len() as u32,
                total: Some(119),
            };
            for (name, age, step, search, expected) in [
                ("saved", Some(3), more, false, None),
                ("stale", Some(12), more, false, None),
                ("switch", None, more, false, None),
                ("threads", None, FetchStep::Turns, false, None),
                ("cold", None, FetchStep::Search, false, Some("Loading")),
                (
                    "empty",
                    Some(3),
                    FetchStep::Search,
                    false,
                    Some("Checking for PRs… Last synced 3m ago."),
                ),
                (
                    "search",
                    None,
                    FetchStep::Search,
                    true,
                    Some("Checking for matches…"),
                ),
                (
                    "filtered",
                    Some(3),
                    more,
                    true,
                    Some("No matches in the saved rows. Checking for updates…"),
                ),
                (
                    "partial",
                    None,
                    more,
                    true,
                    Some("No matches yet. Still loading…"),
                ),
            ] {
                board.cx.update(|cx| {
                    board.state.update(cx, |s, cx| {
                        assert_eq!(s.mode, Mode::AllOpen);
                        if step == FetchStep::Search {
                            s.rows.clear();
                            s.total = None;
                        } else {
                            s.rows.clone_from(&rows);
                            s.total = Some(119);
                        }
                        s.shots_loading(age, step);
                        if name == "switch" {
                            s.set_mode(Mode::Authored, cx);
                            s.set_mode(Mode::AllOpen, cx);
                            assert!(s.showing_preview());
                            assert_eq!(s.rows.len(), rows.len());
                        }
                        cx.notify();
                    })
                });
                if name == "search" {
                    board
                        .cx
                        .update_window(board.any, |_, window, cx| {
                            board.root.update(cx, |app, cx| {
                                app.shots_search("zz-no-such-title", window, cx)
                            });
                        })
                        .expect("search");
                }
                settle(&mut board.cx, Duration::from_secs(5), |_| true);
                board.draw();
                shoot(
                    &mut board.cx,
                    board.any,
                    &format!("loading-{name}-{width}-{theme}"),
                );
                let body = crate::app::SHOTS_LOADING.with(|slot| slot.borrow().clone());
                match expected {
                    Some(text) => assert!(
                        body.as_ref().is_some_and(|b| b.starts_with(text)),
                        "{name}: {body:?}"
                    ),
                    None => assert_eq!(body, None, "{name}"),
                }
                let status = crate::app::chrome::SHOTS_STATUS
                    .with(|slot| slot.borrow().clone())
                    .unwrap();
                assert!(
                    probed("sync-status").right() <= px(width),
                    "{name}: {status}"
                );
                if let Some(age) = age {
                    assert!(
                        status.starts_with(&format!("Saved {age}m ago · ")),
                        "{name}: {status}"
                    );
                }
                if search || expected.is_some() {
                    assert!(!status.contains("You can open"), "{name}: {status}");
                }
                if name == "switch" || name == "threads" {
                    assert!(
                        status.contains(if step == more {
                            "Loading more…"
                        } else {
                            "Checking open threads…"
                        }),
                        "{name}: {status}"
                    );
                }
            }
            board.finish();
        }
    }
}

/// Every scene at 900 and 1440 pt, light and dark.
#[test]
fn board_polish() {
    for theme in ["light", "dark"] {
        for width in [900., 1440.] {
            // Hub 1580: the tabs' widths by selected view, where they took
            // their labels' widths.
            let mut tabs: Vec<(Scene, [f32; 3])> = Vec::new();
            for which in [
                Scene::HeaderMine,
                Scene::HeaderReview,
                Scene::Footer,
                Scene::Heading,
                Scene::Repos,
                Scene::Continue,
                Scene::Failed,
                Scene::ContinueComplete,
                Scene::ContinueReview,
                Scene::ContinueNoMenu,
                Scene::ContinueAll,
                Scene::ContinueGlacier,
                Scene::FooterMany,
                Scene::SearchFilters,
                Scene::SortRecent,
            ] {
                let (mut board, _) = scene(which, theme, width);
                check(which, &mut board, width);
                let drawn = crate::app::chrome::SHOTS_TABS
                    .with(|slot| *slot.borrow())
                    .expect("the tabs were drawn");
                let fit = crate::app::chrome::SHOTS_HEADER
                    .with(|slot| slot.borrow().clone())
                    .map(|(_, fit)| fit)
                    .expect("the header was drawn");
                if width >= 1440. {
                    // Today's widths where the header fits.
                    assert_eq!(
                        drawn,
                        [crate::app::chrome::TAB_WIDTH; 3],
                        "{}",
                        which.name()
                    );
                }
                if fit.tabs_fit && matches!(which, Scene::ContinueComplete | Scene::ContinueReview)
                {
                    tabs.push((which, drawn));
                }
                board.finish();
            }
            // My PRs and then the Review queue selected, the same repository:
            // each tab keeps its width, so choosing one moves no neighbour.
            println!("shots: {width} {theme} tabs {tabs:?}");
            if width < 1440. {
                assert_eq!(tabs.len(), 2, "{tabs:?}");
                assert_eq!(tabs[0].1, tabs[1].1, "{tabs:?}");
            }
        }
    }
}

/// Search as the person left it, and the filter row as drawn.
fn search_now(board: &mut Board) -> ((bool, String, usize, usize), crate::app::chrome::ToolsFit) {
    board.rest();
    let root = board.root.clone();
    let state = board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.read(cx).shots_search_state(window, cx)
        })
        .expect("search state");
    let fit = crate::app::chrome::SHOTS_TOOLS
        .with(|slot| *slot.borrow())
        .expect("the filter row was drawn");
    (state, fit)
}

/// The search box gives way before the row does: in the Review queue at
/// 1,520 pt (1,440 pt before Save filter… joined the row beside the box,
/// where two chips already take the room left) a third chip, added while
/// typing, scrolls inside a narrower box
/// and the row stays wide; removing it brings the full box back; only a
/// window too narrow for the wide controls and the box's floor turns the
/// row compact. The keyboard, the typed text, the caret and the chips
/// survive every step.
#[test]
fn search_box_caps_before_the_row_turns_compact() {
    use crate::app::chrome::{ToolsFit, SEARCH_FLOOR};
    for theme in ["light", "dark"] {
        let mut board = open_with("review", theme, 1520., false, false);
        let root = board.root.clone();
        let tag = std::env::var("PRMARMOT_SHOTS_TAG").unwrap_or_else(|_| "now".into());
        let type_in = |board: &mut Board, text: &'static str| {
            let root = board.root.clone();
            board
                .cx
                .update_window(board.any, |_, window, cx| {
                    root.update(cx, |app, cx| app.shots_search(text, window, cx));
                })
                .expect("type");
        };
        // Two finished filters and a word still being typed.
        type_in(&mut board, "is:stale state:approved fix");
        let (two, fit) = search_now(&mut board);
        println!("shots: {theme} two chips {two:?} {fit:?}");
        assert_eq!(two, (true, "fix".to_owned(), 3, 2));
        assert_eq!(
            fit,
            ToolsFit {
                compact: false,
                sort_named: false,
                search: Some(crate::app::chrome::search_box_width(2))
            }
        );
        // A third, finished while typing: the row stays wide, the box
        // narrows to the room left, and the chips scroll inside it.
        type_in(&mut board, "label:bug fix");
        let (three, fit) = search_now(&mut board);
        let search = probed("search-box");
        let details = probed("tools-details");
        println!("shots: {theme} three chips {three:?} {fit:?} box {search:?}");
        assert_eq!(three, (true, "fix".to_owned(), 3, 3));
        assert!(!fit.compact, "{fit:?}");
        let width = f32::from(search.size.width);
        assert!(
            width >= SEARCH_FLOOR && width < crate::app::chrome::search_box_width(3),
            "{search:?}"
        );
        assert!(details.right() <= px(1520. - 15.5), "{details:?}");
        shoot(
            &mut board.cx,
            board.any,
            &format!("polish-third-chip-1520-{theme}-{tag}"),
        );
        // Removed again: the full box comes back, the row never switched.
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_remove_chip(2, window, cx));
            })
            .expect("remove the third");
        let (back, fit) = search_now(&mut board);
        assert_eq!(back, two);
        assert_eq!(fit.search, Some(crate::app::chrome::search_box_width(2)));
        assert!(!fit.compact);
        // Three again, then a window too narrow for the wide controls and
        // the box's floor: compact, with the search as it was.
        type_in(&mut board, "label:bug fix");
        // A headless window cannot be resized: the width the app lays out
        // to is set instead, so this step reads state back, not positions.
        board
            .cx
            .update_window(board.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_fit_width(900., cx));
            })
            .expect("narrow");
        let (narrow, fit) = search_now(&mut board);
        println!("shots: {theme} narrowed {narrow:?} {fit:?}");
        assert!(fit.compact, "{fit:?}");
        assert_eq!(narrow, three);
        assert!(
            fit.search
                .is_some_and(|box_width| box_width >= SEARCH_FLOOR),
            "{fit:?}"
        );
        // And back: wide again, the box capped, the search unchanged.
        board
            .cx
            .update_window(board.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_fit_width(1520., cx));
            })
            .expect("widen");
        let (wide, fit) = search_now(&mut board);
        assert!(!fit.compact, "{fit:?}");
        assert_eq!(wide, three);
        board.finish();
    }
}
