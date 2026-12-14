//! Read GitLab evidence directly into the shared row. Missing or lazy facts
//! must not become a clean merge, satisfied approval rule, or answered thread.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::{invalid, valid_gid, Fields, Search};
use crate::board::{
    self, BoardConfig, BoardRow, Category, Ci, FailedCheck, MergeQueue, MergeQueueState,
    MergeState, Mode, QueueProvenance, ReviewDecision, ReviewState, ReviewSummary, ReviewVerdict,
    StackInfo, Turns,
};
use crate::github::GhError;
use crate::provider::Capabilities;

fn nodes(v: &Value) -> impl Iterator<Item = &Value> {
    v["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| !n.is_null())
}

fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity<'a> {
    id: &'a str,
    iid: &'a str,
    web_url: &'a str,
    title: String,
    draft: bool,
    created_at: &'a str,
}

/// A merge request's place in its native stack, from GitLab's `stack`
/// list (bottom first): `None` for a list of fewer than two, or one that
/// does not hold `iid`. The page and the stack follow-up read it alike.
pub(super) fn stack(stack: &Value, iid: &str) -> Option<StackInfo> {
    let arr = stack.as_array().filter(|arr| arr.len() >= 2)?;
    let first = arr.first()?;
    Some(StackInfo {
        number: first["iid"].as_str()?.parse().ok()?,
        size: arr.len() as u64,
        base_ref_name: string(&first["targetBranch"])?,
        position: Some(1 + arr.iter().position(|n| n["iid"].as_str() == Some(iid))? as u64),
        branch: None,
    })
}

pub(super) fn row(
    mr: &Value,
    search: Search,
    me: &str,
    cfg: &BoardConfig,
    fields: Fields,
) -> Result<BoardRow, GhError> {
    let identity = Identity::deserialize(mr).map_err(|e| invalid(&e.to_string()))?;
    let number = identity
        .iid
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid(super::ROW_NUMBER))?;
    let repo = mr
        .pointer("/project/fullPath")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("missing project path"))?;
    if !valid_gid(identity.id) || !board::is_web_url(identity.web_url) {
        return Err(invalid(super::ROW_ID));
    }
    let (issue, issue_url, title) = board::derive_title(&identity.title, cfg);
    let author = string(&mr["author"]["username"]);
    let labels: Vec<_> = nodes(&mr["labels"])
        .filter_map(|n| string(&n["title"]))
        .collect();
    let pipeline = &mr["headPipeline"];
    let ci = match pipeline["status"].as_str() {
        Some("SUCCESS") => Ci::Pass,
        Some("FAILED") => Ci::Fail,
        Some(
            "CREATED"
            | "WAITING_FOR_RESOURCE"
            | "PREPARING"
            | "WAITING_FOR_CALLBACK"
            | "PENDING"
            | "RUNNING"
            | "CANCELING"
            | "SCHEDULED",
        ) => Ci::Running,
        Some("SKIPPED" | "CANCELED" | "MANUAL") => Ci::None,
        None if pipeline.is_null() => Ci::None,
        _ => Ci::Hidden,
    };
    let status = mr["detailedMergeStatus"].as_str();
    let conflict = status == Some("CONFLICT") || mr["conflicts"].as_bool() == Some(true);
    let merge_state = if conflict {
        MergeState::Dirty
    } else {
        match status {
            Some("MERGEABLE") => MergeState::Clean,
            Some("NEED_REBASE") => MergeState::Behind,
            Some("CI_MUST_PASS") => MergeState::Unstable,
            Some(
                "BLOCKED_STATUS"
                | "NOT_APPROVED"
                | "REQUESTED_CHANGES"
                | "DISCUSSIONS_NOT_RESOLVED"
                | "EXTERNAL_STATUS_CHECKS",
            ) => MergeState::Blocked,
            _ => MergeState::Unknown,
        }
    };
    let unresolved = mr["resolvableDiscussionsCount"]
        .as_u64()
        .zip(mr["resolvedDiscussionsCount"].as_u64())
        .and_then(|(n, r)| n.checked_sub(r))
        .and_then(|n| usize::try_from(n).ok());
    let stack = stack(&mr["stack"], identity.iid);
    let mut row = BoardRow {
        capabilities: Capabilities {
            native_stacks: fields.stack,
            merge_queue: fields.merge_train,
            reviewer_requests: mr["reviewers"]["nodes"].is_array(),
            ..Capabilities::GITLAB
        },
        id: identity.id.to_owned(),
        number,
        url: identity.web_url.to_owned(),
        repo: repo.to_owned(),
        title,
        authored_title: identity.title.to_owned(),
        issue,
        issue_url,
        draft: identity.draft,
        agent: mr["author"]["bot"].as_bool() == Some(true)
            || author
                .as_deref()
                .is_some_and(|login| cfg.agent_login(login)),
        author,
        created_at: identity.created_at.to_owned(),
        updated_at: string(&mr["updatedAt"]),
        head_oid: string(&mr["diffHeadSha"]),
        base_ref_name: string(&mr["targetBranch"]),
        head_ref_name: string(&mr["sourceBranch"]),
        head_repo: string(&mr["sourceProject"]["fullPath"]),
        bug: labels.iter().any(|l| l == "bug"),
        labels,
        stack,
        conflict,
        merge_queue: merge_train(&mr["mergeTrainCar"]),
        merge_state: Some(merge_state),
        mergeable_unknown: !conflict && merge_state == MergeState::Unknown,
        ci,
        unresolved: unresolved.unwrap_or(0),
        unresolved_capped: unresolved.is_none(),
        ..BoardRow::default()
    };
    if ci == Ci::Fail {
        row.failed_checks = nodes(&pipeline["jobs"])
            .filter(|j| j["allowFailure"].as_bool() == Some(false))
            .filter_map(|j| {
                Some(FailedCheck {
                    name: string(&j["name"])?,
                    url: j["webPath"]
                        .as_str()
                        .and_then(|p| job_url(identity.web_url, p)),
                })
            })
            .take(board::MAX_FAILED_CHECKS)
            .collect();
    }
    reviews(&mut row, mr, me);
    let own = row
        .author
        .as_deref()
        .is_some_and(|a| a.eq_ignore_ascii_case(me));
    let requested = search == Search::Requested
        || (search == Search::AllOpen
            && !own
            && row.requested.iter().any(|r| r.eq_ignore_ascii_case(me)));
    if requested || search == Search::Available {
        row.queue_provenance = Some(if requested {
            QueueProvenance::Requested
        } else {
            QueueProvenance::Available
        });
        board::classify_row(&mut row, Mode::Review, me, cfg);
        if !row.draft && matches!(&row.my_review, Some(ReviewVerdict::Other(s)) if s == "REVIEWED")
        {
            row.category = Category::Done;
            row.note = "you reviewed".into();
        } else if !requested && row.category == Category::Todo {
            row.category = Category::Available;
            row.note = board::review_note(&row, me);
        }
    } else {
        // A submitted GitLab review need not be a comment or a verdict.
        // Assignment and aggregate approval are separate from individual
        // approvals (one of two approvals is not an approved PR).
        row.review_state = match row.review_decision {
            Some(ReviewDecision::Approved) => ReviewState::Approved,
            Some(ReviewDecision::ChangesRequested) => ReviewState::Changes,
            _ if !row.requested.is_empty() || !row.reviews.is_empty() => ReviewState::Waiting,
            _ => ReviewState::None,
        };
        board::classify_authored(&mut row, cfg);
        if !own {
            board::classify_other_author(&mut row, board::Named::No);
        }
    }
    Ok(row)
}

fn reviews(row: &mut BoardRow, mr: &Value, me: &str) {
    // The same person can appear in all three lists. A named outstanding
    // change request wins over an approval; neither needs a made-up timestamp.
    let mut standing = BTreeMap::new();
    let mut record = |u: &Value, state: ReviewVerdict, at: Option<String>| {
        if let Some(login) = u["username"].as_str() {
            let r = standing
                .entry(login.to_ascii_lowercase())
                .or_insert_with(|| ReviewSummary {
                    login: Some(login.to_owned()),
                    state: state.clone(),
                    submitted_at: None,
                    bot: u["bot"].as_bool() == Some(true),
                });
            if r.state != state || at.is_some() {
                r.submitted_at = at;
            }
            r.state = state;
        }
    };
    for u in nodes(&mr["reviewers"]) {
        let interaction = &u["mergeRequestInteraction"];
        match interaction["reviewState"].as_str() {
            Some("APPROVED") => record(
                u,
                ReviewVerdict::Approved,
                string(&interaction["updatedAt"]),
            ),
            Some("REQUESTED_CHANGES") => record(
                u,
                ReviewVerdict::ChangesRequested,
                string(&interaction["updatedAt"]),
            ),
            Some("REVIEWED") => record(
                u,
                ReviewVerdict::Other("REVIEWED".into()),
                string(&interaction["updatedAt"]),
            ),
            _ => {
                if let Some(login) = u["username"].as_str() {
                    row.requested.push(login.into());
                }
            }
        }
    }
    for u in nodes(&mr["approvedBy"]) {
        record(u, ReviewVerdict::Approved, None);
    }
    for u in nodes(&mr["changeRequesters"]) {
        record(u, ReviewVerdict::ChangesRequested, None);
    }
    row.requested
        .retain(|u| !standing.contains_key(&u.to_ascii_lowercase()));
    if let Some(review) = standing.get(&me.to_ascii_lowercase()) {
        row.my_review = Some(review.state.clone());
        row.reviewed_at = review.submitted_at.clone();
    }
    row.reviews = standing.into_values().collect();
    let required = mr["approvalsRequired"].as_u64();
    let left = mr["approvalsLeft"].as_u64();
    row.review_decision = if row
        .reviews
        .iter()
        .any(|r| r.state == ReviewVerdict::ChangesRequested)
        || mr["detailedMergeStatus"] == "REQUESTED_CHANGES"
    {
        Some(ReviewDecision::ChangesRequested)
    } else if left.is_some_and(|n| n > 0) || mr["detailedMergeStatus"] == "NOT_APPROVED" {
        Some(ReviewDecision::ReviewRequired)
    } else if mr["approved"] == true
        && (required.is_some_and(|n| n > 0)
            || row
                .reviews
                .iter()
                .any(|r| r.state == ReviewVerdict::Approved))
    {
        Some(ReviewDecision::Approved)
    } else {
        None
    };
}

pub(super) fn annotate(row: &mut BoardRow, mr: &Value) {
    if row.category == Category::Await
        && row.review_state == ReviewState::Waiting
        && row.requested.is_empty()
        && row.replied() == 0
        && row.unresolved == 0
        && !row.conflict
    {
        if row.review_decision == Some(ReviewDecision::ReviewRequired) {
            row.note = "awaiting required approvals".into();
        } else if row.reviews.iter().any(|r| r.state.as_str() == "REVIEWED") {
            row.note = "review completed".into();
        }
    }
    if let Some(n) = mr["approvalsLeft"].as_u64().filter(|n| *n > 0) {
        row.note.push_str(&format!(
            " · {n} approval{} still required",
            if n == 1 { "" } else { "s" }
        ));
    }
    match mr["detailedMergeStatus"].as_str() {
        Some("UNCHECKED" | "CHECKING") if !row.conflict => {
            row.note.push_str(" · merge status not checked yet")
        }
        Some("NEED_REBASE")
            if row.review_state != ReviewState::Approved || row.category != Category::Await =>
        {
            row.note.push_str(" · rebase needed")
        }
        _ => {}
    }
    // The shared Note names GitHub's merge queue; a GitLab row names its
    // train. Last, after turns and every other rewrite of the Note.
    #[cfg(feature = "providers")]
    if let Some(queue) = row.merge_queue {
        let shared = format!("— {}", board::merge_queue_text(queue));
        let train = format!("— {}", merge_train_text(queue));
        row.note = row.note.replacen(&shared, &train, 1);
    }
}

/// A merge request's car on its merge train, read as the row's merge queue.
/// Only a car GitLab calls active is on the train: a merged car, or a status
/// this build does not know, claims nothing. `index` is zero-based (the
/// schema says so, and the one car seen live on gitlab.com read 0), so the
/// position is one more, and there is none when GitLab gave none.
fn merge_train(car: &Value) -> Option<MergeQueue> {
    let state = match car["status"].as_str()? {
        "IDLE" => MergeQueueState::Queued,
        "STALE" | "FRESH" => MergeQueueState::AwaitingChecks,
        "MERGING" => MergeQueueState::Locked,
        _ => return None,
    };
    Some(MergeQueue {
        state,
        position: car["index"].as_u64().and_then(|i| i.checked_add(1)),
    })
}

/// What the Note says of a merge request on a merge train (design ruling,
/// hub 1705): "on the merge train, position 2", or without a position when
/// GitLab gave none. Never a position counted from the board's rows.
#[cfg(feature = "providers")]
pub(crate) fn merge_train_text(queue: MergeQueue) -> String {
    match queue.position {
        Some(position) => format!("{ON_THE_MERGE_TRAIN}, position {position}"),
        None => ON_THE_MERGE_TRAIN.to_owned(),
    }
}

#[cfg(feature = "providers")]
const ON_THE_MERGE_TRAIN: &str = "on the merge train";

fn job_url(mr_url: &str, path: &str) -> Option<String> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') {
        return None;
    }
    let (scheme, rest) = mr_url.split_once("://")?;
    Some(format!("{scheme}://{}{path}", rest.split('/').next()?))
}

pub(super) fn apply_notes(row: &mut BoardRow, mr: &Value, mode: Mode, me: &str, cfg: &BoardConfig) {
    if mr["id"] != row.id || row.unresolved_capped || me.is_empty() {
        return;
    }
    let mut threads = BTreeMap::new();
    for note in nodes(&mr["notes"]) {
        let discussion = &note["discussion"];
        if discussion["resolvable"] != true || discussion["resolved"] != false {
            continue;
        }
        let (Some(id), Some(at)) = (discussion["id"].as_str(), note["createdAt"].as_str()) else {
            return;
        };
        let entry = threads.entry(id).or_insert((at, note));
        if at >= entry.0 {
            *entry = (at, note);
        }
        if let Some(path) = note["position"]["filePath"].as_str() {
            if row.unresolved_paths.len() < board::MAX_UNRESOLVED_PATHS
                && !row.unresolved_paths.iter().any(|p| p == path)
            {
                row.unresolved_paths.push(path.to_owned());
            }
        }
    }
    // Newest 30 comments may omit entire open threads. A partial window
    // gives useful paths, but cannot clear anybody's turn.
    if threads.len() != row.unresolved {
        return;
    }
    let mut turns = Turns::default();
    for (_, (at, note)) in threads {
        let Some(last) = note["author"]["username"].as_str() else {
            return;
        };
        if row.author.as_deref() == Some(me) {
            if last == me {
                turns.replied += 1;
            }
        } else if Some(last) == row.author.as_deref() {
            let Some(first) = note
                .pointer("/discussion/notes/nodes/0/author/username")
                .and_then(Value::as_str)
            else {
                return;
            };
            if first == me {
                turns.returned += 1;
                if turns.returned_at.as_deref().is_none_or(|prev| at > prev) {
                    turns.returned_at = Some(at.to_owned());
                }
            }
        }
    }
    board::apply_turns(row, turns, mode, me, cfg);
}
