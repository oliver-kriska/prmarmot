//! The read side of `~/.config/prmarmot/config.toml` (or `$XDG_CONFIG_HOME`),
//! shared by the desktop app and the CLI. Writing the file back (settings,
//! repo/theme/view/window) stays in the app, which owns `toml_edit`.
//!
//! Precedence is CLI > environment > config; when no scope is configured,
//! PR Marmot shows all repositories involving the signed-in user.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use prmarmot_core::board::{BoardConfig, BoardScope, IssueLinkRule, Mode};
use prmarmot_core::github::rate_limit::{DEFAULT_REFRESH_SECS, MIN_REFRESH_SECS};
use prmarmot_core::layout::{
    collapsible_section, SectionKind, SectionOrder, Sort, COLLAPSIBLE_SECTIONS,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
pub struct FileConfig {
    /// Default repo (`owner/name`) when neither `--repo` nor `PRMARMOT_REPO` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// `all` or `repo`. Absent keeps old configs compatible: a saved repo is
    /// specific, while a clean config defaults to all repositories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Entries for the repo picker; the active repo is always included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_repos: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_secs: Option<u64>,
    /// `system` | `light` | `dark`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// `authored` | `review` | `all` — the view to open with. `all` (All open)
    /// needs a repository; with all repositories the app opens on `authored`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_reviewers: Vec<String>,
    #[serde(default = "default_true")]
    pub notifications: bool,
    #[serde(default = "default_true")]
    pub notification_sound: bool,
    #[serde(default)]
    pub notify_all_needs_action: bool,
    #[serde(default = "default_true")]
    pub dock_badge: bool,
    /// Check GitHub's latest stable release on launch, at most once per day.
    #[serde(default = "default_true")]
    pub automatic_update_checks: bool,
    /// Days a PR may wait for a reviewer before it counts as stale
    /// (`is:stale`, `--stale`); at least 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_after_days: Option<u64>,
    /// Authors whose PRs count as agent-authored on top of GitHub's `Bot`
    /// accounts (`is:agent`, `--agent`): logins or `*` patterns, ignoring case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_authors: Vec<String>,
    /// The order sections come in, in every view, as their JSON keys
    /// (`["available", "await"]`). Sections left out follow in their default
    /// order; empty is the default order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub section_order: Vec<String>,
    /// Where Details opens: `auto` (the default: on the right when the window
    /// is wide enough, otherwise at the bottom), `bottom` or `right`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_position: Option<String>,
    /// The diff reader's layout on this device: `unified` (the default) or
    /// `split`. Written when you choose one; changing width never does.
    /// Read as any value, as `reader_syntax` (review b8ef629 #4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_layout: Option<toml::Value>,
    /// `reader_syntax = false` draws the diff reader's code without syntax
    /// colouring; on is the default. Read as any value, so a wrong type
    /// falls back to the default and is named instead of losing the file
    /// (Q7).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_syntax: Option<toml::Value>,
    /// `reader_resolved = true` lists resolved review threads when a
    /// reader opens; off is the default. Any value, as `reader_syntax`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_resolved: Option<toml::Value>,
    /// How review comments start in the diff reader: `expanded` (the
    /// default), `collapsed` (one line each) or `hidden` (in the Threads
    /// list only). Any value, as `reader_syntax`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_comments: Option<toml::Value>,
    /// The diff reader's code colours: `app` (the default: the chosen
    /// colour set's own) or `review` (a reader-only palette that follows
    /// light and dark). The board and theme files are never changed.
    /// Any value, as `reader_syntax`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_colors: Option<toml::Value>,
    /// `colors`: `classic` (the default), `studio`, `mineral`, or the name
    /// of a theme in the `themes/` folder beside this file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<String>,
    /// `skin`: how the elements are drawn, `classic` (the default) or
    /// `glacier`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    // TOML requires plain keys before tables, so these come last.
    /// `[repo_reviewers]`: suggestions per owner (`"acme"`) or repository
    /// (`"acme/api"`), used before `default_reviewers`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repo_reviewers: BTreeMap<String, Vec<String>>,
    /// `[collapsed_sections]`: per view (`my_prs`, `involving_me`, `review`,
    /// `all_open`), the section keys shown collapsed. A view left out has
    /// only Snoozed collapsed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub collapsed_sections: BTreeMap<String, Vec<String>>,
    /// `[sort]`: per view (the `[collapsed_sections]` names), the order
    /// inside each section: `updated`, or `smallest` in `review`. A view
    /// left out lists the longest wait first (`wait`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sort: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_link: Option<IssueLinkSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSection>,
    /// `[auth]`: which GitHub host to talk to and how to sign in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthSection>,
    /// `[[saved_filters]]`: up to three searches kept as buttons, each a
    /// table with `name` and `query` (the search grammar's text), in the
    /// order the buttons show. Read as any value, so a mistake here is
    /// reported and skipped instead of making the whole file unreadable;
    /// see [`saved_filters`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_filters: Option<toml::Value>,
}

fn default_true() -> bool {
    true
}

impl Default for FileConfig {
    fn default() -> Self {
        Self {
            repo: None,
            scope: None,
            repos: Vec::new(),
            pinned_repos: Vec::new(),
            refresh_secs: None,
            theme: None,
            view: None,
            default_reviewers: Vec::new(),
            repo_reviewers: BTreeMap::new(),
            collapsed_sections: BTreeMap::new(),
            sort: BTreeMap::new(),
            issue_link: None,
            window: None,
            notifications: true,
            notification_sound: true,
            notify_all_needs_action: false,
            dock_badge: true,
            automatic_update_checks: true,
            stale_after_days: None,
            agent_authors: Vec::new(),
            section_order: Vec::new(),
            details_position: None,
            reader_layout: None,
            reader_syntax: None,
            reader_resolved: None,
            reader_comments: None,
            reader_colors: None,
            colors: None,
            skin: None,
            auth: None,
            saved_filters: None,
        }
    }
}

/// `[auth]` in the config file. Absent means github.com in `auto` mode, whose
/// order is `session::sign_in_used`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AuthSection {
    /// Experimental providers are configured here, not offered at sign-in.
    pub provider: Option<String>,
    /// `github.com`, or a GitHub Enterprise Server hostname.
    pub host: Option<String>,
    /// The OAuth client ID for this host. Public by design — the device flow
    /// has no client secret. GHES instances need their own registration.
    pub client_id: Option<String>,
    /// `auto` | `gh` | `device` | `token`.
    pub mode: Option<String>,
    /// `auto` | `keychain` | `file`.
    pub store: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WindowSection {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IssueLinkSection {
    pub pattern: String,
    pub url_template: String,
}

pub fn config_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("prmarmot")
        .join("config.toml")
}

/// The config file as parsed. A missing file is the clean default; an
/// unreadable or invalid one is an error so each front end can say so.
pub fn try_load() -> Result<FileConfig, String> {
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileConfig::default()),
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    parse_file(&text, &path)
}

fn parse_file(text: &str, path: &std::path::Path) -> Result<FileConfig, String> {
    toml::from_str(text).map_err(|e| format!("ignoring invalid {}: {e}", path.display()))
}

/// Missing file → defaults; unparseable file → defaults with a warning
/// (a typo in the config must never make the app unlaunchable).
pub fn load() -> FileConfig {
    load_reporting().0
}

/// `load`, also returning the warning so the app can show it: a launch from
/// Finder or Spotlight has nowhere to print stderr.
pub fn load_reporting() -> (FileConfig, Option<String>) {
    match try_load() {
        Ok(file) => (file, None),
        Err(warning) => {
            eprintln!("prmarmot: {warning}");
            (FileConfig::default(), Some(warning))
        }
    }
}

pub const MAX_PINNED_REPOS: usize = 12;

pub fn normalized_pins(repos: &[String]) -> Vec<String> {
    let mut pins: Vec<String> = Vec::new();
    for repo in repos {
        let repo = repo.trim();
        if !repo.is_empty() && !pins.iter().any(|pin| pin.eq_ignore_ascii_case(repo)) {
            pins.push(repo.to_owned());
            if pins.len() == MAX_PINNED_REPOS {
                break;
            }
        }
    }
    pins
}

/// The `PRMARMOT_*` variables that override config.toml, read in one place so
/// the app, its Settings screen and the CLI agree on each name and how its
/// value is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvOverrides {
    /// `PRMARMOT_REPO`: one repository, ahead of the file's scope.
    pub repo: Option<String>,
    /// `PRMARMOT_SCOPE`: `all` or `repo`.
    pub scope: Option<String>,
    /// `PRMARMOT_DEFAULT_REVIEWERS`, comma-separated; never empty.
    pub reviewers: Option<String>,
    /// `PRMARMOT_REFRESH_SECS`, when it is a number.
    pub refresh_secs: Option<u64>,
    /// `PRMARMOT_THEME`: `light`, `dark`, or anything else for the system's.
    pub theme: Option<String>,
    /// `PRMARMOT_ISSUE_PATTERN` and `PRMARMOT_ISSUE_URL_TEMPLATE`, only as a
    /// pair.
    pub issue_link: Option<(String, String)>,
}

impl EnvOverrides {
    pub fn current() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self {
            repo: var("PRMARMOT_REPO"),
            scope: var("PRMARMOT_SCOPE"),
            reviewers: var("PRMARMOT_DEFAULT_REVIEWERS").filter(|value| !value.is_empty()),
            refresh_secs: var("PRMARMOT_REFRESH_SECS").and_then(|value| value.parse().ok()),
            theme: var("PRMARMOT_THEME"),
            issue_link: var("PRMARMOT_ISSUE_PATTERN").zip(var("PRMARMOT_ISSUE_URL_TEMPLATE")),
        }
    }
}

pub fn resolve_scope(
    cli: Option<BoardScope>,
    env_repo: Option<String>,
    env_scope: Option<&str>,
    file: &FileConfig,
) -> BoardScope {
    if let Some(scope) = cli {
        return scope;
    }
    if let Some(repo) = env_repo.filter(|repo| !repo.trim().is_empty()) {
        return BoardScope::Repository(repo);
    }
    if env_scope.is_some_and(|scope| scope.eq_ignore_ascii_case("all")) {
        return BoardScope::AllRepositories;
    }
    if env_scope.is_some_and(|scope| scope.eq_ignore_ascii_case("repo")) {
        if let Some(repo) = file.repo.clone().filter(|repo| !repo.trim().is_empty()) {
            return BoardScope::Repository(repo);
        }
    }
    match file.scope.as_deref() {
        Some(scope) if scope.eq_ignore_ascii_case("all") => BoardScope::AllRepositories,
        Some(scope) if scope.eq_ignore_ascii_case("repo") => file
            .repo
            .clone()
            .filter(|repo| !repo.trim().is_empty())
            .map(BoardScope::Repository)
            .unwrap_or(BoardScope::AllRepositories),
        _ => file
            .repo
            .clone()
            .filter(|repo| !repo.trim().is_empty())
            .map(BoardScope::Repository)
            .unwrap_or(BoardScope::AllRepositories),
    }
}

/// Board rules from the file, overridden by `PRMARMOT_DEFAULT_REVIEWERS` (the
/// fallback list only; `[repo_reviewers]` still applies) and
/// `PRMARMOT_ISSUE_PATTERN` + `PRMARMOT_ISSUE_URL_TEMPLATE`. An invalid issue
/// pattern or `[repo_reviewers]` key is dropped and described in the returned
/// warning.
pub fn board_config(file: &FileConfig) -> (BoardConfig, Option<String>) {
    let mut warnings = Vec::new();
    let config = board_rules(file, &EnvOverrides::current(), &mut warnings);
    let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
    (config, warning)
}

/// Each value the settings ignore, one line apiece: the board rules' (an
/// issue-link pattern, `[repo_reviewers]` keys, `stale_after_days = 0`),
/// `section_order` entries, and the sign-in's (`[auth] mode` and `store`
/// words), from the file or the environment. The app lists them in a banner,
/// since a launch from Finder or Spotlight never shows stderr.
pub fn ignored_values(file: &FileConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    board_rules(file, &EnvOverrides::current(), &mut warnings);
    warnings.extend(SectionOrder::from_keys(&file.section_order).1);
    collapsed_section_warnings(file, &mut warnings);
    sort_warnings(file, &mut warnings);
    warnings.extend(details_position_warning(file));
    warnings.extend(reader_bool_warning("reader_syntax", &file.reader_syntax));
    warnings.extend(reader_bool_warning(
        "reader_resolved",
        &file.reader_resolved,
    ));
    warnings.extend(reader_comments_warning(file));
    warnings.extend(reader_layout_warning(file));
    warnings.extend(reader_colors_warning(file));
    warnings.extend(diff_scheme_warnings(file));
    warnings.extend(look_warnings(file));
    auth_settings(file, None, None, &mut warnings);
    warnings.extend(saved_filters_read(file).1);
    warnings
}

/// The saved filters the file holds, in order; what could not be used is in
/// [`ignored_values`].
pub fn saved_filters(file: &FileConfig) -> Vec<prmarmot_core::saved_filter::SavedFilter> {
    saved_filters_read(file).0
}

fn saved_filters_read(
    file: &FileConfig,
) -> (Vec<prmarmot_core::saved_filter::SavedFilter>, Vec<String>) {
    use prmarmot_core::saved_filter::{from_entries, NOT_A_LIST_WARNING};
    let Some(value) = &file.saved_filters else {
        return (Vec::new(), Vec::new());
    };
    let Some(entries) = value.as_array() else {
        return (Vec::new(), vec![NOT_A_LIST_WARNING.to_owned()]);
    };
    // Bounded: a file with thousands of entries is read, and reported on,
    // only this far.
    let field = |table: &toml::Table, key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    from_entries(
        entries
            .iter()
            .take(MAX_SAVED_FILTER_ENTRIES)
            .map(|entry| {
                entry
                    .as_table()
                    .map(|table| (field(table, "name"), field(table, "query")))
            })
            .collect(),
    )
}

/// Entries of `[[saved_filters]]` looked at; more are not read or reported.
const MAX_SAVED_FILTER_ENTRIES: usize = 20;

/// The section order the file asks for, whatever of it could be used; what
/// could not is in [`ignored_values`].
pub fn section_order(file: &FileConfig) -> SectionOrder {
    SectionOrder::from_keys(&file.section_order).0
}

/// Where the Details panel opens (`details_position`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DetailsPosition {
    /// On the right when the window is wide enough, otherwise at the bottom.
    #[default]
    Auto,
    Bottom,
    Right,
}

impl DetailsPosition {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Bottom, Self::Right];

    /// The `details_position` value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bottom => "bottom",
            Self::Right => "right",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|position| position.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// Where the file says Details opens; an unknown value is `auto`, and
/// [`ignored_values`] names it.
/// `reader_layout = "split"`: whether the reader starts in Split. Anything
/// else is Unified, the default (spec R6).
pub fn reader_split(file: &FileConfig) -> bool {
    text(&file.reader_layout).is_some_and(|layout| layout.trim().eq_ignore_ascii_case("split"))
}

/// `reader_syntax`: syntax colouring in the diff reader, on unless off.
pub fn reader_syntax(file: &FileConfig) -> bool {
    file.reader_syntax
        .as_ref()
        .and_then(toml::Value::as_bool)
        .unwrap_or(true)
}

/// `reader_resolved`: whether a reader opens listing resolved threads.
pub fn reader_resolved(file: &FileConfig) -> bool {
    file.reader_resolved
        .as_ref()
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

/// How review comments start in each diff reader visit (`reader_comments`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReaderComments {
    #[default]
    Expanded,
    Collapsed,
    Hidden,
}

impl ReaderComments {
    pub const ALL: [Self; 3] = [Self::Expanded, Self::Collapsed, Self::Hidden];

    /// The `reader_comments` value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Expanded => "expanded",
            Self::Collapsed => "collapsed",
            Self::Hidden => "hidden",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// Where the file says comments start; an unknown value is Expanded, and
/// [`ignored_values`] names it.
pub fn reader_comments(file: &FileConfig) -> ReaderComments {
    text(&file.reader_comments)
        .and_then(ReaderComments::from_key)
        .unwrap_or_default()
}

/// The diff reader's code colours (`reader_colors`, hub 1219).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReaderColors {
    /// The colour set's own syntax inks. For the built-in colour sets this
    /// draws exactly as before; a user theme's comment, doc and attribute
    /// inks are now kept where they read at 4.5:1 (review b8ef629 #9).
    #[default]
    App,
    /// The reader's Review scheme.
    Review,
    /// Blue additions, orange deletions.
    BlueOrange,
    /// A scheme file in `themes/diffs`, by its file stem (`user:<stem>`).
    User(String),
}

impl ReaderColors {
    /// The choices that are not files, in Settings order.
    pub const BUILT_IN: [Self; 3] = [Self::App, Self::Review, Self::BlueOrange];

    /// The `reader_colors` value.
    pub fn key(&self) -> String {
        match self {
            Self::App => "app".into(),
            Self::Review => crate::diff_schemes::REVIEW.key.into(),
            Self::BlueOrange => crate::diff_schemes::BLUE_ORANGE.key.into(),
            Self::User(stem) => format!("user:{stem}"),
        }
    }

    /// The built-in scheme it names: `None` for the app's own colours and
    /// for a file, which the scheme listing resolves.
    pub fn built_in(&self) -> Option<&'static crate::diff_schemes::BuiltIn> {
        match self {
            Self::App | Self::User(_) => None,
            Self::Review => Some(&crate::diff_schemes::REVIEW),
            Self::BlueOrange => Some(&crate::diff_schemes::BLUE_ORANGE),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        if let Some((prefix, stem)) = key.split_once(':') {
            let stem = stem.trim();
            // A bare file stem: never a path, a hidden file or empty; the
            // same rule the folder's listing applies.
            let plain = crate::diff_schemes::stem_problem(stem).is_none();
            return (prefix.eq_ignore_ascii_case("user") && plain)
                .then(|| Self::User(stem.to_owned()));
        }
        Self::BUILT_IN
            .into_iter()
            .find(|colors| colors.key().eq_ignore_ascii_case(key))
    }
}

/// The reader's code colours; an unknown value is App, and
/// [`ignored_values`] names it.
pub fn reader_colors(file: &FileConfig) -> ReaderColors {
    text(&file.reader_colors)
        .and_then(ReaderColors::from_key)
        .unwrap_or_default()
}

fn reader_colors_warning(file: &FileConfig) -> Option<String> {
    choice_warning(
        "reader_colors",
        &file.reader_colors,
        |value| ReaderColors::from_key(value).is_some(),
        "app, review, blue-orange or user:<file name>",
    )
}

/// The diff colours folder's problems, and a chosen user scheme that is
/// not there (the reader then uses app colours).
fn diff_scheme_warnings(file: &FileConfig) -> Vec<String> {
    let dir = crate::diff_schemes::schemes_dir();
    diff_scheme_warnings_in(file, crate::diff_schemes::list_schemes_in(&dir), &dir)
}

/// [`diff_scheme_warnings`] over a listing already read from `dir`.
fn diff_scheme_warnings_in(
    file: &FileConfig,
    listing: crate::diff_schemes::SchemeListing,
    dir: &std::path::Path,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let ReaderColors::User(stem) = reader_colors(file) {
        if listing.find(&stem).is_none() {
            warnings.push(format!(
                "ignoring reader_colors = \"user:{stem}\": no {stem}.json in {}; using app colours",
                dir.display()
            ));
        }
    }
    warnings.extend(listing.problems);
    warnings
}

/// A value read as any type: its text, when it is a string.
fn text(value: &Option<toml::Value>) -> Option<&str> {
    value.as_ref().and_then(toml::Value::as_str)
}

/// The ignored-config line for a word setting: a value that is not a
/// string, or one `known` refuses. A wrong type no longer drops the file.
fn choice_warning(
    key: &str,
    value: &Option<toml::Value>,
    known: impl Fn(&str) -> bool,
    choices: &str,
) -> Option<String> {
    let value = value.as_ref()?;
    match value.as_str() {
        Some(word) if known(word) => None,
        Some(word) => Some(format!("ignoring {key} = {word:?}: use {choices}")),
        None => Some(format!(
            "ignoring {key} = {}: use {choices}",
            one_line(value)
        )),
    }
}

fn reader_bool_warning(key: &str, value: &Option<toml::Value>) -> Option<String> {
    let value = value.as_ref().filter(|v| !v.is_bool())?;
    Some(format!(
        "ignoring {key} = {}: use true or false",
        one_line(value)
    ))
}

/// A value as the banner names it: on one line, a string escaped and cut
/// short, a list or table by kind only.
fn one_line(value: &toml::Value) -> String {
    const MAX_CHARS: usize = 24;
    match value {
        toml::Value::String(text) => {
            let cut: String = text.chars().take(MAX_CHARS).collect();
            let more = if cut.len() < text.len() { "…" } else { "" };
            format!("{cut:?}{more}")
        }
        toml::Value::Array(_) => "a list".into(),
        toml::Value::Table(_) => "a table".into(),
        other => other.to_string(),
    }
}

fn reader_comments_warning(file: &FileConfig) -> Option<String> {
    choice_warning(
        "reader_comments",
        &file.reader_comments,
        |value| ReaderComments::from_key(value).is_some(),
        "expanded, collapsed or hidden",
    )
}

/// Any string is a layout (anything but `split` is Unified, R6); only a
/// value of another type is named.
fn reader_layout_warning(file: &FileConfig) -> Option<String> {
    choice_warning(
        "reader_layout",
        &file.reader_layout,
        |_| true,
        "unified or split",
    )
}

pub fn details_position(file: &FileConfig) -> DetailsPosition {
    file.details_position
        .as_deref()
        .and_then(DetailsPosition::from_key)
        .unwrap_or_default()
}

fn details_position_warning(file: &FileConfig) -> Option<String> {
    let value = file.details_position.as_deref()?;
    DetailsPosition::from_key(value)
        .is_none()
        .then(|| format!("ignoring details_position = {value:?}: use auto, bottom or right"))
}

/// How the elements are drawn (`skin`): today's look, or Glacier's inset
/// sheet, section rails and status capsules. The colours are a separate
/// choice ([`Colors`]); either skin draws with any of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Skin {
    #[default]
    Classic,
    Glacier,
}

impl Skin {
    pub const ALL: [Self; 2] = [Self::Classic, Self::Glacier];

    /// The `skin` value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Glacier => "glacier",
        }
    }

    /// The name Settings shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Glacier => "Glacier",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|skin| skin.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// The skin the file asks for; an unknown value is Classic, and
/// [`ignored_values`] names it.
pub fn skin(file: &FileConfig) -> Skin {
    file.skin
        .as_deref()
        .and_then(Skin::from_key)
        .unwrap_or_default()
}

/// The colours the board draws with (`colors`): one of the three built-in
/// sets, each with a light and a dark side, or a theme from the `themes/`
/// folder by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum Colors {
    #[default]
    Classic,
    Studio,
    Mineral,
    /// The name of a theme in [`crate::themes::themes_dir`].
    Custom(String),
}

impl Colors {
    pub const BUILT_IN: [Self; 3] = [Self::Classic, Self::Studio, Self::Mineral];

    /// The `colors` value.
    pub fn key(&self) -> &str {
        match self {
            Self::Classic => "classic",
            Self::Studio => "studio",
            Self::Mineral => "mineral",
            Self::Custom(name) => name,
        }
    }

    /// The name Settings shows.
    pub fn label(&self) -> &str {
        match self {
            Self::Classic => "Classic",
            Self::Studio => "Studio",
            Self::Mineral => "Mineral",
            Self::Custom(name) => name,
        }
    }

    /// A built-in by its key, else the name of a user theme. Empty is Classic.
    pub fn from_key(key: &str) -> Self {
        let key = key.trim();
        Self::BUILT_IN
            .into_iter()
            .find(|colors| colors.key().eq_ignore_ascii_case(key))
            .unwrap_or_else(|| {
                if key.is_empty() {
                    Self::Classic
                } else {
                    Self::Custom(key.to_owned())
                }
            })
    }
}

/// The colours the file asks for. A user theme the folder does not hold is
/// still returned as [`Colors::Custom`]; the app falls back to Classic and
/// [`ignored_values`] names it.
pub fn colors(file: &FileConfig) -> Colors {
    file.colors
        .as_deref()
        .map(Colors::from_key)
        .unwrap_or_default()
}

/// The `skin` and `colors` values the settings ignore: an unknown skin, a
/// theme name not in the folder, and every theme file that could not be read.
fn look_warnings(file: &FileConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(value) = file.skin.as_deref() {
        if Skin::from_key(value).is_none() {
            warnings.push(format!("ignoring skin = {value:?}: use classic or glacier"));
        }
    }
    let listing = crate::themes::list_themes();
    if let Colors::Custom(name) = colors(file) {
        if listing.find(&name).is_none() {
            warnings.push(format!(
                "ignoring colors = {name:?}: use classic, studio, mineral or the name of a theme in {}",
                crate::themes::themes_dir().display()
            ));
        }
    }
    warnings.extend(listing.problems);
    warnings
}

/// The views whose collapsed sections are kept apart, as their
/// `[collapsed_sections]` keys: My PRs and Involving me are both the authored
/// view, of one repository and of all of them.
pub const COLLAPSE_VIEWS: [&str; 4] = ["my_prs", "involving_me", "review", "all_open"];

/// The `[collapsed_sections]` key of the view on screen.
pub fn collapse_view(mode: Mode, all_repos: bool) -> &'static str {
    match (mode, all_repos) {
        (Mode::Authored, false) => "my_prs",
        (Mode::Authored, true) => "involving_me",
        (Mode::Review, _) => "review",
        (Mode::AllOpen, _) => "all_open",
    }
}

/// What a view shows collapsed when the file says nothing about it.
pub const DEFAULT_COLLAPSED: [SectionKind; 1] = [SectionKind::Snoozed];

/// The sections `view` shows collapsed: what the file lists for it, the keys
/// it could use, each once, or [`DEFAULT_COLLAPSED`] when it lists nothing.
pub fn collapsed_sections(file: &FileConfig, view: &str) -> Vec<SectionKind> {
    let Some(keys) = file.collapsed_sections.get(view) else {
        return DEFAULT_COLLAPSED.to_vec();
    };
    let mut kinds = Vec::new();
    for kind in keys.iter().filter_map(|key| collapsible_section(key)) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// The mode a `[collapsed_sections]` / `[sort]` view name shows.
fn view_mode(view: &str) -> Option<Mode> {
    match view {
        "my_prs" | "involving_me" => Some(Mode::Authored),
        "review" => Some(Mode::Review),
        "all_open" => Some(Mode::AllOpen),
        _ => None,
    }
}

/// The order inside each section of `view`: what `[sort]` names for it,
/// when that view offers it, or the longest wait first.
pub fn view_sort(file: &FileConfig, view: &str) -> Sort {
    file.sort
        .get(view)
        .and_then(|word| Sort::from_key(word.trim()))
        .filter(|sort| view_mode(view).is_some_and(|mode| sort.applies_to(mode)))
        .unwrap_or_default()
}

fn sort_warnings(file: &FileConfig, warnings: &mut Vec<String>) {
    for (view, word) in &file.sort {
        let Some(mode) = view_mode(view) else {
            warnings.push(format!(
                "ignoring [sort] {view:?}: use {}",
                COLLAPSE_VIEWS.join(", ")
            ));
            continue;
        };
        match Sort::from_key(word.trim()) {
            Some(sort) if sort.applies_to(mode) => {}
            Some(sort) => warnings.push(format!(
                "ignoring [sort] {view} = {:?}: {} is the review queue's only",
                sort.key(),
                sort.key()
            )),
            None => warnings.push(format!(
                "ignoring [sort] {view} = {word:?}: use wait or updated{}",
                if mode == Mode::Review {
                    ", or smallest"
                } else {
                    ""
                }
            )),
        }
    }
}

fn collapsed_section_warnings(file: &FileConfig, warnings: &mut Vec<String>) {
    for (view, keys) in &file.collapsed_sections {
        if !COLLAPSE_VIEWS.contains(&view.as_str()) {
            warnings.push(format!(
                "ignoring [collapsed_sections] {view:?}: use {}",
                COLLAPSE_VIEWS.join(", ")
            ));
            continue;
        }
        for key in keys {
            if collapsible_section(key).is_none() {
                warnings.push(format!(
                    "ignoring [collapsed_sections] {view} entry {key:?}: use {}",
                    COLLAPSIBLE_SECTIONS.map(|kind| kind.key()).join(", ")
                ));
            }
        }
    }
}

fn board_rules(file: &FileConfig, env: &EnvOverrides, warnings: &mut Vec<String>) -> BoardConfig {
    let mut config = BoardConfig::default();
    if !file.default_reviewers.is_empty() {
        config.default_reviewers = file.default_reviewers.clone();
    }
    config.repo_reviewers = repo_reviewers(file, warnings);
    match file.stale_after_days {
        Some(0) => warnings.push("ignoring stale_after_days = 0: use 1 or more".into()),
        Some(days) => config.stale_after_days = days,
        None => {}
    }
    config.agent_authors = file
        .agent_authors
        .iter()
        .map(|author| author.trim().to_owned())
        .filter(|author| !author.is_empty())
        .collect();
    if let Some(reviewers) = &env.reviewers {
        config.default_reviewers = reviewers.split(',').map(|s| s.trim().to_string()).collect();
    }
    let issue_rule = env.issue_link.clone().or_else(|| {
        file.issue_link
            .as_ref()
            .map(|l| (l.pattern.clone(), l.url_template.clone()))
    });
    if let Some((pattern, template)) = issue_rule {
        match IssueLinkRule::new(&pattern, &template) {
            Ok(rule) => config.issue_link = Some(rule),
            Err(e) => warnings.push(pattern_warning(&pattern, &e.to_string())),
        }
    }
    config
}

/// `ignoring bad issue-link pattern "DEMO-(": unclosed group`, and when the
/// regex engine explains over several lines (pointing at the spot), that
/// explanation after it: the first line is what the app's banner shows.
fn pattern_warning(pattern: &str, error: &str) -> String {
    let reason = prmarmot_core::board::pattern_reason(error);
    let first = format!("ignoring bad issue-link pattern {pattern:?}: {reason}");
    if error.trim().contains('\n') {
        format!("{first}\n{error}")
    } else {
        first
    }
}

/// `[repo_reviewers]` with keys lowercased and checked to be `owner` or
/// `owner/name`, and blank usernames dropped.
fn repo_reviewers(file: &FileConfig, warnings: &mut Vec<String>) -> BTreeMap<String, Vec<String>> {
    let mut resolved = BTreeMap::new();
    let gitlab = file.provider() == ProviderKind::Gitlab;
    for (key, reviewers) in &file.repo_reviewers {
        let key = key.trim().to_ascii_lowercase();
        let segments: Vec<&str> = key.split('/').collect();
        let valid = if gitlab {
            prmarmot_core::gitlab::valid_group_path(&key)
        } else {
            segments.len() <= 2
                && segments
                    .iter()
                    .all(|segment| !segment.is_empty() && !segment.contains(char::is_whitespace))
        };
        if !valid {
            warnings.push(format!(
                "ignoring [repo_reviewers] key {key:?}: use \"owner\" or \"owner/name\""
            ));
            continue;
        }
        let reviewers = reviewers
            .iter()
            .map(|reviewer| reviewer.trim().to_owned())
            .filter(|reviewer| !reviewer.is_empty())
            .collect();
        resolved.insert(key, reviewers);
    }
    resolved
}

/// Refresh interval: `PRMARMOT_REFRESH_SECS` > config file > default, always
/// clamped to the hard floor.
pub fn refresh_interval(config_secs: Option<u64>) -> Duration {
    let secs = EnvOverrides::current()
        .refresh_secs
        .or(config_secs)
        .unwrap_or(DEFAULT_REFRESH_SECS)
        .max(MIN_REFRESH_SECS);
    Duration::from_secs(secs)
}

/// How PR Marmot gets a GitHub token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuthMode {
    /// A token this machine stored, else the `gh` CLI. The default, and what
    /// every existing install keeps doing until someone signs in directly.
    #[default]
    Auto,
    /// The `gh` CLI owns authentication (the original behaviour).
    Gh,
    /// Use the GitLab CLI's login for the selected GitLab host.
    Glab,
    /// A device-flow token stored by `prmarmot-cli auth login`.
    Device,
    /// A pasted personal access token: `PRMARMOT_TOKEN`, else the stored one.
    Token,
}

impl AuthMode {
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "gh" | "cli" => Some(Self::Gh),
            "glab" => Some(Self::Glab),
            "device" | "oauth" => Some(Self::Device),
            "token" | "pat" => Some(Self::Token),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gh => "gh",
            Self::Glab => "glab",
            Self::Device => "device",
            Self::Token => "token",
        }
    }
}

/// Everything needed to obtain a token, resolved across CLI, environment and
/// config file. Unknown words in the file or the environment are reported and
/// then ignored — a typo must never make the app unlaunchable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProviderKind {
    #[default]
    Github,
    Gitlab,
    Pushin,
    /// Fail closed: a misspelling must not send a token to another provider.
    Unsupported,
}

impl ProviderKind {
    /// The configured name for messages before a session can be opened.
    pub fn display_name(self) -> &'static str {
        use prmarmot_core::provider::{GITHUB_NAME, GITLAB_NAME, PUSHIN_NAME};
        match self {
            Self::Github => GITHUB_NAME,
            Self::Gitlab => GITLAB_NAME,
            Self::Pushin => PUSHIN_NAME,
            Self::Unsupported => "the configured provider",
        }
    }

    pub fn noun(self) -> prmarmot_core::provider::RequestNoun {
        use prmarmot_core::provider::RequestNoun;
        match self {
            Self::Gitlab => RequestNoun::Merge,
            _ => RequestNoun::Pull,
        }
    }

    pub fn token_env(self) -> &'static str {
        match self {
            Self::Gitlab => "PRMARMOT_GITLAB_TOKEN",
            Self::Pushin => "PRMARMOT_PUSHIN_TOKEN",
            _ => "PRMARMOT_TOKEN",
        }
    }

    pub fn auth_mode_choices(self) -> &'static str {
        match self {
            Self::Gitlab => "auto, glab, or token",
            Self::Pushin => "auto or token",
            _ => "auto, gh, device, or token",
        }
    }

    /// Preserve existing GitHub cache paths. GitLab state must not be shared
    /// even when an installation uses the same host and account name.
    pub fn state_host(self, host: &str) -> String {
        if self == Self::Gitlab {
            format!("gitlab/{host}")
        } else {
            host.to_owned()
        }
    }

    /// The host links and references name, from a state key made by
    /// [`Self::state_host`]: GitLab's `gitlab/` keeps its state apart, and
    /// is never part of a web address.
    pub fn web_host(state_host: &str) -> &str {
        state_host.strip_prefix("gitlab/").unwrap_or(state_host)
    }

    pub fn pr_url(self, host: &str, repo: &str, number: u64) -> String {
        let path = if self == Self::Gitlab {
            "-/merge_requests"
        } else {
            "pull"
        };
        format!("https://{host}/{repo}/{path}/{number}")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AuthSettings {
    pub provider: ProviderKind,
    pub host: String,
    pub client_id: String,
    pub mode: AuthMode,
    pub store: crate::auth::StoreKind,
    /// `PRMARMOT_TOKEN`, when set: a token passed in for this run only and
    /// never written to the store.
    pub inline_token: Option<String>,
}

/// `Debug` says whether a token was passed in, never what it is.
impl std::fmt::Debug for AuthSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthSettings")
            .field("provider", &self.provider)
            .field("host", &self.host)
            .field("client_id", &self.client_id)
            .field("mode", &self.mode)
            .field("store", &self.store)
            .field(
                "inline_token",
                &self
                    .inline_token
                    .as_ref()
                    .map(|_| prmarmot_core::github::device_flow::REDACTED),
            )
            .finish()
    }
}

impl AuthSettings {
    /// Keep credentials from different providers apart even on one host.
    pub fn token_namespace(&self) -> String {
        match self.provider {
            ProviderKind::Github => self.host.clone(),
            // '/' cannot occur in a canonical GitHub host, even with a port.
            ProviderKind::Gitlab => self.provider.state_host(&self.host),
            ProviderKind::Pushin => format!("pushin:{}", self.host),
            ProviderKind::Unsupported => "unsupported".into(),
        }
    }

    /// True while the GitHub App has not been registered, so the device flow
    /// cannot work and callers should steer the user to the token path.
    pub fn client_id_is_placeholder(&self) -> bool {
        prmarmot_core::github::device_flow::is_placeholder_client_id(&self.client_id)
    }

    /// The same settings for another host, as the sign-in screen's Enterprise
    /// field needs. A client ID that came with the old host (PR Marmot's own,
    /// or none) follows the new host; one the user configured is kept.
    pub fn for_host(&self, host: &str) -> AuthSettings {
        use prmarmot_core::github::device_flow::{default_client_id, PLACEHOLDER_CLIENT_ID};
        if self.provider == ProviderKind::Gitlab {
            let host = gitlab_host(host);
            return AuthSettings {
                inline_token: (host == self.host)
                    .then(|| self.inline_token.clone())
                    .flatten(),
                host,
                ..self.clone()
            };
        }
        let host = prmarmot_core::github::normalize_host(host);
        let inherited = self.client_id_is_placeholder()
            || default_client_id(&self.host) == Some(self.client_id.as_str());
        let client_id = if inherited {
            default_client_id(&host)
                .unwrap_or(PLACEHOLDER_CLIENT_ID)
                .to_owned()
        } else {
            self.client_id.clone()
        };
        AuthSettings {
            host,
            client_id,
            ..self.clone()
        }
    }
}

// Preserve the actual host (including an api. subdomain). Leave malformed
// names intact for the transport to reject, never strip userinfo or a path.
fn gitlab_host(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    lower
        .strip_prefix("https://")
        .unwrap_or(&lower)
        .trim_end_matches('/')
        .into()
}

/// Resolve `[auth]`. `cli_host` and `cli_mode` come from flags and win;
/// then the environment; then the file.
pub fn auth_settings(
    file: &FileConfig,
    cli_host: Option<&str>,
    cli_mode: Option<AuthMode>,
    warnings: &mut Vec<String>,
) -> AuthSettings {
    let section = file.auth.clone().unwrap_or_default();
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let provider = file.provider();
    if provider == ProviderKind::Unsupported {
        warnings.push("unsupported [auth] provider; sign-in is disabled".into());
    }
    let configured_host = env("PRMARMOT_HOST")
        // GH_HOST is what `gh` itself reads; honouring it keeps one setting
        // for both front doors.
        .or_else(|| {
            (provider == ProviderKind::Github)
                .then(|| env("GH_HOST"))
                .flatten()
        })
        .or_else(|| section.host.clone())
        .unwrap_or_else(|| {
            match provider {
                ProviderKind::Pushin => "pushin.eu",
                ProviderKind::Gitlab => "gitlab.com",
                _ => "github.com",
            }
            .into()
        });
    let host = cli_host
        .filter(|host| !host.trim().is_empty())
        .unwrap_or(&configured_host);
    let client_id = env("PRMARMOT_CLIENT_ID")
        .or_else(|| section.client_id.clone())
        .filter(|id| !id.trim().is_empty())
        // github.com uses PR Marmot's own registration unless the file names
        // another; a GHES host has to bring its own.
        .or_else(|| prmarmot_core::github::device_flow::default_client_id(host).map(str::to_owned))
        .unwrap_or_else(|| prmarmot_core::github::device_flow::PLACEHOLDER_CLIENT_ID.to_owned());
    let word_mode = |word: Option<String>, source: &str, warnings: &mut Vec<String>| {
        word.and_then(|word| match AuthMode::parse(&word) {
            Some(mode) => Some(mode),
            None => {
                warnings.push(format!(
                    "ignoring {source} {word:?}: use {}",
                    provider.auth_mode_choices()
                ));
                None
            }
        })
    };
    let mode = cli_mode
        .or_else(|| word_mode(env("PRMARMOT_AUTH"), "PRMARMOT_AUTH", warnings))
        .or_else(|| word_mode(section.mode.clone(), "[auth] mode", warnings))
        .unwrap_or_default();
    let store = section
        .store
        .clone()
        .and_then(|word| match crate::auth::StoreKind::parse(&word) {
            Some(kind) => Some(kind),
            None => {
                warnings.push(format!(
                    "ignoring [auth] store {word:?}: use auto, keychain, or file"
                ));
                None
            }
        })
        .unwrap_or_default();
    let inline_token = match provider {
        ProviderKind::Gitlab if gitlab_host(host) != gitlab_host(&configured_host) => None,
        ProviderKind::Unsupported => None,
        _ => env(provider.token_env()),
    };
    AuthSettings {
        provider,
        host: if provider == ProviderKind::Gitlab {
            gitlab_host(host)
        } else {
            prmarmot_core::github::normalize_host(host)
        },
        client_id,
        mode,
        store,
        inline_token,
    }
}

/// `$XDG_STATE_HOME/prmarmot` (default `~/.local/state/prmarmot`).
pub fn state_root() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| dirs::home_dir().map(|home| home.join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("prmarmot")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review nit (11fc2f9): a reader_* warning stays one line in the
    /// banner, whatever the file holds.
    #[test]
    fn a_reader_bool_warning_is_one_line() {
        for text in [
            "reader_syntax = \"\"\"on\nplease\"\"\"",
            "reader_syntax = [1, 2]",
            "reader_syntax = { a = 1, b = \"x\" }",
            "reader_syntax = \"yes\"",
        ] {
            let file: FileConfig = toml::from_str(text).unwrap();
            let warning = reader_bool_warning("reader_syntax", &file.reader_syntax).unwrap();
            assert!(!warning.contains('\n'), "{text}: {warning:?}");
            assert!(warning.chars().count() <= 80, "{text}: {warning:?}");
        }
    }

    #[test]
    fn every_ignored_value_is_its_own_line() {
        let file: FileConfig = toml::from_str(
            r#"
            stale_after_days = 0
            section_order = ["available", "later"]
            [repo_reviewers]
            "a/b/c" = ["nope"]
            [issue_link]
            pattern = "DEMO-("
            url_template = "https://example.com/{id}"
            [auth]
            mode = "sometimes"
            store = "drawer"
            "#,
        )
        .unwrap();
        let lines = ignored_values(&file);
        for expected in [
            "ignoring [repo_reviewers] key \"a/b/c\"",
            "ignoring stale_after_days = 0",
            "ignoring section_order entry \"later\": use approved",
            // The reason is the regex engine's words, and the iOS build uses
            // a smaller engine that phrases it differently.
            "ignoring bad issue-link pattern \"DEMO-(\": ",
            "ignoring [auth] mode \"sometimes\": use auto",
            "ignoring [auth] store \"drawer\"",
        ] {
            assert!(
                lines.iter().any(|line| line.starts_with(expected)),
                "{expected} missing from {lines:#?}"
            );
        }
        assert_eq!(lines.len(), 6, "one line each, not joined: {lines:#?}");
        assert!(ignored_values(&FileConfig::default()).is_empty());
    }

    #[test]
    fn details_position_reads_its_three_words_and_names_anything_else() {
        assert_eq!(
            details_position(&FileConfig::default()),
            DetailsPosition::Auto
        );
        let right: FileConfig = toml::from_str("details_position = \"Right\"").unwrap();
        assert_eq!(details_position(&right), DetailsPosition::Right);
        assert!(ignored_values(&right).is_empty());
        let side: FileConfig = toml::from_str("details_position = \"side\"").unwrap();
        assert_eq!(details_position(&side), DetailsPosition::Auto);
        assert_eq!(
            ignored_values(&side),
            ["ignoring details_position = \"side\": use auto, bottom or right"]
        );
    }

    /// Q7: a wrongly typed reader key falls back to its default and the
    /// banner names it; the rest of the file is kept.
    #[test]
    fn a_wrongly_typed_reader_key_keeps_the_rest_of_the_file() {
        let odd: FileConfig =
            toml::from_str("repo = \"tools/demo\"\nreader_syntax = \"off\"\nreader_resolved = 1\n")
                .unwrap();
        assert_eq!(odd.repo.as_deref(), Some("tools/demo"));
        assert!(reader_syntax(&odd), "default: on");
        assert!(!reader_resolved(&odd), "default: off");
        assert_eq!(
            ignored_values(&odd),
            [
                "ignoring reader_syntax = \"off\": use true or false",
                "ignoring reader_resolved = 1: use true or false",
            ]
        );
    }

    #[test]
    fn the_reader_section_reads_its_keys_with_their_defaults() {
        let none = FileConfig::default();
        assert!(reader_syntax(&none), "colouring is on by default");
        assert!(!reader_resolved(&none));
        assert_eq!(reader_comments(&none), ReaderComments::Expanded);
        let set: FileConfig = toml::from_str(
            "reader_syntax = false\nreader_resolved = true\nreader_comments = \"Collapsed\"\n",
        )
        .unwrap();
        assert!(!reader_syntax(&set));
        assert!(reader_resolved(&set));
        assert_eq!(reader_comments(&set), ReaderComments::Collapsed);
        assert!(ignored_values(&set).is_empty());
        let odd: FileConfig = toml::from_str("reader_comments = \"folded\"").unwrap();
        assert_eq!(reader_comments(&odd), ReaderComments::Expanded);
        assert_eq!(
            ignored_values(&odd),
            ["ignoring reader_comments = \"folded\": use expanded, collapsed or hidden"]
        );
    }

    /// Review b8ef629 #4: a reader value of the wrong type is named and
    /// falls back to its default; the rest of the file still applies.
    #[test]
    fn a_wrongly_typed_reader_value_keeps_the_rest_of_the_file() {
        let file: FileConfig = toml::from_str(
            "repo = \"o/r\"\nreader_colors = true\nreader_comments = 1\nreader_layout = [\"split\"]\n",
        )
        .expect("the file still parses");
        assert_eq!(file.repo.as_deref(), Some("o/r"));
        assert_eq!(reader_colors(&file), ReaderColors::App);
        assert_eq!(reader_comments(&file), ReaderComments::Expanded);
        assert!(!reader_split(&file));
        let ignored = ignored_values(&file);
        for key in ["reader_colors", "reader_comments", "reader_layout"] {
            assert!(
                ignored
                    .iter()
                    .any(|line| line.starts_with(&format!("ignoring {key} = "))),
                "{key} named: {ignored:?}"
            );
        }
        // Strings read as before.
        let file: FileConfig = toml::from_str(
            "reader_colors = \"Review\"\nreader_comments = \"hidden\"\nreader_layout = \"Split\"",
        )
        .unwrap();
        assert_eq!(reader_colors(&file), ReaderColors::Review);
        assert_eq!(reader_comments(&file), ReaderComments::Hidden);
        assert!(reader_split(&file));
        assert!(ignored_values(&file).is_empty());
    }

    /// Hub 1223 #2: `user:<file stem>` names a scheme file; a stem that is
    /// empty, too long or a path is App with the ignored-config line, and
    /// the rest of the file still reads.
    #[test]
    fn a_user_scheme_is_named_by_its_file_stem() {
        let read = |value: &str| {
            let file: FileConfig =
                toml::from_str(&format!("repo = \"o/r\"\nreader_colors = {value:?}")).unwrap();
            (
                reader_colors(&file),
                reader_colors_warning(&file),
                file.repo,
            )
        };
        let (colors, ignored, repo) = read("user:sea-glass");
        assert_eq!(colors, ReaderColors::User("sea-glass".into()));
        assert_eq!(colors.key(), "user:sea-glass");
        assert!(ignored.is_none(), "{ignored:?}");
        assert_eq!(repo.as_deref(), Some("o/r"));
        // A well-formed name whose file is not there: app colours, said once.
        let file: FileConfig = toml::from_str("reader_colors = \"user:sea-glass\"").unwrap();
        let dir = std::path::Path::new("/nowhere/diffs");
        let missing = diff_scheme_warnings_in(&file, Default::default(), dir);
        assert_eq!(
            missing,
            ["ignoring reader_colors = \"user:sea-glass\": no sea-glass.json in /nowhere/diffs; using app colours"]
        );
        assert_eq!(
            read(" User:Sea Glass ").0,
            ReaderColors::User("Sea Glass".into())
        );
        // Review 0c5ed7a: the prefix in any case; a stem may hold a colon.
        assert_eq!(read("USER:sea").0, ReaderColors::User("sea".into()));
        assert_eq!(read("user:a:b").0, ReaderColors::User("a:b".into()));
        let long = format!(
            "user:{}",
            "s".repeat(crate::diff_schemes::MAX_NAME_CHARS + 1)
        );
        for bad in [
            "user:",
            "user:  ",
            "user:../x",
            "user:a/b",
            "user:a\\b",
            "user:.hidden",
            long.as_str(),
        ] {
            let (colors, ignored, repo) = read(bad);
            assert_eq!(colors, ReaderColors::App, "{bad}");
            assert!(
                ignored
                    .iter()
                    .any(|line| line.starts_with("ignoring reader_colors = ")),
                "{bad}: {ignored:?}"
            );
            assert_eq!(repo.as_deref(), Some("o/r"));
        }
    }

    #[test]
    fn reader_colors_are_the_apps_unless_review_is_chosen() {
        assert_eq!(reader_colors(&FileConfig::default()), ReaderColors::App);
        let review: FileConfig = toml::from_str("reader_colors = \"Review\"").unwrap();
        assert_eq!(reader_colors(&review), ReaderColors::Review);
        assert!(ignored_values(&review).is_empty());
        let odd: FileConfig = toml::from_str("reader_colors = \"github\"").unwrap();
        assert_eq!(reader_colors(&odd), ReaderColors::App);
        assert_eq!(
            ignored_values(&odd),
            ["ignoring reader_colors = \"github\": use app, review, blue-orange or user:<file name>"]
        );
    }

    #[test]
    fn sort_is_read_per_view_and_smallest_only_for_the_review_queue() {
        assert_eq!(view_sort(&FileConfig::default(), "my_prs"), Sort::Wait);
        let file: FileConfig = toml::from_str(
            "[sort]\nmy_prs = \"updated\"\nreview = \"smallest\"\nall_open = \"smallest\"\ninvolving_me = \"newest\"\nnope = \"updated\"\n",
        )
        .unwrap();
        assert_eq!(view_sort(&file, "my_prs"), Sort::Updated);
        assert_eq!(view_sort(&file, "review"), Sort::Smallest);
        assert_eq!(view_sort(&file, "all_open"), Sort::Wait);
        assert_eq!(view_sort(&file, "involving_me"), Sort::Wait);
        let warnings = ignored_values(&file);
        for expected in [
            "ignoring [sort] \"nope\": use my_prs, involving_me, review, all_open",
            "ignoring [sort] all_open = \"smallest\": smallest is the review queue's only",
            "ignoring [sort] involving_me = \"newest\": use wait or updated",
        ] {
            assert!(warnings.contains(&expected.to_string()), "{warnings:?}");
        }
    }

    #[test]
    fn collapsed_sections_are_read_per_view_and_default_to_snoozed() {
        use prmarmot_core::board::Category;
        assert_eq!(
            collapsed_sections(&FileConfig::default(), "my_prs"),
            [SectionKind::Snoozed]
        );
        let file: FileConfig = toml::from_str(
            "[collapsed_sections]\nmy_prs = [\"draft\", \"DRAFT\", \"later\"]\nreview = []\nnope = [\"draft\"]\n",
        )
        .unwrap();
        assert_eq!(
            collapsed_sections(&file, "my_prs"),
            [SectionKind::Category(Category::Draft)]
        );
        // Listed and empty: nothing collapsed, Snoozed included.
        assert!(collapsed_sections(&file, "review").is_empty());
        assert_eq!(
            collapsed_sections(&file, "all_open"),
            [SectionKind::Snoozed]
        );
        let warnings = ignored_values(&file);
        assert!(warnings.contains(&"ignoring [collapsed_sections] \"nope\": use my_prs, involving_me, review, all_open".to_string()), "{warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|w| w.starts_with("ignoring [collapsed_sections] my_prs entry \"later\"")),
            "{warnings:?}"
        );
        assert_eq!(collapse_view(Mode::Authored, true), "involving_me");
        assert_eq!(collapse_view(Mode::Review, true), "review");
    }

    #[test]
    fn section_order_is_read_as_keys_and_what_it_leaves_out_follows() {
        assert!(section_order(&FileConfig::default()).is_default());
        let file: FileConfig =
            toml::from_str("section_order = [\"available\", \"await\"]\n").unwrap();
        assert_eq!(
            section_order(&file).keys(),
            [
                "available",
                "await",
                "approved",
                "todo",
                "action",
                "done",
                "draft"
            ]
        );
        assert!(ignored_values(&file).is_empty());
    }

    #[test]
    fn an_invalid_file_is_named_with_where_it_went_wrong() {
        let path = std::path::Path::new("/home/me/.config/prmarmot/config.toml");
        let warning = parse_file("refresh_secs = \"five\"\n", path).unwrap_err();
        assert!(
            warning.starts_with(
                "ignoring invalid /home/me/.config/prmarmot/config.toml: TOML parse error at line 1"
            ),
            "{warning}"
        );
        assert!(parse_file("refresh_secs = 300\n", path).is_ok());
    }

    #[test]
    fn repo_reviewers_are_normalized_and_bad_keys_warn() {
        let file: FileConfig = toml::from_str(
            r#"
            default_reviewers = ["dana"]
            [repo_reviewers]
            "Acme" = ["olga", " "]
            "acme/API" = ["rita"]
            "quiet/repo" = []
            "a/b/c" = ["nope"]
            "" = ["nope"]
            "#,
        )
        .unwrap();
        let mut warnings = Vec::new();
        let resolved = repo_reviewers(&file, &mut warnings);
        assert_eq!(
            resolved.keys().collect::<Vec<_>>(),
            ["acme", "acme/api", "quiet/repo"]
        );
        assert_eq!(resolved["acme"], ["olga"]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");

        let config = BoardConfig {
            default_reviewers: file.default_reviewers.clone(),
            repo_reviewers: resolved,
            ..Default::default()
        };
        assert_eq!(config.suggested_reviewers("acme/api"), ["rita"]);
        assert_eq!(config.suggested_reviewers("ACME/web"), ["olga"]);
        assert!(config.suggested_reviewers("quiet/repo").is_empty());
        assert_eq!(config.suggested_reviewers("else/where"), ["dana"]);
    }

    #[test]
    fn stale_after_days_defaults_to_three_and_refuses_zero() {
        let days = |text: &str| {
            let (config, warning) = board_config(&toml::from_str(text).unwrap());
            (config.stale_after_days, warning.is_some())
        };
        assert_eq!(days(""), (3, false));
        assert_eq!(days("stale_after_days = 7"), (7, false));
        assert_eq!(days("stale_after_days = 0"), (3, true));
    }

    #[test]
    fn agent_authors_reach_the_board_rules_trimmed_and_without_blanks() {
        let (config, warning) = board_config(
            &toml::from_str("agent_authors = [\" copilot* \", \"\", \"bob\"]").unwrap(),
        );
        assert_eq!(config.agent_authors, ["copilot*", "bob"]);
        assert!(warning.is_none());
        let (config, _) = board_config(&toml::from_str("").unwrap());
        assert!(config.agent_authors.is_empty());
    }

    #[test]
    fn auth_settings_follow_env_over_file_and_report_typos() {
        let file: FileConfig = toml::from_str(
            r#"
            [auth]
            host = "ghe.acme.test"
            client_id = "ghes-client"
            mode = "device"
            store = "file"
            "#,
        )
        .unwrap();
        let mut warnings = Vec::new();
        let resolved = auth_settings(&file, None, None, &mut warnings);
        assert_eq!(resolved.host, "ghe.acme.test");
        assert_eq!(resolved.client_id, "ghes-client");
        assert_eq!(resolved.mode, AuthMode::Device);
        assert_eq!(resolved.store, crate::auth::StoreKind::File);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!resolved.client_id_is_placeholder());

        // A flag beats the file.
        let mut warnings = Vec::new();
        let cli = auth_settings(&file, Some("github.com"), Some(AuthMode::Gh), &mut warnings);
        assert_eq!(cli.host, "github.com");
        assert_eq!(cli.mode, AuthMode::Gh);

        let bad: FileConfig = toml::from_str(
            "[auth]
mode = 'magic'
store = 'vault'",
        )
        .unwrap();
        let mut warnings = Vec::new();
        let fallback = auth_settings(&bad, None, None, &mut warnings);
        assert_eq!(fallback.mode, AuthMode::Auto);
        assert_eq!(fallback.store, crate::auth::StoreKind::Auto);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[test]
    fn a_clean_config_signs_in_to_github_com_with_the_built_in_registration() {
        let mut warnings = Vec::new();
        let resolved = auth_settings(&FileConfig::default(), None, None, &mut warnings);
        assert_eq!(resolved.provider, ProviderKind::Github);
        assert_eq!(resolved.host, "github.com");
        assert_eq!(resolved.mode, AuthMode::Auto);
        assert_eq!(
            resolved.client_id,
            prmarmot_core::github::device_flow::GITHUB_COM_CLIENT_ID
        );
        assert!(!resolved.client_id_is_placeholder());
        assert!(warnings.is_empty());
    }

    #[test]
    fn providers_are_explicit_and_credentials_are_namespaced() {
        let file: FileConfig = toml::from_str("[auth]\nprovider = 'pushin'").unwrap();
        let mut warnings = Vec::new();
        let resolved = auth_settings(&file, None, None, &mut warnings);
        assert_eq!(resolved.provider, ProviderKind::Pushin);
        assert_eq!(resolved.host, "pushin.eu");
        assert_eq!(resolved.token_namespace(), "pushin:pushin.eu");
        assert!(warnings.is_empty());
        let typo: FileConfig = toml::from_str("[auth]\nprovider = 'pusin'").unwrap();
        assert_eq!(
            auth_settings(&typo, None, None, &mut warnings).provider,
            ProviderKind::Unsupported
        );
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn a_state_key_gives_back_its_web_host() {
        for (kind, host) in [
            (ProviderKind::Github, "github.com"),
            (ProviderKind::Gitlab, "gitlab.example.com"),
            (ProviderKind::Pushin, "pushin.eu"),
        ] {
            let key = kind.state_host(host);
            assert_eq!(ProviderKind::web_host(&key), host, "{key}");
        }
        assert_eq!(
            ProviderKind::Gitlab.state_host("gitlab.example.com"),
            "gitlab/gitlab.example.com"
        );
    }

    #[test]
    fn an_enterprise_host_has_no_built_in_registration() {
        let file: FileConfig = toml::from_str("[auth]\nhost = 'github.example.com'").unwrap();
        let mut warnings = Vec::new();
        let resolved = auth_settings(&file, None, None, &mut warnings);
        assert_eq!(resolved.host, "github.example.com");
        assert!(
            resolved.client_id_is_placeholder(),
            "a GHES host must bring its own client_id, got {:?}",
            resolved.client_id
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn another_host_takes_its_own_client_id_unless_one_was_configured() {
        use prmarmot_core::github::device_flow::GITHUB_COM_CLIENT_ID;
        let github = AuthSettings {
            provider: ProviderKind::Github,
            host: "github.com".into(),
            client_id: GITHUB_COM_CLIENT_ID.into(),
            mode: AuthMode::Auto,
            store: crate::auth::StoreKind::File,
            inline_token: None,
        };
        let ghe = github.for_host("https://GHE.acme.test/");
        assert_eq!(ghe.host, "ghe.acme.test");
        assert!(
            ghe.client_id_is_placeholder(),
            "github.com's ID stays behind"
        );
        assert_eq!(ghe.mode, AuthMode::Auto);
        assert_eq!(ghe.for_host("github.com").client_id, GITHUB_COM_CLIENT_ID);

        let configured = AuthSettings {
            client_id: "Iv1.acme".into(),
            ..github
        };
        assert_eq!(configured.for_host("ghe.acme.test").client_id, "Iv1.acme");
    }

    #[test]
    fn auth_modes_parse_the_documented_words() {
        assert_eq!(AuthMode::parse("gh"), Some(AuthMode::Gh));
        assert_eq!(AuthMode::parse("Device"), Some(AuthMode::Device));
        assert_eq!(AuthMode::parse("pat"), Some(AuthMode::Token));
        assert_eq!(AuthMode::parse("nonsense"), None);
        assert_eq!(AuthMode::default().word(), "auto");
    }

    #[test]
    fn scope_precedence_and_clean_default_are_explicit() {
        let clean = FileConfig::default();
        assert_eq!(
            resolve_scope(None, None, None, &clean),
            BoardScope::AllRepositories
        );
        let old: FileConfig = toml::from_str("repo = 'acme/legacy'").unwrap();
        assert_eq!(
            resolve_scope(None, None, None, &old),
            BoardScope::Repository("acme/legacy".into())
        );
        let all: FileConfig = toml::from_str("scope = 'all'\nrepo = 'acme/remembered'").unwrap();
        assert_eq!(
            resolve_scope(None, None, None, &all),
            BoardScope::AllRepositories
        );
        assert_eq!(
            resolve_scope(None, Some("env/repo".into()), Some("all"), &all),
            BoardScope::Repository("env/repo".into())
        );
        assert_eq!(
            resolve_scope(
                Some(BoardScope::AllRepositories),
                Some("env/repo".into()),
                Some("repo"),
                &old
            ),
            BoardScope::AllRepositories
        );
    }
}

impl FileConfig {
    pub fn provider(&self) -> ProviderKind {
        match self.auth.as_ref().and_then(|a| a.provider.as_deref()) {
            None | Some("github") => ProviderKind::Github,
            Some("gitlab") => ProviderKind::Gitlab,
            Some("pushin") => ProviderKind::Pushin,
            Some(_) => ProviderKind::Unsupported,
        }
    }

    /// The whole config as TOML text.
    ///
    /// The desktop edits `config.toml` in place with `toml_edit`, which keeps
    /// the user's comments and ordering; this writes a clean canonical file
    /// instead, for a front end that has no such file to edit (the iPad
    /// exporting its settings). Both are read back by `from_toml_str`.
    pub fn to_toml_string(&self) -> Result<String, String> {
        toml::to_string(self).map_err(|error| error.to_string())
    }

    /// Parse a config file, e.g. one exported from the desktop.
    pub fn from_toml_str(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod toml_round_trip_tests {
    use super::*;

    /// A file with every section set, as the desktop would have written it.
    const FULL: &str = r#"
repo = "acme/widgets"
scope = "repo"
repos = ["acme/widgets", "acme/api"]
pinned_repos = ["acme/widgets"]
refresh_secs = 600
theme = "dark"
view = "authored"
default_reviewers = ["alice", "bob"]
notifications = false
notification_sound = false
notify_all_needs_action = true
dock_badge = false
automatic_update_checks = false
stale_after_days = 5
agent_authors = ["copilot*", "renovate-runner"]

[repo_reviewers]
acme = ["carol"]
"acme/api" = ["dave"]

[issue_link]
pattern = "PROJ-[0-9]+"
url_template = "https://tracker.example.test/issues/{id}"

[auth]
host = "git.acme.test"
client_id = "Iv1.example"
mode = "device"
store = "file"
"#;

    #[test]
    fn a_config_survives_being_written_and_read_again() {
        let original = FileConfig::from_toml_str(FULL).unwrap();
        let text = original.to_toml_string().unwrap();
        let again = FileConfig::from_toml_str(&text).unwrap();

        assert_eq!(again.repo.as_deref(), Some("acme/widgets"));
        assert_eq!(again.scope.as_deref(), Some("repo"));
        assert_eq!(again.repos, vec!["acme/widgets", "acme/api"]);
        assert_eq!(again.pinned_repos, vec!["acme/widgets"]);
        assert_eq!(again.refresh_secs, Some(600));
        assert_eq!(again.theme.as_deref(), Some("dark"));
        assert_eq!(again.view.as_deref(), Some("authored"));
        assert_eq!(again.default_reviewers, vec!["alice", "bob"]);
        assert!(!again.notifications);
        assert!(!again.notification_sound);
        assert!(again.notify_all_needs_action);
        assert!(!again.dock_badge);
        assert!(!again.automatic_update_checks);
        assert_eq!(again.stale_after_days, Some(5));
        assert_eq!(again.repo_reviewers["acme"], vec!["carol"]);
        assert_eq!(again.repo_reviewers["acme/api"], vec!["dave"]);
        assert_eq!(
            again.issue_link.as_ref().map(|link| link.pattern.as_str()),
            Some("PROJ-[0-9]+")
        );
        let auth = again.auth.as_ref().unwrap();
        assert_eq!(auth.host.as_deref(), Some("git.acme.test"));
        assert_eq!(auth.mode.as_deref(), Some("device"));
    }

    /// The whole reason the fields are ordered the way they are: TOML wants
    /// every plain key before the first table.
    #[test]
    fn the_written_file_puts_tables_last() {
        let text = FileConfig::from_toml_str(FULL)
            .unwrap()
            .to_toml_string()
            .unwrap();
        let first_table = text.find("[repo_reviewers]").unwrap();
        for key in ["repo =", "notifications =", "stale_after_days ="] {
            assert!(
                text.find(key).unwrap() < first_table,
                "{key} is written after a table, which TOML cannot read back"
            );
        }
    }

    #[test]
    fn an_empty_config_writes_nothing_it_does_not_have() {
        let text = FileConfig::default().to_toml_string().unwrap();
        for absent in ["repo =", "repos =", "[auth]", "[issue_link]", "[window]"] {
            assert!(
                !text.contains(absent),
                "empty config wrote {absent}:\n{text}"
            );
        }
        // The booleans always have a value, so they are always written.
        assert!(text.contains("notifications = true"));
    }

    #[test]
    fn nonsense_is_an_error_and_not_a_default_config() {
        assert!(FileConfig::from_toml_str("this is not toml = = =").is_err());
        assert!(FileConfig::from_toml_str("refresh_secs = \"soon\"").is_err());
    }

    /// A mistake in `saved_filters` is reported and skipped; the rest of the
    /// file, and the good entries, are kept. More than three: the first
    /// three. The key is unknown to older builds, which ignore it.
    #[test]
    fn saved_filters_problems_are_reported_not_fatal() {
        let file: FileConfig =
            toml::from_str("repo = 'acme/api'\nsaved_filters = 'state:requested'\n").unwrap();
        assert_eq!(file.repo.as_deref(), Some("acme/api"));
        assert!(saved_filters(&file).is_empty());
        assert!(ignored_values(&file)
            .contains(&prmarmot_core::saved_filter::NOT_A_LIST_WARNING.to_owned()));

        let mut text = String::from("repo = 'acme/api'\n");
        for (name, query) in [
            ("A", "label:a"),
            ("", "label:b"),
            ("C", "label:c"),
            ("D", "label:d"),
            ("E", "label:e"),
        ] {
            text.push_str(&format!(
                "[[saved_filters]]\nname = '{name}'\nquery = '{query}'\n"
            ));
        }
        text.push_str("[[saved_filters]]\nname = 7\n");
        let file: FileConfig = toml::from_str(&text).unwrap();
        let names: Vec<_> = saved_filters(&file).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["A", "C", "D"]);
        let warnings = ignored_values(&file);
        for line in [
            "ignoring saved_filters entry 2: its name is blank",
            "ignoring saved_filters entry 5: at most 3 are kept",
            "ignoring saved_filters entry 6: write it as a [[saved_filters]] table with a name and a query",
        ] {
            assert!(warnings.contains(&line.to_owned()), "{line:?} in {warnings:?}");
        }
    }
}
