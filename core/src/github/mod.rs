//! GitHub access, behind traits so transport and token source are swappable:
//! the `gh` CLI subprocess, direct HTTP from this crate, or — on iOS — a
//! foreign implementation supplied by Swift over the FFI boundary.

pub mod access;
pub mod device_flow;
pub mod diff;
pub mod gh_cli;
#[cfg(feature = "http")]
pub mod http;
pub mod provider;
pub mod query;
pub mod rate_limit;
pub mod response;
pub mod review_threads;
pub mod states;
pub mod viewed_files;

use std::fmt;

/// Typed `gh` / GraphQL failure modes. Each maps to a specific UI state
/// (see the data-layer research doc §2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhError {
    /// `gh` binary not found on PATH.
    NotInstalled,
    /// `gh` present but not authenticated (or token expired).
    NotAuthenticated,
    /// Pushin rejected the supplied token, rather than refusing its scope.
    PushinTokenRejected,
    /// No usable GitLab credential for the selected host.
    GitlabNotAuthenticated,
    /// The explicitly selected `glab` session has no usable login for this host.
    GlabNotAuthenticated(String),
    /// GitLab returned an explicit null for the requested project or group.
    GitlabScopeInaccessible(String),
    /// GraphQL RATE_LIMITED error or HTTP 403/429 rate-limit response.
    /// `reset_epoch` is `x-ratelimit-reset` (Unix seconds) and
    /// `retry_after_secs` is `retry-after`, each when the API sent it; core
    /// reads no clock, so the caller turns them into a wait with
    /// [`rate_limit::rate_limited_wait_secs`].
    RateLimited {
        reset_epoch: Option<u64>,
        retry_after_secs: Option<u64>,
    },
    /// Non-GitHub throttle; use the forge's fixed display name, not a host
    /// supplied by the server or user. Wait fields have the same semantics.
    ProviderRateLimited {
        provider: &'static str,
        reset_epoch: Option<u64>,
        retry_after_secs: Option<u64>,
    },
    /// GraphQL `errors[]` present without usable data.
    GraphqlErrors(Vec<String>),
    /// The scoped `owner/name` does not exist or the `gh` account cannot see it
    /// (GitHub search would otherwise just return nothing).
    RepositoryNotFound(String),
    /// `owner/name#number` does not exist or the `gh` account cannot see it.
    PullRequestNotFound(String),
    /// All open was asked for across all repositories; it covers one.
    NeedsRepository,
    /// The API answered with an HTTP error status. `message` is already a
    /// sentence for a person; `status` is there so a caller decides by the
    /// number, never by reading the sentence.
    Http { status: u16, message: String },
    /// This client stopped waiting: the `gh` watchdog or the HTTP client's
    /// deadline. Not GitHub giving up on the query
    /// ([`GhError::is_query_timeout`]), so a smaller page would not help.
    Timeout(String),
    /// The saved sign-in could not be read or written (the Keychain, the
    /// token file): nothing to do with the network.
    Storage(String),
    /// Subprocess / network-level failure (non-zero exit without a parseable body).
    Network(String),
    /// Response body did not match the expected shape.
    Parse(String),
}

impl fmt::Display for GhError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // GitHub's cut-off reads the same from every transport: the sentence
        // is core's, not `gh`'s "HTTP 502" nor a GraphQL error's prose.
        if self.is_query_timeout() {
            return write!(f, "{}", crate::status::query_timeout_text());
        }
        match self {
            GhError::NotInstalled => write!(
                f,
                "no GitHub sign-in found — run `prmarmot-cli auth login`, or install the GitHub CLI and run `gh auth login`"
            ),
            GhError::NotAuthenticated => write!(
                f,
                "not signed in to GitHub — run `gh auth login`, or `prmarmot-cli auth login`"
            ),
            #[cfg(feature = "providers")]
            GhError::PushinTokenRejected => write!(
                f,
                "Pushin rejected the token (HTTP 401): it may be invalid, expired, or revoked"
            ),
            #[cfg(feature = "providers")]
            GhError::GitlabNotAuthenticated => write!(f, "Not signed in to GitLab. Use a read_api token (set PRMARMOT_GITLAB_TOKEN or run `prmarmot-cli auth login --with-token`). In auto mode, you can also sign in to this host with `glab auth login`."),
            #[cfg(feature = "providers")]
            GhError::GlabNotAuthenticated(host) => write!(f, "glab is not signed in to {host} — run `glab auth login --hostname {host}`"),
            #[cfg(feature = "providers")]
            GhError::GitlabScopeInaccessible(path) => {
                let (kind, path) = path.strip_prefix("group:").map_or(("project", path.as_str()), |group| ("group", group));
                write!(f, "GitLab {kind} {path} was not found or is inaccessible.")
            }
            // Without the `providers` feature (the iPad) these are never
            // built; if one were, it would read as a forge-neutral sentence.
            #[cfg(not(feature = "providers"))]
            GhError::PushinTokenRejected
            | GhError::GitlabNotAuthenticated
            | GhError::GlabNotAuthenticated(_) => {
                write!(f, "not signed in to this host — sign in again")
            }
            #[cfg(not(feature = "providers"))]
            GhError::GitlabScopeInaccessible(path) => {
                write!(f, "{path} was not found or is inaccessible.")
            }
            GhError::RateLimited {
                reset_epoch,
                retry_after_secs,
            }
            | GhError::ProviderRateLimited {
                reset_epoch,
                retry_after_secs,
                ..
            } => {
                let provider = self.rate_limit_provider().unwrap_or("GitHub");
                match (reset_epoch, retry_after_secs) {
                    (_, Some(secs)) => write!(f, "{provider} rate limited (retry after {secs}s)"),
                    (Some(t), None) => write!(f, "{provider} rate limited (resets at epoch {t})"),
                    (None, None) => write!(f, "{provider} rate limited"),
                }
            },
            GhError::GraphqlErrors(msgs) => {
                write!(
                    f,
                    "GraphQL errors: {}",
                    access::unique_messages(msgs).join("; ")
                )
            }
            GhError::RepositoryNotFound(repo) => write!(
                f,
                "repository {repo} not found, or the gh account can't access it"
            ),
            GhError::PullRequestNotFound(pr) => write!(
                f,
                "pull request {pr} not found, or the gh account can't access it"
            ),
            GhError::NeedsRepository => {
                write!(f, "{}", crate::status::all_open_needs_repository())
            }
            // Neutral wording: this variant now also carries direct-HTTP
            // failures, where naming `gh` would send people the wrong way.
            GhError::Network(msg) | GhError::Timeout(msg) | GhError::Storage(msg) => {
                write!(f, "{msg}")
            }
            GhError::Http { message, .. } => write!(f, "{message}"),
            GhError::Parse(msg) => write!(f, "unexpected GitHub response: {msg}"),
        }
    }
}

impl std::error::Error for GhError {}

impl GhError {
    /// Legacy Display has GitHub's wording for query timeouts and parse errors.
    /// With a known alternative forge, keep its HTTP error instead of claiming
    /// GitHub's ten-second cut-off. This changes no retry classification.
    pub fn message_for(&self, provider: &str) -> String {
        #[cfg(feature = "providers")]
        if provider == crate::provider::GITLAB_NAME {
            match self {
                Self::NeedsRepository => {
                    return crate::provider::RequestNoun::Merge
                        .all_open_needs_repository()
                        .into()
                }
                Self::GraphqlErrors(messages) => {
                    if let Some(text) = crate::gitlab::human_diagnostic(messages) {
                        return text;
                    }
                }
                _ => {}
            }
        }
        self.stream_message_for(provider)
    }

    /// The original diagnostic text in a machine-readable watch error event.
    pub fn stream_message_for(&self, provider: &str) -> String {
        if provider != crate::provider::GITHUB_NAME {
            return match self {
                Self::Http { message, .. } => message.clone(),
                Self::Parse(message) => format!("unexpected {provider} response: {message}"),
                _ if self.is_query_timeout() => {
                    format!("{provider} did not complete this request — try again in a moment")
                }
                _ => self.to_string(),
            };
        }
        self.to_string()
    }

    /// The alternate forge's display name, when the rate error carries one.
    pub fn rate_limit_provider(&self) -> Option<&'static str> {
        match self {
            Self::ProviderRateLimited { provider, .. } => Some(provider),
            _ => None,
        }
    }

    /// GitHub gave up on the query itself rather than refusing it: it stops a
    /// GraphQL request after about 10 s (HTTP 502 or 504, "couldn't respond to
    /// your request in time", or a GraphQL error that mentions a timeout) and
    /// ends one that exceeds its resource limits. The same request with fewer
    /// rows may get through. Our own deadline ([`GhError::Timeout`]) is not
    /// one: a smaller page would not help. The status decides when there is
    /// one; GitHub's words only where it sent no status (a GraphQL error, or
    /// a body `gh` printed without one).
    pub fn is_query_timeout(&self) -> bool {
        let says = |message: &str| {
            let message = message.to_lowercase();
            message.contains("in time")
                || message.contains("timeout")
                || message.contains("resource limit")
                // `gh`'s words for a body GitHub cut short: the connection
                // closed on a query it gave up on, with no status to say so.
                || message.contains("unexpected end of json input")
        };
        match self {
            GhError::Http { status, .. } => matches!(status, 502 | 504),
            GhError::Network(message) | GhError::Parse(message) => says(message),
            GhError::GraphqlErrors(messages) => messages.iter().any(|message| says(message)),
            _ => false,
        }
    }

    /// Worth another try without anyone changing anything: GitHub's cut-off,
    /// a server error, the network, this client's own deadline, or a body
    /// that did not parse. A refused sign-in, a rate limit, a missing
    /// repository or a GraphQL error about the query itself are not.
    pub fn is_transient(&self) -> bool {
        self.is_query_timeout()
            || matches!(
                self,
                GhError::Http {
                    status: 500..=599,
                    ..
                } | GhError::Timeout(_)
                    | GhError::Network(_)
                    | GhError::Parse(_)
            )
    }
}

/// One GraphQL call. Implementations must be callable from a background
/// thread; blocking inside is acceptable (the caller runs it off the UI thread).
pub trait GithubTransport: Send + Sync {
    /// Latest response headers on transports with a request-count budget.
    fn request_budget(&self) -> Option<rate_limit::RateLimitInfo> {
        None
    }

    /// Execute `query` with string variables (the `-f key=value` model of
    /// `gh api graphql`). Returns the full response body as JSON.
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError>;

    /// Execute one operation with an additional bounded `[ID!]!` variable.
    /// The default keeps test/custom transports source-compatible when no ids
    /// are requested; production `gh` uses typed `-F tracked[]=...` fields.
    fn graphql_with_ids(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        if ids.is_empty() {
            self.graphql(query, variables)
        } else {
            Err(GhError::Parse(
                "transport does not support batched node ids".into(),
            ))
        }
    }

    /// The diff reader's review read: one GraphQL call whose answer is kept
    /// only up to `max_bytes`. `Ok(None)` when the answer was longer; none
    /// of it is kept. Transports that never serve a reader keep the default
    /// refusal.
    fn graphql_bounded(
        &self,
        _query: &str,
        _variables: &[(&str, &str)],
        _max_bytes: usize,
    ) -> Result<Option<serde_json::Value>, GhError> {
        Err(GhError::Parse("this sign-in cannot read reviews".into()))
    }

    /// Additive REST read as text for providers whose reader reads REST
    /// beside GraphQL: GET `path` (relative to the host's REST root) asking
    /// for `accept`, keeping at most `max_bytes` of the body. The response's
    /// headers come back too, lower-cased, for paging. Transports that never
    /// serve such a reader keep the default refusal.
    fn rest_text(
        &self,
        _path: &str,
        _query: &[(&str, &str)],
        _accept: &str,
        _max_bytes: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        Err(GhError::Parse("this sign-in cannot read changes".into()))
    }

    /// Additive REST read of a file as it is, for a provider whose private
    /// uploads only its API gives: GET `path` (relative to the host's REST
    /// root) within `within`, following no redirect, keeping at most
    /// `max_bytes`; `Ok(None)` when it was longer, and none of it is kept.
    /// A transport that cannot promise the redirect part keeps the refusal.
    fn rest_bytes(
        &self,
        _path: &str,
        _accept: &str,
        _max_bytes: usize,
        _within: std::time::Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        Err(GhError::Parse("this sign-in cannot read uploads".into()))
    }
}

/// Where the API token comes from. `GhCliTransport` never touches a token
/// (auth lives inside `gh`); the direct-HTTP transport consumes this trait
/// instead, as does the Swift transport on iOS.
pub trait TokenSource: Send + Sync {
    fn token(&self) -> Result<String, GhError>;
}

/// A fixed token: a pasted PAT, or `gh auth token` read once.
pub struct StaticToken(pub String);

impl TokenSource for StaticToken {
    fn token(&self) -> Result<String, GhError> {
        if self.0.trim().is_empty() {
            return Err(GhError::NotAuthenticated);
        }
        Ok(self.0.clone())
    }
}

/// The unauthenticated form POSTs of the OAuth Device Flow (requesting a code,
/// polling for a token, refreshing one). Separate from [`GithubTransport`]
/// because these endpoints take no token — which is exactly why the device
/// flow needs no server and no client secret.
pub trait AuthTransport: Send + Sync {
    /// POST `url` with an `application/x-www-form-urlencoded` body and
    /// `Accept: application/json`; return the parsed response body.
    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<serde_json::Value, GhError>;
}

/// The handful of REST reads PR Marmot makes next to GraphQL (repository
/// discovery). Implemented by the direct-HTTP transport; the `gh` path has its
/// own subprocess equivalents in [`gh_cli`].
pub trait RestTransport: Send + Sync {
    /// GET `path` (relative to the host's REST root, e.g. `user/repos`) with
    /// query parameters; return the parsed response body.
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Result<serde_json::Value, GhError>;

    /// Additive header-aware read. Existing GraphQL-era implementations keep
    /// working; providers requiring pagination/budget headers must supply it.
    /// Additive text read for the diff reader: GET `path` asking for
    /// `accept`, keeping at most `max_bytes` of the body. Transports that
    /// never serve a reader keep the default refusal.
    fn get_text(
        &self,
        _path: &str,
        _query: &[(&str, &str)],
        _accept: &str,
        _max_bytes: usize,
    ) -> Result<TextBody, GhError> {
        Err(GhError::Parse(
            "this sign-in cannot read changes as text".into(),
        ))
    }

    fn rest_get_response(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RestResponse, GhError> {
        self.rest_get(path, query).map(|body| RestResponse {
            body,
            headers: Vec::new(),
        })
    }
}

/// Response headers as (lower-cased name, value) pairs.
pub type Headers = Vec<(String, String)>;

/// A text response read under a byte ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextBody {
    Complete(String),
    /// The body was longer than the ceiling; nothing of it is kept.
    TooLarge,
}

impl TextBody {
    /// Bytes already read under `cap`, as text that also fits `cap`: valid
    /// UTF-8 is kept as is, and invalid bytes are replaced, which can grow
    /// the text up to threefold, so the decoded length is checked again
    /// (spec §7: the ceiling includes the decoded response).
    pub fn decode(bytes: Vec<u8>, cap: usize) -> TextBody {
        if bytes.len() > cap {
            return TextBody::TooLarge;
        }
        match String::from_utf8(bytes) {
            Ok(text) => TextBody::Complete(text),
            Err(error) => {
                let text = String::from_utf8_lossy(error.as_bytes()).into_owned();
                if text.len() > cap {
                    TextBody::TooLarge
                } else {
                    TextBody::Complete(text)
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct RestResponse {
    pub body: serde_json::Value,
    pub headers: Vec<(String, String)>,
}

impl RestResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// `github.com` for a blank, `api.`-prefixed, or scheme-prefixed host, so a
/// config file and an `GH_HOST` both land on the same canonical name.
pub fn normalize_host(host: &str) -> String {
    // Lowercase first, so `HTTPS://` and `API.` are seen as the prefixes
    // they are.
    let host = host.trim().to_ascii_lowercase();
    let host = host
        .strip_prefix("https://")
        .or_else(|| host.strip_prefix("http://"))
        .unwrap_or(&host);
    // Only the host of a URL: no path, query, fragment or userinfo
    // (`user@host`), and no character `gh` or a shell could read as anything
    // but a name. A port stays.
    let host = host.split(['/', '?', '#']).next().unwrap_or(host);
    let host = host.rsplit('@').next().unwrap_or(host);
    let host: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        .collect();
    // Trimmed on both sides of the `api.` strip, so `api.-x` is `x`, not
    // `-x`, and a trailing `:` with no port goes.
    let trim = |host: &str| host.trim_matches(['.', '-', ':']).to_owned();
    let host = trim(&host);
    let host = trim(host.strip_prefix("api.").unwrap_or(&host));
    if host.is_empty() {
        "github.com".to_owned()
    } else {
        host.to_owned()
    }
}

/// The GraphQL endpoint: `api.github.com` on github.com, `HOST/api/graphql` on
/// a GitHub Enterprise Server instance.
pub fn graphql_url(host: &str) -> String {
    match normalize_host(host).as_str() {
        "github.com" => "https://api.github.com/graphql".to_owned(),
        host => format!("https://{host}/api/graphql"),
    }
}

/// The REST root: `api.github.com` on github.com, `HOST/api/v3` on GHES.
pub fn rest_url(host: &str, path: &str) -> String {
    let path = path.trim_start_matches('/');
    match normalize_host(host).as_str() {
        "github.com" => format!("https://api.github.com/{path}"),
        host => format!("https://{host}/api/v3/{path}"),
    }
}

/// The signed-in account's login, over whichever transport is configured.
/// The `gh` path keeps using [`gh_cli::current_login`] so it spends REST
/// budget rather than a GraphQL point, exactly as it did before.
pub fn viewer_login(transport: &dyn GithubTransport) -> Result<String, GhError> {
    let body = transport.graphql("query{ viewer { login } }", &[])?;
    if let Some(login) = body
        .pointer("/data/viewer/login")
        .and_then(serde_json::Value::as_str)
        .filter(|login| !login.is_empty())
    {
        return Ok(login.to_owned());
    }
    if let Some(errors) = body.get("errors").and_then(serde_json::Value::as_array) {
        let messages: Vec<String> = errors
            .iter()
            .map(|error| {
                error
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown error")
                    .to_owned()
            })
            .collect();
        return Err(GhError::GraphqlErrors(messages));
    }
    Err(GhError::Parse("no viewer login in the response".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_text_stays_under_the_ceiling_even_when_invalid_bytes_grow() {
        assert_eq!(
            TextBody::decode(b"abc".to_vec(), 3),
            TextBody::Complete("abc".into())
        );
        assert_eq!(TextBody::decode(b"abcd".to_vec(), 3), TextBody::TooLarge);
        // Each invalid byte becomes a three-byte replacement character.
        let invalid = vec![0xff; 4];
        assert_eq!(TextBody::decode(invalid.clone(), 8), TextBody::TooLarge);
        assert_eq!(
            TextBody::decode(invalid, 12),
            TextBody::Complete("\u{fffd}".repeat(4))
        );
    }

    #[test]
    fn query_timeout_copy_only_claims_githubs_cutoff_for_github() {
        let http = GhError::Http {
            status: 504,
            message: "Pushin refused the request (HTTP 504)".into(),
        };
        let graphql = GhError::GraphqlErrors(vec!["Timeout".into()]);
        for error in [&http, &graphql] {
            assert_eq!(
                error.message_for("GitHub"),
                crate::status::query_timeout_text()
            );
        }
        assert_eq!(
            http.message_for("Pushin"),
            "Pushin refused the request (HTTP 504)"
        );
        assert_eq!(
            graphql.message_for("GitLab"),
            "GitLab did not complete this request — try again in a moment"
        );
    }

    #[test]
    fn hosts_normalize_to_one_spelling() {
        for spelling in [
            "github.com",
            "GitHub.com",
            "api.github.com",
            "https://github.com",
            "https://api.github.com/",
            "  github.com  ",
            "",
        ] {
            assert_eq!(normalize_host(spelling), "github.com", "{spelling:?}");
        }
        assert_eq!(normalize_host("ghe.acme.test"), "ghe.acme.test");
        assert_eq!(normalize_host("https://ghe.acme.test/"), "ghe.acme.test");
    }

    #[test]
    fn a_host_is_only_ever_a_host_name() {
        // Prefixes are recognised whatever their case, and a URL's other
        // parts never reach `gh --hostname` or a request line.
        for (spelling, host) in [
            ("HTTPS://GitHub.com", "github.com"),
            ("API.github.com", "github.com"),
            ("Https://API.GitHub.com/graphql", "github.com"),
            ("user:pass@ghe.acme.test", "ghe.acme.test"),
            ("attacker.tld@ghe.acme.test", "ghe.acme.test"),
            ("ghe.acme.test?x=1#y", "ghe.acme.test"),
            ("-ghe.acme.test", "ghe.acme.test"),
            ("ghe.acme.test:8443", "ghe.acme.test:8443"),
            ("ghe acme.test\n", "gheacme.test"),
            ("@", "github.com"),
        ] {
            assert_eq!(normalize_host(spelling), host, "{spelling:?}");
        }
        assert_eq!(normalize_host("api.-ghe.acme.test"), "ghe.acme.test");
        assert_eq!(normalize_host("github.com:"), "github.com");
    }

    #[test]
    fn a_missing_github_cli_is_not_presented_as_the_only_way_in() {
        // Signing in directly works without gh, so both messages offer it.
        for error in [GhError::NotInstalled, GhError::NotAuthenticated] {
            let text = error.to_string();
            assert!(text.contains("prmarmot-cli auth login"), "{text}");
            assert!(text.contains("gh auth login"), "{text}");
            assert!(!text.contains("brew install gh"), "{text}");
        }
    }

    #[test]
    fn endpoints_follow_the_host() {
        assert_eq!(graphql_url("github.com"), "https://api.github.com/graphql");
        assert_eq!(
            graphql_url("ghe.acme.test"),
            "https://ghe.acme.test/api/graphql"
        );
        assert_eq!(
            rest_url("github.com", "user/repos"),
            "https://api.github.com/user/repos"
        );
        assert_eq!(
            rest_url("ghe.acme.test", "/user/repos"),
            "https://ghe.acme.test/api/v3/user/repos"
        );
    }

    #[test]
    fn viewer_login_reads_the_graphql_shape_and_reports_errors() {
        struct Fixed(serde_json::Value);
        impl GithubTransport for Fixed {
            fn graphql(
                &self,
                _query: &str,
                _variables: &[(&str, &str)],
            ) -> Result<serde_json::Value, GhError> {
                Ok(self.0.clone())
            }
        }
        let ok = Fixed(serde_json::json!({"data": {"viewer": {"login": "octo"}}}));
        assert_eq!(viewer_login(&ok).unwrap(), "octo");

        let bad = Fixed(serde_json::json!({"errors": [{"message": "Bad credentials"}]}));
        assert_eq!(
            viewer_login(&bad).unwrap_err(),
            GhError::GraphqlErrors(vec!["Bad credentials".into()])
        );
    }
}
