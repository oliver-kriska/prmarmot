//! Saved filters as buttons after Approved (design, "Save a search as a
//! button"): saving the search, the buttons wide and in the compact Filters
//! menu, applying (replace, never append; a second click clears), Settings'
//! list with removal staged until Save, and the sharing path: a saved
//! filter, Select All and Copy take the drawn matches only.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{px, size, AnyWindowHandle, Entity, HeadlessAppContext};
use prmarmot_core::saved_filter::Refusal;

use super::{demo_config, headless, isolate, let_time_pass, settle, shoot};
use crate::app::RootView;
use crate::state::AppState;

/// Three long names, one with a quoted value.
const THREE: &str = r#"
[[saved_filters]]
name = "Waiting on a requested reviewer this week"
query = "state:requested"

[[saved_filters]]
name = "Help wanted, anywhere in the organisation"
query = 'label:"help wanted"'

[[saved_filters]]
name = "Drafts with a merge conflict to clean up"
query = "is:draft is:conflict"
"#;

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: Entity<AppState>,
    root: Entity<RootView>,
    home: PathBuf,
    width: f32,
}

fn open(theme: &str, saved: &str) -> Board {
    open_at(theme, saved, 1440.)
}

/// [`open`] in a window `width` pt wide.
fn open_at(theme: &str, saved: &str, width: f32) -> Board {
    let config = format!(
        "{}\n{saved}",
        demo_config(theme).replace("scope = \"all\"", "scope = \"repo\"")
    );
    let home = isolate(&config);
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");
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
    cx.update(|cx| cx.set_reduce_motion(true));
    settle(&mut cx, Duration::from_secs(30), |cx| {
        let board = state.read(cx);
        !board.rows.is_empty() && board.last_synced.is_some()
    });
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    Board {
        cx,
        any: window.into(),
        state,
        root,
        home,
        width,
    }
}

impl Board {
    fn root<R>(
        &mut self,
        f: impl FnOnce(&mut RootView, &mut gpui::Window, &mut gpui::Context<RootView>) -> R,
    ) -> R {
        let root = self.root.clone();
        let out = self
            .cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| f(app, window, cx))
            })
            .expect("the board");
        self.rest();
        out
    }

    fn rest(&mut self) {
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(150));
    }

    fn buttons(&mut self) -> Vec<crate::app::saved_filters::SavedButton> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_saved_buttons(cx))
    }

    fn pressed(&mut self) -> Vec<usize> {
        self.buttons()
            .into_iter()
            .filter(|button| button.applied)
            .map(|button| button.index)
            .collect()
    }

    fn terms(&mut self) -> (bool, Vec<String>, String) {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_search_terms())
    }

    fn apply(&mut self, index: usize) {
        self.root(|app, window, cx| app.shots_apply_saved(index, window, cx));
    }

    fn search(&mut self, text: &str) {
        self.root(|app, window, cx| app.shots_search(text, window, cx));
    }

    fn focused(&mut self) -> &'static str {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.read(cx).shots_focused(window, cx)
            })
            .expect("focus")
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.home.join("prmarmot/config.toml")).unwrap_or_default()
    }

    fn settings(&mut self) -> Entity<crate::settings::SettingsView> {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.read(cx).shots_settings_view())
            .expect("Settings is open")
    }

    fn settings_list(&mut self) -> Vec<(String, String)> {
        let view = self.settings();
        self.cx.update(|cx| view.read(cx).shots_saved_filters(cx))
    }

    fn in_settings<R>(
        &mut self,
        f: impl FnOnce(
            &mut crate::settings::SettingsView,
            &mut gpui::Window,
            &mut gpui::Context<crate::settings::SettingsView>,
        ) -> R,
    ) -> R {
        let view = self.settings();
        let out = self
            .cx
            .update_window(self.any, |_, window, cx| {
                view.update(cx, |v, cx| f(v, window, cx))
            })
            .expect("settings");
        self.rest();
        out
    }

    fn shoot(&mut self, name: &str) -> PathBuf {
        let root = self.root.clone();
        self.cx.update(|cx| root.update(cx, |_, cx| cx.notify()));
        shoot(&mut self.cx, self.any, name)
    }

    fn compact(&mut self) -> bool {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_tools_compact())
    }

    fn quick(&mut self) -> [bool; 5] {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_quick_state(cx))
    }

    fn filters_menu(&mut self) -> Vec<(String, bool)> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_filters_menu(cx))
    }

    fn menu(&mut self) -> Vec<String> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_saved_menu(cx))
    }

    fn labels(&mut self) -> Vec<String> {
        self.buttons().into_iter().map(|b| b.label).collect()
    }

    fn width(&mut self, width: f32) {
        self.root(|app, _, cx| app.shots_fit_width(width, cx));
    }

    /// Where `key` was drawn in a frame drawn now; `None` when it was not.
    fn drawn(&mut self, key: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        let root = self.root.clone();
        self.cx.update(|cx| root.update(cx, |_, cx| cx.notify()));
        self.rest();
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow().get(key).copied())
    }

    /// A left click at the middle of `key` as drawn now, the pointer moved
    /// there first; false when `key` is not drawn.
    fn click(&mut self, key: &'static str) -> bool {
        let Some(bounds) = self.drawn(key) else {
            return false;
        };
        let at = bounds.center();
        self.cx
            .update_window(self.any, |_, window, cx| {
                let moved = gpui::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                };
                window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
            })
            .expect("hover");
        self.rest();
        self.cx
            .update_window(self.any, |_, window, cx| {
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
        self.rest();
        true
    }

    fn finish(self) {
        std::env::remove_var("PRMARMOT_DEMO_NOW");
        let _ = std::fs::remove_dir_all(self.home);
    }
}

/// Save filter… is offered for a search that filters, prefills the name,
/// keeps the filter in config.toml, and refuses the same search twice and
/// a fourth filter, keeping the draft and pointing to Manage.
#[test]
fn saving_a_search_keeps_it_as_a_button() {
    for theme in ["light", "dark"] {
        let mut board = open(theme, "");
        assert!(board.buttons().is_empty());
        board.search("");
        assert!(
            !board.root(|app, _, _| app.shots_can_save_filter()),
            "an empty search is not offered"
        );
        board.search("state:requested");
        assert!(
            board.root(|app, _, _| app.shots_can_save_filter()),
            "a search that filters is"
        );
        let sheet = board
            .root(|app, window, cx| app.shots_open_save_filter(window, cx))
            .expect("the dialog opened");
        let (query, name, status, offered) = board.cx.update(|cx| sheet.read(cx).shots_state(cx));
        assert_eq!(query, "state:requested", "the exact query, read-only");
        assert_eq!(name, "Requested", "the name is prefilled");
        assert_eq!(status, None);
        assert!(offered);
        board.shoot(&format!("save-filter-{theme}"));
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                sheet.update(cx, |s, cx| s.shots_save(window, cx))
            })
            .expect("save");
        board.rest();
        let buttons = board.buttons();
        assert_eq!(buttons.len(), 1, "a button after Approved");
        assert_eq!(buttons[0].label, "Requested");
        assert!(
            buttons[0].applied,
            "the search it was saved from is that filter"
        );
        assert_eq!(buttons[0].name, "Requested, saved filter");
        let config = board.config();
        assert!(
            config.contains("[[saved_filters]]") && config.contains("state:requested"),
            "kept in config.toml:\n{config}"
        );
        // The same search again points to the filter that holds it.
        let sheet = board
            .root(|app, window, cx| app.shots_open_save_filter(window, cx))
            .expect("the dialog opened");
        let (_, _, status, offered) = board.cx.update(|cx| sheet.read(cx).shots_state(cx));
        assert_eq!(status, Some(Refusal::SameSearch("Requested".into()).text()));
        assert!(!offered, "the same search is not saved twice");
        board.finish();
    }
    // A fourth: "3 of 3 filters saved", the draft kept, Manage offered.
    let mut board = open("light", THREE);
    board.search("is:agent");
    let sheet = board
        .root(|app, window, cx| app.shots_open_save_filter(window, cx))
        .expect("the dialog opened");
    let (query, _, status, offered) = board.cx.update(|cx| sheet.read(cx).shots_state(cx));
    assert_eq!(query, "is:agent");
    assert_eq!(status, Some(Refusal::Full.text()));
    assert!(!offered);
    board.shoot("save-filter-full-light");
    board.finish();
    // A name another filter has is refused until it is changed.
    let mut board = open(
        "light",
        "[[saved_filters]]\nname = \"Requested\"\nquery = \"state:requested\"\n",
    );
    board.search("is:draft");
    let sheet = board
        .root(|app, window, cx| app.shots_open_save_filter(window, cx))
        .expect("the dialog opened");
    let name = |board: &mut Board, name: &str| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                sheet.update(cx, |s, cx| s.shots_name(name, window, cx))
            })
            .expect("type");
        board.rest();
        board.cx.update(|cx| sheet.read(cx).shots_state(cx))
    };
    let (_, _, status, offered) = name(&mut board, "Requested");
    assert_eq!(
        status,
        Some(Refusal::DuplicateName("Requested".into()).text())
    );
    assert!(!offered);
    let (_, _, status, offered) = name(&mut board, "Drafts");
    assert_eq!(status, None);
    assert!(offered);
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            sheet.update(cx, |s, cx| s.shots_save(window, cx))
        })
        .expect("save");
    board.rest();
    assert_eq!(board.buttons().len(), 2);
    assert_eq!(board.config().matches("[[saved_filters]]").count(), 2);
    assert!(board.config().contains("name = \"Drafts\""));
    board.finish();
}

/// A click replaces every chip and the text with the saved query (never
/// adds to them), presses only that button, and gives the table the
/// keyboard; a second click clears Search; after an edit the button is up
/// and the next click applies the saved query again.
#[test]
fn a_saved_filter_replaces_the_search_and_a_second_click_clears_it() {
    let mut board = open("light", THREE);
    assert_eq!(board.buttons().len(), 3);
    assert!(board.pressed().is_empty());
    board.search("is:draft fix");
    board.apply(0);
    assert_eq!(
        board.terms(),
        (true, vec!["state:requested".into()], String::new()),
        "replaced, not added to"
    );
    assert_eq!(board.pressed(), vec![0]);
    assert_eq!(board.focused(), "table", "the table has the keyboard");
    board.apply(0);
    let (open, chips, text) = board.terms();
    assert!(
        !open && chips.is_empty() && text.is_empty(),
        "a second click clears Search"
    );
    assert!(board.pressed().is_empty());
    board.apply(1);
    assert_eq!(
        board.terms().1,
        vec![r#"label:"help wanted""#.to_string()],
        "quotes kept"
    );
    assert_eq!(board.pressed(), vec![1]);
    board.search(r#"label:"help wanted" docs"#);
    assert!(
        board.pressed().is_empty(),
        "an edited search is not the filter"
    );
    let saved = board.root(|app, _, _| app.shots_saved_filters());
    assert_eq!(
        saved[1].query, r#"label:"help wanted""#,
        "the edit never touches the saved one"
    );
    board.apply(1);
    assert_eq!(
        board.terms(),
        (
            true,
            vec![r#"label:"help wanted""#.to_string()],
            String::new()
        ),
        "the next click applies the saved query again"
    );
    board.finish();
}

/// Wide: three long names elided on their buttons after Approved, the one
/// applied pressed; an edited quoted query leaves them all up. Compact: no
/// buttons in the row (they are in Filters' Saved filters group).
#[test]
fn saved_filter_buttons_wide_and_compact() {
    for theme in ["light", "dark"] {
        let mut board = open(theme, THREE);
        let buttons = board.buttons();
        assert!(
            buttons
                .iter()
                .all(|b| b.label.chars().count() <= crate::app::saved_filters::MAX_BUTTON_CHARS),
            "{buttons:?}"
        );
        assert!(
            buttons.iter().all(|b| b.label.ends_with('\u{2026}')),
            "long names elided"
        );
        assert!(buttons[0]
            .description
            .contains("Waiting on a requested reviewer this week"));
        board.apply(1);
        board.shoot(&format!("saved-filters-wide-{theme}"));
        board.finish();
    }
    let mut board = open("light", THREE);
    board.apply(1);
    board.search(r#"label:"help wanted" docs"#);
    assert!(board.pressed().is_empty());
    board.shoot("saved-filters-edited-light");
    board.root(|app, _, cx| app.shots_fit_width(820., cx));
    board.shoot("saved-filters-compact-light");
    board.finish();
}

/// Settings > Saved filters: removal is staged; Cancel brings it back,
/// Save writes it. Removing the applied filter leaves the search as it is.
#[test]
fn removing_a_saved_filter_waits_for_save() {
    let mut board = open("light", THREE);
    board.apply(0);
    board.root(|app, window, cx| app.shots_manage_saved(window, cx));
    assert_eq!(board.settings_list().len(), 3);
    board.shoot("saved-filters-settings-light");
    board.in_settings(|s, _, cx| s.shots_remove_saved(0, cx));
    assert_eq!(board.settings_list().len(), 2, "gone from the list");
    assert_eq!(board.buttons().len(), 3, "the board keeps it until Save");
    board.root(|app, window, cx| app.shots_cancel_settings(window, cx));
    assert_eq!(board.buttons().len(), 3, "Cancel undoes it");
    assert_eq!(board.config().matches("[[saved_filters]]").count(), 3);
    board.root(|app, window, cx| app.shots_manage_saved(window, cx));
    assert_eq!(board.settings_list().len(), 3, "back after Cancel");
    board.in_settings(|s, _, cx| s.shots_move_saved(2, true, cx));
    board.in_settings(|s, _, cx| s.shots_remove_saved(0, cx));
    board.in_settings(|s, window, cx| s.shots_save(window, cx));
    let buttons = board.buttons();
    assert_eq!(buttons.len(), 2, "Save removes it");
    assert!(
        buttons[0]
            .description
            .contains("Drafts with a merge conflict"),
        "moved up: {buttons:?}"
    );
    assert_eq!(board.config().matches("[[saved_filters]]").count(), 2);
    assert_eq!(
        board.terms().1,
        vec!["state:requested".to_string()],
        "removing a filter never clears the search it applied"
    );
    board.finish();
    let mut board = open("dark", THREE);
    board.root(|app, window, cx| app.shots_manage_saved(window, cx));
    board.shoot("saved-filters-settings-dark");
    board.finish();
    // A rename to another filter's name is refused at Save and changes
    // nothing; a fresh name is written to the file.
    let mut board = open("light", THREE);
    board.root(|app, window, cx| app.shots_manage_saved(window, cx));
    let taken = "Help wanted, anywhere in the organisation";
    board.in_settings(|s, window, cx| s.shots_rename_saved(0, taken, window, cx));
    board.in_settings(|s, window, cx| s.shots_save(window, cx));
    let error = board.in_settings(|s, _, _| s.shots_saved_filters_error());
    assert_eq!(error, Some(Refusal::DuplicateName(taken.into()).text()));
    assert!(board
        .config()
        .contains("Waiting on a requested reviewer this week"));
    board.in_settings(|s, window, cx| s.shots_rename_saved(0, "Waiting on review", window, cx));
    board.in_settings(|s, window, cx| s.shots_save(window, cx));
    assert!(board.buttons()[0]
        .description
        .starts_with("Waiting on review\n"));
    let config = board.config();
    assert!(config.contains("name = \"Waiting on review\""), "{config}");
    assert!(!config.contains("this week"), "{config}");
    board.finish();
}

/// The sharing path (design 9): Requested, Select All, Copy. The copied
/// list holds the drawn matches only: not a row the filter left out, not a
/// match in a folded section.
#[test]
fn requested_then_select_all_copies_the_drawn_matches_only() {
    let mut board = open("light", THREE);
    let everything = board.root(|app, _, cx| app.shots_drawn_rows(cx));
    board.apply(0);
    let matches = board.root(|app, _, cx| app.shots_drawn_rows(cx));
    assert!(
        matches.len() >= 2,
        "the demo has requested PRs: {matches:?}"
    );
    let left_out: Vec<_> = everything
        .iter()
        .filter(|row| !matches.iter().any(|m| m.0 == row.0))
        .collect();
    assert!(!left_out.is_empty(), "the filter leaves rows out");
    // Fold the section of the last match.
    let folded = matches.last().cloned().expect("a match");
    let kind = folded.2.expect("a section");
    board.root(|app, _, cx| app.shots_toggle_section(kind, cx));
    let copied = board
        .root(|app, _, cx| app.shots_select_all_copy(cx))
        .expect("a list to copy");
    for row in &matches {
        let folded_away = row.2 == Some(kind);
        assert_eq!(
            copied.contains(&row.1),
            !folded_away,
            "{} {}: {copied}",
            row.1,
            if folded_away { "is folded" } else { "is drawn" }
        );
    }
    for row in left_out {
        assert!(
            !copied.contains(&row.1),
            "{} was left out by the filter",
            row.1
        );
    }
    let _ = &board.state;
    board.finish();
}

/// The quick filters the row draws, keyed as their probes are, with their
/// place in `Board::quick`.
const QUICK: [(&str, usize); 5] = [
    ("stale-filter", 0),
    ("agent-filter", 1),
    ("approved-filter", 2),
    ("snoozed-toggle", 3),
    ("recent-first", 4),
];

const FULL_NAMES_THREE: [&str; 3] = [
    "Waiting on a requested reviewer this week",
    "Help wanted, anywhere in the organisation",
    "Drafts with a merge conflict to clean up",
];

const SAVED_KEYS: [&str; 3] = ["saved-filter-0", "saved-filter-1", "saved-filter-2"];

/// Characters of a label as a reader counts them.
fn shown_chars(label: &str) -> usize {
    crate::app::saved_filters::clusters(label).len()
}

/// Three long names, the third a saved `state:approved` that also checks
/// the built-in Approved.
const WITH_APPROVED: &str = r#"
[[saved_filters]]
name = "Waiting on a requested reviewer this week"
query = "state:requested"

[[saved_filters]]
name = "Help wanted, anywhere in the organisation"
query = 'label:"help wanted"'

[[saved_filters]]
name = "Approved and ready for someone to merge"
query = "state:approved"
"#;

const FULL_NAMES: [&str; 3] = [
    "Waiting on a requested reviewer this week",
    "Help wanted, anywhere in the organisation",
    "Approved and ready for someone to merge",
];

/// The quick filters the row draws with no saved filter, Search open, in a
/// window `width` pt wide.
fn baseline_quick(width: f32) -> Vec<&'static str> {
    let mut bare = open_at("light", "", width);
    bare.search("");
    assert!(!bare.compact());
    assert!(bare.root(|app, _, _| app.shots_save_labelled()));
    let baseline: Vec<&'static str> = QUICK
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| bare.drawn(key).is_some())
        .collect();
    assert!(baseline.contains(&"approved-filter"), "{baseline:?}");
    bare.finish();
    baseline
}

/// Design (hubs 2000 and 2003): with Search open, none pressed → one
/// applied → another applied → that one clicked again to clear, and the
/// row keeps one form throughout. The fit reserves the check marks the
/// widest state shows (a saved filter's own and one per built-in its search
/// turns on), so a click never moves the row between wide and compact.
///
/// Wide (`wide`): Save filter… has given up its text, the names are
/// shortened to distinct labels, and every quick filter drawn without saved
/// filters and every saved button is drawn inside the window and answers a
/// click. Compact: the same states through the Filters menu, whose entries
/// name the saved filters in full and check what is on.
fn sequence(theme: &str, config: &str, full: [&str; 3], width: f32, wide: bool, name: &str) {
    let baseline = baseline_quick(width);
    let mut board = open_at(theme, config, width);
    board.search("");
    // The second filter pressed: the saved state:approved where there is one.
    let approved = full.iter().position(|n| n.starts_with("Approved"));
    let second = approved.unwrap_or(1);
    let first = usize::from(second == 0);
    let check_row = |board: &mut Board, step: &str| -> Vec<String> {
        assert_eq!(!board.compact(), wide, "{step}: one form throughout");
        if !wide {
            let menu = board.filters_menu();
            for name in full {
                assert!(
                    menu.iter().any(|(text, _)| text == name),
                    "{step}: {menu:?}"
                );
            }
            for (key, _) in SAVED_KEYS.iter().zip(0..) {
                assert!(board.drawn(key).is_none(), "{step}: {key} is in the menu");
            }
            return Vec::new();
        }
        assert!(
            !board.root(|app, _, _| app.shots_save_labelled()),
            "{step}: Save filter… gave up its text"
        );
        let labels = board.labels();
        for label in &labels {
            assert!(label.ends_with('\u{2026}'), "{step}: {labels:?}");
            assert!(
                (11..=23).contains(&shown_chars(label)),
                "{step}: {labels:?}"
            );
        }
        assert!(
            labels[0] != labels[1] && labels[1] != labels[2] && labels[0] != labels[2],
            "{step}: {labels:?}"
        );
        for key in baseline.iter().chain(SAVED_KEYS.iter()) {
            let bounds = board
                .drawn(key)
                .unwrap_or_else(|| panic!("{step}: {key} drawn"));
            assert!(
                f32::from(bounds.right()) <= board.width,
                "{step}: {key} inside the window"
            );
        }
        labels
    };
    // Each quick filter answers a click, only it moves, a second click puts
    // it back, and the saved filter in force stays pressed.
    let click_quick = |board: &mut Board, step: &str| {
        if !wide || theme != "light" {
            return;
        }
        let pressed = board.pressed();
        for (key, place) in QUICK.iter().filter(|(key, _)| baseline.contains(key)) {
            let before = board.quick();
            assert!(board.click(key), "{step}: {key} drawn");
            let after = board.quick();
            for i in 0..5 {
                assert_eq!(
                    after[i] != before[i],
                    i == *place,
                    "{step}: {key}: {before:?} → {after:?}"
                );
            }
            assert!(board.click(key), "{step}: {key} still drawn");
            assert_eq!(board.quick(), before, "{step}: {key} back");
            assert!(!board.compact(), "{step}: {key} left the row wide");
        }
        assert_eq!(
            board.pressed(),
            pressed,
            "{step}: the saved filter as it was"
        );
    };
    // A saved filter by click on its button (wide) or as its menu entry does.
    let press = |board: &mut Board, index: usize| {
        if wide {
            assert!(board.click(SAVED_KEYS[index]));
        } else {
            board.apply(index);
        }
    };
    let none = check_row(&mut board, "none");
    board.shoot(&format!("{name}-{theme}"));
    click_quick(&mut board, "none");
    press(&mut board, first);
    assert_eq!(board.pressed(), vec![first]);
    assert_eq!(
        check_row(&mut board, "apply"),
        none,
        "pressing changes no label"
    );
    click_quick(&mut board, "apply");
    // Switch to another; a saved state:approved checks Approved too.
    press(&mut board, second);
    assert_eq!(board.pressed(), vec![second]);
    assert_eq!(
        board.quick()[2],
        approved.is_some(),
        "Approved is on with state:approved only"
    );
    if approved.is_some() {
        assert_eq!(board.terms().1, vec!["state:approved".to_owned()]);
    }
    if !wide && approved.is_some() {
        let menu = board.filters_menu();
        assert!(
            menu.iter()
                .any(|(text, on)| text.starts_with("Approved") && *on),
            "{menu:?}"
        );
    }
    assert_eq!(check_row(&mut board, "switch"), none);
    board.shoot(&format!("{name}-switched-{theme}"));
    click_quick(&mut board, "switch");
    // The same filter again clears it.
    press(&mut board, second);
    assert!(board.pressed().is_empty());
    assert!(board.terms().1.is_empty());
    assert!(!board.quick()[2]);
    assert_eq!(check_row(&mut board, "clear"), none);
    click_quick(&mut board, "clear");
    for (button, full) in board.buttons().iter().zip(full) {
        assert!(button.description.starts_with(full), "{button:?}");
        assert_eq!(button.name, format!("{full}, saved filter"));
    }
    board.finish();
}

/// Measured on the loaded demo board (My PRs, Search open): at 1,440 pt the
/// rest of the row leaves the three long names about 209 pt with one mark
/// reserved and 193 pt with two, under three names at the floor, so both
/// sets are compact from the start and stay so through every state; at
/// 1,520 pt both are wide throughout, the saved `state:approved` with two
/// marks reserved.
#[test]
fn saved_names_shorten_before_the_row_goes_compact() {
    for theme in ["light", "dark"] {
        for (config, full, name) in [
            (THREE, FULL_NAMES_THREE, "saved-filters-plain"),
            (WITH_APPROVED, FULL_NAMES, "saved-filters-approved-set"),
        ] {
            sequence(theme, config, full, 1440., false, &format!("{name}-1440"));
            sequence(theme, config, full, 1520., true, &format!("{name}-1520"));
        }
    }
}

/// One short saved name, the everyday case the feature was asked for.
const ONE_SHORT: &str = r#"
[[saved_filters]]
name = "Requested"
query = "state:requested"
"#;

/// Three short saved names.
const THREE_SHORT: &str = r#"
[[saved_filters]]
name = "Requested"
query = "state:requested"

[[saved_filters]]
name = "Drafts"
query = "is:draft"

[[saved_filters]]
name = "Bugs"
query = "label:bug"
"#;

/// Each quick filter drawn without saved filters answers a click: only it
/// moves, a second click puts it back, the row stays wide and the saved
/// filter in force stays as it was.
fn quick_filters_answer(board: &mut Board, baseline: &[&'static str], step: &str) {
    let pressed = board.pressed();
    for (key, place) in QUICK.iter().filter(|(key, _)| baseline.contains(key)) {
        let before = board.quick();
        assert!(board.click(key), "{step}: {key} drawn");
        let after = board.quick();
        for i in 0..5 {
            assert_eq!(
                after[i] != before[i],
                i == *place,
                "{step}: {key}: {before:?} → {after:?}"
            );
        }
        assert!(board.click(key), "{step}: {key} still drawn");
        assert_eq!(board.quick(), before, "{step}: {key} back");
        assert!(!board.compact(), "{step}: {key} left the row wide");
    }
    assert_eq!(
        board.pressed(),
        pressed,
        "{step}: the saved filter as it was"
    );
}

/// At 1,440 pt, the default window, one short name ("Requested") and three
/// short names stay wide through none → apply → clear, with Search closed
/// or open at the start: Save filter… keeps its text, every name is drawn
/// whole inside the window and answers a click, the same click clears it,
/// and every quick filter drawn without saved filters still answers a
/// click. Measured on the loaded demo board: one name leaves 171 pt
/// spare, three leave about 25 pt.
#[test]
fn short_names_stay_wide_at_1440() {
    let baseline = baseline_quick(1440.);
    for theme in ["light", "dark"] {
        for (config, names, tag) in [
            (ONE_SHORT, &["Requested"][..], "one"),
            (THREE_SHORT, &["Requested", "Drafts", "Bugs"][..], "three"),
        ] {
            for search_open in [false, true] {
                let start = if search_open { "open" } else { "closed" };
                let mut board = open_at(theme, config, 1440.);
                if search_open {
                    board.search("");
                }
                let check = |board: &mut Board, step: &str| {
                    let step = format!("{tag} {start} {theme} {step}");
                    assert!(!board.compact(), "{step}: wide");
                    assert!(
                        board.root(|app, _, _| app.shots_save_labelled()),
                        "{step}: Save filter… keeps its text"
                    );
                    assert_eq!(board.labels(), names, "{step}: names whole");
                    for key in baseline.iter().chain(&SAVED_KEYS[..names.len()]) {
                        let bounds = board
                            .drawn(key)
                            .unwrap_or_else(|| panic!("{step}: {key} drawn"));
                        assert!(
                            f32::from(bounds.right()) <= board.width,
                            "{step}: {key} inside"
                        );
                    }
                };
                check(&mut board, "none");
                if theme == "light" {
                    quick_filters_answer(&mut board, &baseline, &format!("{tag} {start} none"));
                }
                assert!(board.click(SAVED_KEYS[0]), "Requested answers a click");
                assert_eq!(board.pressed(), vec![0]);
                assert_eq!(board.terms().1, vec!["state:requested".to_owned()]);
                check(&mut board, "apply");
                if theme == "light" {
                    quick_filters_answer(&mut board, &baseline, &format!("{tag} {start} apply"));
                }
                board.shoot(&format!("saved-filters-short-{tag}-{start}-{theme}"));
                assert!(board.click(SAVED_KEYS[0]), "the same button again");
                assert!(board.pressed().is_empty());
                assert!(board.terms().1.is_empty());
                check(&mut board, "clear");
                board.finish();
            }
        }
    }
}

/// Narrower, the names reach the floor (ten characters and the ellipsis)
/// before the row goes compact; there the menu names them in full.
#[test]
fn past_the_floor_the_row_goes_compact() {
    let mut board = open("light", THREE);
    board.apply(1);
    // From a width with room for the whole row, narrower 10 pt at a time.
    let mut width = 2600.;
    board.width(width);
    assert!(
        board.root(|app, _, _| app.shots_save_labelled()),
        "with room to spare Save filter… keeps its text"
    );
    let whole: Vec<String> = FULL_NAMES_THREE
        .iter()
        .map(|name| crate::app::saved_filters::button_label(name))
        .collect();
    let mut last_wide = Vec::new();
    let mut save_text_gone = false;
    while !board.compact() {
        last_wide = board.labels();
        let labelled = board.root(|app, _, _| app.shots_save_labelled());
        if labelled {
            assert!(
                !save_text_gone,
                "Save filter… does not get its text back narrower"
            );
            assert_eq!(
                last_wide, whole,
                "no name shortened while Save filter… has its text"
            );
        } else {
            save_text_gone = true;
        }
        width -= 10.;
        assert!(width > 900., "compact somewhere above the smallest window");
        board.width(width);
    }
    assert!(save_text_gone, "Save filter… gave up its text first");
    assert!(
        !last_wide.is_empty(),
        "the row was wide before it went compact"
    );
    assert!(
        last_wide.iter().all(|label| shown_chars(label) <= 12),
        "shortened to the floor first: {last_wide:?}"
    );
    assert!(
        last_wide.iter().all(|label| shown_chars(label) >= 11),
        "{last_wide:?}"
    );
    for key in SAVED_KEYS {
        assert!(board.drawn(key).is_none(), "{key} moved to the menu");
    }
    assert_eq!(board.menu(), FULL_NAMES_THREE.map(str::to_owned).to_vec());
    board.shoot("saved-filters-floor-light");
    board.finish();
}

/// Two names alike in their first characters would read the same once
/// shortened: the row goes compact rather than show twins. With room for
/// both to differ, they are buttons.
#[test]
fn names_that_would_read_alike_go_to_the_menu() {
    const TWINS: &str = r#"
[[saved_filters]]
name = "Review queue for the mobile apps"
query = "state:requested"

[[saved_filters]]
name = "Review queue for the web front end"
query = 'label:"help wanted"'

[[saved_filters]]
name = "Drafts with a merge conflict to clean up"
query = "is:draft is:conflict"
"#;
    // Names unlike each other fit at this width, shortened.
    let mut unlike = open_at("light", THREE, 1520.);
    unlike.apply(2);
    assert!(!unlike.compact(), "{:?}", unlike.labels());
    assert!(unlike.labels().iter().all(|l| l.ends_with('\u{2026}')));
    unlike.finish();
    let mut board = open_at("light", TWINS, 1520.);
    board.apply(2);
    assert!(board.compact(), "{:?}", board.labels());
    assert_eq!(board.menu()[0], "Review queue for the mobile apps");
    assert_eq!(board.menu()[1], "Review queue for the web front end");
    board.shoot("saved-filters-twins-light");
    board.width(2600.);
    assert!(!board.compact());
    let labels = board.labels();
    assert_eq!(labels[0], "Review queue for the mo\u{2026}");
    assert_eq!(labels[1], "Review queue for the we\u{2026}");
    board.finish();
}
