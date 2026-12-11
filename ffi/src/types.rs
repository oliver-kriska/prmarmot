//! The records and enums Swift sees, and their conversions to and from core.
//!
//! Field names mirror `cli/schema/board-v1.schema.json` (`prmarmot-cli/board@1`)
//! so that published schema doubles as the documentation for this boundary:
//! anything a coding agent can read out of `--json` has the same name here.
//! Three fields are derived rather than stored — `stale`, `waiting_secs` and
//! `wait_label` are computed from the `now` passed into the fetch, exactly as
//! the CLI computes them — and converting a [`PullRequest`] back into a core
//! row ignores them.

use chrono::{DateTime, Utc};
use prmarmot_core::board as core_board;
use prmarmot_core::cells as core_cells;
use prmarmot_core::layout as core_layout;
use prmarmot_core::pickup;
use prmarmot_core::share as core_share;
use prmarmot_core::size as core_size;

use crate::error::FfiError;

/// Which queue a board shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Mode {
    /// PRs you authored — the outgoing queue.
    Authored,
    /// PRs waiting for your review — the incoming queue.
    Review,
    /// Every open PR in one repository, most recently updated first. Needs
    /// [`BoardScope::Repository`]: with all repositories a fetch fails with
    /// [`FfiError::Invalid`] carrying `all_open_needs_repository()`.
    AllOpen,
}

impl From<Mode> for core_board::Mode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Authored => Self::Authored,
            Mode::Review => Self::Review,
            Mode::AllOpen => Self::AllOpen,
        }
    }
}

/// Which request a running fetch waits for — core's `FetchStep`. Reported to
/// a [`crate::FetchObserver`] and worded by [`crate::fetch_progress_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FetchStep {
    /// The view's one search: My PRs, All open, or one repository's review
    /// queue.
    Search,
    /// The review queue across all repositories, first of its two requests:
    /// the PRs that ask for your review.
    ReviewRequested,
    /// Its second: the PRs open to review that ask nobody.
    ReviewAvailable,
    /// The next page, sent by itself after page one until every PR is in or
    /// five pages are; `loaded` rows so far, of `total` when GitHub counted.
    MorePages { loaded: u32, total: Option<u64> },
    /// The rows are in; asking who spoke last on their open threads.
    Turns,
}

impl From<core_board::FetchStep> for FetchStep {
    fn from(step: core_board::FetchStep) -> Self {
        match step {
            core_board::FetchStep::Search => Self::Search,
            core_board::FetchStep::ReviewRequested => Self::ReviewRequested,
            core_board::FetchStep::ReviewAvailable => Self::ReviewAvailable,
            core_board::FetchStep::MorePages { loaded, total } => Self::MorePages { loaded, total },
            core_board::FetchStep::Turns => Self::Turns,
        }
    }
}

impl From<FetchStep> for core_board::FetchStep {
    fn from(step: FetchStep) -> Self {
        match step {
            FetchStep::Search => Self::Search,
            FetchStep::ReviewRequested => Self::ReviewRequested,
            FetchStep::ReviewAvailable => Self::ReviewAvailable,
            FetchStep::MorePages { loaded, total } => Self::MorePages { loaded, total },
            FetchStep::Turns => Self::Turns,
        }
    }
}

/// How much of GitHub a board covers. Independent of [`Mode`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum BoardScope {
    AllRepositories,
    Repository { name: String },
}

impl From<BoardScope> for core_board::BoardScope {
    fn from(scope: BoardScope) -> Self {
        match scope {
            BoardScope::AllRepositories => Self::AllRepositories,
            BoardScope::Repository { name } => Self::Repository(name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Category {
    Action,
    Await,
    Todo,
    Available,
    Done,
    Draft,
}

impl From<core_board::Category> for Category {
    fn from(category: core_board::Category) -> Self {
        match category {
            core_board::Category::Action => Self::Action,
            core_board::Category::Await => Self::Await,
            core_board::Category::Todo => Self::Todo,
            core_board::Category::Available => Self::Available,
            core_board::Category::Done => Self::Done,
            core_board::Category::Draft => Self::Draft,
        }
    }
}

impl From<Category> for core_board::Category {
    fn from(category: Category) -> Self {
        match category {
            Category::Action => Self::Action,
            Category::Await => Self::Await,
            Category::Todo => Self::Todo,
            Category::Available => Self::Available,
            Category::Done => Self::Done,
            Category::Draft => Self::Draft,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Ci {
    Pass,
    Fail,
    None,
    Running,
    /// The token may not read the checks; not the same as having none.
    Hidden,
}

impl From<core_board::Ci> for Ci {
    fn from(ci: core_board::Ci) -> Self {
        match ci {
            core_board::Ci::Pass => Self::Pass,
            core_board::Ci::Fail => Self::Fail,
            core_board::Ci::None => Self::None,
            core_board::Ci::Running => Self::Running,
            core_board::Ci::Hidden => Self::Hidden,
        }
    }
}

impl From<Ci> for core_board::Ci {
    fn from(ci: Ci) -> Self {
        match ci {
            Ci::Pass => Self::Pass,
            Ci::Fail => Self::Fail,
            Ci::None => Self::None,
            Ci::Running => Self::Running,
            Ci::Hidden => Self::Hidden,
        }
    }
}

/// The aggregate of completed human reviews on an authored PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum ReviewState {
    Changes,
    Approved,
    Commented,
    Waiting,
    None,
}

impl From<core_board::ReviewState> for ReviewState {
    fn from(state: core_board::ReviewState) -> Self {
        match state {
            core_board::ReviewState::Changes => Self::Changes,
            core_board::ReviewState::Approved => Self::Approved,
            core_board::ReviewState::Commented => Self::Commented,
            core_board::ReviewState::Waiting => Self::Waiting,
            core_board::ReviewState::None => Self::None,
        }
    }
}

impl From<ReviewState> for core_board::ReviewState {
    fn from(state: ReviewState) -> Self {
        match state {
            ReviewState::Changes => Self::Changes,
            ReviewState::Approved => Self::Approved,
            ReviewState::Commented => Self::Commented,
            ReviewState::Waiting => Self::Waiting,
            ReviewState::None => Self::None,
        }
    }
}

/// How a PR reached the review queue: GitHub asked you, or it is unclaimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Queue {
    Requested,
    Available,
}

impl From<core_board::QueueProvenance> for Queue {
    fn from(queue: core_board::QueueProvenance) -> Self {
        match queue {
            core_board::QueueProvenance::Requested => Self::Requested,
            core_board::QueueProvenance::Available => Self::Available,
        }
    }
}

impl From<Queue> for core_board::QueueProvenance {
    fn from(queue: Queue) -> Self {
        match queue {
            Queue::Requested => Self::Requested,
            Queue::Available => Self::Available,
        }
    }
}

/// One thing keeping an authored PR out of the merge queue, most-blocking
/// first. Core owns the facts and, since the iPad, the wording and the tone
/// too — see [`NotePresentation`]. A front end owns only the colour.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Blocker {
    NoReviewers {
        suggested: Vec<String>,
    },
    MergeConflict,
    /// GitHub cannot rebase the branch and the repository allows no other
    /// merge method.
    CannotRebase,
    CiFailing,
    ChangesRequested,
    UnresolvedComments {
        count: u32,
    },
}

impl From<&core_board::Blocker> for Blocker {
    fn from(blocker: &core_board::Blocker) -> Self {
        match blocker {
            core_board::Blocker::NoReviewers { suggested } => Self::NoReviewers {
                suggested: suggested.clone(),
            },
            core_board::Blocker::MergeConflict => Self::MergeConflict,
            core_board::Blocker::CannotRebase => Self::CannotRebase,
            core_board::Blocker::CiFailing => Self::CiFailing,
            core_board::Blocker::ChangesRequested => Self::ChangesRequested,
            core_board::Blocker::UnresolvedComments(count) => Self::UnresolvedComments {
                count: *count as u32,
            },
        }
    }
}

impl From<&Blocker> for core_board::Blocker {
    fn from(blocker: &Blocker) -> Self {
        match blocker {
            Blocker::NoReviewers { suggested } => Self::NoReviewers {
                suggested: suggested.clone(),
            },
            Blocker::MergeConflict => Self::MergeConflict,
            Blocker::CannotRebase => Self::CannotRebase,
            Blocker::CiFailing => Self::CiFailing,
            Blocker::ChangesRequested => Self::ChangesRequested,
            Blocker::UnresolvedComments { count } => Self::UnresolvedComments(*count as usize),
        }
    }
}

/// GitHub's verdict on whether the merge button would work
/// (`mergeStateStatus`); see core's `MergeState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum MergeState {
    Clean,
    Unstable,
    Blocked,
    Behind,
    Dirty,
    Unknown,
}

impl From<core_board::MergeState> for MergeState {
    fn from(state: core_board::MergeState) -> Self {
        use core_board::MergeState as Core;
        match state {
            Core::Clean => Self::Clean,
            Core::Unstable => Self::Unstable,
            Core::Blocked => Self::Blocked,
            Core::Behind => Self::Behind,
            Core::Dirty => Self::Dirty,
            Core::Unknown => Self::Unknown,
        }
    }
}

impl From<MergeState> for core_board::MergeState {
    fn from(state: MergeState) -> Self {
        match state {
            MergeState::Clean => Self::Clean,
            MergeState::Unstable => Self::Unstable,
            MergeState::Blocked => Self::Blocked,
            MergeState::Behind => Self::Behind,
            MergeState::Dirty => Self::Dirty,
            MergeState::Unknown => Self::Unknown,
        }
    }
}

/// Where a PR stands in its repository's merge queue; see core's
/// `MergeQueueState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum MergeQueueState {
    Queued,
    AwaitingChecks,
    Mergeable,
    Locked,
    Unmergeable,
    Unknown,
}

impl From<core_board::MergeQueueState> for MergeQueueState {
    fn from(state: core_board::MergeQueueState) -> Self {
        use core_board::MergeQueueState as Core;
        match state {
            Core::Queued => Self::Queued,
            Core::AwaitingChecks => Self::AwaitingChecks,
            Core::Mergeable => Self::Mergeable,
            Core::Locked => Self::Locked,
            Core::Unmergeable => Self::Unmergeable,
            Core::Unknown => Self::Unknown,
        }
    }
}

impl From<MergeQueueState> for core_board::MergeQueueState {
    fn from(state: MergeQueueState) -> Self {
        match state {
            MergeQueueState::Queued => Self::Queued,
            MergeQueueState::AwaitingChecks => Self::AwaitingChecks,
            MergeQueueState::Mergeable => Self::Mergeable,
            MergeQueueState::Locked => Self::Locked,
            MergeQueueState::Unmergeable => Self::Unmergeable,
            MergeQueueState::Unknown => Self::Unknown,
        }
    }
}

/// A PR's merge-queue entry: GitHub merges it when its turn comes.
/// `position` is one-based, as GitHub shows it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record,
)]
pub struct MergeQueue {
    pub state: MergeQueueState,
    pub position: Option<u64>,
}

impl From<core_board::MergeQueue> for MergeQueue {
    fn from(queue: core_board::MergeQueue) -> Self {
        Self {
            state: queue.state.into(),
            position: queue.position,
        }
    }
}

impl From<MergeQueue> for core_board::MergeQueue {
    fn from(queue: MergeQueue) -> Self {
        Self {
            state: queue.state.into(),
            position: queue.position,
        }
    }
}

/// One completed review, latest per author.
/// Commits since your latest review (`PullRequest.commitsSinceReview`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record,
)]
pub struct CommitsSinceReview {
    pub count: u64,
    /// The reviewed commit is older than the newest 20 read: "20+".
    pub lower_bound: bool,
}

impl From<core_board::CommitsSinceReview> for CommitsSinceReview {
    fn from(since: core_board::CommitsSinceReview) -> Self {
        Self {
            count: since.count,
            lower_bound: since.lower_bound,
        }
    }
}

impl From<CommitsSinceReview> for core_board::CommitsSinceReview {
    fn from(since: CommitsSinceReview) -> Self {
        Self {
            count: since.count,
            lower_bound: since.lower_bound,
        }
    }
}

/// A check or status on the latest commit that failed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct FailedCheck {
    /// The check run's name or the status's context, as GitHub shows it.
    pub name: String,
    /// The run's page, when GitHub gave one.
    pub url: Option<String>,
}

impl From<&core_board::FailedCheck> for FailedCheck {
    fn from(check: &core_board::FailedCheck) -> Self {
        Self {
            name: check.name.clone(),
            url: check.url.clone(),
        }
    }
}

impl From<FailedCheck> for core_board::FailedCheck {
    fn from(check: FailedCheck) -> Self {
        Self {
            name: check.name,
            url: check.url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct Review {
    /// `None` when the reviewer's account is gone; the review still counts.
    pub login: Option<String>,
    pub state: String,
    pub submitted_at: Option<String>,
    /// The reviewer is a GitHub `Bot` account, so this is not a person's
    /// look at the PR.
    #[uniffi(default = false)]
    pub bot: bool,
}

/// The linked ticket found by the configured issue-link rule.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct IssueRef {
    pub key: String,
    pub url: Option<String>,
}

/// A PR's place in a stack of dependent branches.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct StackRef {
    /// The number of the PR at the base of the stack.
    pub number: u64,
    /// How many PRs the stack has.
    pub size: u64,
    pub base_ref: String,
    /// 1-based native layer or parent-first traversal position.
    pub position: Option<u64>,
    /// None for a native stack. Otherwise a tree of loaded branch targets;
    /// `size` counts loaded PRs, not every PR that may exist in the tree.
    #[serde(default)]
    #[uniffi(default = None)]
    pub branch: Option<BranchLayer>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct BranchLayer {
    pub parent: Option<u64>,
    pub depth: u64,
}

impl From<StackRef> for core_board::StackInfo {
    fn from(stack: StackRef) -> Self {
        Self {
            number: stack.number,
            size: stack.size,
            base_ref_name: stack.base_ref,
            position: stack.position,
            branch: stack.branch.map(|layer| core_board::BranchLayer {
                parent: layer.parent,
                depth: layer.depth,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum SizeBand {
    Small,
    Medium,
    Large,
}

impl From<SizeBand> for core_size::SizeBand {
    fn from(band: SizeBand) -> Self {
        match band {
            SizeBand::Small => Self::Small,
            SizeBand::Medium => Self::Medium,
            SizeBand::Large => Self::Large,
        }
    }
}

impl From<core_size::SizeBand> for SizeBand {
    fn from(band: core_size::SizeBand) -> Self {
        match band {
            core_size::SizeBand::Small => Self::Small,
            core_size::SizeBand::Medium => Self::Medium,
            core_size::SizeBand::Large => Self::Large,
        }
    }
}

/// The latest commit's checks counted by state (core's `CheckCounts`); the
/// Details panel's "Checks" line says them in words.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record,
)]
pub struct CheckCounts {
    /// Failed, timed out, failed to start, needing action, a failing status,
    /// or a state this build does not know.
    pub failed: u64,
    pub running: u64,
    pub passed: u64,
    pub cancelled: u64,
    pub skipped: u64,
    pub neutral: u64,
    pub stale: u64,
}

impl From<core_board::CheckCounts> for CheckCounts {
    fn from(checks: core_board::CheckCounts) -> Self {
        Self {
            failed: checks.failed,
            running: checks.running,
            passed: checks.passed,
            cancelled: checks.cancelled,
            skipped: checks.skipped,
            neutral: checks.neutral,
            stale: checks.stale,
        }
    }
}

impl From<CheckCounts> for core_board::CheckCounts {
    fn from(checks: CheckCounts) -> Self {
        Self {
            failed: checks.failed,
            running: checks.running,
            passed: checks.passed,
            cancelled: checks.cancelled,
            skipped: checks.skipped,
            neutral: checks.neutral,
            stale: checks.stale,
        }
    }
}

/// GitHub's change counts, plus the band they fall in.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record,
)]
pub struct ChangeSize {
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    /// Derived from the counts; ignored when converting back.
    pub band: SizeBand,
}

impl From<core_size::ChangeSize> for ChangeSize {
    fn from(size: core_size::ChangeSize) -> Self {
        Self {
            additions: size.additions,
            deletions: size.deletions,
            changed_files: size.changed_files,
            band: size.band().into(),
        }
    }
}

impl From<ChangeSize> for core_size::ChangeSize {
    fn from(size: ChangeSize) -> Self {
        Self {
            additions: size.additions,
            deletions: size.deletions,
            changed_files: size.changed_files,
        }
    }
}

/// One row of a board.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct PullRequest {
    /// GitHub's node id. Stable across refreshes; the key for watches,
    /// snoozes and change snapshots.
    pub id: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub author: Option<String>,
    /// Opened by a coding agent or another bot: GitHub's `Bot` account type,
    /// or an author `BoardSettings.agentAuthors` names (`is:agent`).
    #[uniffi(default = false)]
    pub agent: bool,
    pub draft: bool,
    pub category: Category,
    pub queue: Option<Queue>,
    pub ci: Ci,
    pub conflict: bool,
    /// GitHub had not finished computing mergeability, so `conflict == false`
    /// says nothing yet.
    pub mergeable_unknown: bool,
    /// GitHub's merge-button verdict; `None` when it was not reported.
    #[serde(default)]
    #[uniffi(default = None)]
    pub merge_state: Option<MergeState>,
    /// The PR's merge-queue entry, when it is in one: the Note then says
    /// "in merge queue, position N" instead of "mergeable".
    #[serde(default)]
    #[uniffi(default = None)]
    pub merge_queue: Option<MergeQueue>,
    /// GitHub reports that rebase-and-merge would fail although the
    /// repository allows it and the PR has no merge conflict.
    #[serde(default)]
    #[uniffi(default = false)]
    pub cannot_rebase: bool,
    /// The repository allows rebase merges and no other method.
    #[serde(default)]
    #[uniffi(default = false)]
    pub rebase_only: bool,
    pub review_decision: Option<String>,
    pub review_state: ReviewState,
    pub requested_reviewers: Vec<String>,
    /// The team slugs among `requested_reviewers`.
    pub requested_teams: Vec<String>,
    pub reviews: Vec<Review>,
    pub my_review: Option<String>,
    pub unresolved_threads: u32,
    /// The files the unresolved threads are on, each once, newest first; at
    /// most 20.
    #[serde(default)]
    #[uniffi(default = [])]
    pub unresolved_paths: Vec<String>,
    /// The checks on the latest commit that failed, newest first; at most 10.
    #[serde(default)]
    #[uniffi(default = [])]
    pub failed_checks: Vec<FailedCheck>,
    /// The PR has more review threads than the newest 100 that were read, so
    /// `unresolved_threads` may be low; the core Note then says "5+".
    #[serde(default)]
    #[uniffi(default = false)]
    pub unresolved_capped: bool,
    /// Unresolved threads where your own comment is the newest, so they are
    /// not on your plate; `unresolved_threads` minus this is what waits on you.
    #[serde(default)]
    #[uniffi(default = 0)]
    pub replied_threads: u32,
    /// Unresolved threads you opened on someone else's PR where the newest
    /// comment is theirs: they answered, and it is your turn again.
    #[serde(default)]
    #[uniffi(default = 0)]
    pub returned_threads: u32,
    /// When the newest of the author's replies that returned a thread to
    /// you was made (ISO-8601 UTC); a returned PR has waited since then.
    #[serde(default)]
    #[uniffi(default = None)]
    pub returned_at: Option<String>,
    pub labels: Vec<String>,
    pub bug: bool,
    pub note: String,
    pub blockers: Vec<Blocker>,
    pub created_at: String,
    pub updated_at: Option<String>,
    /// When the PR started waiting for a reviewer, or `None` when it is not
    /// waiting on anyone.
    pub waiting_since: Option<String>,
    pub head_oid: Option<String>,
    pub reviewed_oid: Option<String>,
    pub reviewed_at: Option<String>,
    /// Commits since your latest review, when the head moved on from the
    /// commit you reviewed and GitHub's commit list was read.
    #[serde(default)]
    #[uniffi(default = None)]
    pub commits_since_review: Option<CommitsSinceReview>,
    pub issue: Option<IssueRef>,
    pub stack: Option<StackRef>,
    /// Unique loaded PR whose head is this PR's base, independent of native
    /// stack membership. `None` when unavailable or ambiguous.
    #[serde(default)]
    #[uniffi(default = None)]
    pub base_pr: Option<u64>,
    /// This PR's own base branch: the merge target `stack_orders` names in
    /// Details. `None` from older rows.
    #[serde(default)]
    #[uniffi(default = None)]
    pub base_ref: Option<String>,
    pub size: Option<ChangeSize>,
    /// The latest commit's checks counted by state; `None` when GitHub
    /// reported no counts or the token may not read them.
    #[serde(default)]
    #[uniffi(default = None)]
    pub checks: Option<CheckCounts>,
    /// Derived at the `now` of the fetch: seconds this PR has been waiting.
    pub waiting_secs: Option<u64>,
    /// Derived: `waiting_secs` in the app's words ("3d", "<1h").
    pub wait_label: Option<String>,
    /// Derived: waiting at least `stale_after_days`.
    pub stale: bool,
}

impl PullRequest {
    pub(crate) fn from_row(
        row: &core_board::BoardRow,
        now: DateTime<Utc>,
        stale_days: u64,
    ) -> Self {
        let waiting_secs = pickup::waiting_secs(row, now);
        Self {
            id: row.id.clone(),
            repo: row.repo.clone(),
            number: row.number,
            url: row.url.clone(),
            title: row.title.clone(),
            author: row.author.clone(),
            agent: row.agent,
            draft: row.draft,
            category: row.category.into(),
            queue: row.queue_provenance.map(Into::into),
            ci: row.ci.into(),
            conflict: row.conflict,
            mergeable_unknown: row.mergeable_unknown,
            merge_state: row.merge_state.map(Into::into),
            merge_queue: row.merge_queue.map(Into::into),
            cannot_rebase: row.cannot_rebase,
            rebase_only: row.rebase_only,
            review_decision: row.review_decision.as_ref().map(|d| d.as_str().to_owned()),
            review_state: row.review_state.into(),
            requested_reviewers: row.requested.clone(),
            requested_teams: row.requested_teams.clone(),
            reviews: row
                .reviews
                .iter()
                .map(|review| Review {
                    login: review.login.clone(),
                    state: review.state.as_str().to_owned(),
                    submitted_at: review.submitted_at.clone(),
                    bot: review.bot,
                })
                .collect(),
            my_review: row.my_review.as_ref().map(|r| r.as_str().to_owned()),
            unresolved_threads: row.unresolved as u32,
            unresolved_capped: row.unresolved_capped,
            replied_threads: row.replied() as u32,
            returned_threads: row.returned() as u32,
            returned_at: row
                .turns
                .as_ref()
                .and_then(|turns| turns.returned_at.clone()),
            unresolved_paths: row.unresolved_paths.clone(),
            failed_checks: row.failed_checks.iter().map(Into::into).collect(),
            labels: row.labels.clone(),
            bug: row.bug,
            note: row.note.clone(),
            blockers: row.blockers.iter().map(Blocker::from).collect(),
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            waiting_since: row.waiting_since.clone(),
            head_oid: row.head_oid.clone(),
            reviewed_oid: row.reviewed_oid.clone(),
            reviewed_at: row.reviewed_at.clone(),
            commits_since_review: row.commits_since_review.map(Into::into),
            issue: row.issue.clone().map(|key| IssueRef {
                key,
                url: row.issue_url.clone(),
            }),
            stack: row.stack.as_ref().map(|stack| StackRef {
                number: stack.number,
                size: stack.size,
                base_ref: stack.base_ref_name.clone(),
                position: stack.position,
                branch: stack.branch.map(|layer| BranchLayer {
                    parent: layer.parent,
                    depth: layer.depth,
                }),
            }),
            base_pr: row.base_pr,
            base_ref: row.base_ref_name.clone(),
            size: row.size.map(Into::into),
            checks: row.checks.map(Into::into),
            waiting_secs,
            wait_label: waiting_secs.map(pickup::wait_label),
            stale: pickup::is_stale(row, now, stale_days),
        }
    }

    /// Back to a core row. The derived fields are recomputed by whoever needs
    /// them, so they are dropped here rather than trusted.
    pub(crate) fn into_row(self) -> core_board::BoardRow {
        core_board::BoardRow {
            // The foreign client remains GitHub-only; Pushin has no iPad UI.
            capabilities: prmarmot_core::provider::Capabilities::GITHUB,
            id: self.id,
            repo: self.repo,
            updated_at: self.updated_at,
            head_oid: self.head_oid,
            // Branch matching runs on the client's retained core rows, not
            // this presentation round-trip. The resulting tree travels in
            // stack; the base branch comes back for `stack_orders`.
            base_ref_name: self.base_ref,
            head_ref_name: None,
            head_repo: None,
            reviewed_oid: self.reviewed_oid,
            reviewed_at: self.reviewed_at,
            commits_since_review: self.commits_since_review.map(Into::into),
            number: self.number,
            url: self.url,
            title: self.title,
            // Not carried across: the iPad has no Details description yet,
            // and an empty exact title reads as an old saved row's.
            authored_title: String::new(),
            issue: self.issue.as_ref().map(|issue| issue.key.clone()),
            issue_url: self.issue.and_then(|issue| issue.url),
            author: self.author,
            agent: self.agent,
            stack: self.stack.map(Into::into),
            base_pr: self.base_pr,
            queue_provenance: self.queue.map(Into::into),
            draft: self.draft,
            category: self.category.into(),
            bug: self.bug,
            labels: self.labels,
            ci: self.ci.into(),
            conflict: self.conflict,
            mergeable_unknown: self.mergeable_unknown,
            merge_state: self.merge_state.map(Into::into),
            merge_queue: self.merge_queue.map(Into::into),
            cannot_rebase: self.cannot_rebase,
            rebase_only: self.rebase_only,
            review_decision: self.review_decision.map(Into::into),
            review_state: self.review_state.into(),
            requested: self.requested_reviewers,
            requested_teams: self.requested_teams,
            reviews: self
                .reviews
                .into_iter()
                .map(|review| core_board::ReviewSummary {
                    login: review.login,
                    state: review.state.into(),
                    submitted_at: review.submitted_at,
                    bot: review.bot,
                })
                .collect(),
            my_review: self.my_review.map(Into::into),
            unresolved: self.unresolved_threads as usize,
            unresolved_capped: self.unresolved_capped,
            turns: (self.replied_threads > 0 || self.returned_threads > 0).then_some(
                core_board::Turns {
                    replied: self.replied_threads as usize,
                    returned: self.returned_threads as usize,
                    returned_at: self.returned_at,
                },
            ),
            failed_checks: self.failed_checks.into_iter().map(Into::into).collect(),
            unresolved_paths: self.unresolved_paths,
            blockers: self
                .blockers
                .iter()
                .map(core_board::Blocker::from)
                .collect(),
            created_at: self.created_at,
            waiting_since: self.waiting_since,
            size: self.size.map(Into::into),
            checks: self.checks.map(Into::into),
            note: self.note,
        }
    }
}

pub(crate) fn into_rows(rows: Vec<PullRequest>) -> Vec<core_board::BoardRow> {
    rows.into_iter().map(PullRequest::into_row).collect()
}

/// GitHub's API budget, as the footer shows it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record,
)]
pub struct RateLimit {
    pub limit: u32,
    pub remaining: u32,
    pub cost: u32,
    /// Unix seconds when the budget refills.
    pub reset_epoch: i64,
}

/// What one fetch produced.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct Board {
    pub mode: Mode,
    pub rows: Vec<PullRequest>,
    pub rate_limit: Option<RateLimit>,
    /// GitHub has more results than this board shows.
    pub truncated: bool,
    /// `load_more` would fetch another page.
    pub more_pages_available: bool,
    /// The five-page-per-queue cap has been reached; `load_more` is done.
    pub page_limit_reached: bool,
    /// What the token was not allowed to read, in core's one line (a
    /// fine-grained token never sees check runs). `None` when it read
    /// everything. Absent from boards cached before it existed.
    #[serde(default)]
    pub access_notice: Option<String>,
    /// How many open PRs the search found in all, loaded or not — "60 of 759
    /// open". All open and My PRs carry it; the review queue's two searches
    /// overlap, so it has none. Absent from boards cached before it existed.
    #[serde(default)]
    pub total: Option<u64>,
}

/// The configuration that changes what a board says. Mirrors the desktop
/// `config.toml` keys of the same names.
///
/// No field has a UniFFI default, on purpose. A default here would be a second
/// copy of a number that already has a home in `prmarmot-core`, and the two
/// would drift the first time one changed — `bots` in particular changes
/// categorization, which changes what counts as waiting, which changes
/// `is:stale`. Start from [`default_board_settings`] and change what you mean
/// to change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BoardSettings {
    /// Review authors that never count as human review. An empty list means
    /// nobody is a bot, which is not the same as "use the defaults".
    pub bots: Vec<String>,
    /// Suggested reviewers for the "no reviewers — assign …" note.
    pub default_reviewers: Vec<String>,
    /// Per-owner or per-repository overrides, `owner` or `owner/name` keys.
    pub repo_reviewers: Vec<RepoReviewers>,
    /// A regular expression matched against the title, and a URL template with
    /// an `{id}` placeholder.
    pub issue_link: Option<IssueLink>,
    /// Across all repositories, show only PRs you authored instead of every PR
    /// involving you.
    pub authored_only: bool,
    /// A PR waiting this many days for a reviewer is stale.
    pub stale_after_days: u64,
    /// Authors whose PRs count as agent-authored on top of GitHub's `Bot`
    /// accounts: logins or `*` patterns, ignoring case (`is:agent`).
    #[uniffi(default = [])]
    pub agent_authors: Vec<String>,
}

/// The settings the desktop app starts from, straight out of
/// `prmarmot_core::board::BoardConfig::default()`. The one place these numbers
/// live is core; this hands them across unchanged.
#[uniffi::export]
pub fn default_board_settings() -> BoardSettings {
    BoardSettings::default()
}

impl Default for BoardSettings {
    fn default() -> Self {
        let core = core_board::BoardConfig::default();
        Self {
            bots: core.bots,
            default_reviewers: core.default_reviewers,
            repo_reviewers: Vec::new(),
            issue_link: None,
            authored_only: false,
            stale_after_days: core.stale_after_days,
            agent_authors: core.agent_authors,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoReviewers {
    /// `owner` or `owner/name`, matched case-insensitively.
    pub key: String,
    pub reviewers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueLink {
    pub pattern: String,
    pub url_template: String,
}

impl BoardSettings {
    pub(crate) fn to_core(&self) -> Result<core_board::BoardConfig, FfiError> {
        let issue_link = match &self.issue_link {
            None => None,
            Some(link) => Some(
                core_board::IssueLinkRule::new(&link.pattern, &link.url_template).map_err(|e| {
                    FfiError::invalid(format!("issue_link pattern {:?}: {e}", link.pattern))
                })?,
            ),
        };
        Ok(core_board::BoardConfig {
            bots: self.bots.clone(),
            default_reviewers: self.default_reviewers.clone(),
            repo_reviewers: self
                .repo_reviewers
                .iter()
                .map(|entry| (entry.key.to_ascii_lowercase(), entry.reviewers.clone()))
                .collect(),
            issue_link,
            authored_only: self.authored_only,
            stale_after_days: self.stale_after_days,
            agent_authors: self.agent_authors.clone(),
        })
    }
}

/// Which band a section header introduces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SectionKind {
    Approved,
    Category { category: Category },
    Stack,
    Snoozed,
}

impl From<core_layout::SectionKind> for SectionKind {
    fn from(kind: core_layout::SectionKind) -> Self {
        match kind {
            core_layout::SectionKind::Approved => Self::Approved,
            core_layout::SectionKind::Category(category) => Self::Category {
                category: category.into(),
            },
            core_layout::SectionKind::Stack => Self::Stack,
            core_layout::SectionKind::Snoozed => Self::Snoozed,
        }
    }
}

impl From<SectionKind> for core_layout::SectionKind {
    fn from(kind: SectionKind) -> Self {
        match kind {
            SectionKind::Approved => Self::Approved,
            SectionKind::Category { category } => Self::Category(category.into()),
            SectionKind::Stack => Self::Stack,
            SectionKind::Snoozed => Self::Snoozed,
        }
    }
}

/// How rows are ordered inside a section. Section order never changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Sort {
    #[default]
    Wait,
    Smallest,
    /// Most recently updated on GitHub first inside every section, stacks
    /// kept whole. Not offered on the iPad yet.
    Updated,
}

impl From<Sort> for core_layout::Sort {
    fn from(sort: Sort) -> Self {
        match sort {
            Sort::Wait => Self::Wait,
            Sort::Smallest => Self::Smallest,
            Sort::Updated => Self::Updated,
        }
    }
}

/// One line of a laid-out board: a header, or a PR by its index in the rows
/// that were passed in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BoardItem {
    Header {
        kind: SectionKind,
        label: String,
        /// Row count for a top-level section; `None` for a stack sub-header.
        count: Option<u32>,
        /// Stack coverage, e.g. "2 of 3 layers shown".
        detail: Option<String>,
        /// Member rows in display order, kept even while the group is
        /// collapsed. Empty for a stack sub-header.
        members: Vec<u32>,
    },
    Row {
        index: u32,
    },
}

impl From<core_layout::LayoutItem> for BoardItem {
    fn from(item: core_layout::LayoutItem) -> Self {
        match item {
            core_layout::LayoutItem::Header {
                kind,
                label,
                count,
                detail,
                members,
            } => Self::Header {
                kind: kind.into(),
                label,
                count: count.map(|count| count as u32),
                detail,
                members: members.into_iter().map(|index| index as u32).collect(),
            },
            core_layout::LayoutItem::Row(index) => Self::Row {
                index: index as u32,
            },
        }
    }
}

/// How a shared group is written out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ShareFormat {
    List,
    Markdown,
    Table,
    Urls,
}

impl From<ShareFormat> for core_share::ShareFormat {
    fn from(format: ShareFormat) -> Self {
        match format {
            ShareFormat::List => Self::List,
            ShareFormat::Markdown => Self::Markdown,
            ShareFormat::Table => Self::Table,
            ShareFormat::Urls => Self::Urls,
        }
    }
}

/// What goes on the pasteboard: a rich flavour where there is one, and the
/// plain text every destination can read.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharePayload {
    pub html: Option<String>,
    pub plain: String,
}

impl From<core_share::SharePayload> for SharePayload {
    fn from(payload: core_share::SharePayload) -> Self {
        Self {
            html: payload.html,
            plain: payload.plain,
        }
    }
}

/// An instant, as Unix seconds, because every front end already has one and
/// UniFFI's own timestamp type would add a conversion nobody needs.
pub(crate) fn instant(epoch_secs: i64) -> Result<DateTime<Utc>, FfiError> {
    DateTime::from_timestamp(epoch_secs, 0)
        .ok_or_else(|| FfiError::invalid(format!("{epoch_secs} is not a point in time")))
}

/// The search qualifiers. A chip in the search field is one of these plus a
/// value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilterQualifier {
    Label,
    Author,
    Repo,
    /// `is:stale`, `is:agent`, `is:human`, `is:draft` and `is:conflict`.
    Is,
    /// `state:approved`, `changes`, `commented`, `waiting` or `none`: the
    /// review state, your own standing verdict included
    /// (`effective_review_state`).
    State,
    /// `ci:pass`, `fail`, `running`, `none` or `hidden`: what the CI column
    /// shows.
    Ci,
}

impl From<prmarmot_core::search::Qualifier> for FilterQualifier {
    fn from(qualifier: prmarmot_core::search::Qualifier) -> Self {
        use prmarmot_core::search::Qualifier;
        match qualifier {
            Qualifier::Label => Self::Label,
            Qualifier::Author => Self::Author,
            Qualifier::Repo => Self::Repo,
            Qualifier::Is => Self::Is,
            Qualifier::State => Self::State,
            Qualifier::Ci => Self::Ci,
        }
    }
}

impl From<FilterQualifier> for prmarmot_core::search::Qualifier {
    fn from(qualifier: FilterQualifier) -> Self {
        match qualifier {
            FilterQualifier::Label => Self::Label,
            FilterQualifier::Author => Self::Author,
            FilterQualifier::Repo => Self::Repo,
            FilterQualifier::Is => Self::Is,
            FilterQualifier::State => Self::State,
            FilterQualifier::Ci => Self::Ci,
        }
    }
}

/// One finished qualifier term, as the search field shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilterChip {
    pub qualifier: FilterQualifier,
    pub value: String,
    /// The term exactly as it would be typed, e.g. `label:"help wanted"`.
    pub term: String,
}

impl From<&prmarmot_core::search::FilterChip> for FilterChip {
    fn from(chip: &prmarmot_core::search::FilterChip) -> Self {
        Self {
            qualifier: chip.qualifier.into(),
            value: chip.value.clone(),
            term: chip.term(),
        }
    }
}

/// The offline cache, as bytes.
///
/// The iPad keeps the last board so a relaunch shows something real while the
/// first fetch runs. It stores it the way it stores the attention state — as
/// opaque bytes this crate writes and reads — rather than as a hand-written
/// Swift mirror of every field, which would be a second definition of a
/// `PullRequest` and would go wrong the first time core gained a field.
///
/// The envelope carries a version, so an old cache from a previous release is
/// discarded rather than half-read.
const CACHE_VERSION: u32 = 1;
/// Bound every cache. A board is a few hundred kilobytes.
const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedBoard {
    version: u32,
    /// Unix seconds when this board was fetched, for "synced 3m ago".
    fetched_at: i64,
    board: Board,
}

#[uniffi::export]
pub fn encode_board(board: Board, fetched_at_epoch: i64) -> Result<Vec<u8>, FfiError> {
    let bytes = serde_json::to_vec(&CachedBoard {
        version: CACHE_VERSION,
        fetched_at: fetched_at_epoch,
        board,
    })
    .map_err(|e| FfiError::invalid(format!("could not write the cached board: {e}")))?;
    if bytes.len() > MAX_CACHE_BYTES {
        return Err(FfiError::invalid(format!(
            "the board is {} bytes, past the {MAX_CACHE_BYTES}-byte cache bound",
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// A board written by [`encode_board`], with the instant it was fetched.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RestoredBoard {
    pub board: Board,
    pub fetched_at_epoch: i64,
}

#[uniffi::export]
pub fn decode_board(bytes: Vec<u8>) -> Result<RestoredBoard, FfiError> {
    if bytes.len() > MAX_CACHE_BYTES {
        return Err(FfiError::invalid("the cached board is too large to read"));
    }
    let cached: CachedBoard = serde_json::from_slice(&bytes)
        .map_err(|e| FfiError::invalid(format!("could not read the cached board: {e}")))?;
    if cached.version != CACHE_VERSION {
        return Err(FfiError::invalid(format!(
            "the cached board is version {}, and this build writes version {CACHE_VERSION}",
            cached.version
        )));
    }
    Ok(RestoredBoard {
        board: cached.board,
        fetched_at_epoch: cached.fetched_at,
    })
}

/// How alarming a cell is, decided by core so both front ends decide it the
/// same way. Swift maps this to its palette and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum Tone {
    Danger,
    Warning,
    Success,
    Routine,
    Muted,
}

impl From<core_cells::Tone> for Tone {
    fn from(tone: core_cells::Tone) -> Self {
        match tone {
            core_cells::Tone::Danger => Self::Danger,
            core_cells::Tone::Warning => Self::Warning,
            core_cells::Tone::Success => Self::Success,
            core_cells::Tone::Routine => Self::Routine,
            core_cells::Tone::Muted => Self::Muted,
        }
    }
}

/// A Note cell decomposed for exception-first rendering: one emphasised
/// phrase, an optional remedy after an em dash, and the remaining blockers as
/// muted context so none of them hides in the hover text alone.
///
/// The caller shortens `context` when the row is narrow, never `primary`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct NotePresentation {
    pub tone: Tone,
    pub primary: String,
    pub remedy: Option<String>,
    pub context: Vec<String>,
    pub tooltip: String,
}

impl From<core_cells::NotePresentation> for NotePresentation {
    fn from(note: core_cells::NotePresentation) -> Self {
        Self {
            tone: note.tone.into(),
            primary: note.primary,
            remedy: note.remedy,
            context: note.context,
            tooltip: note.tooltip,
        }
    }
}

/// One reviewer's mark in the Review column. The glyph comes first so the
/// state survives truncation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct ReviewMark {
    pub glyph: String,
    pub tone: Tone,
    pub login: String,
}

/// What the Review column says about one row. A completed review supersedes a
/// pending request, and "nobody was asked" is said out loud because an empty
/// cell reads as "not loaded".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Enum)]
pub enum ReviewCell {
    Reviewed {
        marks: Vec<ReviewMark>,
        summary: String,
        hover: String,
    },
    Requested {
        names: String,
        arrow: String,
        suffix: String,
        hover: String,
    },
    NotRequested {
        text: String,
    },
}

impl From<core_cells::ReviewCell> for ReviewCell {
    fn from(cell: core_cells::ReviewCell) -> Self {
        match cell {
            core_cells::ReviewCell::Reviewed {
                marks,
                summary,
                hover,
            } => Self::Reviewed {
                marks: marks
                    .into_iter()
                    .map(|mark| ReviewMark {
                        glyph: mark.glyph,
                        tone: mark.tone.into(),
                        login: mark.login,
                    })
                    .collect(),
                summary,
                hover,
            },
            core_cells::ReviewCell::Requested {
                names,
                arrow,
                suffix,
                hover,
            } => Self::Requested {
                names,
                arrow,
                suffix,
                hover,
            },
            core_cells::ReviewCell::NotRequested { text } => Self::NotRequested { text },
        }
    }
}

/// The CI column: the word and how loud it is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct CiCell {
    pub text: String,
    pub tone: Tone,
}

/// How a PR builds on another loaded PR (`stack_orders`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BuildsOnKind {
    /// A lower layer of the same native stack, proven by GitHub's positions.
    Native,
    /// The PR whose head branch is this PR's base branch.
    Branch,
}

/// The nearest open loaded PR a PR builds on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct BuildsOn {
    pub number: u64,
    pub kind: BuildsOnKind,
}

/// What every loaded row proves about one row's place in its stack or tree:
/// core's `stack_order::StackOrder`. Presentation only; it changes no
/// category, count or Note.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct StackOrder {
    /// The requested reviews that build on this one, ascending, when this
    /// is the one to read first ("Review first"); empty otherwise.
    #[uniffi(default = [])]
    pub review_before: Vec<u64>,
    #[uniffi(default = None)]
    pub builds_on: Option<BuildsOn>,
    /// This PR's own base branch, where it builds on another PR's branch.
    #[uniffi(default = None)]
    pub merge_target: Option<String>,
    /// A native layer position directly below this one that no loaded PR
    /// claims.
    #[uniffi(default = None)]
    pub unloaded_below: Option<u64>,
}

impl From<prmarmot_core::stack_order::StackOrder> for StackOrder {
    fn from(order: prmarmot_core::stack_order::StackOrder) -> Self {
        use prmarmot_core::stack_order::BuildsOnKind as Core;
        Self {
            review_before: order.review_before,
            builds_on: order.builds_on.map(|on| BuildsOn {
                number: on.number,
                kind: match on.kind {
                    Core::Native => BuildsOnKind::Native,
                    Core::Branch => BuildsOnKind::Branch,
                },
            }),
            merge_target: order.merge_target,
            unloaded_below: order.unloaded_below,
        }
    }
}

impl From<StackOrder> for prmarmot_core::stack_order::StackOrder {
    fn from(order: StackOrder) -> Self {
        use prmarmot_core::stack_order::{BuildsOn as CoreOn, BuildsOnKind as Core};
        Self {
            review_before: order.review_before,
            builds_on: order.builds_on.map(|on| CoreOn {
                number: on.number,
                kind: match on.kind {
                    BuildsOnKind::Native => Core::Native,
                    BuildsOnKind::Branch => Core::Branch,
                },
            }),
            merge_target: order.merge_target,
            unloaded_below: order.unloaded_below,
        }
    }
}
