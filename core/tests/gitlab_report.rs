//! The GitLab standup report against hand-written responses.
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use prmarmot_core::board::BoardScope;
use prmarmot_core::github::states::PrState;
use prmarmot_core::github::{GhError, GithubTransport};
use prmarmot_core::gitlab::GitlabProvider;
use prmarmot_core::provider::Provider;
use serde_json::{json, Value};

type Calls = Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>;

struct Mock<F>(F, Calls);
impl<F> GithubTransport for Mock<F>
where
    F: Fn() -> Result<Value, GhError> + Send + Sync,
{
    fn graphql(&self, q: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
        self.1.lock().unwrap().push((
            q.to_owned(),
            vars.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        ));
        (self.0)()
    }
}

fn provider(
    f: impl Fn() -> Result<Value, GhError> + Send + Sync + 'static,
) -> (GitlabProvider, Calls) {
    let calls = Calls::default();
    (GitlabProvider::new(Arc::new(Mock(f, calls.clone()))), calls)
}

fn since() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 1, 8, 0, 0).unwrap()
}

fn mr(iid: u64, state: &str, updated: &str, author: &str) -> Value {
    json!({
        "id": format!("gid://gitlab/MergeRequest/{}", 100 + iid), "iid": iid.to_string(),
        "title": format!("Part {iid}"),
        "webUrl": format!("https://gitlab.example.test/forge/tools/widget/-/merge_requests/{iid}"),
        "state": state, "createdAt": "2026-10-01T09:00:00Z",
        "mergedAt": if state == "merged" { json!("2026-10-01T12:00:00Z") } else { Value::Null },
        "updatedAt": updated,
        "project": {"fullPath": "forge/tools/widget"}, "author": {"username": author}
    })
}

fn list(count: usize, nodes: Vec<Value>) -> Value {
    json!({"count": count, "nodes": nodes})
}

fn body(authored: Value, assigned: Value, reviewing: Value, opened: Value) -> Value {
    json!({"data": {"scope": {
        "authored": authored, "assigned": assigned, "reviewing": reviewing, "opened": opened
    }}})
}

#[test]
fn merged_joins_authored_assigned_and_reviewed_once_each_newest_first() {
    let (p, calls) = provider(|| {
        Ok(body(
            list(1, vec![mr(1, "merged", "2026-10-01T12:00:00Z", "me")]),
            list(
                2,
                vec![
                    mr(1, "merged", "2026-10-01T12:00:00Z", "me"),
                    mr(2, "merged", "2026-10-02T12:00:00Z", "robin"),
                ],
            ),
            list(
                2,
                vec![mr(3, "merged", "2026-10-01T15:00:00Z", "lee"), {
                    // Updated since the moment, merged before it.
                    let mut old = mr(6, "merged", "2026-10-03T15:00:00Z", "lee");
                    old["mergedAt"] = json!("2026-09-30T12:00:00Z");
                    old
                }],
            ),
            list(
                3,
                vec![
                    mr(4, "opened", "2026-10-02T09:00:00Z", "me"),
                    mr(5, "closed", "2026-10-02T09:00:00Z", "me"),
                    mr(1, "merged", "2026-10-01T12:00:00Z", "me"),
                ],
            ),
        ))
    });
    let report = p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .unwrap();
    let numbers = |prs: &[prmarmot_core::report::ReportPr]| {
        prs.iter().map(|pr| pr.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(&report.merged), [2, 3, 1]);
    assert_eq!(numbers(&report.opened), [4, 5, 1]);
    assert!(!report.truncated());
    let first = &report.merged[2];
    assert_eq!(first.repo, "forge/tools/widget");
    assert_eq!(first.state, PrState::Merged);
    assert_eq!(first.author.as_deref(), Some("me"));
    assert_eq!(first.merged_at.as_deref(), Some("2026-10-01T12:00:00Z"));
    assert_eq!(
        first.url,
        "https://gitlab.example.test/forge/tools/widget/-/merge_requests/1"
    );
    assert_eq!(report.opened[0].state, PrState::Open);
    assert_eq!(report.opened[1].state, PrState::Closed);

    // One read: the person's own lists, the moment as a variable.
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let (q, vars) = &calls[0];
    assert!(q.trim_start().starts_with("query GitlabReport") && !q.contains("mutation"));
    assert!(q.contains("scope: currentUser"));
    for list in [
        "authored: authoredMergeRequests(state: merged, updatedAfter: $since",
        "assigned: assignedMergeRequests(state: merged, updatedAfter: $since",
        "reviewing: reviewRequestedMergeRequests(state: merged, updatedAfter: $since",
        "opened: authoredMergeRequests(state: all, createdAfter: $since",
    ] {
        assert!(q.contains(list), "{list} in {q}");
    }
    assert_eq!(
        vars,
        &[("since".to_owned(), "2026-10-01T08:00:00Z".to_owned())]
    );
}

#[test]
fn a_project_or_group_report_filters_by_username_inside_that_scope() {
    let empty = || {
        Ok(body(
            list(0, vec![]),
            list(0, vec![]),
            list(0, vec![]),
            list(0, vec![]),
        ))
    };
    let (p, calls) = provider(empty);
    p.fetch_report(
        &BoardScope::Repository("forge/tools/widget".into()),
        "me",
        since(),
    )
    .unwrap();
    p.fetch_report(
        &BoardScope::Repository("group:forge/tools".into()),
        "me",
        since(),
    )
    .unwrap();
    let calls = calls.lock().unwrap();
    let (q, vars) = &calls[0];
    assert!(q.contains("scope: project(fullPath: $path)"));
    assert!(q.contains("authored: mergeRequests(authorUsername: $me, state: merged"));
    assert!(q.contains("assigned: mergeRequests(assigneeUsername: $me, state: merged"));
    assert!(q.contains("reviewing: mergeRequests(reviewerUsername: $me, state: merged"));
    assert!(q.contains("opened: mergeRequests(authorUsername: $me, state: all, createdAfter"));
    assert!(vars.contains(&("path".to_owned(), "forge/tools/widget".to_owned())));
    assert!(vars.contains(&("me".to_owned(), "me".to_owned())));
    let (q, vars) = &calls[1];
    assert!(q.contains("scope: group(fullPath: $path)"));
    assert_eq!(q.matches("includeSubgroups: true").count(), 4);
    assert!(vars.contains(&("path".to_owned(), "forge/tools".to_owned())));
}

#[test]
fn more_than_a_page_is_truncated_and_merged_is_cut_to_one_page() {
    let (p, _) = provider(|| {
        let page = |from: u64| -> Vec<Value> {
            (from..from + 100)
                .map(|i| {
                    mr(
                        i,
                        "merged",
                        &format!("2026-10-0{}T{:02}:00:00Z", 1 + i / 100, i % 24),
                        "me",
                    )
                })
                .collect()
        };
        Ok(body(
            list(100, page(1)),
            list(100, page(101)),
            list(0, vec![]),
            list(0, vec![]),
        ))
    });
    let report = p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .unwrap();
    assert_eq!(report.merged.len(), 100);
    assert_eq!(report.merged_total, 200);
    assert!(report.truncated());

    let (p, _) = provider(|| {
        Ok(body(
            list(150, vec![mr(1, "merged", "2026-10-01T12:00:00Z", "me")]),
            list(0, vec![]),
            list(0, vec![]),
            list(0, vec![]),
        ))
    });
    let report = p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .unwrap();
    assert!(report.truncated());
}

#[test]
fn an_unreadable_scope_a_signed_out_answer_or_an_error_is_not_an_empty_report() {
    let (p, _) = provider(|| Ok(json!({"data": {"scope": null}})));
    assert_eq!(
        p.fetch_report(
            &BoardScope::Repository("forge/tools/widget".into()),
            "me",
            since()
        )
        .unwrap_err(),
        GhError::GitlabScopeInaccessible("forge/tools/widget".into())
    );
    assert_eq!(
        p.fetch_report(&BoardScope::AllRepositories, "me", since())
            .unwrap_err(),
        GhError::GitlabNotAuthenticated
    );
    let (p, _) = provider(|| {
        Ok(
            json!({"data": {"scope": null}, "errors": [{"message": "Query has complexity of 300, which exceeds max complexity of 250"}]}),
        )
    });
    assert!(p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .is_err());
    let (p, _) = provider(|| {
        Ok(body(
            list(0, vec![]),
            Value::Null,
            list(0, vec![]),
            list(0, vec![]),
        ))
    });
    assert!(p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .is_err());
    let (p, calls) = provider(|| panic!("no request"));
    assert_eq!(
        p.fetch_report(&BoardScope::AllRepositories, "", since())
            .unwrap_err(),
        GhError::GitlabNotAuthenticated
    );
    for bad in ["forge", "forge/../tools", "group:/forge"] {
        assert!(p
            .fetch_report(&BoardScope::Repository(bad.into()), "me", since())
            .is_err());
    }
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn gitlab_says_it_has_the_report() {
    let (p, _) = provider(|| panic!("no request"));
    assert!(p.capabilities().reports);
}

/// GitLab documents merge request assignees, and the report reads the merge
/// requests assigned to you, so it says it has them.
#[test]
fn gitlab_says_it_has_assignees() {
    let (p, _) = provider(|| panic!("no request"));
    assert!(p.capabilities().assignees);
}
