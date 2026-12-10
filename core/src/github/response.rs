//! What a GitHub HTTP response means, independently of who made the request.
//!
//! The desktop app and the CLI go through `ureq` ([`super::http`]); the iPad
//! sends the same request with `URLSession` on the Swift side of the FFI
//! boundary. Both then have to answer the same questions — is this a rate
//! limit or a permission problem, is a 403 fatal, what does the body say —
//! and getting that wrong on one side only is exactly the kind of drift this
//! project keeps out of the front ends. So the rules live here, in one pure
//! function with no HTTP client in sight, and both paths call it.

use serde_json::{Map, Value};

use super::GhError;

/// The JSON body of one GraphQL request: the operation, its string variables,
/// and the optional bounded `tracked: [ID!]!` array.
///
/// Shared for the same reason [`classify`] is: the `tracked` variable has to
/// be a typed array rather than a string, and a front end that got that wrong
/// would fail only on the "what became of this PR" path, which is the one
/// nobody exercises by hand.
pub fn graphql_body(query: &str, variables: &[(&str, &str)], ids: &[String]) -> Value {
    let mut vars = Map::new();
    for (key, value) in variables {
        vars.insert((*key).to_owned(), Value::String((*value).to_owned()));
    }
    if !ids.is_empty() {
        vars.insert(
            "tracked".to_owned(),
            Value::Array(ids.iter().cloned().map(Value::String).collect()),
        );
    }
    let mut body = Map::new();
    body.insert("query".to_owned(), Value::String(query.to_owned()));
    body.insert("variables".to_owned(), Value::Object(vars));
    Value::Object(body)
}

/// The parts of a response that decide what it means: the status line and the
/// rate-limit headers. Everything else is in the body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResponseMeta {
    pub status: u16,
    /// `x-ratelimit-remaining`, when present and numeric.
    pub remaining: Option<u64>,
    /// `x-ratelimit-reset`, when present and numeric (Unix seconds).
    pub reset_epoch: Option<u64>,
    /// `retry-after` in seconds, when present and numeric. GitHub sends the
    /// seconds form; the HTTP-date form is ignored rather than guessed at.
    pub retry_after_secs: Option<u64>,
}

impl ResponseMeta {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            ..Default::default()
        }
    }

    /// Fill the rate-limit fields from raw header values, ignoring anything
    /// unparseable — a malformed header must never be the reason a fetch fails.
    pub fn with_headers<'a>(
        mut self,
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        for (name, value) in headers {
            let value = value.trim().parse().ok();
            match name.to_ascii_lowercase().as_str() {
                "x-ratelimit-remaining" => self.remaining = value,
                "x-ratelimit-reset" => self.reset_epoch = value,
                "retry-after" => self.retry_after_secs = value,
                _ => {}
            }
        }
        self
    }
}

/// Turn a finished response into the parsed JSON body, or the error it means.
///
/// The wording is the user-facing wording: these strings reach a footer and a
/// terminal, so they say what happened rather than naming a status code alone.
pub fn classify(meta: ResponseMeta, body: &str) -> Result<Value, GhError> {
    let status = meta.status;
    let rate_limited = || GhError::RateLimited {
        reset_epoch: meta.reset_epoch,
        retry_after_secs: meta.retry_after_secs,
    };
    match status {
        200..=299 => {
            let value: Value = serde_json::from_str(body).map_err(|e| {
                GhError::Parse(format!(
                    "GitHub returned {status} with a body that is not JSON: {e}"
                ))
            })?;
            // GraphQL reports a spent budget as a 200 with a RATE_LIMITED
            // error. Only here are the headers still at hand, and without
            // their reset the caller would poll a spent budget every minute.
            if graphql_rate_limited(&value) {
                return Err(rate_limited());
            }
            Ok(value)
        }
        401 => Err(GhError::NotAuthenticated),
        // A 403 or 429 is a rate limit only when GitHub says so; a 403 for a
        // repository the token cannot see must not look like a rate limit.
        403 | 429
            if meta.remaining == Some(0)
                || meta.retry_after_secs.is_some()
                || mentions_rate_limit(body) =>
        {
            Err(rate_limited())
        }
        403 => Err(GhError::Http {
            status,
            message: format!("GitHub refused the request (403){}", detail(body)),
        }),
        404 => Err(GhError::Http {
            status,
            message: format!("GitHub returned 404{}", detail(body)),
        }),
        500..=599 => Err(GhError::Http {
            status,
            message: format!("GitHub is having trouble ({status}){}", detail(body)),
        }),
        other => Err(GhError::Http {
            status,
            message: format!("GitHub returned {other}{}", detail(body)),
        }),
    }
}

/// A GraphQL envelope with an `errors[]` entry of type `RATE_LIMITED`.
pub fn graphql_rate_limited(body: &Value) -> bool {
    body.get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| {
            errors
                .iter()
                .any(|e| e.get("type").and_then(Value::as_str) == Some("RATE_LIMITED"))
        })
}

fn mentions_rate_limit(body: &str) -> bool {
    let body = body.to_ascii_lowercase();
    body.contains("rate limit") || body.contains("rate_limited")
}

/// GitHub's own `message` from a JSON error body, first line only and
/// bounded — enough to act on, never a wall. Anything else, such as the HTML
/// page a proxy returns with a 502, adds nothing, so the status line stands
/// alone rather than showing markup to the reader.
pub fn detail(body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_owned))
        .unwrap_or_default();
    let message: String = message
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect();
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
}

/// `application/x-www-form-urlencoded`, hand-rolled so the crate does not grow
/// a URL dependency for five short fields. Shared with the iPad's transport,
/// so Swift never has to think about escaping
/// `urn:ietf:params:oauth:grant-type:device_code`.
pub fn form_encode(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (key, value) in fields {
        if !out.is_empty() {
            out.push('&');
        }
        percent_encode(key, &mut out);
        out.push('=');
        percent_encode(value, &mut out);
    }
    out
}

fn percent_encode(text: &str, out: &mut String) {
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
}

/// What a text body read under `cap` bytes means (the diff reader's
/// `get_text`). `bytes` may hold one byte past `cap`, which is how "longer
/// than the ceiling" is told from "exactly at it"; longer is
/// [`TextBody::TooLarge`] whatever the status, before any of it is read.
/// A success is decoded ([`TextBody::decode`]); anything else is named by
/// [`classify`], as every other response is. Shared by the desktop's HTTP
/// transport and the iPad's bridge, so both read a capped body the same way.
pub fn classify_text(
    meta: ResponseMeta,
    bytes: Vec<u8>,
    cap: usize,
) -> Result<super::TextBody, GhError> {
    if bytes.len() > cap {
        return Ok(super::TextBody::TooLarge);
    }
    if (200..300).contains(&meta.status) {
        return Ok(super::TextBody::decode(bytes, cap));
    }
    let status = meta.status;
    match classify(meta, &String::from_utf8_lossy(&bytes)) {
        Err(error) => Err(error),
        Ok(_) => Err(GhError::Http {
            status,
            message: format!("GitHub answered {status}"),
        }),
    }
}

/// [`classify`] for a body read under `cap` bytes (the reader's bounded
/// GraphQL): longer is `Ok(None)`, before any of it is parsed.
pub fn classify_bounded(
    meta: ResponseMeta,
    bytes: &[u8],
    cap: usize,
) -> Result<Option<Value>, GhError> {
    if bytes.len() > cap {
        return Ok(None);
    }
    classify(meta, &String::from_utf8_lossy(bytes)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::github::rate_limit::rate_limited_wait_secs;

    fn meta(status: u16) -> ResponseMeta {
        ResponseMeta::new(status)
    }

    #[test]
    fn a_request_body_carries_string_variables_and_a_typed_id_array() {
        let body = graphql_body("query($q:String!){}", &[("q", "is:open")], &[]);
        assert_eq!(body["query"], "query($q:String!){}");
        assert_eq!(body["variables"]["q"], "is:open");
        assert!(body["variables"].get("tracked").is_none());

        let tracked = graphql_body("query{}", &[], &["PR_1".into(), "PR_2".into()]);
        assert_eq!(
            tracked["variables"]["tracked"],
            serde_json::json!(["PR_1", "PR_2"])
        );
    }

    #[test]
    fn a_successful_body_comes_back_parsed() {
        let body = classify(meta(200), r#"{"data":{"search":{}}}"#).unwrap();
        assert!(body.pointer("/data/search").is_some());
    }

    #[test]
    fn success_with_a_non_json_body_is_a_parse_error_naming_the_status() {
        let error = classify(meta(200), "<html>nope</html>").unwrap_err();
        assert!(
            matches!(&error, GhError::Parse(message) if message.contains("200")),
            "{error:?}"
        );
    }

    #[test]
    fn unauthorized_is_the_sign_in_error_and_nothing_else() {
        assert_eq!(
            classify(meta(401), r#"{"message":"Bad credentials"}"#).unwrap_err(),
            GhError::NotAuthenticated
        );
    }

    #[test]
    fn a_rate_limit_needs_evidence_and_carries_the_reset() {
        let headers = [
            ("X-RateLimit-Remaining", "0"),
            ("x-ratelimit-reset", "1750"),
        ];
        let limited = ResponseMeta::new(403).with_headers(headers);
        assert_eq!(
            classify(limited, "{}").unwrap_err(),
            GhError::RateLimited {
                reset_epoch: Some(1750),
                retry_after_secs: None,
            }
        );

        // Same status, no evidence: a permission problem, not a wait.
        let refused = classify(meta(403), r#"{"message":"Resource not accessible"}"#).unwrap_err();
        assert!(
            matches!(&refused, GhError::Http { status: 403, message } if message.contains("not accessible")),
            "{refused:?}"
        );

        // The body alone is enough evidence, as GitHub's secondary limits are.
        assert!(matches!(
            classify(
                meta(429),
                r#"{"message":"You have exceeded a secondary rate limit"}"#
            )
            .unwrap_err(),
            GhError::RateLimited { .. }
        ));
    }

    #[test]
    fn a_secondary_limit_carries_retry_after() {
        // 429 with retry-after 300: wait five minutes, not the one-minute floor.
        let meta = ResponseMeta::new(429).with_headers([("Retry-After", "300")]);
        let error = classify(meta, "{}").unwrap_err();
        assert_eq!(
            error,
            GhError::RateLimited {
                reset_epoch: None,
                retry_after_secs: Some(300),
            }
        );
        let GhError::RateLimited {
            reset_epoch,
            retry_after_secs,
        } = error
        else {
            unreachable!()
        };
        assert_eq!(
            rate_limited_wait_secs(reset_epoch, retry_after_secs, 1_000),
            300
        );
        // The HTTP-date form is not guessed at.
        let dated =
            ResponseMeta::new(429).with_headers([("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]);
        assert_eq!(dated.retry_after_secs, None);
    }

    #[test]
    fn a_graphql_rate_limit_in_a_200_keeps_the_headers_reset() {
        let body = r#"{"data":null,"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#;
        let now = 1_000_000;
        for (reset_in, waits) in [(600, 600), (90_000, 900)] {
            let reset = (now + reset_in).to_string();
            let meta = ResponseMeta::new(200).with_headers([
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", reset.as_str()),
            ]);
            let error = classify(meta, body).unwrap_err();
            assert_eq!(
                error,
                GhError::RateLimited {
                    reset_epoch: Some(now + reset_in),
                    retry_after_secs: None,
                }
            );
            if let GhError::RateLimited {
                reset_epoch,
                retry_after_secs,
            } = error
            {
                assert_eq!(
                    rate_limited_wait_secs(reset_epoch, retry_after_secs, now),
                    waits
                );
            }
        }
        // Other GraphQL errors in a 200 are still the query parser's to judge.
        let other = r#"{"data":null,"errors":[{"type":"NOT_FOUND","message":"x"}]}"#;
        assert!(classify(meta(200), other).is_ok());
    }

    #[test]
    fn a_malformed_rate_limit_header_is_ignored_rather_than_fatal() {
        let meta = ResponseMeta::new(403).with_headers([
            ("x-ratelimit-remaining", "not a number"),
            ("x-ratelimit-reset", ""),
        ]);
        assert_eq!(meta.remaining, None);
        assert_eq!(meta.reset_epoch, None);
    }

    #[test]
    fn server_trouble_and_anything_unexpected_keep_their_status() {
        let error = classify(meta(502), "<html>502 Bad Gateway</html>").unwrap_err();
        assert!(
            matches!(&error, GhError::Http { status: 502, message } if message.contains("having trouble (502)")),
            "{error:?}"
        );
        let error = classify(meta(418), "{}").unwrap_err();
        assert!(
            matches!(&error, GhError::Http { status: 418, message } if message.contains("418")),
            "{error:?}"
        );
    }

    #[test]
    fn the_detail_is_githubs_message_bounded() {
        assert_eq!(
            detail(r#"{"message":"Bad credentials"}"#),
            ": Bad credentials"
        );
        assert_eq!(detail("   "), "");
        let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(500));
        assert_eq!(detail(&long).chars().count(), 202);
        assert_eq!(
            detail(r#"{"message":"Server Error\nretry later"}"#),
            ": Server Error"
        );
    }

    #[test]
    fn a_body_that_is_not_githubs_json_message_leaves_the_status_line_alone() {
        let error = classify(meta(502), "<html>upstream is unhappy</html>").unwrap_err();
        assert_eq!(
            error,
            GhError::Http {
                status: 502,
                message: "GitHub is having trouble (502)".into()
            }
        );
        let error = classify(meta(503), "Service Unavailable").unwrap_err();
        assert_eq!(
            error,
            GhError::Http {
                status: 503,
                message: "GitHub is having trouble (503)".into()
            }
        );
        let error = classify(meta(500), r#"{"documentation_url":"x"}"#).unwrap_err();
        assert_eq!(
            error,
            GhError::Http {
                status: 500,
                message: "GitHub is having trouble (500)".into()
            }
        );
    }

    #[test]
    fn githubs_json_message_follows_the_status_line() {
        let error = classify(meta(502), r#"{"message":"Server Error"}"#).unwrap_err();
        assert_eq!(
            error,
            GhError::Http {
                status: 502,
                message: "GitHub is having trouble (502): Server Error".into()
            }
        );
        let error = classify(meta(404), r#"{"message":"Not Found"}"#).unwrap_err();
        assert_eq!(
            error,
            GhError::Http {
                status: 404,
                message: "GitHub returned 404: Not Found".into()
            }
        );
    }
}
