//! Fixtures in the shape of live Pushin responses (2026-11-21: same keys,
//! same nulls, `head.sha` null); every value is invented. No hosted service
//! is used.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use prmarmot_core::board::{
    Blocker, BoardConfig, BoardFetch, BoardScope, Category, Ci, Mode, ReviewState, Tracked,
    TrackedPrStatus,
};
use prmarmot_core::github::{GhError, RestResponse, RestTransport};
use prmarmot_core::provider::{Capabilities, Provider};
use prmarmot_core::pushin::{PushinProvider, MAX_BOARD_PAGES};
use prmarmot_core::search::{RemoteFilter, Search, StaleRule};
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
    refused: BTreeMap<String, GhError>,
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
            refused: BTreeMap::new(),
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
        if let Some(error) = data.refused.get(path) {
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
        // Live Pushin sends these five on every successful response.
        let mut headers = vec![
            ("X-RateLimit-Limit".into(), "5000".into()),
            (
                "X-RateLimit-Remaining".into(),
                (5000 - data.calls.len()).to_string(),
            ),
            ("X-RateLimit-Reset".into(), "2000000000".into()),
            ("X-RateLimit-Used".into(), data.calls.len().to_string()),
            ("X-RateLimit-Resource".into(), "core".into()),
        ];
        if !data.rate_headers {
            headers.clear();
        }
        // Live `Link` URLs name `pushin.eu/api/v1`, not the API host the
        // transport talks to, and the last page carries only `prev`. The
        // provider reads the relation and pages its own path; a URL is never
        // followed, so a foreign host here would be harmless too.
        let mut links = Vec::new();
        if data.more.contains(path) || (path == PULLS && data.pages.contains_key(&(page + 1))) {
            links.push(format!(
                "<https://pushin.eu/api/v1/{path}?page={}&per_page=30>; rel=\"next\"",
                page + 1
            ));
        }
        if page > 1 {
            links.push(format!(
                "<https://pushin.eu/api/v1/{path}?page={}&per_page=30>; rel=\"prev\"",
                page - 1
            ));
        }
        if !links.is_empty() {
            headers.push(("Link".into(), links.join(", ")));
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
        prmarmot_core::board::PageSize::Full,
    )
}

fn stale_rule() -> StaleRule {
    StaleRule {
        now: chrono::DateTime::from_timestamp(2_000_000_000, 0).unwrap(),
        after_days: 7,
    }
}

#[test]
fn pushin_offers_no_viewed_marks_to_seed_from() {
    assert!(!PushinProvider::new(Fake::new()).reads_viewed_marks());
}

#[test]
fn search_matches_pushin_facts_not_missing_capabilities() {
    let fake = Fake::new();
    fake.edit(|d| {
        let mut draft = d.fixture["pull"].clone();
        draft["number"] = json!(2);
        draft["draft"] = json!(true);
        draft["head"]["sha"] = json!("2222222");
        d.responses.insert(format!("{PULLS}/2/reviews"), json!([]));
        let mut failed = d.fixture["status"].clone();
        failed["state"] = json!("failure");
        d.responses
            .insert(format!("repos/{REPO}/commits/2222222/status"), failed);
        d.pages.get_mut(&1).unwrap().push(draft);
    });
    let provider = PushinProvider::new(fake);
    let board = fetch(&provider, Mode::AllOpen).unwrap();
    for (query, expected) in [
        ("state:approved ci:pass", &[1][..]),
        ("is:draft ci:fail", &[2][..]),
        ("is:draft ci:pass", &[][..]),
        ("is:conflict", &[][..]),
    ] {
        let actual: Vec<_> = board
            .rows
            .iter()
            .filter(|row| Search::query(query).matches(row, stale_rule()))
            .map(|row| row.number)
            .collect();
        assert_eq!(actual, expected, "{query}");
    }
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
    // Live responses carry the budget, but never invent one or carry a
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
    assert!(!Search::query("state:waiting").matches(&board.rows[0], stale_rule()));
    assert_eq!(board.rows[1].category, Category::Available);
    assert!(!board.rows[1].note.contains("needs your review"));
    let calls = &fake.0.lock().unwrap().calls;
    assert!(calls
        .iter()
        .any(|(p, q)| p == "notifications" && q.contains(&("all".into(), "true".into()))));
}

#[test]
fn cache_reuses_unchanged_details_but_revalidates_timestamps_and_old_keys() {
    let fake = Fake::new();
    let provider = PushinProvider::new(fake.clone());
    fetch(&provider, Mode::Authored).unwrap();
    fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(fake.count(REVIEWS), 1);
    assert_eq!(fake.count(COMMENTS), 1);
    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["updated_at"] = json!("2026-11-21T12:00:00Z");
        d.fixture["review"]["state"] = json!("CHANGES_REQUESTED");
    });
    let row = fetch(&provider, Mode::Authored).unwrap().rows.remove(0);
    assert_eq!(row.review_state, ReviewState::Changes);
    assert_eq!(fake.count(REVIEWS), 2);
    assert_eq!(fake.count(COMMENTS), 2);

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
    for _ in 0..2 {
        assert_eq!(
            fetch(&provider, Mode::Authored).unwrap().rows[0].unresolved,
            1
        );
    }
    assert_eq!(
        fetch(&provider, Mode::Authored).unwrap().rows[0].unresolved,
        0
    );
    assert_eq!((fake.count(REVIEWS), fake.count(COMMENTS)), (4, 4));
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
            prmarmot_core::board::PageSize::Full,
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

/// A PR on `head`, based on `base`.
fn on_branch(fixture: &Value, number: u64, base: &str, head: &str) -> Value {
    let mut pr = fixture["pull"].clone();
    pr["number"] = json!(number);
    pr["base"]["ref"] = json!(base);
    pr["head"]["ref"] = json!(head);
    pr
}

/// A tree layer: (stack number, parent PR, depth).
type Layer = (u64, Option<u64>, u64);

/// Each row's number with the loaded PR its base branch belongs to, and its
/// tree layer: (number, base PR, layer).
fn tree(board: &BoardFetch) -> Vec<(u64, Option<u64>, Option<Layer>)> {
    let mut rows: Vec<_> = board
        .rows
        .iter()
        .map(|row| {
            let layer = row.stack.as_ref().and_then(|stack| {
                let branch = stack.branch?;
                Some((stack.number, branch.parent, branch.depth))
            });
            (row.number, row.base_pr, layer)
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn a_pr_based_on_another_prs_branch_forms_a_tree() {
    let fake = Fake::new();
    fake.edit(|d| {
        let pages = vec![
            on_branch(&d.fixture, 1, "main", "keep-board"),
            on_branch(&d.fixture, 2, "keep-board", "keep-board-tests"),
            on_branch(&d.fixture, 3, "main", "unrelated"),
        ];
        d.pages.insert(1, pages);
    });
    let board = fetch(&PushinProvider::new(fake), Mode::Authored).unwrap();
    // Pushin resolves every head branch in the base repository.
    assert!(board
        .rows
        .iter()
        .all(|row| row.head_repo.as_deref() == Some(REPO)));
    assert_eq!(
        tree(&board),
        [
            (1, None, Some((1, None, 0))),
            (2, Some(1), Some((1, Some(1), 1))),
            (3, None, None),
        ]
    );
}

#[test]
fn a_tree_whose_root_is_on_a_later_page_forms_when_that_page_loads() {
    let fake = Fake::new();
    fake.edit(|d| {
        let child = on_branch(&d.fixture, 2, "keep-board", "keep-board-tests");
        let root = on_branch(&d.fixture, 1, "main", "keep-board");
        d.pages.insert(1, vec![child]);
        d.pages.insert(2, vec![root]);
    });
    let provider = PushinProvider::new(fake.clone());
    // The command-line tool's first page: the root is not loaded yet.
    let first = fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(tree(&first), [(2, None, None)]);
    // Load more brings the root in, and the tree with it.
    let more = provider
        .fetch_more(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &first,
        )
        .unwrap();
    let linked = [
        (1, None, Some((1, None, 0))),
        (2, Some(1), Some((1, Some(1), 1))),
    ];
    assert_eq!(tree(&more), linked);
    // The app's refresh loads every page by itself and links them too.
    let all = provider
        .fetch_view_with_progress(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &RemoteFilter::default(),
            Tracked::default(),
            prmarmot_core::board::PageSize::Full,
            &mut |_| {},
        )
        .unwrap();
    assert_eq!(tree(&all), linked);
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
            prmarmot_core::board::PageSize::Full,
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
fn an_oversized_detail_is_not_cached() {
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
    assert_eq!(fake.count(REVIEWS), 1);
}

#[test]
fn board_404_surfaces_while_tracked_404_is_inaccessible() {
    let fake = Fake::new();
    fake.edit(|d| {
        d.error = Some(GhError::Http {
            status: 404,
            message: "not found".into(),
        });
    });
    let provider = PushinProvider::new(fake);
    assert!(matches!(
        fetch(&provider, Mode::Authored),
        Err(GhError::Http { status: 404, .. })
    ));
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
            prmarmot_core::board::PageSize::Full
        )
        .is_err());
}

/// Watched PRs 1 to 4 on a My PRs refresh: 1 and 2 as rows, 3 and 4 as
/// states, each its own PR in the fixture's shape.
fn watching(fake: &Arc<Fake>) -> Result<BoardFetch, GhError> {
    fake.edit(|d| {
        for number in 2..=4 {
            let mut pr = d.fixture["pull"].clone();
            pr["number"] = json!(number);
            d.responses.insert(format!("{PULLS}/{number}"), pr);
            for detail in ["reviews", "comments"] {
                d.responses
                    .insert(format!("{PULLS}/{number}/{detail}"), json!([]));
            }
        }
    });
    let id = |n: u64| format!("pushin:{REPO}#{n}");
    PushinProvider::new(fake.clone()).fetch_view(
        Mode::Authored,
        &BoardScope::Repository(REPO.into()),
        "morgan",
        &BoardConfig::default(),
        &RemoteFilter::default(),
        Tracked {
            rows: &[id(1), id(2)],
            status: &[id(3), id(4)],
        },
        prmarmot_core::board::PageSize::Full,
    )
}

fn left(board: &BoardFetch) -> Vec<(String, TrackedPrStatus, bool)> {
    board
        .tracked
        .iter()
        .map(|t| {
            let number = t.pr_id.rsplit('#').next().unwrap().to_owned();
            (number, t.status, t.row.is_some())
        })
        .collect()
}

/// A refusal for one watched PR or one of its details leaves that PR out
/// of the results and the next one is read.
#[test]
fn a_watched_pr_whose_read_fails_is_left_out_of_the_refresh() {
    let refused = |status| GhError::Http {
        status,
        message: "fixture".into(),
    };
    let fake = Fake::new();
    fake.edit(|d| {
        d.refused.insert(format!("{PULLS}/2/reviews"), refused(403));
        d.refused.insert(format!("{PULLS}/3"), refused(500));
        d.refused.insert(format!("{PULLS}/4"), refused(503));
    });
    let board = watching(&fake).unwrap();
    assert_eq!(board.rows.len(), 1);
    assert_eq!(left(&board), [("1".into(), TrackedPrStatus::Open, true)]);
    // A missing PR is still "unavailable", in the same refresh.
    fake.edit(|d| {
        d.refused.insert(format!("{PULLS}/3"), refused(404));
    });
    let board = watching(&fake).unwrap();
    assert_eq!(
        left(&board),
        [
            ("1".into(), TrackedPrStatus::Open, true),
            ("3".into(), TrackedPrStatus::Inaccessible, false),
        ]
    );
}

#[test]
fn a_watched_timeout_keeps_the_board_and_stops_at_the_first_stall() {
    for path in ["2", "2/reviews", "2/comments", "3"] {
        let fake = Fake::new();
        let stalled = format!("{PULLS}/{path}");
        fake.edit(|d| {
            d.refused
                .insert(stalled.clone(), GhError::Timeout("fixture".into()));
        });
        let board = watching(&fake).unwrap();
        assert_eq!(board.rows.len(), 1);
        assert!(!board.truncated);
        let mut expected = vec![("1".into(), TrackedPrStatus::Open, true)];
        if path == "3" {
            expected.push(("2".into(), TrackedPrStatus::Open, true));
        }
        assert_eq!(left(&board), expected);
        assert_eq!(fake.count(&stalled), 1);
        fake.edit(|d| assert_eq!(d.calls.last().unwrap().0, stalled));
    }
}

#[test]
fn a_watched_read_stops_on_sign_in_errors_or_rate_limits() {
    let limited = GhError::ProviderRateLimited {
        provider: "Pushin",
        reset_epoch: None,
        retry_after_secs: Some(60),
    };
    for (path, error) in [
        (format!("{PULLS}/2"), GhError::PushinTokenRejected),
        (format!("{PULLS}/2/comments"), GhError::PushinTokenRejected),
        (format!("{PULLS}/3"), limited.clone()),
        (format!("{PULLS}/2/reviews"), limited.clone()),
    ] {
        let fake = Fake::new();
        fake.edit(|d| {
            d.refused.insert(path.clone(), error.clone());
        });
        let refreshed = watching(&fake);
        assert_eq!(fake.count(&format!("{PULLS}/4")), 0, "{path}");
        assert_eq!(refreshed.unwrap_err(), error, "{path}");
    }
}

/// Read alone (`pr`, each `watch --pr` poll), a watched PR's failed read is
/// still the answer, as before.
#[test]
fn a_watched_pr_read_alone_still_returns_its_error() {
    let fake = Fake::new();
    let timeout = GhError::Timeout("fixture".into());
    fake.edit(|d| {
        d.refused.insert(format!("{PULLS}/2"), timeout.clone());
        d.refused.insert(PULLS.into(), timeout.clone());
        d.refused.insert(
            format!("{PULLS}/1"),
            GhError::Http {
                status: 500,
                message: "fixture".into(),
            },
        );
    });
    assert_eq!(watching(&fake).unwrap_err(), timeout);
    let provider = PushinProvider::new(fake);
    let ids = [format!("pushin:{REPO}#2")];
    assert_eq!(
        provider
            .fetch_tracked(&ids, "morgan", &BoardConfig::default())
            .unwrap_err(),
        timeout
    );
    assert_eq!(provider.fetch_tracked_status(&ids).unwrap_err(), timeout);
    let ids = [format!("pushin:{REPO}#1")];
    assert!(matches!(
        provider.fetch_tracked(&ids, "morgan", &BoardConfig::default()),
        Err(GhError::Http { status: 500, .. })
    ));
    assert!(matches!(
        provider.fetch_tracked_status(&ids),
        Err(GhError::Http { status: 500, .. })
    ));
}

/// One whole HTTP request off `socket`: the request line and headers up to
/// the blank line, then `Content-Length` bytes of body if one is announced.
/// A single `read` can return part of a request split across segments, and
/// a fixture that closes with data unread can reset the connection.
#[cfg(feature = "http")]
fn read_request(socket: &std::net::TcpStream) -> String {
    use std::io::{BufRead, BufReader, Read};
    let mut reader = BufReader::new(socket);
    let mut seen = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
        seen.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    seen.push_str(&String::from_utf8_lossy(&body));
    seen
}

#[cfg(feature = "http")]
#[test]
fn loopback_transport_classifies_errors_honors_retry_after_and_does_not_redirect() {
    use prmarmot_core::github::{rate_limit::rate_limited_wait_secs, StaticToken};
    use prmarmot_core::pushin::http::HttpTransport;
    use std::io::Write;
    use std::net::TcpListener;

    for (status, remaining, retry_after, wait) in [
        (200, 5000, None, None),
        (401, 5000, None, None),
        (403, 5000, None, None),
        (404, 5000, None, None),
        (429, 5000, Some(1), Some(60)),
        (429, 5000, Some(999_999), Some(900)),
        (403, 5000, Some(120), Some(120)),
        (403, 0, None, Some(900)),
        (302, 5000, None, None),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let request = read_request(&socket).to_lowercase();
            assert!(request.contains("authorization: bearer fixture-only"));
            assert!(request.starts_with("get /api/v1/user?"));
            let body = r#"{"login":"morgan"}"#;
            let retry = retry_after
                .map(|secs| format!("Retry-After: {secs}\r\n"))
                .unwrap_or_default();
            write!(socket, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n{retry}X-RateLimit-Remaining: {remaining}\r\nX-RateLimit-Reset: 2000000000\r\nLocation: https://must-not-follow.invalid/\r\n\r\n{body}", body.len()).unwrap();
        });
        let transport =
            HttpTransport::new(&host, Arc::new(StaticToken("fixture-only".into())), "test")
                .unwrap();
        let result = transport.rest_get_response("user", &[]);
        server.join().unwrap();
        match (status, wait) {
            (200, _) => assert_eq!(result.unwrap().body["login"], "morgan"),
            (401, _) => {
                let error = result.unwrap_err();
                assert_eq!(error, GhError::PushinTokenRejected);
                assert!(error.to_string().contains("expired, or revoked"));
            }
            (_, Some(wait)) => match result.unwrap_err() {
                GhError::ProviderRateLimited {
                    provider: "Pushin",
                    reset_epoch,
                    retry_after_secs,
                } => {
                    assert_eq!(retry_after_secs, retry_after);
                    assert_eq!(
                        rate_limited_wait_secs(reset_epoch, retry_after_secs, 0),
                        wait
                    );
                }
                error => panic!("{error:?}"),
            },
            (403, _) => assert!(
                matches!(result, Err(GhError::Http { status: 403, message }) if message.contains("permissions and scopes"))
            ),
            (404, _) => assert!(
                matches!(result, Err(GhError::Http { status: 404, message }) if message.contains("hidden from this token or missing"))
            ),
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

#[test]
fn ci_is_read_by_branch_while_head_sha_is_null_and_by_sha_when_pushin_sends_one() {
    let fake = Fake::new();
    fake.edit(|d| {
        d.pages.get_mut(&1).unwrap()[0]["head"]["ref"] = json!("test/keep-board");
        d.fixture["status"]["state"] = json!("failure");
        d.fixture["status"]["statuses"][0]["state"] = json!("failure");
    });
    let provider = PushinProvider::new(fake.clone());
    assert!(provider.capabilities().success_rate_limit_headers);
    let encoded = "repos/demo-labs/atlas/commits/test%2Fkeep-board/status";
    let row = fetch(&provider, Mode::Authored).unwrap().rows.remove(0);
    assert_eq!(row.ci, Ci::Fail);
    assert_eq!(row.failed_checks.len(), 1);
    // The resolved commit comes from the status, not the PR object.
    assert_eq!(
        row.head_oid.as_deref(),
        Some("1111111111111111111111111111111111111111")
    );
    fetch(&provider, Mode::Authored).unwrap();
    // A workflow result does not move updated_at: the branch status is asked
    // every read while reviews are served from the cache.
    assert_eq!((fake.count(encoded), fake.count(REVIEWS)), (2, 1));

    // No workflow ran: Pushin says "pending" with no statuses.
    fake.edit(|d| d.fixture["status"] = d.fixture["status_none"].clone());
    let row = fetch(&provider, Mode::Authored).unwrap().rows.remove(0);
    assert_eq!(row.ci, Ci::None);

    // A terminal status can change even when the SHA and updated_at do not.
    fake.edit(|d| {
        d.fixture["status"] = fixtures()["status"].clone();
        d.pages.get_mut(&1).unwrap()[0]["head"]["sha"] =
            json!("3333333333333333333333333333333333333333");
    });
    let sha_status =
        "repos/demo-labs/atlas/commits/3333333333333333333333333333333333333333/status";
    for (status, expected) in [
        ("success", Ci::Pass),
        ("pending", Ci::Running),
        ("failure", Ci::Fail),
    ] {
        fake.edit(|d| d.fixture["status"]["state"] = json!(status));
        let row = fetch(&provider, Mode::Authored).unwrap().rows.remove(0);
        assert_eq!(row.ci, expected);
        assert_eq!(
            row.head_oid.as_deref(),
            Some("3333333333333333333333333333333333333333")
        );
    }
    assert_eq!(fake.count(sha_status), 3);
    assert_eq!(fake.count(encoded), 3);
}

#[test]
fn status_access_errors_are_row_local_but_throttling_and_detail_errors_surface() {
    let fake = Fake::new();
    let path = format!("repos/{REPO}/commits/1111111/status");
    fake.edit(|d| {
        let mut second = d.fixture["pull"].clone();
        second["number"] = json!(2);
        let rows = d.pages.get_mut(&1).unwrap();
        rows[0]["head"]["sha"] = json!("1111111");
        rows.push(second);
    });
    let provider = PushinProvider::new(fake.clone());
    for status in [403, 404] {
        fake.edit(|d| {
            d.refused.insert(
                path.clone(),
                GhError::Http {
                    status,
                    message: "fixture".into(),
                },
            );
        });
        let board = fetch(&provider, Mode::Authored).unwrap();
        assert_eq!(
            board.rows.iter().map(|row| row.ci).collect::<Vec<_>>(),
            [Ci::None, Ci::Pass]
        );
        assert!(!board.truncated);
    }
    let throttle = GhError::ProviderRateLimited {
        provider: "Pushin",
        reset_epoch: None,
        retry_after_secs: Some(120),
    };
    fake.edit(|d| {
        d.refused.insert(path, throttle.clone());
    });
    assert_eq!(fetch(&provider, Mode::Authored).unwrap_err(), throttle);
    fake.edit(|d| {
        d.refused.insert(
            REVIEWS.into(),
            GhError::Http {
                status: 403,
                message: "fixture".into(),
            },
        );
    });
    assert!(matches!(
        fetch(&PushinProvider::new(fake), Mode::Authored),
        Err(GhError::Http { status: 403, .. })
    ));
}

#[test]
fn a_second_page_is_asked_on_our_path_with_our_page_number() {
    let fake = Fake::new();
    fake.edit(|d| {
        let page = |first: u64| {
            (first..first + 30)
                .map(|number| {
                    let mut pr = d.fixture["pull"].clone();
                    pr["number"] = json!(number);
                    pr
                })
                .collect::<Vec<_>>()
        };
        let (one, two) = (page(1), page(31));
        d.pages.insert(1, one);
        d.pages.insert(2, two[..5].to_vec());
    });
    let provider = PushinProvider::new(fake.clone());
    let first = fetch(&provider, Mode::Authored).unwrap();
    assert_eq!(first.rows.len(), 30);
    assert!(first.pagination.can_load_more(Mode::Authored));
    let both = provider
        .fetch_more(
            Mode::Authored,
            &BoardScope::Repository(REPO.into()),
            "morgan",
            &BoardConfig::default(),
            &first,
        )
        .unwrap();
    assert_eq!(both.rows.len(), 35);
    assert!(!both.pagination.can_load_more(Mode::Authored));
    assert!(!both.truncated);
    let pages: Vec<_> = fake
        .0
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(path, _)| path == PULLS)
        .map(|(_, query)| {
            let get = |key: &str| query.iter().find(|(k, _)| k == key).unwrap().1.clone();
            (get("page"), get("per_page"))
        })
        .collect();
    assert_eq!(
        pages,
        [("1".into(), "30".into()), ("2".into(), "30".into())]
    );
}

#[cfg(feature = "http")]
#[test]
fn an_encoded_branch_reaches_the_wire_intact_and_other_escapes_never_leave() {
    use prmarmot_core::github::StaticToken;
    use prmarmot_core::pushin::http::HttpTransport;
    use std::io::Write;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let line = read_request(&socket).lines().next().unwrap().to_owned();
        let body = r#"{"state":"pending","statuses":[],"total_count":0,"sha":null}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        line
    });
    let transport =
        HttpTransport::new(&host, Arc::new(StaticToken("fixture-only".into())), "test").unwrap();
    for smuggled in ["%2e%2e", "a%3Fb", "a%2fb"] {
        assert!(transport
            .rest_get_response(&format!("repos/o/r/commits/{smuggled}/status"), &[])
            .is_err());
    }
    transport
        .rest_get_response("repos/o/r/commits/test%2Fkeep-board/status", &[])
        .unwrap();
    assert!(server
        .join()
        .unwrap()
        .starts_with("GET /api/v1/repos/o/r/commits/test%2Fkeep-board/status?"));
}

/// Every capability declared off must be backed by the provider never asking
/// for it: these endpoints answered 404 live (2026-11-21) or do not exist.
#[test]
fn declared_absent_capabilities_never_reach_their_endpoints() {
    let fake = Fake::new();
    let provider = PushinProvider::new(fake.clone());
    let caps = provider.capabilities();
    type Probe = fn(&str) -> bool;
    let forbidden: [(bool, &str, Probe); 7] = [
        (caps.reviewer_requests, "requested_reviewers", |p| {
            p.ends_with("/requested_reviewers")
        }),
        (caps.change_size, "PR files", |p| p.ends_with("/files")),
        (caps.commits_since_review, "PR commits", |p| {
            p.ends_with("/commits")
        }),
        (caps.mergeability, "merge", |p| p.ends_with("/merge")),
        (caps.all_repositories, "search", |p| {
            p.starts_with("search/")
        }),
        (caps.embedded_details, "check runs", |p| {
            p.ends_with("/check-runs")
        }),
        (caps.review_request_times, "timeline", |p| {
            p.ends_with("/timeline")
        }),
    ];
    provider.viewer_login(false).unwrap();
    provider.discover_repos().unwrap();
    for mode in [Mode::Authored, Mode::Review, Mode::AllOpen] {
        let board = fetch(&provider, mode).unwrap();
        // Declared on: the budget comes from a successful response.
        assert!(caps.success_rate_limit_headers && board.rate.is_some());
    }
    provider
        .fetch_tracked(
            &[format!("pushin:{REPO}#1")],
            "morgan",
            &BoardConfig::default(),
        )
        .unwrap();
    let calls = fake.0.lock().unwrap().calls.clone();
    assert!(calls.len() > 10);
    for (path, _) in calls {
        assert_ne!(path, "rate_limit", "GET /rate_limit is 404 on Pushin");
        for (declared, name, probe) in &forbidden {
            assert!(
                *declared || !probe(&path),
                "{path} reads {name}, which Pushin declares absent"
            );
        }
    }
}
