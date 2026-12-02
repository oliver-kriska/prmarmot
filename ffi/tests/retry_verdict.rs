//! `BoardClient::is_transient` end to end: a Swift-shaped transport answers
//! the way GitHub would, the call fails, and the error Swift catches gets the
//! answer core's `GhError::is_transient` gave the error behind it — the rule
//! the desktop schedules its automatic retry by.

use std::sync::{Arc, Mutex};

use prmarmot_core::github::GhError;
use prmarmot_ffi::{
    BoardClient, BoardScope, BoardSettings, ClientConfig, FfiError, GithubTransport,
    GraphqlRequest, Header, HttpResponse, Mode, RestRequest, TokenSource,
};

const NOW: i64 = 1_785_067_200;

/// What the transport does with the next request: answer with a status and a
/// body, or throw the way `URLSession` does when there was no answer at all.
#[derive(Clone)]
enum Reply {
    Answer(u16, String),
    Throw(FfiError),
}

struct Scripted {
    reply: Mutex<Reply>,
}

impl Scripted {
    fn new(reply: Reply) -> Arc<Self> {
        Arc::new(Self {
            reply: Mutex::new(reply),
        })
    }

    fn then(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    fn respond(&self) -> Result<HttpResponse, FfiError> {
        match self.reply.lock().unwrap().clone() {
            Reply::Answer(status, body) => Ok(HttpResponse {
                status,
                headers: vec![Header {
                    name: "x-ratelimit-remaining".into(),
                    value: "4999".into(),
                }],
                body,
            }),
            Reply::Throw(error) => Err(error),
        }
    }
}

#[async_trait::async_trait]
impl GithubTransport for Scripted {
    async fn send(&self, _: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        self.respond()
    }

    async fn get(&self, _: RestRequest) -> Result<HttpResponse, FfiError> {
        self.respond()
    }
}

struct Token;

#[async_trait::async_trait]
impl TokenSource for Token {
    async fn token(&self) -> Result<String, FfiError> {
        Ok("ghu_offline".into())
    }
}

fn client(transport: Arc<Scripted>) -> Arc<BoardClient> {
    BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        transport,
        Arc::new(Token),
    )
}

fn settings() -> BoardSettings {
    BoardSettings {
        stale_after_days: 3,
        ..prmarmot_ffi::default_board_settings()
    }
}

fn answer(status: u16, body: &str) -> Reply {
    Reply::Answer(status, body.into())
}

/// The authored fixture with a second page behind it, so `load_more` has
/// somewhere to go.
fn paged_board() -> Reply {
    let path = format!(
        "{}/../core/tests/fixtures/authored_response.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    raw["data"]["search"]["issueCount"] = serde_json::json!(40);
    raw["data"]["search"]["pageInfo"] =
        serde_json::json!({ "hasNextPage": true, "endCursor": "page-2" });
    Reply::Answer(200, raw.to_string())
}

fn http(status: u16) -> GhError {
    GhError::Http {
        status,
        message: String::new(),
    }
}

/// Every class a Swift transport can bring about, through `fetch_board`.
/// Each expected value is core's own verdict on a `GhError` of that class,
/// never a literal: the test pins agreement, not a second copy of the rule.
/// (`Timeout` and `Storage` cannot come from a foreign transport — it throws
/// `FfiError`, which reaches core as `Network` — so the unit tests in
/// `client.rs` cover those two through the same recording path.)
#[test]
fn a_failed_fetch_tells_swift_what_core_said_about_retrying_it() {
    let classes = [
        (
            "5xx",
            answer(503, "<html>503 Service Unavailable</html>"),
            http(503),
        ),
        (
            "cut-off 502",
            answer(502, "<html>502 Bad Gateway</html>"),
            http(502),
        ),
        (
            "cut-off 504",
            answer(504, "<html>504 Gateway Timeout</html>"),
            http(504),
        ),
        (
            "4xx 404",
            answer(404, r#"{"message":"Not Found"}"#),
            http(404),
        ),
        (
            "4xx 403 without a rate limit",
            answer(
                403,
                r#"{"message":"Resource not accessible by integration"}"#,
            ),
            http(403),
        ),
        (
            "4xx 422",
            answer(422, r#"{"message":"Validation Failed"}"#),
            http(422),
        ),
        (
            "network",
            Reply::Throw(FfiError::Network {
                message: "The Internet connection appears to be offline.".into(),
            }),
            GhError::Network(String::new()),
        ),
        (
            "parse",
            answer(200, "<html>not json</html>"),
            GhError::Parse(String::new()),
        ),
        (
            "rate limit",
            answer(429, r#"{"message":"API rate limit exceeded"}"#),
            GhError::RateLimited {
                reset_epoch: None,
                retry_after_secs: None,
            },
        ),
        (
            "not signed in",
            answer(401, r#"{"message":"Bad credentials"}"#),
            GhError::NotAuthenticated,
        ),
        (
            "GraphQL error about the query",
            answer(
                200,
                r#"{"data":null,"errors":[{"message":"Field 'nope' doesn't exist on type 'Query'"}]}"#,
            ),
            GhError::GraphqlErrors(vec!["Field 'nope' doesn't exist on type 'Query'".into()]),
        ),
    ];
    for (class, reply, behind) in classes {
        let client = client(Scripted::new(reply));
        let caught = futures::executor::block_on(client.fetch_board(
            Mode::Authored,
            BoardScope::AllRepositories,
            settings(),
            NOW,
        ))
        .unwrap_err();
        assert_eq!(
            client.is_transient(caught.clone()),
            behind.is_transient(),
            "{class}: {caught:?}"
        );
    }
}

/// Before this, Swift saw the same case for both and could not apply the
/// desktop's rule: a 503 and a 404 are each `FfiError.network`.
#[test]
fn a_server_error_and_a_refusal_look_alike_to_swift_but_are_judged_apart() {
    let transport = Scripted::new(answer(503, "<html>503</html>"));
    let client = client(transport.clone());
    let fetch = || {
        futures::executor::block_on(client.fetch_board(
            Mode::Authored,
            BoardScope::AllRepositories,
            settings(),
            NOW,
        ))
        .unwrap_err()
    };
    let server = fetch();
    transport.then(answer(404, r#"{"message":"Not Found"}"#));
    let refused = fetch();
    assert!(matches!(server, FfiError::Network { .. }), "{server:?}");
    assert!(matches!(refused, FfiError::Network { .. }), "{refused:?}");
    assert!(client.is_transient(server));
    assert!(!client.is_transient(refused));
}

/// The tracked fetches, All open and Load more record their failures too.
#[test]
fn every_fetch_records_its_verdict() {
    let fail = || answer(503, "<html>503</html>");
    let observerless = client(Scripted::new(fail()));
    let caught = futures::executor::block_on(observerless.fetch_board_tracking(
        Mode::Review,
        BoardScope::AllRepositories,
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap_err();
    assert!(observerless.is_transient(caught));

    let all_open = client(Scripted::new(answer(404, r#"{"message":"Not Found"}"#)));
    let caught = futures::executor::block_on(all_open.fetch_all_open(
        "octo/repo".into(),
        Vec::new(),
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap_err();
    assert!(!all_open.is_transient(caught.clone()), "{caught:?}");

    let transport = Scripted::new(paged_board());
    let paging = client(transport.clone());
    futures::executor::block_on(paging.fetch_board(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap();
    assert!(paging.has_more(Mode::Authored));
    transport.then(fail());
    let caught = futures::executor::block_on(paging.load_more(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert!(paging.is_transient(caught));
}

/// What the iPad must handle on its side: its own cancellation, thrown by its
/// transport, reaches core as a network failure and counts as transient —
/// the same as on the desktop. `Invalid`, which never reached GitHub, does not.
#[test]
fn the_transports_own_errors_count_as_network_failures() {
    let cancelled = FfiError::Network {
        message: "The refresh was cancelled.".into(),
    };
    let client = client(Scripted::new(Reply::Throw(cancelled)));
    let caught = futures::executor::block_on(client.fetch_board(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert!(client.is_transient(caught));

    let nothing_yet = client.clone();
    let invalid = futures::executor::block_on(nothing_yet.load_more(
        Mode::Review,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert!(matches!(invalid, FfiError::Invalid { .. }), "{invalid:?}");
    assert!(!client.is_transient(invalid));
}
