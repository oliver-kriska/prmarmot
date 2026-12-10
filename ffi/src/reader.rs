//! The diff reader's data layer for the iPad (hub 1517, Job 1).
//!
//! Core reads a pull request's changes on a worker thread, as the desktop
//! does; the capped reads cross to Swift through [`ReaderTransport`].
//! Everything here is additive: [`crate::BoardClient`] and the board's
//! foreign traits are unchanged.

use std::sync::Arc;

use prmarmot_core::github::diff::{self, ReaderError};
use prmarmot_core::github::GhError;
use prmarmot_core::reader::comparison::{PullIdentity, PullState};

use crate::client::ClientConfig;
use crate::error::FfiError;
use crate::transport::{self, GithubTransport, ReaderTransport, TokenSource};

/// Where a pull request stands, as GitHub said when it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderPullState {
    Open,
    Closed,
    Merged,
    /// A state GitHub has never been known to send. Treat as open: it never
    /// retires a saved reading place.
    Unknown,
}

impl From<PullState> for ReaderPullState {
    fn from(state: PullState) -> Self {
        match state {
            PullState::Open => Self::Open,
            PullState::Closed => Self::Closed,
            PullState::Merged => Self::Merged,
            PullState::Unknown => Self::Unknown,
        }
    }
}

/// A pull request's identity and current revision: the reader's first read.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderPullIdentity {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    /// GitHub's node ID: the key a reading place is stored under.
    pub node_id: String,
    pub title: String,
    pub html_url: String,
    pub state: ReaderPullState,
    /// "Closed" or "Merged" to show beside the identity (core's wording,
    /// the desktop's label); `None` while open.
    pub state_label: Option<String>,
    pub base_ref: String,
    pub head_ref: String,
    /// The two commits the comparison is between.
    pub base_oid: String,
    pub head_oid: String,
    /// GitHub's count of changed files, before any of them is read.
    pub changed_files: u64,
    /// The author's login, when GitHub sent one.
    pub author: Option<String>,
}

impl From<PullIdentity> for ReaderPullIdentity {
    fn from(pull: PullIdentity) -> Self {
        Self {
            state_label: pull.state.label().map(str::to_owned),
            state: pull.state.into(),
            repo: pull.repo,
            number: pull.number,
            node_id: pull.node_id,
            title: pull.title,
            html_url: pull.html_url,
            base_ref: pull.base_ref,
            head_ref: pull.head_ref,
            base_oid: pull.base_oid,
            head_oid: pull.head_oid,
            changed_files: pull.changed_files as u64,
            author: pull.author,
        }
    }
}

impl ReaderPullIdentity {
    /// Core's identity, for a session opened from one read moments ago.
    pub(crate) fn into_core(self) -> PullIdentity {
        PullIdentity {
            repo: self.repo,
            number: self.number,
            node_id: self.node_id,
            title: self.title,
            html_url: self.html_url,
            state: match self.state {
                ReaderPullState::Open => PullState::Open,
                ReaderPullState::Closed => PullState::Closed,
                ReaderPullState::Merged => PullState::Merged,
                ReaderPullState::Unknown => PullState::Unknown,
            },
            base_ref: self.base_ref,
            head_ref: self.head_ref,
            base_oid: self.base_oid,
            head_oid: self.head_oid,
            changed_files: self.changed_files as usize,
            author: self.author,
        }
    }
}

/// A reader error that is not GitHub's, on the existing [`FfiError`] cases:
/// a new case would break every exhaustive `switch` in Swift.
pub(crate) fn reader_error(error: ReaderError) -> FfiError {
    match error {
        ReaderError::Gh(error) => error.into(),
        ReaderError::TooLarge => FfiError::Parse {
            message: "the answer was larger than the reader keeps".into(),
        },
        ReaderError::TooManyFiles => FfiError::Parse {
            message: "GitHub would not produce one diff for this many files".into(),
        },
        ReaderError::Invalid(message) => FfiError::Invalid { message },
        ReaderError::Cancelled => FfiError::Network {
            message: "the read was cancelled".into(),
        },
        ReaderError::Changed => FfiError::Network {
            message: "the pull request changed while its files were loading".into(),
        },
    }
}

/// Split a reader result so GitHub's own errors travel the bridge as
/// `GhError` and the reader's stay intact for [`reader_error`].
pub(crate) fn lift<T>(result: Result<T, ReaderError>) -> Result<Result<T, ReaderError>, GhError> {
    match result {
        Err(ReaderError::Gh(error)) => Err(error),
        other => Ok(other),
    }
}

/// The diff reader's reads for one signed-in account.
///
/// Give it the board's transport and token source, and a [`ReaderTransport`]
/// for the capped reads (the same `URLSession` class can conform to both).
#[derive(uniffi::Object)]
pub struct ReaderClient {
    transport: Arc<dyn GithubTransport>,
    reader: Arc<dyn ReaderTransport>,
    tokens: Arc<dyn TokenSource>,
    config: ClientConfig,
}

#[uniffi::export]
impl ReaderClient {
    #[uniffi::constructor]
    pub fn new(
        config: ClientConfig,
        transport: Arc<dyn GithubTransport>,
        reader: Arc<dyn ReaderTransport>,
        tokens: Arc<dyn TokenSource>,
    ) -> Arc<Self> {
        Arc::new(Self {
            transport,
            reader,
            tokens,
            config,
        })
    }

    /// `owner/name#number`'s identity and current revision: one REST read
    /// of at most 1 MiB. A pull request this account cannot see throws
    /// [`FfiError::PullRequestNotFound`] or the status GitHub sent.
    pub async fn pull_identity(
        &self,
        repo: String,
        number: u64,
    ) -> Result<ReaderPullIdentity, FfiError> {
        self.run(move |provider| {
            let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
                provider.get_text(path, query, accept, max)
            };
            lift(diff::fetch_identity(&get, &repo, number))
        })
        .await
        .map(ReaderPullIdentity::from)
    }

    /// Open a reader on `owner/name#number`: the whole diff when GitHub will
    /// produce it, else the paged files list, each file admitted by the
    /// desktop's rules. `known`: an identity [`Self::pull_identity`] read
    /// moments ago (Open PR…), so it is not read again. `cancel` stops the
    /// work between requests and files. A failure GitHub or the reader
    /// gave comes back worded, not thrown; only a bridge failure throws.
    pub async fn open_session(
        self: Arc<Self>,
        repo: String,
        number: u64,
        known: Option<ReaderPullIdentity>,
        cancel: Arc<crate::reader_session::ReaderCancel>,
    ) -> Result<crate::reader_session::ReaderOpen, FfiError> {
        crate::reader_session::open(self, repo, number, known, cancel).await
    }
}

impl ReaderClient {
    /// `work` on the worker thread with the reader's provider; only the
    /// bridge's own failures (no token, the transport gone) are errors.
    pub(crate) async fn run_raw<T, F>(&self, work: F) -> Result<T, FfiError>
    where
        F: FnOnce(&dyn prmarmot_core::provider::Provider) -> T + Send + 'static,
        T: Send + 'static,
    {
        transport::run_reader(
            self.transport.clone(),
            self.reader.clone(),
            self.tokens.clone(),
            &self.config.host,
            &self.config.user_agent,
            move |provider| Ok(work(provider)),
        )
        .await
    }

    pub(crate) async fn run<T, F>(&self, work: F) -> Result<T, FfiError>
    where
        F: FnOnce(
                &dyn prmarmot_core::provider::Provider,
            ) -> Result<Result<T, ReaderError>, GhError>
            + Send
            + 'static,
        T: Send + 'static,
    {
        transport::run_reader(
            self.transport.clone(),
            self.reader.clone(),
            self.tokens.clone(),
            &self.config.host,
            &self.config.user_agent,
            work,
        )
        .await?
        .map_err(reader_error)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::transport::{BoundedRequest, BoundedResponse, GraphqlRequest, Header, HttpResponse};
    use prmarmot_core::github::TextBody;
    use std::sync::Mutex;

    /// A Swift `URLSession` stand-in for the reader: answers from a script
    /// and records what it was asked.
    pub(crate) struct Script {
        pub(crate) answers: Mutex<Vec<Result<BoundedResponse, FfiError>>>,
        pub(crate) seen: Mutex<Vec<BoundedRequest>>,
    }

    impl Script {
        pub(crate) fn new(answers: Vec<Result<BoundedResponse, FfiError>>) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers),
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl ReaderTransport for Script {
        async fn fetch(&self, request: BoundedRequest) -> Result<BoundedResponse, FfiError> {
            self.seen.lock().unwrap().push(request);
            self.answers.lock().unwrap().remove(0)
        }
    }

    /// The board's transport, which no reader read may use.
    pub(crate) struct Board(pub(crate) Mutex<usize>);

    #[async_trait::async_trait]
    impl GithubTransport for Board {
        async fn send(&self, _: GraphqlRequest) -> Result<HttpResponse, FfiError> {
            *self.0.lock().unwrap() += 1;
            Err(FfiError::Network {
                message: "the board transport was used".into(),
            })
        }
        async fn get(&self, _: crate::transport::RestRequest) -> Result<HttpResponse, FfiError> {
            *self.0.lock().unwrap() += 1;
            Err(FfiError::Network {
                message: "the board transport was used".into(),
            })
        }
    }

    pub(crate) struct Token;

    #[async_trait::async_trait]
    impl TokenSource for Token {
        async fn token(&self) -> Result<String, FfiError> {
            Ok("ghu_test".into())
        }
    }

    pub(crate) fn answer(
        status: u16,
        body: &[u8],
        over_limit: bool,
    ) -> Result<BoundedResponse, FfiError> {
        Ok(BoundedResponse {
            status,
            headers: Vec::new(),
            body: body.to_vec(),
            over_limit,
        })
    }

    pub(crate) fn config() -> ClientConfig {
        ClientConfig {
            host: "github.com".into(),
            viewer: "sam".into(),
            user_agent: "PRMarmot-test/0".into(),
        }
    }

    pub(crate) fn client(script: &Arc<Script>, board: &Arc<Board>) -> Arc<ReaderClient> {
        ReaderClient::new(config(), board.clone(), script.clone(), Arc::new(Token))
    }

    fn header<'a>(request: &'a BoundedRequest, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|header: &&Header| header.name.eq_ignore_ascii_case(name))
            .map(|header| header.value.as_str())
    }

    const PULL: &str = r#"{"number":5,"node_id":"PR_x","title":"Group by turn",
        "html_url":"https://github.com/o/r/pull/5","state":"closed",
        "merged_at":"2026-12-09T10:00:00Z","changed_files":6,"user":{"login":"sam"},
        "base":{"ref":"main","sha":"aaaaaaa1"},"head":{"ref":"board/turns","sha":"bbbbbbb2"}}"#;

    #[test]
    fn the_identity_is_one_capped_get_through_the_reader_transport() {
        let script = Script::new(vec![answer(200, PULL.as_bytes(), false)]);
        let board = Arc::new(Board(Mutex::new(0)));
        let pull =
            futures::executor::block_on(client(&script, &board).pull_identity("o/r".into(), 5))
                .unwrap();
        assert_eq!(pull.number, 5);
        assert_eq!(pull.state, ReaderPullState::Merged);
        assert_eq!(pull.state_label.as_deref(), Some("Merged"));
        assert_eq!(
            (pull.base_ref.as_str(), pull.head_ref.as_str()),
            ("main", "board/turns")
        );
        assert_eq!(pull.changed_files, 6);
        assert_eq!(pull.author.as_deref(), Some("sam"));

        let seen = script.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "one read");
        let request = &seen[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.url, "https://api.github.com/repos/o/r/pulls/5");
        assert_eq!(request.token, "ghu_test");
        assert_eq!(request.user_agent, "PRMarmot-test/0");
        assert_eq!(
            header(request, "Accept"),
            Some("application/vnd.github+json")
        );
        assert_eq!(header(request, "X-GitHub-Api-Version"), Some("2022-11-28"));
        assert_eq!(header(request, "Content-Type"), None, "a GET has no body");
        assert_eq!(request.body, None);
        assert_eq!(request.max_bytes, 1024 * 1024);
        assert!(
            !format!("{request:?}").contains("ghu_test"),
            "Debug hides the token"
        );
        assert_eq!(
            *board.0.lock().unwrap(),
            0,
            "the board transport is not used"
        );
    }

    #[test]
    fn an_answer_over_the_ceiling_is_refused_unread_and_a_401_means_sign_in() {
        // Swift set the flag: nothing of the body is parsed.
        let script = Script::new(vec![
            answer(200, b"not json at all", true),
            answer(401, br#"{"message":"Bad credentials"}"#, false),
        ]);
        let board = Arc::new(Board(Mutex::new(0)));
        let reader = client(&script, &board);
        let over = futures::executor::block_on(reader.pull_identity("o/r".into(), 5));
        assert!(
            matches!(over, Err(FfiError::Parse { ref message }) if message.contains("larger")),
            "{over:?}"
        );
        let denied = futures::executor::block_on(reader.pull_identity("o/r".into(), 5));
        assert_eq!(denied, Err(FfiError::NotAuthenticated));
    }

    #[test]
    fn a_bad_repository_is_refused_before_anything_is_sent() {
        let script = Script::new(Vec::new());
        let board = Arc::new(Board(Mutex::new(0)));
        let out = futures::executor::block_on(
            client(&script, &board).pull_identity("o/r/../x".into(), 5),
        );
        assert!(matches!(out, Err(FfiError::Invalid { .. })), "{out:?}");
        assert!(script.seen.lock().unwrap().is_empty());
    }

    /// Run `work` against the bridge's provider with the scripted reader.
    fn on_provider<T: Send + 'static>(
        script: &Arc<Script>,
        work: impl FnOnce(&dyn prmarmot_core::provider::Provider) -> Result<T, GhError> + Send + 'static,
    ) -> Result<T, FfiError> {
        futures::executor::block_on(transport::run_reader(
            Arc::new(Board(Mutex::new(0))),
            script.clone(),
            Arc::new(Token),
            "github.com",
            "PRMarmot-test/0",
            work,
        ))
    }

    #[test]
    fn a_diff_is_decoded_in_rust_and_a_body_longer_than_asked_is_too_large() {
        let script = Script::new(vec![
            // Not UTF-8: replaced, as the desktop replaces it.
            answer(200, b"+caf\xe9\n", false),
            // Longer than asked though Swift did not say so: still refused.
            answer(200, b"0123456789", false),
        ]);
        let out = on_provider(&script, |provider| {
            let first = provider.get_text(
                "repos/o/r/compare/a...b",
                &[],
                "application/vnd.github.diff",
                64,
            )?;
            let second = provider.get_text(
                "repos/o/r/compare/a...b",
                &[("page", "2")],
                "application/vnd.github.diff",
                4,
            )?;
            Ok((first, second))
        })
        .unwrap();
        assert_eq!(out.0, TextBody::Complete("+caf\u{fffd}\n".into()));
        assert_eq!(out.1, TextBody::TooLarge);
        let seen = script.seen.lock().unwrap();
        assert_eq!(
            header(&seen[0], "Accept"),
            Some("application/vnd.github.diff")
        );
        assert_eq!(
            seen[1].url,
            "https://api.github.com/repos/o/r/compare/a...b?page=2"
        );
        assert_eq!(seen[1].max_bytes, 4);
    }

    #[test]
    fn the_review_read_is_a_capped_graphql_post() {
        let script = Script::new(vec![
            answer(200, br#"{"data":{"ok":true}}"#, false),
            answer(200, b"", true),
        ]);
        let out = on_provider(&script, |provider| {
            let kept = provider.reader_graphql("query($id:ID!){ok}", &[("id", "PR_x")], 4096)?;
            let over = provider.reader_graphql("query($id:ID!){ok}", &[("id", "PR_x")], 4096)?;
            Ok((kept, over))
        })
        .unwrap();
        assert_eq!(out.0.unwrap()["data"]["ok"], true);
        assert_eq!(out.1, None, "an answer over the ceiling keeps nothing");
        let seen = script.seen.lock().unwrap();
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].url, "https://api.github.com/graphql");
        assert_eq!(header(&seen[0], "Content-Type"), Some("application/json"));
        let body: serde_json::Value =
            serde_json::from_str(seen[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(body["variables"]["id"], "PR_x");
        assert_eq!(seen[0].max_bytes, 4096);
    }

    #[test]
    fn without_a_reader_transport_the_board_bridge_still_refuses_reader_reads() {
        let board = Arc::new(Board(Mutex::new(0)));
        let out = futures::executor::block_on(transport::run_provider(
            board.clone(),
            Arc::new(Token),
            "github.com",
            "PRMarmot-test/0",
            |provider| {
                let text =
                    provider.get_text("repos/o/r/pulls/5", &[], "application/vnd.github+json", 64);
                let review = provider.reader_graphql("query{ok}", &[], 64);
                Ok((text.is_err(), review.is_err()))
            },
        ))
        .unwrap();
        assert_eq!(out, (true, true));
        assert_eq!(*board.0.lock().unwrap(), 0, "nothing crossed to Swift");
    }
}
