//! What happened since a moment in one Pushin repository: the pull requests
//! you authored, are assigned to or reviewed that merged since then, and the
//! ones you opened since then, whatever became of them.
//!
//! Pushin lists pull requests per repository, filtered by author or
//! assignee and by update or creation time; it has no reviewer filter. A
//! pull request someone else authored is read for your review one at a time,
//! for at most [`MAX_REPORT_REVIEW_READS`] of them. A pull request you only
//! commented on is not in Merged.

use chrono::{DateTime, SecondsFormat, Utc};

use super::model::{PullRequest, Review};
use super::{repository, unsupported, PushinProvider};
use crate::board::BoardScope;
use crate::github::states::PrState;
use crate::github::GhError;
use crate::report::{ReportFetch, ReportPr};

/// Merged pull requests by someone else whose reviews the report reads.
/// Past this the report says it is truncated, and [`review_cap_note`] why.
pub const MAX_REPORT_REVIEW_READS: usize = 30;

/// The report's note when [`MAX_REPORT_REVIEW_READS`] left a merged pull
/// request's reviews unread, so Merged may be missing one you reviewed.
#[cfg(feature = "providers")]
pub fn review_cap_note() -> String {
    format!(
        "Merged may omit PRs you reviewed. Apart from PRs you opened or were assigned, the \
         report checked only the first {MAX_REPORT_REVIEW_READS} merged PRs for your reviews."
    )
}

impl PushinProvider {
    pub(super) fn report(
        &self,
        scope: &BoardScope,
        me: &str,
        since: DateTime<Utc>,
    ) -> Result<ReportFetch, GhError> {
        let repo = repository(scope)?;
        if me.is_empty() {
            return Err(unsupported("Pushin report needs the signed-in login"));
        }
        let mut state = self.begin();
        let moment = since.to_rfc3339_opts(SecondsFormat::Secs, true);
        let path = format!("repos/{repo}/pulls");
        // A merge is a write, so what merged since the moment was updated
        // since then too; the merge time is checked on each row.
        let merged_since = [
            ("state", "merged"),
            ("since", moment.as_str()),
            ("sort", "updated"),
            ("direction", "desc"),
        ];
        let (rows, mut unknown) = {
            let (rows, capped) = self.list::<PullRequest>(&mut state, &path, &merged_since, 1)?;
            let rows: Vec<PullRequest> = rows
                .into_iter()
                .filter(|pr| merged_at_or_after(pr, since))
                .collect();
            (rows, usize::from(capped))
        };
        let mut assigned = Vec::new();
        if rows.iter().any(|pr| !authored_by(pr, me)) {
            let mut query = merged_since.to_vec();
            query.push(("assignee", me));
            let (found, capped) = self.list::<PullRequest>(&mut state, &path, &query, 1)?;
            unknown += usize::from(capped);
            assigned = found.into_iter().map(|pr| pr.number).collect();
        }
        let mut merged = Vec::new();
        let mut reads = 0;
        let mut skipped = 0;
        for pr in rows {
            let involved = if authored_by(&pr, me) || assigned.contains(&pr.number) {
                true
            } else if reads == MAX_REPORT_REVIEW_READS {
                unknown += 1;
                skipped += 1;
                false
            } else {
                reads += 1;
                let reviews_path = format!("{path}/{}/reviews", pr.number);
                let (reviews, capped) = self.list::<Review>(&mut state, &reviews_path, &[], 1)?;
                let reviewed = reviews
                    .iter()
                    .any(|review| review.user.as_ref().is_some_and(|user| user.login == me));
                if !reviewed && capped {
                    unknown += 1;
                }
                reviewed
            };
            if involved {
                merged.push(report_pr(repo, pr));
            }
        }
        let opened_since = [
            ("state", "all"),
            ("created_after", moment.as_str()),
            ("creator", me),
            ("sort", "created"),
            ("direction", "desc"),
        ];
        let (opened, capped) = self.list::<PullRequest>(&mut state, &path, &opened_since, 1)?;
        let opened: Vec<ReportPr> = opened.into_iter().map(|pr| report_pr(repo, pr)).collect();
        Ok(ReportFetch {
            merged_total: merged.len() + unknown,
            opened_total: opened.len() + usize::from(capped),
            merged,
            opened,
            rate: state.rate.clone(),
            skipped_review_reads: skipped,
        })
    }
}

fn authored_by(pr: &PullRequest, me: &str) -> bool {
    pr.user.as_ref().is_some_and(|user| user.login == me)
}

fn merged_at_or_after(pr: &PullRequest, since: DateTime<Utc>) -> bool {
    merged_time(pr)
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| at >= since)
}

/// When it merged: `merged_at`, or for a row the service marks merged
/// without one, when it closed and then when it last changed, so a merged
/// row never drops out for a missing time. The list is already bounded to
/// rows updated since the moment.
fn merged_time(pr: &PullRequest) -> Option<&str> {
    pr.merged_at.as_deref().or_else(|| {
        (pr.merged || pr.state == "merged")
            .then(|| pr.closed_at.as_deref().unwrap_or(&pr.updated_at))
    })
}

fn report_pr(repo: &str, pr: PullRequest) -> ReportPr {
    let state = if pr.merged || pr.state == "merged" {
        PrState::Merged
    } else if pr.state == "closed" {
        PrState::Closed
    } else if pr.state == "open" {
        PrState::Open
    } else {
        PrState::Other(pr.state.clone())
    };
    let merged_at = merged_time(&pr).map(str::to_owned);
    ReportPr {
        repo: repo.to_owned(),
        number: pr.number,
        title: pr.title,
        url: pr.html_url,
        author: pr.user.map(|user| user.login),
        state,
        created_at: Some(pr.created_at),
        merged_at,
    }
}
