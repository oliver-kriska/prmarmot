//! Direct HTTPS to GitHub, so PR Marmot runs without the `gh` CLI installed.
//!
//! Feature-gated (`http`) on purpose: the iOS app supplies its own
//! `URLSession` transport across the FFI boundary and must not link a second
//! TLS stack, and keeping the dependency optional keeps `prmarmot-core`'s
//! Rust 1.85 floor cheap to hold.
//!
//! Blocking, no async runtime — the "don't pull in a runtime you don't use"
//! guardrail. Callers already run fetches on a background thread.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::response::{classify, form_encode, graphql_body, ResponseMeta};
use super::{
    graphql_url, normalize_host, rest_url, AuthTransport, GhError, GithubTransport, RestTransport,
    TokenSource,
};

/// GitHub requires a `User-Agent` on every request and answers a missing one
/// with a silent 403 — the classic hand-rolled-client trap.
pub const DEFAULT_USER_AGENT: &str = concat!("prmarmot/", env!("CARGO_PKG_VERSION"));

/// Same ceiling the `gh` subprocess transport uses.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Bound the response like every other buffer in this project. A board page is
/// a few hundred kilobytes; anything near this is a bug or an attack.
const MAX_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;

/// One HTTPS client for one host. Clone-free: build it once per refresh loop.
pub struct HttpTransport {
    agent: ureq::Agent,
    host: String,
    graphql_url: String,
    token: Option<Arc<dyn TokenSource>>,
}

impl HttpTransport {
    /// An authenticated client for `host` (`github.com` or a GHES hostname).
    pub fn new(host: &str, token: Arc<dyn TokenSource>) -> Self {
        Self {
            agent: agent(DEFAULT_USER_AGENT),
            host: normalize_host(host),
            graphql_url: graphql_url(host),
            token: Some(token),
        }
    }

    /// A client for the device-flow endpoints, which take no token. Keeping
    /// this separate is what breaks the chicken-and-egg between a token source
    /// that refreshes over HTTP and a transport that needs a token.
    pub fn unauthenticated(host: &str) -> Self {
        Self {
            agent: agent(DEFAULT_USER_AGENT),
            host: normalize_host(host),
            graphql_url: graphql_url(host),
            token: None,
        }
    }

    /// Identify as the front end that is actually running (`prmarmot/0.8.1`,
    /// `prmarmot-cli/0.8.1`), not as the core library.
    pub fn with_user_agent(mut self, user_agent: &str) -> Self {
        self.agent = agent(user_agent);
        self
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn bearer(&self) -> Result<Option<String>, GhError> {
        match &self.token {
            Some(source) => Ok(Some(source.token()?)),
            None => Ok(None),
        }
    }

    fn graphql_body(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        Ok(graphql_body(query, variables, ids))
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Value, GhError> {
        let mut request = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.bearer()? {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let payload = serde_json::to_string(body)
            .map_err(|e| GhError::Parse(format!("could not encode the request: {e}")))?;
        finish(request.send(payload.as_str()))
    }
}

fn agent(user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        // We read the status ourselves: a 403 carries the rate-limit headers
        // and a 401 the sign-in state, and both are information, not panic.
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .user_agent(user_agent)
        .build()
        .new_agent()
}

impl GithubTransport for HttpTransport {
    fn graphql(&self, query: &str, variables: &[(&str, &str)]) -> Result<Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        let body = self.graphql_body(query, variables, ids)?;
        self.post_json(&self.graphql_url.clone(), &body)
    }

    fn graphql_bounded(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Option<Value>, GhError> {
        let body = self.graphql_body(query, variables, &[])?;
        let cap = max_bytes.min(MAX_RESPONSE_BYTES as usize);
        let mut request = self
            .agent
            .post(&self.graphql_url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.bearer()? {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let payload = serde_json::to_string(&body)
            .map_err(|e| GhError::Parse(format!("could not encode the request: {e}")))?;
        let mut response = request.send(payload.as_str()).map_err(transport_error)?;
        let meta = ResponseMeta {
            status: response.status().as_u16(),
            remaining: header_u64(&response, "x-ratelimit-remaining"),
            reset_epoch: header_u64(&response, "x-ratelimit-reset"),
            retry_after_secs: header_u64(&response, "retry-after"),
        };
        // One byte past the ceiling tells "exactly at" from "over".
        let read = response
            .body_mut()
            .with_config()
            .limit(cap as u64 + 1)
            .read_to_vec();
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(ureq::Error::BodyExceedsLimit(_)) => return Ok(None),
            Err(e) => {
                return Err(GhError::Network(format!(
                    "could not read the response: {e}"
                )))
            }
        };
        bounded_classify(meta, &bytes, cap)
    }
}

impl AuthTransport for HttpTransport {
    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<Value, GhError> {
        let body = form_encode(fields);
        let request = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded");
        finish(request.send(body.as_str()))
    }
}

impl RestTransport for HttpTransport {
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, GhError> {
        let mut url = rest_url(&self.host, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&form_encode(query));
        }
        let mut request = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.bearer()? {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        finish(request.call())
    }

    fn get_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<super::TextBody, GhError> {
        let mut url = rest_url(&self.host, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&form_encode(query));
        }
        let mut request = self
            .agent
            .get(&url)
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.bearer()? {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = request.call().map_err(transport_error)?;
        let meta = ResponseMeta {
            status: response.status().as_u16(),
            remaining: header_u64(&response, "x-ratelimit-remaining"),
            reset_epoch: header_u64(&response, "x-ratelimit-reset"),
            retry_after_secs: header_u64(&response, "retry-after"),
        };
        // One byte past the ceiling tells "exactly at" from "over" without
        // keeping more than that.
        let cap = max_bytes.min(MAX_RESPONSE_BYTES as usize) as u64;
        let read = response
            .body_mut()
            .with_config()
            .limit(cap + 1)
            .read_to_vec();
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(ureq::Error::BodyExceedsLimit(_)) => return Ok(super::TextBody::TooLarge),
            Err(e) => {
                return Err(GhError::Network(format!(
                    "could not read the response: {e}"
                )))
            }
        };
        if (200..300).contains(&meta.status) {
            return Ok(super::TextBody::decode(bytes, cap as usize));
        }
        if bytes.len() as u64 > cap {
            return Ok(super::TextBody::TooLarge);
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // Not a success: the shared classifier names it.
        let status = meta.status;
        match classify(meta, &text) {
            Err(error) => Err(error),
            Ok(_) => Err(GhError::Http {
                status,
                message: format!("GitHub answered {status}"),
            }),
        }
    }
}

/// [`classify`] for a body read under `cap` bytes: longer is `Ok(None)`,
/// before any of it is parsed.
fn bounded_classify(
    meta: ResponseMeta,
    bytes: &[u8],
    cap: usize,
) -> Result<Option<Value>, GhError> {
    if bytes.len() > cap {
        return Ok(None);
    }
    classify(meta, &String::from_utf8_lossy(bytes)).map(Some)
}

/// Status and body of one response, mapped onto the `GhError` variants the UI
/// already renders.
fn finish(sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, GhError> {
    let mut response = sent.map_err(transport_error)?;
    let meta = ResponseMeta {
        status: response.status().as_u16(),
        remaining: header_u64(&response, "x-ratelimit-remaining"),
        reset_epoch: header_u64(&response, "x-ratelimit-reset"),
        retry_after_secs: header_u64(&response, "retry-after"),
    };
    let text = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| GhError::Network(format!("could not read the response: {e}")))?;
    // What the response *means* is shared with the iPad's URLSession path.
    classify(meta, &text)
}

fn transport_error(error: ureq::Error) -> GhError {
    match error {
        ureq::Error::Timeout(_) => GhError::Timeout(format!(
            "GitHub did not answer within {}s",
            REQUEST_TIMEOUT.as_secs()
        )),
        other => GhError::Network(other.to_string()),
    }
}

fn header_u64(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<u64> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bounded_body_past_its_ceiling_is_refused_before_parsing() {
        let meta = |status| ResponseMeta {
            status,
            remaining: None,
            reset_epoch: None,
            retry_after_secs: None,
        };
        let body = br#"{"data":{"x":1}}"#;
        assert_eq!(
            bounded_classify(meta(200), body, body.len()).unwrap(),
            Some(serde_json::json!({"data": {"x": 1}}))
        );
        assert_eq!(
            bounded_classify(meta(200), body, body.len() - 1).unwrap(),
            None
        );
        assert!(bounded_classify(meta(502), b"{}", 64).is_err());
    }

    #[test]
    fn the_user_agent_is_set_because_github_403s_without_one() {
        assert!(DEFAULT_USER_AGENT.starts_with("prmarmot/"));
    }

    #[test]
    fn the_endpoint_follows_the_host() {
        assert_eq!(
            HttpTransport::unauthenticated("github.com").graphql_url,
            "https://api.github.com/graphql"
        );
        assert_eq!(
            HttpTransport::unauthenticated("https://ghe.acme.test").graphql_url,
            "https://ghe.acme.test/api/graphql"
        );
    }

    #[test]
    fn form_encoding_escapes_the_grant_type_urn() {
        let encoded = form_encode(&[
            ("client_id", "Iv1.abc"),
            ("grant_type", super::super::device_flow::DEVICE_CODE_GRANT),
        ]);
        assert_eq!(
            encoded,
            "client_id=Iv1.abc&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
        );
        assert_eq!(
            form_encode(&[("scope", "repo read:org")]),
            "scope=repo+read%3Aorg"
        );
    }
}
