//! Blocking, read-only GitLab GraphQL. Preserve partial GraphQL errors for the
//! provider: only it knows whether an unavailable field was optional.

use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::github::rate_limit::{RateLimitInfo, RequestWindow};
use crate::github::{response::graphql_body, GhError, GithubTransport};

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_BYTES: usize = 32 * 1024 * 1024;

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
                ureq::Error::Timeout(_) => GhError::Timeout("GitLab request exceeded 60s".into()),
                _ => GhError::Network("GitLab request failed".into()),
            })?;
        let status = res.status().as_u16();
        let header = |k: &str| res.headers().get(k)?.to_str().ok();
        check_status(status, |k| header(k)?.parse().ok())?;
        *self.rate.lock().unwrap() = budget(
            self.url
                .eq_ignore_ascii_case("https://gitlab.com/api/graphql"),
            header,
        );
        let body = res
            .body_mut()
            .with_config()
            .limit(MAX_BYTES as u64)
            .read_to_vec()
            .map_err(|_| GhError::Network("Could not read GitLab response".into()))?;
        response_body(status, &body)
    }
}

/// `glab` keeps and refreshes its own host-specific credential. Never ask for
/// it, inherit a different CLI's token, or consult the current repository.
pub struct GlabTransport {
    host: String,
    rate: Mutex<Option<RateLimitInfo>>,
}

impl GlabTransport {
    pub fn new(host: &str) -> Result<Self, GhError> {
        check_host(host)?;
        Ok(Self {
            host: host.into(),
            rate: Mutex::default(),
        })
    }

    /// GitLab may return a null currentUser instead of HTTP 401. Both
    /// must point at the same host-specific glab login.
    pub fn into_provider(self) -> super::GitlabProvider {
        super::GitlabProvider {
            signed_out: GhError::GlabNotAuthenticated(self.host.clone()),
            ..super::GitlabProvider::new(std::sync::Arc::new(self))
        }
    }

    /// Check the configured host once at sign-in. A missing, signed-out or
    /// unresponsive glab does not qualify for automatic selection.
    pub fn has_login(&self) -> bool {
        let mut cmd = self.command();
        cmd.args(["auth", "status", "--hostname", &self.host]);
        crate::process::run_bounded(&mut cmd, Duration::from_secs(10), 0, false)
            .is_ok_and(|output| output.is_some_and(|output| output.status.success()))
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new("glab");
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
        cmd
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
        check_query(query)?;
        let mut cmd = self.command();
        cmd.args([
            "api",
            "graphql",
            "--hostname",
            &self.host,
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
        let output = crate::process::run_bounded(&mut cmd, TIMEOUT, MAX_BYTES, true)
            .map_err(|_| {
                GhError::Network("Could not run glab; check it is installed on PATH".into())
            })?
            .ok_or_else(|| GhError::Timeout("glab request exceeded 60s".into()))?;
        if output.stdout.len() >= MAX_BYTES {
            return Err(GhError::Parse("glab response exceeds size limit".into()));
        }
        // glab --include writes a status line, headers and body to stdout even
        // when it exits 1 for GraphQL field errors. stderr is not a protocol.
        let text = std::str::from_utf8(&output.stdout)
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
        if status == 401 {
            return Err(GhError::GlabNotAuthenticated(self.host.clone()));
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
}
