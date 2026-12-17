//! PR Marmot — a GitHub PR review dashboard as a native desktop app.

mod app;
mod assets;
mod attention_state;
mod code_colors;
mod config;
mod design;
mod notification_help;
mod onboarding;
mod open;
#[cfg(feature = "perf")]
mod perf;
mod platform;
mod reader;
mod settings;
#[cfg(all(test, feature = "shots"))]
mod shots;
mod skin;
mod state;
mod table;
mod theme;

use std::sync::Arc;

use gpui::{
    px, size, App, AppContext, KeyBinding, Menu, MenuItem, OsAction, Styled, WindowBounds,
    WindowKind, WindowOptions,
};
use prmarmot_core::board::{BoardConfig, BoardScope, Mode};
use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::provider::RequestNoun;
use prmarmot_local::updates;

use crate::app::RootView;
use crate::state::{AppState, AttentionPreferences, ConfiguredConnector};

const RELEASE_REPO: &str = "oliver-kriska/prmarmot";
const WEBSITE_URL: &str = "https://prmarmot.dev";
const RELEASE_NOTES_URL: &str = "https://github.com/oliver-kriska/prmarmot/releases";
const REPORT_PROBLEM_URL: &str = "https://github.com/oliver-kriska/prmarmot/issues/new/choose";
const CASK_TOKEN: &str = "prmarmot";
const APPLICATION_NAME: &str = "prmarmot";

gpui::actions!(prmarmot, [Quit]);

/// The app's own key bindings (the board's, the window's), apart from the
/// menu so a test can read them.
fn app_key_bindings(macos: bool) -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(if macos { "cmd-q" } else { "ctrl-q" }, Quit, None),
        // Same as `/`. Global, and bound after gpui-component's own
        // find-in-input key, so it also wins inside the search field. Inputs
        // outside the board (dialogs) have no handler and fall through.
        KeyBinding::new(
            if macos { "cmd-f" } else { "ctrl-f" },
            app::FocusSearch,
            None,
        ),
        // Settings, where every Mac app keeps it.
        KeyBinding::new(
            if macos { "cmd-," } else { "ctrl-," },
            app::OpenSettings,
            None,
        ),
        // The View menu's keys; the bare 1 / 2 / 3 and r keep working.
        KeyBinding::new(
            if macos { "cmd-1" } else { "ctrl-1" },
            app::ShowFirstView,
            None,
        ),
        KeyBinding::new(
            if macos { "cmd-2" } else { "ctrl-2" },
            app::ShowReviewQueue,
            None,
        ),
        KeyBinding::new(
            if macos { "cmd-3" } else { "ctrl-3" },
            app::ShowAllOpen,
            None,
        ),
        KeyBinding::new(
            if macos { "cmd-r" } else { "ctrl-r" },
            app::RefreshBoard,
            None,
        ),
        // View → Open PR… from the board and the reader (hub 1411, Task 4).
        KeyBinding::new(if macos { "cmd-o" } else { "ctrl-o" }, app::OpenPr, None),
        // The board's second key for Read changes (`d` stays), only with a
        // row focused; plain Enter still opens the row in the browser.
        KeyBinding::new(
            if macos { "cmd-enter" } else { "ctrl-enter" },
            app::ReadChangesKey,
            Some(app::READ_CHANGES_KEY_CONTEXT),
        ),
    ]
}

fn install_app_menu(cx: &mut App, noun: RequestNoun) {
    let macos = cfg!(target_os = "macos");
    cx.bind_keys(app_key_bindings(macos));
    if macos {
        cx.bind_keys([KeyBinding::new("cmd-m", app::MinimizeWindow, None)]);
    }
    cx.on_action(|_: &app::OpenWebsite, cx: &mut App| {
        open::open_web_url(cx, WEBSITE_URL);
    });
    cx.on_action(|_: &app::OpenReleaseNotes, cx: &mut App| {
        open::open_web_url(cx, RELEASE_NOTES_URL);
    });
    cx.on_action(|_: &app::ReportProblem, cx: &mut App| {
        open::open_web_url(cx, REPORT_PROBLEM_URL);
    });
    cx.on_action(|_: &Quit, cx: &mut App| {
        // Application quit does not call the individual window-close callback.
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, _| app::save_window_size(window));
        }
        cx.quit();
    });
    // Remembered values are written by a background thread; however the app
    // quits (the Dock's Quit included), what is queued lands first. The
    // flush runs before the future, so GPUI's shutdown timeout can't cut it.
    cx.on_app_quit(|_| {
        config::flush_config_writes();
        async {}
    })
    .detach();
    set_app_menus(
        cx,
        Mode::Authored,
        true,
        noun.view_title(Mode::Authored, true, noun == RequestNoun::Merge),
        None,
        &[],
        (false, false, false),
        noun,
    );
}

/// The menu bar. The View menu names the first view as the window does
/// ("Involving me" across all repositories, "My PRs" for one), ticks the open
/// view, and greys All open where it cannot load; the window calls this again
/// when either changes.
/// View → Open PR…, Read Selected PR's Changes and Read Selected PR's
/// Overview: Open PR… and the changes only where the provider reads changes,
/// the changes not while a reader is open (Open PR… is). The overview is
/// offered as the window decides (`overview`: one row selected, on the board,
/// a provider that reads descriptions). The names say the selected PR,
/// against Continue Last Read across PRs (Amp, hub 1562 6a).
fn reader_menu_items(
    reading: bool,
    (reads_changes, opens_links, overview): (bool, bool, bool),
    noun: RequestNoun,
) -> [MenuItem; 3] {
    [
        MenuItem::action(prmarmot_core::reader::copy::open_request(noun), app::OpenPr)
            .disabled(!opens_links),
        MenuItem::action(read_selected_label(noun), app::ReadChanges)
            .disabled(reading || !reads_changes),
        MenuItem::action(read_overview_label(noun), app::ReadOverview).disabled(!overview),
    ]
}

/// View → Read Selected PR's Changes, in the provider's noun.
fn read_selected_label(noun: RequestNoun) -> String {
    format!("Read Selected {}'s Changes", noun.short())
}

/// View → Read Selected PR's Overview, in the provider's noun (`i`).
fn read_overview_label(noun: RequestNoun) -> String {
    format!("Read Selected {}'s Overview", noun.short())
}

/// View → Continue Last Read: the last place across PRs (`Shift+D`).
const CONTINUE_LAST_READ: &str = "Continue Last Read";

// One argument per thing the menu bar follows; the window keeps them as
// one key (`MenuKey`) to redraw only on a change.
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_app_menus(
    cx: &mut App,
    mode: Mode,
    all_repos: bool,
    first_view: &'static str,
    // The reader's Include resolved choice, Your turn only filter and comment mode.
    reading: Option<(bool, bool, reader::Comments)>,
    recent: &[String],
    // Whether this provider has a reader at all, whether Open PR… opens
    // its links, and whether the selected row's overview can open.
    reads_changes: (bool, bool, bool),
    noun: RequestNoun,
) {
    use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    cx.set_menus(vec![
        Menu {
            name: "PR Marmot".into(),
            items: vec![
                MenuItem::action("About PR Marmot", app::ShowAbout),
                MenuItem::action("Check for Updates…", app::CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", app::OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit PR Marmot", Quit),
            ],
            disabled: false,
        },
        // The standard editing items act on the focused text field (search,
        // repository picker, Settings); Find is the same as `/`.
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find", app::FocusSearch),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: view_menu_items(
                mode,
                all_repos,
                first_view,
                reading,
                recent,
                reads_changes,
                noun,
            ),
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", app::MinimizeWindow),
                MenuItem::action("Zoom", app::ZoomWindow),
            ],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Keyboard Shortcuts", app::ShowShortcuts),
                MenuItem::separator(),
                MenuItem::action("PR Marmot Website", app::OpenWebsite),
                MenuItem::action("Release Notes", app::OpenReleaseNotes),
                MenuItem::action("Report a Problem…", app::ReportProblem),
            ],
            disabled: false,
        },
    ]);
}

const USAGE: &str = "usage: prmarmot [--repo owner/name | --all-repos] [--review | --all-open]

Scope resolution: CLI, then $PRMARMOT_REPO/$PRMARMOT_SCOPE, then `scope` + `repo`
in ~/.config/prmarmot/config.toml. A clean config opens All repositories.
Authentication is checked inside the window; setup failures are retryable.

Config file (~/.config/prmarmot/config.toml): repo, repos = [..] for the
repo picker, refresh_secs, theme, view, default_reviewers, [repo_reviewers],
[issue_link],
[window], automatic_update_checks. Repo/theme/view/window-size changes made
in-app are saved back.
Env vars override the file:
  PRMARMOT_REPO                owner/name
  PRMARMOT_SCOPE               all | repo
  PRMARMOT_REFRESH_SECS        refresh interval (default 300, floor 30)
  PRMARMOT_THEME               system | light | dark (default system; `t` cycles)
  PRMARMOT_ISSUE_PATTERN       e.g. PROJ-[0-9]+
  PRMARMOT_ISSUE_URL_TEMPLATE  e.g. https://tracker.example.com/issues/{id}
  PRMARMOT_DEFAULT_REVIEWERS   comma-separated logins for the no-reviewer note
                               (replaces default_reviewers; [repo_reviewers] still apply)";

fn parse_args() -> Result<(Option<BoardScope>, Option<Mode>), String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(
    args: impl IntoIterator<Item = String>,
) -> Result<(Option<BoardScope>, Option<Mode>), String> {
    let mut scope = None;
    let mut mode = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repo" => {
                scope = Some(BoardScope::Repository(
                    args.next().ok_or("--repo needs owner/name")?,
                ))
            }
            "--all-repos" => scope = Some(BoardScope::AllRepositories),
            "--review" => mode = Some(Mode::Review),
            "--all-open" => mode = Some(Mode::AllOpen),
            "-h" | "--help" => return Err(USAGE.to_string()),
            other => return Err(format!("unknown arg: {other}\n\n{USAGE}")),
        }
    }
    Ok((scope, mode))
}

fn board_config(file: &config::FileConfig) -> BoardConfig {
    let (config, warning) = prmarmot_local::config::board_config(file);
    if let Some(warning) = warning {
        eprintln!("prmarmot: {warning}");
    }
    config
}

fn main() {
    // Before anything else: a Dock-launched app has no terminal, so a panic
    // leaves a one-line record (never its message) under the state directory.
    prmarmot_local::panic_log::install(env!("CARGO_PKG_VERSION"));
    let (scope_arg, mode_arg) = match parse_args() {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    if let Err(error) = config::migrate_legacy_data() {
        eprintln!("prmarmot: could not migrate existing data: {error}");
        std::process::exit(1);
    }
    #[cfg(target_os = "macos")]
    reader::media::sweep();
    let (file, config_warnings) = config::ConfigWarnings::load();
    // Resolve the configured provider even if cache protection prevents launch.
    let mut auth_warnings = Vec::new();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut auth_warnings);
    let noun = auth.provider.noun();
    if let Err(error) = config::secure_state_files(&prmarmot_local::config::state_root()) {
        eprintln!(
            "prmarmot: could not protect cached {} data: {error}",
            noun.short()
        );
        std::process::exit(1);
    }
    for warning in auth_warnings {
        eprintln!("prmarmot: {warning}");
    }
    let boot = Boot::read(&file, config_warnings, auth, scope_arg, mode_arg);
    let window_pref = file.window;

    // macOS can deliver the launch URL before the first window exists.
    let app = gpui_platform::application().with_assets(assets::Assets);
    let (receive, links) = app::links::inbox();
    app.on_open_urls(receive);
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        // The look (colours and skin) is read before the first window
        // applies its theme.
        cx.set_global(boot.look());
        cx.activate(true);
        install_app_menu(cx, noun);

        // Persisted size from the last session, else the default that fits
        // the authored column set (~1430px — at 1280 the Note column, the
        // product, was clipped by the viewport edge).
        let win_size = match &window_pref {
            Some(w) => size(px(w.width.max(900.)), px(w.height.max(560.))),
            None => size(px(1440.), px(860.)),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, win_size, cx)),
            // Transparent native chrome: the app's own header row IS the
            // titlebar (traffic lights overlay it), like Zed/modern Mac apps.
            titlebar: Some(gpui_component::TitleBar::title_bar_options()),
            window_min_size: Some(size(px(900.), px(560.))),
            kind: WindowKind::Normal,
            app_id: Some("dev.oliverkriska.prmarmot".into()),
            ..Default::default()
        };

        // Opening is asynchronous: the task is kept until the window
        // exists, and a window that cannot open still ends the app.
        let opening = cx.open_window(options, move |window, cx| {
            let root = boot.root(window, cx);
            app::links::listen(&root, links, window, cx);
            root
        });
        cx.spawn(async move |_| {
            opening.await.expect("failed to open window");
        })
        .detach();
    });
}

/// What the board window is built from: the config file, read once.
/// `main` opens it in a window; the windowless screenshots (`shots`) open
/// the same board through the same two calls.
struct Boot {
    scope: BoardScope,
    mode: Mode,
    config: BoardConfig,
    auth: prmarmot_local::config::AuthSettings,
    launch: app::Launch,
    attention: AttentionPreferences,
    look: (
        prmarmot_local::config::Colors,
        prmarmot_local::config::Skin,
        prmarmot_local::config::ReaderColors,
    ),
}

impl Boot {
    fn read(
        file: &config::FileConfig,
        config_warnings: config::ConfigWarnings,
        auth: prmarmot_local::config::AuthSettings,
        scope_arg: Option<BoardScope>,
        mode_arg: Option<Mode>,
    ) -> Self {
        // --review/--all-open > persisted `view` in config > authored.
        let mode = mode_arg.unwrap_or(match file.view.as_deref() {
            Some("review") => Mode::Review,
            Some("all") => Mode::AllOpen,
            _ => Mode::Authored,
        });

        let env = prmarmot_local::config::EnvOverrides::current();
        let scope = config::resolve_scope(scope_arg, env.repo, env.scope.as_deref(), file);
        let config = board_config(file);

        // Repo-picker entries: config list with the active repo always present.
        let mut repos = file.repos.clone();
        let pinned_repos = config::normalized_pins(&file.pinned_repos);
        for pin in &pinned_repos {
            if !repos.contains(pin) {
                repos.push(pin.clone());
            }
        }
        if let BoardScope::Repository(repo) = &scope {
            if !repos.contains(repo) {
                repos.insert(0, repo.clone());
            }
        }
        let update_paths = config::update_paths();
        let look_colors = prmarmot_local::config::colors(file);
        let look_skin = prmarmot_local::config::skin(file);
        let look_code = prmarmot_local::config::reader_colors(file);
        let launch = app::Launch {
            theme: crate::theme::ThemePref::resolve(file.theme.as_deref()),
            refresh: crate::state::refresh_interval(file.refresh_secs),
            repos,
            pinned_repos,
            automatic_update_checks: file.automatic_update_checks,
            update_failure: consume_update_failure(&update_paths),
            config_warnings,
            update_paths,
            section_order: prmarmot_local::config::section_order(file),
            saved_filters: prmarmot_local::config::saved_filters(file),
            collapsed: app::collapsed_from(file),
            sorts: app::sorts_from(file),
            details_position: prmarmot_local::config::details_position(file),
            reader_split: prmarmot_local::config::reader_split(file),
            reader_syntax: prmarmot_local::config::reader_syntax(file),
            reader_resolved: prmarmot_local::config::reader_resolved(file),
            reader_comments: prmarmot_local::config::reader_comments(file),
        };
        let attention_preferences = AttentionPreferences::from_file(file);

        Boot {
            scope,
            mode,
            config,
            auth,
            launch,
            attention: attention_preferences,
            look: (look_colors, look_skin, look_code),
        }
    }

    /// The look global, set before the first window applies its theme.
    fn look(&self) -> crate::skin::Look {
        let (colors, skin, code) = &self.look;
        crate::skin::Look::load(colors.clone(), *skin).with_code(code.clone())
    }

    /// The board's root view, for a window being opened.
    fn root(self, window: &mut gpui::Window, cx: &mut App) -> gpui::Entity<gpui_component::Root> {
        self.open(window, cx).0
    }

    /// The root view and the board state it draws.
    fn open(
        self,
        window: &mut gpui::Window,
        cx: &mut App,
    ) -> (gpui::Entity<gpui_component::Root>, gpui::Entity<AppState>) {
        let Boot {
            scope,
            mode,
            config,
            auth,
            launch,
            attention,
            ..
        } = self;
        let onboarding_auth = auth.clone();
        let state = cx.new(|_| {
            AppState::new(
                scope,
                mode,
                config,
                // Replaced by the connector's transport as soon as the
                // first setup check resolves; until then `gh`, for the
                // configured host.
                Arc::new(GithubProvider::for_cli(&auth.host)),
                Arc::new(ConfiguredConnector::new(auth)),
                attention,
            )
        });
        let view = cx.new(|cx| RootView::new(state.clone(), launch, onboarding_auth, window, cx));
        // The app owns the material tint; the component root must not
        // paint another opaque layer over macOS's native backdrop.
        let root =
            cx.new(|cx| gpui_component::Root::new(view, window, cx).bg(gpui::transparent_black()));
        (root, state)
    }
}

/// What an update helper reported. The app no longer starts one (a Homebrew
/// install is shown the command instead); this reads the receipt a v0.20 or
/// older app's helper writes while upgrading to this version.
fn consume_update_failure(paths: &config::UpdatePaths) -> Option<String> {
    let receipt = match updates::load_upgrade_receipt(&paths.upgrade_receipt) {
        Ok(receipt) => receipt,
        Err(error) => {
            eprintln!("prmarmot: could not read update receipt: {error}");
            None
        }
    };
    if let Err(error) = std::fs::remove_file(&paths.upgrade_receipt) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("prmarmot: could not consume update receipt: {error}");
        }
    }
    receipt
        .filter(updates::UpgradeReceipt::needs_attention)
        .map(|receipt| receipt.message)
}

/// The View menu (Amp, hub 1406): the queues and Refresh together; then
/// Open PR…, reading the selected PR, continuing the last read and Recent
/// reads; and only while a reader is open, its comment options. On the
/// board those options would all be disabled, so they are left out.
fn view_menu_items(
    mode: Mode,
    all_repos: bool,
    first_view: &'static str,
    reading: Option<(bool, bool, reader::Comments)>,
    recent: &[String],
    reads_changes: (bool, bool, bool),
    noun: RequestNoun,
) -> Vec<MenuItem> {
    let [open_pr, read_changes, read_overview] =
        reader_menu_items(reading.is_some(), reads_changes, noun);
    let mut items = vec![
        MenuItem::action(first_view, app::ShowFirstView).checked(mode == Mode::Authored),
        MenuItem::action("Review queue", app::ShowReviewQueue).checked(mode == Mode::Review),
        MenuItem::action("All open", app::ShowAllOpen)
            .checked(mode == Mode::AllOpen)
            .disabled(all_repos),
        MenuItem::action(
            app::RootView::refresh_menu_label(reading.is_some()),
            app::RefreshBoard,
        ),
        MenuItem::separator(),
        open_pr,
        read_changes,
        read_overview,
        MenuItem::action(CONTINUE_LAST_READ, app::ContinueReading).disabled(recent.is_empty()),
        MenuItem::submenu(Menu {
            name: prmarmot_core::reader::copy::RECENT_READS.into(),
            items: recent_reads_items(recent),
            disabled: recent.is_empty(),
        }),
    ];
    if let Some((resolved, your_turn_only, comments)) = reading {
        items.extend([
            MenuItem::separator(),
            MenuItem::action("Include Resolved Threads", app::ToggleIncludeResolved)
                .checked(resolved)
                .disabled(your_turn_only),
            MenuItem::action("Expand All Comments", app::ExpandAllComments)
                .checked(comments == reader::Comments::Expanded),
            MenuItem::action("Collapse All Comments", app::CollapseAllComments)
                .checked(comments == reader::Comments::Collapsed),
            MenuItem::action("Hide All Comments", app::HideAllComments)
                .checked(comments == reader::Comments::Hidden),
        ]);
    }
    items
}

/// View → Recent reads: every saved place, then Forget reading position and
/// viewed marks, and Clear
/// reading history for this account (R36, R45).
fn recent_reads_items(recent: &[String]) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = recent
        .iter()
        .enumerate()
        .map(|(index, label)| MenuItem::action(label.clone(), app::OpenRecentRead { index }))
        .collect();
    items.push(MenuItem::separator());
    items.push(MenuItem::submenu(Menu {
        name: prmarmot_core::reader::copy::FORGET_READING_POSITION.into(),
        items: recent
            .iter()
            .enumerate()
            .map(|(index, label)| MenuItem::action(label.clone(), app::ForgetRecentRead { index }))
            .collect(),
        disabled: recent.is_empty(),
    }));
    items.push(MenuItem::action(
        "Clear reading history for this account\u{2026}",
        app::ClearReadingHistory,
    ));
    items
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn recent_reads_in_the_menu_bar_open_forget_and_clear_by_position() {
        let recent = vec![
            "tools/demo #42 \u{b7} src/a.rs".to_owned(),
            "tools/demo #41".to_owned(),
        ];
        let items = recent_reads_items(&recent);
        let is = |item: &MenuItem, label: &str, expected: &dyn gpui::Action| match item {
            MenuItem::Action { name, action, .. } => {
                name.as_ref() == label && action.partial_eq(expected)
            }
            _ => false,
        };
        assert_eq!(items.len(), 5);
        assert!(is(&items[0], &recent[0], &app::OpenRecentRead { index: 0 }));
        assert!(is(&items[1], &recent[1], &app::OpenRecentRead { index: 1 }));
        assert!(matches!(items[2], MenuItem::Separator));
        let MenuItem::Submenu(forget) = &items[3] else {
            panic!("no Forget submenu");
        };
        assert_eq!(
            forget.name.as_ref(),
            "Forget reading position and viewed marks"
        );
        assert!(is(
            &forget.items[1],
            &recent[1],
            &app::ForgetRecentRead { index: 1 }
        ));
        assert!(is(
            &items[4],
            "Clear reading history for this account\u{2026}",
            &app::ClearReadingHistory
        ));
    }

    /// Amp, hub 1406: the queues and Refresh, then the reading routes,
    /// then the reader's comment options only while reading.
    #[test]
    fn the_view_menu_groups_the_queues_then_reading_and_comments_only_while_reading() {
        let names = |items: &[MenuItem]| -> Vec<String> {
            items
                .iter()
                .map(|item| match item {
                    MenuItem::Action { name, .. } => name.to_string(),
                    MenuItem::Submenu(menu) => format!("{} >", menu.name),
                    MenuItem::Separator => "--".into(),
                    _ => "?".into(),
                })
                .collect()
        };
        let recent = vec!["tools/demo #41".to_owned()];
        let board = view_menu_items(
            Mode::Review,
            false,
            "My PRs",
            None,
            &recent,
            (true, true, true),
            RequestNoun::Pull,
        );
        let refresh = app::RootView::refresh_menu_label(false);
        assert_eq!(
            names(&board),
            [
                "My PRs",
                "Review queue",
                "All open",
                refresh,
                "--",
                "Open PR\u{2026}",
                "Read Selected PR's Changes",
                "Read Selected PR's Overview",
                "Continue Last Read",
                "Recent reads >",
            ]
        );
        let reading = view_menu_items(
            Mode::Review,
            false,
            "My PRs",
            Some((false, true, reader::Comments::Expanded)),
            &recent,
            (true, true, false),
            RequestNoun::Pull,
        );
        assert!(reading[11].is_disabled());
        let tail: Vec<String> = names(&reading).split_off(10);
        assert_eq!(
            tail,
            [
                "--",
                "Include Resolved Threads",
                "Expand All Comments",
                "Collapse All Comments",
                "Hide All Comments",
            ]
        );
    }

    /// Hub 1411 Task 4: Open PR… is offered from the board and the reader,
    /// and never where the provider cannot read changes.
    #[test]
    fn open_pr_is_offered_only_where_changes_can_be_read() {
        let disabled = |item: &MenuItem| match item {
            MenuItem::Action { disabled, .. } => *disabled,
            _ => panic!("not an action"),
        };
        for reading in [false, true] {
            let [open_pr, read_changes, _] =
                reader_menu_items(reading, (true, true, false), RequestNoun::Pull);
            assert!(!disabled(&open_pr), "reading: {reading}");
            assert_eq!(disabled(&read_changes), reading);
            let [open_pr, read_changes, _] =
                reader_menu_items(reading, (false, false, false), RequestNoun::Pull);
            assert!(disabled(&open_pr) && disabled(&read_changes));
            // A provider that reads changes but whose links Open PR… cannot
            // read keeps Read changes and loses Open PR….
            let [open_pr, read_changes, _] =
                reader_menu_items(reading, (true, false, false), RequestNoun::Merge);
            assert!(disabled(&open_pr), "reading: {reading}");
            assert_eq!(disabled(&read_changes), reading);
        }
        // The provider owns the noun in the menu's name.
        let name = |item: &MenuItem| match item {
            MenuItem::Action { name, .. } => name.to_string(),
            _ => panic!("not an action"),
        };
        let [open_mr, _, _] = reader_menu_items(false, (true, true, false), RequestNoun::Merge);
        assert_eq!(name(&open_mr), "Open MR\u{2026}");
        assert!(!disabled(&open_mr));
        for noun in [RequestNoun::Pull, RequestNoun::Merge] {
            assert_eq!(
                read_selected_label(noun),
                format!("Read Selected {}'s Changes", noun.short())
            );
        }
    }

    #[test]
    fn cli_scope_is_explicit_and_last_flag_wins() {
        assert_eq!(
            parse_args_from(["--all-repos".to_owned()]).unwrap().0,
            Some(BoardScope::AllRepositories)
        );
        assert_eq!(
            parse_args_from([
                "--all-repos".to_owned(),
                "--repo".to_owned(),
                "acme/widgets".to_owned(),
            ])
            .unwrap()
            .0,
            Some(BoardScope::Repository("acme/widgets".into()))
        );
    }

    #[test]
    fn update_receipts_are_consumed_and_only_failures_are_shown() {
        let root =
            std::env::temp_dir().join(format!("prmarmot-receipt-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let paths = config::UpdatePaths {
            check_state: root.join("updates.toml"),
            upgrade_receipt: root.join("receipt.toml"),
            helper_lock: root.join("helper.lock"),
        };

        std::fs::write(
            &paths.upgrade_receipt,
            "completed_at_unix = 1\nupgrade_succeeded = true\nreopen_succeeded = true\nmessage = 'done'\n",
        )
        .unwrap();
        assert_eq!(consume_update_failure(&paths), None);
        assert!(!paths.upgrade_receipt.exists());

        std::fs::write(
            &paths.upgrade_receipt,
            "completed_at_unix = 2\nupgrade_succeeded = false\nreopen_succeeded = true\nmessage = 'brew failed'\n",
        )
        .unwrap();
        assert_eq!(
            consume_update_failure(&paths).as_deref(),
            Some("brew failed")
        );
        assert!(!paths.upgrade_receipt.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    /// S2 (review 11fc2f9): macOS gives a menu item the key of any binding
    /// for its action, and fires the item wherever focus is. So View > Read
    /// Changes has no binding, and Mod-Enter is its own action, bound in the
    /// board's table only.
    /// View → Read Selected PR's Overview: enabled exactly when the window
    /// offers the selected row's overview (`overview_opens`), whatever the
    /// changes entry says, in the provider's noun; and no key binding, so
    /// the menu never fires it from a text field (`i` is the board's).
    #[test]
    fn read_selected_overview_follows_the_window_and_has_no_binding() {
        let state = |item: &MenuItem| match item {
            MenuItem::Action { name, disabled, .. } => (name.to_string(), *disabled),
            _ => panic!("not an action"),
        };
        for reads_changes in [false, true] {
            for reading in [false, true] {
                let [_, _, offered] =
                    reader_menu_items(reading, (reads_changes, true, true), RequestNoun::Pull);
                assert_eq!(
                    state(&offered),
                    ("Read Selected PR's Overview".into(), false)
                );
                let [_, _, not] =
                    reader_menu_items(reading, (reads_changes, true, false), RequestNoun::Pull);
                assert_eq!(state(&not), ("Read Selected PR's Overview".into(), true));
            }
        }
        let [_, _, merge] = reader_menu_items(false, (true, true, true), RequestNoun::Merge);
        assert_eq!(state(&merge).0, "Read Selected MR's Overview");
        for macos in [true, false] {
            assert!(!app_key_bindings(macos)
                .iter()
                .any(|b| b.action().partial_eq(&app::ReadOverview)));
        }
    }

    #[test]
    fn mod_enter_is_its_own_action_bound_in_the_table_and_the_menu_has_none() {
        for macos in [true, false] {
            let bindings = app_key_bindings(macos);
            assert!(
                !bindings
                    .iter()
                    .any(|b| b.action().partial_eq(&app::ReadChanges)),
                "View > Read Selected PR's Changes would show and fire this key from anywhere"
            );
            let keys: Vec<_> = bindings
                .iter()
                .filter(|b| b.action().partial_eq(&app::ReadChangesKey))
                .collect();
            assert_eq!(keys.len(), 1);
            let key = &keys[0];
            let stroke = &key.keystrokes()[0];
            assert_eq!(stroke.key(), "enter");
            assert_eq!(stroke.modifiers().platform, macos);
            assert_eq!(stroke.modifiers().control, !macos);
            let context = key.predicate().map(|p| p.to_string()).unwrap_or_default();
            assert_eq!(context, app::READ_CHANGES_KEY_CONTEXT);
        }
    }
}
