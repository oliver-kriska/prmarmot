//! Semantic reads for one signed-in account. Providers return board facts,
//! not another forge's wire format. Scheduling, attention and rendering stay
//! with the callers. Implementations are blocking and run off the UI thread.
//!
//! `GhError` remains the error vocabulary for compatibility with existing
//! callers and the additive-only Swift boundary.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::board::{
    BoardConfig, BoardFetch, BoardScope, FetchProgress, Mode, Tracked, TrackedFetch,
};
use crate::github::diff::{self, Fetched, ReaderError, Stopped};
use crate::github::review_threads::{self, ReplyPage, ThreadPage};
use crate::github::{gh_cli::RepoDiscovery, GhError};
use crate::reader::admission::MAX_REVIEW_RESPONSE_BYTES;
use crate::reader::comparison::{Evidence, ManifestFile, PullIdentity};
use crate::reader::conversation;
use crate::reader::description::{self, Description};
use crate::report::ReportFetch;
use crate::search::RemoteFilter;

pub const GITHUB_NAME: &str = "GitHub";
pub const GITLAB_NAME: &str = "GitLab";
pub const PUSHIN_NAME: &str = "Pushin";

/// The forge's term for one numbered change, used only for human presentation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestNoun {
    #[default]
    Pull,
    Merge,
}

impl RequestNoun {
    /// Without the `providers` feature (the iPad, GitHub-only) there is no
    /// merge-request wording: every noun reads as a pull request. Inlined
    /// always, so the unused `merge` literal never reaches that binary;
    /// `scripts/check-ios-strings.sh` fails if it does.
    #[inline(always)]
    pub const fn choose(self, pull: &'static str, merge: &'static str) -> &'static str {
        #[cfg(feature = "providers")]
        match self {
            Self::Pull => pull,
            Self::Merge => merge,
        }
        #[cfg(not(feature = "providers"))]
        {
            let _ = (self, merge);
            pull
        }
    }

    pub const fn short(self) -> &'static str {
        self.choose("PR", "MR")
    }

    pub const fn long(self) -> &'static str {
        self.choose("pull request", "merge request")
    }

    pub const fn prefix(self) -> char {
        match self {
            Self::Pull => '#',
            Self::Merge => '!',
        }
    }

    /// A native stack's number as people read it: `#12` on GitHub; on
    /// GitLab `from !12`, since GitLab names a stack by its first merge
    /// request, not a number of its own.
    pub fn stack_number(self, number: u64) -> String {
        format!("{}{}{number}", self.choose("", "from "), self.prefix())
    }

    /// "Stack #12", or "Stack from !12" on GitLab.
    pub fn stack_name(self, number: u64) -> String {
        format!("Stack {}", self.stack_number(number))
    }
}

/// For tests: what one configuration must say, `with` the `providers`
/// feature or `without` it (the iPad's GitHub-only core, where every noun
/// reads as a pull request). Written out in each test rather than drawn
/// from [`RequestNoun::choose`], so a test does not repeat the code it
/// checks.
#[cfg(test)]
pub(crate) fn said<'a>(with: &'a str, without: &'a str) -> &'a str {
    if cfg!(feature = "providers") {
        with
    } else {
        without
    }
}

/// Documented API capabilities, not whether a particular response contained
/// a fact. An undocumented response header can still be used when present.
/// Missing fields on old saved GitHub rows retain the historical behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub reviewer_requests: bool,
    pub team_requests: bool,
    pub mergeability: bool,
    pub change_size: bool,
    pub merge_queue: bool,
    pub native_stacks: bool,
    pub review_request_times: bool,
    pub commits_since_review: bool,
    pub all_repositories: bool,
    pub reports: bool,
    /// Review, comment and CI facts available without per-PR detail reads.
    pub embedded_details: bool,
    /// REST ETag/Last-Modified support, not a promise GraphQL uses it.
    pub conditional_requests: bool,
    /// Remaining budget documented on successful responses, not only 429.
    pub success_rate_limit_headers: bool,
    pub collaborator_repositories: bool,
    pub assignees: bool,
    pub bot_identity: bool,
    pub device_flow: bool,
    pub outdated_threads: bool,
    /// The pull request's conversation (its comments and review summaries)
    /// can be read for the overview. Not part of the board's JSON: the
    /// front ends ask, the CLI prints nothing new.
    #[serde(skip)]
    pub conversation: bool,
}

impl Capabilities {
    /// Published Pushin API, checked against an account on 2026-11-21:
    /// rate-limit headers arrive on every successful response, not only 429.
    pub const PUSHIN: Self = Self {
        reviewer_requests: false,
        team_requests: false,
        mergeability: false,
        change_size: false,
        merge_queue: false,
        native_stacks: false,
        review_request_times: false,
        commits_since_review: false,
        all_repositories: false,
        reports: true, // one repository; reviews read for at most 30 merged PRs
        embedded_details: false,
        conditional_requests: false,
        success_rate_limit_headers: true,
        collaborator_repositories: false,
        assignees: true, // the report reads the pull requests assigned to you
        bot_identity: false,
        device_flow: false,
        outdated_threads: false,
        conversation: false,
    };

    pub const GITLAB: Self = Self {
        reviewer_requests: true,
        team_requests: false,
        mergeability: true,
        change_size: true,
        merge_queue: true,   // merge trains, Premium and 17.2+; narrowed per host
        native_stacks: true, // 19.1+; narrowed per host
        review_request_times: false,
        commits_since_review: false,
        all_repositories: true, // authored and requested connections only
        reports: true,          // not a merge request you only commented on
        embedded_details: true,
        conditional_requests: false,
        success_rate_limit_headers: true, // when the host enables API limits
        collaborator_repositories: false,
        assignees: true, // the report reads the merge requests assigned to you
        bot_identity: true,
        device_flow: false,
        outdated_threads: true, // the reader marks them and quotes their lines
        conversation: true,     // comments and approvals, in one GraphQL read
    };

    pub const GITHUB: Self = Self {
        reviewer_requests: true,
        team_requests: true,
        mergeability: true,
        change_size: true,
        merge_queue: true,
        native_stacks: true,
        review_request_times: true,
        commits_since_review: true,
        all_repositories: true,
        reports: true,
        embedded_details: true,
        conditional_requests: true,
        success_rate_limit_headers: true,
        collaborator_repositories: true,
        assignees: true,
        bot_identity: true,
        device_flow: true,
        outdated_threads: true,
        conversation: true,
    };
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::GITHUB
    }
}

/// Numbered REST pagination. The provider owns the query; front ends only
/// ask whether another bounded page is available.
#[derive(Debug, Clone)]
pub struct RestPagination {
    pub page: u8,
    pub has_next: bool,
    pub capped: bool,
    pub filter: RemoteFilter,
    pub requested: Vec<String>,
    pub notifications_truncated: bool,
    pub details_truncated: bool,
}

/// Later pages of a paged comparison, why paging stopped if it did, and how
/// the reader knows they describe one revision.
pub type ReaderPages = (Vec<ManifestFile>, Option<Stopped>, Evidence);

pub trait Provider: Send + Sync {
    /// Product name for user-facing copy, independent of host or loaded rows.
    fn display_name(&self) -> &'static str;

    fn noun(&self) -> RequestNoun {
        RequestNoun::Pull
    }

    fn capabilities(&self) -> Capabilities;

    /// Select at most this many watches and snoozes before advancing the
    /// rotation, so a provider's smaller batch never skips the same IDs.
    fn max_tracked_per_refresh(&self) -> usize {
        50
    }

    /// `cached` allows the CLI's existing ten-minute `gh api user` cache.
    /// A remembered login remains the session's responsibility.
    fn viewer_login(&self, cached: bool) -> Result<String, GhError>;
    fn discover_repos(&self) -> Result<RepoDiscovery, GhError>;

    /// Whether `error` means the provider gave up on a board request even at
    /// the last step of its ladder, so the view keeps that step for its next
    /// refresh rather than starting full again. GitHub's time limit by
    /// default; a provider whose own refusal looks different says so.
    fn gave_up(&self, error: &GhError) -> bool {
        error.is_query_timeout()
    }

    /// Whether `error` is the provider's server refusing a request because
    /// it does not know a field, argument or type the request names: a
    /// server older than the request needs, where asking again cannot help.
    /// Never for GitHub, whose schema the requests are written against.
    fn too_old_for(&self, _error: &GhError) -> bool {
        false
    }

    /// Whether the diff reader can open this provider's requests. Only a
    /// provider that says so is offered Read changes.
    fn reads_changes(&self) -> bool {
        false
    }

    /// Whether Details and the overview can read a request's description
    /// on demand: GitHub's, whose answer [`description::query`] reads. A
    /// provider with its own read says so with it; off for the rest.
    fn reads_descriptions(&self) -> bool {
        self.display_name() == GITHUB_NAME
    }

    /// One request's description, for Details and the overview: one bounded
    /// read, sent only for the request someone is looking at.
    fn description(&self, repo: &str, number: u64) -> Result<Description, GhError> {
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            self.reader_graphql(query, vars, description::MAX_DESCRIPTION_RESPONSE_BYTES)
        };
        description::fetch(&graphql, repo, number)
    }

    /// One page of a request's conversation, for the overview that is open:
    /// the newest, or the one before a cursor a page gave. The default is
    /// GitHub's query through [`Provider::reader_graphql`].
    fn conversation(
        &self,
        repo: &str,
        number: u64,
        before: Option<&str>,
    ) -> Result<conversation::Page, GhError> {
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            self.reader_graphql(query, vars, conversation::MAX_RESPONSE_BYTES)
        };
        conversation::fetch(&graphql, repo, number, before)
    }

    /// One upload of a request's own project through the board's sign-in,
    /// at most `max_bytes` of it (`Ok(None)` when it is larger), for a
    /// provider whose private uploads only its API gives. Asked only after
    /// the upload's own address was refused.
    fn upload(
        &self,
        _upload: &crate::reader::media::elsewhere::Upload,
        _max_bytes: usize,
        _within: std::time::Duration,
    ) -> Result<Option<Vec<u8>>, GhError> {
        Err(GhError::Parse("this provider cannot read uploads".into()))
    }

    /// Whether Open PR… can name one of this provider's requests by a link
    /// or a reference. The sheet reads the existing provider's links only.
    fn opens_links(&self) -> bool {
        self.reads_changes()
    }

    /// What Open PR… reads `input` as on `host`; `here` is what a bare
    /// number means. The default is GitHub's links and `owner/repo#123`.
    fn open_reference(
        &self,
        input: &str,
        host: &str,
        here: Option<&str>,
    ) -> Result<crate::reader::open::PullRef, crate::reader::open::Refusal> {
        crate::reader::open::parse(input, host, here)
    }

    /// The sentence under Open PR…'s field for `refusal` of `input`.
    fn open_refusal(
        &self,
        input: &str,
        here: Option<&str>,
        refusal: &crate::reader::open::Refusal,
    ) -> Option<String> {
        let _ = (input, here);
        refusal.sentence_for(self.noun())
    }

    /// Whether the reader may seed its Viewed checkboxes from marks the
    /// viewer made on the provider's own site. A provider without such marks
    /// is never asked, so a refusal is never reported for it.
    fn reads_viewed_marks(&self) -> bool {
        false
    }

    /// The reader's one read: GET `path` asking for `accept`, keeping at most
    /// `max_bytes`. Never called during a board refresh.
    fn get_text(
        &self,
        _path: &str,
        _query: &[(&str, &str)],
        _accept: &str,
        _max_bytes: usize,
    ) -> Result<crate::github::TextBody, GhError> {
        Err(GhError::Parse("this provider cannot read changes".into()))
    }

    /// The reader's review request: one GraphQL call, never part of a board
    /// refresh, keeping at most `max_bytes` of the answer (`Ok(None)` when it
    /// was longer). Only a provider that reads changes answers it.
    fn reader_graphql(
        &self,
        _query: &str,
        _variables: &[(&str, &str)],
        _max_bytes: usize,
    ) -> Result<Option<serde_json::Value>, GhError> {
        Err(GhError::Parse("this provider cannot read reviews".into()))
    }

    /// The reader's identity read: the request and its current revision.
    /// The default is GitHub's own read through [`Provider::get_text`].
    fn reader_identity(&self, repo: &str, number: u64) -> Result<PullIdentity, ReaderError> {
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            self.get_text(path, query, accept, max)
        };
        diff::fetch_identity(&get, repo, number)
    }

    /// The reader's first open: one whole diff, or the paged files list.
    /// `known` is an identity read moments ago for the same request, used
    /// instead of a second read. The default is GitHub's comparison through
    /// [`Provider::get_text`], request for request.
    fn reader_comparison(
        &self,
        repo: &str,
        number: u64,
        known: Option<PullIdentity>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Fetched, ReaderError> {
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            self.get_text(path, query, accept, max)
        };
        match known {
            Some(pull) if pull.repo == repo && pull.number == number => {
                diff::fetch_comparison_from(&get, pull, cancelled)
            }
            _ => diff::fetch_comparison(&get, repo, number, cancelled),
        }
    }

    /// Try again after a failed page: the pages from `page` on, and how the
    /// reader knows they describe `pull`'s revision.
    fn reader_more(
        &self,
        pull: &PullIdentity,
        page: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ReaderPages, ReaderError> {
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            self.get_text(path, query, accept, max)
        };
        diff::fetch_more(&get, pull, page, cancelled)
    }

    /// One page of the request's review threads; `after` continues from the
    /// previous page. `web_url` is the request's own page, for providers
    /// whose comments carry no link of their own. The default is GitHub's
    /// review-thread query through [`Provider::reader_graphql`].
    fn reader_threads(
        &self,
        repo: &str,
        number: u64,
        web_url: &str,
        after: Option<&str>,
    ) -> Result<ThreadPage, ReaderError> {
        let _ = web_url;
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            self.reader_graphql(query, vars, MAX_REVIEW_RESPONSE_BYTES)
        };
        review_threads::fetch_threads(&graphql, repo, number, after)
    }

    /// The next replies of one thread after `after`.
    fn reader_replies(&self, thread_id: &str, after: &str) -> Result<ReplyPage, ReaderError> {
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            self.reader_graphql(query, vars, MAX_REVIEW_RESPONSE_BYTES)
        };
        review_threads::fetch_replies(&graphql, thread_id, after)
    }

    /// Whether the reader can put back the unchanged lines around a file's
    /// changes: GitHub's, read through [`Provider::reader_file`]. Off for
    /// every other provider until it has a read of its own.
    fn reads_file_lines(&self) -> bool {
        self.display_name() == GITHUB_NAME && self.reads_changes()
    }

    /// One file's text at `pull`'s head commit, at most `max_bytes`: one
    /// read, sent only when someone asks for more of that file's lines.
    /// The default is GitHub's contents read through [`Provider::get_text`].
    fn reader_file(
        &self,
        pull: &PullIdentity,
        path: &str,
        max_bytes: usize,
    ) -> Result<String, ReaderError> {
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            self.get_text(path, query, accept, max)
        };
        diff::fetch_file(&get, pull, path, max_bytes)
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_view(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
    ) -> Result<BoardFetch, GhError>;

    /// A window's complete fetch. Each provider owns its paging and retry
    /// policy; this seam must not introduce extra GitHub requests.
    #[allow(clippy::too_many_arguments)]
    fn fetch_view_with_progress(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<BoardFetch, GhError>;

    /// First desktop load of All open, with no saved board to display.
    #[allow(clippy::too_many_arguments)]
    fn fetch_cold_all_open(
        &self,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<BoardFetch, GhError> {
        self.fetch_view_with_progress(
            Mode::AllOpen,
            scope,
            me,
            cfg,
            filter,
            tracked,
            pages,
            progress,
        )
    }

    fn fetch_more(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        current: &BoardFetch,
    ) -> Result<BoardFetch, GhError>;

    fn fetch_tracked(
        &self,
        ids: &[String],
        me: &str,
        cfg: &BoardConfig,
    ) -> Result<TrackedFetch, GhError>;
    fn fetch_tracked_status(&self, ids: &[String]) -> Result<TrackedFetch, GhError>;
    fn resolve_pr(&self, repo: &str, number: u64) -> Result<String, GhError>;
    fn fetch_report(
        &self,
        scope: &BoardScope,
        me: &str,
        since: DateTime<Utc>,
    ) -> Result<ReportFetch, GhError>;
}
