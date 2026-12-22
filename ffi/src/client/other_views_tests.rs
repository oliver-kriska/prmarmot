//! `TrackedBoard.other_views` against core's own reading and against the two
//! views' own refreshes, all answered from one hand-written repository.

use std::sync::{Arc, Mutex};

use prmarmot_core::board as core_board;
use prmarmot_core::github::response::graphql_body;
use prmarmot_core::github::{GhError, GithubTransport as CoreTransport};
use prmarmot_core::search::RemoteFilter;
use serde_json::{json, Value};

use super::{BoardClient, ClientConfig, OtherViews, TrackedBoard};
use crate::error::FfiError;
use crate::transport::{GithubTransport, GraphqlRequest, HttpResponse, RestRequest, TokenSource};
use crate::types::{BoardScope, BoardSettings, FilterChip, Mode, PullRequest};

const REPO: &str = "acme/widgets";
/// 2026-12-22T16:00:00Z, three weeks after every fixture PR was opened.
const NOW: i64 = 1_797_955_200;
/// Few enough that All open needs several pages.
const PAGE: usize = 3;

/// One repository's open PRs, answered the way GitHub's searches would.
struct Repository {
    nodes: Vec<Value>,
    /// The All open page (from 0) that GitHub refuses.
    refuse_page: Option<usize>,
    asked: Mutex<Vec<&'static str>>,
}

impl Repository {
    fn new() -> Self {
        let mut draft = pr(2, "me");
        draft["isDraft"] = json!(true);
        let nodes = vec![
            pr(1, "me"),
            draft,
            // Your own with an open thread that you answered last.
            unresolved(asking(pr(3, "me"), "bob")),
            // Asked of you, asked of nobody, and asked of someone else, which
            // is in neither view.
            asking(pr(4, "bob"), "me"),
            pr(5, "erin"),
            asking(pr(6, "dave"), "alice"),
            asking(pr(7, "carol"), "me"),
        ];
        Self {
            nodes,
            refuse_page: None,
            asked: Mutex::new(Vec::new()),
        }
    }

    fn matching(&self, keep: impl Fn(&Value) -> bool) -> Vec<Value> {
        self.nodes.iter().filter(|pr| keep(pr)).cloned().collect()
    }

    fn answer(&self, body: &Value) -> Result<Value, u16> {
        let query = body["query"].as_str().unwrap();
        let variables = &body["variables"];
        let whole = json!({"hasNextPage": false, "endCursor": null});
        let own = |pr: &Value| pr["author"]["login"] == "me";
        let mut data = if query.contains("turns: nodes(ids:") {
            self.asked.lock().unwrap().push("turns");
            let ids = variables["tracked"].as_array().unwrap();
            let turns: Vec<Value> = ids
                .iter()
                .map(|id| {
                    json!({"id": id, "reviewThreads": {"nodes": [{
                        "isResolved": false,
                        "opened": {"nodes": [{"author": {"login": "bob"}}]},
                        "latest": {"nodes": [{"author": {"login": "me"},
                                              "createdAt": "2026-12-22T07:00:00Z"}]}
                    }]}})
                })
                .collect();
            json!({ "turns": turns })
        } else if variables["q"].is_null() {
            // Both halves in one request, or across all repositories in two.
            self.asked.lock().unwrap().push("review");
            json!({
                "requested": {"pageInfo": whole, "nodes": self.matching(|pr| asks_me(pr))},
                "available": {"pageInfo": whole,
                              "nodes": self.matching(|pr| !own(pr) && !asks_me(pr))}
            })
        } else if variables["q"].as_str().unwrap().contains("author:me") {
            self.asked.lock().unwrap().push("my prs");
            let nodes = self.matching(own);
            json!({"search": {"issueCount": nodes.len(), "pageInfo": whole, "nodes": nodes}})
        } else {
            self.asked.lock().unwrap().push("all open");
            let page = variables["after"]
                .as_str()
                .map_or(0, |cursor| cursor[1..].parse().unwrap());
            if self.refuse_page == Some(page) {
                return Err(502);
            }
            let end = ((page + 1) * PAGE).min(self.nodes.len());
            let next = (end < self.nodes.len()).then(|| format!("a{}", page + 1));
            let mut data = json!({"search": {
                "issueCount": self.nodes.len(),
                "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                "nodes": self.nodes[page * PAGE..end]
            }});
            if variables["requested"].is_string() {
                let ids: Vec<Value> = self
                    .matching(asks_me)
                    .iter()
                    .map(|pr| json!({"id": pr["id"]}))
                    .collect();
                data["requested"] = json!({ "nodes": ids });
            }
            data
        };
        data["scopeRepository"] = json!({ "nameWithOwner": REPO });
        data["rateLimit"] = json!({"limit": 5000, "remaining": 4990, "cost": 1,
                                   "resetAt": "2026-12-22T17:00:00Z"});
        Ok(json!({ "data": data }))
    }
}

/// As Swift answers it.
#[async_trait::async_trait]
impl GithubTransport for Repository {
    async fn send(&self, request: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        let (status, body) = match self.answer(&serde_json::from_str(&request.body).unwrap()) {
            Ok(body) => (200, body.to_string()),
            Err(status) => (status, String::new()),
        };
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body,
        })
    }

    async fn get(&self, _: RestRequest) -> Result<HttpResponse, FfiError> {
        unreachable!("a board sends no REST request")
    }
}

/// As core asks it directly, with nothing of this crate in between.
struct Direct<'a>(&'a Repository);

impl CoreTransport for Direct<'_> {
    fn graphql(&self, query: &str, variables: &[(&str, &str)]) -> Result<Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        self.0
            .answer(&graphql_body(query, variables, ids))
            .map_err(|status| GhError::Http {
                status,
                message: String::new(),
            })
    }
}

struct Token;

#[async_trait::async_trait]
impl TokenSource for Token {
    async fn token(&self) -> Result<String, FfiError> {
        Ok("ghu_test".into())
    }
}

fn pr(number: u64, author: &str) -> Value {
    json!({
        "id": format!("PR_{number}"),
        "number": number,
        "title": format!("Change {number}"),
        "isDraft": false,
        "reviewDecision": null,
        "mergeable": "MERGEABLE",
        "createdAt": "2026-12-01T10:00:00Z",
        "updatedAt": format!("2026-12-22T{:02}:00:00Z", 15 - number),
        "author": {"login": author},
        "repository": {"nameWithOwner": REPO},
        "headRepository": {"nameWithOwner": REPO},
        "baseRefName": "main",
        "headRefName": format!("branch-{number}"),
        "labels": {"nodes": []},
        "reviewRequests": {"totalCount": 0, "nodes": []},
        "reviews": {"nodes": []},
        "reviewThreads": {"totalCount": 0, "nodes": []},
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}
    })
}

fn asking(mut pr: Value, login: &str) -> Value {
    pr["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": login}}
    ]});
    pr
}

fn asks_me(pr: &Value) -> bool {
    pr["reviewRequests"]["nodes"][0]["requestedReviewer"]["login"] == "me"
}

fn unresolved(mut pr: Value) -> Value {
    pr["reviewThreads"] = json!({"totalCount": 1, "nodes": [{"isResolved": false}]});
    pr
}

fn client(repository: &Arc<Repository>) -> Arc<BoardClient> {
    BoardClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-ffi-test/0".into(),
        },
        repository.clone(),
        Arc::new(Token),
    )
}

fn settings() -> BoardSettings {
    BoardSettings {
        stale_after_days: 5,
        ..crate::default_board_settings()
    }
}

fn one_repository() -> BoardScope {
    BoardScope::Repository { name: REPO.into() }
}

fn all_open(client: &BoardClient, chips: Vec<FilterChip>) -> TrackedBoard {
    futures::executor::block_on(client.fetch_all_open(
        REPO.into(),
        chips,
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap()
}

fn tracking(client: &BoardClient, mode: Mode, scope: BoardScope) -> TrackedBoard {
    futures::executor::block_on(client.fetch_board_tracking(
        mode,
        scope,
        settings(),
        NOW,
        Vec::new(),
    ))
    .unwrap()
}

fn numbers(rows: &[PullRequest]) -> Vec<u64> {
    let mut numbers: Vec<u64> = rows.iter().map(|row| row.number).collect();
    numbers.sort_unstable();
    numbers
}

#[test]
fn a_whole_all_open_brings_my_prs_and_the_queue_as_core_reads_them() {
    let repository = Arc::new(Repository::new());
    let client = client(&repository);
    let fetched = all_open(&client, Vec::new());
    assert_eq!(
        *repository.asked.lock().unwrap(),
        ["all open", "all open", "all open", "turns"],
        "the two views cost no request"
    );
    assert_eq!(fetched.board.rows.len(), repository.nodes.len());
    let OtherViews { authored, review } = fetched.other_views.expect("a whole repository");
    assert_eq!(numbers(&authored.rows), [1, 2, 3]);
    assert_eq!(numbers(&review.rows), [4, 5, 7]);

    // Core's own reading, converted with the same clock and stale limit.
    let mut core = core_board::fetch_view_with_progress(
        &Direct(&repository),
        core_board::Mode::AllOpen,
        &core_board::BoardScope::Repository(REPO.into()),
        "me",
        &settings().to_core().unwrap(),
        &RemoteFilter::default(),
        core_board::Tracked::default(),
        core_board::PageSize::Full,
        &mut |_| {},
    )
    .unwrap();
    let core = core.take_other_views().unwrap();
    let now = crate::types::instant(NOW).unwrap();
    let converted = |rows: &[core_board::BoardRow]| -> Vec<PullRequest> {
        rows.iter()
            .map(|row| PullRequest::from_row(row, now, settings().stale_after_days))
            .collect()
    };
    assert_eq!(authored.rows, converted(&core.authored));
    assert_eq!(review.rows, converted(&core.review));
    assert!(review.rows.iter().any(|row| row.stale), "the limit is used");

    // And what each view's own refresh brings.
    for (derived, mode) in [(&authored, Mode::Authored), (&review, Mode::Review)] {
        assert_eq!(derived.mode, mode);
        assert_eq!(
            derived.rows,
            tracking(&client, mode, one_repository()).board.rows
        );
        assert!(!derived.truncated);
        assert!(!derived.more_pages_available);
        assert!(!derived.page_limit_reached);
        assert_eq!(derived.access_notice, None);
        assert_eq!(derived.rate_limit, None, "All open's board carries it");
    }
    assert!(fetched.board.rate_limit.is_some());
    assert_eq!(authored.total, Some(3));
    assert_eq!(review.total, None);
}

#[test]
fn every_whole_all_open_brings_them_and_load_more_knows_none() {
    let client = client(&Arc::new(Repository::new()));
    assert!(all_open(&client, Vec::new()).other_views.is_some());
    assert!(all_open(&client, Vec::new()).other_views.is_some());
    assert!(tracking(&client, Mode::AllOpen, one_repository())
        .other_views
        .is_some());

    let kept = client.recall(core_board::Mode::AllOpen);
    assert!(kept.unwrap().take_other_views().is_none());
    // Showing a view read from All open is not having fetched it.
    for mode in [Mode::Authored, Mode::Review] {
        assert!(!client.has_more(mode));
        let more = client.load_more(mode, one_repository(), settings(), NOW);
        assert!(matches!(
            futures::executor::block_on(more),
            Err(FfiError::Invalid { .. })
        ));
    }
}

#[test]
fn part_of_a_repository_brings_no_other_views() {
    let mut repository = Repository::new();
    repository.refuse_page = Some(1);
    let fetched = all_open(&client(&Arc::new(repository)), Vec::new());
    assert!(fetched.board.truncated, "the first page is kept");
    assert_eq!(fetched.board.rows.len(), PAGE);
    assert_eq!(fetched.other_views, None);
}

#[test]
fn a_chip_sent_to_github_brings_no_other_views() {
    // The stand-in answers a filtered search with every PR, so only the chip
    // tells this board from a whole one.
    for typed in ["label:bug", "author:bob"] {
        let client = client(&Arc::new(Repository::new()));
        let chips = crate::take_filter_chips(typed.into(), true).chips;
        assert_eq!(chips.len(), 1, "{typed}");
        let fetched = all_open(&client, chips);
        assert_eq!(fetched.board.rows.len(), 7);
        assert!(!fetched.board.truncated);
        assert_eq!(fetched.other_views, None, "{typed}");
    }
}

#[test]
fn no_other_view_or_scope_brings_them() {
    let client = client(&Arc::new(Repository::new()));
    for mode in [Mode::Authored, Mode::Review] {
        for scope in [one_repository(), BoardScope::AllRepositories] {
            let fetched = tracking(&client, mode, scope);
            assert_eq!(fetched.other_views, None, "{mode:?}");
        }
    }
    // All open has no all-repositories form at all.
    let refused = futures::executor::block_on(client.fetch_board_tracking(
        Mode::AllOpen,
        BoardScope::AllRepositories,
        settings(),
        NOW,
        Vec::new(),
    ));
    assert!(matches!(refused, Err(FfiError::Invalid { .. })));
}
