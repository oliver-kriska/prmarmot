//! App state entity: the board data plus refresh/sync/rate-limit status.
//! All GitHub work happens on the background executor; results hop back to
//! the UI thread via `this.update`.

pub(crate) mod disconnect;
pub(crate) mod freshness;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use gpui::{Context, Subscription};
use prmarmot_core::attention::{
    semantic_needs_action, should_notify, NotifyCase, ObservationKind, SnapshotNamespace,
    MAX_SNAPSHOTS,
};
use prmarmot_core::board::{
    carry_forward_conflicts, BoardConfig, BoardFetch, BoardPagination, BoardRow, BoardScope,
    FetchProgress, FetchStep, Mode, Tracked, TrackedPr, TrackedPrStatus,
};
use prmarmot_core::github::access::AccessGaps;
use prmarmot_core::github::gh_cli::RepoDiscovery;
use prmarmot_core::github::rate_limit::{rate_limited_wait_secs, RateLimitInfo};
use prmarmot_core::github::GhError;
use prmarmot_core::provider::{Provider, RequestNoun};
use prmarmot_core::reader::place::{Place, Places, MAX_READING_PLACES};
use prmarmot_core::search::RemoteFilter;
use prmarmot_core::status::{paused_text_for, retrying_text, PauseReason};
use prmarmot_local::board_cache::{self, CachedBoard};
use prmarmot_local::config::{AuthMode, AuthSettings, MAX_PINNED_REPOS};
use prmarmot_local::session;

use crate::attention_state::{
    observation, AttentionState, Marks, SnoozeCondition, TrackedStatus, MAX_SNOOZES, MAX_WATCHES,
};
use crate::platform::{Platform, PlatformEvent};

#[derive(Debug, Clone, Copy)]
pub struct AttentionPreferences {
    pub notifications: bool,
    pub notification_sound: bool,
    pub notify_all_needs_action: bool,
    pub dock_badge: bool,
}

impl AttentionPreferences {
    /// The file's choices, at launch and after Settings saves.
    pub fn from_file(file: &crate::config::FileConfig) -> Self {
        Self {
            notifications: file.notifications,
            notification_sound: file.notification_sound,
            notify_all_needs_action: file.notify_all_needs_action,
            dock_badge: file.dock_badge,
        }
    }
}

/// The sign-in screen's sentence when `error` means nobody usable is signed
/// in, `None` for every other failure. Pushin's missing token and refused
/// token (401) are sign-in problems too, each with its own step: supply a
/// token, or replace the refused one. A network failure, a 403 or a rate
/// limit is not.
pub(crate) fn signed_out(error: &GhError, gitlab: &GitlabSignIn) -> Option<String> {
    use prmarmot_core::gitlab::http::GlabLogin;
    use prmarmot_local::session::TokenOrigin;
    let host = gitlab.host.as_str();
    match error {
        GhError::NotAuthenticated => Some(error.to_string()),
        // GitLab refused the token every request sent: name where it came
        // from, and never offer glab, which a token always wins over. With
        // no token: token mode asks for one; automatic mode says what its
        // glab check found. A glab that did not answer may be signed in, so
        // that sentence names no step but Retry.
        GhError::GitlabNotAuthenticated => Some(match (gitlab.token, gitlab.check) {
            (Some(TokenOrigin::Saved), _) => {
                prmarmot_core::gitlab::sign_in_saved_token_rejected(host)
            }
            (Some(TokenOrigin::Environment), _) => {
                prmarmot_core::gitlab::sign_in_environment_token_rejected(host)
            }
            // Only the command-line tool's `auth login --with-token` checks a
            // token it was just given; the app never connects with one.
            (Some(TokenOrigin::Supplied), _) => {
                prmarmot_core::gitlab::SIGN_IN_NOT_AUTHENTICATED.to_owned()
            }
            (None, _) if gitlab.mode == AuthMode::Token => {
                prmarmot_core::gitlab::sign_in_no_token(host)
            }
            (None, Some(GlabLogin::Missing)) => prmarmot_core::gitlab::sign_in_glab_missing(host),
            (None, Some(GlabLogin::CouldNotStart)) => {
                prmarmot_core::gitlab::sign_in_glab_could_not_start()
            }
            (None, Some(GlabLogin::SignedOut)) => {
                prmarmot_core::gitlab::sign_in_glab_signed_out(host)
            }
            (None, Some(GlabLogin::NoAnswer)) => {
                prmarmot_core::gitlab::sign_in_glab_no_answer(host)
            }
            // Nothing this attempt learnt says more: the CLI's sentence, less
            // the literal backticks plain text does not show.
            (None, Some(GlabLogin::SignedIn) | None) => {
                prmarmot_core::gitlab::SIGN_IN_NOT_AUTHENTICATED.to_owned()
            }
        }),
        // GitLab refused (401) the sign-in glab sent.
        GhError::GlabNotAuthenticated(host) if gitlab.refused.seen() => {
            Some(if gitlab.mode == AuthMode::Glab {
                prmarmot_core::gitlab::sign_in_glab_refused(host)
            } else {
                prmarmot_core::gitlab::sign_in_glab_refused_or_token(host)
            })
        }
        // GitLab answered a request through glab as nobody: no glab login.
        GhError::GlabNotAuthenticated(host) if gitlab.mode == AuthMode::Glab => {
            Some(prmarmot_core::gitlab::sign_in_glab(host))
        }
        GhError::GlabNotAuthenticated(host) => {
            Some(prmarmot_core::gitlab::sign_in_glab_signed_out(host))
        }
        // Pushin refused the token every request sent: name where it came
        // from when the sign-in noted it, else both ways to replace it.
        GhError::PushinTokenRejected => Some(match gitlab.token {
            Some(TokenOrigin::Environment) => {
                prmarmot_core::pushin::sign_in_environment_token_rejected(host)
            }
            Some(TokenOrigin::Saved) => prmarmot_core::pushin::sign_in_saved_token_rejected(host),
            Some(TokenOrigin::Supplied) | None => {
                prmarmot_core::pushin::sign_in_token_rejected(host)
            }
        }),
        GhError::Network(message) if message == prmarmot_local::session::PUSHIN_NEEDS_TOKEN => {
            Some(prmarmot_core::pushin::sign_in_no_token(host))
        }
        _ => None,
    }
}

/// Whether the sign-in screen for the refusal `gitlab` words offers Retry:
/// not when GitLab or Pushin rejected the token from its environment
/// variable, which Retry does not read again (only a relaunch does). A rejected saved token
/// can be replaced and retried, and every other refusal keeps the button.
pub(crate) fn sign_in_retries(gitlab: &GitlabSignIn) -> bool {
    gitlab.token != Some(prmarmot_local::session::TokenOrigin::Environment)
}

/// The sign-in screen's title for the refusal `gitlab` words: "Couldn't
/// check sign-in" when automatic mode's glab check gave no answer (the
/// screen cannot claim a sign-in is required), else "Sign-in required" as
/// for every other provider.
pub(crate) fn sign_in_title(gitlab: &GitlabSignIn) -> &'static str {
    let unanswered = gitlab.token.is_none()
        && gitlab.mode != AuthMode::Token
        && gitlab.check == Some(prmarmot_core::gitlab::http::GlabLogin::NoAnswer);
    if unanswered {
        "Couldn't check sign-in"
    } else {
        "Sign-in required"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupStatus {
    Checking,
    Ready,
    /// Neither a token stored by PR Marmot nor a usable `gh` — the onboarding
    /// screen offers signing in here.
    MissingGh,
    NotAuthenticated(String),
    Network(String),
    Failed(GhError),
}

/// What a GitLab refusal is worded by, all from the sign-in attempt it came
/// with: the configured host and `[auth] mode`, what automatic mode's glab
/// check found (`None` when nothing asked glab), and where the token every
/// request sent came from (`None` when none was sent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitlabSignIn {
    pub host: String,
    pub mode: AuthMode,
    pub check: Option<prmarmot_core::gitlab::http::GlabLogin>,
    pub token: Option<prmarmot_local::session::TokenOrigin>,
    /// Whether GitLab's last answer through glab was a 401, read when the
    /// refusal is worded.
    pub refused: prmarmot_core::gitlab::http::GlabRefused,
}

/// One opened GitHub connection: which account, over which transport.
pub struct Connection {
    pub login: String,
    pub transport: Arc<dyn Provider>,
    /// The host the attention state is namespaced by.
    pub host: String,
    /// Which sign-in `auto` settled on, for Settings to name.
    pub via: session::Connection,
    /// True when a pasted fine-grained token is carrying the board while `gh`
    /// is signed in to the same host, for the notice under the header.
    pub token_reach_hint: bool,
    /// True when `login` is the one remembered at sign-in rather than an
    /// answer from GitHub; [`Connector::verify_login`] asks while the first
    /// board loads.
    pub login_remembered: bool,
}

/// How the app opens that connection. Swappable so tests need no network and
/// no `gh`.
pub trait Connector: Send + Sync {
    /// One sign-in attempt: the connection or why it failed, together with
    /// what the sign-in screen words a GitLab CLI refusal by, both from this
    /// attempt, so an older attempt that finishes later cannot word a newer
    /// one's refusal. Every connector but the configured one has nothing to
    /// say about glab: [`GitlabSignIn::default`].
    fn connect(&self) -> (Result<Connection, GhError>, GitlabSignIn);
    /// Every repository this account can see, for the repo picker.
    fn list_repos(&self) -> Result<RepoDiscovery, GhError>;
    /// The signed-in account as GitHub answers now, over the connection
    /// `connect` opened.
    fn verify_login(&self) -> Result<String, GhError>;
    /// Remove what PR Marmot keeps for `account` on this machine, and the
    /// stored token when the connection (`via`) uses it. The answer names a
    /// sign-in the next `connect` could use at once. Blocking.
    fn disconnect(
        &self,
        account: &SnapshotNamespace,
        via: Option<session::Connection>,
    ) -> Result<Option<&'static str>, prmarmot_local::disconnect::NotRemoved>;
    /// Connect to `host` from now on (the sign-in screen's Enterprise field).
    /// True when that changed the host.
    fn use_host(&self, host: &str) -> bool {
        let _ = host;
        false
    }
}

/// The real one: resolved `[auth]` settings, re-read on every attempt so a
/// sign-in in the onboarding screen takes effect on the next Retry. The host
/// can change once running, when someone signs in to an Enterprise Server
/// from that screen.
pub struct ConfiguredConnector {
    settings: Mutex<AuthSettings>,
    user_agent: String,
    /// The session the last `connect` opened. Discovery and the login check
    /// reuse it rather than resolving the sign-in again (a keychain read or a
    /// `gh` probe); a new `connect` or host replaces it.
    session: Mutex<Option<Arc<session::Session>>>,
}

impl ConfiguredConnector {
    pub fn new(settings: AuthSettings) -> Self {
        Self {
            settings: Mutex::new(settings),
            user_agent: session::user_agent("prmarmot", env!("CARGO_PKG_VERSION")),
            session: Mutex::new(None),
        }
    }

    fn settings(&self) -> AuthSettings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn open(&self) -> Result<session::Session, GhError> {
        session::connect(&self.settings(), &self.user_agent)
    }

    fn remembered_session(&self) -> MutexGuard<'_, Option<Arc<session::Session>>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session `connect` opened, or a new one when it has not run.
    fn session(&self) -> Result<Arc<session::Session>, GhError> {
        if let Some(session) = self.remembered_session().clone() {
            return Ok(session);
        }
        let session = Arc::new(self.open()?);
        *self.remembered_session() = Some(session.clone());
        Ok(session)
    }

    /// The connection `opened` gives, remembered for discovery and the
    /// login check.
    fn finish_connect(
        &self,
        settings: &AuthSettings,
        opened: Result<session::Session, GhError>,
    ) -> Result<Connection, GhError> {
        let session = Arc::new(opened?);
        // The login remembered at sign-in, or `gh`'s ten-minute cache of it,
        // so the first board need not wait for a request. A token that
        // stopped working fails on the board request and opens the sign-in
        // screen; a remembered login is checked while the board loads.
        let login = session.login_cached()?;
        // Asked only when it can matter: a fine-grained token reaches one
        // owner's repositories, and the `gh` probe is a local file read.
        let token_reach_hint = session.fine_grained_token
            && matches!(session::gh_login(&session.host), session::GhLogin::SignedIn);
        let connection = Connection {
            login,
            transport: session.provider_arc(),
            host: settings.provider.state_host(&session.host),
            via: session.connection,
            token_reach_hint,
            login_remembered: session.stored_login.is_some(),
        };
        *self.remembered_session() = Some(session);
        Ok(connection)
    }
}

impl Connector for ConfiguredConnector {
    fn connect(&self) -> (Result<Connection, GhError>, GitlabSignIn) {
        *self.remembered_session() = None;
        let settings = self.settings();
        let mut notes = session::SignInNotes::default();
        let opened = session::connect_noting(&settings, &self.user_agent, &mut notes);
        let glab = GitlabSignIn {
            host: settings.host.clone(),
            mode: settings.mode,
            check: notes.glab,
            token: notes.token,
            refused: notes.glab_refused,
        };
        (self.finish_connect(&settings, opened), glab)
    }

    fn list_repos(&self) -> Result<RepoDiscovery, GhError> {
        self.session()?.list_repos()
    }

    fn verify_login(&self) -> Result<String, GhError> {
        self.session()?.login()
    }

    fn disconnect(
        &self,
        account: &SnapshotNamespace,
        via: Option<session::Connection>,
    ) -> Result<Option<&'static str>, prmarmot_local::disconnect::NotRemoved> {
        self.remove_kept(account, via)
    }

    fn use_host(&self, host: &str) -> bool {
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let next = settings.for_host(host);
        let changed = next.host != settings.host;
        *settings = next;
        if changed {
            *self.remembered_session() = None;
        }
        changed
    }
}

pub struct AppState {
    pub scope: BoardScope,
    pub me: Option<String>,
    /// How `me` signed in, once connected.
    pub signed_in_via: Option<session::Connection>,
    /// A pasted fine-grained token is carrying the board and `gh` has a login
    /// for the same host, so the board may be missing an organization's
    /// private repositories. Drives one notice under the header.
    pub token_reach_hint: bool,
    /// What the sign-in attempt this state applied found about glab, for
    /// wording a GitLab CLI refusal (at sign-in, or a 401 while the board is
    /// up). Only the attempt whose result is applied sets it.
    pub gitlab_sign_in: GitlabSignIn,
    pub setup: SetupStatus,
    /// Disconnected in this run, until Retry or a sign-in.
    pub(crate) signed_out: Option<disconnect::SignedOut>,
    pub mode: Mode,
    pub config: BoardConfig,
    pub transport: Arc<dyn Provider>,
    connector: Arc<dyn Connector>,
    pub rows: Vec<BoardRow>,
    pub last_synced: Option<DateTime<Local>>,
    pub error: Option<String>,
    pub rate: Option<RateLimitInfo>,
    pub truncated: bool,
    /// How many PRs the search found in all, loaded or not ("60 of 759
    /// open"), when the view's search said.
    pub total: Option<u64>,
    /// All open's `label:`/`author:` chips as GitHub should answer them. The
    /// search box sets it; only All open sends it.
    remote_filter: RemoteFilter,
    /// The filter GitHub answered for the rows on screen. Differs from
    /// `remote_filter` while a changed filter waits for its request.
    pub rows_filter: RemoteFilter,
    /// The pending request for a changed filter; replacing it cancels the
    /// previous one, so quick successive chips cost one request.
    filter_task: Option<gpui::Task<()>>,
    /// What the token was not allowed to read on the last fetch (a
    /// fine-grained token cannot read checks), for the one-line notice under
    /// the header. Empty for a `gh` token.
    pub access: AccessGaps,
    pagination: BoardPagination,
    /// Bumped on every successful fetch; observers use it to detect new rows
    /// without diffing (and to gate their reactions — the PRFlow observer-loop
    /// lesson).
    pub generation: u64,
    /// Only incoming pages move the viewport with the rows. A local edit
    /// (folding, changing the search, acknowledging a PR) must not.
    pub page_generation: u64,
    /// `rows` are part of a first load still running ([`FetchProgress::Rows`]):
    /// shown so a view with nothing yet is not blank for the 10 s GitHub can
    /// take, but not the board — nothing is observed, counted or saved from
    /// them. While off screen they belong only to the running fetch.
    preview: bool,
    /// [`Self::prefetch_other_view`] has run (or had nothing to do) this run.
    prefetched: bool,
    /// The generation a Load more produced and how many rows it added, so the
    /// window can say so once.
    pub loaded_more: Option<(u64, usize)>,
    /// Do not fetch before this epoch second (set after a rate-limit hit,
    /// always clamped 60..900s ahead).
    backoff_until: Option<u64>,
    /// Why `backoff_until` is set, for the line that counts it down.
    pause_reason: PauseReason,
    /// When the open queue's failed refresh is tried again by itself, for
    /// the line that counts it down; `None` when nothing is scheduled.
    retry_at: Option<Instant>,
    /// Refreshes tried again since the open queue last loaded, the index
    /// into [`prmarmot_core::github::rate_limit::REFRESH_RETRY_WAIT_SECS`].
    retry_attempts: usize,
    /// Bumped whenever a scheduled retry must not fire: a refresh of any
    /// kind started, or the open queue changed.
    retry_epoch: u64,
    /// Per queue: its running fetch and when its last one started. A queue
    /// switch, to another view or another repository, leaves a running
    /// fetch alone: its answer lands in that queue's cache, so switching
    /// back costs no second request. Bounded by [`MAX_CACHED_QUEUES`].
    slots: HashMap<QueueKey, FetchSlot>,
    /// Unique even when a queue is evicted and reopened before its reply.
    fetch_epoch: u64,
    /// A board request of this run has answered, rows or error, so work
    /// that waits for the first board (repository discovery) may start;
    /// rows restored from the last run do not count.
    fetched_this_run: bool,
    /// Bumped by every answer the board file should carry; the write a
    /// second later skips when a newer answer has bumped it since.
    board_save_revision: u64,
    board_save_task: Option<gpui::Task<()>>,
    setup_epoch: u64,
    /// Which connection the board is on: a new one on every sign-in, on
    /// every transport it installs and when the account turns out to be
    /// another. What was read for one connection is never shown on another
    /// (descriptions are dropped when it changes).
    pub connection: u64,
    /// Last-seen rows per queue — a view in a scope — so switching views or
    /// repositories restores the previous rows instantly and refreshes them
    /// in the background instead of flashing empty (critique #1). Bounded by
    /// [`MAX_CACHED_QUEUES`], the least recently shown queue out.
    cache: QueueCache,
    /// My PRs and the review queue read from the last whole All open
    /// refresh of their repository, for a switch to show at once.
    derived: DerivedQueues,
    /// The open view shows rows read from All open: here is its own last
    /// accepted board, which the badge, the board file and Load more keep
    /// using until the view's own refresh replaces both.
    shown_derived: Option<CachedQueue>,
    /// Shared with the writer of a save in flight, so taking the snapshot to
    /// write costs nothing here; a change made while it writes copies it
    /// once (`Arc::make_mut`).
    pub attention: Option<Arc<AttentionState>>,
    pub attention_preferences: AttentionPreferences,
    /// This account's reading places (spec §6), beside, never inside, the
    /// attention state. `None` until signed in.
    pub reading: Option<prmarmot_local::reading_state::ReadingState>,
    place_checks: PlaceChecks,
    /// The last save of places failed: they are this session's only (R46).
    pub reading_session_only: bool,
    /// One write of places at a time; a change meanwhile writes once more
    /// after it, so an older snapshot never lands last.
    reading_writing: bool,
    /// Orders this account's places writes, the quit's included (P15).
    reading_gate: prmarmot_local::reading_state::WriteGate,
    reading_dirty: bool,
    platform: Platform,
    process_baselines: BoundedIds<MAX_PROCESS_BASELINES>,
    status_baselines: BoundedIds<MAX_STATUS_BASELINES>,
    focused_selected_pr: Option<String>,
    persistence_revision: u64,
    persistence_in_flight: bool,
    persistence_quitting: bool,
    persistence_task: Option<gpui::Task<()>>,
    persistence_quit_subscription: Option<Subscription>,
    pub badge_count: usize,
    pub badge_coverage_complete: bool,
    pub tracked_loaded: usize,
    pub tracked_total: usize,
    pub notification_error: Option<String>,
    tracked_cursor: usize,
    /// `PRMARMOT_DEMO_ATTENTION` is set and the first rows have not been
    /// seeded with a change, a watch and a snooze yet (screenshots only).
    demo_attention: bool,
}

/// A queue's last-known rows and when they were fetched. Rate-limit budget is
/// deliberately NOT cached: it is account-global, not per-queue, so restoring a
/// stale budget could wrongly trip the back-off on a switch.
#[derive(Default)]
struct CachedQueue {
    rows: Vec<BoardRow>,
    last_synced: Option<DateTime<Local>>,
    truncated: bool,
    pagination: BoardPagination,
    total: Option<u64>,
    rows_filter: RemoteFilter,
    /// The cache's clock when the queue was put in, so the least recently
    /// shown one can go first.
    used: u64,
}

/// A queue: one view in one scope.
pub(crate) type QueueKey = (BoardScope, Mode);

/// My PRs or the review queue as a whole All open refresh of the same
/// repository read them (core's `BoardFetch::take_other_views`), synced
/// when All open was. Shown on a switch in place of older rows while the
/// view's own refresh runs; never observed, notified, counted in the Dock
/// badge or written to the board file (Oliver, 2026-12-22).
struct DerivedQueue {
    rows: Vec<BoardRow>,
    synced: DateTime<Local>,
}

/// Two repositories' My PRs and review queue: only the open All open is
/// refreshed by the timer, so more would hold rows nobody can switch to
/// faster than the cache already does. The oldest goes first.
const MAX_DERIVED_QUEUES: usize = 4;

#[derive(Default)]
struct DerivedQueues(Vec<(QueueKey, DerivedQueue)>);

impl DerivedQueues {
    fn insert(&mut self, key: QueueKey, queue: DerivedQueue) {
        self.0.retain(|(other, _)| *other != key);
        if self.0.len() >= MAX_DERIVED_QUEUES {
            self.0.remove(0);
        }
        self.0.push((key, queue));
    }

    fn remove(&mut self, key: &QueueKey) -> Option<DerivedQueue> {
        let index = self.0.iter().position(|(other, _)| other == key)?;
        Some(self.0.remove(index).1)
    }

    /// `key`'s rows if they were synced after `accepted`, the view's own.
    fn take_newer(
        &mut self,
        key: &QueueKey,
        accepted: Option<DateTime<Local>>,
    ) -> Option<DerivedQueue> {
        let derived = self.remove(key)?;
        accepted
            .is_none_or(|accepted| derived.synced > accepted)
            .then_some(derived)
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// Only the visible part of a cumulative progress event. No cursors,
/// tracked rows, budget or sync time can come back with it.
struct Preview {
    rows: Vec<BoardRow>,
    truncated: bool,
    total: Option<u64>,
    access: AccessGaps,
}

#[derive(Default)]
struct FetchSlot {
    epoch: u64,
    filter: RemoteFilter,
    preview: Option<Preview>,
    /// A refresh or Load more is running.
    in_flight: bool,
    /// When the last refresh started, so the timer and a switch back do
    /// not ask again right after one.
    started: Option<Instant>,
    /// The request the running refresh waits for, and whether it is a retry
    /// with fewer rows; `None` before the first is sent and for Load more.
    step: Option<(FetchStep, bool)>,
}

/// The cached queues. Past [`MAX_CACHED_QUEUES`], the one shown least
/// recently goes: a queue leaves the cache while it is on screen and comes
/// back when the person leaves it, so the clock at its last insert says when
/// it was last shown.
#[derive(Default)]
struct QueueCache {
    entries: HashMap<QueueKey, CachedQueue>,
    /// Counts every insert.
    clock: u64,
}

impl QueueCache {
    fn insert(&mut self, key: QueueKey, mut queue: CachedQueue) {
        self.clock += 1;
        queue.used = self.clock;
        if self.entries.len() >= MAX_CACHED_QUEUES && !self.entries.contains_key(&key) {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, cached)| cached.used)
                .map(|(key, _)| key.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(key, queue);
    }

    fn remove(&mut self, key: &QueueKey) -> Option<CachedQueue> {
        self.entries.remove(key)
    }

    fn get_mut(&mut self, key: &QueueKey) -> Option<&mut CachedQueue> {
        self.entries.get_mut(key)
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn contains_key(&self, key: &QueueKey) -> bool {
        self.entries.contains_key(key)
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn iter(&self) -> impl Iterator<Item = (&QueueKey, &CachedQueue)> {
        self.entries.iter()
    }
}

/// One cache entry per queue: a view (My PRs, Review queue, All open) in a
/// scope (All repositories or one repository). Deliberately bounded on both
/// axes: the three views of the twelve pins plus All repositories, so the
/// whole toolbar switches instantly and the least recently shown queue goes
/// when a fourteenth scope is opened; and each entry holds what its view can
/// load — 60 rows a page and at most five Load more pages, so 300 rows for
/// My PRs and All open and 600 for the review queue's two searches (core's
/// `MAX_BOARD_ROWS × MAX_PAGES_PER_ALIAS`).
pub(crate) const MAX_CACHED_QUEUES: usize = (MAX_PINNED_REPOS + 1) * VIEWS;
/// The number of views.
const VIEWS: usize = 3;
/// How long after an answer the board file is written, so a burst of
/// answers (a refresh and its turns follow-up, Load more pages) costs one.
const BOARD_SAVE_DEBOUNCE: Duration = Duration::from_secs(1);
/// A view synced this recently is shown from its cache on a switch without a
/// new request.
const FRESH_ON_SWITCH: Duration = Duration::from_secs(30);
/// The wait before the retry numbered `attempt` (from zero), or `None` once
/// the automatic tries are spent: core's
/// [`prmarmot_core::github::rate_limit::REFRESH_RETRY_WAIT_SECS`], which the
/// iPad waits by too.
fn retry_wait(attempt: usize) -> Option<Duration> {
    prmarmot_core::github::rate_limit::refresh_retry_wait_secs(attempt).map(Duration::from_secs)
}

/// How long a changed All open filter waits before its request, so chips
/// clicked in quick succession cost one search.
const FILTER_DEBOUNCE: Duration = Duration::from_millis(400);
const MAX_PROCESS_BASELINES: usize = MAX_SNAPSHOTS;
const MAX_STATUS_BASELINES: usize = MAX_WATCHES + MAX_SNOOZES;

/// Set membership with deterministic FIFO eviction. Baselines only suppress a
/// process-local first-observation notification, so forgetting the oldest ID
/// at the durable state's corresponding bound is safe.
struct BoundedIds<const MAX: usize> {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl<const MAX: usize> BoundedIds<MAX> {
    fn new() -> Self {
        Self {
            ids: HashSet::with_capacity(MAX),
            order: VecDeque::with_capacity(MAX),
        }
    }

    fn insert(&mut self, id: String) -> bool {
        if self.ids.contains(&id) {
            return false;
        }
        if self.order.len() == MAX {
            if let Some(evicted) = self.order.pop_front() {
                self.ids.remove(&evicted);
            }
        }
        self.ids.insert(id.clone());
        self.order.push_back(id);
        true
    }
}

impl AppState {
    pub fn new(
        scope: BoardScope,
        mode: Mode,
        config: BoardConfig,
        transport: Arc<dyn Provider>,
        connector: Arc<dyn Connector>,
        attention_preferences: AttentionPreferences,
    ) -> Self {
        // All open is one repository's view; with all repositories the app
        // opens on My PRs instead of on a view that cannot load.
        let mode = if mode == Mode::AllOpen && scope.is_all() {
            Mode::Authored
        } else {
            mode
        };
        Self {
            scope,
            me: None,
            signed_in_via: None,
            token_reach_hint: false,
            gitlab_sign_in: GitlabSignIn::default(),
            setup: SetupStatus::Checking,
            signed_out: None,
            mode,
            config,
            transport,
            connector,
            rows: Vec::new(),
            last_synced: None,
            error: None,
            rate: None,
            truncated: false,
            total: None,
            remote_filter: RemoteFilter::default(),
            rows_filter: RemoteFilter::default(),
            filter_task: None,
            access: AccessGaps::default(),
            pagination: BoardPagination::default(),
            generation: 0,
            page_generation: 0,
            preview: false,
            prefetched: false,
            loaded_more: None,
            backoff_until: None,
            pause_reason: PauseReason::RateLimited,
            retry_at: None,
            retry_attempts: 0,
            retry_epoch: 0,
            slots: HashMap::new(),
            fetch_epoch: 0,
            fetched_this_run: false,
            board_save_revision: 0,
            board_save_task: None,
            setup_epoch: 0,
            connection: 0,
            cache: QueueCache::default(),
            derived: DerivedQueues::default(),
            shown_derived: None,
            attention: None,
            reading: None,
            place_checks: PlaceChecks::default(),
            reading_session_only: false,
            reading_writing: false,
            reading_gate: prmarmot_local::reading_state::WriteGate::default(),
            reading_dirty: false,
            attention_preferences,
            platform: Platform::new(),
            process_baselines: BoundedIds::new(),
            status_baselines: BoundedIds::new(),
            focused_selected_pr: None,
            persistence_revision: 0,
            persistence_in_flight: false,
            persistence_quitting: false,
            persistence_task: None,
            persistence_quit_subscription: None,
            badge_count: 0,
            badge_coverage_complete: false,
            tracked_loaded: 0,
            tracked_total: 0,
            notification_error: None,
            tracked_cursor: 0,
            demo_attention: std::env::var_os("PRMARMOT_DEMO_ATTENTION").is_some(),
        }
    }

    /// Move the active queue's rows into the cache before we leave it, so
    /// returning to it restores instantly.
    fn stash_current(&mut self) {
        let key = self.current_key();
        if self.preview {
            if let Some(slot) = self.slots.get_mut(&key).filter(|slot| slot.in_flight) {
                slot.preview = Some(Preview {
                    rows: std::mem::take(&mut self.rows),
                    truncated: self.truncated,
                    total: self.total,
                    access: self.access,
                });
            }
            self.clear_preview();
        }
        if let Some(accepted) = self.shown_derived.take() {
            // Still newer than the view's own board: shown again on a
            // switch back until its refresh lands.
            if let Some(synced) = self.last_synced {
                let rows = std::mem::take(&mut self.rows);
                self.derived
                    .insert(key.clone(), DerivedQueue { rows, synced });
            }
            self.cache.insert(key, accepted);
            return;
        }
        let queue = CachedQueue {
            rows: std::mem::take(&mut self.rows),
            last_synced: self.last_synced,
            truncated: self.truncated,
            pagination: std::mem::take(&mut self.pagination),
            total: self.total,
            rows_filter: std::mem::take(&mut self.rows_filter),
            used: 0,
        };
        self.cache.insert(key, queue);
    }

    /// The open queue.
    fn current_key(&self) -> QueueKey {
        (self.scope.clone(), self.mode)
    }

    fn last_started(&self) -> Option<Instant> {
        self.slots.get(&self.current_key())?.started
    }

    /// `key`'s slot, made if it is new. Past the bound, a slot with nothing
    /// running that is not the open queue's goes first, then the one whose
    /// fetch started longest ago (its answer is then dropped).
    fn start_fetch(&mut self, key: &QueueKey, filter: RemoteFilter, load_more: bool) -> u64 {
        if !self.slots.contains_key(key) && self.slots.len() >= MAX_CACHED_QUEUES {
            let current = self.current_key();
            let victim = self
                .slots
                .iter()
                .filter(|(other, _)| **other != current)
                .min_by_key(|(_, slot)| (slot.in_flight, slot.started))
                .map(|(other, _)| other.clone());
            if let Some(victim) = victim {
                self.slots.remove(&victim);
            }
        }
        self.fetch_epoch += 1;
        let slot = self.slots.entry(key.clone()).or_default();
        *slot = FetchSlot {
            epoch: self.fetch_epoch,
            in_flight: true,
            started: if load_more {
                slot.started
            } else {
                Some(Instant::now())
            },
            filter,
            ..FetchSlot::default()
        };
        self.fetch_epoch
    }

    fn finish_fetch(&mut self, key: &QueueKey, epoch: u64) -> bool {
        let Some(slot) = self.slots.get_mut(key).filter(|s| s.epoch == epoch) else {
            return false;
        };
        slot.in_flight = false;
        slot.step = None;
        slot.preview = None;
        true
    }

    /// Show the open queue from its cached rows, or empty when it has not
    /// been seen, and refresh it in the background unless it synced in the
    /// last [`FRESH_ON_SWITCH`] (All open: with the search box's chips) or
    /// its refresh is still running.
    fn restore_queue(&mut self, cx: &mut Context<Self>) {
        self.restore_rows();
        // Rows read from All open are not the view's own answer: its
        // refresh still runs, however recent they are.
        let fresh = self.shown_derived.is_none()
            && self.last_synced.is_some_and(|synced| {
                (Local::now() - synced)
                    .to_std()
                    .is_ok_and(|age| age < FRESH_ON_SWITCH)
            })
            && (self.mode != Mode::AllOpen || self.rows_filter == self.remote_filter);
        if !fresh {
            self.refresh(cx); // background-update the queue we just switched to
        }
        cx.notify();
    }

    fn restore_rows(&mut self) {
        self.error = None;
        self.access = AccessGaps::default(); // the refresh says again
        self.cancel_retry();
        let key = (self.scope.clone(), self.mode);
        let queue = self.cache.remove(&key).unwrap_or_default();
        self.preview = false;
        self.rows = queue.rows;
        self.last_synced = queue.last_synced;
        self.truncated = queue.truncated;
        self.pagination = queue.pagination;
        self.total = queue.total;
        self.rows_filter = queue.rows_filter;
        self.shown_derived = None;
        self.show_derived(&key);
        self.generation += 1;
        self.discard_mismatched_subset();
        if self.mode == Mode::AllOpen
            && self
                .slots
                .get(&key)
                .is_some_and(|s| s.filter != self.remote_filter)
        {
            self.slots.remove(&key);
        } else if self.last_synced.is_none() {
            self.show_preview(&key);
        }
    }

    /// Signed in, and a board request of this run has answered, rows or
    /// error, with none running now. Rows restored from the last run do
    /// not make it true.
    pub fn first_fetch_done(&self) -> bool {
        self.setup == SetupStatus::Ready && self.fetched_this_run && !self.syncing()
    }

    /// Every repository is open on a provider that shows one at a time:
    /// the board asks for one to be chosen and fetches nothing (design
    /// ruling, 2026-12-11). Read from the provider's capabilities.
    pub fn awaits_repository(&self) -> bool {
        self.setup == SetupStatus::Ready
            && self.scope.is_all()
            && !self.transport.capabilities().all_repositories
    }

    /// The open queue has a refresh or Load more running.
    pub fn syncing(&self) -> bool {
        self.slots
            .get(&self.current_key())
            .is_some_and(|s| s.in_flight)
    }

    fn clear_preview(&mut self) {
        if self.preview {
            self.clear_rows();
        }
    }

    /// Local chips can narrow an unfiltered board while the search runs,
    /// but clearing or changing chips cannot recover rows GitHub left out.
    fn discard_mismatched_subset(&mut self) {
        if !self.rows_filter.is_empty() && self.rows_filter != self.remote_filter {
            self.clear_rows();
        }
    }

    /// Rows All open read for this view, when they are newer than its own:
    /// shown with All open's sync time, its own board kept behind them.
    fn show_derived(&mut self, key: &QueueKey) {
        let Some(derived) = self.derived.take_newer(key, self.last_synced) else {
            return;
        };
        let pagination = self.pagination.restarted();
        let total = (key.1 == Mode::Authored).then_some(derived.rows.len() as u64);
        self.shown_derived = Some(CachedQueue {
            rows: std::mem::replace(&mut self.rows, derived.rows),
            last_synced: self.last_synced.replace(derived.synced),
            truncated: std::mem::replace(&mut self.truncated, false),
            pagination: std::mem::replace(&mut self.pagination, pagination),
            total: std::mem::replace(&mut self.total, total),
            rows_filter: std::mem::take(&mut self.rows_filter),
            used: 0,
        });
    }

    /// The open view shows rows read from All open, not its own answer.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn showing_derived(&self) -> bool {
        self.shown_derived.is_some()
    }

    /// The rows All open read for `mode` of the open scope, kept for a
    /// switch (headless shots).
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_derived(&self, mode: Mode) -> Option<Vec<BoardRow>> {
        let key = (self.scope.clone(), mode);
        self.derived
            .0
            .iter()
            .find(|(other, _)| *other == key)
            .map(|(_, queue)| queue.rows.clone())
    }

    /// The open scope's views the board file would hold now.
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_saved_modes(&self) -> Vec<Mode> {
        self.boards_to_save()
            .into_iter()
            .filter(|board| board.scope == self.scope)
            .map(|board| board.mode)
            .collect()
    }

    fn clear_rows(&mut self) {
        self.shown_derived = None;
        self.preview = false;
        self.rows.clear();
        self.last_synced = None;
        self.total = None;
        self.truncated = false;
        self.access = AccessGaps::default();
        self.rows_filter = RemoteFilter::default();
        self.pagination = self.pagination.restarted();
        self.generation += 1;
    }

    /// Drop whatever every running fetch brings back.
    fn invalidate_all(&mut self) {
        self.slots.clear();
        self.clear_preview();
    }

    /// A pin or repo-picker switch. The old scope's rows go to the cache and
    /// the new scope's come back from it: a repository seen before shows its
    /// last rows at once and refreshes in the background, like a view
    /// switch; one never seen fetches into an empty table (stale rows from
    /// another repository are worse than an empty table). A fetch still
    /// running lands in the old scope's cache when it answers.
    pub fn switch_scope(&mut self, scope: BoardScope, cx: &mut Context<Self>) {
        if scope == self.scope {
            return;
        }
        self.stash_current();
        self.scope = scope;
        if self.mode == Mode::AllOpen && self.scope.is_all() {
            // The segment is disabled there; land on My PRs, not a dead view.
            self.mode = Mode::Authored;
        }
        self.restore_queue(cx);
    }

    /// The search box's chips changed. All open asks GitHub again, once,
    /// after [`FILTER_DEBOUNCE`], if what GitHub is asked changed; the other
    /// views filter what they loaded and never send it.
    pub fn set_remote_filter(&mut self, filter: RemoteFilter, cx: &mut Context<Self>) {
        if filter == self.remote_filter {
            return;
        }
        self.remote_filter = filter;
        if self.mode != Mode::AllOpen {
            return;
        }
        self.slots.remove(&self.current_key());
        self.clear_preview();
        self.discard_mismatched_subset();
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FILTER_DEBOUNCE).await;
            let _ = this.update(cx, |state, cx| {
                if state.mode != Mode::AllOpen
                    || state.syncing()
                    || (state.last_synced.is_some() && state.rows_filter == state.remote_filter)
                {
                    return;
                }
                state.pagination = state.pagination.restarted();
                state.refresh(cx);
            });
        }));
    }

    pub fn validate_setup(&mut self, cx: &mut Context<Self>) {
        self.setup_epoch += 1;
        self.connection += 1;
        let setup_epoch = self.setup_epoch;
        self.setup = SetupStatus::Checking;
        self.signed_out = None;
        self.error = None;
        // Results from the previous connection may be another account's.
        self.invalidate_all();
        cx.notify();
        let connector = self.connector.clone();
        cx.spawn(async move |this, cx| {
            // The attention file is read here too, off the UI thread.
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (result, glab) = connector.connect();
                    let result = result.map(|connection| {
                        let namespace = SnapshotNamespace::new(
                            connection.host.clone(),
                            connection.login.clone(),
                        );
                        let attention = AttentionState::load(namespace.clone());
                        let reading = prmarmot_local::reading_state::ReadingState::load(
                            namespace.clone(),
                            chrono::Utc::now(),
                        );
                        // The board as the last run left it, so the first
                        // frame has rows while the refresh runs.
                        let board = board_cache::load(&namespace);
                        (connection, (attention, reading), board)
                    });
                    (result, glab)
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.setup_epoch != setup_epoch {
                    return;
                }
                let (result, glab) = result;
                // Worded by this attempt's own glab answer, never another's.
                let refused = result
                    .as_ref()
                    .err()
                    .and_then(|error| signed_out(error, &glab));
                state.gitlab_sign_in = glab;
                match result {
                    Ok((connection, (attention, reading), board)) => {
                        // Signed in again after a Disconnect: its files may
                        // be written once more.
                        prmarmot_local::account_files::revive(attention.snapshots.namespace());
                        state.attention = Some(Arc::new(attention));
                        state.install_reading(Some(reading));
                        state.place_checks.verifying_login = connection.login_remembered;
                        state.place_checks.pending = None;
                        state.transport = connection.transport;
                        state.connection += 1;
                        state.me = Some(connection.login);
                        state.signed_in_via = Some(connection.via);
                        state.token_reach_hint = connection.token_reach_hint;
                        state.setup = SetupStatus::Ready;
                        state.restore_board(board);
                        state.refresh(cx);
                        if connection.login_remembered {
                            state.verify_login(setup_epoch, cx);
                        }
                    }
                    Err(GhError::NotInstalled) => state.setup = SetupStatus::MissingGh,
                    Err(_) if refused.is_some() => {
                        state.setup = SetupStatus::NotAuthenticated(refused.unwrap_or_default())
                    }
                    Err(
                        GhError::Network(message)
                        | GhError::Timeout(message)
                        | GhError::Http { message, .. },
                    ) => state.setup = SetupStatus::Network(message),
                    Err(error) => state.setup = SetupStatus::Failed(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rows from the last run: the open queue's are shown, with the time
    /// they were synced, and the other queues' wait in the cache; a queue
    /// this run has already loaded keeps what it has. Nothing restored is
    /// observed for changes — the attention file remembers those — and
    /// nothing restored notifies or counts as a fetch of this run.
    fn restore_board(&mut self, boards: Vec<CachedBoard>) {
        let current = self.current_key();
        for board in boards {
            let key = (board.scope, board.mode);
            let last_synced = DateTime::<Utc>::from_timestamp(board.synced_at, 0)
                .map(|synced| synced.with_timezone(&Local));
            if key == current {
                if self.last_synced.is_some() || !self.rows.is_empty() {
                    continue;
                }
                self.rows = board.rows;
                self.last_synced = last_synced;
                self.truncated = board.truncated;
                self.total = board.total;
                self.generation += 1; // observers push the restored rows
            } else if !self.cache.contains_key(&key) {
                self.cache.insert(
                    key,
                    CachedQueue {
                        rows: board.rows,
                        last_synced,
                        truncated: board.truncated,
                        total: board.total,
                        ..CachedQueue::default()
                    },
                );
            }
        }
    }

    /// Write the board — the open queue and the cache — for the next
    /// launch, [`BOARD_SAVE_DEBOUNCE`] after the last answer, off the UI
    /// thread. Best effort: a failed write costs the next launch its first
    /// frame of rows, nothing else.
    fn schedule_board_save(&mut self, cx: &mut Context<Self>) {
        let Some(namespace) = self
            .attention
            .as_ref()
            .map(|attention| attention.snapshots.namespace().clone())
        else {
            return;
        };
        self.board_save_revision = self.board_save_revision.wrapping_add(1);
        let revision = self.board_save_revision;
        // Replacing the task drops the earlier timer; the revision check
        // covers a timer that already woke.
        self.board_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BOARD_SAVE_DEBOUNCE).await;
            let boards = match this.update(cx, |state, _| {
                (state.board_save_revision == revision).then(|| state.boards_to_save())
            }) {
                Ok(Some(boards)) => boards,
                _ => return,
            };
            cx.background_executor()
                .spawn(async move {
                    let _ = board_cache::save(&namespace, env!("CARGO_PKG_VERSION"), &boards);
                })
                .await;
        }));
    }

    /// Only unfiltered queues survive a relaunch. Even an older reader
    /// that knows nothing about filters can safely display these rows.
    fn boards_to_save(&self) -> Vec<CachedBoard> {
        let mut boards = Vec::with_capacity(self.cache.len() + 1);
        if let Some(queue) = &self.shown_derived {
            // Rows read from All open are not this view's answer.
            if let Some(synced) = queue.last_synced.filter(|_| queue.rows_filter.is_empty()) {
                boards.push(CachedBoard {
                    scope: self.scope.clone(),
                    mode: self.mode,
                    rows: queue.rows.clone(),
                    synced_at: synced.timestamp(),
                    truncated: queue.truncated,
                    total: queue.total,
                });
            }
        } else if let Some(synced) = self.last_synced.filter(|_| self.rows_filter.is_empty()) {
            boards.push(CachedBoard {
                scope: self.scope.clone(),
                mode: self.mode,
                rows: self.rows.clone(),
                synced_at: synced.timestamp(),
                truncated: self.truncated,
                total: self.total,
            });
        }
        for ((scope, mode), queue) in self.cache.iter() {
            if let Some(synced) = queue.last_synced.filter(|_| queue.rows_filter.is_empty()) {
                boards.push(CachedBoard {
                    scope: scope.clone(),
                    mode: *mode,
                    rows: queue.rows.clone(),
                    synced_at: synced.timestamp(),
                    truncated: queue.truncated,
                    total: queue.total,
                });
            }
        }
        boards
    }

    /// Ask GitHub who is signed in while the first board loads from the
    /// remembered login. Another answer (the account was renamed) reloads
    /// the board as that login; a token GitHub refuses opens the sign-in
    /// screen. Anything else is left to the board request to report.
    fn verify_login(&mut self, setup_epoch: u64, cx: &mut Context<Self>) {
        let connector = self.connector.clone();
        let host = self
            .attention
            .as_ref()
            .map(|attention| attention.snapshots.namespace().host.clone());
        let remembered = self.me.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    connector.verify_login().map(|login| {
                        // Another account's marks, read off the UI thread.
                        let attention = (remembered.as_deref() != Some(login.as_str()))
                            .then_some(host)
                            .flatten()
                            .map(|host| {
                                let namespace = SnapshotNamespace::new(host, login.clone());
                                let reading = prmarmot_local::reading_state::ReadingState::load(
                                    namespace.clone(),
                                    chrono::Utc::now(),
                                );
                                (AttentionState::load(namespace), reading)
                            });
                        (login, attention)
                    })
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.setup_epoch != setup_epoch || state.setup != SetupStatus::Ready {
                    return;
                }
                match result {
                    Ok((login, attention)) if state.me.as_deref() != Some(login.as_str()) => {
                        // Another account: never show the previous one's
                        // places, even for a moment (R46).
                        state.install_reading(None);
                        if let Some((attention, reading)) = attention {
                            prmarmot_local::account_files::revive(attention.snapshots.namespace());
                            state.attention = Some(Arc::new(attention));
                            state.install_reading(Some(reading));
                        }
                        state.me = Some(login);
                        state.connection += 1;
                        state.cache.clear();
                        state.derived.clear();
                        state.reset_and_refetch(cx);
                    }
                    Err(error) => {
                        if let Some(refused) = signed_out(&error, &state.gitlab_sign_in) {
                            state.setup = SetupStatus::NotAuthenticated(refused);
                            cx.notify();
                        }
                    }
                    Ok(_) => {
                        state.place_checks.verifying_login = false;
                        // The first board can beat verification. Only this
                        // same login may use its answers and send more IDs.
                        if let Some(tracked) = state.place_checks.pending.take() {
                            state.apply_place_status(&tracked, cx);
                            state.check_places(&tracked, cx);
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Derived notes and issue links depend on configuration. Discard both
    /// queues and invalidate in-flight results before fetching with new rules.
    pub fn apply_config(&mut self, config: BoardConfig, cx: &mut Context<Self>) {
        if self.config == config {
            return;
        }
        self.config = config;
        self.cache.clear();
        self.derived.clear();
        self.reset_and_refetch(cx);
    }

    pub fn apply_attention_preferences(&mut self, preferences: AttentionPreferences) {
        self.attention_preferences = preferences;
        self.update_badge();
    }

    pub fn set_focused_selection(&mut self, pr_id: Option<String>, focused: bool) {
        self.focused_selected_pr = focused.then_some(pr_id).flatten();
    }

    /// The repository picker's discovery, over whichever transport this run
    /// authenticated with.
    pub fn connector(&self) -> Arc<dyn Connector> {
        self.connector.clone()
    }

    pub fn take_platform_event(&self) -> Option<PlatformEvent> {
        self.platform.take_event()
    }

    /// Resolves when [`Self::take_platform_event`] has something new.
    pub fn platform_event_signal(&self) -> Arc<crate::platform::EventSignal> {
        self.platform.event_signal()
    }

    pub fn check_notification_permission(&self) {
        self.platform.check_notification_permission();
    }

    pub fn request_notification_permission(&self) {
        self.platform.request_notification_permission();
    }

    /// Which PRs are changed, watched and snoozed, gathered once for a pass
    /// over the board; empty before sign-in.
    pub fn marks(&self) -> Marks<'_> {
        self.attention
            .as_ref()
            .map(|attention| attention.marks())
            .unwrap_or_default()
    }

    pub fn is_changed(&self, pr_id: &str) -> bool {
        self.attention
            .as_ref()
            .is_some_and(|attention| attention.is_changed(pr_id))
    }

    pub fn change_summary(&self, pr_id: &str) -> Vec<String> {
        self.attention
            .as_ref()
            .map(|attention| attention.change_summary_for(pr_id, self.transport.display_name()))
            .unwrap_or_default()
    }

    pub fn is_watched(&self, pr_id: &str) -> bool {
        self.attention
            .as_ref()
            .is_some_and(|attention| attention.is_watched(pr_id))
    }

    pub fn watched_fallback(&self, pr_id: &str) -> Option<(String, String)> {
        let prefix = self.transport.noun().prefix();
        self.attention.as_ref()?.watch(pr_id).map(|watch| {
            (
                watch.url.clone(),
                format!(
                    "{}{prefix}{} · {}",
                    watch.repo,
                    watch.number,
                    watch.status.word()
                ),
            )
        })
    }

    pub fn snooze_description(&self, pr_id: &str) -> Option<String> {
        self.attention
            .as_ref()?
            .snooze(pr_id)
            .map(crate::attention_state::snooze_description_local)
    }

    pub fn acknowledge(&mut self, pr_id: &str, cx: &mut Context<Self>) {
        if self
            .attention
            .as_mut()
            .map(Arc::make_mut)
            .is_some_and(|attention| attention.snapshots.acknowledge(pr_id))
        {
            self.schedule_persist(cx);
            self.generation += 1;
            cx.notify();
        }
    }

    pub fn toggle_watch(&mut self, row: &BoardRow, cx: &mut Context<Self>) -> Option<String> {
        let prefix = self.transport.noun().prefix();
        let attention = self.attention.as_mut().map(Arc::make_mut)?;
        let was_watched = attention.is_watched(&row.id);
        let evicted = attention.toggle_watch(row);
        let message = if was_watched {
            format!("Stopped watching {prefix}{}", row.number)
        } else if let Some(evicted) = evicted {
            format!(
                "Watching {prefix}{} · evicted {}{prefix}{}",
                row.number, evicted.repo, evicted.number
            )
        } else {
            format!("Watching {prefix}{}", row.number)
        };
        self.schedule_persist(cx);
        self.generation += 1;
        cx.notify();
        Some(message)
    }

    pub fn set_snooze(
        &mut self,
        row: &BoardRow,
        condition: SnoozeCondition,
        cx: &mut Context<Self>,
    ) {
        if let Some(attention) = self.attention.as_mut().map(Arc::make_mut) {
            attention.set_snooze(AttentionState::snooze_for(row, condition));
            self.schedule_persist(cx);
            self.update_badge();
            self.generation += 1;
            cx.notify();
        }
    }

    pub fn cancel_snooze(&mut self, pr_id: &str, cx: &mut Context<Self>) {
        if self
            .attention
            .as_mut()
            .map(Arc::make_mut)
            .is_some_and(|attention| attention.cancel_snooze(pr_id))
        {
            self.schedule_persist(cx);
            self.update_badge();
            self.generation += 1;
            cx.notify();
        }
    }

    pub fn wake_timed_snoozes(&mut self, cx: &mut Context<Self>) {
        let rows = if self.preview {
            &[]
        } else {
            self.rows.as_slice()
        };
        let woke = self
            .attention
            .as_mut()
            .map(Arc::make_mut)
            .map(|attention| attention.wake_due(rows, Utc::now()))
            .unwrap_or_default();
        if !woke.is_empty() {
            self.schedule_persist(cx);
            self.update_badge();
            self.generation += 1;
            cx.notify();
        }
    }

    /// Select one of the dashboards. The previous queue's rows are stashed
    /// and the target queue is restored from cache immediately (if seen
    /// before) so the table never flashes empty; a background refresh then
    /// updates it in place (critique #1), unless it synced in the last
    /// [`FRESH_ON_SWITCH`] or its refresh is still running.
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        self.stash_current();
        self.mode = mode;
        self.restore_queue(cx);
    }

    fn reset_and_refetch(&mut self, cx: &mut Context<Self>) {
        self.clear_rows();
        self.error = None;
        self.cancel_retry();
        self.pagination = BoardPagination::default();
        self.invalidate_all(); // in-flight fetches are for the old scope
        self.refresh(cx);
        cx.notify();
    }

    /// How long the refresh timer sleeps: until the open view's last refresh
    /// is `interval` old, or a whole `interval` when it already is (a back-off
    /// or a running fetch held the last one up).
    pub fn refresh_wait(&self, interval: Duration) -> Duration {
        match self.last_started() {
            Some(started) if started.elapsed() < interval => interval - started.elapsed(),
            _ => interval,
        }
    }

    /// The timer's refresh: only when the open view's last one started at
    /// least `interval` ago (less a second for timer slack), so a view switch
    /// or a manual refresh moves the next one back instead of being followed
    /// by another.
    pub fn refresh_if_due(&mut self, interval: Duration, cx: &mut Context<Self>) {
        let due = self
            .last_started()
            .is_none_or(|started| started.elapsed() + Duration::from_secs(1) >= interval);
        if due {
            self.refresh(cx);
        }
    }

    /// Seconds until the next allowed fetch while backing off after a
    /// rate-limit hit, or `None` if a fetch could run now. Lets the UI show a
    /// "paused — retrying in Xm" state instead of a permanent "Loading…" when a
    /// switch to an unseen queue lands inside a back-off window.
    pub fn backoff_remaining(&self) -> Option<u64> {
        let now = Local::now().timestamp().max(0) as u64;
        self.backoff_until.filter(|&u| u > now).map(|u| u - now)
    }

    /// False while backing off after a rate-limit hit, and when the budget is
    /// down to the reserve kept for the person's own `gh` and `git` use, which
    /// starts a back-off and says so.
    fn budget_allows(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Local::now().timestamp().max(0) as u64;
        if let Some(until) = self.backoff_until {
            if now < until {
                return false; // quietly wait out the backoff window
            }
            self.backoff_until = None;
        }
        let Some(rate) = &self.rate else {
            return true;
        };
        let Some(until) = rate.pause_until(now) else {
            return true;
        };
        self.backoff_until = Some(until);
        self.pause_reason = PauseReason::BudgetLow {
            remaining: rate.remaining,
        };
        cx.notify();
        false
    }

    /// The paused line, counting down, while fetching waits out a rate
    /// limit or the budget's reserve.
    pub fn pause_text(&self) -> Option<String> {
        self.backoff_remaining()
            .map(|secs| paused_text_for(self.pause_reason, secs, self.transport.display_name()))
    }

    /// Kick off one fetch unless one is in flight or we are backing off.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.fetch_queue(self.mode, cx);
    }

    /// Once a run, after the open view's first board: load My PRs or the
    /// Review queue — whichever is not open — in the background when it has
    /// no saved board, so the first switch to it shows rows at once instead
    /// of waiting out its searches. Sent after the open view's answer, never
    /// beside it, and without followed PRs (the open view's refresh carries
    /// those).
    fn prefetch_other_view(&mut self, cx: &mut Context<Self>) {
        if self.prefetched {
            return;
        }
        self.prefetched = true;
        let other = match self.mode {
            Mode::Authored => Mode::Review,
            Mode::Review => Mode::Authored,
            Mode::AllOpen => return,
        };
        let key = (self.scope.clone(), other);
        if self.cache.contains_key(&key) {
            return; // its saved board shows at once; the switch refreshes it
        }
        self.fetch_queue(other, cx);
    }

    /// One fetch of `mode` in the open scope: the open view's refresh, or the
    /// background load of [`Self::prefetch_other_view`].
    fn fetch_queue(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let current = mode == self.mode;
        let key = (self.scope.clone(), mode);
        if self.setup != SetupStatus::Ready || self.slots.get(&key).is_some_and(|s| s.in_flight) {
            return;
        }
        if mode == Mode::AllOpen && self.scope.is_all() {
            return; // unreachable from the UI; the body says to pick one
        }
        if self.awaits_repository() {
            return; // nothing to ask until one is chosen
        }
        let Some(me) = self.me.clone() else {
            return;
        };
        if !self.budget_allows(cx) {
            return;
        }
        let filter = if mode == Mode::AllOpen {
            self.remote_filter.clone()
        } else {
            RemoteFilter::default()
        };
        let epoch = self.start_fetch(&key, filter.clone(), false);
        if current {
            self.error = None;
            // A scheduled retry is this refresh now; the attempt count stays
            // so a run of failures still ends.
            self.retry_epoch += 1;
            self.retry_at = None;
        }
        cx.notify();

        let transport = self.transport.clone();
        let scope = self.scope.clone();
        let config = self.config.clone();
        let sent_filter = filter.clone();
        let (tracked_ids, tracked_total) = if current {
            self.attention
                .as_ref()
                .map(|attention| {
                    attention.tracked_ids(transport.max_tracked_per_refresh(), self.tracked_cursor)
                })
                .unwrap_or_default()
        } else {
            (Vec::new(), self.tracked_total)
        };
        self.tracked_total = tracked_total;
        if current && tracked_total > 0 {
            self.tracked_cursor = (self.tracked_cursor + tracked_ids.len()) % tracked_total;
        }
        // A followed PR the board already shows needs only its state, as does
        // a watch known to be closed or gone: its full row would cost as much
        // as a search result on the request GitHub cuts off at ~10 s.
        let on_board: HashSet<&str> = self.rows.iter().map(|row| row.id.as_str()).collect();
        let (tracked_status, tracked_rows): (Vec<String>, Vec<String>) =
            tracked_ids.into_iter().partition(|id| {
                (!self.preview && on_board.contains(id.as_str()))
                    || self
                        .attention
                        .as_ref()
                        .and_then(|attention| attention.watch(id))
                        .is_some_and(|watch| {
                            matches!(
                                watch.status,
                                TrackedStatus::Closed | TrackedStatus::Inaccessible
                            )
                        })
            });
        // A view GitHub could not answer in time keeps its smaller pages; the
        // flag lives in the view's pagination, so it lasts until a scope
        // change resets it or the app quits.
        let page_size = if current {
            self.pagination.pages()
        } else {
            self.cache
                .get_mut(&key)
                .map(|queue| queue.pagination.pages())
                .unwrap_or_default()
        };

        // The seconds in the progress line: one repaint a second while this
        // refresh runs, and none once it ends — never a running animation.
        let ticking = key.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let running = this.update(cx, |state, cx| {
                let Some(slot) = state.slots.get(&ticking) else {
                    return false;
                };
                let running = slot.in_flight && slot.epoch == epoch;
                if running && slot.step.is_some() && ticking == state.current_key() {
                    cx.notify();
                }
                running
            });
            if !running.unwrap_or(false) {
                break;
            }
        })
        .detach();

        // At most a handful of events a refresh (`FetchProgress`).
        let (progress_tx, progress_rx) = async_channel::bounded::<FetchProgress>(8);
        let cold_all_open =
            mode == Mode::AllOpen && self.last_synced.is_none() && self.rows.is_empty();
        cx.spawn(async move |this, cx| {
            let fetching = cx.background_executor().spawn(async move {
                // The `gh` subprocess blocks; that is fine on the
                // background pool for a call made every few minutes.
                let tracked = Tracked {
                    rows: &tracked_rows,
                    status: &tracked_status,
                };
                // A full channel drops the event: the result still lands.
                let mut report = |event: FetchProgress| {
                    let _ = progress_tx.try_send(event);
                };
                if cold_all_open {
                    return transport.fetch_cold_all_open(
                        &scope,
                        &me,
                        &config,
                        &filter,
                        tracked,
                        page_size,
                        &mut report,
                    );
                }
                transport.fetch_view_with_progress(
                    mode,
                    &scope,
                    &me,
                    &config,
                    &filter,
                    tracked,
                    page_size,
                    &mut report,
                )
            });
            // Ends when the fetch drops its sender, i.e. when it returns.
            while let Ok(event) = progress_rx.recv().await {
                let shown = this.update(cx, |state, cx| {
                    if state.fetch_progress(&key, epoch, event) {
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    break;
                }
            }
            let fetched = fetching.await;

            let _ = this.update(cx, |state, cx| {
                if !state.finish_fetch(&key, epoch) {
                    return;
                }
                state.fetched_this_run = true;
                match fetched {
                    Ok(board) => {
                        let opened = key == state.current_key();
                        state.accept_refresh(key, board, sent_filter, cx);
                        if opened {
                            state.prefetch_other_view(cx);
                        }
                    }
                    Err(error) => state.fetch_failed(key, error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Retain only the newest cumulative preview, and only until this
    /// queue has an accepted board (even an empty one). Repaint if visible.
    fn fetch_progress(&mut self, key: &QueueKey, epoch: u64, event: FetchProgress) -> bool {
        let current = *key == self.current_key();
        let Some(slot) = self.slots.get_mut(key) else {
            return false;
        };
        if slot.epoch != epoch || !slot.in_flight {
            return false;
        }
        match event {
            FetchProgress::Step { step, retry } => slot.step = Some((step, retry)),
            FetchProgress::Rows(board) => {
                let synced = if current {
                    self.last_synced
                } else {
                    self.cache.entries.get(key).and_then(|q| q.last_synced)
                };
                if synced.is_some() {
                    return false;
                }
                slot.preview = Some(Preview {
                    rows: board.rows,
                    truncated: board.truncated,
                    total: board.total,
                    access: board.access,
                });
                if current {
                    self.show_preview(key);
                    self.generation += 1;
                    self.page_generation = self.generation;
                }
            }
        }
        current
    }

    fn show_preview(&mut self, key: &QueueKey) {
        let Some(slot) = self.slots.get_mut(key) else {
            return;
        };
        let Some(mut preview) = slot.preview.take() else {
            return;
        };
        self.rows_filter = slot.filter.clone();
        self.keep_known_conflicts(&mut preview.rows, key.1);
        self.rows = preview.rows;
        self.truncated = preview.truncated;
        self.total = preview.total;
        self.access = preview.access;
        self.preview = true;
    }

    /// The open view shows rows from a first load that is still running, or
    /// whose rest failed.
    pub fn showing_preview(&self) -> bool {
        self.preview && self.last_synced.is_none() && !self.rows.is_empty()
    }

    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_loading(&mut self, minutes: Option<i64>, step: FetchStep) {
        let key = self.current_key();
        let epoch = self.start_fetch(&key, self.rows_filter.clone(), false);
        self.last_synced = minutes.map(|m| Local::now() - chrono::Duration::minutes(m));
        self.preview = minutes.is_none() && !self.rows.is_empty();
        self.fetch_progress(&key, epoch, FetchProgress::Step { step, retry: false });
        self.generation += 1;
    }

    pub fn fetch_step(&self) -> Option<FetchStep> {
        self.slots
            .get(&self.current_key())?
            .step
            .map(|(step, _)| step)
    }

    /// The open view's progress line while a refresh runs and has said which
    /// request it waits for; `None` otherwise.
    pub fn fetch_progress_text(&self) -> Option<String> {
        let slot = self.slots.get(&self.current_key())?;
        if !slot.in_flight {
            return None;
        }
        let (step, retry) = slot.step?;
        let elapsed = slot
            .started
            .map_or(0, |started| started.elapsed().as_secs());
        if let FetchStep::MorePages { loaded, total } = step {
            if self.last_synced.is_some() && !retry {
                let count =
                    total.map_or_else(|| loaded.to_string(), |n| format!("{loaded} of {n}"));
                return Some(format!(
                    "Update: {count} {}s fetched… {elapsed} s",
                    self.transport.noun().short()
                ));
            }
        }
        Some(self.transport.noun().fetch_progress_text_for(
            self.mode,
            self.scope.is_all(),
            step,
            retry,
            elapsed,
            // The header already gives the age before the live step.
            None,
            self.transport.display_name(),
        ))
    }

    /// A refresh's answer: observed, then shown, or kept in the cache when
    /// the person has switched to another queue since it was asked for.
    fn accept_refresh(
        &mut self,
        key: QueueKey,
        mut board: BoardFetch,
        sent_filter: RemoteFilter,
        cx: &mut Context<Self>,
    ) {
        let mode = key.1;
        self.keep_known_conflicts(&mut board.rows, mode);
        let other_views = if key.0.is_all() {
            None
        } else {
            board.take_other_views()
        };
        for tracked in &mut board.tracked {
            if let Some(row) = tracked.row.as_mut() {
                // Tracked rows read as in Involving me: your PRs as
                // authored, anyone else's as another author's.
                self.keep_known_conflicts(std::slice::from_mut(row), Mode::Authored);
            }
        }
        self.tracked_loaded = board.tracked.len();
        self.process_tracked(&board.tracked, cx);
        self.apply_place_status(&board.tracked, cx);
        let shown: HashSet<&str> = board.rows.iter().map(|row| row.id.as_str()).collect();
        let observed: Vec<&BoardRow> = board
            .rows
            .iter()
            .chain(
                board
                    .tracked
                    .iter()
                    .filter_map(|tracked| tracked.row.as_ref())
                    .filter(|row| !shown.contains(row.id.as_str())),
            )
            .collect();
        self.process_accepted_rows(&observed, mode, cx);
        self.rate = board.rate.take();
        let synced = Some(Local::now());
        // The view's own answer is newer than anything All open read for it.
        self.derived.remove(&key);
        if let (Some(views), Some(synced)) = (other_views, synced) {
            for (other, mut rows) in [
                (Mode::Authored, views.authored),
                (Mode::Review, views.review),
            ] {
                self.keep_known_conflicts(&mut rows, other);
                self.derived
                    .insert((key.0.clone(), other), DerivedQueue { rows, synced });
            }
        }
        if key == self.current_key() {
            self.shown_derived = None;
            self.reader_refresh(&board, cx);
            self.retry_attempts = 0; // loaded: the next failure starts over
            self.preview = false;
            self.rows = board.rows;
            if self.place_checks.verifying_login {
                for item in &mut board.tracked {
                    item.row = None;
                }
                self.place_checks.pending = Some(board.tracked);
            } else {
                self.check_places(&board.tracked, cx);
            }
            self.truncated = board.truncated;
            self.total = board.total;
            self.rows_filter = sent_filter;
            self.access = board.access;
            // A deliberate refresh starts again at page one; load-more
            // cursors are only preserved by queue cache restoration.
            self.pagination = board.pagination;
            self.last_synced = synced;
            self.generation += 1;
            self.page_generation = self.generation;
        } else {
            self.cache.insert(
                key,
                CachedQueue {
                    rows: board.rows,
                    last_synced: synced,
                    truncated: board.truncated,
                    pagination: board.pagination,
                    total: board.total,
                    rows_filter: sent_filter,
                    used: 0,
                },
            );
        }
        self.update_badge();
        self.schedule_board_save(cx);
    }

    /// A refresh or Load more failed. A rate limit pauses every view; a token
    /// GitHub refuses opens the sign-in screen; a timeout makes that view ask
    /// for smaller pages from now on. Other errors are shown only on the view
    /// they belong to, and one that is worth another try as it is (GitHub's
    /// cut-off, a server error, the network) schedules one for the open
    /// view, so the board heals itself without a click.
    fn fetch_failed(&mut self, key: QueueKey, error: GhError, cx: &mut Context<Self>) {
        let current = key == self.current_key();
        match error {
            ref error @ (GhError::RateLimited {
                reset_epoch,
                retry_after_secs,
            }
            | GhError::ProviderRateLimited {
                reset_epoch,
                retry_after_secs,
                ..
            }) => {
                let now = Local::now().timestamp().max(0) as u64;
                let wait = rate_limited_wait_secs(reset_epoch, retry_after_secs, now);
                self.backoff_until = Some(now + wait);
                self.pause_reason = error
                    .rate_limit_provider()
                    .map_or(PauseReason::RateLimited, |provider| {
                        PauseReason::ProviderRateLimited { provider }
                    });
            }
            ref error if signed_out(error, &self.gitlab_sign_in).is_some() => {
                self.setup = SetupStatus::NotAuthenticated(
                    signed_out(error, &self.gitlab_sign_in).unwrap_or_default(),
                )
            }
            error => {
                if self.transport.gave_up(&error) {
                    // The provider gave up even on its last step (GitHub's
                    // 15-row page, GitLab's 30 without `stack`): the next
                    // try starts there rather than full again.
                    let tiny = prmarmot_core::board::PageSize::Tiny;
                    if current {
                        self.pagination.mark_pages(tiny);
                        if let Some(queue) = self.shown_derived.as_mut() {
                            queue.pagination.mark_pages(tiny);
                        }
                    } else if let Some(queue) = self.cache.get_mut(&key) {
                        queue.pagination.mark_pages(tiny);
                    }
                }
                if current {
                    self.error = Some(error.message_for(self.transport.display_name()));
                    if error.is_transient() {
                        self.schedule_retry(cx);
                    }
                }
            }
        }
    }

    /// Try the open queue's refresh again after the next of
    /// [`prmarmot_core::github::rate_limit::REFRESH_RETRY_WAIT_SECS`],
    /// unless they are spent. The task checks it still has something to do
    /// when it wakes: a refresh of any kind or a queue change in between
    /// bumped the epoch.
    fn schedule_retry(&mut self, cx: &mut Context<Self>) {
        let Some(wait) = retry_wait(self.retry_attempts) else {
            return;
        };
        self.retry_attempts += 1;
        self.retry_epoch += 1;
        let epoch = self.retry_epoch;
        self.retry_at = Some(Instant::now() + wait);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |state, cx| {
                if state.retry_epoch != epoch {
                    return;
                }
                state.retry_at = None;
                state.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The open queue changed: whatever was scheduled was the old one's.
    fn cancel_retry(&mut self) {
        self.retry_epoch += 1;
        self.retry_at = None;
        self.retry_attempts = 0;
    }

    /// Seconds until the scheduled retry of the open queue's failed refresh,
    /// or `None` when none is scheduled.
    pub fn retry_remaining(&self) -> Option<u64> {
        self.retry_at
            .map(|at| at.saturating_duration_since(Instant::now()).as_secs())
    }

    /// The open queue's error, with the retry that is coming counted down
    /// after it when one is scheduled.
    pub fn error_text(&self) -> Option<String> {
        let error = self.error.as_deref()?;
        Some(match self.retry_remaining() {
            Some(secs) => retrying_text(error, secs),
            None => error.to_owned(),
        })
    }

    pub fn can_load_more(&self) -> bool {
        !self.syncing()
            && (self.mode != Mode::AllOpen || self.rows_filter == self.remote_filter)
            && self.backoff_remaining().is_none()
            && self.pagination.can_load_more(self.mode)
    }

    /// Whether GitHub has another page for this view, whether or not a
    /// fetch is running right now.
    pub fn pagination_can_load_more(&self) -> bool {
        self.pagination.can_load_more(self.mode)
    }

    pub fn page_limit_reached(&self) -> bool {
        self.pagination.page_limit_reached(self.mode)
    }

    /// Fetch one page for every non-exhausted alias. This is user-invoked only;
    /// refresh and the timer never auto-paginate.
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.can_load_more() {
            return;
        }
        let Some(me) = self.me.clone() else {
            return;
        };
        if !self.budget_allows(cx) {
            return;
        }
        let mode = self.mode;
        let key = self.current_key();
        let epoch = self.start_fetch(&key, self.rows_filter.clone(), true);
        self.error = None;
        cx.notify();
        let transport = self.transport.clone();
        let scope = self.scope.clone();
        let config = self.config.clone();
        let current = BoardFetch {
            rows: self.rows.clone(),
            rate: self.rate.clone(),
            truncated: self.truncated,
            pagination: self.pagination.clone(),
            tracked: Vec::new(),
            access: self.access,
            total: self.total,
        };
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move { transport.fetch_more(mode, &scope, &me, &config, &current) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if !state.finish_fetch(&key, epoch) {
                    return;
                }
                match fetched {
                    Ok(board) => state.accept_more(key, board, cx),
                    Err(error) => state.fetch_failed(key, error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Load more's answer: the earlier rows plus the new page. Loading older
    /// pages does not refresh the earlier rows, so the sync time stays.
    fn accept_more(&mut self, key: QueueKey, mut board: BoardFetch, cx: &mut Context<Self>) {
        let mode = key.1;
        self.keep_known_conflicts(&mut board.rows, mode);
        let observed: Vec<&BoardRow> = board.rows.iter().collect();
        self.process_accepted_rows(&observed, mode, cx);
        self.rate = board.rate;
        let current = key == self.current_key();
        if let Some(queue) = self.shown_derived.as_mut().filter(|_| current) {
            // A Load more of the view's own board, asked before rows read
            // from All open covered it: the page joins that board.
            queue.rows = board.rows;
            queue.truncated = board.truncated;
            queue.total = board.total;
            queue.pagination = board.pagination;
        } else if current {
            let added = board.rows.len().saturating_sub(self.rows.len());
            self.rows = board.rows;
            self.truncated = board.truncated;
            self.total = board.total;
            self.access = board.access;
            self.pagination = board.pagination;
            self.generation += 1;
            self.page_generation = self.generation;
            self.loaded_more = Some((self.generation, added));
        } else if let Some(queue) = self.cache.get_mut(&key) {
            // The person switched queues while it loaded: the page joins
            // the queue it was asked for.
            queue.rows = board.rows;
            queue.truncated = board.truncated;
            queue.total = board.total;
            queue.pagination = board.pagination;
        }
        self.update_badge();
        self.schedule_board_save(cx);
    }

    /// GitHub reports mergeability as UNKNOWN while it recomputes (after
    /// every base-branch push); keep the conflict it reported last time so the
    /// row doesn't flicker and the attention state doesn't record a phantom
    /// "changed, then changed back".
    fn keep_known_conflicts(&self, rows: &mut [BoardRow], mode: Mode) {
        let (Some(attention), Some(me)) = (self.attention.as_ref(), self.me.as_deref()) else {
            return;
        };
        carry_forward_conflicts(
            rows,
            |id| attention.snapshots.last_conflict(id),
            mode,
            me,
            &self.config,
        );
    }

    fn process_tracked(&mut self, tracked: &[TrackedPr], cx: &mut Context<Self>) {
        let Some(attention) = self.attention.as_mut().map(Arc::make_mut) else {
            return;
        };
        let mut dirty = false;
        let mut notices = Vec::new();
        for tracked in tracked {
            let status = match tracked.status {
                TrackedPrStatus::Open => TrackedStatus::Open,
                TrackedPrStatus::Closed => TrackedStatus::Closed,
                TrackedPrStatus::Merged => TrackedStatus::Merged,
                TrackedPrStatus::Inaccessible => TrackedStatus::Inaccessible,
            };
            let update = attention.apply_tracked_status(&tracked.pr_id, status);
            dirty |= update.changed();
            let first = self.status_baselines.insert(tracked.pr_id.clone());
            if first
                || update.changed_from.is_none()
                || !self.attention_preferences.notifications
                || update.was_snoozed
                || self.focused_selected_pr.as_deref() == Some(&tracked.pr_id)
            {
                continue;
            }
            let Some(watch) = attention.watch(&tracked.pr_id) else {
                continue;
            };
            if let Some((title, body)) = self.transport.noun().watched_status_notice(
                tracked.status,
                &watch.repo,
                watch.number,
                &watch.title,
            ) {
                notices.push((
                    title.to_owned(),
                    body,
                    tracked.pr_id.clone(),
                    watch.url.clone(),
                ));
            }
        }
        for (title, body, pr_id, url) in notices {
            self.platform.notify(
                title,
                body,
                pr_id,
                url,
                self.attention_preferences.notification_sound,
                self.transport.noun(),
            );
        }
        if dirty {
            self.schedule_persist(cx);
        }
    }

    /// The demo's attention markers on the first three rows: one changed
    /// since you looked, one watched, one snoozed.
    fn seed_demo_attention(&mut self, rows: &[&BoardRow]) {
        let Some(attention) = self.attention.as_mut().map(Arc::make_mut) else {
            return;
        };
        if let Some(row) = rows.first() {
            let mut before = observation(row);
            before.updated_at = Some("2026-09-01T00:00:00Z".into());
            before.semantic.ci = prmarmot_core::attention::ObservedCi::Running;
            let _ = attention.snapshots.observe(&row.id, before);
        }
        if let Some(row) = rows.get(1) {
            if !attention.is_watched(&row.id) {
                attention.toggle_watch(row);
            }
        }
        if let Some(row) = rows.get(2) {
            if attention.snooze(&row.id).is_none() {
                attention.set_snooze(AttentionState::snooze_for(
                    row,
                    SnoozeCondition::Until {
                        deadline: Utc::now() + chrono::Duration::hours(6),
                    },
                ));
            }
        }
    }

    fn process_accepted_rows(&mut self, rows: &[&BoardRow], mode: Mode, cx: &mut Context<Self>) {
        if self.demo_attention {
            self.demo_attention = false;
            self.seed_demo_attention(rows);
        }
        let Some(attention) = self.attention.as_mut().map(Arc::make_mut) else {
            return;
        };
        // All open records only the PRs that already have a snapshot or that
        // involve you (`AttentionState::observes`, shared with the iPad).
        let observed: Vec<&BoardRow> = rows
            .iter()
            .copied()
            .filter(|row| attention.observes(mode, row))
            .collect();
        let woke = attention.wake_due(rows, Utc::now());
        let mut dirty = !woke.is_empty();
        let mut notices = Vec::new();
        for row in observed {
            let previous = attention
                .snapshots
                .snapshot(&row.id)
                .map(|snapshot| snapshot.latest.clone());
            let result = match attention.snapshots.observe(&row.id, observation(row)) {
                Ok(result) => result,
                Err(error) => {
                    attention.storage_error = Some(error.to_string());
                    continue;
                }
            };
            dirty |= result.kind != ObservationKind::Unchanged;

            // Persisted history may describe a transition, but the first
            // successful observation of each PR in this process is baseline-only.
            let first_this_run = self.process_baselines.insert(row.id.clone());
            if first_this_run
                || !matches!(
                    result.kind,
                    ObservationKind::Changed {
                        semantic_transition: true
                    }
                )
            {
                continue;
            }
            let case = NotifyCase {
                notifications: self.attention_preferences.notifications,
                all_needs_action: self.attention_preferences.notify_all_needs_action,
                me: self.me.as_deref().unwrap_or_default(),
                watched: attention.is_watched(&row.id),
                snoozed: attention.snooze(&row.id).is_some(),
                focused: self.focused_selected_pr.as_deref() == Some(&row.id),
                needed_action_before: previous.as_ref().map(semantic_needs_action),
            };
            if !should_notify(&case, row) {
                continue;
            }
            if let Some(notice) = self
                .transport
                .noun()
                .semantic_notice(previous.as_ref(), row)
            {
                notices.push((notice.title, notice.body, row.id.clone(), row.url.clone()));
            }
        }
        for (title, body, pr_id, url) in notices {
            self.platform.notify(
                title,
                body,
                pr_id,
                url,
                self.attention_preferences.notification_sound,
                self.transport.noun(),
            );
        }
        if dirty {
            self.schedule_persist(cx);
        }
    }

    fn update_badge(&mut self) {
        let snoozed = |id: &str| {
            self.attention
                .as_ref()
                .is_some_and(|attention| attention.snooze(id).is_some())
        };
        // Rows read from All open count nothing: the view's own board does.
        let (active_rows, active_synced) = match &self.shown_derived {
            Some(queue) => (queue.rows.as_slice(), queue.last_synced),
            None => (self.rows.as_slice(), self.last_synced),
        };
        let mut authored_loaded = self.mode == Mode::Authored && active_synced.is_some();
        let mut review_loaded = self.mode == Mode::Review && active_synced.is_some();
        let mut ids = HashSet::new();
        let mut visit = |mode: Mode, rows: &[BoardRow]| {
            match mode {
                Mode::Authored => authored_loaded = true,
                Mode::Review => review_loaded = true,
                Mode::AllOpen => return,
            }
            // The header's rule, so the badge and "need you" can't drift
            // apart: your own PRs under Needs action, reviews asked of you.
            for row in rows {
                if prmarmot_core::status::row_needs_you(row) && !snoozed(&row.id) {
                    ids.insert(row.id.clone());
                }
            }
        };
        for (mode, rows) in loaded_badge_sources(
            &self.scope,
            self.mode,
            active_rows,
            active_synced.is_some(),
            &self.cache,
        ) {
            visit(mode, rows);
        }
        self.badge_count = ids.len();
        self.badge_coverage_complete = authored_loaded && review_loaded;
        self.platform
            .set_badge(self.badge_count, self.attention_preferences.dock_badge);
    }

    fn schedule_persist(&mut self, cx: &mut Context<Self>) {
        self.persistence_revision = self.persistence_revision.wrapping_add(1);
        self.ensure_persistence_flush_on_quit(cx);
        if self.persistence_in_flight {
            return;
        }
        self.spawn_persist(Duration::from_millis(250), cx);
    }

    fn ensure_persistence_flush_on_quit(&mut self, cx: &mut Context<Self>) {
        if self.persistence_quit_subscription.is_some() {
            return;
        }
        self.persistence_quit_subscription = Some(cx.on_app_quit(|state, cx| {
            // Await an in-flight writer before writing the newest snapshot,
            // preventing an older save from replacing quit-time state through
            // the shared temp path. A debounce-only task is canceled below.
            state.persistence_quitting = true;
            let pending = if state.persistence_in_flight {
                state.persistence_task.take()
            } else {
                // Do not spend GPUI's shutdown grace period waiting out the
                // 250 ms debounce; dropping the task cancels that timer and
                // the newest snapshot is written immediately below.
                state.persistence_task.take();
                None
            };
            let snapshot = state.attention.clone();
            let executor = cx.background_executor().clone();
            async move {
                if let Some(pending) = pending {
                    pending.await;
                }
                if let Some(snapshot) = snapshot {
                    let _ = executor.spawn(async move { snapshot.save() }).await;
                }
            }
        }));
    }

    /// What a save writes now. The save counts as running only when there is
    /// something to write: after a Disconnect there is not, and a flag nobody
    /// clears would keep the next account from ever saving.
    fn begin_save(&mut self) -> Option<Arc<AttentionState>> {
        let snapshot = self.attention.clone()?;
        self.persistence_in_flight = true;
        Some(snapshot)
    }

    fn spawn_persist(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let revision = self.persistence_revision;
        self.persistence_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let snapshot = match this.update(cx, |state, _| {
                if state.persistence_revision != revision || state.persistence_in_flight {
                    return None;
                }
                state.begin_save()
            }) {
                Ok(Some(snapshot)) => snapshot,
                _ => return,
            };
            let result = cx
                .background_executor()
                .spawn(async move { snapshot.save() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.persistence_in_flight = false;
                if let Err(error) = result {
                    if let Some(attention) = state.attention.as_mut().map(Arc::make_mut) {
                        attention.storage_error = Some(error);
                    }
                    cx.notify();
                }
                if state.persistence_revision != revision && !state.persistence_quitting {
                    // Changes made during the write are coalesced into exactly
                    // one follow-up writer; no blocking saves can overlap.
                    state.spawn_persist(Duration::ZERO, cx);
                }
            });
        }));
    }
}

/// Where a notification's "Open pull request" goes when its PR isn't shown
/// on the board (the other queue, a filter, a collapsed group, or gone
/// since): the browser, with a line saying so. Returns the URL to open and
/// that line. `watched` is `AppState::watched_fallback`'s answer.
pub fn off_board_click(
    url: String,
    watched: Option<(String, String)>,
    noun: RequestNoun,
) -> (String, String) {
    match watched {
        Some((url, status)) => (url, format!("Watched {} opened · {status}", noun.short())),
        None => (url, "Opened in the browser: it isn't shown here".into()),
    }
}

/// The rows the badge counts over: the open scope's loaded My PRs and
/// review queue, on screen or cached. Other scopes' cached rows stay out,
/// so the badge means the same whether or not another repository was
/// opened on the way.
fn loaded_badge_sources<'a>(
    scope: &BoardScope,
    active_mode: Mode,
    active_rows: &'a [BoardRow],
    active_loaded: bool,
    cache: &'a QueueCache,
) -> Vec<(Mode, &'a [BoardRow])> {
    // All open adds nothing: the badge counts your PRs and reviews asked of
    // you, which My PRs and the review queue already hold, not everyone's.
    let mut sources = Vec::with_capacity(VIEWS);
    if active_loaded && active_mode != Mode::AllOpen {
        sources.push((active_mode, active_rows));
    }
    sources.extend(cache.iter().filter_map(|((cached_scope, mode), cached)| {
        (cached_scope == scope
            && *mode != active_mode
            && *mode != Mode::AllOpen
            && cached.last_synced.is_some())
        .then_some((*mode, cached.rows.as_slice()))
    }));
    sources
}

/// "just now" / "3m ago" / "2h 15m ago" — static text, recomputed on notify.
pub fn refresh_interval(config_secs: Option<u64>) -> Duration {
    prmarmot_local::config::refresh_interval(config_secs)
}

/// Whether these places are this session's only: never for no places.
fn session_only(reading: Option<&prmarmot_local::reading_state::ReadingState>) -> bool {
    reading.is_some_and(|reading| reading.storage_error().is_some())
}

/// The pull requests with a place, owned, to compare after a change.
fn marked(reading: &prmarmot_local::reading_state::ReadingState) -> Vec<String> {
    reading
        .places
        .marked(chrono::Utc::now())
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// One reader and one hourly status batch per account. Neither belongs to
/// a queue: changing the board or its filters does not reset either.
#[derive(Default)]
struct PlaceChecks {
    active: Option<String>,
    /// One return target can use board evidence, never its own requests.
    suspended: Option<String>,
    closed: bool,
    last_attempt: Option<Instant>,
    last_reader_check: Option<freshness::ReaderCheck>,
    reader_wait: Option<gpui::Task<()>>,
    verifying_login: bool,
    /// Only the latest board's bounded tracked statuses, never its rows.
    pending: Option<Vec<TrackedPr>>,
}

impl PlaceChecks {
    fn candidates(
        &self,
        places: &Places,
        shown: impl Fn(&str) -> bool,
        tracked: &[TrackedPr],
        now: Instant,
    ) -> Vec<String> {
        if self.verifying_login
            || self
                .last_attempt
                .is_some_and(|last| now.duration_since(last) < Duration::from_secs(3600))
        {
            return Vec::new();
        }
        // Search rows are open. Their absence proves nothing. Don't ask
        // twice for a watched PR, even when access was refused.
        places
            .recent(Utc::now())
            .into_iter()
            .filter(|p| self.active.as_deref() != Some(p.pr_id.as_str()))
            .filter(|p| self.suspended.as_deref() != Some(p.pr_id.as_str()))
            .filter(|p| !shown(&p.pr_id))
            .filter(|p| !tracked.iter().any(|t| t.pr_id == p.pr_id))
            .take(MAX_READING_PLACES)
            .map(|p| p.pr_id.clone())
            .collect()
    }

    fn apply(&mut self, places: &mut Places, tracked: &[TrackedPr]) -> bool {
        let now = Utc::now();
        let mut changed = false;
        for item in tracked {
            let closed = match item.status {
                TrackedPrStatus::Closed | TrackedPrStatus::Merged => true,
                TrackedPrStatus::Open => false,
                TrackedPrStatus::Inaccessible => continue,
            };
            // Check again at delivery: the reader could have opened
            // while this answer was in flight.
            if self.active.as_ref() == Some(&item.pr_id) {
                self.closed = closed;
            } else if closed {
                changed |= places.finish(&item.pr_id, now);
            }
        }
        changed
    }

    fn leave(
        &mut self,
        reading: &mut prmarmot_local::reading_state::ReadingState,
        account: &SnapshotNamespace,
        place: Option<Place>,
        closed_id: Option<String>,
    ) -> bool {
        if account != reading.namespace() {
            return false;
        }
        let active = self.active.take();
        self.suspended = None;
        self.reader_wait = None;
        let closed = closed_id.or(active.filter(|_| self.closed));
        self.closed = false;
        let now = Utc::now();
        let saved = place.is_some_and(|place| reading.save_for(account, place, now));
        let finished = closed.is_some_and(|id| reading.places.finish(&id, now));
        saved || finished
    }
}

/// Reading places (spec R35-R46). Every change is written off the UI thread;
/// a failed write keeps this run's places in memory only.
impl AppState {
    /// After the first board and then at most hourly, use one GitHub nodes
    /// query. GitLab splits at 20; Pushin would spend one request per PR.
    fn check_places(&mut self, tracked: &[TrackedPr], cx: &mut Context<Self>) {
        if self.setup != SetupStatus::Ready
            || self.transport.display_name() != prmarmot_core::provider::GITHUB_NAME
        {
            return;
        }
        let Some(reading) = &self.reading else { return };
        let now = Instant::now();
        let shown = |id: &str| self.rows.iter().any(|row| row.id == id);
        let ids = self
            .place_checks
            .candidates(&reading.places, shown, tracked, now);
        if ids.is_empty() || !self.budget_allows(cx) {
            return;
        }
        self.place_checks.last_attempt = Some(now); // failures count too
        let connection = self.connection;
        let provider = self.transport.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { provider.fetch_tracked_status(&ids) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.connection != connection || state.setup != SetupStatus::Ready {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        if answer.rate.is_some() {
                            state.rate = answer.rate;
                        }
                        state.apply_place_status(&answer.tracked, cx);
                    }
                    Err(
                        error @ (GhError::RateLimited { .. } | GhError::ProviderRateLimited { .. }),
                    ) => {
                        state.fetch_failed(state.current_key(), error, cx);
                    }
                    Err(_) => return, // best effort, never fail or retry the board
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_place_status(&mut self, tracked: &[TrackedPr], cx: &mut Context<Self>) {
        if self.place_checks.verifying_login {
            return;
        }
        if let Some(reading) = &mut self.reading {
            if self.place_checks.apply(&mut reading.places, tracked) {
                self.generation += 1;
                self.write_places(cx);
            }
        }
    }

    /// Protect the saved ID while loading, then the actual identity the
    /// provider returned. The board-return row can be a different layer.
    pub fn reading_started(&mut self, pr_id: &str, closed: bool) {
        if self.place_checks.active.as_deref() != Some(pr_id) {
            self.place_checks.active = Some(pr_id.to_owned());
        }
        self.place_checks.closed = closed;
    }

    /// A checkpoint must not consume deferred evidence. On exit, save the
    /// final marks first, then hide the place even if this was only a peek.
    pub fn leave_reading(
        &mut self,
        account: &SnapshotNamespace,
        place: Option<Place>,
        closed_id: Option<String>,
        quitting: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(reading) = self.reading.as_mut() else {
            return;
        };
        let before = marked(reading);
        if !self.place_checks.leave(reading, account, place, closed_id) {
            return;
        }
        if quitting {
            self.flush_places_now();
        } else {
            self.remark(before);
            self.write_places(cx);
        }
    }

    /// Save a deliberate visit and write the file.
    pub fn save_place(
        &mut self,
        account: &SnapshotNamespace,
        place: prmarmot_core::reader::place::Place,
        cx: &mut Context<Self>,
    ) {
        let Some(reading) = self.reading.as_mut() else {
            return;
        };
        let before = marked(reading);
        if !reading.save_for(account, place, chrono::Utc::now()) {
            return;
        }
        self.remark(before);
        self.write_places(cx);
    }

    /// The account the open places belong to, for a reader to remember.
    pub fn reading_account(&self) -> Option<SnapshotNamespace> {
        self.reading
            .as_ref()
            .map(|reading| reading.namespace().clone())
    }

    /// Quit: write now, on this thread, so the write is done
    /// before the process ends (R38 "flush on ordinary quit").
    fn flush_places_now(&mut self) {
        let Some(reading) = self.reading.as_mut() else {
            return;
        };
        // After any write still in flight, never before it (P15).
        let gate = &self.reading_gate;
        let written = reading
            .snapshot()
            .and_then(|(path, bytes)| gate.write(gate.next(), &path, &bytes).map(|_| ()));
        if let Err(error) = written {
            reading.mark_session_only(error);
            self.reading_session_only = true;
        }
    }

    /// The reader is done with `pr_id`: its place as read (if any) is
    /// saved under the account it was read in, then finished, so it leaves
    /// Continue and Recent reads and keeps its Viewed marks.
    pub fn finish_place(
        &mut self,
        account: Option<&SnapshotNamespace>,
        pr_id: &str,
        place: Option<prmarmot_core::reader::place::Place>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(reading) = self.reading.as_mut() else {
            return false;
        };
        let before = marked(reading);
        let now = chrono::Utc::now();
        let saved = match (account, place) {
            (Some(account), Some(place)) => reading.save_for(account, place, now),
            _ => false,
        };
        // A read under another account never finishes this one's (R46).
        let finished = account.is_some_and(|account| account == reading.namespace())
            && reading.places.finish(pr_id, now);
        if saved || finished {
            self.remark(before);
            self.write_places(cx);
        }
        finished
    }

    /// Undo [`Self::finish_place`]: the place is back in Continue and
    /// Recent reads where it stood, and nothing opens. False when there is
    /// no finished place of `pr_id` under this account.
    pub fn unfinish_place(&mut self, pr_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(reading) = self.reading.as_mut() else {
            return false;
        };
        let before = marked(reading);
        if !reading.places.unfinish(pr_id, chrono::Utc::now()) {
            return false;
        }
        self.remark(before);
        self.write_places(cx);
        true
    }

    /// Forget reading position and viewed marks: exactly one record (R45).
    pub fn forget_place(&mut self, pr_id: &str, cx: &mut Context<Self>) {
        if let Some(reading) = self.reading.as_mut() {
            if reading.places.forget(pr_id).is_some() {
                // The row loses its book (R37).
                self.generation += 1;
                self.write_places(cx);
            }
        }
    }

    /// Clear reading history for this account only; attention untouched.
    pub fn clear_places(&mut self, cx: &mut Context<Self>) {
        if let Some(reading) = self.reading.as_mut() {
            let had = !reading.places.is_empty();
            reading.places.clear();
            if had {
                self.generation += 1;
            }
            self.write_places(cx);
        }
    }

    /// Push the rows again when the set of marked pull requests changed:
    /// the table's books are laid out with the rows (R37).
    fn remark(&mut self, before: Vec<String>) {
        let changed = self
            .reading
            .as_ref()
            .is_some_and(|reading| reading.places.marked(chrono::Utc::now()) != before);
        if changed {
            self.generation += 1;
        }
    }

    /// This account's places, or none: the session-only warning and the
    /// write order go with them, so an account without places never
    /// shows the previous one's warning (review nit).
    fn install_reading(&mut self, reading: Option<prmarmot_local::reading_state::ReadingState>) {
        if self.reading.as_ref().map(|r| r.namespace()) != reading.as_ref().map(|r| r.namespace()) {
            self.place_checks = PlaceChecks::default();
        }
        self.reading_session_only = session_only(reading.as_ref());
        self.reading = reading;
        self.reading_gate = Default::default();
    }

    /// The slow tick: places that expired while the app ran leave the
    /// board's marks, Continue and the file (P16). The generation moves so
    /// the rows, Details and the Continue entry are drawn again.
    pub fn expire_places(&mut self, cx: &mut Context<Self>) {
        let Some(reading) = self.reading.as_mut() else {
            return;
        };
        if reading.places.purge(chrono::Utc::now()) == 0 {
            return;
        }
        self.generation += 1;
        self.write_places(cx);
        cx.notify();
    }

    /// The place saved for a pull request, by its stable ID.
    /// The place to resume `pr_id` at: none once it is finished (Done
    /// reading), so its row reads Read changes, not Resume.
    pub fn place(&self, pr_id: &str) -> Option<&prmarmot_core::reader::place::Place> {
        self.kept_place(pr_id)
            .filter(|place| place.finished_at.is_none())
    }

    /// The place kept for `pr_id`, finished or not: what a reader opens
    /// with, so a finished read still brings its Viewed marks.
    pub fn kept_place(&self, pr_id: &str) -> Option<&prmarmot_core::reader::place::Place> {
        self.reading.as_ref()?.places.get(pr_id, chrono::Utc::now())
    }

    /// Recent reads, newest deliberate visit first.
    pub fn recent_places(&self) -> Vec<prmarmot_core::reader::place::Place> {
        let Some(reading) = self.reading.as_ref() else {
            return Vec::new();
        };
        reading
            .places
            .recent(chrono::Utc::now())
            .into_iter()
            .cloned()
            .collect()
    }

    fn write_places(&mut self, cx: &mut Context<Self>) {
        if self.reading_writing {
            self.reading_dirty = true;
            cx.notify();
            return;
        }
        let Some(reading) = self.reading.as_mut() else {
            return;
        };
        let (path, bytes) = match reading.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => {
                self.reading_session_only = true;
                cx.notify();
                return;
            }
        };
        let namespace = reading.namespace().clone();
        let gate = self.reading_gate.clone();
        let seq = gate.next();
        self.reading_writing = true;
        self.reading_dirty = false;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { gate.write(seq, &path, &bytes).map(|_| ()) })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.reading_writing = false;
                let ours = state
                    .reading
                    .as_ref()
                    .is_some_and(|reading| *reading.namespace() == namespace);
                if let (Err(error), true) = (result, ours) {
                    if let Some(reading) = state.reading.as_mut() {
                        reading.mark_session_only(error);
                    }
                    state.reading_session_only = true;
                    cx.notify();
                } else if state.reading_dirty {
                    state.write_places(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {

    /// GitLab's sign-in screen keeps the commands as typed, without literal
    /// backticks. A refused or missing token shows the CLI's own sentence;
    /// a missing glab, a signed-out one and `mode = "glab"` each name their
    /// own step. The CLI keeps its own text.
    #[test]
    fn gitlab_sign_in_names_the_missing_step() {
        use prmarmot_core::gitlab::http::GlabLogin::{self, *};
        use prmarmot_local::session::TokenOrigin::{self, Environment, Saved};
        let sign_in =
            |mode, check: Option<GlabLogin>, token: Option<TokenOrigin>| super::GitlabSignIn {
                host: "gitlab.example".into(),
                mode,
                check,
                token,
                refused: Default::default(),
            };
        // GitLab's last answer through glab was a 401.
        let refused_401 = |mode, check: Option<GlabLogin>| super::GitlabSignIn {
            refused: true.into(),
            ..sign_in(mode, check, None)
        };
        let refused = GhError::GitlabNotAuthenticated;
        let cli = GhError::GlabNotAuthenticated("gitlab.example".into());
        let general = "Not signed in to GitLab. Use a read_api token (set PRMARMOT_GITLAB_TOKEN \
                       or run prmarmot-cli auth login --with-token). In auto mode, you can also \
                       sign in to this host with glab auth login.";
        let required = "Sign-in required";
        let signed_out = "glab isn't signed in to gitlab.example. Run glab auth login --hostname \
                          gitlab.example in Terminal. Or pass a read_api token to prmarmot-cli \
                          auth login --with-token on standard input. Then choose Retry.";
        let auto = AuthMode::Auto;
        // Each case: what failed, what the attempt learnt, the title and
        // the sentence the screen shows. Every mismatch is listed at once.
        let cases: Vec<(&str, &GhError, super::GitlabSignIn, &str, &str)> = vec![
            (
                "nothing learnt",
                &refused,
                super::GitlabSignIn::default(),
                required,
                general,
            ),
            (
                "glab connected",
                &refused,
                sign_in(auto, Some(SignedIn), None),
                required,
                general,
            ),
            (
                "glab not found",
                &refused,
                sign_in(auto, Some(Missing), None),
                required,
                "PR Marmot couldn't find glab, the GitLab CLI. If you don't have it, install it, \
                 then run glab auth login --hostname gitlab.example in Terminal. Or pass a \
                 read_api token to prmarmot-cli auth login --with-token on standard input. Then \
                 choose Retry.",
            ),
            (
                "glab could not start",
                &refused,
                sign_in(auto, Some(CouldNotStart), None),
                required,
                "PR Marmot couldn't start glab, the GitLab CLI. Check that glab --version runs \
                 in Terminal, or pass a read_api token to prmarmot-cli auth login --with-token on \
                 standard input. Then choose Retry.",
            ),
            (
                "glab signed out",
                &refused,
                sign_in(auto, Some(SignedOut), None),
                required,
                signed_out,
            ),
            (
                "glab gave no answer",
                &refused,
                sign_in(auto, Some(NoAnswer), None),
                "Couldn't check sign-in",
                "glab didn't respond within 10 seconds while checking your sign-in to \
                 gitlab.example. Choose Retry.",
            ),
            (
                "saved token rejected",
                &refused,
                sign_in(auto, None, Some(Saved)),
                required,
                "gitlab.example rejected your saved token. Pass a new read_api token to \
                 prmarmot-cli auth login --with-token on standard input, then choose Retry.",
            ),
            (
                "saved token rejected, token mode",
                &refused,
                sign_in(AuthMode::Token, None, Some(Saved)),
                required,
                "gitlab.example rejected your saved token. Pass a new read_api token to \
                 prmarmot-cli auth login --with-token on standard input, then choose Retry.",
            ),
            (
                "environment token rejected",
                &refused,
                sign_in(auto, None, Some(Environment)),
                required,
                "gitlab.example rejected the token in PRMARMOT_GITLAB_TOKEN. Relaunch PR Marmot \
                 with that variable set to a new read_api token.",
            ),
            (
                "token mode, no token",
                &refused,
                sign_in(AuthMode::Token, None, None),
                required,
                "To sign in to gitlab.example, pass a read_api token to prmarmot-cli auth login \
                 --with-token on standard input, then choose Retry.",
            ),
            // GitLab answered a request through glab as nobody (no 401):
            // glab sent no sign-in. Automatic mode offers the token as well;
            // `mode = "glab"` never uses one.
            (
                "glab answered as nobody, auto",
                &cli,
                sign_in(auto, Some(SignedIn), None),
                required,
                signed_out,
            ),
            (
                "glab answered as nobody, nothing learnt",
                &cli,
                sign_in(auto, None, None),
                required,
                signed_out,
            ),
            (
                "glab answered as nobody, glab mode",
                &cli,
                sign_in(AuthMode::Glab, None, None),
                required,
                "glab isn't signed in to gitlab.example. Run glab auth login --hostname \
                 gitlab.example in Terminal. Then choose Retry.",
            ),
            // GitLab refused (401) the sign-in glab sent: the host didn't
            // accept it, with no claim why.
            (
                "glab 401, auto",
                &cli,
                refused_401(auto, Some(SignedIn)),
                required,
                "gitlab.example didn't accept glab's sign-in. Run glab auth login --hostname \
                 gitlab.example in Terminal. Or pass a read_api token to prmarmot-cli auth login \
                 --with-token --host gitlab.example on standard input. Then choose Retry.",
            ),
            (
                "glab 401, glab mode",
                &cli,
                refused_401(AuthMode::Glab, None),
                required,
                "gitlab.example didn't accept glab's sign-in. Run glab auth login --hostname \
                 gitlab.example in Terminal. Then choose Retry.",
            ),
            // The flag speaks only for glab's own refusal: GitLab refusing a
            // token keeps the token's sentence.
            (
                "glab 401 flag, token refused",
                &refused,
                super::GitlabSignIn {
                    refused: true.into(),
                    ..sign_in(auto, None, Some(Saved))
                },
                required,
                "gitlab.example rejected your saved token. Pass a new read_api token to \
                 prmarmot-cli auth login --with-token on standard input, then choose Retry.",
            ),
        ];
        let mut wrong = Vec::new();
        for (case, error, sign_in, title, sentence) in &cases {
            let shown = super::signed_out(error, sign_in).unwrap_or_default();
            let headed = super::sign_in_title(sign_in);
            if (headed, shown.as_str()) != (*title, *sentence) {
                wrong.push(format!("{case}: {headed:?} / {shown:?}"));
            }
            assert!(
                !shown.contains('`') && !shown.contains('"'),
                "{case}: {shown}"
            );
            assert!(shown.is_ascii(), "{case}: {shown}");
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // Retry is offered on every one of these screens but the one asking
        // for a relaunch with a new PRMARMOT_GITLAB_TOKEN.
        for (case, _, sign_in, _, sentence) in &cases {
            assert_eq!(
                super::sign_in_retries(sign_in),
                !sentence.contains("Relaunch"),
                "{case}"
            );
        }
        // "Rejected" only for a token that was sent; glab's login is never
        // offered for a rejected token.
        for (case, _, sign_in, _, sentence) in &cases {
            assert_eq!(
                sentence.contains("rejected"),
                sign_in.token.is_some(),
                "{case}"
            );
            if sign_in.token.is_some() {
                assert!(!sentence.contains("glab"), "{case}");
            }
        }
        // The number is the check's own wait, not a second copy of it.
        assert_eq!(
            prmarmot_core::gitlab::GLAB_CHECK_TIMEOUT,
            std::time::Duration::from_secs(10)
        );
        // The errors' own text (`Display`), unchanged. The CLI words these
        // refusals itself from the sign-in facts (`terminal_message`) and
        // falls back to this text only when it has no facts to word them by.
        assert_eq!(
            refused.to_string(),
            general
                .replace(
                    "prmarmot-cli auth login --with-token",
                    "`prmarmot-cli auth login --with-token`"
                )
                .replace("glab auth login.", "`glab auth login`.")
        );
        assert_eq!(
            cli.to_string(),
            "glab is not signed in to gitlab.example \u{2014} run `glab auth login --hostname gitlab.example`"
        );
    }

    /// A glab that gave no answer may well be signed in, so the screen
    /// must not tell the person they are signed out, in any words, nor head
    /// it "Sign-in required" (from the review of the glab lookup).
    #[test]
    fn a_glab_that_gave_no_answer_is_not_called_signed_out_in_any_words() {
        let sign_in = super::GitlabSignIn {
            host: "gitlab.example".into(),
            mode: AuthMode::Auto,
            check: Some(prmarmot_core::gitlab::http::GlabLogin::NoAnswer),
            token: None,
            refused: Default::default(),
        };
        let shown = super::signed_out(&GhError::GitlabNotAuthenticated, &sign_in).expect("worded");
        assert!(!shown.to_lowercase().contains("not signed in"), "{shown}");
        assert!(!shown.contains("isn't signed in"), "{shown}");
        assert_eq!(
            shown,
            "glab didn't respond within 10 seconds while checking your sign-in to \
             gitlab.example. Choose Retry."
        );
        assert_eq!(super::sign_in_title(&sign_in), "Couldn't check sign-in");
    }

    /// Pushin's missing token and refused token read as sign-in problems,
    /// each with its own step, every token-saving command with `--host` and
    /// the app's host (its port included). A refused token names where it
    /// came from when the sign-in noted it, and only a refused environment
    /// token drops Retry. Network failures, a 403 and rate limits are not
    /// sign-in problems, and GitHub's sentence is what it was.
    #[test]
    fn a_missing_or_refused_pushin_token_asks_for_a_sign_in() {
        use prmarmot_local::session::TokenOrigin;
        let sign_in = |token| super::GitlabSignIn {
            host: "pushin.example:8443".into(),
            mode: AuthMode::Auto,
            check: None,
            token,
            refused: Default::default(),
        };
        let missing = GhError::Network(prmarmot_local::session::PUSHIN_NEEDS_TOKEN.into());
        let cases = [
            (
                "no token",
                &missing,
                None,
                "Pass your Pushin token to prmarmot-cli auth login --with-token --host \
                 pushin.example:8443 on standard input, then choose Retry. Or launch PR Marmot \
                 with PRMARMOT_PUSHIN_TOKEN set.",
                true,
            ),
            (
                "rejected, origin unknown",
                &GhError::PushinTokenRejected,
                None,
                "Pushin rejected your token (HTTP 401). If PRMARMOT_PUSHIN_TOKEN is set, \
                 relaunch PR Marmot with the new value. Otherwise, pass a new token to \
                 prmarmot-cli auth login --with-token --host pushin.example:8443 on standard \
                 input, then choose Retry.",
                true,
            ),
            (
                "rejected, from the environment",
                &GhError::PushinTokenRejected,
                Some(TokenOrigin::Environment),
                "pushin.example:8443 rejected the token in PRMARMOT_PUSHIN_TOKEN. Relaunch PR \
                 Marmot with that variable set to a new Pushin token for pushin.example:8443.",
                false,
            ),
            (
                "rejected, saved",
                &GhError::PushinTokenRejected,
                Some(TokenOrigin::Saved),
                "pushin.example:8443 rejected your saved Pushin token. Pass a new token to \
                 prmarmot-cli auth login --with-token --host pushin.example:8443 on standard \
                 input, then choose Retry.",
                true,
            ),
        ];
        for (case, error, token, sentence, retry) in cases {
            let sign_in = sign_in(token);
            let shown = super::signed_out(error, &sign_in).expect(case);
            assert_eq!(shown, sentence, "{case}");
            assert!(
                !shown.contains('`'),
                "on-screen text without backticks: {case}"
            );
            assert_eq!(super::sign_in_retries(&sign_in), retry, "{case}");
        }
        assert_eq!(
            super::signed_out(&GhError::NotAuthenticated, &super::GitlabSignIn::default()),
            Some(GhError::NotAuthenticated.to_string())
        );
        for not_a_sign_in in [
            GhError::Network("connection refused".into()),
            GhError::Network("Pushin supports token authentication only".into()),
            GhError::Timeout("timed out".into()),
            GhError::Http {
                status: 403,
                message: "forbidden".into(),
            },
            GhError::RateLimited {
                reset_epoch: None,
                retry_after_secs: Some(60),
            },
            GhError::ProviderRateLimited {
                provider: "Pushin",
                reset_epoch: None,
                retry_after_secs: Some(60),
            },
        ] {
            assert_eq!(
                super::signed_out(&not_a_sign_in, &super::GitlabSignIn::default()),
                None,
                "{not_a_sign_in:?}"
            );
        }
    }
    use super::*;

    fn history(count: u64) -> prmarmot_local::reading_state::ReadingState {
        let mut reading = prmarmot_local::reading_state::ReadingState::empty(
            SnapshotNamespace::new("github.com", "ana"),
        );
        let now = Utc::now();
        for number in 1..=count {
            let place = Place {
                pr_id: format!("PR_{number}"),
                repo: "tools/demo".into(),
                number,
                inserted: 0,
                visited_at: now,
                base_ref: "main".into(),
                base_oid: None,
                head_oid: None,
                anchor: crate::reader::places::header_anchor("src/lib.rs"),
                threads_visit_cutoff: None,
                viewed: vec![prmarmot_core::reader::viewed::mark(
                    "src/lib.rs",
                    Some("0123456789abcdef"),
                )
                .unwrap()],
                unviewed: vec![],
                finished_at: None,
            };
            reading.places.save(place, now).unwrap();
        }
        reading
    }

    fn status(id: &str, status: TrackedPrStatus) -> TrackedPr {
        TrackedPr {
            pr_id: id.into(),
            status,
            row: None,
        }
    }

    #[test]
    fn place_checks_only_ask_for_uncovered_recent_reads_at_most_hourly() {
        let mut checks = PlaceChecks::default();
        let start = Instant::now();
        let shown = |id: &str| id == "PR_1";
        let tracked = [status("PR_2", TrackedPrStatus::Inaccessible)];
        let mut places = history(5).places;
        assert!(checks
            .candidates(&Places::default(), shown, &tracked, start)
            .is_empty());
        assert_eq!(
            checks
                .candidates(&history(32).places, |_| false, &[], start)
                .len(),
            32
        );
        places.finish("PR_3", Utc::now());
        checks.active = Some("PR_4".into());
        let ask = |checks: &PlaceChecks, secs| {
            checks.candidates(&places, shown, &tracked, start + Duration::from_secs(secs))
        };
        assert_eq!(ask(&checks, 0), ["PR_5"]);
        checks.suspended = Some("PR_5".into());
        assert!(ask(&checks, 0).is_empty());
        checks.suspended = None;
        checks.last_attempt = Some(start);
        assert!(ask(&checks, 3599).is_empty());
        assert_eq!(ask(&checks, 3600), ["PR_5"]);
        checks.verifying_login = true;
        assert!(ask(&checks, 3600).is_empty());
    }

    #[test]
    fn place_checks_only_hide_confirmed_closures_and_keep_marks_and_expiry() {
        use TrackedPrStatus::*;
        let mut places = history(5).places;
        let mut checks = PlaceChecks::default();
        let now = Utc::now();
        let before = places.get("PR_5", now).unwrap().clone();
        let answer = [
            status("PR_1", Open),
            status("PR_2", Inaccessible),
            status("PR_4", Closed),
            status("PR_5", Merged),
        ];
        assert!(checks.apply(&mut places, &answer));
        assert!(!checks.apply(&mut places, &answer));
        assert_eq!(places.marked(now), ["PR_1", "PR_2", "PR_3"]);
        assert_eq!(places.last(now).unwrap().pr_id, "PR_3");
        let kept = places.get("PR_5", now).unwrap();
        assert_eq!(kept.viewed, before.viewed);
        assert_eq!(kept.visited_at, before.visited_at);
        assert!(places
            .get(
                "PR_5",
                before.visited_at + prmarmot_core::reader::place::ttl()
            )
            .is_none());
    }

    #[test]
    fn place_checks_defer_an_in_flight_close_until_after_the_final_save() {
        let mut reading = history(1);
        let account = reading.namespace().clone();
        let mut checks = PlaceChecks {
            active: Some("PR_1".into()),
            ..Default::default()
        };
        let now = Utc::now();
        assert!(!checks.apply(
            &mut reading.places,
            &[status("PR_1", TrackedPrStatus::Closed)]
        ));
        let mut last = reading.places.last(now).unwrap().clone();
        last.viewed.push(
            prmarmot_core::reader::viewed::mark("src/a.rs", Some("0123456789abcdef")).unwrap(),
        );
        assert!(checks.leave(&mut reading, &account, Some(last), None));
        assert!(reading.places.recent(now).is_empty());
        assert_eq!(reading.places.get("PR_1", now).unwrap().viewed.len(), 2);
        assert!(checks.active.is_none());
    }

    #[test]
    fn place_checks_accept_freshness_on_exit_without_a_move_only_in_the_same_account() {
        let mut reading = history(1);
        let mut checks = PlaceChecks::default();
        let other = SnapshotNamespace::new("github.com", "bo");
        let account = reading.namespace().clone();
        assert!(!checks.leave(&mut reading, &other, None, Some("PR_1".into())));
        assert!(reading.places.last(Utc::now()).is_some());
        assert!(checks.leave(&mut reading, &account, None, Some("PR_1".into())));
        assert!(reading.places.last(Utc::now()).is_none());
    }

    #[test]
    fn a_notification_for_a_pr_off_the_board_still_opens_it() {
        let url = "https://github.com/acme/widgets/pull/7".to_owned();
        assert_eq!(
            off_board_click(url.clone(), None, RequestNoun::Pull),
            (
                url.clone(),
                "Opened in the browser: it isn't shown here".into()
            ),
            "neither loaded nor watched: this used to do nothing"
        );
        assert_eq!(
            off_board_click(
                url.clone(),
                Some((url.clone(), "acme/widgets#7 · Merged".into())),
                RequestNoun::Pull,
            ),
            (url, "Watched PR opened · acme/widgets#7 · Merged".into())
        );
    }

    #[test]
    fn a_host_from_the_sign_in_screen_is_where_the_app_connects() {
        let mut warnings = Vec::new();
        let file = prmarmot_local::config::FileConfig::default();
        let settings =
            prmarmot_local::config::auth_settings(&file, Some("github.com"), None, &mut warnings);
        let connector = ConfiguredConnector::new(settings);
        assert!(
            !connector.use_host("github.com"),
            "same host, nothing changes"
        );
        assert!(connector.use_host("https://ghe.acme.test/"));
        let now = connector.settings();
        assert_eq!(now.host, "ghe.acme.test");
        assert!(
            now.client_id_is_placeholder(),
            "github.com's app ID stays behind"
        );
        assert!(connector.use_host("github.com"));
        assert!(!connector.settings().client_id_is_placeholder());
    }

    /// Review nit: an account switch that leaves no places clears the
    /// previous account's session-only warning.
    #[test]
    fn no_places_are_never_session_only() {
        assert!(!session_only(None));
    }

    #[test]
    fn bounded_ids_evict_in_fifo_order() {
        let mut ids = BoundedIds::<2>::new();
        assert!(ids.insert("a".into()));
        assert!(ids.insert("b".into()));
        assert!(!ids.insert("a".into()));
        assert!(ids.insert("c".into()));
        assert!(!ids.ids.contains("a"));
        assert!(ids.ids.contains("b"));
        assert!(ids.ids.contains("c"));
        assert_eq!(ids.order.len(), 2);
    }

    fn synced_queue() -> CachedQueue {
        CachedQueue {
            last_synced: Some(Local::now()),
            ..CachedQueue::default()
        }
    }

    fn switching_board() -> AppState {
        let file = crate::config::FileConfig::default();
        let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
        AppState::new(
            BoardScope::Repository("acme/widgets".into()),
            Mode::Authored,
            BoardConfig::default(),
            Arc::new(prmarmot_core::github::provider::GithubProvider::for_cli(
                "github.com",
            )),
            Arc::new(ConfiguredConnector::new(auth)),
            AttentionPreferences::from_file(&file),
        )
    }

    fn switch(state: &mut AppState, mode: Mode) {
        state.stash_current();
        state.mode = mode;
        state.restore_rows();
    }

    fn partial(numbers: &[u64]) -> FetchProgress {
        FetchProgress::Rows(Box::new(BoardFetch {
            rows: numbers
                .iter()
                .map(|&number| BoardRow {
                    id: format!("PR_{number}"),
                    number,
                    ..BoardRow::default()
                })
                .collect(),
            rate: None,
            truncated: true,
            pagination: BoardPagination::default(),
            tracked: Vec::new(),
            access: AccessGaps {
                ci: 1,
                ..AccessGaps::default()
            },
            total: Some(45),
        }))
    }

    #[test]
    fn a_first_page_survives_a_round_trip_only_while_its_request_runs() {
        let mut state = switching_board();
        let key = state.current_key();
        let epoch = state.start_fetch(&key, RemoteFilter::default(), false);
        assert!(state.fetch_progress(&key, epoch, partial(&[7])));
        switch(&mut state, Mode::Review);
        assert!(state.rows.is_empty());
        assert!(state.boards_to_save().is_empty());
        switch(&mut state, Mode::Authored);
        assert!(state.showing_preview() && state.syncing());
        assert_eq!(state.rows[0].number, 7);
        assert_eq!(state.total, Some(45));
        assert_eq!(state.access.ci, 1);
        assert!(state.truncated);
        assert!(state.boards_to_save().is_empty());
        assert!(loaded_badge_sources(
            &state.scope,
            state.mode,
            &state.rows,
            state.last_synced.is_some(),
            &state.cache
        )
        .is_empty());
        switch(&mut state, Mode::Review);
        assert!(state.finish_fetch(&key, epoch));
        switch(&mut state, Mode::Authored);
        assert!(state.rows.is_empty() && !state.syncing());
        assert_eq!(state.total, None);
    }

    #[test]
    fn entering_a_prefetch_shows_the_latest_cumulative_page_without_waiting() {
        let mut state = switching_board();
        state.last_synced = Some(Local::now());
        let key = (state.scope.clone(), Mode::Review);
        let epoch = state.start_fetch(&key, RemoteFilter::default(), false);
        assert!(!state.fetch_progress(&key, epoch, partial(&[1])));
        assert!(!state.fetch_progress(&key, epoch, partial(&[1, 3])));
        switch(&mut state, Mode::Review);
        assert_eq!(
            state.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
            [1, 3]
        );
        assert!(state.showing_preview());
        let saved = (state.scope.clone(), Mode::Authored);
        let refresh = state.start_fetch(&saved, RemoteFilter::default(), false);
        state.fetch_progress(&saved, refresh, partial(&[4]));
        switch(&mut state, Mode::Authored);
        assert!(state.last_synced.is_some() && state.rows.is_empty());
    }

    #[test]
    fn account_change_drops_visible_and_hidden_previews_and_rejects_late_replies() {
        let mut state = switching_board();
        let key = state.current_key();
        let old = state.start_fetch(&key, RemoteFilter::default(), false);
        state.fetch_progress(&key, old, partial(&[7]));
        let other = (state.scope.clone(), Mode::Review);
        let hidden = state.start_fetch(&other, RemoteFilter::default(), false);
        state.fetch_progress(&other, hidden, partial(&[9]));
        state.invalidate_all();
        state.start_fetch(&key, RemoteFilter::default(), false);
        assert!(!state.fetch_progress(&key, old, partial(&[8])));
        assert!(!state.finish_fetch(&key, old));
        assert!(state.rows.is_empty() && state.syncing());
        switch(&mut state, Mode::Review);
        assert!(state.rows.is_empty() && !state.syncing());
    }

    #[test]
    fn changing_chips_elsewhere_discards_the_old_all_open_preview_on_return() {
        use prmarmot_core::search::{FilterChip, Qualifier};
        let mut state = switching_board();
        state.remote_filter = RemoteFilter::from_chips(&[FilterChip::new(Qualifier::Label, "bug")]);
        switch(&mut state, Mode::AllOpen);
        let key = state.current_key();
        let old = state.start_fetch(&key, state.remote_filter.clone(), false);
        state.fetch_progress(&key, old, partial(&[7]));
        switch(&mut state, Mode::Review);
        state.remote_filter = RemoteFilter::default();
        switch(&mut state, Mode::AllOpen);
        assert!(state.rows.is_empty() && !state.syncing());
        assert!(!state.finish_fetch(&key, old));
    }

    #[test]
    fn upgrading_restores_both_personal_queues_but_waits_for_all_open() {
        use prmarmot_core::attention::SnapshotNamespace;
        let namespace = SnapshotNamespace::new("github.com", "octocat");
        for version in ["0.27.1", "0.28.0"] {
            let mut state = switching_board();
            let queue = |mode, number| CachedBoard {
                scope: state.scope.clone(),
                mode,
                rows: vec![BoardRow {
                    number,
                    ..Default::default()
                }],
                synced_at: 1_760_000_000,
                truncated: false,
                total: Some(1),
            };
            // The previous writer's complete envelope, without a filter marker.
            let old = serde_json::json!({
                "schema_version": 1, "app_version": version, "namespace": namespace,
                "boards": [queue(Mode::Authored, 1), queue(Mode::Review, 2), queue(Mode::AllOpen, 3)]
            });
            let boards =
                board_cache::from_bytes(&serde_json::to_vec(&old).unwrap(), &namespace).unwrap();
            state.restore_board(boards);
            assert_eq!(state.rows[0].number, 1);
            assert!(state.last_synced.is_some());
            switch(&mut state, Mode::Review);
            assert_eq!(state.rows[0].number, 2);
            assert!(state.last_synced.is_some());
            switch(&mut state, Mode::AllOpen);
            assert!(state.rows.is_empty() && !state.showing_preview());
            assert!(state.last_synced.is_none());
        }
    }

    #[test]
    fn all_open_subsets_return_only_for_the_same_chips_and_never_go_to_disk() {
        use prmarmot_core::search::{FilterChip, Qualifier};
        let mut state = switching_board();
        state.last_synced = Some(Local::now());
        switch(&mut state, Mode::AllOpen);
        state.remote_filter =
            RemoteFilter::from_chips(&[FilterChip::new(Qualifier::Author, "ana")]);
        state.rows_filter = state.remote_filter.clone();
        state.rows.push(BoardRow::default());
        state.total = Some(1);
        state.last_synced = Some(Local::now());
        state.pagination.mark_small_pages();
        assert_eq!(state.boards_to_save().len(), 1);
        switch(&mut state, Mode::Authored);
        let boards = state.boards_to_save();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].mode, Mode::Authored);
        switch(&mut state, Mode::AllOpen);
        assert_eq!(state.rows.len(), 1);
        assert!(state.last_synced.is_some());
        switch(&mut state, Mode::Review);
        state.remote_filter = RemoteFilter::default();
        switch(&mut state, Mode::AllOpen);
        assert!(state.rows.is_empty() && state.last_synced.is_none());
        assert_eq!(state.total, None);
        assert!(state.pagination.small_pages());
    }

    #[test]
    fn automatic_retries_wait_longer_each_time_and_then_stop() {
        assert_eq!(retry_wait(0), Some(Duration::from_secs(15)));
        assert_eq!(retry_wait(1), Some(Duration::from_secs(30)));
        assert_eq!(retry_wait(2), Some(Duration::from_secs(60)));
        assert_eq!(retry_wait(3), None, "then the timer or the person");
    }

    #[test]
    fn badge_sources_skip_stale_cache_for_active_mode_and_other_scopes() {
        let mut cache = QueueCache::default();
        let here = BoardScope::Repository("acme/widgets".into());
        for mode in [Mode::Authored, Mode::Review, Mode::AllOpen] {
            cache.insert((here.clone(), mode), synced_queue());
            cache.insert((BoardScope::AllRepositories, mode), synced_queue());
        }
        assert_eq!(cache.len(), 2 * VIEWS);

        let active_rows = Vec::new();
        let sources = loaded_badge_sources(&here, Mode::Authored, &active_rows, true, &cache);
        assert_eq!(
            sources.iter().map(|(mode, _)| *mode).collect::<Vec<_>>(),
            vec![Mode::Authored, Mode::Review],
            "All open adds nothing to the badge, and All repositories' queues are another scope's"
        );
        let sources = loaded_badge_sources(&here, Mode::AllOpen, &active_rows, true, &cache);
        let mut modes = sources.iter().map(|(mode, _)| *mode).collect::<Vec<_>>();
        modes.sort_by_key(|mode| *mode as u8);
        assert_eq!(modes, vec![Mode::Authored, Mode::Review]);
    }

    #[test]
    fn the_queue_cache_holds_every_pin_and_drops_the_least_recently_shown() {
        let mut cache = QueueCache::default();
        let scopes: Vec<BoardScope> = std::iter::once(BoardScope::AllRepositories)
            .chain((0..MAX_PINNED_REPOS).map(|n| BoardScope::Repository(format!("acme/pin{n}"))))
            .collect();
        for scope in &scopes {
            for mode in [Mode::Authored, Mode::Review, Mode::AllOpen] {
                cache.insert((scope.clone(), mode), synced_queue());
            }
        }
        assert_eq!(
            cache.len(),
            MAX_CACHED_QUEUES,
            "all twelve pins and All repositories fit"
        );

        // Showing a queue takes it out and puts it back, so it is the newest.
        let oldest = (BoardScope::AllRepositories, Mode::Authored);
        let shown = cache.remove(&oldest).expect("cached");
        cache.insert(oldest.clone(), shown);
        // A fourteenth scope evicts the least recently shown queue, which is
        // now All repositories' review queue, not the one just shown.
        let newcomer = (
            BoardScope::Repository("acme/unpinned".into()),
            Mode::Authored,
        );
        cache.insert(newcomer.clone(), synced_queue());
        assert_eq!(cache.len(), MAX_CACHED_QUEUES);
        assert!(cache.get_mut(&newcomer).is_some());
        assert!(cache.get_mut(&oldest).is_some());
        assert!(
            cache
                .get_mut(&(BoardScope::AllRepositories, Mode::Review))
                .is_none(),
            "the least recently shown queue went"
        );
        // Replacing an entry never evicts another.
        cache.insert(newcomer.clone(), synced_queue());
        assert_eq!(cache.len(), MAX_CACHED_QUEUES);
    }
}
