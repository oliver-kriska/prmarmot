//! The two traits Swift implements, and the bridge that lets `prmarmot-core`
//! use them.
//!
//! **Why a bridge at all.** Core's `GithubTransport` is blocking by design:
//! one request per refresh, run on a background thread, no async runtime
//! anywhere (the "don't pull in a runtime you don't use" guardrail from the
//! PRFlow post-mortem). UniFFI's foreign traits, on the other hand, must be
//! `async` — a Swift implementation that blocks would block whatever thread
//! UniFFI called it on, and `URLSession` is callback-based regardless. So the
//! two halves have to meet somewhere, and this is that place: a worker thread
//! runs core's blocking algorithm, and an async loop on this side ferries each
//! request out to Swift and the answer back. No runtime, no `block_on`, no
//! chance of deadlocking a shared executor.
//!
//! **Why Swift is a dumb pipe.** The foreign transport receives a finished URL,
//! a token and a JSON body, and returns whatever the server said. Building the
//! GraphQL body (including the typed `tracked: [ID!]!` array) and deciding what
//! a 403 means stay in Rust, where they are tested once for every front end.
//! See `prmarmot_core::github::response`.

use std::sync::Arc;

use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::github::response::{
    classify, classify_bounded, classify_text, form_encode, graphql_body, ResponseMeta,
};
use prmarmot_core::github::{
    graphql_url, rest_url, AuthTransport as CoreAuthTransport, GhError,
    GithubTransport as CoreTransport, RestTransport as CoreRestTransport, TextBody,
};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::MAX_RESPONSE_BYTES;
use serde_json::Value;

use crate::error::FfiError;

/// One HTTP header, because UniFFI has no map type worth the conversion.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// A finished request: POST `body` to `url` as `token`.
///
/// The implementation adds `Authorization: Bearer <token>`,
/// `Content-Type: application/json`, `Accept: application/json` and a
/// `User-Agent` (GitHub answers a request without one with a silent 403).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct GraphqlRequest {
    pub url: String,
    pub token: String,
    /// The complete JSON request body.
    pub body: String,
    /// What to send as `User-Agent`.
    pub user_agent: String,
}

/// `Debug` prints the request without its token.
impl std::fmt::Debug for GraphqlRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphqlRequest")
            .field("url", &self.url)
            .field("token", &prmarmot_core::github::device_flow::REDACTED)
            .field("body", &self.body)
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

/// A finished REST GET: the query string is already in `url`.
///
/// Only one thing uses this — walking `user/repos` to fill the repository
/// picker — and it stays on REST for the same reason the desktop does: it
/// spends REST budget instead of a GraphQL point.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RestRequest {
    pub url: String,
    pub token: String,
    pub user_agent: String,
}

impl std::fmt::Debug for RestRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestRequest")
            .field("url", &self.url)
            .field("token", &prmarmot_core::github::device_flow::REDACTED)
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

/// What came back. Report the status GitHub sent rather than turning it into
/// an error: this side knows which statuses mean "wait", "sign in again" and
/// "that repository is not visible to you", and Swift does not have to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<Header>,
    pub body: String,
}

/// Sending one request to GitHub. Implemented in Swift with `URLSession`.
///
/// Throw only when there was no answer at all — offline, timed out, cancelled.
/// Any answer, including 401, 403 and 502, belongs in [`HttpResponse`].
///
/// **Cycle rule:** an implementation must not hold a strong reference to the
/// [`crate::client::BoardClient`] it was given to. Rust holds the transport,
/// so a strong reference back is a retain cycle that ARC cannot break and
/// UniFFI cannot see. Use `weak` in Swift. See `ffi/README.md`.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait GithubTransport: Send + Sync {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError>;

    /// GET, for the REST walk behind the repository picker. Same terms as
    /// `send`: return whatever the server said, throw only when there was no
    /// answer.
    async fn get(&self, request: RestRequest) -> Result<HttpResponse, FfiError>;
}

/// One read the diff reader makes, kept under a byte ceiling.
///
/// Send `method` to `url` with `Authorization: Bearer <token>`, `User-Agent:
/// <user_agent>` and every entry of `headers` (which names its own `Accept`,
/// and `Content-Type` when there is a `body`). Keep at most `max_bytes`
/// bytes of the answer: when the server sends more, stop reading and set
/// [`BoundedResponse::over_limit`]. The ceiling is the reader's own memory
/// bound (up to 32 MiB for a whole diff), so reading past it is the one
/// thing an implementation must not do.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct BoundedRequest {
    /// `GET` or `POST`.
    pub method: String,
    pub url: String,
    pub token: String,
    pub user_agent: String,
    pub headers: Vec<Header>,
    /// The JSON body of a `POST`, `None` for a `GET`.
    pub body: Option<String>,
    pub max_bytes: u64,
}

impl std::fmt::Debug for BoundedRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundedRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("token", &prmarmot_core::github::device_flow::REDACTED)
            .field("user_agent", &self.user_agent)
            .field("headers", &self.headers)
            .field("body", &self.body)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

/// What came back for a [`BoundedRequest`]: the status and headers as
/// GitHub sent them, and the body as bytes (a diff need not be UTF-8; Rust
/// decodes it). `over_limit` says the body was longer than `max_bytes`;
/// `body` is then ignored and may be empty or partial.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BoundedResponse {
    pub status: u16,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
    pub over_limit: bool,
}

/// The diff reader's reads: a pull request's JSON, its diff, its files list
/// (GET), and its review threads and Viewed marks (GraphQL `POST`), each
/// under a ceiling. Implemented in Swift with `URLSession`, on the same
/// terms as [`GithubTransport`]: throw only when there was no answer, and
/// obey the same cycle rule. A separate trait, so a transport that serves
/// only the board keeps compiling; one `URLSession` class can conform to
/// both.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait ReaderTransport: Send + Sync {
    async fn fetch(&self, request: BoundedRequest) -> Result<BoundedResponse, FfiError>;
}

/// Where the API token comes from, asked once per fetch.
///
/// On iPad this reads the keychain and, when the device-flow token is close to
/// expiry, refreshes it — which is why it is `async` and why it may throw
/// [`FfiError::NotAuthenticated`] to mean "show the sign-in screen".
///
/// The same cycle rule as [`GithubTransport`] applies.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait TokenSource: Send + Sync {
    async fn token(&self) -> Result<String, FfiError>;
}

/// A form POST: the unauthenticated half of the OAuth Device Flow.
///
/// Requesting a code, polling for a token and refreshing one take no token at
/// all — that is precisely why PR Marmot needs no server and no client secret.
/// The body is already `application/x-www-form-urlencoded`; send it with
/// `Accept: application/json`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FormRequest {
    pub url: String,
    pub body: String,
    pub user_agent: String,
}

/// Sending one form POST. Implemented in Swift with `URLSession`, on the same
/// terms as [`GithubTransport`]: throw only when there was no answer, and
/// obey the same cycle rule.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait AuthTransport: Send + Sync {
    async fn post_form(&self, request: FormRequest) -> Result<HttpResponse, FfiError>;
}

/// What the worker thread asks for, and what it gets back.
type Answer = Result<Value, GhError>;

/// A request on its way out. One channel carries both kinds, so the worker
/// thread's two traits share one loop and one termination protocol.
enum Outgoing {
    Graphql(GraphqlRequest),
    Rest(RestRequest),
}

/// What the fetch thread sends the async loop: a request to serve, or word
/// of its progress for a [`crate::FetchObserver`]. One channel, so progress
/// reaches Swift in order with the requests and from the same loop.
enum Wire {
    Call(Call<Outgoing>),
    /// A reader read: answered by the [`ReaderTransport`], decoded on the
    /// worker thread.
    Bounded(Call<BoundedRequest, BoundedResponse>),
    Progress(prmarmot_core::board::FetchProgress),
}

/// One blocking call waiting on an async answer. Generic over the request so
/// the GraphQL and the form-POST bridges are the same machinery twice, not two
/// different ideas.
struct Call<Req, A = Value> {
    request: Req,
    reply: async_channel::Sender<Result<A, GhError>>,
}

/// The blocking half: hand the request to the async loop and wait. `wrap`
/// puts the call in whatever the channel carries.
fn ask<Req, A, M>(
    calls: &async_channel::Sender<M>,
    request: Req,
    wrap: impl FnOnce(Call<Req, A>) -> M,
) -> Result<A, GhError> {
    let (reply, answers) = async_channel::bounded(1);
    // A closed channel means the async side gave up (the task was cancelled);
    // the worker should stop with an error rather than hang.
    let cancelled = || GhError::Network("the request was cancelled".into());
    calls
        .send_blocking(wrap(Call { request, reply }))
        .map_err(|_| cancelled())?;
    answers.recv_blocking().map_err(|_| cancelled())?
}

/// The `prmarmot-core` transport the worker thread sees. Every call blocks
/// until [`run_wire`]'s loop has been round the foreign transport and back.
#[derive(Clone)]
struct Bridged {
    calls: async_channel::Sender<Wire>,
    url: String,
    host: String,
    token: String,
    user_agent: String,
    /// Whether a [`ReaderTransport`] serves the reader's reads. Without one
    /// they keep core's refusal and never cross to Swift.
    reads: bool,
}

impl Bridged {
    /// One capped read through the [`ReaderTransport`], with the headers
    /// GitHub's REST and GraphQL APIs expect.
    fn bounded(
        &self,
        method: &str,
        url: String,
        accept: &str,
        body: Option<String>,
        cap: usize,
    ) -> Result<(ResponseMeta, Vec<u8>, bool), GhError> {
        let mut headers = vec![
            Header {
                name: "Accept".into(),
                value: accept.into(),
            },
            Header {
                name: "X-GitHub-Api-Version".into(),
                value: "2022-11-28".into(),
            },
        ];
        if body.is_some() {
            headers.push(Header {
                name: "Content-Type".into(),
                value: "application/json".into(),
            });
        }
        let response = ask(
            &self.calls,
            BoundedRequest {
                method: method.into(),
                url,
                token: self.token.clone(),
                user_agent: self.user_agent.clone(),
                headers,
                body,
                max_bytes: cap as u64,
            },
            Wire::Bounded,
        )?;
        let meta = ResponseMeta::new(response.status).with_headers(
            response
                .headers
                .iter()
                .map(|header| (header.name.as_str(), header.value.as_str())),
        );
        let over = response.over_limit;
        Ok((meta, response.body, over))
    }
}

impl CoreTransport for Bridged {
    fn graphql(&self, query: &str, variables: &[(&str, &str)]) -> Answer {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(&self, query: &str, variables: &[(&str, &str)], ids: &[String]) -> Answer {
        let body = graphql_body(query, variables, ids).to_string();
        ask(
            &self.calls,
            Outgoing::Graphql(GraphqlRequest {
                url: self.url.clone(),
                token: self.token.clone(),
                body,
                user_agent: self.user_agent.clone(),
            }),
            Wire::Call,
        )
    }

    fn graphql_bounded(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Option<Value>, GhError> {
        if !self.reads {
            return Err(GhError::Parse("this sign-in cannot read reviews".into()));
        }
        let cap = max_bytes.min(MAX_RESPONSE_BYTES);
        let body = graphql_body(query, variables, &[]).to_string();
        let (meta, bytes, over) = self.bounded(
            "POST",
            self.url.clone(),
            "application/json",
            Some(body),
            cap,
        )?;
        if over {
            return Ok(None);
        }
        classify_bounded(meta, &bytes, cap)
    }
}

impl CoreRestTransport for Bridged {
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Answer {
        let mut url = rest_url(&self.host, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&form_encode(query));
        }
        ask(
            &self.calls,
            Outgoing::Rest(RestRequest {
                url,
                token: self.token.clone(),
                user_agent: self.user_agent.clone(),
            }),
            Wire::Call,
        )
    }

    fn get_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<TextBody, GhError> {
        if !self.reads {
            return Err(GhError::Parse(
                "this sign-in cannot read changes as text".into(),
            ));
        }
        let mut url = rest_url(&self.host, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&form_encode(query));
        }
        let cap = max_bytes.min(MAX_RESPONSE_BYTES);
        let (meta, bytes, over) = self.bounded("GET", url, accept, None, cap)?;
        if over {
            return Ok(TextBody::TooLarge);
        }
        classify_text(meta, bytes, cap)
    }
}

impl Bridged {
    fn provider(&self) -> GithubProvider {
        let wire = Arc::new(self.clone());
        GithubProvider::new(wire.clone(), Some(wire))
    }

    /// Pass a fetch's progress to the loop. A loop that has gone (the task
    /// was cancelled) drops it; the next request then fails the fetch.
    fn report(&self, event: prmarmot_core::board::FetchProgress) {
        let _ = self.calls.send_blocking(Wire::Progress(event));
    }
}

/// The same, for the device flow's unauthenticated form POSTs.
struct BridgedAuth {
    calls: async_channel::Sender<Call<FormRequest>>,
    user_agent: String,
}

impl CoreAuthTransport for BridgedAuth {
    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Answer {
        ask(
            &self.calls,
            FormRequest {
                url: url.to_owned(),
                body: form_encode(fields),
                user_agent: self.user_agent.clone(),
            },
            |call| call,
        )
    }
}

/// Run one blocking core operation, with its GitHub calls served by the
/// foreign transport.
///
/// `work` is core's own code — `fetch_board_scoped_with_tracked`,
/// `fetch_more_board_scoped`, `fetch_tracked` — unchanged and still blocking.
/// It runs on its own thread for the length of one fetch. Each of those makes
/// exactly one request today, but nothing here assumes that.
#[cfg(test)]
pub(crate) async fn run<T, F>(
    transport: Arc<dyn GithubTransport>,
    tokens: Arc<dyn TokenSource>,
    host: &str,
    user_agent: &str,
    work: F,
) -> Result<T, FfiError>
where
    F: FnOnce(&dyn CoreTransport) -> Result<T, GhError> + Send + 'static,
    T: Send + 'static,
{
    run_wire(
        transport,
        None,
        tokens,
        host,
        user_agent,
        move |wire| work(wire),
        |_| {},
    )
    .await
}

/// [`run`] for a fetch that reports its progress: `work` gets a reporter to
/// hand core's `fetch_view_with_progress`, and `on_progress` is called with
/// each event on this async side — in order with the requests, from the loop
/// that calls the foreign transport, never from the fetch thread.
pub(crate) async fn run_with_progress<T, F, P>(
    transport: Arc<dyn GithubTransport>,
    tokens: Arc<dyn TokenSource>,
    host: &str,
    user_agent: &str,
    work: F,
    on_progress: P,
) -> Result<T, FfiError>
where
    F: FnOnce(
            &dyn Provider,
            &mut dyn FnMut(prmarmot_core::board::FetchProgress),
        ) -> Result<T, GhError>
        + Send
        + 'static,
    T: Send + 'static,
    P: FnMut(prmarmot_core::board::FetchProgress) + Send,
{
    run_wire(
        transport,
        None,
        tokens,
        host,
        user_agent,
        move |wire| {
            let mut report = |event| wire.report(event);
            work(&wire.provider(), &mut report)
        },
        on_progress,
    )
    .await
}

/// One semantic operation. The foreign protocol stays unchanged: GitHub's
/// provider chooses GraphQL or REST and the bridge only sends it.
pub(crate) async fn run_provider<T, F>(
    transport: Arc<dyn GithubTransport>,
    tokens: Arc<dyn TokenSource>,
    host: &str,
    user_agent: &str,
    work: F,
) -> Result<T, FfiError>
where
    F: FnOnce(&dyn Provider) -> Result<T, GhError> + Send + 'static,
    T: Send + 'static,
{
    run_wire(
        transport,
        None,
        tokens,
        host,
        user_agent,
        move |wire| work(&wire.provider()),
        |_| {},
    )
    .await
}

/// One reader operation: the board's transport for anything unbounded, and
/// the [`ReaderTransport`] for the reader's capped reads.
pub(crate) async fn run_reader<T, F>(
    transport: Arc<dyn GithubTransport>,
    reader: Arc<dyn ReaderTransport>,
    tokens: Arc<dyn TokenSource>,
    host: &str,
    user_agent: &str,
    work: F,
) -> Result<T, FfiError>
where
    F: FnOnce(&dyn Provider) -> Result<T, GhError> + Send + 'static,
    T: Send + 'static,
{
    run_wire(
        transport,
        Some(reader),
        tokens,
        host,
        user_agent,
        move |wire| work(&wire.provider()),
        |_| {},
    )
    .await
}

/// The machinery both of those are. The worker thread gets one object that is
/// core's GraphQL transport and its REST transport at once; which half the
/// caller uses is the caller's business.
async fn run_wire<T, F, P>(
    transport: Arc<dyn GithubTransport>,
    reader: Option<Arc<dyn ReaderTransport>>,
    tokens: Arc<dyn TokenSource>,
    host: &str,
    user_agent: &str,
    work: F,
    mut on_progress: P,
) -> Result<T, FfiError>
where
    F: FnOnce(&Bridged) -> Result<T, GhError> + Send + 'static,
    T: Send + 'static,
    P: FnMut(prmarmot_core::board::FetchProgress) + Send,
{
    // One token per fetch: a refresh mid-board would be worse than a retry.
    let token = tokens.token().await?;
    let url = graphql_url(host);
    let reads = reader.is_some();
    let user_agent = user_agent.to_owned();

    let (calls, requests) = async_channel::bounded::<Wire>(1);
    let (finished, outcome) = async_channel::bounded::<Result<T, GhError>>(1);
    let host = host.to_owned();

    std::thread::Builder::new()
        .name("prmarmot-fetch".into())
        .spawn(move || {
            let bridged = Bridged {
                calls,
                url,
                host,
                token,
                user_agent,
                reads,
            };
            let result = work(&bridged);
            // Dropping the transport closes the request channel, which is how
            // the loop below learns there is nothing more to serve. It has to
            // happen before the result is sent, or the loop would wait on a
            // channel nobody will close.
            drop(bridged);
            let _ = finished.send_blocking(result);
        })
        .map_err(|e| FfiError::Network {
            message: format!("could not start the fetch: {e}"),
        })?;

    while let Ok(wire) = requests.recv().await {
        match wire {
            Wire::Call(call) => {
                let answer = serve(transport.as_ref(), call.request).await;
                if call.reply.send(answer).await.is_err() {
                    break;
                }
            }
            Wire::Bounded(call) => {
                let answer = match &reader {
                    Some(reader) => reader.fetch(call.request).await.map_err(GhError::from),
                    // `Bridged` never sends one without a reader transport.
                    None => Err(GhError::Parse("this sign-in cannot read changes".into())),
                };
                if call.reply.send(answer).await.is_err() {
                    break;
                }
            }
            Wire::Progress(event) => on_progress(event),
        }
    }

    match outcome.recv().await {
        Ok(result) => result.map_err(FfiError::from),
        Err(_) => Err(FfiError::Network {
            message: "the fetch stopped before it finished".into(),
        }),
    }
}

/// One round trip: ask Swift, then decide what the answer means.
async fn serve(transport: &dyn GithubTransport, request: Outgoing) -> Answer {
    read(match request {
        Outgoing::Graphql(request) => transport.send(request).await,
        Outgoing::Rest(request) => transport.get(request).await,
    })
}

/// Run one blocking device-flow operation over the foreign form transport.
///
/// Separate from [`run`] because these endpoints take no token: there is
/// nothing to ask a `TokenSource` for, which is the whole point of the device
/// flow. The loop is the same one, over a different request type.
pub(crate) async fn run_auth<T, F>(
    transport: Arc<dyn AuthTransport>,
    user_agent: &str,
    work: F,
) -> Result<T, FfiError>
where
    F: FnOnce(&dyn CoreAuthTransport) -> Result<T, GhError> + Send + 'static,
    T: Send + 'static,
{
    let user_agent = user_agent.to_owned();
    let (calls, requests) = async_channel::bounded::<Call<FormRequest>>(1);
    let (finished, outcome) = async_channel::bounded::<Result<T, GhError>>(1);

    std::thread::Builder::new()
        .name("prmarmot-device-flow".into())
        .spawn(move || {
            let bridged = BridgedAuth { calls, user_agent };
            let result = work(&bridged);
            drop(bridged);
            let _ = finished.send_blocking(result);
        })
        .map_err(|e| FfiError::Network {
            message: format!("could not start the sign-in: {e}"),
        })?;

    while let Ok(call) = requests.recv().await {
        let answer = read(transport.post_form(call.request).await);
        if call.reply.send(answer).await.is_err() {
            break;
        }
    }

    match outcome.recv().await {
        Ok(result) => result.map_err(FfiError::from),
        Err(_) => Err(FfiError::Network {
            message: "the sign-in stopped before it finished".into(),
        }),
    }
}

/// What a finished response means. Shared by both bridges so a 401 from the
/// token endpoint and a 401 from GraphQL are the same error.
fn read(answer: Result<HttpResponse, FfiError>) -> Answer {
    let response = answer.map_err(GhError::from)?;
    let headers: Vec<(&str, &str)> = response
        .headers
        .iter()
        .map(|header| (header.name.as_str(), header.value.as_str()))
        .collect();
    let meta = ResponseMeta::new(response.status).with_headers(headers);
    classify(meta, &response.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A transport that answers from a script, and records what it was asked.
    struct Scripted {
        answers: Mutex<Vec<Result<HttpResponse, FfiError>>>,
        seen: Mutex<Vec<GraphqlRequest>>,
        rest: Mutex<Vec<RestRequest>>,
    }

    impl Scripted {
        fn new(answers: Vec<Result<HttpResponse, FfiError>>) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers),
                seen: Mutex::new(Vec::new()),
                rest: Mutex::new(Vec::new()),
            })
        }

        fn next(&self) -> Result<HttpResponse, FfiError> {
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                return Err(FfiError::Network {
                    message: "the script ran out".into(),
                });
            }
            answers.remove(0)
        }
    }

    #[async_trait::async_trait]
    impl GithubTransport for Scripted {
        async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
            self.seen.lock().unwrap().push(request);
            self.next()
        }

        async fn get(&self, request: RestRequest) -> Result<HttpResponse, FfiError> {
            self.rest.lock().unwrap().push(request);
            self.next()
        }
    }

    struct FixedToken(&'static str);

    #[async_trait::async_trait]
    impl TokenSource for FixedToken {
        async fn token(&self) -> Result<String, FfiError> {
            if self.0.is_empty() {
                return Err(FfiError::NotAuthenticated);
            }
            Ok(self.0.to_owned())
        }
    }

    fn ok(body: &str) -> Result<HttpResponse, FfiError> {
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: body.to_owned(),
        })
    }

    #[test]
    fn a_blocking_core_call_is_served_by_the_async_foreign_transport() {
        let transport = Scripted::new(vec![ok(r#"{"data":{"ok":true}}"#)]);
        let seen = transport.clone();
        let out: Value = futures::executor::block_on(run(
            transport,
            Arc::new(FixedToken("ghu_x")),
            "github.com",
            "prmarmot-test/0",
            |core| core.graphql("query($q:String!){ok}", &[("q", "is:open")]),
        ))
        .unwrap();
        assert_eq!(out["data"]["ok"], true);

        let seen = seen.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].url, "https://api.github.com/graphql");
        assert_eq!(seen[0].token, "ghu_x");
        let body: Value = serde_json::from_str(&seen[0].body).unwrap();
        assert_eq!(body["variables"]["q"], "is:open");
    }

    #[test]
    fn several_requests_in_one_operation_are_served_in_order() {
        let transport = Scripted::new(vec![ok(r#"{"n":1}"#), ok(r#"{"n":2}"#)]);
        let out: Vec<i64> = futures::executor::block_on(run(
            transport,
            Arc::new(FixedToken("t")),
            "github.com",
            "prmarmot-test/0",
            |core| {
                let first = core.graphql("a", &[])?;
                let second = core.graphql("b", &[])?;
                Ok(vec![
                    first["n"].as_i64().unwrap(),
                    second["n"].as_i64().unwrap(),
                ])
            },
        ))
        .unwrap();
        assert_eq!(out, vec![1, 2]);
    }

    #[test]
    fn the_host_decides_the_endpoint() {
        let transport = Scripted::new(vec![ok("{}")]);
        let seen = transport.clone();
        let _: Value = futures::executor::block_on(run(
            transport,
            Arc::new(FixedToken("t")),
            "ghe.acme.test",
            "prmarmot-test/0",
            |core| core.graphql("q", &[]),
        ))
        .unwrap();
        assert_eq!(
            seen.seen.lock().unwrap()[0].url,
            "https://ghe.acme.test/api/graphql"
        );
    }

    #[test]
    fn no_token_means_no_request_at_all() {
        let transport = Scripted::new(vec![ok("{}")]);
        let seen = transport.clone();
        let error = futures::executor::block_on(run(
            transport,
            Arc::new(FixedToken("")),
            "github.com",
            "prmarmot-test/0",
            |core| core.graphql("q", &[]),
        ))
        .unwrap_err();
        assert_eq!(error, FfiError::NotAuthenticated);
        assert!(seen.seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_secondary_limit_and_a_graphql_limit_carry_what_github_said() {
        let header = |name: &str, value: &str| Header {
            name: name.into(),
            value: value.into(),
        };
        let secondary = Ok(HttpResponse {
            status: 429,
            headers: vec![header("Retry-After", "300")],
            body: r#"{"message":"You have exceeded a secondary rate limit"}"#.into(),
        });
        let spent = Ok(HttpResponse {
            status: 200,
            headers: vec![
                header("x-ratelimit-remaining", "0"),
                header("x-ratelimit-reset", "1600"),
            ],
            body: r#"{"data":null,"errors":[{"type":"RATE_LIMITED","message":"x"}]}"#.into(),
        });
        let first = |response| {
            futures::executor::block_on(run(
                Scripted::new(vec![response]),
                Arc::new(FixedToken("t")),
                "github.com",
                "prmarmot-test/0",
                |core| core.graphql("q", &[]),
            ))
            .unwrap_err()
        };
        assert_eq!(
            first(secondary),
            FfiError::RateLimited {
                reset_epoch: None,
                retry_after_secs: Some(300),
            }
        );
        assert_eq!(
            first(spent),
            FfiError::RateLimited {
                reset_epoch: Some(1600),
                retry_after_secs: None,
            }
        );
    }

    #[test]
    fn github_statuses_are_read_on_this_side_of_the_boundary() {
        let limited = Ok(HttpResponse {
            status: 403,
            headers: vec![
                Header {
                    name: "x-ratelimit-remaining".into(),
                    value: "0".into(),
                },
                Header {
                    name: "X-RateLimit-Reset".into(),
                    value: "1750".into(),
                },
            ],
            body: "{}".into(),
        });
        let error = futures::executor::block_on(run(
            Scripted::new(vec![limited]),
            Arc::new(FixedToken("t")),
            "github.com",
            "prmarmot-test/0",
            |core| core.graphql("q", &[]),
        ))
        .unwrap_err();
        assert_eq!(
            error,
            FfiError::RateLimited {
                reset_epoch: Some(1750),
                retry_after_secs: None,
            }
        );

        let unauthorized = Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        });
        let error = futures::executor::block_on(run(
            Scripted::new(vec![unauthorized]),
            Arc::new(FixedToken("t")),
            "github.com",
            "prmarmot-test/0",
            |core| core.graphql("q", &[]),
        ))
        .unwrap_err();
        assert_eq!(error, FfiError::NotAuthenticated);
    }

    #[test]
    fn a_transport_that_throws_reaches_the_caller_unchanged() {
        let error = futures::executor::block_on(run(
            Scripted::new(vec![Err(FfiError::Network {
                message: "the network connection was lost".into(),
            })]),
            Arc::new(FixedToken("t")),
            "github.com",
            "prmarmot-test/0",
            |core| core.graphql("q", &[]),
        ))
        .unwrap_err();
        assert_eq!(
            error,
            FfiError::Network {
                message: "the network connection was lost".into()
            }
        );
    }
}
