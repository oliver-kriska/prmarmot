//! Read-only GitLab boards for one host. Keep the multi-project searches
//! personal: "available" has meaning inside a project or group, not across
//! every public project a GitLab user can see.

pub mod conversation;
mod discover;
#[cfg(feature = "http")]
mod guard;
#[cfg(feature = "http")]
pub mod http;
mod model;
pub mod open;
pub mod place;
mod query;
pub mod reader;
mod report;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::board::{
    self, BoardConfig, BoardFetch, BoardPagination, BoardRow, BoardScope, FetchProgress, Mode,
    PageSize, Tracked, TrackedFetch, TrackedPr, TrackedPrStatus,
};
use crate::github::{gh_cli::RepoDiscovery, GhError, GithubTransport};
use crate::provider::{Capabilities, Provider};
use crate::report::ReportFetch;
use crate::search::RemoteFilter;
use crate::size::ChangeSize;
use query::{Fields, Search};

const PAGE: usize = 60;
const SMALL: usize = 30;
const MAX_PER_SEARCH: usize = 300;
const MAX_SIZE_PROJECTS: usize = 4;
const MAX_TURNS: usize = 8;
const MAX_TRACKED_ROWS: usize = 20;
const MAX_TRACKED: usize = 100;

// These fixed diagnostics predate MR wording and can appear in event@1 JSON.
// Keep the original error for the stream; localize only these complete messages
// for people, never search-and-replace in arbitrary server errors or user data.
const CONNECTION_NODES: &str = "missing PR connection nodes";
const TRACKED_IDS: &str = "invalid or excessive tracked PR identities";
const TRACKED_ALIAS: &str = "missing tracked PR alias";
const TRACKED_ID: &str = "tracked PR returned a different identity";
const TRACKED_STATE: &str = "unrecognized tracked PR state";
const ROW_NUMBER: &str = "invalid PR number";
const ROW_ID: &str = "invalid PR identity or webUrl";

// Only `GhError::message_for` reads this, and only with the `providers` feature.
#[cfg(feature = "providers")]
pub(crate) fn human_diagnostic(messages: &[String]) -> Option<String> {
    let [message] = messages else { return None };
    let reason = message.strip_prefix("GitLab: ")?;
    matches!(
        reason,
        CONNECTION_NODES
            | TRACKED_IDS
            | TRACKED_ALIAS
            | TRACKED_ID
            | TRACKED_STATE
            | ROW_NUMBER
            | ROW_ID
    )
    .then(|| format!("GraphQL errors: GitLab: {}", reason.replace("PR", "MR")))
}

/// The name in a GitLab host, without its port: what glab files a login
/// under and the only form its `--hostname` takes outside `auth login`.
#[cfg(any(feature = "providers", feature = "http"))]
pub(crate) fn host_name(host: &str) -> &str {
    host.split_once(':').map_or(host, |(name, _)| name)
}

/// glab's login command for `host`, without quotes or backticks. For a host
/// on a port it signs in under the host's name, and `--api-host` carries
/// the port: glab's other commands refuse a name with a port, and send to
/// the login's API host.
#[cfg(feature = "providers")]
pub fn glab_login(host: &str) -> String {
    let name = host_name(host);
    if name == host {
        format!("glab auth login --hostname {host}")
    } else {
        format!("glab auth login --hostname {name} --api-host {host}")
    }
}

/// GitLab gave up on the request rather than refused it: the cut-off words
/// and statuses GitHub's [`GhError::is_query_timeout`] knows, and the 503
/// gitlab.com answers with "Request timed out" when a GraphQL query runs
/// past its limit (about 17 s on 2026-12-10).
fn refused(e: &GhError) -> bool {
    e.is_query_timeout() || matches!(e, GhError::Http { status: 503, .. })
}

/// Whether every error of a GraphQL answer is GitLab's schema refusing
/// the query: a field, argument, argument value or variable type it does
/// not know. GitLab checks a query before running it and answers HTTP 200
/// with no data and these messages (FACT, gitlab.com 2026-12-23; the
/// conversation's `notes(filter:)` is in GitLab 17.0 and not in 16.0, so
/// an older server answers "Field 'comments' doesn't accept argument
/// 'filter'"). Any other error mixed in is not this.
fn too_old(e: &GhError) -> bool {
    let GhError::GraphqlErrors(messages) = e else {
        return false;
    };
    let unknown = |m: &str| {
        m.contains(" doesn't exist on type ")
            || m.contains(" doesn't accept argument ")
            || m.contains(" isn't a defined input type")
            || (m.contains(" has an invalid value (") && m.contains(". Expected type '"))
    };
    !messages.is_empty() && messages.iter().all(|m| unknown(m))
}

/// The sign-in screen's sentence when no GitLab sign-in is usable: the CLI's
/// text ([`GhError::GitlabNotAuthenticated`]) without literal backticks, the
/// commands themselves unchanged so they can be copied as shown.
#[cfg(feature = "providers")]
pub const SIGN_IN_NOT_AUTHENTICATED: &str = "Not signed in to GitLab. Use a read_api token (set \
     PRMARMOT_GITLAB_TOKEN or run prmarmot-cli auth login --with-token). In auto mode, you can \
     also sign in to this host with glab auth login.";

/// The sign-in screen's sentence when `glab` is not signed in to `host` and
/// `[auth] mode = "glab"` is set. That mode never uses a saved token, so it
/// names none.
#[cfg(feature = "providers")]
pub fn sign_in_glab(host: &str) -> String {
    format!(
        "glab isn't signed in to {host}. Run {} in Terminal. Then choose Retry.",
        glab_login(host)
    )
}

/// The sign-in screen's sentence when GitLab refused (HTTP 401) the
/// sign-in glab sent for `host` and `[auth] mode = "glab"` is set. It says
/// only that the host did not accept it, not why.
#[cfg(feature = "providers")]
pub fn sign_in_glab_refused(host: &str) -> String {
    format!(
        "{host} didn't accept glab's sign-in. Run {} in Terminal. Then choose Retry.",
        glab_login(host)
    )
}

/// The sign-in screen's sentence when, in automatic mode, GitLab refused
/// (HTTP 401) the sign-in glab sent for `host`: glab's login again, or a
/// token saved for the host.
#[cfg(feature = "providers")]
pub fn sign_in_glab_refused_or_token(host: &str) -> String {
    format!(
        "{host} didn't accept glab's sign-in. Run {} in Terminal. Or pass a read_api token to \
         prmarmot-cli auth login --with-token --host {host} on standard input. Then choose \
         Retry.",
        glab_login(host)
    )
}

/// How long the sign-in check waits for `glab auth status` before it gives
/// up and says glab did not answer.
pub const GLAB_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The sign-in screen's sentence when automatic mode found no token and no
/// `glab` to run: not on PATH, not at a standard install location. It names
/// no package manager and no PATH step.
#[cfg(feature = "providers")]
pub fn sign_in_glab_missing(host: &str) -> String {
    format!(
        "PR Marmot couldn't find glab, the GitLab CLI. If you don't have it, install it, then \
         run {} in Terminal. Or pass a read_api token to prmarmot-cli auth login --with-token \
         on standard input. Then choose Retry.",
        glab_login(host)
    )
}

/// The sign-in screen's sentence when automatic mode found no token and
/// found `glab`, but it could not be started (not runnable here: a broken
/// install, an interpreter it names that is missing).
#[cfg(feature = "providers")]
pub fn sign_in_glab_could_not_start() -> String {
    "PR Marmot couldn't start glab, the GitLab CLI. Check that glab --version runs in \
     Terminal, or pass a read_api token to prmarmot-cli auth login --with-token on standard \
     input. Then choose Retry."
        .to_owned()
}

/// The sign-in screen's sentence when automatic mode found no token and
/// `glab auth status` gave no answer within [`GLAB_CHECK_TIMEOUT`]: whether
/// glab is signed in is not known, so it names no login and no token.
#[cfg(feature = "providers")]
pub fn sign_in_glab_no_answer(host: &str) -> String {
    format!(
        "glab didn't respond within {} seconds while checking your sign-in to {host}. Choose \
         Retry.",
        GLAB_CHECK_TIMEOUT.as_secs()
    )
}

/// The sign-in screen's sentence when `host` refused (401) the token PR
/// Marmot saved, the one `prmarmot-cli auth login --with-token` or the sign-in
/// field stores. Retry reads the saved token again.
#[cfg(feature = "providers")]
pub fn sign_in_saved_token_rejected(host: &str) -> String {
    format!(
        "{host} rejected your saved token. Pass a new read_api token to prmarmot-cli auth \
         login --with-token on standard input, then choose Retry."
    )
}

/// The sign-in screen's sentence when `host` refused (401) the token from
/// `PRMARMOT_GITLAB_TOKEN`. The app reads that variable once, at launch, so
/// Retry cannot pick up a new one: no Retry step.
#[cfg(feature = "providers")]
pub fn sign_in_environment_token_rejected(host: &str) -> String {
    format!(
        "{host} rejected the token in PRMARMOT_GITLAB_TOKEN. Relaunch PR Marmot with that \
         variable set to a new read_api token."
    )
}

/// The sign-in screen's sentence when `[auth] mode = "token"` is set and
/// no token was found for `host`. That mode never uses glab.
#[cfg(feature = "providers")]
pub fn sign_in_no_token(host: &str) -> String {
    format!(
        "To sign in to {host}, pass a read_api token to prmarmot-cli auth login --with-token \
         on standard input, then choose Retry."
    )
}

/// Which way a GitLab configuration signs in, as far as wording a refusal
/// needs it: `[auth] mode` (or `PRMARMOT_AUTH`) for this provider.
#[cfg(all(feature = "providers", feature = "http"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInMode {
    /// A token if one is set or saved, else glab's login.
    Automatic,
    /// A token only; glab is never asked.
    Token,
    /// glab's login only; no token is read.
    Glab,
    /// A mode this provider does not offer (`gh`, `device`).
    Other,
}

/// What a GitLab sign-in attempt on `host` was and learnt, for wording the
/// refusal it ended in.
#[cfg(all(feature = "providers", feature = "http"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInFacts {
    pub host: String,
    pub mode: SignInMode,
    pub notes: http::SignInNotes,
}

/// The text the command-line tool prints for `error` from `provider` (and
/// the message a watch would carry for it). A GitLab sign-in refusal is
/// worded by what the run's sign-in learnt, `sign_in`: which step is
/// missing, or which token was rejected, on the host the run used. Commands
/// keep their backticks, as in the rest of the terminal text. Every other
/// error, every other provider, and a refusal the facts cannot place (`None`
/// where nothing connected) print the error's own text, as before.
#[cfg(all(feature = "providers", feature = "http"))]
pub fn terminal_message(error: &GhError, provider: &str, sign_in: Option<&SignInFacts>) -> String {
    use http::{GlabLogin, TokenOrigin};
    let own = || error.message_for(provider);
    let Some(facts) = sign_in.filter(|_| provider == crate::provider::GITLAB_NAME) else {
        return own();
    };
    // The host the run used, flag or config, so a token saved with this
    // command lands under the key the run looked up.
    let save = |host: &str| format!("`prmarmot-cli auth login --with-token --host {host}`");
    let glab_login = |host: &str| format!("`{}`", glab_login(host));
    match error {
        GhError::GitlabNotAuthenticated => {
            let host = facts.host.as_str();
            match (facts.notes.token, facts.mode, facts.notes.glab) {
                (Some(TokenOrigin::Saved), _, _) => format!(
                    "{host} rejected your saved token. Pass a new read_api token to {} on \
                     standard input.",
                    save(host)
                ),
                // Refused before anything was saved: a token saved earlier
                // for the host is still there.
                (Some(TokenOrigin::Supplied), _, _) => format!(
                    "{host} rejected the token you supplied. Nothing was saved. Pass a \
                     different read_api token for {host} to {} on standard input.",
                    save(host)
                ),
                (Some(TokenOrigin::Environment), _, _) => format!(
                    "{host} rejected the token in PRMARMOT_GITLAB_TOKEN. Set \
                     PRMARMOT_GITLAB_TOKEN to a new read_api token for {host} and run the \
                     original command again."
                ),
                (None, SignInMode::Token, _) => format!(
                    "No token found for {host}. Pass a read_api token to {} on standard input.",
                    save(host)
                ),
                (None, SignInMode::Automatic, Some(GlabLogin::Missing)) => format!(
                    "Couldn't find glab, the GitLab CLI. If you don't have it, install it, then \
                     run {}. Or pass a read_api token to {} on standard input.",
                    glab_login(host),
                    save(host)
                ),
                (None, SignInMode::Automatic, Some(GlabLogin::CouldNotStart)) => format!(
                    "Couldn't start glab, the GitLab CLI. Check that `glab --version` runs, or \
                     pass a read_api token to {} on standard input.",
                    save(host)
                ),
                (None, SignInMode::Automatic, Some(GlabLogin::SignedOut)) => {
                    glab_signed_out_terminal(host, &save(host))
                }
                (None, SignInMode::Automatic, Some(GlabLogin::NoAnswer)) => format!(
                    "glab didn't respond within {} seconds while checking your sign-in to \
                     {host}. Try again in a moment.",
                    GLAB_CHECK_TIMEOUT.as_secs()
                ),
                _ => own(),
            }
        }
        // GitLab refused (401) the sign-in glab sent: `mode = "glab"` never
        // uses a token; automatic mode can take one instead.
        GhError::GlabNotAuthenticated(host) if facts.notes.glab_refused.seen() => {
            match facts.mode {
                SignInMode::Glab => format!(
                    "{host} didn't accept glab's sign-in. Run {}.",
                    glab_login(host)
                ),
                SignInMode::Automatic => format!(
                    "{host} didn't accept glab's sign-in. Run {}, or pass a read_api token to {} \
                     on standard input.",
                    glab_login(host),
                    save(host)
                ),
                SignInMode::Token | SignInMode::Other => own(),
            }
        }
        // GitLab answered a request through glab as nobody: glab has no
        // login for the host, so it sent none.
        GhError::GlabNotAuthenticated(host) => match facts.mode {
            SignInMode::Glab => {
                format!("glab isn't signed in to {host}. Run {}.", glab_login(host))
            }
            SignInMode::Automatic => glab_signed_out_terminal(host, &save(host)),
            SignInMode::Token | SignInMode::Other => own(),
        },
        _ => own(),
    }
}

/// glab not signed in to `host` in automatic mode: its login, or a token.
#[cfg(all(feature = "providers", feature = "http"))]
fn glab_signed_out_terminal(host: &str, save: &str) -> String {
    format!(
        "glab isn't signed in to {host}. Run `{}`, or pass a read_api token to {save} on \
         standard input.",
        glab_login(host)
    )
}

/// The sign-in screen's sentence when, in automatic mode, glab runs but is
/// not signed in to `host` (at sign-in, or GitLab answering a request
/// through glab as nobody while the board is up) and no token was found.
#[cfg(feature = "providers")]
pub fn sign_in_glab_signed_out(host: &str) -> String {
    format!(
        "glab isn't signed in to {host}. Run {} in Terminal. Or pass a read_api token to \
         prmarmot-cli auth login --with-token on standard input. Then choose Retry.",
        glab_login(host)
    )
}

fn invalid(message: &str) -> GhError {
    GhError::GraphqlErrors(vec![format!("GitLab: {message}")])
}

/// A GitLab group or subgroup full path, without the `group:` scope prefix.
pub fn valid_group_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s != "-"
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

/// A project path has at least one namespace and may include subgroups.
pub fn valid_project_path(path: &str) -> bool {
    path.contains('/') && valid_group_path(path)
}

/// A GitLab board row's id: `gid://gitlab/MergeRequest/N`.
pub fn is_merge_request_id(id: &str) -> bool {
    valid_gid(id)
}

fn valid_gid(id: &str) -> bool {
    id.strip_prefix("gid://gitlab/MergeRequest/")
        .is_some_and(|s| {
            s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u64>().is_ok_and(|n| n > 0)
        })
}

/// GitLab's last response, distinct from a conflict carried forward from a snapshot.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStatus {
    Conflict,
    Clear,
    Unknown,
}

impl ConflictStatus {
    /// Use the canonical identity, including on cached rows from earlier versions.
    pub fn for_row(row: &BoardRow) -> Option<Self> {
        if !valid_gid(&row.id) {
            return None;
        }
        Some(if row.mergeable_unknown {
            Self::Unknown
        } else if row.conflict {
            Self::Conflict
        } else if row.merge_state == Some(crate::board::MergeState::Clean) {
            Self::Clear
        } else {
            // GitLab names one blocking reason. Even on a CONFLICT row it
            // can return conflicts:false, so another blocker isn't an all-clear.
            Self::Unknown
        })
    }
}

/// A watched merge request's state, or why its answer is rejected.
fn tracked_status(mr: &Value, id: &str) -> Result<TrackedPrStatus, GhError> {
    match mr["state"].as_str() {
        _ if mr.is_null() => Ok(TrackedPrStatus::Inaccessible),
        _ if mr["id"].as_str() != Some(id) => Err(invalid(TRACKED_ID)),
        // `locked` is a merge in progress: still open until GitLab says
        // merged (it never means closed or merged).
        Some("opened" | "locked") => Ok(TrackedPrStatus::Open),
        Some("closed") => Ok(TrackedPrStatus::Closed),
        Some("merged") => Ok(TrackedPrStatus::Merged),
        // `all` (a filter, not a state) or one GitLab adds later.
        _ => Err(invalid(TRACKED_STATE)),
    }
}

/// The first client deadline applies across watched rows, their follow-ups
/// and states, even though a board page is read between them.
#[derive(PartialEq)]
enum WatchReads {
    PageOnly,
    Standalone,
    Refresh,
    TimedOut,
}

impl WatchReads {
    /// Page details are optional. For watched details a server refusal
    /// (including a completed 503) is still local to that request.
    fn detail_failed(&mut self, error: GhError) -> Result<(), GhError> {
        match self {
            Self::PageOnly => Ok(()),
            Self::Refresh if matches!(error, GhError::Timeout(_)) => {
                *self = Self::TimedOut;
                Ok(())
            }
            _ if matches!(error, GhError::Timeout(_)) || ends_refresh(&error) => Err(error),
            _ => Ok(()),
        }
    }
}

fn ends_refresh(error: &GhError) -> bool {
    matches!(
        error,
        GhError::NotInstalled
            | GhError::NotAuthenticated
            | GhError::GitlabNotAuthenticated
            | GhError::GlabNotAuthenticated(_)
            | GhError::PushinTokenRejected
            | GhError::RateLimited { .. }
            | GhError::ProviderRateLimited { .. }
            | GhError::Storage(_)
    )
}

fn checked(body: Value) -> Result<Value, GhError> {
    if let Some(errors) = body["errors"].as_array().filter(|e| !e.is_empty()) {
        // A 200 with partial data and even one Timeout error is a failed
        // page. Never advance the cursor or derive negative facts from it.
        let mut messages = Vec::new();
        for e in errors {
            let message = e["message"].as_str().unwrap_or("GitLab GraphQL error");
            if !messages.iter().any(|m| m == message) {
                messages.push(message.to_owned());
            }
        }
        return Err(GhError::GraphqlErrors(messages));
    }
    body.get("data")
        .filter(|d| d.is_object())
        .ok_or_else(|| invalid("missing data"))?;
    Ok(body)
}

/// Unlike a page, watched MRs are independent top-level selections. Only
/// isolate errors if every path names an alias we asked for. Remove the
/// failed aliases entirely: a null from a field error isn't lost access.
fn checked_watches(mut body: Value, count: usize) -> Result<Value, GhError> {
    if let Some(errors) = body["errors"].as_array().filter(|e| !e.is_empty()) {
        let mut failed: BTreeMap<_, _> = (0..count).map(|i| (format!("mr{i}"), false)).collect();
        for error in errors {
            let Some(slot) = error["path"][0]
                .as_str()
                .and_then(|alias| failed.get_mut(alias))
            else {
                return checked(body);
            };
            *slot = true;
        }
        if let Some(data) = body.get_mut("data").and_then(Value::as_object_mut) {
            data.retain(|alias, _| failed.get(alias) == Some(&false));
            body["errors"].take();
        }
    }
    checked(body)
}

#[derive(Clone, Debug)]
struct Cursor {
    search: Search,
    after: Option<String>,
    more: bool,
    stalled: bool,
    budget: usize,
}

impl Cursor {
    fn ready(&self) -> bool {
        self.more && !self.stalled && self.budget > 0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Pagination {
    mode: Mode,
    scope: BoardScope,
    me: String,
    cursors: Vec<Cursor>,
    filter: RemoteFilter,
    tracked_truncated: bool,
}

impl Pagination {
    pub(crate) fn can_load_more(&self) -> bool {
        self.cursors.iter().any(Cursor::ready)
    }
    pub(crate) fn limit_reached(&self) -> bool {
        self.cursors.iter().any(|c| c.more && c.budget == 0)
    }
}

pub struct GitlabProvider {
    transport: Arc<dyn GithubTransport>,
    fields: Mutex<Option<Fields>>,
    signed_out: GhError,
    /// A stack read for watched rows read alone (the CLI's `pr` and each
    /// `watch` poll) was refused: not asked again while this provider
    /// lives, so a slow row costs one refusal per run, not one per poll.
    alone_refused: AtomicBool,
}

impl GitlabProvider {
    pub fn new(transport: Arc<dyn GithubTransport>) -> Self {
        Self {
            transport,
            fields: Mutex::new(None),
            signed_out: GhError::GitlabNotAuthenticated,
            alone_refused: AtomicBool::new(false),
        }
    }

    /// The fields remembered for this server, copied out so the lock is
    /// released before the caller reads them: one statement that locked it
    /// twice would wait on itself.
    fn known(&self) -> Option<Fields> {
        *self.fields.lock().unwrap()
    }

    fn remember(&self, fields: Fields) -> Fields {
        *self.fields.lock().unwrap() = Some(fields);
        fields
    }

    fn fields(&self) -> Result<Fields, GhError> {
        if let Some(fields) = self.known() {
            return Ok(fields);
        }
        let body = checked(self.transport.graphql(query::VERSION, &[])?)?;
        Ok(self.remember(Fields::for_metadata(&body["data"]["metadata"])))
    }

    fn facts(
        &self,
        make: impl Fn(Fields) -> query::Request,
        check: impl FnOnce(Value) -> Result<Value, GhError>,
    ) -> Result<(Value, Fields), GhError> {
        let mut fields = self.fields()?;
        let mut body = make(fields).send(self.transport.as_ref())?;
        if body["errors"]
            .as_array()
            .is_some_and(|errors| fields.downgrade(errors))
        {
            self.remember(fields);
            body = make(fields).send(self.transport.as_ref())?;
        }
        Ok((check(body)?, fields))
    }

    /// At most four size reads per search page, even across projects. The
    /// notes selection is much heavier: two four-PR batches at most. Neither
    /// failure turns a successful search into an empty board.
    fn enrich(
        &self,
        rows: &mut [BoardRow],
        mode: Mode,
        me: &str,
        cfg: &BoardConfig,
        watch: &mut WatchReads,
    ) -> Result<(), GhError> {
        let mut detail = |request: query::Request| -> Result<Option<Value>, GhError> {
            if *watch == WatchReads::TimedOut {
                return Ok(None);
            }
            match request.send(self.transport.as_ref()).and_then(checked) {
                Ok(body) => Ok(Some(body)),
                Err(e) => {
                    watch.detail_failed(e)?;
                    Ok(None)
                }
            }
        };
        let mut groups: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for row in rows.iter() {
            if groups.len() < MAX_SIZE_PROJECTS || groups.contains_key(&row.repo) {
                groups.entry(row.repo.clone()).or_default().push(row.number);
            }
        }
        for (path, iids) in groups {
            let Some(body) = detail(query::size(&path, &iids))? else {
                continue;
            };
            if let Some(found) = body
                .pointer("/data/project/mergeRequests/nodes")
                .and_then(Value::as_array)
            {
                for item in found.iter().take(iids.len()) {
                    if let Some(row) = rows
                        .iter_mut()
                        .find(|r| r.repo == path && item["id"] == r.id)
                    {
                        let size = &item["diffStatsSummary"];
                        row.size = ChangeSize::from_counts(
                            size["additions"].as_u64(),
                            size["deletions"].as_u64(),
                            size["fileCount"].as_u64(),
                        );
                    }
                }
            }
        }
        if me.is_empty() {
            return Ok(());
        }
        let mut selected: Vec<_> = rows
            .iter()
            .filter(|r| board::wants_turns(r, mode, me))
            .collect();
        selected.sort_by_key(|r| !board::asks_first(r, me));
        let ids: Vec<_> = selected
            .into_iter()
            .take(MAX_TURNS)
            .map(|r| r.id.clone())
            .collect();
        for batch in ids.chunks(4) {
            let ids: Vec<_> = batch.iter().map(String::as_str).collect();
            let Some(body) = detail(query::by_id("Turns", &ids, query::TURNS, ""))? else {
                continue;
            };
            for (i, id) in ids.iter().enumerate() {
                if let Some(row) = rows.iter_mut().find(|r| r.id == *id) {
                    model::apply_notes(row, &body["data"][format!("mr{i}")], mode, me, cfg);
                }
            }
        }
        Ok(())
    }

    /// Native stacks for one page's rows, and the watched rows read with it,
    /// asked after the page: one request per [`query::MAX_STACK_PROJECTS`]
    /// projects (one for a project's board, at most four for a 60-row page
    /// and 20 watched rows across projects). A row whose
    /// source branch has its target branch's name is not asked: GitLab's
    /// walk for such a fork MR (`master` into `master`) ran past its limit
    /// alone, while the 52 other rows of the same page took 0.3 s. Such a
    /// row's stack is drawn from branches, as every row's is when this
    /// fails. Stops at the first failure and never resends it.
    fn stacks(&self, rows: &mut [&mut BoardRow], fields: Fields) -> Result<(), GhError> {
        let mut groups: Vec<(String, Vec<u64>)> = Vec::new();
        for row in rows.iter().take(PAGE + MAX_TRACKED_ROWS) {
            if row.head_ref_name.is_some() && row.head_ref_name == row.base_ref_name {
                continue;
            }
            match groups.iter_mut().find(|(path, _)| *path == row.repo) {
                Some((_, iids)) if iids.contains(&row.number) => {}
                Some((_, iids)) => iids.push(row.number),
                None => groups.push((row.repo.clone(), vec![row.number])),
            }
        }
        for chunk in groups.chunks(query::MAX_STACK_PROJECTS) {
            let body = query::stacks(chunk).send(self.transport.as_ref())?;
            if let Some(errors) = body["errors"].as_array() {
                // A server without `stack` says so once; later pages skip it.
                let mut known = fields;
                if known.downgrade(errors) {
                    self.remember(known);
                }
            }
            let body = checked(body)?;
            for (p, (path, iids)) in chunk.iter().enumerate() {
                let Some(nodes) = body
                    .pointer(&format!("/data/p{p}/mergeRequests/nodes"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for node in nodes.iter().take(iids.len()) {
                    let Some(iid) = node["iid"].as_str() else {
                        continue;
                    };
                    for row in rows
                        .iter_mut()
                        .filter(|r| r.repo == *path && iid.parse() == Ok(r.number))
                    {
                        row.stack = model::stack(&node["stack"], iid);
                    }
                }
            }
        }
        Ok(())
    }

    /// [`Self::stacks`] for rows that may ask it. A failed
    /// read leaves the rows without native stacks (drawn from branches on
    /// the board); a refused one also sets `lighter`, the step a view keeps.
    /// Where the view keeps that step, or the server has no `stack`, nothing
    /// is asked.
    fn stack_rows(
        &self,
        rows: &mut [&mut BoardRow],
        fields: Fields,
        lighter: &mut bool,
        watch: &mut WatchReads,
    ) -> Result<(), GhError> {
        if !fields.stack || *lighter {
            for row in rows.iter_mut() {
                row.capabilities.native_stacks = false;
            }
            return Ok(());
        }
        if let Err(e) = self.stacks(rows, fields) {
            for row in rows.iter_mut() {
                row.capabilities.native_stacks = false;
            }
            // Kept like a refused page's step: no later page or refresh of
            // this view walks into the same refusal.
            *lighter = refused(&e);
            watch.detail_failed(e)?;
        }
        Ok(())
    }

    /// One board page per ready search. `watched` are the view's watched
    /// rows, read without `stack`: their stacks ride in the first non-empty
    /// page's stack read, or in one read of their own after the pages.
    fn advance(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        board: &mut BoardFetch,
        watch: &mut WatchReads,
    ) -> Result<(), GhError> {
        let mut watched: Vec<_> = if *watch == WatchReads::Refresh {
            board
                .tracked
                .iter_mut()
                .filter_map(|t| t.row.as_mut())
                .collect()
        } else {
            Vec::new()
        };
        let mut small = board.pagination.small_pages();
        // GitLab's last step: 30 rows and no `stack` follow-up, kept for the
        // view like GitHub's 15-row pages. Pages never carry `stack`.
        let mut lighter = board.pagination.pages() == PageSize::Tiny;
        let pagination = board
            .pagination
            .gitlab
            .as_mut()
            .ok_or_else(|| invalid("not a GitLab cursor"))?;
        if pagination.mode != mode || &pagination.scope != scope || pagination.me != me {
            return Err(invalid("cursor belongs to a different board"));
        }
        for cursor in pagination.cursors.iter_mut().filter(|c| c.ready()) {
            let read = |first| {
                self.facts(
                    |fields| {
                        cursor.search.page(
                            scope,
                            me,
                            first,
                            cursor.after.as_deref(),
                            &pagination.filter,
                            fields.lighter(true),
                        )
                    },
                    checked,
                )
            };
            let mut first = cursor.budget.min(if small { SMALL } else { PAGE });
            // One more request at most, and only when it asks for fewer rows.
            let (body, fields) = match read(first) {
                Err(e) if refused(&e) && first > SMALL => {
                    first = SMALL;
                    small = true;
                    read(first)?
                }
                result => result?,
            };
            if body.pointer("/data/scope") == Some(&Value::Null) {
                return Err(match scope.repository() {
                    Some(path) => GhError::GitlabScopeInaccessible(path.to_owned()),
                    None => self.signed_out.clone(),
                });
            }
            let prs = &body["data"]["scope"]["prs"];
            let nodes = prs["nodes"]
                .as_array()
                .ok_or_else(|| invalid(CONNECTION_NODES))?;
            let more = prs["pageInfo"]["hasNextPage"]
                .as_bool()
                .ok_or_else(|| invalid("missing pageInfo"))?;
            let after = prs["pageInfo"]["endCursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            cursor.stalled = more && (after.is_none() || after == cursor.after);
            cursor.after = after;
            cursor.more = more;
            cursor.budget -= first;
            if mode != Mode::Review {
                board.total = prs["count"].as_u64();
            }
            let mut page = Vec::new();
            let mut source = Vec::new();
            for node in nodes.iter().take(first) {
                if node.is_null() {
                    board.access.pull_requests += 1;
                    continue;
                }
                let row = model::row(node, cursor.search, me, cfg, fields.lighter(lighter))?;
                if mode == Mode::Review
                    && row
                        .author
                        .as_deref()
                        .is_some_and(|author| author.eq_ignore_ascii_case(me))
                {
                    continue;
                }
                source.push(node);
                page.push(row);
            }
            let mut asked: Vec<_> = page.iter_mut().collect();
            if !asked.is_empty() && !watched.is_empty() {
                asked.extend(std::mem::take(&mut watched));
                self.stack_rows(&mut asked, fields, &mut lighter, watch)?;
            } else {
                self.stack_rows(&mut asked, fields, &mut lighter, &mut WatchReads::PageOnly)?;
            }
            self.enrich(&mut page, mode, me, cfg, &mut WatchReads::PageOnly)?;
            for (mut row, node) in page.into_iter().zip(source) {
                model::annotate(&mut row, node);
                if let Some(old) = board.rows.iter_mut().find(|r| r.id == row.id) {
                    if cursor.search != Search::Available
                        || old.queue_provenance != Some(board::QueueProvenance::Requested)
                    {
                        *old = row;
                    }
                } else {
                    board.rows.push(row);
                }
            }
        }
        board.truncated = pagination.cursors.iter().any(|c| c.more)
            || board.access.pull_requests > 0
            || pagination.tracked_truncated;
        if let Some(fields) = self.known().filter(|_| !watched.is_empty()) {
            self.stack_rows(&mut watched, fields, &mut lighter, watch)?;
        }
        if lighter {
            board.pagination.mark_pages(PageSize::Tiny);
        } else if small {
            board.pagination.mark_small_pages();
        }
        board::infer_branch_stacks(&mut board.rows);
        board.rows.sort_by(board::board_order(mode, scope.is_all()));
        board.rate = self.transport.request_budget();
        Ok(())
    }

    /// Watched merge requests by id: rows (`full`) or states only. In a
    /// refresh, a batch GitLab fails or an alias the code
    /// rejects is left out of the results, and the refresh goes on: the
    /// front end keeps that id's last state. A client timeout stops only
    /// watched reads. Read alone (`pr`, `watch --pr`), every error is the answer.
    fn tracked(
        &self,
        ids: &[String],
        full: bool,
        me: &str,
        cfg: &BoardConfig,
        watch: &mut WatchReads,
    ) -> Result<TrackedFetch, GhError> {
        let in_refresh = *watch == WatchReads::Refresh;
        let mut tracked = Vec::new();
        if ids.len() > if full { MAX_TRACKED_ROWS } else { MAX_TRACKED }
            || ids.iter().any(|id| !valid_gid(id))
        {
            return Err(invalid(TRACKED_IDS));
        }
        let mut rows = Vec::new();
        let mut sources = Vec::new();
        for batch in ids.chunks(if full { 2 } else { 20 }) {
            let ids: Vec<_> = batch.iter().map(String::as_str).collect();
            let check = |body| {
                if in_refresh {
                    checked_watches(body, ids.len())
                } else {
                    checked(body)
                }
            };
            let read = if full {
                self.facts(
                    |f| query::by_id("Tracked", &ids, "...Facts", &f.lighter(true).fragment()),
                    check,
                )
            } else {
                query::by_id("Tracked", &ids, "id state", "")
                    .send(self.transport.as_ref())
                    .and_then(check)
                    .map(|body| (body, Fields::for_metadata(&Value::Null)))
            };
            let (mut body, fields) = match read {
                Ok(read) => read,
                Err(GhError::Timeout(_)) if in_refresh => {
                    *watch = WatchReads::TimedOut;
                    break;
                }
                Err(e) if in_refresh && !ends_refresh(&e) => continue,
                Err(e) => return Err(e),
            };
            for (i, id) in ids.iter().enumerate() {
                let read = body["data"]
                    .get_mut(format!("mr{i}"))
                    .ok_or_else(|| invalid(TRACKED_ALIAS))
                    .and_then(|mr| {
                        let status = tracked_status(mr, id)?;
                        let row = if full && status == TrackedPrStatus::Open {
                            Some((model::row(mr, Search::AllOpen, me, cfg, fields)?, mr.take()))
                        } else {
                            None
                        };
                        Ok((status, row))
                    });
                let (status, row) = match read {
                    Ok(read) => read,
                    Err(e) if in_refresh && !ends_refresh(&e) => continue,
                    Err(e) => return Err(e),
                };
                if let Some((row, mr)) = row {
                    rows.push(row);
                    sources.push((tracked.len(), mr));
                }
                tracked.push(TrackedPr {
                    pr_id: (*id).to_owned(),
                    status,
                    row: None,
                });
            }
        }
        // Share the board's follow-up budget across all facts batches. Turns
        // can rewrite the Note, so apply GitLab's annotations afterwards.
        if !rows.is_empty() && *watch != WatchReads::TimedOut {
            self.enrich(&mut rows, Mode::AllOpen, me, cfg, watch)?;
        }
        for (mut row, (index, mr)) in rows.into_iter().zip(sources) {
            if *watch == WatchReads::TimedOut {
                row.capabilities.native_stacks = false;
            }
            model::annotate(&mut row, &mr);
            tracked[index].row = Some(row);
        }
        Ok(TrackedFetch {
            tracked,
            rate: self.transport.request_budget(),
            access: Default::default(),
        })
    }
}

impl Provider for GitlabProvider {
    fn display_name(&self) -> &'static str {
        crate::provider::GITLAB_NAME
    }

    fn noun(&self) -> crate::provider::RequestNoun {
        crate::provider::RequestNoun::Merge
    }

    fn capabilities(&self) -> Capabilities {
        let known = self.known();
        Capabilities {
            native_stacks: known.is_some_and(|f| f.stack),
            merge_queue: known.is_some_and(|f| f.merge_train),
            ..Capabilities::GITLAB
        }
    }

    /// The 503 GitLab answers past its time limit is the refusal `advance`
    /// steps down on, so a view refused even at its last step keeps it.
    fn gave_up(&self, error: &GhError) -> bool {
        refused(error)
    }

    fn too_old_for(&self, error: &GhError) -> bool {
        too_old(error)
    }

    fn reads_changes(&self) -> bool {
        true
    }

    /// The merge request's own REST read, not GitHub's query.
    fn reads_descriptions(&self) -> bool {
        true
    }

    fn description(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<crate::reader::description::Description, GhError> {
        reader::description(self.transport.as_ref(), repo, number)
    }

    fn conversation(
        &self,
        repo: &str,
        number: u64,
        before: Option<&str>,
    ) -> Result<crate::reader::conversation::Page, GhError> {
        conversation::fetch(self.transport.as_ref(), repo, number, before)
    }

    /// A project's upload, by the uploads route of the REST API.
    fn upload(
        &self,
        upload: &crate::reader::media::elsewhere::Upload,
        max_bytes: usize,
        within: std::time::Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        self.transport
            .rest_bytes(&upload.path(), "*/*", max_bytes, within)
    }

    fn opens_links(&self) -> bool {
        true
    }

    fn open_reference(
        &self,
        input: &str,
        host: &str,
        here: Option<&str>,
    ) -> Result<crate::reader::open::PullRef, crate::reader::open::Refusal> {
        open::parse(input, host, here)
    }

    fn open_refusal(
        &self,
        input: &str,
        here: Option<&str>,
        refusal: &crate::reader::open::Refusal,
    ) -> Option<String> {
        open::refusal(input, here, refusal)
    }

    fn reader_identity(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<crate::reader::comparison::PullIdentity, crate::github::diff::ReaderError> {
        reader::identity(self.transport.as_ref(), repo, number).map(|read| read.pull)
    }

    fn reader_comparison(
        &self,
        repo: &str,
        number: u64,
        known: Option<crate::reader::comparison::PullIdentity>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::github::diff::Fetched, crate::github::diff::ReaderError> {
        reader::comparison(self.transport.as_ref(), repo, number, known, cancelled)
    }

    /// A file's unchanged lines read through the repository files route.
    fn reads_file_lines(&self) -> bool {
        true
    }

    fn reader_file(
        &self,
        pull: &crate::reader::comparison::PullIdentity,
        path: &str,
        max_bytes: usize,
    ) -> Result<String, crate::github::diff::ReaderError> {
        reader::file(self.transport.as_ref(), pull, path, max_bytes)
    }

    fn reader_more(
        &self,
        pull: &crate::reader::comparison::PullIdentity,
        page: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::provider::ReaderPages, crate::github::diff::ReaderError> {
        reader::more(self.transport.as_ref(), pull, page, cancelled)
    }

    fn reader_threads(
        &self,
        repo: &str,
        number: u64,
        web_url: &str,
        after: Option<&str>,
    ) -> Result<crate::github::review_threads::ThreadPage, crate::github::diff::ReaderError> {
        reader::threads(self.transport.as_ref(), repo, number, web_url, after)
    }

    /// Every note of a GitLab thread arrives with it: there is no later page.
    fn reader_replies(
        &self,
        _thread_id: &str,
        _after: &str,
    ) -> Result<crate::github::review_threads::ReplyPage, crate::github::diff::ReaderError> {
        Ok(crate::github::review_threads::ReplyPage {
            replies: Vec::new(),
            next: None,
            partial: false,
        })
    }

    fn viewer_login(&self, _cached: bool) -> Result<String, GhError> {
        let body = checked(self.transport.graphql(query::VIEWER, &[])?)?;
        self.remember(Fields::for_metadata(&body["data"]["metadata"]));
        if body.pointer("/data/currentUser") == Some(&Value::Null) {
            return Err(self.signed_out.clone());
        }
        body.pointer("/data/currentUser/username")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| invalid("missing currentUser username"))
    }

    fn discover_repos(&self) -> Result<RepoDiscovery, GhError> {
        discover::projects(self.transport.as_ref(), &self.signed_out)
    }

    fn fetch_view(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
    ) -> Result<BoardFetch, GhError> {
        if mode == Mode::AllOpen && scope.is_all() {
            return Err(GhError::NeedsRepository);
        }
        if mode != Mode::AllOpen && me.is_empty() {
            return Err(self.signed_out.clone());
        }
        if let Some(path) = scope.repository() {
            if let Some(group) = path.strip_prefix("group:") {
                if mode == Mode::AllOpen || !valid_group_path(group) {
                    return Err(invalid(
                        "choose a project for All open or a valid group for a personal board",
                    ));
                }
            } else if !valid_project_path(path) {
                return Err(invalid("invalid project path"));
            }
        }
        if mode == Mode::AllOpen && filter.authors().len() > 1 {
            return Err(invalid("All open supports one author filter at a time"));
        }
        let searches: &[Search] = match mode {
            Mode::Authored => &[Search::Authored],
            Mode::AllOpen => &[Search::AllOpen],
            Mode::Review if scope.is_all() => &[Search::Requested],
            Mode::Review => &[Search::Requested, Search::Available],
        };
        let mut pagination = BoardPagination::default();
        pagination.gitlab = Some(Pagination {
            mode,
            scope: scope.clone(),
            me: me.to_owned(),
            tracked_truncated: tracked.rows.len() + tracked.status.len() > MAX_TRACKED,
            cursors: searches
                .iter()
                .map(|&search| Cursor {
                    search,
                    after: None,
                    more: true,
                    stalled: false,
                    budget: MAX_PER_SEARCH,
                })
                .collect(),
            filter: filter.clone(),
        });
        // A view keeps the step it needed: 30 rows, or 30 rows without the
        // `stack` follow-up.
        pagination.mark_pages(pages);
        let mut board = BoardFetch {
            rows: Vec::new(),
            rate: None,
            truncated: false,
            pagination,
            tracked: Vec::new(),
            access: Default::default(),
            total: None,
        };
        // Watched rows first, without `stack`: their stacks share the first
        // page's stack read instead of riding in their own two-row reads.
        let n = tracked.rows.len().min(MAX_TRACKED_ROWS);
        let mut watch = WatchReads::Refresh;
        board.tracked = self
            .tracked(&tracked.rows[..n], true, me, cfg, &mut watch)?
            .tracked;
        self.advance(mode, scope, me, cfg, &mut board, &mut watch)?;
        if watch == WatchReads::TimedOut {
            return Ok(board);
        }
        let other: Vec<_> = tracked.rows[n..]
            .iter()
            .chain(tracked.status)
            .take(MAX_TRACKED - n)
            .cloned()
            .collect();
        board.tracked.extend(
            self.tracked(&other, false, "", &BoardConfig::default(), &mut watch)?
                .tracked,
        );
        board.rate = self.transport.request_budget();
        Ok(board)
    }

    fn fetch_view_with_progress(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<BoardFetch, GhError> {
        let mut board = self.fetch_view(mode, scope, me, cfg, filter, tracked, pages)?;
        while board.pagination.can_load_more(mode) {
            progress(FetchProgress::Rows(Box::new(board.clone())));
            match self.fetch_more(mode, scope, me, cfg, &board) {
                Ok(next) => board = next,
                Err(_) => break,
            }
        }
        Ok(board)
    }

    fn fetch_more(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        current: &BoardFetch,
    ) -> Result<BoardFetch, GhError> {
        let mut board = current.clone();
        if board.pagination.can_load_more(mode) {
            self.advance(mode, scope, me, cfg, &mut board, &mut WatchReads::PageOnly)?;
        }
        Ok(board)
    }

    fn fetch_tracked(
        &self,
        ids: &[String],
        me: &str,
        cfg: &BoardConfig,
    ) -> Result<TrackedFetch, GhError> {
        let mut fetch = self.tracked(ids, true, me, cfg, &mut WatchReads::Standalone)?;
        if let Some(fields) = self.known() {
            let mut rows: Vec<_> = fetch
                .tracked
                .iter_mut()
                .filter_map(|t| t.row.as_mut())
                .collect();
            let mut refused = self.alone_refused.load(Ordering::Relaxed);
            self.stack_rows(&mut rows, fields, &mut refused, &mut WatchReads::Standalone)?;
            self.alone_refused.store(refused, Ordering::Relaxed);
            fetch.rate = self.transport.request_budget();
        }
        Ok(fetch)
    }
    fn fetch_tracked_status(&self, ids: &[String]) -> Result<TrackedFetch, GhError> {
        self.tracked(
            ids,
            false,
            "",
            &BoardConfig::default(),
            &mut WatchReads::Standalone,
        )
    }

    fn resolve_pr(&self, repo: &str, number: u64) -> Result<String, GhError> {
        if !valid_project_path(repo) || number == 0 {
            return Err(invalid("invalid project or MR number"));
        }
        let body = checked(self.transport.graphql(
            query::RESOLVE,
            &[("path", repo), ("iid", &number.to_string())],
        )?)?;
        match body
            .pointer("/data/project/mergeRequest/id")
            .and_then(Value::as_str)
        {
            Some(id) if valid_gid(id) => Ok(id.to_owned()),
            Some(_) => Err(invalid("invalid MR global id")),
            None => Err(invalid(&format!(
                "MR {repo}!{number} was not found or is inaccessible"
            ))),
        }
    }

    fn fetch_report(
        &self,
        scope: &BoardScope,
        me: &str,
        since: DateTime<Utc>,
    ) -> Result<ReportFetch, GhError> {
        report::fetch(self.transport.as_ref(), scope, me, since, &self.signed_out)
    }
}
