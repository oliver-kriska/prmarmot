//! The whole boundary, end to end, without a network.
//!
//! This is the Rust twin of the Swift smoke test in `apple/Smoke`: the same
//! fixtures, the same assertions, so a failure tells you immediately whether
//! the problem is in the bridge or in the generated bindings.

use std::sync::{Arc, Mutex};

use prmarmot_ffi::{
    BoardClient, BoardScope, BoardSettings, ClientConfig, FfiError, FilterQualifier,
    GithubTransport, GraphqlRequest, Header, HttpResponse, Mode, ShareFormat, Sort, TokenSource,
};

/// 2026-07-26T12:00:00Z — a little after the newest fixture timestamp, and the
/// same instant `core/tests/golden/search.json` is pinned at.
const NOW: i64 = 1_785_067_200;

/// Answers every request with one recorded response, and remembers what it was
/// asked. A `URLSession` implementation is the same shape with the file read
/// replaced by a data task.
struct Offline {
    body: String,
    status: u16,
    seen: Mutex<Vec<GraphqlRequest>>,
    rest: Mutex<Vec<String>>,
}

impl Offline {
    fn fixture(name: &str) -> Arc<Self> {
        let path = format!(
            "{}/../core/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        Arc::new(Self {
            body: std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
            status: 200,
            seen: Mutex::new(Vec::new()),
            rest: Mutex::new(Vec::new()),
        })
    }

    /// The review queue asks for two aliases in one operation, which the
    /// committed fixture (a single legacy search) predates. Reshaping it here
    /// keeps one set of fixtures for the whole project rather than a second
    /// copy that can drift.
    fn review_fixture() -> Arc<Self> {
        let path = format!(
            "{}/../core/tests/fixtures/review_response.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let body = serde_json::json!({
            "data": {
                "requested": raw["data"]["search"],
                "available": {
                    "issueCount": 0,
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": []
                },
                "rateLimit": raw["data"]["rateLimit"],
            }
        });
        Arc::new(Self {
            body: body.to_string(),
            status: 200,
            seen: Mutex::new(Vec::new()),
            rest: Mutex::new(Vec::new()),
        })
    }

    fn refusing(status: u16, body: &str) -> Arc<Self> {
        Arc::new(Self {
            body: body.to_owned(),
            status,
            seen: Mutex::new(Vec::new()),
            rest: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<GraphqlRequest> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl GithubTransport for Offline {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        self.seen.lock().unwrap().push(request);
        Ok(HttpResponse {
            status: self.status,
            headers: vec![Header {
                name: "x-ratelimit-remaining".into(),
                value: "4999".into(),
            }],
            body: self.body.clone(),
        })
    }

    async fn get(
        &self,
        request: prmarmot_ffi::transport::RestRequest,
    ) -> Result<HttpResponse, FfiError> {
        self.rest.lock().unwrap().push(request.url.clone());
        Ok(HttpResponse {
            status: self.status,
            headers: Vec::new(),
            body: self.body.clone(),
        })
    }
}

struct Token;

#[async_trait::async_trait]
impl TokenSource for Token {
    async fn token(&self) -> Result<String, FfiError> {
        Ok("ghu_offline".into())
    }
}

fn client(transport: Arc<Offline>) -> Arc<BoardClient> {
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

#[test]
fn branch_tree_survives_the_foreign_row_round_trip() {
    use prmarmot_ffi::{BoardItem, SectionKind};
    use serde_json::json;
    let fixture = Offline::fixture("authored_response.json");
    let mut body: serde_json::Value = serde_json::from_str(&fixture.body).unwrap();
    let mut root = body["data"]["search"]["nodes"][0].clone();
    root["id"] = json!("PR_root");
    root["number"] = json!(90);
    root["repository"] = json!({"nameWithOwner": "acme/widgets"});
    root["headRepository"] = root["repository"].clone();
    root["baseRefName"] = json!("main");
    root["headRefName"] = json!("foundation");
    let mut child = root.clone();
    child["id"] = json!("PR_child");
    child["number"] = json!(20);
    child["baseRefName"] = json!("foundation");
    child["headRefName"] = json!("ui");
    body["data"]["search"]["nodes"] = json!([child, root]);
    let client = client(Offline::refusing(200, &body.to_string()));
    let board = futures::executor::block_on(client.fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();
    let items = prmarmot_ffi::layout(
        board.rows.clone(),
        Mode::Authored,
        false,
        vec![],
        false,
        Sort::Wait,
    );
    assert!(items.iter().any(|item| matches!(item,
        BoardItem::Header { kind: SectionKind::Stack, label, detail: Some(detail), .. }
        if label == "Branch tree #90" && detail == "2 loaded PRs"
    )));
    let numbers: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            BoardItem::Row { index } => Some(board.rows[*index as usize].number),
            _ => None,
        })
        .collect();
    assert_eq!(numbers, vec![90, 20]);
    let stack = board
        .rows
        .iter()
        .find(|r| r.number == 20)
        .unwrap()
        .stack
        .clone()
        .unwrap();
    assert_eq!(stack.branch.as_ref().unwrap().parent, Some(90));
    assert_eq!(prmarmot_ffi::stack_prefix(stack.clone(), true), "└─ 2/2");
    assert!(prmarmot_ffi::stack_hover(stack).contains("based on #90"));
}

#[test]
fn a_board_arrives_through_a_foreign_transport() {
    let transport = Offline::fixture("authored_response.json");
    let client = client(transport.clone());
    let board = futures::executor::block_on(client.fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();

    // The same 18 rows `core/tests/golden/search.json` counts.
    assert_eq!(board.rows.len(), 18);
    assert_eq!(board.mode, Mode::Authored);
    let rate = board.rate_limit.expect("the fixture carries a rateLimit");
    assert!(rate.remaining > 0 && rate.limit >= rate.remaining);

    // Rows arrive derived, not raw: a Note, a category, and the wait computed
    // at the `now` that was passed in.
    let row = &board.rows[0];
    assert!(!row.note.is_empty(), "every row carries a Note");
    assert!(board.rows.iter().any(|row| row.stale));
    assert!(board
        .rows
        .iter()
        .any(|row| row.wait_label.is_some() && row.waiting_secs.is_some()));

    // The search, with the token and a real GraphQL body, then the turns
    // follow-up for the fixture's own PRs with open threads.
    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url, "https://api.github.com/graphql");
    assert_eq!(requests[0].token, "ghu_offline");
    assert_eq!(requests[0].user_agent, "prmarmot-ffi-test/0");
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert!(body["query"].as_str().unwrap().contains("search"));
    assert_eq!(body["variables"]["who"], "me");
    let turns: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    assert!(turns["query"]
        .as_str()
        .unwrap()
        .contains("turns: nodes(ids:"));
    let asked = turns["variables"]["tracked"].as_array().unwrap().len();
    let with_threads = board
        .rows
        .iter()
        .filter(|row| row.unresolved_threads > 0)
        .count();
    assert_eq!(asked, with_threads, "{turns}");
    assert!(asked > 0, "the fixture has PRs with open threads");
}

/// The authored fixture as a fine-grained token sees it: GitHub refuses the
/// head commit node of every pull request (the shape observed 2026-09-18).
fn without_checks() -> Arc<Offline> {
    let path = format!(
        "{}/../core/tests/fixtures/authored_response.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut body: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut errors = Vec::new();
    for (index, node) in body["data"]["search"]["nodes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        node["commits"] = serde_json::json!({"nodes": [null]});
        errors.push(serde_json::json!({
            "type": "FORBIDDEN",
            "path": ["search", "nodes", index, "commits", "nodes", 0],
            "message": "Resource not accessible by personal access token",
        }));
    }
    body["errors"] = serde_json::Value::Array(errors);
    Offline::refusing(200, &body.to_string())
}

#[test]
fn a_token_that_cannot_read_checks_still_gets_its_board_and_one_line_saying_so() {
    let board = futures::executor::block_on(client(without_checks()).fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .expect("refused checks are not a failed refresh");
    assert_eq!(board.rows.len(), 18);
    assert!(board
        .rows
        .iter()
        .all(|row| row.ci == prmarmot_ffi::Ci::Hidden));
    let notice = board.access_notice.expect("the refusal is reported");
    assert!(notice.starts_with("This token can't read CI on "));
    assert_eq!(notice.matches("This token").count(), 1);
    assert_eq!(
        prmarmot_ffi::ci_cell(prmarmot_ffi::Ci::Hidden).text,
        "hidden",
        "hidden checks never read as no checks"
    );
}

#[test]
fn a_refusal_github_repeats_reads_once() {
    let refused = r#"{"type":"FORBIDDEN","path":["search"],"message":"Resource not accessible by personal access token"}"#;
    let body = format!(r#"{{"data":null,"errors":[{refused},{refused},{refused}]}}"#);
    let error = futures::executor::block_on(client(Offline::refusing(200, &body)).fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "GitHub rejected the query: Resource not accessible by personal access token"
    );
}

#[test]
fn the_review_queue_goes_through_the_same_door() {
    let board = futures::executor::block_on(client(Offline::review_fixture()).fetch_board(
        Mode::Review,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();
    assert_eq!(board.rows.len(), 12);
    assert!(
        board
            .rows
            .iter()
            .all(|row| row.author.as_deref() != Some("me")),
        "your own PRs never appear in your review queue"
    );
    assert!(board
        .rows
        .iter()
        .all(|row| row.queue == Some(prmarmot_ffi::Queue::Requested)));
}

#[test]
fn the_search_grammar_is_the_same_one_the_desktop_uses() {
    let transport = Offline::fixture("authored_response.json");
    let board = futures::executor::block_on(client(transport).fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();

    // The counts below are the golden's, for the same fixture and instant.
    let matching =
        |query: &str| prmarmot_ffi::search(board.rows.clone(), query.to_owned(), NOW, 3).unwrap();
    assert_eq!(matching("label:bug").len(), 1);
    assert_eq!(matching("is:stale").len(), 4);
    assert_eq!(matching("repo:widgets").len(), 0);
    assert_eq!(matching("").len(), 18);

    // Every PR has one review state and one CI state, so each set of
    // values splits the board.
    let states = ["approved", "changes", "commented", "waiting", "none"]
        .map(|value| matching(&format!("state:{value}")).len());
    assert_eq!(states.iter().sum::<usize>(), 18, "{states:?}");
    let cis = ["pass", "fail", "running", "none", "hidden"]
        .map(|value| matching(&format!("ci:{value}")).len());
    assert_eq!(cis.iter().sum::<usize>(), 18, "{cis:?}");
    assert!(matching("review:approved").is_empty(), "not a qualifier");
    // The Approved quick filter counts what `state:approved` shows.
    let approved = board
        .rows
        .iter()
        .filter(|row| {
            prmarmot_ffi::effective_review_state((*row).clone())
                == prmarmot_ffi::ReviewState::Approved
        })
        .count();
    assert_eq!(approved, states[0]);
    assert_eq!(prmarmot_ffi::approved_toggle_label(), "Approved");
    assert!(prmarmot_ffi::approved_toggle_text(false, 2).starts_with("Show only approved PRs"));
    let drafts = board.rows.iter().filter(|row| row.draft).count();
    assert_eq!(matching("is:draft").len(), drafts);
    let conflicts = board.rows.iter().filter(|row| row.conflict).count();
    assert_eq!(matching("is:conflict").len(), conflicts);
    let chips = prmarmot_ffi::take_filter_chips("state:approved ci:fail".into(), true);
    assert_eq!(
        chips
            .chips
            .iter()
            .map(|chip| chip.qualifier)
            .collect::<Vec<_>>(),
        [FilterQualifier::State, FilterQualifier::Ci]
    );

    // Chips round-trip: what the field shows plus what is left means the same.
    let chips = prmarmot_ffi::take_filter_chips("label:\"help wanted\" spare".into(), true);
    assert_eq!(chips.chips.len(), 1);
    assert_eq!(chips.chips[0].qualifier, FilterQualifier::Label);
    assert_eq!(chips.chips[0].value, "help wanted");
    assert_eq!(chips.chips[0].term, "label:\"help wanted\"");
    assert_eq!(chips.rest, "spare");

    let added =
        prmarmot_ffi::with_filter(chips.rest.clone(), FilterQualifier::Author, "alice".into());
    assert_eq!(added, "spare author:alice");
    // Adding it twice is not a second chip.
    assert_eq!(
        prmarmot_ffi::with_filter(added.clone(), FilterQualifier::Author, "ALICE".into()),
        added
    );
}

#[test]
fn all_open_sends_label_and_author_chips_to_github_and_needs_one_repository() {
    let transport = Offline::fixture("authored_response.json");
    let client = client(transport.clone());
    let chips =
        prmarmot_ffi::take_filter_chips("label:\"Help Wanted\" author:alice fix".into(), true);
    let board = futures::executor::block_on(client.fetch_all_open(
        "acme/widgets".into(),
        chips.chips.clone(),
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap()
    .board;
    assert_eq!(board.mode, Mode::AllOpen);
    assert!(!board.rows.is_empty());
    let body: serde_json::Value = serde_json::from_str(&transport.requests()[0].body).unwrap();
    assert_eq!(
        body["variables"]["q"],
        "repo:acme/widgets is:pr is:open sort:updated-desc label:\"help wanted\" \
         author:alice author:app/alice"
    );
    assert!(client.has_more(Mode::AllOpen) == board.more_pages_available);
    assert_eq!(
        prmarmot_ffi::local_only_terms(chips.rest, chips.chips),
        ["“fix”"]
    );

    let error = futures::executor::block_on(client.fetch_board(
        Mode::AllOpen,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert_eq!(
        error,
        FfiError::Invalid {
            message: prmarmot_ffi::all_open_needs_repository()
        }
    );
}

#[test]
fn a_board_lays_out_into_sections_and_shares_as_text() {
    let board = futures::executor::block_on(client(Offline::review_fixture()).fetch_board(
        Mode::Review,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();

    let items = prmarmot_ffi::layout(
        board.rows.clone(),
        Mode::Review,
        false,
        Vec::new(),
        false,
        Sort::Wait,
    );
    let headers: Vec<&prmarmot_ffi::BoardItem> = items
        .iter()
        .filter(|item| matches!(item, prmarmot_ffi::BoardItem::Header { .. }))
        .collect();
    assert!(!headers.is_empty(), "a review board has sections");
    let rows = items
        .iter()
        .filter(|item| matches!(item, prmarmot_ffi::BoardItem::Row { .. }))
        .count();
    assert_eq!(rows, board.rows.len(), "every row is placed exactly once");

    // A person's order moves the sections, never the rows in them.
    let label = |item: &prmarmot_ffi::BoardItem| match item {
        prmarmot_ffi::BoardItem::Header { label, .. } => Some(label.clone()),
        prmarmot_ffi::BoardItem::Row { .. } => None,
    };
    let default_labels: Vec<String> = items.iter().filter_map(label).collect();
    let last = default_labels.last().unwrap().clone();
    let last_key = prmarmot_ffi::section_order_entries(Vec::new())
        .into_iter()
        .find(|entry| last.starts_with(&entry.name))
        .expect("every header is an orderable section")
        .key;
    let reordered = prmarmot_ffi::layout_ordered(
        board.rows.clone(),
        Mode::Review,
        false,
        Vec::new(),
        false,
        Sort::Wait,
        vec![last_key],
    );
    let labels: Vec<String> = reordered.iter().filter_map(label).collect();
    assert_eq!(labels.first(), Some(&last), "{labels:?}");
    assert_eq!(labels.len(), default_labels.len());
    assert_eq!(
        prmarmot_ffi::layout_ordered(
            board.rows.clone(),
            Mode::Review,
            false,
            Vec::new(),
            false,
            Sort::Wait,
            prmarmot_ffi::default_section_order(),
        ),
        items
    );

    // Collapsing the first section keeps its header and drops its rows; the
    // summary is core's, for its members.
    let first_kind = match &items[0] {
        prmarmot_ffi::BoardItem::Header { kind, .. } => *kind,
        other => panic!("expected a header first, got {other:?}"),
    };
    let collapsed = prmarmot_ffi::layout_collapsible(
        board.rows.clone(),
        Mode::Review,
        false,
        Vec::new(),
        vec![first_kind],
        Sort::Wait,
        Vec::new(),
    );
    assert!(collapsed
        .get(1)
        .is_none_or(|item| matches!(item, prmarmot_ffi::BoardItem::Header { .. })));
    assert_eq!(
        collapsed.iter().filter_map(label).count(),
        default_labels.len()
    );
    assert_eq!(
        prmarmot_ffi::section_summary(Mode::Review, first_kind, board.rows.clone(), NOW)
            .unwrap()
            .as_deref()
            .map(|summary| summary.starts_with("longest wait")),
        Some(true)
    );

    let payload = prmarmot_ffi::share_group(
        "Requested from you".into(),
        board.rows.clone(),
        Mode::Review,
        ShareFormat::Markdown,
    );
    // Core writes the heading, including the count and the one repository
    // every row is in. The iPad must not build that line itself.
    assert_eq!(
        payload.plain.lines().next().unwrap(),
        "**Requested from you (12)** · acme/widgets"
    );
    assert!(payload.html.is_none(), "Markdown has no rich flavour");

    let urls = prmarmot_ffi::share_group(
        "Requested from you".into(),
        board.rows.clone(),
        Mode::Review,
        ShareFormat::Urls,
    );
    assert_eq!(urls.plain.lines().count(), board.rows.len());
}

#[test]
fn the_changed_marker_survives_a_round_trip_through_bytes() {
    let transport = Offline::fixture("authored_response.json");
    let board = futures::executor::block_on(client(transport).fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();

    let store = prmarmot_ffi::AttentionStore::new("github.com".into(), "me".into());
    for row in &board.rows {
        let result = store.observe(row.clone()).unwrap();
        assert_eq!(result.observed, prmarmot_ffi::Observed::Baseline);
        assert!(!result.changed, "a first sighting is never a change");
    }
    assert_eq!(store.count(), board.rows.len() as u32);

    // A new commit on the first PR is a change, and it is remembered.
    let mut moved = board.rows[0].clone();
    moved.head_oid = Some("deadbeef".into());
    let result = store.observe(moved.clone()).unwrap();
    assert_eq!(
        result.observed,
        prmarmot_ffi::Observed::Changed { semantic: true }
    );
    assert!(result.changed);
    assert!(result
        .changes
        .iter()
        .any(|change| change.contains("commits")));

    let bytes = store.to_bytes().unwrap();
    let restored =
        prmarmot_ffi::AttentionStore::from_bytes("github.com".into(), "me".into(), bytes.clone())
            .unwrap();
    assert!(restored.is_changed(moved.id.clone()));
    assert_eq!(restored.count(), store.count());
    assert!(restored.acknowledge(moved.id.clone()));
    assert!(!restored.is_changed(moved.id.clone()));

    // Another account's state is refused, never merged.
    let wrong =
        prmarmot_ffi::AttentionStore::from_bytes("github.com".into(), "someone-else".into(), bytes);
    assert!(matches!(wrong, Err(FfiError::Invalid { .. })));
}

#[test]
fn github_saying_no_reaches_swift_as_the_right_error() {
    let unauthorized = Offline::refusing(401, r#"{"message":"Bad credentials"}"#);
    let error = futures::executor::block_on(client(unauthorized).fetch_board(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert_eq!(error, FfiError::NotAuthenticated);

    let server = Offline::refusing(502, "<html>502 Bad Gateway</html>");
    let error = futures::executor::block_on(client(server).fetch_board(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    // GitHub's cut-off, in core's words: the sentence the desktop and the CLI
    // show, so Swift has nothing to retype.
    assert!(
        matches!(&error, FfiError::Network { message } if *message == prmarmot_ffi::query_timeout_text()),
        "{error:?}"
    );
    assert!(prmarmot_ffi::query_timeout_text().starts_with("GitHub gave up on this request"));
}

#[test]
fn load_more_needs_a_board_to_continue() {
    let transport = Offline::fixture("authored_response.json");
    let client = client(transport);
    let error = futures::executor::block_on(client.load_more(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap_err();
    assert!(matches!(&error, FfiError::Invalid { .. }), "{error:?}");
    assert!(!client.has_more(Mode::Authored));
}

/// The authored fixture with one more page behind it, so `has_more` has
/// something to say.
fn paged_body() -> String {
    let path = format!(
        "{}/../core/tests/fixtures/authored_response.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    raw["data"]["search"]["issueCount"] = serde_json::json!(40);
    raw["data"]["search"]["pageInfo"] =
        serde_json::json!({ "hasNextPage": true, "endCursor": "page-2" });
    raw.to_string()
}

/// Answers with `paged_body`, and when `hold` says so, only once the test
/// lets it: the request is sent, then waits. Only the board search is held;
/// the turns follow-up that trails every page answers at once, so one
/// release still stands for one fetch. A later page (one sent `after` a
/// cursor) is refused: a fetch that shows a board goes on to every page by
/// itself, and the refusal is what leaves it a cursor for `has_more`.
struct Held {
    body: String,
    hold: std::sync::atomic::AtomicBool,
    sent: async_channel::Sender<()>,
    release: async_channel::Receiver<()>,
}

#[async_trait::async_trait]
impl GithubTransport for Held {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        if request.body.contains("turns: nodes(ids:") {
            return Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: r#"{"data":{"turns":[]}}"#.to_owned(),
            });
        }
        if request.body.contains(r#""after""#) {
            return Ok(HttpResponse {
                status: 500,
                headers: Vec::new(),
                body: r#"{"message":"later pages are refused here"}"#.to_owned(),
            });
        }
        if self.hold.load(std::sync::atomic::Ordering::SeqCst) {
            self.sent.send(()).await.unwrap();
            self.release.recv().await.unwrap();
        }
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: self.body.clone(),
        })
    }

    async fn get(
        &self,
        _request: prmarmot_ffi::transport::RestRequest,
    ) -> Result<HttpResponse, FfiError> {
        unreachable!("no REST call here")
    }
}

/// A fetch still on its way when `reset` ran is for a board the caller has
/// left: a Swift task cancelled at a scope switch does not stop the Rust
/// future under it. When it lands it must not become the board `load_more`
/// continues, because its cursor is the old scope's (iPad review,
/// 2026-09-21).
#[test]
fn a_fetch_that_outlives_a_reset_leaves_no_cursor_behind() {
    outlives_a_reset(Mode::Authored, |client| {
        futures::executor::block_on(client.fetch_board(
            Mode::Authored,
            BoardScope::AllRepositories,
            settings(),
            NOW,
        ))
        .map(drop)
    });
}

/// All open keeps its search for Load more the same way, so a reset drops
/// it the same way.
#[test]
fn an_all_open_fetch_that_outlives_a_reset_leaves_no_cursor_behind() {
    outlives_a_reset(Mode::AllOpen, |client| {
        futures::executor::block_on(client.fetch_all_open(
            "acme/widgets".into(),
            Vec::new(),
            settings(),
            NOW,
            Vec::new(),
        ))
        .map(drop)
    });
}

fn outlives_a_reset(mode: Mode, fetch_once: fn(Arc<BoardClient>) -> Result<(), FfiError>) {
    let (sent, on_sent) = async_channel::unbounded();
    let (let_go, release) = async_channel::unbounded();
    let transport = Arc::new(Held {
        body: paged_body(),
        hold: false.into(),
        sent,
        release,
    });
    let client = BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        transport.clone(),
        Arc::new(Token),
    );
    let fetch = |client: Arc<BoardClient>| std::thread::spawn(move || fetch_once(client));

    // A fetch that lands with no reset in between is remembered.
    fetch(client.clone()).join().unwrap().unwrap();
    assert!(client.has_more(mode), "the fixture has a next page");
    client.reset();
    assert!(!client.has_more(mode));

    transport
        .hold
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let held = fetch(client.clone());
    futures::executor::block_on(on_sent.recv()).unwrap();
    client.reset();
    futures::executor::block_on(let_go.send(())).unwrap();
    held.join().unwrap().unwrap();
    assert!(
        !client.has_more(mode),
        "the fetch that outlived the reset left its cursor behind"
    );

    // And the next fetch, after the reset, is remembered again.
    let next = fetch(client.clone());
    futures::executor::block_on(on_sent.recv()).unwrap();
    futures::executor::block_on(let_go.send(())).unwrap();
    next.join().unwrap().unwrap();
    assert!(client.has_more(mode));
}

/// The cycle rule, from the Rust side.
///
/// `BoardClient` holds the transport and the token source strongly. If a
/// transport held its client strongly in return, neither would ever be freed:
/// UniFFI's foreign objects are reference-counted on both sides and nothing
/// sees the whole cycle. The Swift smoke test asserts the mirror of this with
/// a `weak` reference; here we assert that Rust itself leaks nothing, so a
/// leak in the app can only be the Swift half.
#[test]
fn dropping_the_client_releases_the_transport_and_the_token_source() {
    let transport = Offline::fixture("authored_response.json");
    let tokens = Arc::new(Token);
    let client = BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        transport.clone(),
        tokens.clone(),
    );

    // The client's own reference, plus the two held here.
    assert_eq!(Arc::strong_count(&transport), 2);
    assert_eq!(Arc::strong_count(&tokens), 2);

    // A finished fetch must not have parked a reference anywhere.
    let _ = futures::executor::block_on(client.fetch_board(
        Mode::Authored,
        BoardScope::AllRepositories,
        settings(),
        NOW,
    ))
    .unwrap();
    assert_eq!(Arc::strong_count(&transport), 2);

    drop(client);
    assert_eq!(Arc::strong_count(&transport), 1);
    assert_eq!(Arc::strong_count(&tokens), 1);
}

/// The device flow, end to end, against recorded GitHub responses.
///
/// The one thing that cannot be tested here is a real sign-in: it needs a
/// registered GitHub App. Everything up to that point — the form encoding, the
/// poll states, the clamped interval, the refresh — is exercised.
mod sign_in {
    use super::*;
    use prmarmot_ffi::{AuthTransport, DeviceFlow, DevicePoll, FormRequest};

    struct Recorded {
        answers: Mutex<Vec<String>>,
        seen: Mutex<Vec<FormRequest>>,
    }

    impl Recorded {
        fn new(answers: &[&str]) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers.iter().map(|a| (*a).to_string()).collect()),
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl AuthTransport for Recorded {
        async fn post_form(&self, request: FormRequest) -> Result<HttpResponse, FfiError> {
            self.seen.lock().unwrap().push(request);
            let mut answers = self.answers.lock().unwrap();
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: if answers.is_empty() {
                    "{}".into()
                } else {
                    answers.remove(0)
                },
            })
        }
    }

    fn flow(transport: Arc<Recorded>) -> Arc<DeviceFlow> {
        DeviceFlow::new(
            "github.com".into(),
            "Iv1.testclientid".into(),
            "prmarmot-ffi-test/0".into(),
            transport,
        )
    }

    #[test]
    fn a_code_is_requested_then_polled_until_a_token_arrives() {
        let transport = Recorded::new(&[
            r#"{"device_code":"dc","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","interval":5,"expires_in":900}"#,
            r#"{"error":"authorization_pending"}"#,
            r#"{"error":"slow_down","interval":10}"#,
            r#"{"access_token":"ghu_new","refresh_token":"ghr_new","expires_in":28800,"refresh_token_expires_in":15897600}"#,
        ]);
        let flow = flow(transport.clone());

        let code = futures::executor::block_on(flow.start()).unwrap();
        assert_eq!(code.user_code, "WDJB-MJHT");
        assert_eq!(code.interval_secs, 5);
        assert_eq!(code.expires_in_secs, 900);

        assert_eq!(
            futures::executor::block_on(flow.poll(code.device_code.clone(), 1_000)).unwrap(),
            DevicePoll::Pending
        );
        assert_eq!(
            futures::executor::block_on(flow.poll(code.device_code.clone(), 1_000)).unwrap(),
            DevicePoll::SlowDown { interval_secs: 10 }
        );
        let DevicePoll::Token { token } =
            futures::executor::block_on(flow.poll(code.device_code, 1_000)).unwrap()
        else {
            panic!("expected a token");
        };
        assert_eq!(token.access_token, "ghu_new");
        assert_eq!(token.expires_at, Some(1_000 + 28_800));

        // Swift never has to escape the grant-type URN itself.
        let seen = transport.seen.lock().unwrap();
        assert_eq!(seen[0].url, "https://github.com/login/device/code");
        assert!(seen[0].body.contains("client_id=Iv1.testclientid"));
        assert_eq!(seen[1].url, "https://github.com/login/oauth/access_token");
        assert!(
            seen[1]
                .body
                .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"),
            "{}",
            seen[1].body
        );
        assert_eq!(seen[0].user_agent, "prmarmot-ffi-test/0");
    }

    #[test]
    fn declining_and_expiring_are_separate_answers() {
        let denied = flow(Recorded::new(&[r#"{"error":"access_denied"}"#]));
        assert_eq!(
            futures::executor::block_on(denied.poll("dc".into(), 0)).unwrap(),
            DevicePoll::Denied
        );
        let expired = flow(Recorded::new(&[r#"{"error":"expired_token"}"#]));
        assert_eq!(
            futures::executor::block_on(expired.poll("dc".into(), 0)).unwrap(),
            DevicePoll::Expired
        );
    }

    #[test]
    fn a_token_refreshes_without_a_client_secret() {
        let transport = Recorded::new(&[
            r#"{"access_token":"ghu_2","refresh_token":"ghr_2","expires_in":28800}"#,
        ]);
        let token =
            futures::executor::block_on(flow(transport.clone()).refresh("ghr_1".into(), 5_000))
                .unwrap();
        assert_eq!(token.access_token, "ghu_2");
        assert_eq!(token.expires_at, Some(5_000 + 28_800));

        let seen = transport.seen.lock().unwrap();
        assert!(seen[0].body.contains("refresh_token=ghr_1"));
        assert!(
            !seen[0].body.contains("client_secret"),
            "the device flow refreshes with the client id alone"
        );
    }

    #[test]
    fn the_placeholder_client_id_is_visible_before_a_request_is_made() {
        let unregistered = DeviceFlow::new(
            "github.com".into(),
            "REGISTER-THE-PRMARMOT-GITHUB-APP".into(),
            "prmarmot-ffi-test/0".into(),
            Recorded::new(&[]),
        );
        assert!(unregistered.client_id_is_placeholder());
        assert!(!flow(Recorded::new(&[])).client_id_is_placeholder());
        assert_eq!(
            flow(Recorded::new(&[])).verification_url(),
            "https://github.com/login/device"
        );
    }

    #[test]
    fn the_refresh_skew_belongs_to_core_and_is_not_retyped_in_swift() {
        let token = prmarmot_ffi::token_from_pat("ghp_x".into());
        assert!(!prmarmot_ffi::token_needs_refresh(token.clone(), 0));
        assert!(!prmarmot_ffi::token_can_refresh(token, 0));

        let expiring = prmarmot_ffi::Token {
            access_token: "ghu_x".into(),
            refresh_token: Some("ghr_x".into()),
            expires_at: Some(1_000),
            refresh_expires_at: Some(100_000),
            scope: None,
        };
        // Five minutes of skew: live at 600 s out, due at 200 s out.
        assert!(!prmarmot_ffi::token_needs_refresh(expiring.clone(), 400));
        assert!(prmarmot_ffi::token_needs_refresh(expiring.clone(), 800));
        assert!(prmarmot_ffi::token_can_refresh(expiring, 800));
    }
}

#[test]
fn a_board_survives_the_offline_cache() {
    let transport = Offline::fixture("authored_response.json");
    let board = futures::executor::block_on(client(transport).fetch_board(
        Mode::Authored,
        BoardScope::Repository {
            name: "acme/widgets".into(),
        },
        settings(),
        NOW,
    ))
    .unwrap();

    let bytes = prmarmot_ffi::encode_board(board.clone(), NOW).unwrap();
    let restored = prmarmot_ffi::decode_board(bytes).unwrap();
    assert_eq!(restored.board, board, "the cache is lossless");
    assert_eq!(restored.fetched_at_epoch, NOW);

    // Nonsense and a future version are refused rather than half-read.
    assert!(prmarmot_ffi::decode_board(b"not json".to_vec()).is_err());
    let future = br#"{"version":99,"fetched_at":0,"board":null}"#.to_vec();
    assert!(prmarmot_ffi::decode_board(future).is_err());
}

/// The Settings list's words and moves come from core, so the iPad's list and
/// the desktop's say and do the same.
#[test]
fn a_section_order_list_moves_names_and_reports_what_it_skipped() {
    let order = prmarmot_ffi::default_section_order();
    assert_eq!(
        order,
        [
            "approved",
            "todo",
            "action",
            "available",
            "await",
            "done",
            "draft"
        ]
    );
    let moved = prmarmot_ffi::move_section(order.clone(), "available".into(), true);
    assert_eq!(moved[2], "available");
    assert_eq!(moved[3], "action");
    // At the top nothing moves; an unknown key moves nothing either.
    assert_eq!(
        prmarmot_ffi::move_section(order.clone(), "approved".into(), true),
        order
    );
    assert_eq!(
        prmarmot_ffi::move_section(order.clone(), "later".into(), false),
        order
    );

    let parsed = prmarmot_ffi::parse_section_order(vec!["Draft".into(), "soon".into()]);
    assert_eq!(parsed.keys[0], "draft");
    assert_eq!(parsed.keys.len(), order.len());
    assert_eq!(parsed.ignored.len(), 1);
    assert!(
        parsed.ignored[0].contains("\"soon\""),
        "{:?}",
        parsed.ignored
    );

    let entries = prmarmot_ffi::section_order_entries(moved);
    assert_eq!(entries[2].name, "Available to review");
    assert_eq!(entries[2].views, "Review queue, Involving me, All open");
    assert_eq!(entries.last().unwrap().name, "Drafts");
}

/// GitHub as it answered a cross-repository search on 2026-09-29: a full page
/// timed out (HTTP 502), a smaller one came back.
struct GivesUpOnFullPages {
    body: String,
    pages: Mutex<Vec<&'static str>>,
}

#[async_trait::async_trait]
impl GithubTransport for GivesUpOnFullPages {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        // The turns follow-up after a page is neither size.
        if request.body.contains("turns: nodes(ids:") {
            return Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: r#"{"data":{"turns":[]}}"#.to_owned(),
            });
        }
        let full = request.body.contains("type:ISSUE, first:60");
        self.pages
            .lock()
            .unwrap()
            .push(if full { "full" } else { "small" });
        Ok(HttpResponse {
            status: if full { 502 } else { 200 },
            headers: Vec::new(),
            body: if full {
                "<html>502 Bad Gateway</html>".into()
            } else {
                self.body.clone()
            },
        })
    }

    async fn get(
        &self,
        _request: prmarmot_ffi::transport::RestRequest,
    ) -> Result<HttpResponse, FfiError> {
        unreachable!("no REST call here")
    }
}

/// The iPad gets the desktop's fallback without a line of Swift: a view GitHub
/// could not answer in time is asked again with fewer rows, and keeps asking
/// for fewer until `reset`.
#[test]
fn a_view_github_could_not_answer_in_time_keeps_its_smaller_pages_until_reset() {
    let path = format!(
        "{}/../core/tests/fixtures/authored_response.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let transport = Arc::new(GivesUpOnFullPages {
        body: std::fs::read_to_string(&path).unwrap(),
        pages: Mutex::new(Vec::new()),
    });
    let client = BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        transport.clone(),
        Arc::new(Token),
    );
    let fetch = || {
        futures::executor::block_on(client.fetch_board(
            Mode::Authored,
            BoardScope::AllRepositories,
            settings(),
            NOW,
        ))
        .unwrap()
    };
    assert!(!fetch().rows.is_empty());
    assert_eq!(*transport.pages.lock().unwrap(), ["full", "small"]);
    fetch();
    assert_eq!(*transport.pages.lock().unwrap(), ["full", "small", "small"]);
    client.reset();
    fetch();
    assert_eq!(
        *transport.pages.lock().unwrap(),
        ["full", "small", "small", "full", "small"]
    );
}

/// GitHub that gives up on the small page as well, once.
struct GivesUpTwice {
    body: String,
    pages: Mutex<Vec<&'static str>>,
    small_failures: Mutex<u8>,
}

#[async_trait::async_trait]
impl GithubTransport for GivesUpTwice {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        if request.body.contains("turns: nodes(ids:") {
            return Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: r#"{"data":{"turns":[]}}"#.to_owned(),
            });
        }
        let full = request.body.contains("type:ISSUE, first:60");
        let tiny = request.body.contains("type:ISSUE, first:15");
        self.pages.lock().unwrap().push(if full {
            "full"
        } else if tiny {
            "tiny"
        } else {
            "small"
        });
        let refuse = full || {
            let mut failures = self.small_failures.lock().unwrap();
            let refuse = *failures > 0;
            *failures = failures.saturating_sub(1);
            refuse
        };
        Ok(HttpResponse {
            status: if refuse { 502 } else { 200 },
            headers: Vec::new(),
            body: if refuse {
                "<html>502 Bad Gateway</html>".into()
            } else {
                self.body.clone()
            },
        })
    }

    async fn get(
        &self,
        _request: prmarmot_ffi::transport::RestRequest,
    ) -> Result<HttpResponse, FfiError> {
        unreachable!("no REST call here")
    }
}

/// A refresh GitHub gave up on at every size brought no board to remember the
/// fallback by; the next one still starts at the smallest, 15 rows, as the
/// desktop and the CLI do, until `reset` (Oliver, 2026-12-10).
#[test]
fn a_view_github_gave_up_on_at_every_size_still_starts_at_fifteen_next_time() {
    let path = format!(
        "{}/../core/tests/fixtures/authored_response.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let transport = Arc::new(GivesUpTwice {
        body: std::fs::read_to_string(&path).unwrap(),
        pages: Mutex::new(Vec::new()),
        // The small retry, its one resend and the 15-row step all fail the
        // first time.
        small_failures: Mutex::new(3),
    });
    let client = BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        transport.clone(),
        Arc::new(Token),
    );
    let fetch = || {
        futures::executor::block_on(client.fetch_board(
            Mode::Authored,
            BoardScope::AllRepositories,
            settings(),
            NOW,
        ))
    };
    let refused = fetch().unwrap_err();
    assert!(
        refused.to_string().contains("seconds"),
        "core's cut-off sentence: {refused}"
    );
    assert_eq!(
        *transport.pages.lock().unwrap(),
        ["full", "small", "small", "tiny"],
        "the small page was sent once more unchanged, then once at 15 rows, then the refresh failed"
    );
    assert!(!fetch().unwrap().rows.is_empty());
    assert_eq!(
        *transport.pages.lock().unwrap(),
        ["full", "small", "small", "tiny", "tiny"],
        "the next refresh starts at 15 although nothing was fetched"
    );
    client.reset();
    fetch().unwrap();
    assert_eq!(
        *transport.pages.lock().unwrap(),
        ["full", "small", "small", "tiny", "tiny", "full", "small"]
    );
}

/// Records what a fetch reported, and can reset the client the moment the
/// first request is announced — a scope switch mid-fetch.
struct Recorder {
    events: Mutex<Vec<String>>,
    reset_on_first_step: Mutex<Option<Arc<BoardClient>>>,
}

impl prmarmot_ffi::FetchObserver for Recorder {
    fn step(&self, step: prmarmot_ffi::FetchStep, retry: bool) {
        self.events
            .lock()
            .unwrap()
            .push(format!("step {step:?} retry={retry}"));
        if let Some(client) = self.reset_on_first_step.lock().unwrap().take() {
            client.reset();
        }
    }

    fn rows(&self, board: prmarmot_ffi::Board) {
        self.events
            .lock()
            .unwrap()
            .push(format!("rows {}", board.rows.len()));
    }
}

fn recorder() -> Arc<Recorder> {
    Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
        reset_on_first_step: Mutex::new(None),
    })
}

#[test]
fn progress_names_each_request_and_hands_over_the_requested_half_first() {
    let transport = Offline::review_fixture();
    let client = client(transport.clone());
    let observer = recorder();
    let tracked = futures::executor::block_on(client.fetch_board_tracking_with_progress(
        Mode::Review,
        BoardScope::AllRepositories,
        settings(),
        NOW,
        Vec::new(),
        observer.clone(),
    ))
    .unwrap();
    let events = observer.events.lock().unwrap().clone();
    assert_eq!(
        events[..3],
        [
            "step ReviewRequested retry=false",
            "rows 12",
            "step ReviewAvailable retry=false",
        ],
        "the requested rows arrive before the second search: {events:?}"
    );
    assert_eq!(tracked.board.rows.len(), 12);
    // The same requests as without an observer.
    let asked = transport.requests().len();
    let plain = Offline::review_fixture();
    futures::executor::block_on(self::client(plain.clone()).fetch_board_tracking(
        Mode::Review,
        BoardScope::AllRepositories,
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap();
    assert_eq!(plain.requests().len(), asked);
    // Held only for the fetch: nothing keeps the observer afterwards.
    assert_eq!(Arc::strong_count(&observer), 1);
}

#[test]
fn rows_of_a_board_left_mid_fetch_are_not_handed_over() {
    let client = client(Offline::review_fixture());
    let observer = recorder();
    *observer.reset_on_first_step.lock().unwrap() = Some(client.clone());
    futures::executor::block_on(client.fetch_board_tracking_with_progress(
        Mode::Review,
        BoardScope::AllRepositories,
        settings(),
        NOW,
        Vec::new(),
        observer.clone(),
    ))
    .unwrap();
    let events = observer.events.lock().unwrap().clone();
    assert!(
        events.iter().all(|event| !event.starts_with("rows")),
        "a reset since the fetch began drops its early rows: {events:?}"
    );
    assert!(events.iter().any(|event| event.contains("ReviewAvailable")));
}

#[test]
fn progress_wording_is_cores() {
    assert_eq!(
        prmarmot_ffi::fetch_progress_text(
            Mode::Review,
            true,
            prmarmot_ffi::FetchStep::ReviewAvailable,
            false,
            7,
            None
        ),
        "Loading PRs available to review (2 of 2)… 7 s"
    );
}

#[test]
fn recent_first_wording_is_the_desktops() {
    assert_eq!(prmarmot_ffi::recent_first_toggle_label(), "Recent first");
    assert_eq!(
        prmarmot_ffi::recent_first_toggle_text(true),
        "Listing the most recently updated PRs first in each section. Click to go back to the default order."
    );
    assert_eq!(
        prmarmot_ffi::recent_first_toggle_text(false),
        "List the most recently updated PRs first in each section; sections and stacks stay as they are"
    );
}

#[test]
fn older_data_notice_is_the_desktops() {
    assert_eq!(prmarmot_ffi::stale_board_notice(Some(299), 300), None);
    assert_eq!(prmarmot_ffi::stale_board_notice(None, 300), None);
    assert_eq!(
        prmarmot_ffi::stale_board_notice(Some(300), 300).as_deref(),
        Some("Showing older data · last synced 5m ago")
    );
    assert_eq!(
        prmarmot_ffi::stale_board_detail(true, None, true, Some(15)),
        "Updating from GitHub… PRs may have changed or merged."
    );
    let paused = prmarmot_ffi::paused_text(prmarmot_ffi::PauseReason::RateLimited, 240);
    assert_eq!(
        prmarmot_ffi::stale_board_detail(false, Some(paused.clone()), true, Some(15)),
        format!("Refresh paused: {paused}. PRs may have changed or merged.")
    );
    assert_eq!(
        prmarmot_ffi::stale_board_detail(false, None, true, Some(15)),
        "Couldn't refresh from GitHub — retrying in 15s. PRs may have changed or merged."
    );
    assert_eq!(
        prmarmot_ffi::stale_board_detail(false, None, true, None),
        "Couldn't refresh from GitHub. PRs may have changed or merged."
    );
    assert_eq!(
        prmarmot_ffi::stale_board_detail(false, None, false, None),
        "Refresh to check GitHub. PRs may have changed or merged."
    );
    assert_eq!(prmarmot_ffi::refresh_now_label(), "Refresh now");
}

#[test]
fn automatic_retry_waits_and_wording_are_the_desktops() {
    let waits: Vec<_> = (0..4).map(prmarmot_ffi::refresh_retry_wait_secs).collect();
    assert_eq!(waits, [Some(15), Some(30), Some(60), None]);
    assert_eq!(
        prmarmot_ffi::retrying_text("Couldn't reach GitHub".into(), 30),
        "Couldn't reach GitHub — retrying in 30s"
    );
}

#[test]
fn search_help_is_the_desktops_and_every_example_parses() {
    let help = prmarmot_ffi::search_help();
    let pairs: Vec<(&str, &str)> = help
        .iter()
        .map(|line| (line.description.as_str(), line.syntax.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("Search one label, author, or repo", "label: author: repo:"),
            ("Search PRs waiting too long for a reviewer", "is:stale"),
            (
                "Search PRs a coding agent or bot opened, or a person",
                "is:agent is:human"
            ),
            (
                "Search PRs by review state, your own review included",
                "state:approved"
            ),
            ("Search PRs by CI state", "ci:fail"),
            (
                "Search drafts, or PRs with a merge conflict",
                "is:draft is:conflict"
            ),
        ]
    );
    // The examples with a value are whole chips in the grammar.
    for line in &help[1..] {
        let chips = prmarmot_ffi::take_filter_chips(line.syntax.clone(), true);
        assert_eq!(chips.rest, "", "{}", line.syntax);
        assert_eq!(chips.chips.len(), line.syntax.split_whitespace().count());
    }
}
