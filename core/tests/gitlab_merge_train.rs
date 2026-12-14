//! GitLab merge trains as the row's merge queue, against hand-written
//! responses shaped from the schema (`MergeRequest.mergeTrainCar { index
//! status }`, an Experiment since 17.2, Premium and up). Never a captured
//! account or project response.
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use prmarmot_core::board::{
    BoardConfig, BoardFetch, BoardScope, Category, MergeQueue, MergeQueueState, Mode, PageSize,
    Tracked,
};
use prmarmot_core::github::{GhError, GithubTransport};
use prmarmot_core::gitlab::GitlabProvider;
use prmarmot_core::provider::{Capabilities, Provider};
use serde_json::{json, Value};

const PROJECT: &str = "forge/tools/widget";

type Calls = Arc<Mutex<Vec<String>>>;

struct Mock<F>(F, Calls);
impl<F> GithubTransport for Mock<F>
where
    F: Fn(&str) -> Value + Send + Sync,
{
    fn graphql(&self, q: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
        self.1.lock().unwrap().push(q.to_owned());
        Ok((self.0)(q))
    }
}

fn provider(
    answer: impl Fn(&str) -> Value + Send + Sync + 'static,
) -> (Arc<GitlabProvider>, Calls) {
    let calls = Calls::default();
    (
        Arc::new(GitlabProvider::new(Arc::new(Mock(answer, calls.clone())))),
        calls,
    )
}

/// The provider's capabilities, asked on another thread and given five
/// seconds: a lock taken twice fails this instead of hanging the suite.
fn capabilities(p: &Arc<GitlabProvider>) -> Capabilities {
    let (tx, rx) = mpsc::channel();
    let p = Arc::clone(p);
    std::thread::spawn(move || {
        let _ = tx.send(p.capabilities());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("capabilities() did not return within 5 s")
}

fn version(enterprise: bool) -> Value {
    json!({"data":{"metadata":{"version":"19.7.0","enterprise":enterprise}}})
}

/// Your approved merge request, its pipeline running, with `car` as its
/// `mergeTrainCar` (left out when `None`).
fn approved(car: Option<Value>) -> Value {
    let mut mr = json!({
        "id":"gid://gitlab/MergeRequest/107", "iid":"7", "state":"opened",
        "project":{"fullPath":PROJECT}, "sourceProject":{"fullPath":PROJECT},
        "webUrl":format!("https://gitlab.example.test/{PROJECT}/-/merge_requests/7"),
        "title":"Ship the widget", "draft":false,
        "createdAt":"2026-12-01T10:00:00Z", "updatedAt":"2026-12-10T10:00:00Z",
        "sourceBranch":"ship/widget", "targetBranch":"main", "diffHeadSha":"0123456789abcdef0123456789abcdef01234567",
        "author":{"username":"robin","bot":false},
        "detailedMergeStatus":"CI_STILL_RUNNING", "conflicts":false, "approved":true,
        "approvalsRequired":1, "approvalsLeft":0,
        "approvedBy":{"nodes":[{"username":"lee","bot":false}]},
        "changeRequesters":{"nodes":[]},
        "reviewers":{"nodes":[{"username":"lee","bot":false,"mergeRequestInteraction":{"reviewState":"APPROVED","updatedAt":"2026-12-09T10:00:00Z"}}]},
        "labels":{"nodes":[]},
        "resolvableDiscussionsCount":0, "resolvedDiscussionsCount":0,
        "headPipeline":{"status":"RUNNING","jobs":{"nodes":[]}}
    });
    if let Some(car) = car {
        mr["mergeTrainCar"] = car;
    }
    mr
}

fn page(rows: Vec<Value>) -> Value {
    json!({"data":{"scope":{"prs":{"count":rows.len(),"nodes":rows,"pageInfo":{"hasNextPage":false,"endCursor":null}}}}})
}

fn authored(p: &GitlabProvider) -> BoardFetch {
    p.fetch_view(
        Mode::Authored,
        &BoardScope::Repository(PROJECT.into()),
        "robin",
        &BoardConfig::default(),
        &Default::default(),
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap()
}

fn one_row(car: Option<Value>) -> (prmarmot_core::board::BoardRow, Calls, Arc<GitlabProvider>) {
    let (p, calls) = provider(move |q| {
        if q.contains("GitlabVersion") {
            version(true)
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":{"mergeRequests":{"nodes":[]}}}})
        } else if q.contains("GitlabStack") {
            // A refused stack lookup must not discard the train from the page.
            json!({"errors":[{"message":"Timeout on stack"}]})
        } else {
            page(vec![approved(car.clone())])
        }
    });
    let row = authored(&p).rows.remove(0);
    (row, calls, p)
}

/// The car's state and one-based position fill the row's merge queue; the
/// field rides in the one search, never a request of its own.
#[test]
fn a_merge_request_on_a_train_fills_the_merge_queue_with_a_one_based_position() {
    let (row, calls, p) = one_row(Some(json!({"index":1,"status":"FRESH"})));
    assert_eq!(
        row.merge_queue,
        Some(MergeQueue {
            state: MergeQueueState::AwaitingChecks,
            position: Some(2),
        })
    );
    assert_eq!(row.category, Category::Await);
    assert!(row.capabilities.merge_queue && capabilities(&p).merge_queue);
    assert!(!row.capabilities.native_stacks);
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls.iter().filter(|q| q.contains("GitlabStack")).count(),
        1
    );
    let searches: Vec<_> = calls
        .iter()
        .filter(|q| q.contains("GitlabAuthored"))
        .collect();
    assert_eq!(searches.len(), 1);
    assert!(searches[0].contains("mergeTrainCar { index status }"));
    assert!(calls
        .iter()
        .filter(|q| !q.contains("GitlabAuthored"))
        .all(|q| !q.contains("mergeTrainCar")));

    for (car, expected) in [
        (
            json!({"index":0,"status":"IDLE"}),
            Some((MergeQueueState::Queued, Some(1))),
        ),
        (
            json!({"index":3,"status":"STALE"}),
            Some((MergeQueueState::AwaitingChecks, Some(4))),
        ),
        (
            json!({"index":null,"status":"MERGING"}),
            Some((MergeQueueState::Locked, None)),
        ),
        // Merged, or a status this build does not know: not on the train.
        (json!({"index":0,"status":"MERGED"}), None),
        (json!({"index":0,"status":"SKIP_MERGED"}), None),
        (json!({"index":0,"status":"PARKED"}), None),
        (Value::Null, None),
    ] {
        let (row, _, _) = one_row(Some(car.clone()));
        assert_eq!(
            row.merge_queue.map(|q| (q.state, q.position)),
            expected,
            "{car}"
        );
    }
}

/// Design ruling (hub 1705): the Note names the train, with GitLab's
/// position when it gave one, and never GitHub's merge queue.
#[cfg(feature = "providers")]
#[test]
fn the_note_says_on_the_merge_train_with_its_position_when_gitlab_gave_one() {
    let (row, _, _) = one_row(Some(json!({"index":1,"status":"FRESH"})));
    assert!(
        row.note
            .contains("approved — on the merge train, position 2"),
        "{}",
        row.note
    );
    assert!(!row.note.contains("merge queue"), "{}", row.note);
    let (row, _, _) = one_row(Some(json!({"index":null,"status":"MERGING"})));
    assert!(
        row.note.ends_with("approved — on the merge train"),
        "{}",
        row.note
    );
    assert!(!row.note.contains("position"), "{}", row.note);
    let (row, _, _) = one_row(None);
    assert!(!row.note.contains("train"), "{}", row.note);
}

/// A host without the field: one refused search, then the same search
/// without it, remembered for every later refresh. No queue is claimed.
#[test]
fn a_host_without_merge_trains_loses_nothing_and_asks_once() {
    let (p, calls) = provider(|q| {
        if q.contains("GitlabVersion") {
            version(true)
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":{"mergeRequests":{"nodes":[]}}}})
        } else if q.contains("mergeTrainCar") {
            json!({"errors":[{"message":"Field 'mergeTrainCar' doesn't exist on type 'MergeRequest'","extensions":{"code":"undefinedField","typeName":"MergeRequest","fieldName":"mergeTrainCar"}}]})
        } else {
            page(vec![approved(None)])
        }
    });
    let searches = |calls: &Calls| {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|q| q.contains("GitlabAuthored"))
            .count()
    };
    let first = authored(&p);
    assert_eq!(searches(&calls), 2);
    let row = &first.rows[0];
    assert!(row.merge_queue.is_none() && !row.capabilities.merge_queue);
    assert!(!capabilities(&p).merge_queue);
    assert_eq!(row.category, Category::Await);
    calls.lock().unwrap().clear();
    let again = authored(&p);
    assert_eq!(searches(&calls), 1);
    assert!(calls
        .lock()
        .unwrap()
        .iter()
        .all(|q| !q.contains("mergeTrainCar")));
    assert_eq!(again.rows.len(), 1);
}

/// A community host (merge trains are Premium) never asks for the field.
#[test]
fn a_community_host_never_asks_for_merge_trains() {
    let (p, calls) = provider(|q| {
        if q.contains("GitlabVersion") {
            version(false)
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":{"mergeRequests":{"nodes":[]}}}})
        } else {
            page(vec![approved(None)])
        }
    });
    let fetch = authored(&p);
    assert!(calls
        .lock()
        .unwrap()
        .iter()
        .all(|q| !q.contains("mergeTrainCar")));
    assert!(!fetch.rows[0].capabilities.merge_queue && !capabilities(&p).merge_queue);
}

/// Without `providers` (the iPad's core) GitLab's words are not compiled in:
/// the Note keeps the shared merge-queue words.
#[cfg(not(feature = "providers"))]
#[test]
fn without_providers_the_note_keeps_the_shared_words() {
    let (row, _, _) = one_row(Some(json!({"index":1,"status":"FRESH"})));
    assert!(
        row.note.contains("approved — in merge queue, position 2"),
        "{}",
        row.note
    );
    assert!(!row.note.contains("train"), "{}", row.note);
}

/// Asking a provider what it can do returns, before its first refresh and
/// after one that remembered merge trains; both read the same remembered
/// fields, so a statement that locked them twice would wait on itself.
#[test]
fn capabilities_return_before_and_after_the_fields_are_remembered() {
    let (p, _) = provider(|q| {
        if q.contains("GitlabVersion") {
            version(true)
        } else if q.contains("GitlabSize") {
            json!({"data":{"project":{"mergeRequests":{"nodes":[]}}}})
        } else {
            page(vec![approved(None)])
        }
    });
    let before = capabilities(&p);
    assert!(!before.merge_queue && !before.native_stacks);
    authored(&p);
    assert!(capabilities(&p).merge_queue);
}
