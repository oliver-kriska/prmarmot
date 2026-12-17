//! A board row's right-click menu (part B): Show details, Read overview and
//! Read changes act on the right-clicked PR while another row is selected;
//! several selected rows get the selection's menu, which has none of them.
//! Pictures of the menu open over a row that is not the selected one, light
//! and dark, and of the selection's menu.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};

use super::{demo_config, headless, isolate, settle, shoot};
use crate::app::RootView;
use crate::state::AppState;
use crate::table::BoardTableDelegate;

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: Entity<AppState>,
    table: Entity<gpui_component::table::TableState<BoardTableDelegate>>,
    root: Entity<RootView>,
    home: PathBuf,
}

fn open(theme: &str) -> Board {
    let config = demo_config(theme).replace("scope = \"all\"", "scope = \"repo\"");
    let home = isolate(&config);
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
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
        .open_window(size(px(1440.), px(800.)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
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

impl Board {
    fn draw(&mut self) {
        let root = self.root.clone();
        self.cx.update(|cx| root.update(cx, |_, cx| cx.notify()));
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
        self.cx.run_until_parked();
    }

    /// The display index and id of the first `n` PR rows.
    fn pr_rows(&mut self, n: usize) -> Vec<(usize, String)> {
        let table = self.table.clone();
        self.cx.update(|cx| {
            let delegate = table.read(cx).delegate();
            (0..delegate.display_len().min(12))
                .filter_map(|ix| Some((ix, delegate.row(ix)?.id.clone())))
                .take(n)
                .collect()
        })
    }

    fn select(&mut self, ix: usize) {
        let table = self.table.clone();
        self.cx
            .update(|cx| table.update(cx, |table, cx| table.set_selected_row(ix, cx)));
        self.draw();
    }

    fn selected_id(&mut self) -> Option<String> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_selected_id(cx))
    }

    fn row_point(&mut self, ix: usize) -> gpui::Point<gpui::Pixels> {
        self.draw();
        let key: &'static str = [
            "board-row-0",
            "board-row-1",
            "board-row-2",
            "board-row-3",
            "board-row-4",
            "board-row-5",
            "board-row-6",
            "board-row-7",
            "board-row-8",
            "board-row-9",
            "board-row-10",
            "board-row-11",
        ][ix];
        let bounds = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get(key).copied())
            .unwrap_or_else(|| panic!("row {ix} was not drawn"));
        // Over the title, clear of the inline action at the row's end.
        gpui::point(bounds.left() + px(160.), bounds.center().y)
    }

    /// Right-click display row `ix` where it is drawn.
    fn right_click(&mut self, ix: usize) {
        let at = self.row_point(ix);
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers: gpui::Modifiers::default(),
                    }),
                    cx,
                );
                for down in [true, false] {
                    let input = if down {
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: gpui::MouseButton::Right,
                            position: at,
                            modifiers: gpui::Modifiers::default(),
                            click_count: 1,
                            first_mouse: false,
                        })
                    } else {
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button: gpui::MouseButton::Right,
                            position: at,
                            modifiers: gpui::Modifiers::default(),
                            click_count: 1,
                        })
                    };
                    window.dispatch_event(input, cx);
                }
            })
            .expect("right-click");
        self.cx.run_until_parked();
        self.draw();
    }

    /// Press keys in the window, one after another.
    fn press(&mut self, keys: &[&'static str]) {
        for keys in keys {
            self.cx
                .update_window(self.any, |_, window, cx| {
                    let event = gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke::parse(keys).expect("a keystroke"),
                        is_held: false,
                        prefer_character_input: false,
                    };
                    window.dispatch_event(gpui::PlatformInput::KeyDown(event), cx);
                })
                .expect("press");
            self.cx.run_until_parked();
            self.draw();
        }
    }

    /// Choose the right-clicked row's entry `label` with the arrow keys, as
    /// a person at the keyboard would: Down to it, then Enter.
    fn choose(&mut self, ix: usize, label: &str) {
        let table = self.table.clone();
        let steps = self.cx.update(|cx| {
            let delegate = table.read(cx).delegate();
            let row = delegate.row(ix).expect("a PR row").clone();
            let (actions, _) = delegate.row_actions(&row);
            actions
                .iter()
                .position(|(text, _)| text == label)
                .unwrap_or_else(|| {
                    panic!(
                        "{label} is not offered: {actions:?}",
                        actions = actions.iter().map(|(t, _)| t).collect::<Vec<_>>()
                    )
                })
        });
        let mut keys = vec!["down"; steps + 1];
        keys.push("enter");
        self.press(&keys);
    }

    fn overview(&mut self) -> Option<String> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_overview_open())
    }

    fn reader(&mut self) -> Option<String> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_reader_row())
    }

    fn finish(self) {
        std::env::remove_var("PRMARMOT_DEMO_NOW");
        let _ = std::fs::remove_dir_all(self.home);
    }
}

#[test]
fn a_refresh_keeps_the_selected_pr_at_its_screen_position() {
    let mut board = open("light");
    let state = board.state.clone();
    board.cx.update(|cx| {
        state.update(cx, |s, cx| {
            let template = s.rows[0].clone();
            s.rows = (1..=60)
                .map(|number| {
                    let mut row = template.clone();
                    row.number = number;
                    row.id = format!("node-{number}");
                    row.url = format!("https://github.com/demo-labs/atlas/pull/{number}");
                    row.stack = None;
                    row
                })
                .collect();
            s.last_synced = Some(chrono::Local::now() - chrono::Duration::minutes(12));
            s.generation += 1;
            cx.notify();
        });
    });
    board.draw();
    let rows = board.pr_rows(9);
    let (ix, selected) = &rows[8];
    board.select(*ix);
    board.cx.update(|cx| {
        board.table.update(cx, |table, cx| {
            table
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .set_offset(gpui::point(px(0.), px(-143.)));
            cx.notify();
        });
    });
    let before = board.row_point(*ix);
    // A row above vanishes and the old-data notice goes away too.
    board.cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.rows.retain(|row| row.id != rows[0].1);
            s.last_synced = Some(chrono::Local::now());
            s.generation += 1;
            s.page_generation = s.generation;
            cx.notify();
        });
    });
    board.draw();
    assert_eq!(board.selected_id().as_ref(), Some(selected));
    assert_eq!(board.pr_rows(8)[7].1, *selected);
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    assert_eq!(board.row_point(*ix - 1).y, before.y);
    board.finish();
}

#[test]
fn a_press_cannot_open_the_pr_that_replaces_its_row() {
    use crate::open::SHOTS_OPENED;
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
    let mut board = open("light");
    let rows = board.pr_rows(2);
    let (ix, pressed) = rows[0].clone();
    board.select(rows[1].0);
    let position = board.row_point(ix);
    let click = |board: &mut Board, down| {
        let event = if down {
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 2,
                first_mouse: false,
            })
        } else {
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 2,
            })
        };
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .expect("dispatch click");
        board.cx.run_until_parked();
    };
    SHOTS_OPENED.with_borrow_mut(Vec::clear);
    click(&mut board, true);
    let state = board.state.clone();
    let replacement = "https://github.com/demo-labs/replacement/pull/88888";
    board.cx.update(|cx| {
        state.update(cx, |s, cx| {
            let row = s.rows.iter_mut().find(|row| row.id == pressed).unwrap();
            row.id = replacement.into();
            row.url = replacement.into();
            s.generation += 1;
            s.page_generation = s.generation;
            cx.notify();
        })
    });
    board.draw();
    assert_eq!(board.pr_rows(1)[0].1, replacement);
    assert_eq!(board.row_point(ix), position);
    click(&mut board, false);
    assert_eq!(board.selected_id().as_ref(), Some(&rows[1].1));
    SHOTS_OPENED.with_borrow(|urls| assert!(urls.is_empty(), "{urls:?}"));
    // Control: a fresh double click at the same point opens that PR.
    click(&mut board, true);
    click(&mut board, false);
    SHOTS_OPENED.with_borrow(|urls| assert_eq!(urls.as_slice(), [replacement]));
    board.finish();
}

#[test]
fn the_row_menu_reads_the_right_clicked_row() {
    use prmarmot_core::reader::description::READ_OVERVIEW;
    for theme in ["light", "dark"] {
        let mut board = open(theme);
        let rows = board.pr_rows(3);
        assert!(rows.len() >= 3, "{rows:?}");
        let ((a_ix, a), (b_ix, b), (c_ix, _)) = (rows[0].clone(), rows[1].clone(), rows[2].clone());
        // One row selected; the menu opens over another.
        board.select(a_ix);
        assert_eq!(board.selected_id().as_deref(), Some(a.as_str()));
        board.right_click(b_ix);
        shoot(&mut board.cx, board.any, &format!("row-menu-{theme}"));

        // Read overview: B's page; A stays selected for Back.
        board.choose(b_ix, READ_OVERVIEW);
        assert_eq!(board.overview().as_deref(), Some(b.as_str()), "{theme}");
        assert_eq!(board.selected_id().as_deref(), Some(a.as_str()));
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_close_overview(window, cx))
            })
            .expect("back");
        board.draw();
        assert_eq!(board.overview(), None);
        assert_eq!(board.selected_id().as_deref(), Some(a.as_str()));

        // Read changes: B's reader.
        board.right_click(b_ix);
        board.choose(b_ix, "Read changes");
        assert_eq!(board.reader().as_deref(), Some(b.as_str()), "{theme}");
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_close_reader(window, cx))
            })
            .expect("close the reader");
        board.draw();
        assert_eq!(board.reader(), None);

        // Show details: B, selected, with Details open.
        board.select(a_ix);
        board.right_click(b_ix);
        board.choose(b_ix, "Show details");
        assert_eq!(board.selected_id().as_deref(), Some(b.as_str()));
        assert!(board.cx.update(|cx| root.read(cx).shots_details_open()));

        // Several selected: the selection's menu, with none of the three.
        let table = board.table.clone();
        board.select(a_ix);
        board.cx.update(|cx| {
            table.update(cx, |table, _| {
                table.delegate_mut().set_multi([a.clone(), b.clone()]);
            })
        });
        board.draw();
        board.right_click(a_ix);
        assert!(
            board
                .cx
                .update(|cx| table.read(cx).delegate().multi_active()),
            "the right-click kept the selection"
        );
        shoot(
            &mut board.cx,
            board.any,
            &format!("row-menu-selection-{theme}"),
        );
        let offered: Vec<String> = board.cx.update(|cx| {
            table
                .read(cx)
                .delegate()
                .selection_items()
                .into_iter()
                .map(|(label, _)| label.to_string())
                .collect()
        });
        for label in ["Show details", READ_OVERVIEW, "Read changes"] {
            assert!(
                !offered.iter().any(|l| l == label),
                "{label} in {offered:?}"
            );
        }
        board.press(&["escape"]);
        let _ = c_ix;
        let _ = &board.state;
        board.finish();
    }
}
