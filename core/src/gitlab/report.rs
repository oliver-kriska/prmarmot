//! What happened since a moment on GitLab, in one request: the merge
//! requests you authored, are assigned to or review that merged since then,
//! and the ones you opened since then, whatever became of them.
//!
//! GitHub's `involves:` also counts a PR you only commented on or were
//! mentioned in. GitLab has no such filter and keeps no list of the merge
//! requests a person commented on, so a merge request you only commented on
//! is not in Merged here. Everything else the report lists is read in full.

use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;

use super::{checked, invalid, valid_group_path, valid_project_path};
use crate::board::BoardScope;
use crate::github::states::PrState;
use crate::github::{GhError, GithubTransport};
use crate::report::{ReportFetch, ReportPr, REPORT_PAGE_SIZE};

/// The merged lists, each read by itself and joined: author, assignee,
/// reviewer. A merge request in more than one is listed once.
const MERGED: [&str; 3] = ["authored", "assigned", "reviewing"];

const FRAGMENT: &str = "fragment Report on MergeRequest {
    id iid title webUrl state createdAt mergedAt updatedAt
    project { fullPath } author { username }
}";

/// The one request. Only the moment, the username and the path are
/// variables; the lists, their order and page size are fixed.
pub(super) fn request(scope: &BoardScope) -> Result<String, GhError> {
    let (defs, root, conn) = match scope.repository() {
        None => (
            "",
            "currentUser",
            [
                "authoredMergeRequests(".to_owned(),
                "assignedMergeRequests(".to_owned(),
                "reviewRequestedMergeRequests(".to_owned(),
                "authoredMergeRequests(".to_owned(),
            ],
        ),
        Some(path) => {
            let (root, sub) = match path.strip_prefix("group:") {
                Some(group) if valid_group_path(group) => {
                    ("group(fullPath: $path)", "includeSubgroups: true, ")
                }
                None if valid_project_path(path) => ("project(fullPath: $path)", ""),
                _ => return Err(invalid("invalid project or group path")),
            };
            let by = |filter: &str| format!("mergeRequests({sub}{filter}: $me, ");
            (
                ", $me: String!, $path: ID!",
                root,
                [
                    by("authorUsername"),
                    by("assigneeUsername"),
                    by("reviewerUsername"),
                    by("authorUsername"),
                ],
            )
        }
    };
    let first = REPORT_PAGE_SIZE;
    // Merged since the moment means updated since then too. GitLab answers
    // `updatedAfter` from an index; `mergedAfter` with an author filter ran
    // past its time limit on a large project. The merge time is checked
    // when the rows are read.
    let merged =
        format!("state: merged, updatedAfter: $since, sort: UPDATED_DESC, first: {first})");
    let opened = format!("state: all, createdAfter: $since, sort: CREATED_DESC, first: {first})");
    let [c0, c1, c2, c3] = conn;
    let [a, b, r] = MERGED;
    Ok(format!(
        "query GitlabReport($since: Time!{defs}) {{ scope: {root} {{
    {a}: {c0}{merged} {{ count nodes {{ ...Report }} }}
    {b}: {c1}{merged} {{ count nodes {{ ...Report }} }}
    {r}: {c2}{merged} {{ count nodes {{ ...Report }} }}
    opened: {c3}{opened} {{ count nodes {{ ...Report }} }}
}} }} {FRAGMENT}"
    ))
}

/// GitLab's `Time` with a UTC offset, to the second.
pub(super) fn since_variable(since: DateTime<Utc>) -> String {
    since.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Read the response. `scope` is the board scope the request was sent for,
/// to tell an inaccessible project from a signed-out answer.
pub(super) fn parse(
    body: Value,
    scope: &BoardScope,
    since: DateTime<Utc>,
    signed_out: &GhError,
) -> Result<ReportFetch, GhError> {
    let body = checked(body)?;
    let root = &body["data"]["scope"];
    if root.is_null() {
        return Err(match scope.repository() {
            Some(path) => GhError::GitlabScopeInaccessible(path.to_owned()),
            None => signed_out.clone(),
        });
    }
    // Merged: the three lists joined, newest update first, at most one
    // page's worth, like GitHub's. What was left out still counts.
    let mut merged = Vec::new();
    let mut seen = HashSet::new();
    let mut left_out = 0;
    for name in MERGED {
        let (rows, count) = list(root, name)?;
        left_out += count.saturating_sub(rows.len());
        for (id, updated, pr) in rows {
            // Updated since the moment but merged before it: not in Merged.
            let merged_since = pr
                .merged_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .is_some_and(|t| t >= since);
            if merged_since && seen.insert(id) {
                merged.push((updated, pr));
            }
        }
    }
    merged.sort_by_key(|row| std::cmp::Reverse(row.0));
    let page = usize::from(REPORT_PAGE_SIZE);
    left_out += merged.len().saturating_sub(page);
    merged.truncate(page);
    let merged: Vec<ReportPr> = merged.into_iter().map(|(_, pr)| pr).collect();
    let (opened, opened_total) = list(root, "opened")?;
    let opened: Vec<ReportPr> = opened.into_iter().map(|(_, _, pr)| pr).collect();
    Ok(ReportFetch {
        merged_total: merged.len() + left_out,
        opened_total: opened_total.max(opened.len()),
        merged,
        opened,
        rate: None,
        skipped_review_reads: 0,
    })
}

type Row = (String, DateTime<Utc>, ReportPr);

/// One list's rows and GitLab's count of all it matched.
fn list(root: &Value, name: &str) -> Result<(Vec<Row>, usize), GhError> {
    let connection = &root[name];
    let nodes = connection["nodes"]
        .as_array()
        .ok_or_else(|| invalid("missing report nodes"))?;
    let mut rows = Vec::new();
    for node in nodes.iter().take(usize::from(REPORT_PAGE_SIZE)) {
        // A merge request GitLab could not resolve is left out.
        if node.is_null() {
            continue;
        }
        rows.push(row(node)?);
    }
    let count = connection["count"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(rows.len());
    Ok((rows, count))
}

fn row(node: &Value) -> Result<Row, GhError> {
    let text = |key: &str| node[key].as_str().filter(|s| !s.is_empty());
    let id = text("id").ok_or_else(|| invalid("missing MR id"))?;
    let number = text("iid")
        .and_then(|iid| iid.parse::<u64>().ok())
        .ok_or_else(|| invalid("invalid MR iid"))?;
    let repo = node
        .pointer("/project/fullPath")
        .and_then(Value::as_str)
        .filter(|path| valid_project_path(path))
        .ok_or_else(|| invalid("invalid project fullPath"))?;
    let updated = text("updatedAt")
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_default();
    let state = match text("state") {
        Some("merged") => PrState::Merged,
        Some("closed") => PrState::Closed,
        Some("opened") => PrState::Open,
        other => PrState::Other(other.unwrap_or_default().to_owned()),
    };
    Ok((
        id.to_owned(),
        updated,
        ReportPr {
            repo: repo.to_owned(),
            number,
            title: text("title").unwrap_or_default().to_owned(),
            url: text("webUrl").unwrap_or_default().to_owned(),
            author: node
                .pointer("/author/username")
                .and_then(Value::as_str)
                .map(str::to_owned),
            state,
            created_at: text("createdAt").map(str::to_owned),
            merged_at: text("mergedAt").map(str::to_owned),
        },
    ))
}

/// The report: one request, never paged.
pub(super) fn fetch(
    transport: &dyn GithubTransport,
    scope: &BoardScope,
    me: &str,
    since: DateTime<Utc>,
    signed_out: &GhError,
) -> Result<ReportFetch, GhError> {
    if me.is_empty() {
        return Err(signed_out.clone());
    }
    let text = request(scope)?;
    let since_moment = since;
    let since = since_variable(since);
    let mut vars = vec![("since", since.as_str())];
    if let Some(path) = scope.repository() {
        vars.push(("me", me));
        vars.push(("path", path.strip_prefix("group:").unwrap_or(path)));
    }
    let mut report = parse(
        transport.graphql(&text, &vars)?,
        scope,
        since_moment,
        signed_out,
    )?;
    report.rate = transport.request_budget();
    Ok(report)
}
