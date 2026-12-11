//! Handwritten readers for the 2026-11-21 published spec, checked against
//! live responses the same day (`core/tests/fixtures/pushin.json` mirrors
//! their shape). Never deserialize Pushin into GitHub's GraphQL objects.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::board::{
    self, BoardConfig, BoardRow, Category, Ci, FailedCheck, Mode, QueueProvenance, ReviewDecision,
    ReviewSummary, ReviewVerdict, Turns,
};
use crate::provider::Capabilities;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    pub login: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Branch {
    #[serde(rename = "ref")]
    pub name: Option<String>,
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub merged: bool,
    /// Null until it merges; read only by the report.
    #[serde(default)]
    pub merged_at: Option<String>,
    /// Null while open; the report's stand-in for a merge time it lacks.
    #[serde(default)]
    pub closed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub html_url: String,
    pub user: Option<User>,
    pub base: Branch,
    pub head: Branch,
    pub labels: Vec<Label>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Review {
    pub id: u64,
    pub state: ReviewVerdict,
    pub user: Option<User>,
    pub submitted_at: Option<String>,
    pub commit_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Comment {
    pub id: u64,
    pub in_reply_to_id: Option<u64>,
    pub resolved: bool,
    pub user: Option<User>,
    pub path: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Status {
    /// The commit the status belongs to. A status asked for by branch name
    /// is the only place the head SHA appears while `head.sha` is null.
    #[serde(default)]
    pub sha: Option<String>,
    pub state: String,
    pub statuses: Vec<Workflow>,
    pub total_count: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Workflow {
    pub context: Option<String>,
    pub state: Option<String>,
    pub target_url: String,
}

impl Status {
    /// Pushin answers `pending` with no statuses for a commit no workflow
    /// ran on (live, 2026-11-21). That is "no CI", not "running".
    pub fn reported(&self) -> bool {
        self.total_count > 0 || !self.statuses.is_empty()
    }

    pub fn ci(&self) -> Ci {
        match self.state.as_str() {
            _ if !self.reported() => Ci::None,
            "success" => Ci::Pass,
            "failure" | "error" => Ci::Fail,
            _ => Ci::Running,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Details {
    pub reviews: Vec<Review>,
    pub reviews_capped: bool,
    pub comments: Vec<Comment>,
    pub comments_capped: bool,
    pub status: Option<Status>,
}

impl Details {
    pub fn incomplete(&self) -> bool {
        self.reviews_capped
            || self.comments_capped
            || self
                .status
                .as_ref()
                .is_some_and(|status| status.total_count > status.statuses.len())
    }
}

pub fn row(
    pr: &PullRequest,
    details: &Details,
    repo: &str,
    me: &str,
    mode: Mode,
    cfg: &BoardConfig,
    notified: bool,
) -> BoardRow {
    let (issue, issue_url, title) = board::derive_title(&pr.title, cfg);
    let author = pr.user.as_ref().map(|u| u.login.clone());
    let own = author
        .as_deref()
        .is_some_and(|login| login.eq_ignore_ascii_case(me));
    let mut row = BoardRow {
        capabilities: Capabilities::PUSHIN,
        // Stable within a provider/host namespace, resolvable without storing
        // a node-id lookup table. Never use an untrusted URL as a GET target.
        id: format!("pushin:{repo}#{}", pr.number),
        repo: repo.into(),
        number: pr.number,
        title,
        authored_title: pr.title.clone(),
        issue,
        issue_url,
        url: web_url(&pr.html_url).unwrap_or_default(),
        updated_at: Some(pr.updated_at.clone()),
        created_at: pr.created_at.clone(),
        // `head.sha` is null on every live PR object; the branch status
        // carries the resolved commit instead.
        head_oid: pr.head.sha.clone().or_else(|| {
            details
                .status
                .as_ref()
                .and_then(|status| status.sha.clone())
                .filter(|sha| is_commit_sha(sha))
        }),
        base_ref_name: pr.base.name.clone(),
        head_ref_name: pr.head.name.clone(),
        // Pushin has no cross-repository pull requests: a head branch is
        // resolved in this repository (spec, `POST …/pulls`: "head_repo:
        // Ignored"), which the CI read by branch name relies on too. That
        // lets a branch tree link a PR to the one whose branch it targets.
        head_repo: pr.head.name.as_ref().map(|_| repo.to_owned()),
        draft: pr.draft,
        author,
        labels: pr.labels.iter().map(|l| l.name.clone()).collect(),
        ci: details.status.as_ref().map_or(Ci::None, Status::ci),
        ..BoardRow::default()
    };
    row.agent = row
        .author
        .as_deref()
        .is_some_and(|author| cfg.agent_login(author));
    row.bug = row.labels.iter().any(|label| label == "bug");
    if let Some(status) = &details.status {
        row.failed_checks = status
            .statuses
            .iter()
            .filter(|s| matches!(s.state.as_deref(), Some("failure" | "error")))
            .take(board::MAX_FAILED_CHECKS)
            .map(|s| FailedCheck {
                name: s.context.clone().unwrap_or_else(|| "workflow".into()),
                url: web_url(&s.target_url),
            })
            .collect();
    }

    // Spec-only assumption: a later comment doesn't revoke an earlier
    // verdict, like GitHub. Confirm the standing-review rule with live data.
    let mut reviews: Vec<_> = details
        .reviews
        .iter()
        .filter(|r| r.state.is_standing())
        .collect();
    reviews.sort_by(|a, b| (&a.submitted_at, a.id).cmp(&(&b.submitted_at, b.id)));
    let mut standing: BTreeMap<(Option<&str>, u64), &Review> = BTreeMap::new();
    for review in reviews {
        let login = review.user.as_ref().map(|u| u.login.as_str());
        let key = (login, if login.is_none() { review.id } else { 0 });
        if review.state == ReviewVerdict::Commented
            && standing.get(&key).is_some_and(|old| {
                matches!(
                    old.state,
                    ReviewVerdict::Approved | ReviewVerdict::ChangesRequested
                )
            })
        {
            continue;
        }
        standing.insert(key, review);
    }
    // A bounded prefix cannot establish the latest review. Show the gap,
    // not an approval that a later page could have withdrawn.
    if !details.reviews_capped {
        for ((login, _), review) in standing {
            if login == Some(me) {
                row.my_review = Some(review.state.clone());
                row.reviewed_oid = review.commit_id.clone();
                row.reviewed_at = review.submitted_at.clone();
            }
            if login.is_some() && login == row.author.as_deref()
                || login.is_some_and(|l| cfg.bots.iter().any(|b| b == l))
            {
                continue;
            }
            row.reviews.push(ReviewSummary {
                login: login.map(str::to_owned),
                state: review.state.clone(),
                submitted_at: review.submitted_at.clone(),
                bot: false,
            });
        }
        if row
            .reviews
            .iter()
            .any(|r| r.state == ReviewVerdict::ChangesRequested)
        {
            row.review_decision = Some(ReviewDecision::ChangesRequested);
        }
    }
    // Replies refer to earlier comments. Root resolution also handles a
    // reply-to-reply. Orphans mean the window is incomplete, never a new root.
    let mut roots = BTreeMap::new();
    let mut threads: BTreeMap<u64, (&Comment, &Comment)> = BTreeMap::new();
    let mut orphan = false;
    for comment in &details.comments {
        let root = match comment.in_reply_to_id {
            None => comment.id,
            Some(parent) => match roots.get(&parent) {
                Some(root) => *root,
                None => {
                    orphan = true;
                    continue;
                }
            },
        };
        roots.insert(comment.id, root);
        threads
            .entry(root)
            .and_modify(|pair| pair.1 = comment)
            .or_insert((comment, comment));
    }
    let mut turns = Turns::default();
    // OPEN QUESTION (spec-only): does resolving a thread advance the PR's
    // updated_at? Until verified, this count may lag resolution until cache
    // revalidation. The API also cannot distinguish outdated-code threads.
    for (root, last) in threads.values().filter(|(root, _)| !root.resolved) {
        row.unresolved += 1;
        if let Some(path) = &root.path {
            if row.unresolved_paths.len() < board::MAX_UNRESOLVED_PATHS
                && !row.unresolved_paths.contains(path)
            {
                row.unresolved_paths.push(path.clone());
            }
        }
        let last_author = last.user.as_ref().map(|u| u.login.as_str());
        if own && last_author == Some(me) {
            turns.replied += 1;
        }
        if !own
            && root.user.as_ref().is_some_and(|u| u.login == me)
            && last_author == row.author.as_deref()
            && last_author.is_some()
        {
            turns.returned += 1;
            turns.returned_at = Some(
                turns
                    .returned_at
                    .unwrap_or_default()
                    .max(last.created_at.clone()),
            );
        }
    }
    row.unresolved_capped = details.comments_capped || orphan;
    if !row.unresolved_capped {
        row.turns = Some(turns);
    }
    let review_mode = !own && (mode == Mode::Review || notified);
    board::classify_row(&mut row, Mode::Authored, me, cfg);
    if review_mode {
        row.blockers.clear();
        board::classify_row(&mut row, Mode::Review, me, cfg);
        row.queue_provenance = Some(if notified {
            QueueProvenance::Requested
        } else {
            QueueProvenance::Available
        });
        if !row.draft && row.returned() > 0 {
            row.category = Category::Todo;
        }
        if !notified && row.category == Category::Todo {
            row.category = Category::Available;
        }
        row.note = board::review_note(&row, me);
        if notified {
            row.note
                .push_str(" · notification, not a standing assignment");
        }
    } else if !own {
        board::classify_other_author(&mut row, board::Named::No);
    } else if row.reviews.is_empty() && row.blockers.is_empty() && !row.draft {
        row.review_state = board::ReviewState::Waiting;
        row.note = "no submitted review found — reviewer requests unavailable".into();
    }
    if details.reviews_capped && row.review_state == board::ReviewState::None {
        // Unknown review state is not an invitation to review.
        row.review_state = board::ReviewState::Waiting;
    }
    // No review-request timestamp in this API. Leave pickup age unknown,
    // rather than pretending PR creation or last activity was a request.
    if details.incomplete() || orphan {
        row.note
            .push_str(" · details truncated; review/comment state may be incomplete");
    }
    row
}

fn is_commit_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|c| c.is_ascii_hexdigit())
}

fn web_url(value: &str) -> Option<String> {
    (value.starts_with("https://") || value.starts_with("http://")).then(|| value.to_owned())
}
