//! The Pushin standup report against hand-written responses in the shape of
//! the published spec; every value is invented.
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use prmarmot_core::board::BoardScope;
use prmarmot_core::github::states::PrState;
use prmarmot_core::github::{GhError, RestResponse, RestTransport};
use prmarmot_core::provider::Provider;
use prmarmot_core::pushin::PushinProvider;
use serde_json::{json, Value};

const PULLS: &str = "repos/demo-labs/atlas/pulls";

type Call = (String, Vec<(String, String)>);
type Answer = Box<dyn Fn(&str, &[(String, String)]) -> (Value, bool) + Send + Sync>;

struct Fake(Answer, Mutex<Vec<Call>>);

impl RestTransport for Fake {
    fn rest_get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, GhError> {
        self.rest_get_response(path, query).map(|r| r.body)
    }
    fn rest_get_response(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RestResponse, GhError> {
        let query: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self.1
            .lock()
            .unwrap()
            .push((path.to_owned(), query.clone()));
        let (body, more) = (self.0)(path, &query);
        let mut headers = vec![
            ("X-RateLimit-Limit".to_owned(), "5000".to_owned()),
            ("X-RateLimit-Remaining".to_owned(), "4990".to_owned()),
            ("X-RateLimit-Reset".to_owned(), "2000000000".to_owned()),
        ];
        if more {
            headers.push((
                "Link".to_owned(),
                format!("<https://pushin.eu/api/v1/{path}?page=2&per_page=100>; rel=\"next\""),
            ));
        }
        Ok(RestResponse { body, headers })
    }
}

fn provider(
    answer: impl Fn(&str, &[(String, String)]) -> (Value, bool) + Send + Sync + 'static,
) -> (PushinProvider, Arc<Fake>) {
    let fake = Arc::new(Fake(Box::new(answer), Mutex::new(Vec::new())));
    (PushinProvider::new(fake.clone()), fake)
}

fn since() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 20, 8, 0, 0).unwrap()
}

fn pull(number: u64, author: &str, merged_at: Option<&str>) -> Value {
    json!({
        "id": 100 + number, "node_id": format!("pull:{}", 100 + number), "number": number,
        "title": format!("Change {number}"), "body": null,
        "state": if merged_at.is_some() { "closed" } else { "open" }, "draft": false,
        "merged": merged_at.is_some(), "created_at": "2026-11-20T09:00:00Z",
        "updated_at": "2026-11-21T10:00:00Z", "closed_at": merged_at, "merged_at": merged_at,
        "merge_commit_sha": null,
        "url": format!("https://pushin.invalid/api/v1/{PULLS}/{number}"),
        "issue_url": format!("https://pushin.invalid/api/v1/repos/demo-labs/atlas/issues/{number}"),
        "html_url": format!("https://pushin.invalid/demo-labs/atlas/pulls/{number}"),
        "user": {"id": 1, "node_id": "user:1", "login": author, "type": "User", "avatar_url": null, "html_url": null},
        "labels": [], "base": {"ref": "main"}, "head": {"ref": format!("change-{number}"), "sha": null}
    })
}

fn review(by: &str) -> Value {
    json!({
        "id": 201, "node_id": "review:201", "state": "APPROVED", "body": null,
        "created_at": "2026-11-21T09:30:00Z", "submitted_at": "2026-11-21T09:30:00Z",
        "commit_id": null, "html_url": null,
        "user": {"id": 2, "node_id": "user:2", "login": by, "type": "User", "avatar_url": null, "html_url": null}
    })
}

fn has(query: &[(String, String)], key: &str, value: &str) -> bool {
    query.iter().any(|(k, v)| k == key && v == value)
}

#[test]
fn merged_holds_yours_assigned_and_reviewed_and_opened_holds_what_you_opened() {
    let (p, fake) = provider(|path, query| {
        let merged = has(query, "state", "merged");
        let body = match path {
            PULLS if merged && has(query, "assignee", "me") => {
                json!([pull(3, "lee", Some("2026-11-21T09:00:00Z"))])
            }
            PULLS if merged => json!([
                pull(1, "me", Some("2026-11-21T10:00:00Z")),
                pull(2, "robin", Some("2026-11-21T09:30:00Z")),
                pull(3, "lee", Some("2026-11-21T09:00:00Z")),
                pull(4, "sam", Some("2026-11-21T08:00:00Z")),
                // Updated since the moment, merged before it.
                pull(5, "me", Some("2026-11-19T12:00:00Z")),
            ]),
            PULLS => json!([
                pull(6, "me", None),
                pull(1, "me", Some("2026-11-21T10:00:00Z"))
            ]),
            "repos/demo-labs/atlas/pulls/2/reviews" => json!([review("me")]),
            "repos/demo-labs/atlas/pulls/4/reviews" => json!([review("sam")]),
            other => panic!("unexpected {other}"),
        };
        (body, false)
    });
    let report = p
        .fetch_report(
            &BoardScope::Repository("demo-labs/atlas".into()),
            "me",
            since(),
        )
        .unwrap();
    let numbers = |prs: &[prmarmot_core::report::ReportPr]| {
        prs.iter().map(|pr| pr.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(&report.merged), [1, 2, 3]);
    assert_eq!(numbers(&report.opened), [6, 1]);
    assert!(!report.truncated());
    assert_eq!(report.merged[0].state, PrState::Merged);
    assert_eq!(report.merged[0].repo, "demo-labs/atlas");
    assert_eq!(
        report.merged[0].merged_at.as_deref(),
        Some("2026-11-21T10:00:00Z")
    );
    assert_eq!(report.merged[1].author.as_deref(), Some("robin"));
    assert_eq!(report.opened[0].state, PrState::Open);
    assert_eq!(report.opened[1].state, PrState::Merged);
    assert_eq!(report.rate.as_ref().map(|rate| rate.remaining), Some(4990));

    let calls = fake.1.lock().unwrap();
    // Merged, assigned, the two reviews of others' merged rows, opened.
    assert_eq!(calls.len(), 5);
    let (path, query) = &calls[0];
    assert_eq!(path, PULLS);
    for (key, value) in [
        ("state", "merged"),
        ("since", "2026-11-20T08:00:00Z"),
        ("sort", "updated"),
        ("direction", "desc"),
        ("per_page", "100"),
        ("page", "1"),
    ] {
        assert!(has(query, key, value), "{key}={value} in {query:?}");
    }
    let (_, opened) = calls.last().unwrap();
    for (key, value) in [
        ("state", "all"),
        ("created_after", "2026-11-20T08:00:00Z"),
        ("creator", "me"),
        ("sort", "created"),
    ] {
        assert!(has(opened, key, value), "{key}={value} in {opened:?}");
    }
}

/// A row the service marks merged with no merge time stays in the report:
/// its time is when it closed, or with no close time either, when it last
/// changed. A merged row closed before the moment still stays out.
#[test]
fn a_merged_row_without_a_merge_time_is_kept() {
    let undated = |number: u64, merged: bool, state: &str, closed_at: Option<&str>| {
        let mut row = pull(number, "me", None);
        row["merged"] = json!(merged);
        row["state"] = json!(state);
        row["closed_at"] = json!(closed_at);
        row["updated_at"] = json!("2026-11-21T07:00:00Z");
        row
    };
    let (p, _) = provider(move |path, query| {
        let body = match path {
            PULLS if has(query, "state", "merged") => json!([
                undated(1, true, "closed", Some("2026-11-21T06:00:00Z")),
                undated(2, false, "merged", None),
                // Closed before the moment: not merged since.
                undated(3, true, "closed", Some("2026-11-19T06:00:00Z")),
                // Not marked merged and no merge time: not a merge.
                undated(4, false, "closed", Some("2026-11-21T06:00:00Z")),
            ]),
            PULLS => json!([]),
            other => panic!("unexpected {other}"),
        };
        (body, false)
    });
    let report = p
        .fetch_report(
            &BoardScope::Repository("demo-labs/atlas".into()),
            "me",
            since(),
        )
        .unwrap();
    let merged: Vec<_> = report
        .merged
        .iter()
        .map(|pr| (pr.number, pr.merged_at.as_deref(), pr.state.clone()))
        .collect();
    assert_eq!(
        merged,
        [
            (1, Some("2026-11-21T06:00:00Z"), PrState::Merged),
            (2, Some("2026-11-21T07:00:00Z"), PrState::Merged),
        ]
    );
    assert!(!report.truncated());
    assert_eq!(report.skipped_review_reads, 0);
}

/// Forty merged rows by someone else: thirty review reads, and the ten left
/// unread make the report truncated on their own, with or without a next
/// page of merged rows (which adds one more unknown).
#[test]
fn review_reads_are_bounded_and_a_longer_list_is_truncated() {
    let cap = prmarmot_core::pushin::MAX_REPORT_REVIEW_READS;
    for next_page in [false, true] {
        let (p, fake) = provider(move |path, query| {
            if path == PULLS && has(query, "state", "merged") && !has(query, "assignee", "me") {
                let rows: Vec<Value> = (1..=40)
                    .map(|n| pull(n, "robin", Some("2026-11-21T09:00:00Z")))
                    .collect();
                (json!(rows), next_page)
            } else {
                (json!([]), false)
            }
        });
        let report = p
            .fetch_report(
                &BoardScope::Repository("demo-labs/atlas".into()),
                "me",
                since(),
            )
            .unwrap();
        assert!(report.merged.is_empty());
        assert!(report.truncated(), "next page: {next_page}");
        assert_eq!(
            report.merged_total,
            40 - cap + usize::from(next_page),
            "next page: {next_page}"
        );
        // The reason is carried apart: the cap skipped ten lookups, and a
        // page limit is truncation only when there was a next page.
        assert_eq!(report.skipped_review_reads, 40 - cap);
        assert_eq!(report.page_truncated(), next_page);
        let calls = fake.1.lock().unwrap();
        let reviews = calls
            .iter()
            .filter(|(path, _)| path.ends_with("/reviews"))
            .count();
        assert_eq!(reviews, cap);
        // One page of each list, never more.
        assert!(calls.iter().all(|(_, query)| has(query, "page", "1")));
    }
}

#[test]
fn every_repository_or_a_missing_login_is_refused_without_a_request() {
    let (p, fake) = provider(|_, _| panic!("no request"));
    assert!(p
        .fetch_report(&BoardScope::AllRepositories, "me", since())
        .is_err());
    assert!(p
        .fetch_report(
            &BoardScope::Repository("demo-labs/atlas".into()),
            "",
            since()
        )
        .is_err());
    assert!(p
        .fetch_report(&BoardScope::Repository("demo-labs".into()), "me", since())
        .is_err());
    assert!(fake.1.lock().unwrap().is_empty());
}

/// The report above is served, and it reads what is assigned to you: the
/// provider's capabilities say both, as GitLab's do.
#[test]
fn the_capabilities_say_the_report_and_assignees_are_served() {
    let (p, _) = provider(|_, _| (json!([]), false));
    let capabilities = p.capabilities();
    assert!(capabilities.reports);
    assert!(capabilities.assignees);
}
