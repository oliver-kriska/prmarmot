//! Spec-shaped fixtures, not captured responses. No hosted service is used.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use prmarmot_core::board::{
    Blocker, BoardConfig, BoardFetch, BoardScope, Category, Ci, Mode, ReviewState, Tracked,
    TrackedPrStatus,
};
use prmarmot_core::github::{GhError, RestResponse, RestTransport};
use prmarmot_core::provider::{Capabilities, Provider};
use prmarmot_core::pushin::{PushinProvider, MAX_BOARD_PAGES, MAX_CACHE_ENTRIES};
use prmarmot_core::search::RemoteFilter;
use serde_json::{json, Value};

const REPO: &str = "demo-labs/atlas";
const PULLS: &str = "repos/demo-labs/atlas/pulls";
const REVIEWS: &str = "repos/demo-labs/atlas/pulls/1/reviews";
const COMMENTS: &str = "repos/demo-labs/atlas/pulls/1/comments";

fn fixtures() -> Value {
    serde_json::from_str(include_str!("fixtures/pushin.json")).unwrap()
}

struct Data {
    fixture: Value,
    pages: BTreeMap<usize, Vec<Value>>,
    responses: BTreeMap<String, Value>,
    more: BTreeSet<String>,
    rate_headers: bool,
    error: Option<GhError>,
    calls: Vec<(String, Vec<(String, String)>)>,
}

struct Fake(Mutex<Data>);

impl Fake {
    fn new() -> Arc<Self> {
        let fixture = fixtures();
        Arc::new(Self(Mutex::new(Data {
            pages: BTreeMap::from([(1, vec![fixture["pull"].clone()])]),
            fixture,
            responses: BTreeMap::new(),
            more: BTreeSet::new(),
            rate_headers: true,
            error: None,
            calls: Vec::new(),
        })))
    }

    fn edit(&self, edit: impl FnOnce(&mut Data)) {
        edit(&mut self.0.lock().unwrap());
    }

    fn count(&self, path: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(p, _)| p == path)
            .count()
    }
}

impl RestTransport for Fake {
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, GhError> {
        self.rest_get_response(path, query).map(|r| r.body)
    }

    fn rest_get_response(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RestResponse, GhError> {
        let mut data = self.0.lock().unwrap();
        data.calls.push((
            path.into(),
            query
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ));
        if let Some(error) = &data.error {
            return Err(error.clone());
        }
        let page = query
            .iter()
            .find(|(key, _)| *key == "page")
            .map_or(1, |(_, value)| value.parse().unwrap());
        let body = if let Some(body) = data.responses.get(path) {
            body.clone()
        } else if path == PULLS {
            json!(data.pages.get(&page).cloned().unwrap_or_default())
        } else if path.ends_with("/reviews") {
            json!([data.fixture["review"]])
        } else if path.ends_with("/comments") || path == "notifications" || path == "user/repos" {
            json!([])
        } else if path.ends_with("/status") {
            data.fixture["status"].clone()
        } else if path == "user" {
            data.fixture["user"].clone()
        } else if path == "user/orgs" {
            json!([data.fixture["organization"]])
        } else if path == "orgs/demo-labs/repos" {
            json!([data.fixture["repository"]])
        } else if path == "repos/demo-labs/atlas/pulls/1" {
            data.fixture["pull"].clone()
        } else {
            panic!("unexpected request {path}");
        };
        let mut headers = vec![
            ("X-RateLimit-Limit".into(), "5000".into()),
            (
                "X-RateLimit-Remaining".into(),
                (5000 - data.calls.len()).to_string(),
            ),
            ("X-RateLimit-Reset".into(), "2000000000".into()),
        ];
        if !data.rate_headers {
            headers.clear();
        }
        if data.more.contains(path) || (path == PULLS && data.pages.contains_key(&(page + 1))) {
            // This deliberately isn't an approved host. It must never be followed.
            headers.push((
                "Link".into(),
                "<https://elsewhere.invalid/stolen>; rel=\"next\"".into(),
            ));
        }
        Ok(RestResponse { body, headers })
    }
}

fn fetch(provider: &dyn Provider, mode: Mode) -> Result<BoardFetch, GhError> {
    provider.fetch_view(
        mode,
        &BoardScope::Repository(REPO.into()),
        "morgan",
        &BoardConfig::default(),
        &RemoteFilter::default(),
        Tracked::default(),
        false,
    )
}

#[test]
fn approved_is_not_mergeable_and_missing_facts_are_not_blockers() {
    let fake = Fake::new();
    fake.edit(|d| {
        let mut earlier = d.fixture["review"].clone();
        earlier["id"] = json!(200);
        earlier["submitted_at"] = json!("2026-11-21T08:00:00Z");
        earlier["state"] = json!("CHANGES_REQUESTED");
        let mut later = d.fixture["review"].clone();
        later["id"] = json!(202);
        later["submitted_at"] = json!("2026-11-21T10:00:00Z");
        later["state"] = json!("COMMENTED");
        // Response order must not decide the standing verdict; a comment
        // after approval must not resurrect an older change request.
        d.responses
            .insert(REVIEWS.into(), json!([later, d.fixture["review"], earlier]));
    });
    let provider = PushinProvider::new(fake.clone());
    assert_eq!(provider.viewer_login(false).unwrap(), "morgan");
    assert_eq!(provider.discover_repos().unwrap().repos, [REPO]);
    let board = fetch(&provider, Mode::Authored).unwrap();
    let row = &board.rows[0];
    assert_eq!(row.capabilities, Capabilities::PUSHIN);
    assert_eq!(
        (row.category, row.ci, row.review_state),
        (Category::Await, Ci::Pass, ReviewState::Approved)
    );
    assert_eq!(row.note, "🟢 approved");
    assert!(!row.merge_state_clean());
    assert!(!row.conflict);
    assert!(row.blockers.is_empty());
    assert!(row.size.is_none());
    assert_eq!(board.rate.unwrap().remaining, 4992);
    assert!(!board.truncated);

    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["updated_at"] = json!("2026-11-21T11:00:00Z");
        d.pages.get_mut(&1).unwrap()[0]["head"] = json!({"ref":null,"sha":null});
        d.responses.insert(REVIEWS.into(), json!([]));
        d.rate_headers = false;
    });
    let mut board = fetch(&provider, Mode::Authored).unwrap();
    // Only 429 headers are documented. Never invent a budget or carry a
    // previously observed balance into a response that doesn't supply one.
    assert!(board.rate.is_none());
    let row = board.rows.remove(0);
    assert_eq!(row.category, Category::Await);
    assert!(!row
        .blockers
        .iter()
        .any(|b| matches!(b, Blocker::NoReviewers { .. })));
    assert_eq!(row.ci, Ci::None);
    assert!(row.note.contains("reviewer requests unavailable"));
    assert!(!prmarmot_core::layout::is_available_section(
        Mode::Authored,
        &row
    ));
}

#[test]
fn review_notifications_are_not_assignments_and_turns_come_from_replies() {
    let fake = Fake::new();
    fake.edit(|d| {
        let mut requested = d.fixture["pull"].clone();
        requested["user"] = d.fixture["review"]["user"].clone();
        let mut available = requested.clone();
        available["number"] = json!(2);
        let mut reviewed = requested.clone();
        reviewed["number"] = json!(3);
        d.pages.insert(1, vec![requested, available, reviewed]);
        d.responses
            .insert("notifications".into(), json!([d.fixture["notification"]]));
        let mut review = d.fixture["review"].clone();
        review["user"] = d.fixture["user"].clone();
        review["state"] = json!("COMMENTED");
        d.responses.insert(REVIEWS.into(), json!([review]));
        d.responses.insert(format!("{PULLS}/2/reviews"), json!([]));
        let mut root = d.fixture["comment"].clone();
        root["user"] = d.fixture["user"].clone();
        let mut reply = d.fixture["comment"].clone();
        reply["id"] = json!(302);
        reply["in_reply_to_id"] = json!(301);
        reply["created_at"] = json!("2026-11-21T10:00:00Z");
        d.responses.insert(COMMENTS.into(), json!([root, reply]));
    });
    let provider = PushinProvider::new(fake.clone());
    let board = fetch(&provider, Mode::Review).unwrap();
    assert_eq!(
        board.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(board.rows[0].category, Category::Todo);
    assert_eq!(board.rows[0].returned(), 1);
    assert!(
        board.rows[0].note.contains("author replied"),
        "{}",
        board.rows[0].note
    );
    assert!(board.rows[0].note.contains("not a standing assignment"));
    assert!(board.rows[0].requested.is_empty());
    assert!(board.rows[0].waiting_since.is_none());
    assert_eq!(board.rows[1].category, Category::Available);
    assert!(!board.rows[1].note.contains("needs your review"));
    let calls = &fake.0.lock().unwrap().calls;
    assert!(calls
        .iter()
        .any(|(p, q)| p == "notifications" && q.contains(&("all".into(), "true".into()))));
}

#[test]
fn cache_reuses_unchanged_details_but_revalidates_timestamps_pending_ci_and_old_keys() {
    let fake = Fake::new();
    let provider = PushinProvider::new(fake.clone());
    fetch(&provider, Mode::Authored).unwrap();
    fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(fake.count(REVIEWS), 1);
    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["updated_at"] = json!("2026-11-21T12:00:00Z");
        d.fixture["review"]["state"] = json!("CHANGES_REQUESTED");
    });
    let row = fetch(&provider, Mode::Authored).unwrap().rows.remove(0);
    assert_eq!(row.review_state, ReviewState::Changes);
    assert_eq!(fake.count(REVIEWS), 2);
    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["head"]["sha"] = json!("2222222");
        d.fixture["status"]["state"] = json!("pending");
    });
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap().rows[0].ci,
        Ci::Running
    );
    fake.edit(|d| {
        d.fixture["status"]["state"] = json!("success");
    });
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap().rows[0].ci,
        Ci::Pass
    );
    fake.edit(|d| {
        d.fixture["status"]["state"] = json!("failure");
    });
    // Same SHA, no updated_at change: completed reruns are eventually noticed.
    for _ in 0..3 {
        fetch(&provider, Mode::Authored).unwrap();
    }
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap().rows[0].ci,
        Ci::Fail
    );

    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["updated_at"] = json!("2026-11-21T13:00:00Z");
        d.responses
            .insert(COMMENTS.into(), json!([d.fixture["comment"]]));
    });
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap().rows[0].unresolved,
        1
    );
    fake.edit(|d| {
        // Resolution may not advance the PR timestamp: the spec is silent.
        d.responses.get_mut(COMMENTS).unwrap()[0]["resolved"] = json!(true);
    });
    let mut last = None;
    for _ in 0..3 {
        last = Some(fetch(&provider, Mode::Authored).unwrap());
    }
    assert_eq!(last.unwrap().rows[0].unresolved, 0);
}

#[test]
fn paging_stops_at_cap_keeps_detail_gaps_and_deduplicates_moving_rows() {
    let fake = Fake::new();
    fake.edit(|d| {
        for page in 2..=4 {
            let mut pr = d.fixture["pull"].clone();
            pr["number"] = json!(page);
            d.pages.insert(page, vec![d.fixture["pull"].clone(), pr]);
        }
        d.more.insert(COMMENTS.into());
        d.responses
            .insert(COMMENTS.into(), json!([d.fixture["comment"]]));
    });
    let provider = PushinProvider::new(fake.clone());
    let mut progress = Vec::new();
    let board = provider
        .fetch_view_with_progress(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &RemoteFilter::default(),
            Tracked::default(),
            false,
            &mut |event| progress.push(event),
        )
        .unwrap();
    assert_eq!(fake.count(PULLS), usize::from(MAX_BOARD_PAGES));
    assert_eq!(
        board.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(board.truncated);
    assert!(!board.pagination.can_load_more(Mode::Authored));
    assert!(board.rows[0].unresolved_capped);
    assert_eq!(progress.len(), 2);
    let unchanged = provider
        .fetch_more(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &board,
        )
        .unwrap();
    assert_eq!(unchanged.rows.len(), 3);
    assert_eq!(fake.count(PULLS), 3);
}

#[test]
fn detail_fanout_returns_a_truncated_board_before_the_request_budget_is_exhausted() {
    let fake = Fake::new();
    fake.edit(|d| {
        for page in 1..=3 {
            let rows = (0..30)
                .map(|i| {
                    let number = (page - 1) * 30 + i + 1;
                    let mut pr = d.fixture["pull"].clone();
                    pr["number"] = json!(number);
                    pr["head"]["sha"] = json!(format!("{number:040x}"));
                    d.more.insert(format!("{PULLS}/{number}/reviews"));
                    d.more.insert(format!("{PULLS}/{number}/comments"));
                    d.responses.insert(
                        format!("{PULLS}/{number}/comments"),
                        json!([d.fixture["comment"]]),
                    );
                    pr
                })
                .collect();
            d.pages.insert(page, rows);
        }
    });
    let provider = PushinProvider::new(fake.clone());
    let board = provider
        .fetch_view_with_progress(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &RemoteFilter::default(),
            Tracked::default(),
            false,
            &mut |_| {},
        )
        .unwrap();
    // Two list requests + 59 × (two reviews, two comments, one status) = 297.
    // The 60th row would exceed 300, although the board page cap allows 90.
    assert_eq!(board.rows.len(), 59);
    assert!(board.truncated);
    assert!(!board.pagination.can_load_more(Mode::Authored));
    assert_eq!(board.rate.unwrap().remaining, 4703);
    assert!(fake.0.lock().unwrap().calls.len() <= prmarmot_core::pushin::MAX_REQUESTS);
}

#[test]
fn capped_reviews_never_establish_approval_or_availability() {
    let fake = Fake::new();
    fake.edit(|d| {
        d.more.insert(REVIEWS.into());
    });
    let provider = PushinProvider::new(fake.clone());
    let board = fetch(&provider, Mode::Authored).unwrap();
    assert_ne!(board.rows[0].review_state, ReviewState::Approved);
    assert!(board.truncated);
    assert!(board.rows[0].note.contains("details truncated"));
    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["user"] = d.fixture["review"]["user"].clone();
    });
    assert!(fetch(&provider, Mode::Review).unwrap().rows.is_empty());
}

#[test]
fn fifo_and_payload_limits_prevent_retaining_every_visited_pr() {
    let fake = Fake::new();
    fake.edit(|d| {
        // A response can be within the HTTP bound yet too large to cache.
        let mut comment = d.fixture["comment"].clone();
        comment["path"] = json!("x".repeat(prmarmot_core::pushin::MAX_CACHE_BYTES));
        d.responses.insert(COMMENTS.into(), json!([comment]));
    });
    let provider = PushinProvider::new(fake.clone());
    fetch(&provider, Mode::Authored).unwrap();
    fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(fake.count(COMMENTS), 2);
    fake.edit(|d| {
        d.responses.clear();
    });
    let before = fake.count(REVIEWS);
    let provider = PushinProvider::new(fake.clone());
    // Two full boards fill 540 entries. Read #1 again in generation 3,
    // before age expiry, so only FIFO eviction can explain the reread.
    for offset in [0, 90] {
        fake.edit(|d| {
            for page in 1..=3 {
                let rows = (0..30)
                    .map(|i| {
                        let number = offset + (page - 1) * 30 + i + 1;
                        let mut pr = d.fixture["pull"].clone();
                        pr["number"] = json!(number);
                        pr["head"]["sha"] = json!(format!("{number:040x}"));
                        pr
                    })
                    .collect();
                d.pages.insert(page, rows);
            }
        });
        provider
            .fetch_view_with_progress(
                Mode::Authored,
                &BoardScope::Repository(REPO.into()),
                "morgan",
                &BoardConfig::default(),
                &RemoteFilter::default(),
                Tracked::default(),
                false,
                &mut |_| {},
            )
            .unwrap();
    }
    const { assert!(180 * 3 > MAX_CACHE_ENTRIES) };
    fake.edit(|d| {
        d.pages = BTreeMap::from([(1, vec![d.fixture["pull"].clone()])]);
    });
    fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(fake.count(REVIEWS), before + 2);
}

#[test]
fn missing_repository_and_inaccessible_tracked_pr_are_distinct() {
    let fake = Fake::new();
    fake.edit(|d| {
        d.error = Some(GhError::Http {
            status: 404,
            message: "not found".into(),
        });
    });
    let provider = PushinProvider::new(fake);
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap_err(),
        GhError::RepositoryNotFound(REPO.into())
    );
    let tracked = provider
        .fetch_tracked_status(&[format!("pushin:{REPO}#1")])
        .unwrap();
    assert_eq!(tracked.tracked[0].status, TrackedPrStatus::Inaccessible);
    assert!(provider
        .fetch_view(
            Mode::Authored,
            &BoardScope::AllRepositories,
            "morgan",
            &BoardConfig::default(),
            &RemoteFilter::default(),
            Tracked::default(),
            false
        )
        .is_err());
}

#[cfg(feature = "http")]
#[test]
fn loopback_transport_classifies_errors_honors_retry_after_and_does_not_redirect() {
    use prmarmot_core::github::{rate_limit::rate_limited_wait_secs, StaticToken};
    use prmarmot_core::pushin::http::HttpTransport;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    for status in [200, 401, 404, 429, 302] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = vec![0; 4096];
            let n = socket.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
            assert!(request.contains("authorization: bearer fixture-only"));
            assert!(request.starts_with("get /api/v1/user?"));
            let body = r#"{"login":"morgan"}"#;
            write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 120\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 2000000000\r\nLocation: https://must-not-follow.invalid/\r\n\r\n{body}", body.len()).unwrap();
        });
        let transport =
            HttpTransport::new(&host, Arc::new(StaticToken("fixture-only".into())), "test")
                .unwrap();
        let result = transport.rest_get_response("user", &[]);
        server.join().unwrap();
        match status {
            200 => assert_eq!(result.unwrap().body["login"], "morgan"),
            401 => assert_eq!(result.unwrap_err(), GhError::NotAuthenticated),
            429 => match result.unwrap_err() {
                GhError::RateLimited {
                    reset_epoch,
                    retry_after_secs,
                } => {
                    assert_eq!(
                        rate_limited_wait_secs(reset_epoch, retry_after_secs, 0),
                        120
                    );
                    assert_eq!(rate_limited_wait_secs(None, Some(1), 0), 60);
                    assert_eq!(rate_limited_wait_secs(None, Some(999999), 0), 900);
                }
                error => panic!("{error:?}"),
            },
            _ => assert!(matches!(result, Err(GhError::Http { status: s, .. }) if s == status)),
        }
    }
    assert!(HttpTransport::new(
        "attacker.invalid",
        Arc::new(StaticToken("fixture-only".into())),
        "test"
    )
    .is_err());
}
