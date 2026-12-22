//! Compact editable settings form hosted by the application's dialog shell.

use gpui::prelude::FluentBuilder;
use gpui::{
    div, img, px, App, AppContext, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, Window,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, IconName, Sizable};
use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_core::board::{issue_link_problem, IssueLinkField};
use prmarmot_core::layout::{section_name_for, SectionOrder};
use prmarmot_core::provider::Capabilities;
use prmarmot_core::reader::copy as reader_copy;
use prmarmot_core::status as words;

use prmarmot_local::auth::{token_store, TokenKind};
use prmarmot_local::config::{AuthSettings, EnvOverrides, ProviderKind};
use prmarmot_local::disconnect::{unused_token_account, StoredToken};
use prmarmot_local::session::Connection;

use crate::config::{self, SettingsUpdate};
use crate::design::type_size;
use crate::state::disconnect::{gh_is_next, login_kept, uses_stored_token, Disconnected};
use crate::theme::ThemePref;
use gpui_component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_component::IndexPath;
use prmarmot_local::config::{Colors, DetailsPosition, ReaderColors, ReaderComments, Skin};
use std::rc::Rc;

mod saved_filters;
use saved_filters::{saved_filter_rows, SavedFilterRow};

/// A path with the home directory written as `~`.
/// A segment or an On/Off toggle: `skin::segment`, with its on state said by
/// the toggled role too.
/// Rows Tab can land in, each with a focus handle that is no Tab stop of
/// its own (hub 1203 C): the fixed rows, then one per board section.
const MAX_FOLLOW_ROWS: usize = 48;
/// Where the Section order rows start among them, after the fixed rows.
const FOLLOW_SECTION_ROWS: usize = 26;

/// The fixed rows Tab can land in, each its own focus handle (S10: named,
/// not numbered, so no two rows share one and none is left unused).
#[derive(Clone, Copy)]
enum Row {
    Account,
    Look,
    Appearance,
    Skin,
    Colours,
    ThemesFolder,
    DetailsPosition,
    ReaderLayout,
    ReaderSyntax,
    ReaderResolved,
    ReaderComments,
    ReaderColors,
    DiffSchemesFolder,
    SectionOrderReset,
    Notifications,
    NotificationSound,
    DockBadge,
    UpdateChecks,
    Advanced,
    NotifyAll,
    ConfigPath,
    Reviewers,
    Refresh,
    IssuePattern,
    IssueUrl,
}

impl Row {
    const COUNT: usize = Row::IssueUrl as usize + 1;
}

const _: () = assert!(Row::COUNT <= FOLLOW_SECTION_ROWS);
/// Room kept for a focus ring outside its control.
const RING_MARGIN: f32 = 4.;

/// The Reading changes section's heading, and its key for `jump`.
const READING_SECTION: &str = reader_copy::SETTINGS_READING;

/// The Reading changes rows by the name the headless shots read them back
/// under, in the order they are drawn.
const READING_ROWS: [(Row, &str); 5] = [
    (Row::ReaderSyntax, "reading-syntax"),
    (Row::ReaderColors, "reading-colours"),
    (Row::ReaderLayout, "reading-layout"),
    (Row::ReaderResolved, "reading-resolved"),
    (Row::ReaderComments, "reading-comments"),
];

fn reading_key(ix: usize) -> Option<&'static str> {
    READING_ROWS
        .iter()
        .find(|(row, _)| *row as usize == ix)
        .map(|(_, key)| *key)
}

/// The quiet name over Layout, Include resolved threads and Comments.
const READER_GROUP: &str = "Reader";

/// A Reading changes row: its label, and its control on the same line at
/// the right edge, one design row tall. The control is a named group, so
/// On and Off are read with what they turn on.
fn reading_row(
    label: &'static str,
    probe: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    h_flex()
        .h(px(36.))
        .justify_between()
        .items_center()
        .child(label)
        .child(
            div()
                .id(probe)
                .relative()
                .role(gpui::accesskit::Role::Group)
                .aria_label(label)
                .child(control)
                .children(crate::app::shots_probe(probe)),
        )
}

/// The rows the four text fields sit in.
fn field_row(label: &str) -> Row {
    match label {
        "Reviewer suggestions" => Row::Reviewers,
        "Refresh interval" => Row::Refresh,
        "Issue ID regular expression" => Row::IssuePattern,
        _ => Row::IssueUrl,
    }
}

/// The form's visible stretch, between the dialog's header and footer, and
/// how far it can scroll (GPUI scroll offsets run from 0 down to -max).
#[derive(Clone, Copy)]
struct Viewport {
    top: f32,
    bottom: f32,
    max: f32,
}

/// The scroll offset that shows a control from `top` to `bottom` (where it
/// is drawn now, at `offset`) with room for its ring, moving no further
/// than that; `None` when it is in view already. A control taller than the
/// view shows its top.
fn reveal(view: Viewport, top: f32, bottom: f32, offset: f32) -> Option<f32> {
    let (top, bottom) = (top - RING_MARGIN, bottom + RING_MARGIN);
    let shift = if top < view.top || bottom - top > view.bottom - view.top {
        view.top - top
    } else if bottom > view.bottom {
        view.bottom - bottom
    } else {
        return None;
    };
    let next = (offset + shift).clamp(-view.max, 0.);
    (next != offset).then_some(next)
}

/// The offset that brings a part whose top is at `top` to the top of the
/// form, within how far the form scrolls.
fn to_top(view: Viewport, top: f32, offset: f32) -> f32 {
    (offset + view.top - top).clamp(-view.max, 0.)
}

/// Reveal a row only when focus has moved since the last look: a manual
/// scroll leaves focus where it was, so it never moves anything back.
fn focus_moved<T: PartialEq>(focused: Option<&T>, last: Option<&T>) -> bool {
    focused.is_some() && focused != last
}

fn segment(button: Button, selected: bool, cx: &App) -> Button {
    crate::skin::segment(button.toggled(selected), selected, cx)
}

/// A group's heading: a step bolder than the labels under it, with a little
/// room above (critique S1).
fn heading(text: &'static str) -> Div {
    div().pt_2().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn home_relative(path: &std::path::Path) -> String {
    let shown = path.display().to_string();
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if path.starts_with(&home) => {
            format!("~/{}", path.strip_prefix(&home).unwrap_or(path).display())
        }
        _ => shown,
    }
}

/// One entry of the Colours picker.
struct ColorChoice {
    label: String,
    colors: Colors,
}

/// The built-in sets, then each theme in the themes folder once by name
/// (a light and a dark theme of one name are one choice).
fn color_choices(look: &crate::skin::Look) -> Vec<ColorChoice> {
    let mut choices: Vec<ColorChoice> = Colors::BUILT_IN
        .iter()
        .map(|colors| ColorChoice {
            label: colors.label().to_owned(),
            colors: colors.clone(),
        })
        .collect();
    for theme in &look.listing.themes {
        // One choice per label: a theme file named like a built-in, or like
        // another file but for case, would list twice and the picker's
        // Confirm resolves a label to its first match.
        if choices
            .iter()
            .any(|c| c.label.eq_ignore_ascii_case(&theme.name))
        {
            continue;
        }
        choices.push(ColorChoice {
            label: theme.name.clone(),
            colors: Colors::Custom(theme.name.clone()),
        });
    }
    choices
}

/// A token PR Marmot stored on this Mac, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredAccount {
    who: String,
    /// "signed in with GitHub" or "a personal access token".
    how: &'static str,
    /// Where the token lives: "the macOS keychain".
    place: String,
}

fn stored_account(auth: &AuthSettings) -> Option<StoredAccount> {
    let store = token_store(auth.store);
    let stored = store.load(&auth.token_namespace()).ok().flatten()?;
    Some(StoredAccount {
        who: stored.login.unwrap_or_else(|| "this account".into()),
        how: match stored.kind {
            TokenKind::Device => "signed in with GitHub",
            TokenKind::Token => "a personal access token",
        },
        place: store.describe(),
    })
}

/// The Account block before the keychain has answered: a session that
/// connected with a stored token (not `PRMARMOT_TOKEN`) has that token
/// stored, so it is known without asking. The keychain can take 2–10 ms after
/// a while idle (measured 2026-11-09), too long for the window's thread;
/// [`SettingsView::new`] reads it in the background and corrects this.
fn assumed_account(
    live: Option<&(Connection, String)>,
    auth: &AuthSettings,
) -> Option<StoredAccount> {
    let (via, login) = live?;
    if auth.inline_token.is_some() {
        return None;
    }
    let how = match via {
        Connection::GhCli | Connection::Glab | Connection::Anonymous => return None,
        Connection::Device => "signed in with GitHub",
        Connection::Token => "a personal access token",
    };
    Some(StoredAccount {
        who: login.clone(),
        how,
        place: token_store(auth.store).describe(),
    })
}

/// The Account block's sentence: which sign-in is live, and whether a stored
/// token sits unused beside the GitHub CLI login. `live` is what the app
/// connected with; `None` before it has. `inline` is a `PRMARMOT_TOKEN`.
fn account_detail(
    live: Option<(Connection, &str)>,
    stored: Option<&StoredAccount>,
    inline: Option<&str>,
    host: &str,
) -> String {
    if let (Some((Connection::Token, login)), Some(variable)) = (live, inline) {
        return format!("Using the token from {variable} as {login}.");
    }
    match (live, stored) {
        (Some((Connection::Glab, login)), _) => {
            format!("Using your GitLab CLI (glab) login as {login}.")
        }
        (Some((Connection::GhCli, login)), None) => {
            format!("Using your GitHub CLI login as {login}.")
        }
        (Some((Connection::GhCli, login)), Some(stored)) => format!(
            "Using your GitHub CLI login as {login}. The token for {} stored in {} is unused \
             while the GitHub CLI is signed in; you can remove it on its own.",
            stored.who, stored.place
        ),
        (Some((_, login)), Some(stored)) => format!(
            "Using a stored token as {login} ({}). Token in {}.",
            stored.how, stored.place
        ),
        // Removed outside the app (`auth logout`, the keychain) while in use:
        // this session still holds it, but nothing is stored any more.
        (Some((_, login)), None) => format!(
            "Signed out on this Mac; PR Marmot asks {login} to sign in again at the next refresh."
        ),
        (None, Some(stored)) => format!(
            "A token for {} ({}) is stored in {}.",
            stored.who, stored.how, stored.place
        ),
        (None, None) => format!("Not signed in to {host}."),
    }
}

/// How a Disconnect ended, in words; None when there was nothing to do.
pub(crate) fn disconnected_text(outcome: &Disconnected) -> Option<String> {
    match outcome {
        Disconnected::Done(account) => Some(format!(
            "{} on {} is disconnected.",
            account.account,
            ProviderKind::web_host(&account.host)
        )),
        Disconnected::Kept { account, lines } => Some(format!(
            "{} {}",
            words::disconnect_incomplete_text(
                &account.account,
                ProviderKind::web_host(&account.host)
            ),
            lines.join("; ")
        )),
        Disconnected::Nobody => None,
    }
}

/// What the Account block waits for a yes to.
enum Removal {
    /// The account in use, with the stored token if it uses one.
    Account,
    /// A stored token that is not in use, with the files of its own account
    /// when that is another one.
    UnusedToken(Option<SnapshotNamespace>),
}

struct Ask {
    removal: Removal,
    /// What goes and what stays.
    text: String,
}

#[derive(Clone, Copy, Debug)]
pub enum SettingsEvent {
    LookChanged,
    Preview,
    Back,
    Cancel,
    Saved,
    /// Disconnect, confirmed.
    Disconnect,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

pub struct SettingsView {
    focus_handle: FocusHandle,
    reviewers: Entity<InputState>,
    refresh: Entity<InputState>,
    issue_pattern: Entity<InputState>,
    issue_url: Entity<InputState>,
    theme: ThemePref,
    notifications: bool,
    notification_sound: bool,
    notify_all_needs_action: bool,
    dock_badge: bool,
    automatic_update_checks: bool,
    /// The order being edited, and the one the file holds: saving writes the
    /// order only when they differ, so a hand-written list stays as written.
    section_order: SectionOrder,
    saved_section_order: SectionOrder,
    /// Saved filters: the draft (order, names) and the list as the file
    /// holds it. Save writes the draft only when it differs.
    saved_filters: Vec<SavedFilterRow>,
    saved_saved_filters: Vec<prmarmot_core::saved_filter::SavedFilter>,
    /// Where Details opens, and what the file holds: saved only when changed.
    details_position: DetailsPosition,
    saved_details_position: DetailsPosition,
    /// The diff reader's standing options, and what the file holds: each
    /// saved only when changed (hub 1160).
    reader: ReaderSection,
    saved_reader: ReaderSection,
    /// The colours and the skin being edited, and what the file holds.
    colors: Colors,
    saved_colors: Colors,
    skin: Skin,
    saved_skin: Skin,
    /// The colour choices in the picker's order: the built-in sets, then
    /// every theme in the themes folder by name.
    color_choices: Vec<ColorChoice>,
    colors_select: Entity<SelectState<SearchableVec<String>>>,
    /// The Diff colours picker's choices in its order: Use app colours and
    /// the built-in schemes, then every file in the diffs folder.
    diff_choices: Vec<(String, ReaderColors)>,
    diff_select: Entity<SelectState<SearchableVec<String>>>,
    /// The theme folder's listing when Settings opened: its problems and
    /// the chosen theme's contrast warning.
    look: Rc<crate::skin::Look>,
    /// The same draft can be shown in a compact, nonmodal board preview.
    pub previewing: bool,
    /// Only over the board: a reader has no board to preview on.
    pub can_preview: bool,
    /// What the board's provider can serve: Settings offers nothing it
    /// cannot, and names sections as the board does.
    pub capabilities: Capabilities,
    /// Whether the board's provider opens a reader: without one, Reading
    /// changes is not offered (its saved values stay).
    pub reads_changes: bool,
    advanced: bool,
    error: Option<String>,
    error_field: Option<&'static str>,
    path_copied: bool,
    scroll: ScrollHandle,
    /// The first control under Reading changes: where More > Reading
    /// settings lands (hub 1198 #5).
    reader_first: FocusHandle,
    /// Focus-follow (hub 1203 C): a handle per row and the focus last
    /// revealed.
    follow: Vec<FocusHandle>,
    followed: Rc<std::cell::RefCell<Option<FocusHandle>>>,
    /// The part, by its label, to bring to the top of the form when next
    /// laid out (S10: keyed to the part, not its place among the form's
    /// children, which Preview and Advanced change).
    jump: Rc<std::cell::Cell<Option<&'static str>>>,
    me: gpui::WeakEntity<Self>,
    env: EnvOverrides,
    path: String,
    /// The GitHub host and token store this install is configured for.
    auth: AuthSettings,
    /// A token stored on this Mac, whether or not it is the one in use.
    account: Option<StoredAccount>,
    /// The sign-in the app connected with, and its login.
    live: Option<(Connection, String)>,
    /// The account the app is connected as, by the key its files are kept
    /// under; the app sets it, since the config file may name another host.
    pub connected: Option<SnapshotNamespace>,
    /// The question under the Account block, until answered.
    ask: Option<Ask>,
    /// Working out the question, or removing: the buttons wait.
    account_busy: bool,
    /// What happened after a Disconnect or a token's removal.
    account_message: Option<String>,
    /// Bumped by a removal, so a keychain read that started before it does
    /// not bring the removed token back.
    account_epoch: u64,
}

impl SettingsView {
    pub fn new(
        live: Option<(Connection, String)>,
        theme: ThemePref,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The dialog shows the file as it is on disk, edits made outside the
        // app included, so it is read here rather than taken from the app.
        // A remembered value still queued (a view switch a moment ago) is
        // written first, so the file read is current; nothing queued, no wait.
        // A write that hangs is waited on for a quarter second at most: the
        // window must not freeze for a config file.
        config::flush_config_writes_within(std::time::Duration::from_millis(250));
        let file = config::load();
        let env = EnvOverrides::current();

        let reviewers = env
            .reviewers
            .clone()
            .unwrap_or_else(|| file.default_reviewers.join(", "));
        let refresh = env
            .refresh_secs
            .or(file.refresh_secs)
            .unwrap_or(prmarmot_core::github::rate_limit::DEFAULT_REFRESH_SECS)
            .max(prmarmot_core::github::rate_limit::MIN_REFRESH_SECS)
            .to_string();
        let auth = {
            let mut warnings = Vec::new();
            prmarmot_local::config::auth_settings(&file, None, None, &mut warnings)
        };
        let account = assumed_account(live.as_ref(), &auth);
        let reading = auth.clone();
        cx.spawn(async move |this, cx| {
            let stored = cx
                .background_executor()
                .spawn(async move { stored_account(&reading) })
                .await;
            let _ = this.update(cx, |this: &mut Self, cx| {
                if this.account_epoch == 0 && this.account != stored {
                    this.account = stored;
                    cx.notify();
                }
            });
        })
        .detach();
        let section_order = prmarmot_local::config::section_order(&file);
        let saved_list = prmarmot_local::config::saved_filters(&file);
        let saved_filters = saved_filter_rows(saved_list.clone(), window, cx);
        let details_position = prmarmot_local::config::details_position(&file);
        let mut reader = ReaderSection::from_file(&file);
        let look = Rc::new(crate::skin::Look::from_file(&file));
        // A user scheme that is not in the folder draws as app colours, and
        // the picker says so; the file keeps its value until a choice.
        reader.colors = look.code.clone();
        let diff_choices = diff_choices(&look);
        let diff_select = {
            let labels: Vec<String> = diff_choices
                .iter()
                .map(|(label, _)| label.clone())
                .collect();
            let selected = diff_choices
                .iter()
                .position(|(_, colors)| *colors == reader.colors)
                .map(IndexPath::new);
            cx.new(|cx| SelectState::new(SearchableVec::new(labels), selected, window, cx))
        };
        let colors = look.colors.clone();
        let skin = look.skin;
        let color_choices = color_choices(&look);
        let selected = color_choices
            .iter()
            .position(|choice| choice.colors == colors)
            .map(IndexPath::new);
        let colors_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(
                    color_choices
                        .iter()
                        .map(|choice| choice.label.clone())
                        .collect::<Vec<_>>(),
                ),
                selected,
                window,
                cx,
            )
        });
        let issue = env.issue_link.clone().or_else(|| {
            file.issue_link
                .map(|rule| (rule.pattern, rule.url_template))
        });
        let (pattern, url) = issue.unwrap_or_default();

        let this = Self {
            focus_handle: cx.focus_handle(),
            reviewers: cx.new(|cx| InputState::new(window, cx).default_value(reviewers)),
            refresh: cx.new(|cx| InputState::new(window, cx).default_value(refresh)),
            issue_pattern: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("PROJ-[0-9]+")
                    .default_value(pattern)
            }),
            issue_url: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("https://tracker.example.com/issues/{id}")
                    .default_value(url)
            }),
            theme,
            notifications: file.notifications,
            notification_sound: file.notification_sound,
            notify_all_needs_action: file.notify_all_needs_action,
            dock_badge: file.dock_badge,
            automatic_update_checks: file.automatic_update_checks,
            saved_section_order: section_order.clone(),
            section_order,
            saved_filters,
            saved_saved_filters: saved_list,
            details_position,
            saved_details_position: details_position,
            saved_reader: reader.clone(),
            reader,
            saved_colors: colors.clone(),
            colors,
            skin,
            saved_skin: skin,
            color_choices,
            colors_select,
            diff_choices,
            diff_select,
            look,
            previewing: false,
            can_preview: true,
            capabilities: Capabilities::GITHUB,
            reads_changes: true,
            advanced: false,
            error: None,
            error_field: None,
            path_copied: false,
            scroll: ScrollHandle::new(),
            reader_first: cx.focus_handle(),
            follow: (0..MAX_FOLLOW_ROWS).map(|_| cx.focus_handle()).collect(),
            followed: Rc::default(),
            jump: Rc::default(),
            me: cx.entity().downgrade(),
            env,
            path: config::config_path().display().to_string(),
            auth,
            account,
            live,
            connected: None,
            ask: None,
            account_busy: false,
            account_message: None,
            account_epoch: 0,
        };
        cx.subscribe_in(
            &this.colors_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some(choice) = this.color_choices.iter().find(|c| c.label == *label) {
                    this.colors = choice.colors.clone();
                    cx.emit(SettingsEvent::LookChanged);
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &this.diff_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                this.choose_diff(label, cx);
            },
        )
        .detach();
        for (input, field) in [
            (&this.reviewers, "Reviewer suggestions"),
            (&this.refresh, "Refresh interval"),
            (&this.issue_pattern, "Issue ID regular expression"),
            (&this.issue_url, "Issue URL template"),
        ] {
            cx.subscribe(input, move |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.error_field == Some(field) {
                    this.error = None;
                    this.error_field = None;
                    cx.notify();
                }
            })
            .detach();
        }
        this
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error_field = None;
        let reviewers_text = self.reviewers.read(cx).value().to_string();
        let refresh_text = self.refresh.read(cx).value().to_string();
        let pattern = self.issue_pattern.read(cx).value().trim().to_owned();
        let url = self.issue_url.read(cx).value().trim().to_owned();

        let reviewers = if self.env.reviewers.is_some() {
            Vec::new()
        } else {
            match validate_reviewers(&reviewers_text, self.auth.provider.display_name()) {
                Ok(value) => value,
                Err(error) => {
                    return self.show_invalid("Reviewer suggestions", error, window, cx);
                }
            }
        };
        let refresh = if let Some(value) = self.env.refresh_secs {
            value
        } else {
            match validate_refresh(&refresh_text) {
                Ok(value) => value,
                Err(error) => {
                    return self.show_invalid("Refresh interval", error, window, cx);
                }
            }
        };
        let issue_link = if self.env.issue_link.is_some() {
            None
        } else {
            match validate_issue_link(&pattern, &url) {
                Ok(value) => value,
                Err(error) => {
                    self.advanced = true;
                    return self.show_invalid(error.field, error.message, window, cx);
                }
            }
        };

        let saved_filters = match self.saved_filters_draft(cx) {
            Ok(list) => list,
            Err((ix, error)) => return self.show_saved_filter_invalid(ix, error, window, cx),
        };

        let update = SettingsUpdate {
            saved_filters: (saved_filters != self.saved_saved_filters).then_some(saved_filters),
            default_reviewers: self.env.reviewers.is_none().then_some(reviewers),
            refresh_secs: self.env.refresh_secs.is_none().then_some(refresh),
            theme: self
                .env
                .theme
                .is_none()
                .then(|| self.theme.label().to_owned()),
            issue_link: self.env.issue_link.is_none().then_some(issue_link),
            notifications: Some(self.notifications),
            notification_sound: Some(self.notification_sound),
            notify_all_needs_action: Some(self.notify_all_needs_action),
            dock_badge: Some(self.dock_badge),
            automatic_update_checks: Some(self.automatic_update_checks),
            section_order: (self.section_order != self.saved_section_order)
                .then(|| self.section_order.clone()),
            details_position: (self.details_position != self.saved_details_position)
                .then_some(self.details_position),
            colors: (self.colors != self.saved_colors).then(|| self.colors.clone()),
            skin: (self.skin != self.saved_skin).then_some(self.skin),
            reader_split: (self.reader.split != self.saved_reader.split)
                .then_some(self.reader.split),
            reader_syntax: (self.reader.syntax != self.saved_reader.syntax)
                .then_some(self.reader.syntax),
            reader_resolved: (self.reader.resolved != self.saved_reader.resolved)
                .then_some(self.reader.resolved),
            reader_comments: (self.reader.comments != self.saved_reader.comments)
                .then_some(self.reader.comments),
            reader_colors: (self.reader.colors != self.saved_reader.colors)
                .then_some(self.reader.colors.clone()),
        };
        match config::save_settings(&update) {
            Ok(()) => {
                self.error = None;
                cx.emit(SettingsEvent::Saved);
            }
            Err(error) => self.show_error(error, cx),
        }
    }

    /// A Diff colours choice by its label, as the picker's Confirm makes it:
    /// previewed on whatever is open; Cancel restores it.
    fn choose_diff(&mut self, label: &str, cx: &mut Context<Self>) -> bool {
        let Some((_, colors)) = self.diff_choices.iter().find(|(l, _)| l == label) else {
            return false;
        };
        self.reader.colors = colors.clone();
        cx.emit(SettingsEvent::LookChanged);
        cx.notify();
        true
    }

    /// Reuse the parsed themes. Previewing never reads files or fetches PRs.
    pub fn preview(&self) -> (crate::skin::Look, ThemePref) {
        let mut look = (*self.look).clone();
        look.colors = self.colors.clone();
        look.skin = self.skin;
        look.code = self.reader.colors.clone();
        (look, self.theme)
    }

    fn skin_choice(&self, index: usize, skin: Skin, cx: &Context<Self>) -> Button {
        let theme = cx.theme();
        let selected = self.skin == skin;
        // Both miniatures share the current palette; only geometry differs.
        let miniature = v_flex()
            .w_full()
            .h(px(66.))
            .bg(theme.title_bar)
            .border_1()
            .border_color(theme.border)
            .rounded(px(5.))
            .overflow_hidden()
            .child(
                h_flex().h(px(10.)).px_1().items_center().child(
                    div()
                        .w(px(25.))
                        .h(px(3.))
                        .rounded_sm()
                        .bg(theme.muted_foreground),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .when(skin == Skin::Glacier, |sheet| sheet.m_1().rounded(px(4.)))
                    .bg(theme.background)
                    .px_1()
                    .justify_evenly()
                    .children(
                        [0.75, 0.5, 0.85]
                            .into_iter()
                            .enumerate()
                            .map(|(ix, width)| {
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(div().size(px(3.)).rounded_full().bg(if ix == 1 {
                                        theme.danger
                                    } else {
                                        theme.muted_foreground
                                    }))
                                    .child(
                                        div()
                                            .h(px(3.))
                                            .w(gpui::relative(width))
                                            .rounded_sm()
                                            .bg(theme.muted),
                                    )
                            }),
                    ),
            );
        segment(Button::new(("settings-skin", index)), selected, cx)
            .flex_1()
            .h(px(108.))
            .p_2()
            .accessibility_label(format!("{} skin", skin.label()))
            .child(
                v_flex().w_full().gap_2().child(miniature).child(
                    h_flex()
                        .justify_between()
                        .child(skin.label())
                        .child(div().w(px(14.)).child(if selected { "✓" } else { "" })),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.skin = skin;
                cx.emit(SettingsEvent::LookChanged);
                cx.notify();
            }))
    }

    /// What the themes folder could not provide: a theme file that was
    /// ignored, and the chosen theme's poor contrast (a warning, never a
    /// block). Three lines at most.
    fn look_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Colors::Custom(name) = &self.colors {
            for theme in self.look.listing.themes.iter().filter(|t| t.name == *name) {
                if let Some(warning) = &theme.contrast_warning {
                    warnings.push(warning.clone());
                }
            }
        }
        warnings.extend(self.look.listing.problems.iter().cloned());
        warnings.truncate(3);
        warnings
    }

    fn show_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    fn show_invalid(
        &mut self,
        field: &'static str,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.previewing {
            self.previewing = false;
            cx.emit(SettingsEvent::Back);
        }
        self.error_field = Some(field);
        let input = match field {
            "Reviewer suggestions" => &self.reviewers,
            "Refresh interval" => &self.refresh,
            "Issue ID regular expression" => &self.issue_pattern,
            _ => &self.issue_url,
        };
        input.update(cx, |input, cx| input.focus(window, cx));
        self.jump.set(Some(field));
        self.show_error(error, cx);
    }

    /// A part of the form that `jump` can bring to the top by its label.
    fn anchored(&self, label: &'static str, part: impl IntoElement) -> gpui::AnyElement {
        let jump = self.jump.clone();
        let scroll = self.scroll.clone();
        let me = self.me.clone();
        let probe = gpui::canvas(
            move |bounds, _, cx| {
                if jump.get() != Some(label) {
                    return;
                }
                jump.set(None);
                let area = scroll.bounds();
                let view = Viewport {
                    top: f32::from(area.top()),
                    bottom: f32::from(area.bottom()),
                    max: f32::from(scroll.max_offset().y),
                };
                let offset = scroll.offset();
                let y = to_top(view, f32::from(bounds.top()), f32::from(offset.y));
                scroll.set_offset(gpui::point(offset.x, px(y)));
                // The form keeps its last frame until told (GPUI Fast).
                cx.defer(move |cx| {
                    let _ = me.update(cx, |_, cx| cx.notify());
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div().relative().child(part).child(probe).into_any_element()
    }

    /// One row of the form that keeps the control focused in it in view:
    /// when Tab moves focus into the row, the form scrolls just enough to
    /// show it and its ring (hub 1203 C).
    fn follow(&self, row: Row, part: impl IntoElement) -> gpui::AnyElement {
        self.follow_slot(row as usize, part)
    }

    /// The same, by slot: a Section order row is `FOLLOW_SECTION_ROWS` on.
    fn follow_slot(&self, ix: usize, row: impl IntoElement) -> gpui::AnyElement {
        let Some(handle) = self.follow.get(ix).cloned() else {
            return row.into_any_element();
        };
        let tracked = handle.clone();
        let scroll = self.scroll.clone();
        let followed = self.followed.clone();
        let me = self.me.clone();
        let probe = gpui::canvas(
            move |bounds, window, cx| {
                if !handle.contains_focused(window, cx) {
                    return;
                }
                let focused = window.focused(cx);
                if !focus_moved(focused.as_ref(), followed.borrow().as_ref()) {
                    return;
                }
                *followed.borrow_mut() = focused;
                let area = scroll.bounds();
                let view = Viewport {
                    top: f32::from(area.top()),
                    bottom: f32::from(area.bottom()),
                    max: f32::from(scroll.max_offset().y),
                };
                let offset = scroll.offset();
                let reveal = reveal(
                    view,
                    f32::from(bounds.top()),
                    f32::from(bounds.bottom()),
                    f32::from(offset.y),
                );
                if let Some(y) = reveal {
                    scroll.set_offset(gpui::point(offset.x, px(y)));
                    // The form keeps its last frame until told (GPUI Fast).
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .track_focus(&tracked)
            .child(row)
            .child(probe)
            .children(reading_key(ix).and_then(crate::app::shots_probe))
            .into_any_element()
    }

    /// Open at Reading changes: its heading at the top of the form, focus
    /// on its first control (More > Reading settings, hub 1198 #5).
    pub fn show_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jump.set(Some(READING_SECTION));
        self.reader_first.focus(window, cx);
        cx.notify();
    }

    /// Account block: which GitHub host, who is signed in here, where the
    /// token lives, and a way to forget it.
    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let detail = account_detail(
            self.live
                .as_ref()
                .map(|(via, login)| (*via, login.as_str())),
            self.account.as_ref(),
            self.auth
                .inline_token
                .as_ref()
                .map(|_| self.auth.provider.token_env()),
            &self.auth.host,
        );
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_end()
                    .child(heading("Account"))
                    .child(
                        div()
                            .text_size(type_size::CAPTION)
                            .text_color(muted)
                            .child(self.auth.host.clone()),
                    ),
            )
            .child(
                div()
                    .text_size(type_size::SMALL)
                    .text_color(muted)
                    .child(detail),
            )
            .when(
                self.ask.is_none() && (self.connected.is_some() || self.unused_token()),
                |block| {
                    block.child(
                        self.follow(
                            Row::Account,
                            h_flex()
                                .gap_2()
                                .when(self.connected.is_some(), |row| {
                                    row.child(
                                        crate::skin::quiet(Button::new("settings-disconnect"), cx)
                                            .small()
                                            .label("Disconnect…")
                                            .disabled(self.account_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.ask_disconnect(cx)
                                            })),
                                    )
                                })
                                .when(self.unused_token(), |row| {
                                    row.child(
                                        crate::skin::quiet(
                                            Button::new("settings-remove-token"),
                                            cx,
                                        )
                                        .small()
                                        .label("Remove unused token…")
                                        .disabled(self.account_busy)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.ask_remove_token(cx)),
                                        ),
                                    )
                                }),
                        ),
                    )
                },
            )
            .when_some(self.ask.as_ref(), |block, ask| {
                let yes = match ask.removal {
                    Removal::Account => "Disconnect",
                    Removal::UnusedToken(_) => "Remove token",
                };
                block
                    .child(div().text_size(type_size::SMALL).child(ask.text.clone()))
                    .child(
                        self.follow(
                            Row::Account,
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("settings-account-cancel")
                                        .small()
                                        .label("Cancel")
                                        .disabled(self.account_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ask = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("settings-account-confirm")
                                        .small()
                                        .danger()
                                        .label(yes)
                                        .disabled(self.account_busy)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.confirm_removal(cx)),
                                        ),
                                ),
                        ),
                    )
            })
            .when_some(self.account_message.clone(), |block, message| {
                block.child(
                    div()
                        .text_size(type_size::SMALL)
                        .text_color(muted)
                        .child(message),
                )
            })
    }

    /// A token is stored that the app is not using.
    fn unused_token(&self) -> bool {
        let inline = self.auth.inline_token.is_some();
        self.account.is_some()
            && !self
                .live
                .as_ref()
                .is_some_and(|(via, _)| uses_stored_token(*via, inline))
    }

    /// Say what a Disconnect removes, and ask.
    fn ask_disconnect(&mut self, cx: &mut Context<Self>) {
        let (Some(account), Some((via, _))) = (self.connected.clone(), self.live.clone()) else {
            return;
        };
        let auth = self.auth.clone();
        self.ask_with(cx, move || {
            let token = uses_stored_token(via, auth.inline_token.is_some());
            let kept = login_kept(via, &auth, token && gh_is_next(&auth));
            let host = ProviderKind::web_host(&account.host);
            Some(Ask {
                removal: Removal::Account,
                text: format!(
                    "{} {}",
                    words::disconnect_removes_text(&account.account, host, token),
                    words::disconnect_keeps_text(kept)
                ),
            })
        });
    }

    /// Say what goes with the stored token that is not in use, and ask.
    fn ask_remove_token(&mut self, cx: &mut Context<Self>) {
        let auth = self.auth.clone();
        let connected = self.connected.clone();
        self.ask_with(cx, move || {
            let stored = token_store(auth.store)
                .load(&auth.token_namespace())
                .ok()
                .flatten()?;
            let state_host = auth.provider.state_host(&auth.host);
            let files = unused_token_account(&stored, &state_host, connected.as_ref());
            Some(Ask {
                text: words::remove_unused_token_text(
                    stored.login.as_deref(),
                    &auth.host,
                    connected.as_ref().map(|live| live.account.as_str()),
                    files.is_some(),
                ),
                removal: Removal::UnusedToken(files),
            })
        });
    }

    /// Work out the question off the UI thread (it reads the keychain or the
    /// GitHub CLI's login), then show it.
    fn ask_with(
        &mut self,
        cx: &mut Context<Self>,
        question: impl FnOnce() -> Option<Ask> + Send + 'static,
    ) {
        self.account_busy = true;
        self.account_message = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ask = cx
                .background_executor()
                .spawn(async move { question() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.account_busy = false;
                if ask.is_none() {
                    this.account_message = Some("The stored token could not be read.".into());
                }
                this.ask = ask;
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.ask.take() else {
            return;
        };
        self.account_busy = true;
        cx.notify();
        let account = match ask.removal {
            // The app holds the rest of this account, so the app removes it
            // and answers with [`Self::disconnected`].
            Removal::Account => return cx.emit(SettingsEvent::Disconnect),
            Removal::UnusedToken(account) => account,
        };
        let auth = self.auth.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let store = token_store(auth.store);
                    let key = auth.token_namespace();
                    prmarmot_local::disconnect::disconnect(
                        account.as_ref(),
                        Some(StoredToken {
                            store: store.as_ref(),
                            key: &key,
                        }),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.account_busy = false;
                this.account_message = Some(match result {
                    Ok(()) => {
                        this.account_epoch += 1;
                        this.account = None;
                        format!("Removed the unused token. {}", this.revoke_text())
                    }
                    Err(kept) => format!("Not removed: {}", kept.lines().join("; ")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// The app's answer to [`SettingsEvent::Disconnect`].
    pub(crate) fn disconnected(&mut self, outcome: &Disconnected, cx: &mut Context<Self>) {
        self.account_busy = false;
        self.account_message = disconnected_text(outcome);
        if matches!(outcome, Disconnected::Done(_)) {
            let live = self.live.take();
            self.connected = None;
            let inline = self.auth.inline_token.is_some();
            if live.is_some_and(|(via, _)| uses_stored_token(via, inline)) {
                self.account_epoch += 1;
                self.account = None;
                self.account_message = self
                    .account_message
                    .take()
                    .map(|text| format!("{text} {}", self.revoke_text()));
            }
        }
        cx.notify();
    }

    /// Removing a token here does not revoke it. Revoking the grant at GitHub
    /// needs a client secret PR Marmot deliberately does not have, so we say
    /// where to do it rather than pretend the app can.
    fn revoke_text(&self) -> String {
        if self.auth.provider == ProviderKind::Github {
            format!(
                "To revoke PR Marmot's access at GitHub, visit \
                 https://{}/settings/applications.",
                self.auth.host
            )
        } else {
            format!(
                "The token still works on {} until you revoke it there.",
                self.auth.provider.display_name()
            )
        }
    }

    /// Section order: one list for every view, each section moved with its up
    /// and down buttons. The names and where each shows come from core, as
    /// the iPad's list does.
    fn render_section_order(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let last = self.section_order.kinds().len().saturating_sub(1);
        let noun = self.auth.provider.noun();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_end()
                    .child(heading("Section order"))
                    .child(
                        self.follow(
                            Row::SectionOrderReset,
                            Button::new("settings-section-order-reset")
                                .small()
                                .ghost()
                                .label("Reset to default")
                                .disabled(self.section_order.is_default())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.section_order = SectionOrder::default();
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(div().text_size(type_size::SMALL).text_color(muted).child(
                "The order sections come in, the same in every view; each view shows the ones it \
                 has. Saved as section_order in config.toml.",
            ))
            .children(
                self.section_order
                    .kinds()
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(ix, kind)| {
                        let name = section_name_for(kind, self.capabilities);
                        let views = noun.section_views_for(kind, self.capabilities);
                        crate::app::shots_drawn(name);
                        crate::app::shots_drawn(views);
                        self.follow_slot(
                            FOLLOW_SECTION_ROWS + ix,
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(14.))
                                        .text_color(muted)
                                        .child((ix + 1).to_string()),
                                )
                                .child(div().child(name))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(type_size::CAPTION)
                                        .text_color(muted)
                                        .child(views),
                                )
                                .child(
                                    Button::new(("settings-section-up", ix))
                                        .small()
                                        .ghost()
                                        .icon(IconName::ArrowUp)
                                        .accessibility_label(format!("Move {name} up"))
                                        .tooltip(format!("Move {name} up"))
                                        .disabled(ix == 0)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.section_order =
                                                this.section_order.moved(kind, true);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("settings-section-down", ix))
                                        .small()
                                        .ghost()
                                        .icon(IconName::ArrowDown)
                                        .accessibility_label(format!("Move {name} down"))
                                        .tooltip(format!("Move {name} down"))
                                        .disabled(ix == last)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.section_order =
                                                this.section_order.moved(kind, false);
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
    }

    fn field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        env_name: Option<&'static str>,
        cx: &App,
    ) -> impl IntoElement {
        let row = self.follow(
            field_row(label),
            v_flex()
                .gap_1()
                .child(
                    v_flex()
                        .gap_1()
                        .child(label)
                        .when_some(env_name, |row, name| {
                            row.child(
                                div()
                                    .text_size(type_size::CAPTION)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("Controlled by {name}")),
                            )
                        }),
                )
                .child(
                    Input::new(input)
                        .small()
                        .aria_label(label)
                        .when(label == "Refresh interval", |input| {
                            input.suffix(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("seconds"),
                            )
                        })
                        .disabled(env_name.is_some()),
                )
                .when(label == "Refresh interval", |field| {
                    field.child(
                        div()
                            .text_size(type_size::SMALL)
                            .text_color(cx.theme().muted_foreground)
                            .child("Minimum 30 seconds. Default 300 (5 minutes)."),
                    )
                })
                .when(self.error_field == Some(label), |field| {
                    field.child(
                        div()
                            .text_size(type_size::SMALL)
                            .text_color(cx.theme().danger)
                            .child(self.error.clone().unwrap_or_default()),
                    )
                }),
        );
        self.anchored(label, row)
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let noun = self.auth.provider.noun();
        let issue_env = self
            .env
            .issue_link
            .as_ref()
            .map(|_| "PRMARMOT_ISSUE_PATTERN + PRMARMOT_ISSUE_URL_TEMPLATE");
        let scrolls = self.scroll.max_offset().y > px(0.);
        v_flex()
            .track_focus(&self.focus_handle)
            // Tab moves focus after this; the next frame's probes see where
            // it went (GPUI Fast keeps this view's frame until notified).
            .capture_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "tab" {
                    cx.notify();
                }
            }))
            .max_h((window.viewport_size().height - px(190.)).min(px(500.)))
            .text_size(type_size::BODY)
            .child(
                v_flex()
                    .id("settings-scroll")
                    .min_h_0()
                    .gap_3()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr_1()
                    .when(!self.previewing, |form| form.child(
                        h_flex().gap_4().pb_3()
                            .child(img("branding/mascot.png").w(px(58.)).h(px(64.)).flex_shrink_0())
                            .child(v_flex().gap_1()
                                .child(div().text_size(type_size::DISPLAY).font_weight(FontWeight::SEMIBOLD).child("PR Marmot"))
                                .child(div().text_color(cx.theme().muted_foreground)
                                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))))),
                    )
                    .child(self.render_account(cx)))
                    .child(
                        v_flex()
                            .gap_2()
                            .when(!self.previewing && self.can_preview, |section| section.child(
                                self.follow(Row::Look, h_flex().justify_between().child(heading("Look")).child(
                                    Button::new("settings-preview").small().ghost()
                                        .label("Preview on board")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.previewing = true;
                                            this.scroll.set_offset(gpui::point(px(0.), px(0.)));
                                            cx.emit(SettingsEvent::Preview);
                                            cx.notify();
                                        })),
                                )),
                            ))
                            .child(
                                self.follow(Row::Appearance, h_flex()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child("Appearance")
                                            .when_some(self.env.theme.as_ref(), |row, _| {
                                                row.child(
                                                    div()
                                                        .text_size(type_size::CAPTION)
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child("Controlled by PRMARMOT_THEME"),
                                                )
                                            }),
                                    )
                                    .child(
                                        ButtonGroup::new("settings-theme")
                                            .small()
                                            .compact()
                                            .disabled(self.env.theme.is_some())
                                            .child(segment(
                                                Button::new("settings-theme-system").label("System"),
                                                self.theme == ThemePref::System,
                                                cx,
                                            ))
                                            .child(segment(
                                                Button::new("settings-theme-light").label("Light"),
                                                self.theme == ThemePref::Light,
                                                cx,
                                            ))
                                            .child(segment(
                                                Button::new("settings-theme-dark").label("Dark"),
                                                self.theme == ThemePref::Dark,
                                                cx,
                                            ))
                                            .on_click(cx.listener(
                                                |this, selected: &Vec<usize>, _, cx| {
                                                    this.theme = match selected.first() {
                                                        Some(1) => ThemePref::Light,
                                                        Some(2) => ThemePref::Dark,
                                                        _ => ThemePref::System,
                                                    };
                                                    cx.emit(SettingsEvent::LookChanged);
                                                    cx.notify();
                                                },
                                            )),
                                    )),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .child("Skin")
                                    .child(self.follow(Row::Skin, h_flex().gap_3().children(
                                        Skin::ALL.into_iter().enumerate().map(|(ix, skin)| {
                                            self.skin_choice(ix, skin, cx)
                                        }),
                                    )))
                                    // A caption reads as one paragraph under
                                    // its row, from the label column across
                                    // the dialog (a long themes path wrapped
                                    // to five right-aligned lines).
                                    .child(
                                        div()
                                            .text_size(type_size::CAPTION)
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Classic fills the window with the table. Glacier sets it on a rounded sheet with a little air around it."),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        self.follow(Row::Colours, h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child("Colours")
                                            .child(
                                                div()
                                                    .w(px(220.))
                                                    .child(Select::new(&self.colors_select).small().accessibility_label("Colours")),
                                            )),
                                    )
                                    // The themes folder is a button, not a
                                    // path in prose (critique 2026-10-21:
                                    // a raw /var/folders path).
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_end()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_size(type_size::CAPTION)
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("Classic, Studio and Mineral are built in. A theme file saved in the themes folder is listed here by its name."),
                                            )
                                            .child(
                                                self.follow(Row::ThemesFolder, Button::new("show-themes-folder")
                                                    .xsmall()
                                                    .ghost()
                                                    .flex_shrink_0()
                                                    .label("Show folder")
                                                    .tooltip(home_relative(&prmarmot_local::themes::themes_dir()))
                                                    .on_click(|_, _, cx| {
                                                        crate::open::open_folder(cx, &prmarmot_local::themes::themes_dir());
                                                    })),
                                            ),
                                    ),
                            )
                            .children(self.look_warnings().into_iter().map(|warning| {
                                div()
                                    .text_size(type_size::CAPTION)
                                    .text_color(cx.theme().warning)
                                    .child(warning)
                            })),
                    )
                    .when(!self.previewing, |form| form
                    // Suggestions only ever name reviewers for a PR nobody
                    // was asked to review, which a provider without
                    // reviewer requests never says; the saved value stays.
                    .when(self.capabilities.reviewer_requests, |form| {
                        crate::app::shots_drawn("reviewer-suggestions");
                        form.child(self.field(
                            "Reviewer suggestions",
                            &self.reviewers,
                            self.env
                                .reviewers
                                .as_ref()
                                .map(|_| "PRMARMOT_DEFAULT_REVIEWERS"),
                            cx,
                        ))
                        .child(div().text_size(type_size::SMALL).text_color(cx.theme().muted_foreground)
                            .child(default_reviewers_help(self.auth.provider)))
                    })
                    .child(self.field(
                        "Refresh interval",
                        &self.refresh,
                        self.env.refresh_secs.map(|_| "PRMARMOT_REFRESH_SECS"),
                        cx,
                    ))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(heading("Details position"))
                            .child(
                                self.follow(Row::DetailsPosition, ButtonGroup::new("settings-details-position")
                                    .small()
                                    .compact()
                                    .children(DetailsPosition::ALL.into_iter().enumerate().map(|(ix, position)| {
                                        segment(
                                            Button::new(("settings-details", ix)).label(match position {
                                                DetailsPosition::Auto => "Automatic",
                                                DetailsPosition::Bottom => "Bottom",
                                                DetailsPosition::Right => "Right",
                                            }),
                                            self.details_position == position,
                                            cx,
                                        )
                                    }))
                                    .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                                        if let Some(&ix) = selected.first() {
                                            this.details_position = DetailsPosition::ALL[ix];
                                            cx.notify();
                                        }
                                    }))),
                            )
                            .child(
                                div()
                                    .text_size(type_size::CAPTION)
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Automatic puts Details on the right when the window is wide enough to keep the full table beside it."),
                            ),
                    )
                    .when(self.reads_changes, |form| form.child(self.render_reader(cx)))
                    .child(self.render_section_order(cx))
                    .child(self.render_saved_filters(cx))
                    .child(
                        self.follow(Row::Notifications, h_flex()
                            .justify_between()
                            .child("Desktop notifications")
                            .child(
                                segment(Button::new("settings-notifications"), self.notifications, cx)
                                    .small()
                                    .accessibility_label("Desktop notifications")
                                    .label(if self.notifications { "On" } else { "Off" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.notifications = !this.notifications;
                                        cx.notify();
                                    })),
                            )),
                    )
                    .child(
                        self.follow(Row::NotificationSound, h_flex()
                            .justify_between()
                            .child("Notification sound")
                            .child(
                                segment(Button::new("settings-notification-sound"), self.notification_sound, cx)
                                    .small()
                                    .accessibility_label("Notification sound")
                                    .disabled(!self.notifications)
                                    .label(if self.notification_sound { "On" } else { "Off" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.notification_sound = !this.notification_sound;
                                        cx.notify();
                                    })),
                            )),
                    )
                    .child(
                        self.follow(Row::DockBadge, h_flex()
                            .justify_between()
                            .child("Dock attention badge")
                            .child(
                                segment(Button::new("settings-dock-badge"), self.dock_badge, cx)
                                    .small()
                                    .accessibility_label("Dock attention badge")
                                    .label(if self.dock_badge { "On" } else { "Off" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dock_badge = !this.dock_badge;
                                        cx.notify();
                                    })),
                            )),
                    )
                    .child(
                        self.follow(Row::UpdateChecks, h_flex()
                            .justify_between()
                            .child("Check for updates automatically")
                            .child(
                                segment(Button::new("settings-automatic-update-checks"), self.automatic_update_checks, cx)
                                    .small()
                                    .accessibility_label("Check for updates automatically")
                                    .label(if self.automatic_update_checks { "On" } else { "Off" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.automatic_update_checks =
                                            !this.automatic_update_checks;
                                        cx.notify();
                                    })),
                            )),
                    )
                    .child(
                        self.follow(Row::Advanced, h_flex().child(Button::new("settings-advanced")
                            .small()
                            .ghost()
                            .icon(if self.advanced {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label("Advanced")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.advanced = !this.advanced;
                                cx.notify();
                            })))),
                    )
                    .when(self.advanced, |form| {
                        form.child(
                            self.follow(Row::NotifyAll, h_flex()
                                .justify_between()
                                .child(noun.choose("Notify for every PR entering Needs action", "Notify for every MR entering Needs action"))
                                .child(
                                    segment(Button::new("settings-notify-all"), self.notify_all_needs_action, cx)
                                        .small()
                                            .label(if self.notify_all_needs_action {
                                            "On"
                                        } else {
                                            "Off"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notify_all_needs_action =
                                                !this.notify_all_needs_action;
                                            cx.notify();
                                        })),
                                )),
                        )
                                .child(div().text_size(type_size::SMALL).text_color(cx.theme().muted_foreground)
                                    .child("Off by default. Watches remain independent."))
                                .child(self.field(
                                    "Issue ID regular expression",
                                    &self.issue_pattern,
                                    issue_env,
                                    cx,
                                ))
                                .child(self.field(
                                    "Issue URL template",
                                    &self.issue_url,
                                    issue_env,
                                    cx,
                                ))
                                .child(div().text_size(type_size::SMALL).text_color(cx.theme().muted_foreground)
                                    .child("Use {id} for the matched issue ID. Clear both fields to disable issue links."))
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(heading("Config file"))
                                        .child(
                                            div()
                                                .text_size(type_size::CAPTION)
                                                .text_color(cx.theme().muted_foreground)
                                                .child(self.path.clone()),
                                        )
                                        .child(
                                            self.follow(Row::ConfigPath, h_flex().child(crate::skin::quiet(Button::new("settings-copy-path"), cx)
                                                .small()
                                                .label(if self.path_copied { "Copied" } else { "Copy path" })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(this.path.clone()),
                                                    );
                                                    this.path_copied = true;
                                                    cx.notify();
                                                })))),
                                        ),
                                )
                    })),
            )
            .when_some(self.error.clone().filter(|_| self.error_field.is_none()), |form, error| {
                form.child(div().mt_3().text_color(cx.theme().danger).child(error))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_end()
                    .gap_2()
                    .mt_4()
                    // When the form scrolls, a hairline says the content goes
                    // on under the buttons (critique S1: "Refresh interval"
                    // was cut with no cue). The scroll's range is the last
                    // frame's, which is fine: the form's height only changes
                    // with Advanced.
                    .when(scrolls, |row| {
                        row.border_t_1().border_color(cx.theme().border).pt_3().mt_3()
                    })
                    .when(self.previewing, |row| row.child(
                        Button::new("settings-back").ghost().label("Back to Settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.previewing = false;
                                cx.emit(SettingsEvent::Back);
                                cx.notify();
                            })),
                    ).child(div().flex_1()))
                    .child(
                        crate::skin::quiet(Button::new("settings-cancel"), cx)
                            .label("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Cancel))),
                    )
                    .child(
                        Button::new("settings-save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

/// The diff reader's section of Settings: only options the reader really
/// has (hub 1160).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReaderSection {
    split: bool,
    syntax: bool,
    resolved: bool,
    comments: ReaderComments,
    colors: ReaderColors,
}

impl ReaderSection {
    fn from_file(file: &prmarmot_local::config::FileConfig) -> Self {
        Self {
            split: prmarmot_local::config::reader_split(file),
            syntax: prmarmot_local::config::reader_syntax(file),
            resolved: prmarmot_local::config::reader_resolved(file),
            comments: prmarmot_local::config::reader_comments(file),
            colors: prmarmot_local::config::reader_colors(file),
        }
    }
}

impl SettingsView {
    fn render_reader(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = cx.theme().muted_foreground;
        let caption = |text: gpui::SharedString| {
            div()
                .text_size(type_size::CAPTION)
                .text_color(muted)
                .child(text)
        };
        let reader = self.reader.clone();
        // One switch, one Tab stop: it reads On or Off, says its state to
        // assistive technology as a toggle named for the setting, and Space
        // or a click changes it.
        let switch = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            segment(Button::new(id), on, cx)
                .small()
                .accessibility_label(label)
                .label(if on { "On" } else { "Off" })
        };
        let syntax = switch(
            "settings-reader-syntax",
            reader_copy::SETTINGS_SYNTAX,
            reader.syntax,
            cx,
        )
        .track_focus(&self.reader_first)
        .on_click(cx.listener(|this, _, _, cx| this.toggle_syntax(cx)));
        let resolved = switch(
            "settings-reader-resolved",
            reader_copy::SETTINGS_RESOLVED,
            reader.resolved,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.reader.resolved = !this.reader.resolved;
            cx.notify();
        }));
        let layout = ButtonGroup::new("settings-reader-layout")
            .small()
            .compact()
            .child(segment(
                Button::new("settings-reader-unified").label(reader_copy::LAYOUT_UNIFIED),
                !reader.split,
                cx,
            ))
            .child(segment(
                Button::new("settings-reader-split").label(reader_copy::LAYOUT_SPLIT),
                reader.split,
                cx,
            ))
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if let Some(&ix) = selected.first() {
                    this.reader.split = ix == 1;
                    cx.notify();
                }
            }));
        let comments = ButtonGroup::new("settings-reader-comments")
            .small()
            .compact()
            .children(
                ReaderComments::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(ix, mode)| {
                        segment(
                            Button::new(("settings-reader-comments", ix)).label(match mode {
                                ReaderComments::Expanded => reader_copy::COMMENTS_MODE_EXPANDED,
                                ReaderComments::Collapsed => reader_copy::COMMENTS_MODE_COLLAPSED,
                                ReaderComments::Hidden => reader_copy::COMMENTS_MODE_HIDDEN,
                            }),
                            reader.comments == mode,
                            cx,
                        )
                    }),
            )
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if let Some(&ix) = selected.first() {
                    this.reader.comments = ReaderComments::ALL[ix];
                    cx.notify();
                }
            }));
        let colours = div().w(px(220.)).child(
            Select::new(&self.diff_select)
                .small()
                .accessibility_label(reader_copy::SETTINGS_DIFF_COLOURS),
        );
        let section = v_flex()
            .child(heading(READING_SECTION))
            // The working sample, directly above the two controls that
            // change it.
            .child(div().mt(px(10.)).mb(px(14.)).child(self.diff_preview(cx)))
            // A row and its help are one part for focus-follow: Tab into
            // the row shows both when they fit.
            .child(
                self.follow(
                    Row::ReaderSyntax,
                    v_flex()
                        .child(reading_row(
                            reader_copy::SETTINGS_SYNTAX,
                            "reading-syntax-control",
                            syntax,
                        ))
                        .child(caption(prmarmot_core::reader::copy::syntax_bound().into())),
                ),
            )
            .child(self.follow(
                Row::ReaderColors,
                reading_row(
                    reader_copy::SETTINGS_DIFF_COLOURS,
                    "reading-colours-control",
                    colours,
                ),
            ))
            .child(
                h_flex()
                    .justify_between()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(caption(diff_colors_caption(&reader.colors).into())),
                    )
                    .child(
                        self.follow(
                            Row::DiffSchemesFolder,
                            Button::new("show-diff-schemes-folder")
                                .xsmall()
                                .ghost()
                                .flex_shrink_0()
                                .label("Open schemes folder")
                                .tooltip(
                                    home_relative(&prmarmot_local::diff_schemes::schemes_dir()),
                                )
                                .on_click(|_, _, cx| {
                                    let dir = prmarmot_local::diff_schemes::schemes_dir();
                                    // Asked for by name: an empty folder to
                                    // drop a file into, not a Finder error.
                                    let _ = std::fs::create_dir_all(&dir);
                                    crate::open::open_folder(cx, &dir);
                                }),
                        ),
                    ),
            )
            .children(self.diff_warnings(cx).into_iter().map(|warning| {
                div()
                    .text_size(type_size::CAPTION)
                    .text_color(cx.theme().warning)
                    .child(warning)
            }))
            // How a reader opens, under a hairline and a quiet name.
            .child(
                div()
                    .relative()
                    .mt(px(10.))
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(type_size::SMALL)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(READER_GROUP)
                    .children(crate::app::shots_probe("reading-reader-heading")),
            )
            .child(
                self.follow(
                    Row::ReaderLayout,
                    v_flex()
                        .child(reading_row(
                            reader_copy::SETTINGS_LAYOUT,
                            "reading-layout-control",
                            layout,
                        ))
                        .child(caption(reader_copy::SETTINGS_LAYOUT_HELP.into())),
                ),
            )
            .child(self.follow(
                Row::ReaderResolved,
                reading_row(
                    reader_copy::SETTINGS_RESOLVED,
                    "reading-resolved-control",
                    resolved,
                ),
            ))
            .child(
                self.follow(
                    Row::ReaderComments,
                    v_flex()
                        .child(reading_row(
                            reader_copy::SETTINGS_COMMENTS,
                            "reading-comments-control",
                            comments,
                        ))
                        .child(
                            div()
                                .relative()
                                .child(caption(reader_copy::SETTINGS_COMMENTS_HELP.into()))
                                .children(crate::app::shots_probe("reading-comments-caption")),
                        ),
                ),
            );
        self.anchored(READING_SECTION, section)
    }
}

#[cfg(all(test, feature = "shots"))]
impl SettingsView {
    /// Choose a Diff colours entry by its label, as its Select's Confirm
    /// does (the reader's colours on the draft, the picker showing it).
    pub(crate) fn shots_pick_diff(
        &mut self,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = self
            .diff_choices
            .iter()
            .position(|(each, _)| each == label)
            .unwrap_or_else(|| panic!("no Diff colours choice {label:?}"));
        self.diff_select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(ix)), window, cx)
        });
        // The Confirm route itself: the draft, and LookChanged for whoever
        // applies the preview.
        assert!(self.choose_diff(label, cx));
    }

    /// Syntax colouring switched, as a click on its other choice does.
    pub(crate) fn shots_toggle_syntax(&mut self, cx: &mut Context<Self>) {
        self.toggle_syntax(cx);
    }

    /// Opens at Reading changes, as More > Reading settings does.
    pub(crate) fn shots_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_reading(window, cx);
    }

    /// The Reading changes row holding focus, by its readback name, and
    /// whether that is the section's first control.
    pub(crate) fn shots_reading_focus(
        &self,
        window: &Window,
        cx: &App,
    ) -> (Option<&'static str>, bool) {
        let row = READING_ROWS
            .iter()
            .find(|(row, _)| self.follow[*row as usize].contains_focused(window, cx))
            .map(|(_, key)| *key);
        (row, self.reader_first.is_focused(window))
    }

    /// Focus on the section's last row, as Tab would put it there.
    pub(crate) fn shots_focus_reading_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow[Row::ReaderComments as usize].focus(window, cx);
        cx.notify();
    }

    /// Focus into a Reading changes row by its readback name, as Tab
    /// arriving at it would: the row itself, ahead of its controls.
    pub(crate) fn shots_focus_reading_row(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (row, _) = READING_ROWS
            .iter()
            .find(|(_, each)| *each == key)
            .unwrap_or_else(|| panic!("no Reading changes row {key:?}"));
        self.follow[*row as usize].focus(window, cx);
        cx.notify();
    }

    /// Focus on the section's first control, as More > Reading settings
    /// puts it there.
    pub(crate) fn shots_focus_reading_first(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reader_first.focus(window, cx);
        cx.notify();
    }

    /// Scrolls past the section order list (`sections`) or to the Refresh
    /// interval field (`refresh`), as Tab arriving there would.
    pub(crate) fn shots_focus(&mut self, row: &str, window: &mut Window, cx: &mut Context<Self>) {
        let row = match row {
            "sections" => Row::Notifications,
            "refresh" => Row::Refresh,
            other => panic!("no Settings row {other:?}"),
        };
        self.follow[row as usize].focus(window, cx);
        cx.notify();
    }

    /// The Account block's question and its last message, and whether it is
    /// working on either.
    pub(crate) fn shots_account(&self) -> (Option<String>, Option<String>, bool) {
        (
            self.ask.as_ref().map(|ask| ask.text.clone()),
            self.account_message.clone(),
            self.account_busy,
        )
    }

    /// Whether Disconnect… and Remove unused token… are offered.
    pub(crate) fn shots_account_offers(&self) -> (bool, bool) {
        (self.connected.is_some(), self.unused_token())
    }

    /// Disconnect… or Remove unused token… pressed.
    pub(crate) fn shots_ask_removal(&mut self, unused_token: bool, cx: &mut Context<Self>) {
        if unused_token {
            self.ask_remove_token(cx);
        } else {
            self.ask_disconnect(cx);
        }
    }

    /// Typing in the Refresh interval field, focus still in it.
    pub(crate) fn shots_edit_refresh(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value(text.to_owned(), window, cx);
        });
    }

    /// The question's yes pressed.
    pub(crate) fn shots_confirm_removal(&mut self, cx: &mut Context<Self>) {
        self.confirm_removal(cx);
    }

    /// The draft's Syntax colouring and Include resolved threads.
    pub(crate) fn shots_reading_switches(&self) -> (bool, bool) {
        (self.reader.syntax, self.reader.resolved)
    }

    /// Where the form's visible stretch ends: the footer starts below it.
    pub(crate) fn shots_form_bottom(&self) -> f32 {
        f32::from(self.scroll.bounds().bottom())
    }

    /// The draft's diff colours.
    pub(crate) fn shots_diff(&self) -> &ReaderColors {
        &self.reader.colors
    }
}

/// The Diff colours choice that draws in the colour set's own inks; no
/// user scheme may take its name (`SchemeListing::reserve`).
pub(crate) const APP_COLOURS: &str = reader_copy::APP_COLOURS;

/// A built-in diff colours choice as Settings names it.
fn code_colors_label(colors: &ReaderColors) -> &'static str {
    match colors {
        ReaderColors::App => APP_COLOURS,
        scheme => scheme.built_in().map_or(APP_COLOURS, |scheme| scheme.name),
    }
}

/// The Diff colours picker: Use app colours and the built-ins, then every
/// scheme in the diffs folder by its label (`Sea glass · light only`).
fn diff_choices(look: &crate::skin::Look) -> Vec<(String, ReaderColors)> {
    let mut choices: Vec<(String, ReaderColors)> = ReaderColors::BUILT_IN
        .iter()
        .map(|colors| (code_colors_label(colors).to_owned(), colors.clone()))
        .collect();
    for scheme in &look.diff_schemes.schemes {
        let label = scheme.label();
        // One choice per label: the picker's Confirm finds a label's first.
        // The listing already left out names taken by a built-in choice
        // (with a line saying so); a one-sided label can still match.
        if choices
            .iter()
            .any(|(each, _)| each.eq_ignore_ascii_case(&label))
        {
            continue;
        }
        choices.push((label, ReaderColors::User(scheme.stem.clone())));
    }
    choices
}

/// The caption under Diff colours. Blue/orange is described by what it
/// draws, with no claim about who it suits (hub 1229 #3).
fn diff_colors_caption(colors: &ReaderColors) -> String {
    let what = match colors {
        ReaderColors::BlueOrange => "Blue/orange: blue additions, orange deletions. ",
        _ => "",
    };
    format!(
        "{what}Changes the diff in light and dark, not the board or your \
         colour set. Add scheme files to this folder to list them here by \
         name."
    )
}

impl SettingsView {
    /// A one-sided scheme's other appearance, and what the diffs folder
    /// could not provide. Three lines at most.
    fn diff_warnings(&self, cx: &Context<Self>) -> Vec<String> {
        let dark = cx.theme().mode.is_dark();
        let mut warnings: Vec<String> = match &self.reader.colors {
            ReaderColors::User(stem) => self
                .look
                .diff_schemes
                .find(stem)
                .and_then(|scheme| scheme.missing_variant(dark))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        warnings.extend(self.look.diff_schemes.problems.iter().cloned());
        warnings.truncate(3);
        warnings
    }

    /// Syntax colouring on the draft; the preview follows it.
    fn toggle_syntax(&mut self, cx: &mut Context<Self>) {
        self.reader.syntax = !self.reader.syntax;
        cx.notify();
    }

    /// One replaced line as the chosen colours draw it, on the colour set
    /// on screen: the removed row, the added row, the changed word in each.
    fn diff_preview(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let mut look = (*self.look).clone();
        look.code = self.reader.colors.clone();
        let scheme = look.diff_scheme(theme.mode.is_dark());
        let code_look = crate::design::code_look(theme);
        // [row, word fill, word ink] per side, as the reader draws them.
        let sides = match crate::code_colors::line_fills(scheme.as_ref(), code_look) {
            Some(drawn) => {
                let chosen = scheme.as_ref().and_then(|scheme| scheme.word_ink);
                let side = |row: u32, word: u32| {
                    [
                        crate::design::opaque(row),
                        crate::design::opaque(word),
                        crate::design::opaque(crate::code_colors::word_ink(
                            code_look[1],
                            chosen,
                            word,
                        )),
                    ]
                };
                [
                    side(drawn.removed, drawn.removed_word),
                    side(drawn.added, drawn.added_word),
                ]
            }
            None => {
                let side = |status: gpui::Hsla| {
                    let (word, ink) =
                        crate::design::word_fill(theme.background, theme.foreground, status);
                    [status.opacity(0.12), word, ink]
                };
                [side(theme.danger), side(theme.success)]
            }
        };
        // The draft's inks for this appearance, as the reader will draw them
        // (Amp 1244 #4): a scheme's own syntax, else the app's; with Syntax
        // colouring off the code is plain and only the fills stay.
        let ink = |style: Option<gpui_component::highlighter::ThemeStyle>| {
            style
                .and_then(|style| gpui::HighlightStyle::from(style).color)
                .unwrap_or(theme.foreground)
        };
        let (property, string) = if !self.reader.syntax {
            (theme.foreground, theme.foreground)
        } else if let Some(own) = crate::code_colors::code_syntax(scheme.as_ref(), code_look) {
            (ink(own.property), ink(own.string))
        } else {
            let app = &theme.highlight_theme.style.syntax;
            (ink(app.property), ink(app.string))
        };
        // A row of the sample: its number right-aligned in its column, the
        // sign in its own, then the code.
        let line = |number: &'static str, sign: &'static str, sign_ink, row: Option<gpui::Hsla>| {
            h_flex()
                .h(px(20.))
                .when_some(row, |line, row| line.bg(row))
                .child(
                    div()
                        .w(px(40.))
                        .pr(px(10.))
                        .flex()
                        .justify_end()
                        .text_color(theme.muted_foreground)
                        .child(number),
                )
                .child(
                    div()
                        .w(px(18.))
                        .flex()
                        .justify_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(sign_ink)
                        .child(sign),
                )
        };
        let changed = |number: &'static str,
                       sign: &'static str,
                       sign_ink: gpui::Hsla,
                       digit: &'static str,
                       [row, word, word_ink]: [gpui::Hsla; 3]| {
            line(number, sign, sign_ink, Some(row)).child(
                h_flex()
                    .child(div().text_color(property).child("version"))
                    .child(div().text_color(theme.foreground).child(" = "))
                    .child(div().text_color(string).child("\"0.28."))
                    .child(div().bg(word).text_color(word_ink).child(digit))
                    .child(div().text_color(string).child("\"")),
            )
        };
        let context = |number: &'static str, key: &'static str, value: &'static str| {
            line(number, "", theme.foreground, None).child(
                h_flex()
                    .child(div().text_color(property).child(key))
                    .child(div().text_color(theme.foreground).child(" = "))
                    .child(div().text_color(string).child(value)),
            )
        };
        v_flex()
            .id("diff-colours-preview")
            .relative()
            .children(crate::app::shots_probe("reading-sample"))
            .role(gpui::accesskit::Role::Image)
            .aria_label("Preview of one replaced line in these diff colours")
            .w_full()
            .rounded(theme.radius_lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .font_family(theme.mono_font_family.clone())
            .text_size(type_size::CAPTION)
            .child(
                h_flex()
                    .h(px(26.))
                    .px(px(10.))
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.muted.opacity(0.35))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child("Cargo.toml"),
            )
            .child(
                line("124", "", theme.foreground, None)
                    .child(div().text_color(theme.foreground).child("[package]")),
            )
            .child(context("125", "name", "\"parser\""))
            .child(changed("126", "-", theme.danger, "5", sides[0]))
            .child(changed("126", "+", theme.success, "6", sides[1]))
            .child(context("127", "edition", "\"2021\""))
            .into_any_element()
    }
}

fn validate_refresh(value: &str) -> Result<u64, String> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| "Refresh interval must be a whole number of seconds".to_owned())
        .and_then(|secs| {
            (secs >= 30)
                .then_some(u64::from(secs))
                .ok_or_else(|| "Refresh interval must be at least 30 seconds".to_owned())
        })
}

fn validate_reviewers(value: &str, provider: &str) -> Result<Vec<String>, String> {
    let mut reviewers = Vec::new();
    for raw in value.split(',') {
        let login = raw.trim();
        if login.is_empty() {
            continue;
        }
        let valid = login.len() <= 39
            && !login.starts_with('-')
            && !login.ends_with('-')
            && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(if provider == prmarmot_core::provider::GITHUB_NAME {
                format!("Invalid GitHub username: {login}")
            } else {
                format!("Reviewer suggestions accept up to 39 letters, digits or internal hyphens: {login}")
            });
        }
        if !reviewers
            .iter()
            .any(|saved: &String| saved.eq_ignore_ascii_case(login))
        {
            reviewers.push(login.to_owned());
        }
    }
    Ok(reviewers)
}

#[derive(Debug)]
struct FieldError {
    field: &'static str,
    message: String,
}

/// Core's check and core's words (`issue_link_problem`), the ones the iPad
/// shows too; this only says which field to mark.
fn validate_issue_link(pattern: &str, url: &str) -> Result<Option<(String, String)>, FieldError> {
    match issue_link_problem(pattern, url) {
        Some(problem) => Err(FieldError {
            field: match problem.field {
                IssueLinkField::Pattern => "Issue ID regular expression",
                IssueLinkField::Url => "Issue URL template",
            },
            message: problem.message,
        }),
        None if pattern.is_empty() => Ok(None),
        None => Ok(Some((pattern.to_owned(), url.to_owned()))),
    }
}

/// Settings' Default reviewers help. GitLab's lookup is the full project
/// path, then its top-level namespace (`BoardConfig::suggested_reviewers`:
/// the whole key, then its first segment; never a subgroup in between).
fn default_reviewers_help(provider: prmarmot_local::config::ProviderKind) -> &'static str {
    if provider == prmarmot_local::config::ProviderKind::Gitlab {
        "Comma-separated usernames, a hint only — no assignments or CODEOWNERS. Used when no \
         [repo_reviewers] entry in config.toml matches the full project path or its top-level \
         namespace. Leave empty for generic hints."
    } else {
        "Comma-separated usernames, a hint only — no assignments or CODEOWNERS. Used where no \
         [repo_reviewers] entry in config.toml matches the owner or repository. Leave empty for \
         generic hints."
    }
}

#[cfg(test)]
mod tests {

    /// GitHub's help is what it was; GitLab's states its lookup: the full
    /// project path, then its top-level namespace.
    #[test]
    fn default_reviewers_help_states_the_forges_lookup() {
        use prmarmot_local::config::ProviderKind;
        let github = "Comma-separated usernames, a hint only — no assignments or CODEOWNERS. Used where no [repo_reviewers] entry in config.toml matches the owner or repository. Leave empty for generic hints.";
        assert_eq!(super::default_reviewers_help(ProviderKind::Github), github);
        assert_eq!(super::default_reviewers_help(ProviderKind::Pushin), github);
        assert_eq!(
            super::default_reviewers_help(ProviderKind::Gitlab),
            "Comma-separated usernames, a hint only — no assignments or CODEOWNERS. Used when no [repo_reviewers] entry in config.toml matches the full project path or its top-level namespace. Leave empty for generic hints."
        );
    }
    use super::*;

    /// Hub 1203 C: Tab scrolls just enough to show the focused control and
    /// its ring inside the form; a control already in view never moves.
    /// S10 (review 11fc2f9): a field error or More > Reading settings
    /// brings its part to the top wherever it sits now, measured from the
    /// part itself; the form never scrolls past either end.
    #[test]
    fn a_jump_brings_its_part_to_the_top_within_the_form() {
        let view = Viewport {
            top: 100.,
            bottom: 600.,
            max: 900.,
        };
        // A part 400 below the form's top, the form at its top.
        assert_eq!(to_top(view, 500., 0.), -400.);
        // Already scrolled 300: it moves the rest of the way.
        assert_eq!(to_top(view, 200., -300.), -400.);
        // Near the end: as far as the form goes.
        assert_eq!(to_top(view, 1_200., 0.), -900.);
        // Above the view: back up.
        assert_eq!(to_top(view, 50., -300.), -250.);
    }

    #[test]
    fn focus_follow_scrolls_only_as_far_as_the_control_needs() {
        // A viewport from 100 to 400, scrolled 0 of a possible 600.
        let view = Viewport {
            top: 100.,
            bottom: 400.,
            max: 600.,
        };
        // In view, ring included: nothing moves (no recentring).
        assert_eq!(reveal(view, 150., 180., 0.), None);
        // Below: just far enough that its bottom and ring clear the edge.
        assert_eq!(
            reveal(view, 420., 450., 0.),
            Some(-(450. + RING_MARGIN - 400.))
        );
        // Above, while scrolled down 200: up just to its top and ring.
        assert_eq!(
            reveal(view, 60., 90., -200.),
            Some(-200. + (100. - (60. - RING_MARGIN)))
        );
        // Never past either end.
        assert_eq!(reveal(view, 980., 1010., 0.), Some(-600.));
        assert_eq!(reveal(view, 98., 130., -1.), Some(0.));
        // Taller than the viewport: its top shows.
        assert_eq!(
            reveal(view, 500., 900., 0.),
            Some(-(500. - RING_MARGIN - 100.))
        );
        // Touching the ring's edge counts as in view.
        assert_eq!(
            reveal(view, 100. + RING_MARGIN, 400. - RING_MARGIN, 0.),
            None
        );
    }

    /// A manual scroll leaves focus where it was, so nothing is revealed and
    /// nothing scrolls back; a new focus is revealed once.
    #[test]
    fn only_a_focus_move_reveals_a_row() {
        assert!(focus_moved(Some(&1), None));
        assert!(focus_moved(Some(&2), Some(&1)));
        assert!(!focus_moved(Some(&1), Some(&1)));
        assert!(!focus_moved::<i32>(None, Some(&1)));
    }

    /// Every row the form wraps has a handle, the section rows included.
    #[test]
    fn every_followed_row_has_its_own_handle() {
        // The fixed rows are a Row each (unique by construction; an unused
        // one fails the build's dead-code lint), then the sections.
        let sections = prmarmot_core::layout::SectionOrder::default().kinds().len();
        assert!(FOLLOW_SECTION_ROWS + sections <= MAX_FOLLOW_ROWS);
    }

    fn auth(inline: Option<&str>) -> AuthSettings {
        AuthSettings {
            provider: Default::default(),
            host: "github.com".into(),
            client_id: "id".into(),
            mode: Default::default(),
            store: Default::default(),
            inline_token: inline.map(str::to_owned),
        }
    }

    #[test]
    fn settings_opens_with_the_token_it_connected_with_without_asking_the_keychain() {
        let device = (Connection::Device, "octocat".to_owned());
        let assumed = assumed_account(Some(&device), &auth(None)).unwrap();
        assert_eq!(assumed.who, "octocat");
        assert_eq!(assumed.how, "signed in with GitHub");
        let pat = (Connection::Token, "octocat".to_owned());
        assert_eq!(
            assumed_account(Some(&pat), &auth(None)).unwrap().how,
            "a personal access token"
        );
        // The GitHub CLI or PRMARMOT_TOKEN say nothing about what is stored:
        // the background read answers that.
        let gh = (Connection::GhCli, "octocat".to_owned());
        assert_eq!(assumed_account(Some(&gh), &auth(None)), None);
        assert_eq!(assumed_account(Some(&pat), &auth(Some("t"))), None);
        assert_eq!(assumed_account(None, &auth(None)), None);
    }

    #[test]
    fn the_account_block_names_the_live_sign_in_and_an_unused_token() {
        let stored = StoredAccount {
            who: "octo".into(),
            how: "signed in with GitHub",
            place: "the macOS keychain".into(),
        };
        let gh = Some((Connection::GhCli, "octo"));
        assert_eq!(
            account_detail(gh, None, None, "github.com"),
            "Using your GitHub CLI login as octo."
        );
        let both = account_detail(gh, Some(&stored), None, "github.com");
        assert!(
            both.starts_with("Using your GitHub CLI login as octo."),
            "{both}"
        );
        assert!(both.contains("is unused"), "{both}");
        assert!(both.contains("you can remove it on its own"), "{both}");
        assert_eq!(
            account_detail(
                Some((Connection::Device, "octo")),
                Some(&stored),
                None,
                "github.com"
            ),
            "Using a stored token as octo (signed in with GitHub). Token in the macOS keychain."
        );
        assert_eq!(
            account_detail(None, None, None, "ghe.acme.test"),
            "Not signed in to ghe.acme.test."
        );
        let token = Some((Connection::Token, "octo"));
        let inline = Some("PRMARMOT_TOKEN");
        assert!(account_detail(token, None, inline, "github.com").contains("PRMARMOT_TOKEN"));
        assert_eq!(
            account_detail(token, Some(&stored), inline, "github.com"),
            "Using the token from PRMARMOT_TOKEN as octo."
        );
        assert!(account_detail(token, None, None, "github.com").contains("sign in again"));
    }

    #[test]
    fn a_disconnect_names_the_login_the_next_launch_uses() {
        let stored = auth(None);
        assert_eq!(
            login_kept(Connection::GhCli, &stored, false),
            Some("the GitHub CLI login")
        );
        assert_eq!(login_kept(Connection::Token, &stored, false), None);
        assert_eq!(
            login_kept(Connection::Token, &stored, true),
            Some("the GitHub CLI login")
        );
        assert_eq!(
            login_kept(Connection::Token, &auth(Some("t")), true),
            Some("PRMARMOT_TOKEN")
        );
    }

    #[test]
    fn a_failed_disconnect_says_who_is_still_connected_and_what_stayed() {
        let account = SnapshotNamespace::new("github.com", "octo");
        let kept = disconnected_text(&Disconnected::Kept {
            account: account.clone(),
            lines: vec!["the keychain is locked".into()],
        })
        .unwrap();
        assert!(
            kept.contains("octo on github.com is still connected"),
            "{kept}"
        );
        assert!(kept.ends_with("the keychain is locked"), "{kept}");
        assert_eq!(
            disconnected_text(&Disconnected::Done(account)).as_deref(),
            Some("octo on github.com is disconnected.")
        );
        assert_eq!(disconnected_text(&Disconnected::Nobody), None);
    }

    #[test]
    fn reviewer_validation_trims_deduplicates_and_checks_logins() {
        assert_eq!(
            validate_reviewers(" Alice, bob, ALICE ", "GitHub").unwrap(),
            vec!["Alice", "bob"]
        );
        assert_eq!(
            validate_reviewers("bad_name", "GitHub").unwrap_err(),
            "Invalid GitHub username: bad_name"
        );
        assert!(validate_reviewers("-bad", "GitLab")
            .unwrap_err()
            .starts_with("Reviewer suggestions accept"));
    }

    #[test]
    fn refresh_requires_numeric_floor() {
        assert_eq!(validate_refresh(" 30 ").unwrap(), 30);
        assert!(validate_refresh("29").is_err());
        assert!(validate_refresh("soon").is_err());
    }

    #[test]
    fn issue_link_is_paired_and_validated() {
        assert_eq!(validate_issue_link("", "").unwrap(), None);
        for (pattern, url, field) in [
            ("", "https://x.test/{id}", "Issue ID regular expression"),
            ("PROJ-[0-9]+", "", "Issue URL template"),
            ("(", "https://x.test/{id}", "Issue ID regular expression"),
            ("PROJ-[0-9]+", "file://x/{id}", "Issue URL template"),
            ("PROJ-[0-9]+", "https://x.test/no-id", "Issue URL template"),
        ] {
            assert_eq!(validate_issue_link(pattern, url).unwrap_err().field, field);
        }
        assert_eq!(
            validate_issue_link("PROJ-[0-9]+", "https://x.test/{id}").unwrap(),
            Some(("PROJ-[0-9]+".into(), "https://x.test/{id}".into()))
        );
    }
}
