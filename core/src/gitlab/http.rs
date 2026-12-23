//! Blocking, read-only GitLab GraphQL. Preserve partial GraphQL errors for the
//! provider: only it knows whether an unavailable field was optional.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::guard;
use crate::github::rate_limit::{RateLimitInfo, RequestWindow};
use crate::github::{response::graphql_body, GhError, GithubTransport, Headers, TextBody};

const TIMEOUT: Duration = Duration::from_secs(60);
const CLIENT_TIMEOUT: &str = "GitLab request exceeded 60s";
const UPLOAD_TIMEOUT: &str = "GitLab upload took too long";
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// How much of a 503's body is read for GitLab's reason: its timeout answer
/// is about a hundred bytes.
const UNAVAILABLE_BYTES: u64 = 4096;
/// How gitlab.com's GraphQL error begins when a query ran past its time
/// limit; it comes with HTTP 503.
const TIMED_OUT: &str = "Request timed out";
/// What a person reads then: the sentence every front end shows when a
/// provider other than GitHub did not finish a request
/// ([`GhError::stream_message_for`]), not "refused".
const GAVE_UP: &str = "GitLab did not complete this request — try again in a moment";

/// Validate a GitLab authority (DNS name and optional port) before using or displaying it.
pub fn check_host(host: &str) -> Result<(), GhError> {
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    if name.len() > 253
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || (host.contains(':')
            && (!port.bytes().all(|b| b.is_ascii_digit())
                || !port.parse::<u16>().is_ok_and(|p| p != 0)))
    {
        Err(GhError::Network("Invalid GitLab hostname".into()))
    } else {
        Ok(())
    }
}

fn check_query(query: &str) -> Result<(), GhError> {
    if query.trim_start().starts_with("query") || query.trim_start().starts_with('{') {
        Ok(())
    } else {
        Err(GhError::Network("Expected a read-only GitLab query".into()))
    }
}

pub struct HttpTransport {
    agent: ureq::Agent,
    url: String,
    token: Option<String>,
    rate: Mutex<Option<RateLimitInfo>>,
}

impl HttpTransport {
    pub fn new(host: &str, token: Option<String>, user_agent: &str) -> Result<Self, GhError> {
        check_host(host)?;
        if token.as_ref().is_some_and(|t| t.trim().is_empty()) {
            return Err(GhError::GitlabNotAuthenticated);
        }
        // The local fixture server alone is plaintext. Never follow a redirect
        // carrying credentials, even to another subdomain of the same host.
        let scheme = if host.starts_with("127.0.0.1:") {
            "http"
        } else {
            "https"
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(TIMEOUT))
                .user_agent(user_agent)
                .build()
                .new_agent(),
            url: format!("{scheme}://{host}/api/graphql"),
            token,
            rate: Mutex::default(),
        })
    }

    /// One GraphQL POST, its status checked and its budget kept; the body
    /// is left for the caller to read under its own ceiling.
    fn send_graphql(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        ids: &[String],
    ) -> Result<(u16, ureq::http::Response<ureq::Body>), GhError> {
        check_query(query)?;
        let mut req = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut res = req
            .send(graphql_body(query, vars, ids).to_string().as_str())
            .map_err(|e| match e {
                ureq::Error::Timeout(_) => GhError::Timeout(CLIENT_TIMEOUT.into()),
                _ => GhError::Network("GitLab request failed".into()),
            })?;
        let status = res.status().as_u16();
        if status == 503 {
            let body = match res
                .body_mut()
                .with_config()
                .limit(UNAVAILABLE_BYTES)
                .read_to_vec()
            {
                Ok(body) => body,
                Err(ureq::Error::Timeout(_)) => {
                    return Err(GhError::Timeout(CLIENT_TIMEOUT.into()))
                }
                Err(_) => Vec::new(),
            };
            return Err(unavailable(&body));
        }
        let header = |k: &str| res.headers().get(k)?.to_str().ok();
        check_status(status, |k| header(k)?.parse().ok())?;
        *self.rate.lock().unwrap() = budget(
            self.url
                .eq_ignore_ascii_case("https://gitlab.com/api/graphql"),
            header,
        );
        Ok((status, res))
    }
}

impl GithubTransport for HttpTransport {
    fn request_budget(&self) -> Option<RateLimitInfo> {
        self.rate.lock().unwrap().clone()
    }

    fn graphql(&self, query: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
        self.graphql_with_ids(query, vars, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        let (status, mut res) = self.send_graphql(query, vars, ids)?;
        let body = res
            .body_mut()
            .with_config()
            .limit(MAX_BYTES as u64)
            .read_to_vec()
            .map_err(|e| match e {
                ureq::Error::Timeout(_) => GhError::Timeout(CLIENT_TIMEOUT.into()),
                _ => GhError::Network("Could not read GitLab response".into()),
            })?;
        response_body(status, &body)
    }

    /// The reader's follow-up read: the same request, its answer kept only
    /// up to `max_bytes`; `Ok(None)` when it was longer.
    fn graphql_bounded(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Option<Value>, GhError> {
        let cap = max_bytes.min(MAX_BYTES);
        let (status, mut res) = self.send_graphql(query, vars, &[])?;
        let body = match res
            .body_mut()
            .with_config()
            .limit(cap as u64 + 1)
            .read_to_vec()
        {
            Ok(body) if body.len() <= cap => body,
            Ok(_) | Err(ureq::Error::BodyExceedsLimit(_)) => return Ok(None),
            Err(_) => return Err(GhError::Network("Could not read GitLab response".into())),
        };
        response_body(status, &body).map(Some)
    }

    fn rest_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        check_rest_path(path)?;
        let root = self.url.trim_end_matches("graphql");
        let url = format!("{root}v4/{}", rest_target(path, query));
        let mut req = self.agent.get(&url).header("Accept", accept);
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut res = req.call().map_err(|e| match e {
            ureq::Error::Timeout(_) => GhError::Timeout(CLIENT_TIMEOUT.into()),
            _ => GhError::Network("GitLab request failed".into()),
        })?;
        let status = res.status().as_u16();
        let headers: Headers = res
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_owned()))
            })
            .filter(|(k, _)| kept_header(k))
            .collect();
        let header = |k: &str| {
            headers
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        check_rest_status(status, |k| header(k)?.parse().ok())?;
        *self.rate.lock().unwrap() = budget(
            self.url
                .eq_ignore_ascii_case("https://gitlab.com/api/graphql"),
            header,
        );
        // One byte past the ceiling tells "exactly at" from "over".
        let cap = max_bytes.min(MAX_BYTES);
        let read = res
            .body_mut()
            .with_config()
            .limit(cap as u64 + 1)
            .read_to_vec();
        let body = match read {
            Ok(body) => TextBody::decode(body, cap),
            Err(ureq::Error::BodyExceedsLimit(_)) => TextBody::TooLarge,
            Err(_) => return Err(GhError::Network("Could not read GitLab response".into())),
        };
        Ok((body, headers))
    }

    /// The agent follows no redirect, so the token goes to the API host
    /// alone; a redirect ends as its status. The budget the footer shows is
    /// left alone: gitlab.com counts uploads under a limit of their own.
    fn rest_bytes(
        &self,
        path: &str,
        accept: &str,
        max_bytes: usize,
        within: Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        check_rest_path(path)?;
        let root = self.url.trim_end_matches("graphql");
        let mut req = self
            .agent
            .get(format!("{root}v4/{path}"))
            .header("Accept", accept);
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let timed_out = |e: &ureq::Error| matches!(e, ureq::Error::Timeout(_));
        let mut res = req
            .config()
            .timeout_global(Some(within.min(TIMEOUT)))
            .build()
            .call()
            .map_err(|e| match timed_out(&e) {
                true => GhError::Timeout(UPLOAD_TIMEOUT.into()),
                false => GhError::Network("GitLab request failed".into()),
            })?;
        check_rest_status(res.status().as_u16(), |k| {
            res.headers().get(k)?.to_str().ok()?.parse().ok()
        })?;
        let cap = max_bytes.min(MAX_BYTES);
        // One byte past the ceiling tells "exactly at" from "over".
        match res
            .body_mut()
            .with_config()
            .limit(cap as u64 + 1)
            .read_to_vec()
        {
            Ok(body) => Ok((body.len() <= cap).then_some(body)),
            Err(ureq::Error::BodyExceedsLimit(_)) => Ok(None),
            Err(e) if timed_out(&e) => Err(GhError::Timeout(UPLOAD_TIMEOUT.into())),
            Err(_) => Err(GhError::Network("Could not read GitLab response".into())),
        }
    }
}

/// Where the token a GitLab connection sends came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenOrigin {
    /// The settings' inline token: `PRMARMOT_GITLAB_TOKEN`, read when the
    /// settings were (the app reads them at launch, the CLI on
    /// every run). It wins over a saved one.
    Environment,
    /// The token PR Marmot saved for the host, read again on every connect.
    Saved,
    /// A token just passed to `prmarmot-cli auth login --with-token`, checked
    /// before anything is saved. No connect ever sends one.
    Supplied,
}

/// What a GitLab sign-in learnt on the way, so a refusal can be worded by
/// it: what automatic mode's glab check found (`None` when nothing asked
/// glab), where the token every request sends came from (`None` when no
/// token is sent), and whether GitLab's last answer to a request through
/// glab was HTTP 401.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInNotes {
    pub glab: Option<GlabLogin>,
    pub token: Option<TokenOrigin>,
    pub glab_refused: GlabRefused,
}

/// Whether the last answer GitLab gave a request sent through glab was HTTP
/// 401: glab sent its credential and GitLab refused it. The connect that
/// makes a [`GlabTransport`] keeps a copy in its [`SignInNotes`], and every
/// answer through that transport sets it, so a refusal read after the
/// failure says which answer it was. GitLab answering as nobody (a null
/// user, which is what glab without a login for the host gets) clears it.
/// A new connect makes a new transport and starts clear.
#[derive(Clone, Default)]
pub struct GlabRefused(Arc<AtomicBool>);

impl GlabRefused {
    /// True when the last answer through glab was a 401.
    pub fn seen(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn answered(&self, status: u16) {
        self.0.store(status == 401, Ordering::Relaxed);
    }
}

/// Already settled, for a test or a front end's sample: `true` reads as a
/// 401.
impl From<bool> for GlabRefused {
    fn from(seen: bool) -> Self {
        Self(Arc::new(AtomicBool::new(seen)))
    }
}

/// Equal when both say the same about the last answer.
impl PartialEq for GlabRefused {
    fn eq(&self, other: &Self) -> bool {
        self.seen() == other.seen()
    }
}

impl Eq for GlabRefused {}

impl std::fmt::Debug for GlabRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("GlabRefused").field(&self.seen()).finish()
    }
}

/// What `glab auth status` says about the configured host at sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlabLogin {
    /// No glab to run: none on the PATH or at a standard install location.
    Missing,
    /// glab was found but could not be started (a broken install, an
    /// interpreter it names that is missing).
    CouldNotStart,
    /// glab ran and reported no login for the host.
    SignedOut,
    /// glab gave no answer within [`CHECK_TIMEOUT`] and was stopped, so
    /// whether it has a login is not known.
    NoAnswer,
    SignedIn,
}

/// How long the sign-in check waits for `glab auth status`.
pub use super::GLAB_CHECK_TIMEOUT as CHECK_TIMEOUT;

/// Where `glab` is looked for when PATH has none. An app opened from the
/// Dock, Spotlight or Finder inherits a minimal PATH (`/usr/bin:/bin`) that
/// misses Homebrew, so a bare "glab" only works from a terminal.
pub const GLAB_FALLBACKS: [&str; 3] = [
    "/opt/homebrew/bin/glab",              // macOS arm64 Homebrew
    "/usr/local/bin/glab",                 // macOS x86_64 Homebrew / manual installs
    "/home/linuxbrew/.linuxbrew/bin/glab", // Linux Homebrew
];

/// What headless scenes put in place of [`GLAB_FALLBACKS`] and
/// [`CHECK_TIMEOUT`]; `None` keeps each.
struct SceneLookup {
    fallbacks: Option<Vec<PathBuf>>,
    check_timeout: Option<Duration>,
}

static SCENE_LOOKUP: Mutex<SceneLookup> = Mutex::new(SceneLookup {
    fallbacks: None,
    check_timeout: None,
});

fn scene_lookup() -> std::sync::MutexGuard<'static, SceneLookup> {
    SCENE_LOOKUP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// For headless scenes only: the places looked in when PATH has no `glab`
/// (an empty list, so a scene can never reach a real one), and how long
/// the sign-in check waits. `None` restores the standard value. Applies to
/// transports made afterwards.
#[doc(hidden)]
pub fn set_glab_lookup_for_scenes(
    fallbacks: Option<Vec<PathBuf>>,
    check_timeout: Option<Duration>,
) {
    let mut lookup = scene_lookup();
    lookup.fallbacks = fallbacks;
    lookup.check_timeout = check_timeout;
}

/// `glab` on `path` (the first runnable one, by its full path, as a shell
/// would pick it), else the first runnable `fallbacks` entry, else `None`.
fn find_glab(path: Option<&std::ffi::OsStr>, fallbacks: &[PathBuf]) -> Option<PathBuf> {
    let on_path = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("glab"));
    on_path
        .chain(fallbacks.iter().cloned())
        .find(|candidate| runnable(candidate))
}

fn runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// A glab request that could not run: no glab was found, or the one found
/// could not be started. Shown as it is by the app and printed by the CLI.
fn not_runnable() -> GhError {
    GhError::Network(NOT_RUNNABLE.into())
}

const NOT_RUNNABLE: &str = "Couldn't run glab, the GitLab CLI. Check that it's installed and \
                            that glab --version runs in your terminal.";

/// The most of `glab config get api_host` read: one host and port.
const API_HOST_BYTES: usize = 512;

/// Whether glab's `api_host` value, as printed, is `host`: the same name and
/// port, case aside, with an optional scheme and trailing `/` allowed.
fn same_api_host(printed: &[u8], host: &str) -> bool {
    let Ok(text) = std::str::from_utf8(printed) else {
        return false;
    };
    let text = text.trim();
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    let text = text.strip_suffix('/').unwrap_or(text);
    !text.is_empty() && text.eq_ignore_ascii_case(host)
}

/// `glab` keeps and refreshes its own host-specific credential. Never ask for
/// it, inherit a different CLI's token, or consult the current repository.
pub struct GlabTransport {
    host: String,
    rate: Mutex<Option<RateLimitInfo>>,
    /// `glab`, found on PATH or at a standard install location; `None` when
    /// neither has one. A test points it at a stand-in.
    program: Option<PathBuf>,
    check_timeout: Duration,
    refused: GlabRefused,
    /// How an upload's guard reaches the host; a test points it here.
    dial: guard::Dial,
    /// glab answered an upload read without going through its guard: no
    /// further one is asked.
    unguarded: AtomicBool,
}

impl GlabTransport {
    pub fn new(host: &str) -> Result<Self, GhError> {
        let lookup = scene_lookup();
        let standard: Vec<PathBuf> = GLAB_FALLBACKS.iter().map(PathBuf::from).collect();
        let fallbacks = lookup.fallbacks.as_deref().unwrap_or(&standard);
        let program = find_glab(std::env::var_os("PATH").as_deref(), fallbacks);
        let check_timeout = lookup.check_timeout.unwrap_or(CHECK_TIMEOUT);
        drop(lookup);
        Self::with_lookup(host, program, check_timeout)
    }

    fn with_lookup(
        host: &str,
        program: Option<PathBuf>,
        check_timeout: Duration,
    ) -> Result<Self, GhError> {
        check_host(host)?;
        Ok(Self {
            host: host.into(),
            rate: Mutex::default(),
            program,
            check_timeout,
            refused: GlabRefused::default(),
            dial: guard::dial,
            unguarded: AtomicBool::new(false),
        })
    }

    /// The flag this transport sets on every answer, for the connect's
    /// [`SignInNotes`].
    pub fn refusals(&self) -> GlabRefused {
        self.refused.clone()
    }

    #[cfg(test)]
    fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = Some(program.into());
        self
    }

    /// GitLab may return a null currentUser instead of HTTP 401. Both
    /// must point at the same host-specific glab login; [`GlabRefused`]
    /// tells the wording which of the two it was.
    pub fn into_provider(self) -> super::GitlabProvider {
        super::GitlabProvider {
            signed_out: GhError::GlabNotAuthenticated(self.host.clone()),
            ..super::GitlabProvider::new(std::sync::Arc::new(self))
        }
    }

    /// Check the configured host once at sign-in. Only
    /// [`GlabLogin::SignedIn`] qualifies for automatic selection; the others
    /// tell the sign-in screen which step is missing, or that glab did not
    /// say.
    pub fn login(&self) -> GlabLogin {
        let Some(mut cmd) = self.command() else {
            return GlabLogin::Missing;
        };
        cmd.args(["auth", "status", "--hostname", self.glab_hostname()]);
        match crate::process::run_bounded(&mut cmd, self.check_timeout, 0, false) {
            // Gone since it was found (or a test's stand-in that is not
            // there): not found. Still there: found, but it would not start.
            Err(_) if !self.program.as_deref().is_some_and(Path::exists) => GlabLogin::Missing,
            Err(_) => GlabLogin::CouldNotStart,
            Ok(None) => GlabLogin::NoAnswer,
            Ok(Some(output)) if output.status.success() => self.login_sends_here(),
            Ok(Some(_)) => GlabLogin::SignedOut,
        }
    }

    /// For a host on a port, whether glab's login for its name sends to
    /// that port: glab files every login under a name, and two GitLab
    /// instances on one name (a default-port one and this one) share it.
    /// A login whose API host is another one (another port, a path, none,
    /// which is the name on the default port) is not a sign-in to this
    /// host. A host without a port asks nothing more. Read with `glab
    /// config get`, which prints only that key (nothing when unset).
    fn login_sends_here(&self) -> GlabLogin {
        if super::host_name(&self.host) == self.host {
            return GlabLogin::SignedIn;
        }
        let Some(mut cmd) = self.command() else {
            return GlabLogin::Missing;
        };
        cmd.args(["config", "get", "api_host", "--host", self.glab_hostname()]);
        match crate::process::run_bounded(&mut cmd, self.check_timeout, API_HOST_BYTES, true) {
            Err(_) if !self.program.as_deref().is_some_and(Path::exists) => GlabLogin::Missing,
            Err(_) => GlabLogin::CouldNotStart,
            Ok(None) => GlabLogin::NoAnswer,
            Ok(Some(output))
                if output.status.success() && same_api_host(&output.stdout, &self.host) =>
            {
                GlabLogin::SignedIn
            }
            Ok(Some(_)) => GlabLogin::SignedOut,
        }
    }

    /// The host as glab's `--hostname` takes it: its name, port left out.
    /// glab refuses a name with a port there (outside `auth login`), and a
    /// login for a host on a port is filed under its name, with the port in
    /// its API host ([`super::glab_login`]).
    fn glab_hostname(&self) -> &str {
        super::host_name(&self.host)
    }

    /// `glab` with its environment cleaned, or `None` when none was found.
    fn command(&self) -> Option<Command> {
        let mut cmd = Command::new(self.program.as_ref()?);
        cmd.current_dir("/");
        for key in [
            "GITLAB_TOKEN",
            "OAUTH_TOKEN",
            "GITLAB_ACCESS_TOKEN",
            "CI_JOB_TOKEN",
            "GITLAB_HOST",
            "GITLAB_URI",
            "GL_HOST",
            "GITLAB_REPO",
            "GITLAB_API_HOST",
            "GITLAB_SUBFOLDER",
            "API_PROTOCOL",
            "GLAB_API_PROTOCOL",
            "GLAB_SKIP_TLS_VERIFY",
            "SKIP_TLS_VERIFY",
            "GLAB_DEBUG_HTTP",
        ] {
            cmd.env_remove(key);
        }
        cmd.env("NO_COLOR", "1")
            .env("GLAB_COLOR", "never")
            .env("GLAB_NO_PROMPT", "true")
            .env("GLAB_ENABLE_CI_AUTOLOGIN", "false")
            .env("GLAB_CHECK_UPDATE", "false")
            .env("GLAB_SEND_TELEMETRY", "false");
        Some(cmd)
    }
    /// `glab api graphql` for `query`, with glab's status and headers on
    /// stdout (`--include`).
    fn graphql_command(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Command, GhError> {
        check_query(query)?;
        let mut cmd = self.command().ok_or_else(not_runnable)?;
        cmd.args([
            "api",
            "graphql",
            "--hostname",
            self.glab_hostname(),
            "--include",
            "-f",
        ])
        .arg(format!("query={query}"));
        for (k, v) in vars {
            cmd.arg("-f").arg(format!("{k}={v}"));
        }
        if !ids.is_empty() {
            cmd.arg("-F")
                .arg(format!("tracked={}", serde_json::json!(ids)));
        }
        Ok(cmd)
    }

    /// `glab api` for a GET of `target`, with glab's status and headers on
    /// stdout (`--include`).
    fn rest_command(&self, target: &str, accept: &str) -> Result<Command, GhError> {
        let mut cmd = self.command().ok_or_else(not_runnable)?;
        cmd.args([
            "api",
            "--hostname",
            self.glab_hostname(),
            "--method",
            "GET",
            "--include",
            "--header",
        ])
        .arg(format!("Accept: {accept}"))
        .arg(target);
        Ok(cmd)
    }

    /// glab's `--include` output read as a GraphQL answer.
    fn graphql_answer(&self, stdout: &[u8]) -> Result<Value, GhError> {
        // glab --include writes a status line, headers and body to stdout even
        // when it exits 1 for GraphQL field errors. stderr is not a protocol.
        let text = std::str::from_utf8(stdout)
            .map_err(|_| GhError::Parse("invalid glab output".into()))?;
        let (headers, body) = text
            .split_once("\r\n\r\n")
            .or_else(|| text.split_once("\n\n"))
            .ok_or_else(|| {
                GhError::Network(format!("glab received no HTTP response from {}", self.host))
            })?;
        let status = headers
            .strip_prefix("HTTP/")
            .and_then(|s| s.lines().next()?.split_whitespace().nth(1)?.parse().ok())
            .ok_or_else(|| GhError::Parse("missing glab response status".into()))?;
        self.refused.answered(status);
        if status == 401 {
            return Err(GhError::GlabNotAuthenticated(self.host.clone()));
        }
        if status == 503 {
            return Err(unavailable(body.as_bytes()));
        }
        let header = |key: &str| {
            headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.trim())
        };
        check_status(status, |key| header(key)?.parse().ok())?;
        *self.rate.lock().unwrap() = budget(self.host.eq_ignore_ascii_case("gitlab.com"), header);
        response_body(status, body.as_bytes())
    }
}

impl GithubTransport for GlabTransport {
    fn request_budget(&self) -> Option<RateLimitInfo> {
        self.rate.lock().unwrap().clone()
    }

    fn graphql(&self, query: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
        self.graphql_with_ids(query, vars, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        let mut cmd = self.graphql_command(query, vars, ids)?;
        let output = crate::process::run_bounded(&mut cmd, TIMEOUT, MAX_BYTES, true)
            .map_err(|_| not_runnable())?
            .ok_or_else(|| GhError::Timeout("glab request exceeded 60s".into()))?;
        if output.stdout.len() >= MAX_BYTES {
            return Err(GhError::Parse("glab response exceeds size limit".into()));
        }
        self.graphql_answer(&output.stdout)
    }

    /// The reader's follow-up read: the same request, its answer kept only
    /// up to `max_bytes` (and glab's status and headers); `Ok(None)` when it
    /// was longer.
    fn graphql_bounded(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Option<Value>, GhError> {
        let cap = max_bytes.min(MAX_BYTES);
        let limit = cap + REST_HEADER_BYTES + 1;
        let mut cmd = self.graphql_command(query, vars, &[])?;
        let output = crate::process::run_bounded(&mut cmd, TIMEOUT, limit, true)
            .map_err(|_| not_runnable())?
            .ok_or_else(|| GhError::Timeout("glab request exceeded 60s".into()))?;
        // The allowance is for glab's status and headers: the answer itself
        // is held to the ceiling, as over HTTPS.
        if output.stdout.len() >= limit
            || split_included(&output.stdout).is_some_and(|(_, _, body)| body.len() > cap)
        {
            return Ok(None);
        }
        self.graphql_answer(&output.stdout).map(Some)
    }

    fn rest_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        check_rest_path(path)?;
        let cap = max_bytes.min(MAX_BYTES);
        let mut cmd = self.rest_command(&rest_target(path, query), accept)?;
        // Room for the status line and headers above the body's ceiling.
        let limit = cap + REST_HEADER_BYTES + 1;
        let output = crate::process::run_bounded(&mut cmd, TIMEOUT, limit, true)
            .map_err(|_| not_runnable())?
            .ok_or_else(|| GhError::Timeout("glab request exceeded 60s".into()))?;
        // glab --include writes the status line and headers before the body,
        // also when it exits 1 for an HTTP error.
        let (status, headers, body) = split_included(&output.stdout).ok_or_else(|| {
            GhError::Network(format!("glab received no HTTP response from {}", self.host))
        })?;
        self.refused.answered(status);
        if status == 401 {
            return Err(GhError::GlabNotAuthenticated(self.host.clone()));
        }
        let header = |k: &str| {
            headers
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        check_rest_status(status, |k| header(k)?.parse().ok())?;
        *self.rate.lock().unwrap() = budget(self.host.eq_ignore_ascii_case("gitlab.com"), header);
        let body = if output.stdout.len() >= limit {
            TextBody::TooLarge
        } else {
            TextBody::decode(body.to_vec(), cap)
        };
        let headers = headers
            .into_iter()
            .filter(|(k, _)| kept_header(k))
            .collect();
        Ok((body, headers))
    }

    /// glab follows redirects with its credential, so this read goes
    /// through a [`guard`] that opens to the signed-in host alone. A user's
    /// own proxy is not replaced: then nothing is asked.
    fn rest_bytes(
        &self,
        path: &str,
        accept: &str,
        max_bytes: usize,
        within: Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        check_rest_path(path)?;
        let unreadable = || GhError::Parse("this sign-in cannot read uploads".into());
        if self.unguarded.load(Ordering::Relaxed)
            || !guard::possible(&self.host, |key| std::env::var_os(key))
        {
            return Err(unreadable());
        }
        let within = within.min(TIMEOUT);
        let cap = max_bytes.min(MAX_BYTES);
        let limit = cap + REST_HEADER_BYTES + 1;
        let mut cmd = self.rest_command(path, accept)?;
        let guard = guard::Guard::open(&self.host, within, self.dial).map_err(|_| unreadable())?;
        guard.shield(&mut cmd);
        let output = crate::process::run_bounded(&mut cmd, within, limit, true);
        let (passed, refused) = (guard.passed(), guard.refused());
        drop(guard);
        let output = output
            .map_err(|_| not_runnable())?
            .ok_or_else(|| GhError::Timeout(UPLOAD_TIMEOUT.into()))?;
        if refused {
            return Err(unreadable());
        }
        let (status, headers, body) = split_included(&output.stdout)
            .ok_or_else(|| GhError::Network("GitLab request failed".into()))?;
        if !passed {
            // This glab does not go through a proxy it is given.
            self.unguarded.store(true, Ordering::Relaxed);
            return Err(unreadable());
        }
        check_rest_status(status, |k| {
            let (_, value) = headers.iter().find(|(name, _)| name == k)?;
            value.parse().ok()
        })?;
        Ok((output.stdout.len() < limit && body.len() <= cap).then(|| body.to_vec()))
    }
}

/// Status lines and headers glab prints above a REST body.
const REST_HEADER_BYTES: usize = 64 * 1024;

/// The reader's REST reads are GETs under `projects/`: nothing else is
/// ever asked, and no path can climb out of the API root.
fn check_rest_path(path: &str) -> Result<(), GhError> {
    let ok = path.starts_with("projects/")
        && !path.contains("..")
        && !path.contains('?')
        && !path.contains('#')
        && path.bytes().all(|b| b.is_ascii_graphic());
    if ok {
        Ok(())
    } else {
        Err(GhError::Network("Expected a read-only GitLab path".into()))
    }
}

/// `path?query`, each query value percent-encoded.
fn rest_target(path: &str, query: &[(&str, &str)]) -> String {
    let mut target = path.to_owned();
    for (i, (k, v)) in query.iter().enumerate() {
        target.push(if i == 0 { '?' } else { '&' });
        target.push_str(&encode(k));
        target.push('=');
        target.push_str(&encode(v));
    }
    target
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The headers the reader reads: paging and the request budget.
fn kept_header(name: &str) -> bool {
    name.starts_with("x-")
        || name.starts_with("ratelimit-")
        || name == "retry-after"
        || name == "content-type"
}

/// Split glab's `--include` output into status, lower-cased headers and body.
fn split_included(out: &[u8]) -> Option<(u16, Headers, &[u8])> {
    let (end, gap) = [&b"\r\n\r\n"[..], &b"\n\n"[..]]
        .iter()
        .filter_map(|sep| {
            out.windows(sep.len())
                .position(|w| w == *sep)
                .map(|at| (at, sep.len()))
        })
        .min_by_key(|(at, _)| *at)?;
    let head = std::str::from_utf8(&out[..end]).ok()?;
    let mut lines = head.lines();
    let status = lines
        .next()?
        .strip_prefix("HTTP/")?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    Some((status, headers, &out[end + gap..]))
}

fn check_rest_status(status: u16, header: impl Fn(&str) -> Option<u64>) -> Result<(), GhError> {
    match status {
        200..=299 => Ok(()),
        _ => check_status(status, header).and(Err(http_error(status))),
    }
}

fn budget<'a>(gitlab_com: bool, header: impl Fn(&str) -> Option<&'a str>) -> Option<RateLimitInfo> {
    let limit = header("ratelimit-limit")?.parse().ok()?;
    let remaining = header("ratelimit-remaining")?.parse().ok()?;
    let reset = chrono::DateTime::from_timestamp(header("ratelimit-reset")?.parse().ok()?, 0)?;
    if limit == 0 || remaining > limit {
        return None;
    }
    // GitLab.com publishes per-minute API throttles. Self-managed instances
    // choose their own period; do not infer it from seconds left until reset.
    let minute = gitlab_com
        || header("ratelimit-policy").is_some_and(|p| p.split(';').any(|s| s.trim() == "w=60"));
    Some(RateLimitInfo {
        limit,
        remaining,
        cost: 1,
        reset_at: reset.to_rfc3339(),
        request_window: Some(if minute {
            RequestWindow::Minute
        } else {
            RequestWindow::ServerDefined
        }),
    })
}

fn check_status(status: u16, header: impl Fn(&str) -> Option<u64>) -> Result<(), GhError> {
    match status {
        200..=299 | 400 | 422 => Ok(()),
        401 => Err(GhError::GitlabNotAuthenticated),
        429 => Err(GhError::ProviderRateLimited {
            provider: "GitLab",
            reset_epoch: header("ratelimit-reset"),
            retry_after_secs: header("retry-after"),
        }),
        _ => Err(http_error(status)),
    }
}

/// A GraphQL 503: GitLab's time limit when its error says so, any other
/// 503 the plain status. Either way the provider may ask once for less
/// (`gitlab::refused`).
fn unavailable(body: &[u8]) -> GhError {
    let timed_out = serde_json::from_slice::<Value>(body).is_ok_and(|v| {
        v["errors"].as_array().is_some_and(|errors| {
            errors.iter().any(|e| {
                e["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with(TIMED_OUT))
            })
        })
    });
    if timed_out {
        GhError::Http {
            status: 503,
            message: GAVE_UP.into(),
        }
    } else {
        http_error(503)
    }
}

fn http_error(status: u16) -> GhError {
    GhError::Http {
        status,
        message: format!("GitLab refused the request (HTTP {status})"),
    }
}

fn response_body(status: u16, body: &[u8]) -> Result<Value, GhError> {
    let parsed = serde_json::from_slice::<Value>(body);
    if matches!(status, 400 | 422)
        && !parsed
            .as_ref()
            .is_ok_and(|v| v["errors"].as_array().is_some_and(|errs| !errs.is_empty()))
    {
        return Err(http_error(status));
    }
    parsed.map_err(|_| GhError::Parse("invalid GitLab response JSON".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn graphql_keeps_field_errors_and_the_server_status_distinct() {
        let body = serde_json::json!({"data": {"project": null}, "errors": [{
            "message": "Unknown field", "path": ["project", "stack"],
            "extensions": {"code": "undefinedField", "fieldName": "stack"}
        }]});
        for status in [200, 400, 503] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let transport =
                HttpTransport::new(&listener.local_addr().unwrap().to_string(), None, "test")
                    .unwrap();
            let reply = body.to_string();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                }
                let len = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .unwrap()
                    .1
                    .trim()
                    .parse()
                    .unwrap();
                reader.read_exact(&mut vec![0; len]).unwrap();
                assert!(headers.starts_with("POST /api/graphql HTTP/"));
                assert!(!headers.to_lowercase().contains("authorization:"));
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
            });
            let response = transport.graphql("query { metadata { version } }", &[]);
            if status == 503 {
                assert!(matches!(response, Err(GhError::Http { status: 503, .. })));
            } else {
                assert_eq!(response.unwrap(), body);
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn rest_reads_are_gets_under_projects_with_each_value_encoded() {
        assert!(check_rest_path("projects/a%2Fb/merge_requests/7/raw_diffs").is_ok());
        for path in [
            "user",
            "projects/../user",
            "projects/a?x=1",
            "projects/a#b",
            "projects/a b",
            "graphql",
        ] {
            assert!(check_rest_path(path).is_err(), "{path}");
        }
        assert_eq!(
            rest_target(
                "projects/x/diffs",
                &[("per_page", "100"), ("page", "2&x=y")]
            ),
            "projects/x/diffs?per_page=100&page=2%26x%3Dy"
        );
    }

    #[test]
    fn glab_output_splits_into_status_headers_and_body() {
        let out = b"HTTP/2.0 200 OK\r\nX-Next-Page: 2\r\nContent-Type: text/plain\r\n\r\ndiff --git a/x b/x\n\nkept";
        let (status, headers, body) = split_included(out).unwrap();
        assert_eq!(status, 200);
        assert!(headers.contains(&("x-next-page".into(), "2".into())));
        assert_eq!(body, b"diff --git a/x b/x\n\nkept");
        let (status, _, body) = split_included(b"HTTP/2.0 404 Not Found\nA: b\n\n{}").unwrap();
        assert_eq!((status, body), (404, &b"{}"[..]));
        assert!(split_included(b"no response").is_none());
    }

    #[test]
    fn a_rest_refusal_is_an_http_error_even_where_graphql_reads_a_body() {
        let none = |_: &str| None;
        assert!(check_rest_status(200, none).is_ok());
        for status in [400, 404, 422, 500] {
            assert!(
                matches!(check_rest_status(status, none), Err(GhError::Http { status: s, .. }) if s == status),
                "{status}"
            );
        }
        assert!(matches!(
            check_rest_status(401, none),
            Err(GhError::GitlabNotAuthenticated)
        ));
    }

    /// One local response to a REST GET; returns the request line and
    /// headers the server saw.
    fn serve_rest(
        reply: String,
        headers: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let seen = read_request(&socket);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            seen
        });
        (host, server)
    }

    /// A host on a port: glab is given its name, never `name:port`. glab
    /// refuses a `--hostname` with a port in `auth status`'s lookup and in
    /// `api` (it validates the name before reading anything), and files the
    /// login for such a host under its name, with the port in its API host.
    /// Before, every request to such a host failed as "no HTTP response".
    /// The error a 401 carries still names the whole host, port included.
    #[cfg(unix)]
    #[test]
    fn glab_is_given_a_hosts_name_without_its_port() {
        let reply = "HTTP/2.0 200 OK\r\n\r\n{\"data\":{}}";
        let (_, dir) = fake_glab("port", reply.as_bytes());
        let script = dir.join("glab");
        let transport = GlabTransport::new("gitlab.example:8443")
            .unwrap()
            .with_program(&script);
        let hostname = |args: &str| {
            let args: Vec<&str> = args.lines().collect();
            let at = args.iter().position(|a| *a == "--hostname").unwrap();
            assert!(!args.iter().any(|a| a.contains(":8443")), "{args:?}");
            args[at + 1].to_owned()
        };
        let read = || std::fs::read_to_string(dir.join("args")).unwrap();
        transport.graphql("query { x }", &[]).unwrap();
        assert_eq!(hostname(&read()), "gitlab.example");
        transport
            .rest_text("projects/a%2Fb", &[], "text/plain", 64)
            .unwrap();
        assert_eq!(hostname(&read()), "gitlab.example");
        write_script(
            &script,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}/calls'\n\
                 [ \"$1\" = config ] && echo gitlab.example:8443\nexit 0\n",
                dir.display()
            ),
            0o755,
        );
        assert_eq!(transport.login(), GlabLogin::SignedIn);
        assert_eq!(
            std::fs::read_to_string(dir.join("calls")).unwrap(),
            "auth\nstatus\n--hostname\ngitlab.example\n\
             config\nget\napi_host\n--host\ngitlab.example\n"
        );
        std::fs::write(dir.join("out"), "HTTP/2.0 401 Unauthorized\r\n\r\n{}").unwrap();
        write_script(
            &script,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}/args'\ncat '{0}/out'\n",
                dir.display()
            ),
            0o755,
        );
        assert_eq!(
            transport.graphql("query { x }", &[]).unwrap_err(),
            GhError::GlabNotAuthenticated("gitlab.example:8443".into())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// glab files a login under a host's name, so a login for the name on
    /// another port (another GitLab on the same name) passes `auth status`
    /// and sends elsewhere. For a host on a port the sign-in check also reads
    /// the login's API host, and anything but this host and port is not a
    /// sign-in to it. A host without a port asks nothing more.
    #[cfg(unix)]
    #[test]
    fn a_glab_login_for_another_port_is_not_a_sign_in_to_this_one() {
        let (_, dir) = fake_glab("api-host", b"");
        let script = dir.join("glab");
        let answer = |api_host: &str, wait: bool| {
            write_script(
                &script,
                &format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}/calls'\n\
                     [ \"$1\" = config ] || exit 0\n{}printf '%s' '{api_host}'\n",
                    dir.display(),
                    if wait { "sleep 5\n" } else { "" }
                ),
                0o755,
            );
            let _ = std::fs::remove_file(dir.join("calls"));
        };
        let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        let port = |host: &str| {
            GlabTransport::with_lookup(host, Some(script.clone()), Duration::from_millis(1500))
                .unwrap()
        };
        let on_port = port("gitlab.example:8443");
        for (api_host, expected) in [
            ("gitlab.example:8443\n", GlabLogin::SignedIn),
            ("https://GitLab.example:8443/", GlabLogin::SignedIn),
            ("http://gitlab.example:8443", GlabLogin::SignedIn),
            // The default port's instance, another port, a path, unset.
            ("gitlab.example", GlabLogin::SignedOut),
            ("gitlab.example:443", GlabLogin::SignedOut),
            ("gitlab.example:9443", GlabLogin::SignedOut),
            ("gitlab.example:8443/gitlab", GlabLogin::SignedOut),
            ("", GlabLogin::SignedOut),
        ] {
            answer(api_host, false);
            assert_eq!(on_port.login(), expected, "{api_host:?}");
            assert_eq!(
                calls(),
                "auth\nstatus\n--hostname\ngitlab.example\n\
                 config\nget\napi_host\n--host\ngitlab.example\n",
                "{api_host:?}"
            );
        }
        // The read is bounded like the status check.
        answer("gitlab.example:8443", true);
        assert_eq!(on_port.login(), GlabLogin::NoAnswer);
        // No port: the status check alone, as before.
        answer("elsewhere.example:1", false);
        assert_eq!(port("gitlab.example").login(), GlabLogin::SignedIn);
        assert_eq!(calls(), "auth\nstatus\n--hostname\ngitlab.example\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A GitLab host is a DNS name or IPv4 address with an optional port. An
    /// IPv6 literal is refused before any transport exists, so glab is
    /// never given the part before its first colon as a name.
    #[test]
    fn an_ipv6_host_is_refused_before_glab_sees_it() {
        for host in ["[::1]:8443", "[::1]", "::1", "fe80::1"] {
            assert!(check_host(host).is_err(), "{host}");
            assert!(GlabTransport::new(host).is_err(), "{host}");
        }
        for host in ["gitlab.example", "gitlab.example:8443", "127.0.0.1:9"] {
            assert!(check_host(host).is_ok(), "{host}");
        }
    }

    /// A 401 to a request through glab is remembered for the wording, by
    /// GraphQL and REST alike, and the next answer GitLab gives replaces it:
    /// a later answer as nobody never inherits it.
    #[cfg(unix)]
    #[test]
    fn a_401_through_glab_is_remembered_until_gitlab_answers_again() {
        let (transport, dir) = fake_glab("refused", b"HTTP/2.0 401 Unauthorized\r\n\r\n{}");
        let refused = transport.refusals();
        let answer = |out: &str| std::fs::write(dir.join("out"), out).unwrap();
        assert!(!refused.seen(), "a new transport starts clear");
        assert_eq!(
            transport.graphql("query { x }", &[]).unwrap_err(),
            GhError::GlabNotAuthenticated("gitlab.example".into())
        );
        assert!(refused.seen(), "GraphQL 401");
        answer("HTTP/2.0 200 OK\r\n\r\n{\"data\":{\"currentUser\":null}}");
        transport.graphql("query { x }", &[]).unwrap();
        assert!(!refused.seen(), "GitLab answered again");
        answer("HTTP/2.0 401 Unauthorized\r\n\r\n{}");
        assert_eq!(
            transport
                .rest_text("projects/a%2Fb", &[], "text/plain", 64)
                .unwrap_err(),
            GhError::GlabNotAuthenticated("gitlab.example".into())
        );
        assert!(refused.seen(), "REST 401");
        answer("HTTP/2.0 200 OK\r\n\r\ntext");
        transport
            .rest_text("projects/a%2Fb", &[], "text/plain", 64)
            .unwrap();
        assert!(!refused.seen(), "REST answered again");
        // Another status GitLab refuses with is not glab's sign-in.
        answer("HTTP/2.0 403 Forbidden\r\n\r\n{}");
        let _ = transport.graphql("query { x }", &[]);
        assert!(!refused.seen(), "403");
        // The provider's copy and the connect's copy are one flag.
        answer("HTTP/2.0 401 Unauthorized\r\n\r\n{}");
        let provider = transport.into_provider();
        use crate::provider::Provider;
        assert!(provider.viewer_login(false).is_err());
        assert!(refused.seen(), "through the provider");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every path that reports glab signed out because GitLab answered as
    /// nobody (a null user or a null personal scope) keeps "glab isn't
    /// signed in", even right after a 401; only a 401 says the host
    /// didn't accept glab's sign-in. The empty-login paths send nothing:
    /// with glab, a login only exists after the viewer read's own answer.
    #[cfg(all(unix, feature = "providers"))]
    #[test]
    fn glab_answered_as_nobody_keeps_glab_isnt_signed_in_on_every_path() {
        use crate::board::{BoardScope, Mode, PageSize};
        use crate::gitlab::{terminal_message, SignInFacts, SignInMode};
        use crate::provider::Provider;
        let (transport, dir) = fake_glab("nobody", b"");
        let answer = |out: &str| std::fs::write(dir.join("out"), out).unwrap();
        let refused = transport.refusals();
        let provider = transport.into_provider();
        let worded = |error: &GhError, mode| {
            let facts = SignInFacts {
                host: "gitlab.example".into(),
                mode,
                notes: SignInNotes {
                    glab_refused: refused.clone(),
                    ..SignInNotes::default()
                },
            };
            terminal_message(error, crate::provider::GITLAB_NAME, Some(&facts))
        };
        let unauthorized = "HTTP/2.0 401 Unauthorized\r\n\r\n{}";
        let metadata = "\"metadata\":{\"version\":\"18.0.0\",\"enterprise\":false}";
        let nobody = |data: &str| format!("HTTP/2.0 200 OK\r\n\r\n{{\"data\":{{{data}}}}}");
        let all = BoardScope::AllRepositories;
        let since = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        // Each path after a 401 to the request before it.
        type Path<'a> = (&'a str, String, Box<dyn Fn() -> GhError + 'a>);
        let paths: Vec<Path<'_>> = vec![
            (
                "viewer read",
                nobody(&format!("\"currentUser\":null,{metadata}")),
                Box::new(|| provider.viewer_login(false).unwrap_err()),
            ),
            (
                "personal-scope page",
                nobody(&format!("\"scope\":null,{metadata}")),
                Box::new(|| {
                    provider
                        .fetch_view(
                            Mode::Authored,
                            &all,
                            "me",
                            &Default::default(),
                            &Default::default(),
                            Default::default(),
                            PageSize::Full,
                        )
                        .unwrap_err()
                }),
            ),
            (
                "project discovery",
                nobody("\"currentUser\":null"),
                Box::new(|| provider.discover_repos().unwrap_err()),
            ),
            (
                "personal report",
                nobody("\"scope\":null"),
                Box::new(|| provider.fetch_report(&all, "me", since).unwrap_err()),
            ),
        ];
        for (path, body, run) in &paths {
            answer(unauthorized);
            let _ = provider.viewer_login(false);
            assert!(refused.seen(), "{path}: the 401 before it");
            answer(body);
            let error = run();
            assert_eq!(
                error,
                GhError::GlabNotAuthenticated("gitlab.example".into()),
                "{path}"
            );
            assert!(!refused.seen(), "{path}");
            for mode in [SignInMode::Glab, SignInMode::Automatic] {
                let line = worded(&error, mode);
                assert!(
                    line.starts_with("glab isn't signed in to gitlab.example."),
                    "{path}: {line}"
                );
            }
        }
        // No request at all: a fresh connect's flag is clear.
        let (fresh, fresh_dir) = fake_glab("nobody-fresh", b"");
        let fresh_refused = fresh.refusals();
        let fresh = fresh.into_provider();
        for (path, error) in [
            (
                "empty login, page",
                fresh
                    .fetch_view(
                        Mode::Authored,
                        &all,
                        "",
                        &Default::default(),
                        &Default::default(),
                        Default::default(),
                        PageSize::Full,
                    )
                    .unwrap_err(),
            ),
            (
                "empty login, report",
                fresh.fetch_report(&all, "", since).unwrap_err(),
            ),
        ] {
            assert_eq!(
                error,
                GhError::GlabNotAuthenticated("gitlab.example".into()),
                "{path}"
            );
            assert!(!fresh_refused.seen(), "{path}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fresh_dir);
    }

    /// Writes an executable stand-in through a child process and waits for
    /// it. Written by this process, the file would be open for writing for
    /// a moment, and a child that another test starts in that moment keeps
    /// it open until its own exec. Starting the script meanwhile fails on
    /// Linux with "Text file busy", which `login` reports as
    /// [`GlabLogin::CouldNotStart`].
    #[cfg(unix)]
    fn write_script(path: &Path, text: &str, mode: u32) {
        let mut writer = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod \"$2\" \"$1\"", "sh"])
            .arg(path)
            .arg(format!("{mode:o}"))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = writer.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        drop(stdin);
        assert!(writer.wait().unwrap().success(), "{}", path.display());
    }

    /// A stand-in for glab in its own directory: it writes its arguments
    /// to `args` and prints `out` (status line, headers, body) as glab's
    /// `--include` does.
    #[cfg(unix)]
    fn fake_glab(name: &str, out: &[u8]) -> (GlabTransport, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("prmarmot-glab-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("out"), out).unwrap();
        let script = dir.join("glab");
        write_script(
            &script,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}/args'\ncat '{0}/out'\n",
                dir.display()
            ),
            0o755,
        );
        let transport = GlabTransport::new("gitlab.example")
            .unwrap()
            .with_program(script);
        (transport, dir)
    }

    /// The sign-in check tells four cases apart: no glab, a glab that cannot
    /// be started, one that reports no login for the host, or one that
    /// reports a login.
    #[cfg(unix)]
    #[test]
    fn the_glab_check_tells_a_missing_glab_from_a_signed_out_one() {
        let absent = std::env::temp_dir()
            .join(format!("prmarmot-glab-{}-absent", std::process::id()))
            .join("glab");
        let missing = GlabTransport::new("gitlab.example")
            .unwrap()
            .with_program(absent);
        assert_eq!(missing.login(), GlabLogin::Missing);
        // Found, runnable by its mode, but it cannot start: the interpreter
        // it names is not there.
        let (broken, dir) = fake_glab("broken", b"");
        let script = dir.join("glab");
        write_script(
            &script,
            "#!/nonexistent/prmarmot-interpreter\nexit 0\n",
            0o755,
        );
        assert_eq!(broken.login(), GlabLogin::CouldNotStart);
        let _ = std::fs::remove_dir_all(dir);
        // Found by the lookup (it has an execute bit, for others) but this
        // user may not run it: starting it fails with a permission error,
        // which is "couldn't start", never "couldn't find".
        let root =
            std::env::temp_dir().join(format!("prmarmot-glab-{}-not-mine", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let theirs = stand_in(&root, "bin", "exit 0", 0o011);
        let path = std::env::join_paths([theirs.parent().unwrap()]).unwrap();
        assert_eq!(find_glab(Some(&path), &[]), Some(theirs.clone()));
        let refused = GlabTransport::new("gitlab.example")
            .unwrap()
            .with_program(theirs);
        assert_eq!(refused.login(), GlabLogin::CouldNotStart);
        let _ = std::fs::remove_dir_all(root);
        for (code, expected) in [(1, GlabLogin::SignedOut), (0, GlabLogin::SignedIn)] {
            let (transport, dir) = fake_glab(&format!("status-{code}"), b"");
            let script = dir.join("glab");
            write_script(
                &script,
                &format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}/args'\nexit {code}\n",
                    dir.display()
                ),
                0o755,
            );
            assert_eq!(transport.login(), expected, "exit {code}");
            assert_eq!(
                std::fs::read_to_string(dir.join("args")).unwrap(),
                "auth\nstatus\n--hostname\ngitlab.example\n"
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A stand-in `glab` in its own new directory under `root`: `body` is
    /// the script after the shebang; `mode` its permissions.
    #[cfg(unix)]
    fn stand_in(root: &Path, dir: &str, body: &str, mode: u32) -> PathBuf {
        let dir = root.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("glab");
        write_script(&script, &format!("#!/bin/sh\n{body}\n"), mode);
        script
    }

    /// glab is looked for as gh is: a runnable one on PATH wins; else the
    /// first runnable one at a standard install location (an app opened
    /// from the Dock has no Homebrew on its PATH); else none, and the
    /// sign-in check reads Missing without starting anything. The board's
    /// own requests run the same glab the check found, and a test's
    /// stand-in still wins.
    #[cfg(unix)]
    #[test]
    fn glab_is_found_on_path_then_at_a_standard_install_location() {
        let root =
            std::env::temp_dir().join(format!("prmarmot-glab-{}-lookup", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let on_path = stand_in(&root, "on-path", "exit 0", 0o755);
        let locked = stand_in(&root, "not-runnable", "exit 0", 0o644);
        let response = "HTTP/2.0 200 OK\r\nContent-Type: text/plain\r\n\r\ndiff";
        let installed = stand_in(
            &root,
            "homebrew",
            &format!(
                "printf '%s\\n' \"$@\" > '{}/args'\n[ \"$1\" = auth ] && exit 1\nprintf '{response}'",
                root.display()
            ),
            0o755,
        );
        let absent = root.join("absent/glab");
        let dirs = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
        let parent = |path: &Path| path.parent().unwrap().to_path_buf();

        // On PATH wins over a standard location; one that is not runnable
        // is passed over, as a shell would.
        let path = dirs(&[&parent(&locked), &parent(&on_path)]);
        assert_eq!(
            find_glab(Some(&path), std::slice::from_ref(&installed)),
            Some(on_path.clone())
        );
        // A relative PATH entry is never used: the command runs from "/".
        assert_eq!(find_glab(Some(&dirs(&[Path::new("on-path")])), &[]), None);
        // Not on PATH: the first standard location that has a runnable one.
        let fallbacks = [absent.clone(), locked.clone(), installed.clone()];
        assert_eq!(
            find_glab(Some(&dirs(&[&empty])), &fallbacks),
            Some(installed.clone())
        );
        assert_eq!(find_glab(None, &fallbacks), Some(installed.clone()));
        // In neither: none, so the check is Missing and a request is the
        // usual "could not run" error, with nothing started.
        assert_eq!(
            find_glab(Some(&dirs(&[&empty])), std::slice::from_ref(&absent)),
            None
        );
        let neither = GlabTransport::with_lookup("gitlab.example", None, CHECK_TIMEOUT).unwrap();
        assert_eq!(neither.login(), GlabLogin::Missing);
        assert_eq!(
            neither.rest_text("projects/a%2Fb", &[], "text/plain", 64),
            Err(not_runnable())
        );

        // Found at a standard location, the check and the board's own
        // requests both run it.
        let found = find_glab(Some(&dirs(&[&empty])), &fallbacks);
        let glab = GlabTransport::with_lookup("gitlab.example", found, CHECK_TIMEOUT).unwrap();
        assert_eq!(glab.login(), GlabLogin::SignedOut);
        let (body, _) = glab
            .rest_text("projects/a%2Fb", &[], "text/plain", 64)
            .unwrap();
        assert_eq!(body, TextBody::Complete("diff".into()));
        assert!(std::fs::read_to_string(root.join("args"))
            .unwrap()
            .starts_with("api\n"));
        // A test's stand-in still wins over what was found.
        let pointed = glab.with_program(on_path.clone());
        assert_eq!(pointed.program, Some(on_path));
        assert_eq!(pointed.login(), GlabLogin::SignedIn);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A glab that does not answer in time is neither signed in nor signed
    /// out: the check says it did not answer, and stops it.
    #[cfg(unix)]
    #[test]
    fn a_glab_that_does_not_answer_in_time_is_not_called_signed_out() {
        let root =
            std::env::temp_dir().join(format!("prmarmot-glab-{}-silent", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let silent = stand_in(&root, "silent", "sleep 5\nexit 1", 0o755);
        let glab =
            GlabTransport::with_lookup("gitlab.example", Some(silent), Duration::from_millis(300))
                .unwrap();
        // Stopped at the wait, not after its five seconds: the check
        // returns no answer rather than the exit status it would give.
        assert_eq!(glab.login(), GlabLogin::NoAnswer);
        assert_eq!(CHECK_TIMEOUT, Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(root);
    }

    /// gitlab.com's answer when a GraphQL query ran past its limit, written
    /// by hand from the shape it sends: HTTP 503 and one error.
    const TIMED_OUT_BODY: &str = r#"{"errors":[{"message":"Request timed out. Please try a less complex query or a smaller set of records."}]}"#;

    /// The sentence every front end shows for a provider that did not
    /// finish a request, in GitLab's name.
    fn did_not_finish() -> String {
        GhError::GraphqlErrors(vec!["timeout".into()])
            .stream_message_for(crate::provider::GITLAB_NAME)
    }

    /// One whole HTTP request off `socket`: the request line and headers,
    /// then `Content-Length` bytes of body. A fixture must read all of it
    /// before it answers and closes: closing with a body still unread can
    /// reset the connection, and the client then sees a network failure
    /// instead of the answer (one run in about sixteen, on 2026-12-11).
    fn read_request(socket: &std::net::TcpStream) -> String {
        let mut reader = BufReader::new(socket);
        let mut seen = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
            seen.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        seen.push_str(&String::from_utf8_lossy(&body));
        seen
    }

    /// GitLab's time limit through glab reads as the sentence every front
    /// end shows for a provider that did not finish a request; any other
    /// 503 keeps its plain status.
    #[cfg(unix)]
    #[test]
    fn glab_words_gitlabs_time_limit_as_a_request_it_did_not_finish() {
        let shared = did_not_finish();
        let timed_out = format!("HTTP/2.0 503 Service Unavailable\r\nContent-Type: application/json\r\n\r\n{TIMED_OUT_BODY}");
        let (glab, dir) = fake_glab("timed-out", timed_out.as_bytes());
        let error = glab.graphql("query { x }", &[]).unwrap_err();
        assert!(matches!(error, GhError::Http { status: 503, .. }));
        assert_eq!(error.message_for(crate::provider::GITLAB_NAME), shared);
        let _ = std::fs::remove_dir_all(&dir);

        let busy = "HTTP/2.0 503 Service Unavailable\r\n\r\n<html>maintenance</html>";
        let (glab, dir) = fake_glab("busy", busy.as_bytes());
        let error = glab.graphql("query { x }", &[]).unwrap_err();
        assert_eq!(error.to_string(), "GitLab refused the request (HTTP 503)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same over HTTPS, against a local server that reads the whole
    /// POST before it answers.
    #[test]
    fn https_words_gitlabs_time_limit_as_a_request_it_did_not_finish() {
        let shared = did_not_finish();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let transport =
            HttpTransport::new(&listener.local_addr().unwrap().to_string(), None, "test").unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            assert!(read_request(&socket).starts_with("POST /api/graphql "));
            write!(socket, "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TIMED_OUT_BODY}", TIMED_OUT_BODY.len()).unwrap();
        });
        let error = transport.graphql("query { x }", &[]).unwrap_err();
        server.join().unwrap();
        assert!(
            matches!(error, GhError::Http { status: 503, .. }),
            "{error:?}"
        );
        assert_eq!(error.message_for(crate::provider::GITLAB_NAME), shared);
    }

    /// glab's bounded GraphQL read without a live call: the read-only query
    /// and its variables go to `glab api graphql --include` for the host; an
    /// answer within the ceiling is kept, a longer one is not (`None`), a
    /// 401 is glab's signed-out error, and a mutation never runs glab.
    #[cfg(unix)]
    #[test]
    fn glab_graphql_bounded_keeps_an_answer_within_its_ceiling() {
        let body = r#"{"data":{"project":null}}"#;
        let ok = format!("HTTP/2.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}");
        let (glab, dir) = fake_glab("fits", ok.as_bytes());
        let kept = glab
            .graphql_bounded(
                "query($p: ID!) { project(fullPath: $p) { id } }",
                &[("p", "a/b")],
                body.len(),
            )
            .unwrap();
        assert_eq!(kept, Some(serde_json::json!({"data": {"project": null}})));
        let args = std::fs::read_to_string(dir.join("args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "api",
                "graphql",
                "--hostname",
                "gitlab.example",
                "--include",
                "-f",
                "query=query($p: ID!) { project(fullPath: $p) { id } }",
                "-f",
                "p=a/b"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);

        // Longer than the ceiling and the headers' allowance: none of it.
        let long = format!(
            "HTTP/2.0 200 OK\r\n\r\n{{\"data\":{{\"x\":\"{}\"}}}}",
            "a".repeat(REST_HEADER_BYTES + 200)
        );
        let (glab, dir) = fake_glab("long", long.as_bytes());
        assert_eq!(glab.graphql_bounded("query { x }", &[], 100).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);

        // Over the ceiling by less than the headers' allowance: still none
        // of it, the same answer HTTPS gives.
        let over = format!(
            "HTTP/2.0 200 OK\r\n\r\n{{\"data\":{{\"x\":\"{}\"}}}}",
            "a".repeat(120)
        );
        let (glab, dir) = fake_glab("over", over.as_bytes());
        assert_eq!(glab.graphql_bounded("query { x }", &[], 100).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);

        let (glab, dir) = fake_glab("signed-out", b"HTTP/2.0 401 Unauthorized\r\n\r\n{}");
        assert!(matches!(
            glab.graphql_bounded("query { x }", &[], 1024),
            Err(GhError::GlabNotAuthenticated(host)) if host == "gitlab.example"
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let (glab, dir) = fake_glab("mutation", ok.as_bytes());
        assert!(glab.graphql_bounded("mutation { x }", &[], 1024).is_err());
        assert!(!dir.join("args").exists(), "glab never ran");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One GraphQL POST answered with `reply`; the request line, headers
    /// and body come back from the thread.
    fn serve_post(reply: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut seen = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                seen.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            std::io::Read::read_exact(&mut reader, &mut body).unwrap();
            seen.push_str(&String::from_utf8(body).unwrap());
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            seen
        });
        (host, server)
    }

    /// The reader's follow-up GraphQL read keeps an answer within its
    /// ceiling and keeps nothing of a longer one; a mutation is never sent.
    #[test]
    fn http_graphql_bounded_keeps_an_answer_within_its_ceiling() {
        let answer = r#"{"data":{"project":null}}"#;
        let (host, server) = serve_post(answer.into());
        let transport = HttpTransport::new(&host, Some("secret".into()), "test").unwrap();
        let kept = transport
            .graphql_bounded("query { project { id } }", &[], answer.len())
            .unwrap();
        assert_eq!(kept, Some(serde_json::json!({"data": {"project": null}})));
        let seen = server.join().unwrap();
        assert!(seen.starts_with("POST /api/graphql "));
        assert!(
            seen.contains("Bearer secret") && seen.ends_with(r#""variables":{}}"#),
            "{seen}"
        );
        let (host, server) = serve_post(answer.into());
        let transport = HttpTransport::new(&host, Some("secret".into()), "test").unwrap();
        let kept = transport
            .graphql_bounded("query { project { id } }", &[], answer.len() - 1)
            .unwrap();
        assert_eq!(kept, None);
        server.join().unwrap();
        assert!(transport
            .graphql_bounded("mutation { x }", &[], 1024)
            .is_err());
    }

    #[test]
    fn http_rest_text_gets_the_v4_path_with_the_token_and_keeps_paging_headers() {
        let (host, server) = serve_rest("diff --git a/x b/x\n".into(), "X-Next-Page: 3\r\n");
        let transport = HttpTransport::new(&host, Some("secret".into()), "test").unwrap();
        let (body, headers) = transport
            .rest_text(
                "projects/a%2Fb/merge_requests/7/raw_diffs",
                &[("page", "2")],
                "text/plain",
                1024,
            )
            .unwrap();
        assert_eq!(body, TextBody::Complete("diff --git a/x b/x\n".into()));
        assert!(headers.contains(&("x-next-page".into(), "3".into())));
        let seen = server.join().unwrap().to_lowercase();
        assert!(
            seen.starts_with(
                "get /api/v4/projects/a%2fb/merge_requests/7/raw_diffs?page=2 http/1.1"
            ),
            "{seen}"
        );
        assert!(seen.contains("accept: text/plain"));
        assert!(seen.contains("authorization: bearer secret"));
    }

    #[test]
    fn http_rest_text_over_the_ceiling_keeps_nothing() {
        let (host, server) = serve_rest("x".repeat(2048), "");
        let transport = HttpTransport::new(&host, None, "test").unwrap();
        let (body, _) = transport
            .rest_text(
                "projects/a%2Fb/merge_requests/7/raw_diffs",
                &[],
                "text/plain",
                1024,
            )
            .unwrap();
        assert_eq!(body, TextBody::TooLarge);
        assert!(!server
            .join()
            .unwrap()
            .to_lowercase()
            .contains("authorization:"));
    }

    /// An upload comes back byte for byte, from the API host with the token,
    /// within its ceiling and its time.
    #[test]
    fn http_rest_bytes_keeps_a_file_as_it_is() {
        let path = "projects/42/uploads/0123456789abcdef0123456789abcdef/a%20b.png";
        let file: Vec<u8> = (0..=255).cycle().take(1024).collect();
        let within = Duration::from_secs(5);
        for (max, want) in [(1024, Some(file.clone())), (1023, None)] {
            let (host, server) = serve_once("200 OK", "", file.clone());
            let transport = HttpTransport::new(&host, Some("secret".into()), "test").unwrap();
            assert_eq!(transport.rest_bytes(path, "*/*", max, within), Ok(want));
            let seen = server.join().unwrap();
            assert!(
                seen.starts_with(&format!("GET /api/v4/{path} HTTP/1.1")),
                "{seen}"
            );
            assert!(seen.to_lowercase().contains("authorization: bearer secret"));
            assert!(transport.request_budget().is_none());
        }
        let transport = HttpTransport::new("127.0.0.1:9", None, "test").unwrap();
        for bad in ["user", "projects/../user", "projects/42/uploads/a?b"] {
            assert!(
                transport.rest_bytes(bad, "*/*", 9, within).is_err(),
                "{bad}"
            );
        }
    }

    /// A redirect is a refusal: nothing goes to the address it names.
    #[test]
    fn http_rest_bytes_follows_no_redirect() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let location = format!(
            "Location: http://{}/a.png\r\n",
            elsewhere.local_addr().unwrap()
        );
        for status in ["302 Found", "307 Temporary Redirect"] {
            let (host, server) = serve_once(status, &location, Vec::new());
            let transport = HttpTransport::new(&host, Some("secret".into()), "test").unwrap();
            let error = transport
                .rest_bytes(
                    "projects/42/uploads/x/a.png",
                    "*/*",
                    9,
                    Duration::from_secs(5),
                )
                .unwrap_err();
            server.join().unwrap();
            assert!(matches!(error, GhError::Http { .. }), "{error:?}");
            assert!(!format!("{error:?}").contains("127.0.0.1"), "{error:?}");
            assert_eq!(
                elsewhere.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    /// glab's upload read goes through its guard, by its environment alone.
    /// One that answers without using it is not believed, nor asked again.
    #[cfg(unix)]
    #[test]
    fn glab_reads_an_upload_only_through_its_guard() {
        let (transport, dir) = fake_glab("uploads", b"HTTP/2.0 200 OK\r\n\r\nfile");
        write_script(
            &dir.join("glab"),
            &format!(
                "#!/bin/sh\nenv >> '{0}/env'\nprintf '%s\\n' \"$@\" >> '{0}/args'\ncat '{0}/out'\n",
                dir.display()
            ),
            0o755,
        );
        let path = "projects/42/uploads/x/a.png";
        for _ in 0..2 {
            let read = transport.rest_bytes(path, "*/*", 9, TIMEOUT);
            assert!(matches!(read, Err(GhError::Parse(_))), "{read:?}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("args")).unwrap(),
            format!(
                "api\n--hostname\ngitlab.example\n--method\nGET\n--include\n\
                 --header\nAccept: */*\n{path}\n"
            ),
            "asked once"
        );
        let env = std::fs::read_to_string(dir.join("env")).unwrap();
        let value = |key: &str| env.lines().find_map(|l| l.strip_prefix(&format!("{key}=")));
        let door = value("HTTPS_PROXY").unwrap();
        let port = door.strip_prefix("http://127.0.0.1:").unwrap();
        for key in ["https_proxy", "HTTP_PROXY", "http_proxy"] {
            assert_eq!(value(key), Some(door), "{key}");
        }
        for key in [
            "NO_PROXY",
            "no_proxy",
            "ALL_PROXY",
            "all_proxy",
            "REQUEST_METHOD",
        ] {
            assert_eq!(value(key), None, "{key}");
        }
        let address = ("127.0.0.1", port.parse::<u16>().unwrap());
        assert!(std::net::TcpStream::connect(address).is_err(), "gone");
        // The board's own reads have no guard.
        std::fs::remove_file(dir.join("env")).unwrap();
        transport.rest_text(path, &[], "text/plain", 64).unwrap();
        let env = std::fs::read_to_string(dir.join("env")).unwrap();
        assert!(!env.contains("PROXY=http://127.0.0.1:"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// KNOWN LIMIT, recorded as it is: glab follows a redirect to 127.0.0.1
    /// past its guard and sends the token there, because Go gives no
    /// loopback address to a proxy. If this fails, glab has changed: read
    /// [`guard`]'s limit again. CI has no glab, so run it by hand after a
    /// glab upgrade:
    ///
    /// `cargo test -p prmarmot-core --features http --lib known_limit_glab -- --ignored`
    ///
    /// It uses the installed glab, its own config directory, a made-up token
    /// and two local servers.
    #[cfg(unix)]
    #[test]
    #[ignore = "runs the installed glab against local servers"]
    fn known_limit_glab_follows_a_redirect_to_loopback_past_its_guard() {
        let (target, target_seen) = serve_once("200 OK", "", b"file".to_vec());
        let location = format!("Location: http://{target}/x.png\r\n");
        let (instance, instance_seen) = serve_once("302 Found", &location, Vec::new());
        let dir = std::env::temp_dir().join(format!("prmarmot-glab-{}-limit", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.yml");
        std::fs::write(
            &config,
            format!(
                "check_update: false\ntelemetry: false\nhost: gitlab.test\nhosts:\n    \
                 gitlab.test:\n        api_protocol: http\n        api_host: {instance}\n        \
                 token: made-up\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&config, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        let transport = GlabTransport::new("gitlab.test").unwrap();
        let mut cmd = transport
            .rest_command("projects/42/uploads/x/a.png", "*/*")
            .unwrap();
        cmd.env("GLAB_CONFIG_DIR", &dir).env("HOME", &dir);
        let guard = guard::Guard::open("gitlab.test", CHECK_TIMEOUT, guard::dial).unwrap();
        guard.shield(&mut cmd);
        let output = crate::process::run_bounded(&mut cmd, CHECK_TIMEOUT, 4096, true)
            .unwrap()
            .unwrap();
        assert!(output.stdout.ends_with(b"file"));
        assert!(!guard.passed() && !guard.refused(), "never seen");
        for seen in [instance_seen, target_seen] {
            let seen = seen.join().unwrap().to_lowercase();
            assert!(seen.contains("private-token: made-up"), "{seen}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A host glab would reach past its guard starts no glab at all.
    #[cfg(unix)]
    #[test]
    fn a_loopback_gitlab_reads_no_uploads_through_glab() {
        let (fake, dir) = fake_glab("uploads-loopback", b"HTTP/2.0 200 OK\r\n\r\nfile");
        let transport =
            GlabTransport::with_lookup("127.0.0.1:9", fake.program.clone(), CHECK_TIMEOUT).unwrap();
        let read = transport.rest_bytes("projects/42/uploads/x/a.png", "*/*", 9, TIMEOUT);
        assert!(matches!(read, Err(GhError::Parse(_))), "{read:?}");
        assert!(!dir.join("args").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Answers one request with `status`, `headers` and `body`; gives back
    /// what was asked.
    fn serve_once(
        status: &'static str,
        headers: &str,
        body: Vec<u8>,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let headers = headers.to_owned();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let seen = read_request(&socket);
            let head = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            // The reader may stop at its ceiling and close first.
            let _ = socket.write_all(head.as_bytes());
            let _ = socket.write_all(&body);
            seen
        });
        (host, server)
    }

    /// A glab request that cannot run says so in the same words in the
    /// app and the CLI, for a glab that is missing and one that cannot
    /// start, over GraphQL and REST alike. It stays a network error, so the
    /// CLI's exit code (by variant: a network error is the "GitHub, network
    /// or file" code) and the retry rules are what they were.
    #[cfg(unix)]
    #[test]
    fn a_glab_request_that_cannot_run_names_glab_and_how_to_check_it() {
        let expected = "Couldn't run glab, the GitLab CLI. Check that it's installed and that \
                        glab --version runs in your terminal.";
        let missing = GlabTransport::with_lookup("gitlab.example", None, CHECK_TIMEOUT).unwrap();
        let (broken, dir) = fake_glab("cannot-start", b"");
        let script = dir.join("glab");
        write_script(
            &script,
            "#!/nonexistent/prmarmot-interpreter\nexit 0\n",
            0o755,
        );
        for (case, transport) in [("missing", &missing), ("cannot start", &broken)] {
            let errors = [
                transport
                    .graphql("query { currentUser { username } }", &[])
                    .unwrap_err(),
                transport
                    .rest_text("projects/a%2Fb", &[], "text/plain", 64)
                    .unwrap_err(),
            ];
            for error in errors {
                assert_eq!(error, GhError::Network(expected.into()), "{case}");
                assert_eq!(error.message_for("GitLab"), expected, "{case}");
                assert_eq!(error.stream_message_for("GitLab"), expected, "{case}");
                assert!(!error.is_query_timeout() && error.is_transient(), "{case}");
                for word in ["PATH", "sign", "token", "Retry"] {
                    assert!(!expected.contains(word), "{word}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review: the PATH shapes a person's machine has. Homebrew's bin entries
    /// are symlinks; an earlier entry may hold a directory, a dangling link
    /// or a file without the execute bit; entries may end in a slash or be
    /// empty. The lookup takes the first runnable glab, as a shell would,
    /// and never one relative to the working directory.
    #[cfg(unix)]
    #[test]
    fn glab_lookup_on_the_path_shapes_a_machine_has() {
        let root =
            std::env::temp_dir().join(format!("prmarmot-glab-{}-shapes", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = stand_in(&root, "Cellar/glab/1.0/bin", "exit 0", 0o755);
        // A Homebrew-style symlink to it, found by the link's own path.
        let brew = root.join("brew/bin");
        std::fs::create_dir_all(&brew).unwrap();
        std::os::unix::fs::symlink(&real, brew.join("glab")).unwrap();
        // Earlier entries that hold something called glab that cannot run.
        let dangling = root.join("dangling");
        std::fs::create_dir_all(&dangling).unwrap();
        std::os::unix::fs::symlink(root.join("nowhere/glab"), dangling.join("glab")).unwrap();
        let directory = root.join("directory");
        std::fs::create_dir_all(directory.join("glab")).unwrap();
        let locked = stand_in(&root, "locked", "exit 0", 0o644);
        let locked = locked.parent().unwrap().to_path_buf();
        let path = std::env::join_paths([&dangling, &directory, &locked, &brew]).unwrap();
        assert_eq!(find_glab(Some(&path), &[]), Some(brew.join("glab")));
        // A trailing slash and an empty entry (which a shell reads as the
        // working directory) are both fine; the empty one is never used.
        let slashed = std::ffi::OsString::from(format!(":{}/:", brew.display()));
        assert_eq!(find_glab(Some(&slashed), &[]), Some(brew.join("glab")));
        assert_eq!(find_glab(Some(std::ffi::OsStr::new("::")), &[]), None);
        // A symlink at a standard install location counts too.
        let empty = std::ffi::OsString::new();
        assert_eq!(
            find_glab(Some(&empty), &[dangling.join("glab"), brew.join("glab")]),
            Some(brew.join("glab"))
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
