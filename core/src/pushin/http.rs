//! Pushin REST transport. No OAuth or `gh` fallback. Tests and the developer
//! mock use literal 127.0.0.1; tests never probe the hosted service.

use std::sync::Arc;
use std::time::Duration;

use crate::github::response::form_encode;
use crate::github::{GhError, RestResponse, RestTransport, TokenSource};

const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const CLIENT_TIMEOUT: &str = "Pushin did not answer within 60s";

pub struct HttpTransport {
    agent: ureq::Agent,
    base: String,
    token: Arc<dyn TokenSource>,
}

impl HttpTransport {
    pub fn new(host: &str, token: Arc<dyn TokenSource>, user_agent: &str) -> Result<Self, GhError> {
        let base = match host {
            "pushin.eu" | "api.pushin.eu" => "https://api.pushin.eu/api/v1".to_owned(),
            _ if host
                .strip_prefix("127.0.0.1:")
                .and_then(|p| p.parse::<u16>().ok())
                .is_some_and(|p| p != 0) =>
            {
                format!("http://{host}/api/v1")
            }
            _ => {
                return Err(GhError::Network(
                    "Pushin host must be pushin.eu or 127.0.0.1:<mock-port>".into(),
                ))
            }
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(60)))
                .user_agent(user_agent)
                .build()
                .new_agent(),
            base,
            token,
        })
    }
}

impl RestTransport for HttpTransport {
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        self.rest_get_response(path, query)
            .map(|response| response.body)
    }

    fn rest_get_response(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RestResponse, GhError> {
        // Paths are assembled from validated identifiers, not API-provided
        // URLs. Refuse traversal and query injection even for custom callers.
        if path
            .split('/')
            .any(|segment| !super::valid_path_segment(segment))
        {
            return Err(GhError::Network("Invalid Pushin API path".into()));
        }
        let url = format!("{}/{}?{}", self.base, path, form_encode(query));
        let mut response = self
            .agent
            .get(&url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {}", self.token.token()?))
            .call()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => GhError::Timeout(CLIENT_TIMEOUT.into()),
                _ => GhError::Network("Pushin request failed".into()),
            })?;
        let status = response.status().as_u16();
        let headers: Vec<_> = response
            .headers()
            .iter()
            .filter_map(|(key, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (key.to_string(), value.to_owned()))
            })
            .collect();
        let header_number = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .and_then(|(_, value)| value.parse::<u64>().ok())
        };
        let retry_after_secs = header_number("retry-after");
        if status == 429
            || (status == 403
                && (retry_after_secs.is_some()
                    || header_number("x-ratelimit-remaining") == Some(0)))
        {
            return Err(GhError::ProviderRateLimited {
                provider: "Pushin",
                reset_epoch: header_number("x-ratelimit-reset"),
                retry_after_secs,
            });
        }
        if status == 401 {
            return Err(GhError::PushinTokenRejected);
        }
        if !(200..300).contains(&status) {
            return Err(GhError::Http {
                status,
                message: match status {
                    403 => "Pushin denied access (HTTP 403): check the token's permissions and scopes".into(),
                    404 => "Pushin resource not found (HTTP 404): it may be hidden from this token or missing".into(),
                    _ => format!("Pushin refused the request (HTTP {status})"),
                },
            });
        }
        let text = response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_string()
            .map_err(|e| match e {
                ureq::Error::Timeout(_) => GhError::Timeout(CLIENT_TIMEOUT.into()),
                _ => GhError::Network("Could not read the Pushin response".into()),
            })?;
        let body = serde_json::from_str(&text)
            .map_err(|_| GhError::Network("Pushin returned invalid JSON".into()))?;
        Ok(RestResponse { body, headers })
    }
}
