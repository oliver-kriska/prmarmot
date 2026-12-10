//! GitHub's existing operations behind the semantic provider boundary.
//! Query construction, request order, retry and pagination stay unchanged.

use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::gh_cli::{self, GhCliTransport, RepoDiscovery};
use super::{GhError, GithubTransport, RestTransport};
use crate::board::{
    self, BoardConfig, BoardFetch, BoardScope, FetchProgress, Mode, Tracked, TrackedFetch,
};
use crate::provider::{Capabilities, Provider};
use crate::report::{self, ReportFetch};
use crate::search::RemoteFilter;

pub struct GithubProvider {
    transport: Arc<dyn GithubTransport>,
    rest: Option<Arc<dyn RestTransport>>,
    cli_host: Option<String>,
}

impl GithubProvider {
    /// Direct HTTP, a foreign bridge, or a scripted test transport. REST is
    /// optional for consumers that do not use repository discovery.
    pub fn new(transport: Arc<dyn GithubTransport>, rest: Option<Arc<dyn RestTransport>>) -> Self {
        Self {
            transport,
            rest,
            cli_host: None,
        }
    }

    /// Preserve the CLI transport's separate REST login/discovery commands.
    pub fn for_cli(host: &str) -> Self {
        Self {
            transport: Arc::new(GhCliTransport::for_host(host)),
            rest: None,
            cli_host: Some(host.to_owned()),
        }
    }
}

impl Provider for GithubProvider {
    fn display_name(&self) -> &'static str {
        crate::provider::GITHUB_NAME
    }

    fn reads_changes(&self) -> bool {
        self.cli_host.is_some() || self.rest.is_some()
    }

    fn reads_viewed_marks(&self) -> bool {
        self.reads_changes()
    }

    fn reader_graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<Option<serde_json::Value>, GhError> {
        let cap = max_bytes.min(crate::reader::admission::MAX_REVIEW_RESPONSE_BYTES);
        self.transport.graphql_bounded(query, variables, cap)
    }

    fn get_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<super::TextBody, GhError> {
        if let Some(host) = &self.cli_host {
            return gh_cli::api_text(host, path, query, accept, max_bytes);
        }
        match &self.rest {
            Some(rest) => rest.get_text(path, query, accept, max_bytes),
            None => Err(GhError::Parse(
                "reading changes needs a REST transport".into(),
            )),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::GITHUB
    }

    fn viewer_login(&self, cached: bool) -> Result<String, GhError> {
        match &self.cli_host {
            Some(host) if cached => gh_cli::current_login_cached(host),
            Some(host) => gh_cli::current_login(host),
            None => super::viewer_login(self.transport.as_ref()),
        }
    }

    fn discover_repos(&self) -> Result<RepoDiscovery, GhError> {
        if let Some(host) = &self.cli_host {
            return gh_cli::list_repos(host);
        }
        let rest = self
            .rest
            .as_ref()
            .ok_or_else(|| GhError::Parse("repository discovery needs a REST transport".into()))?;
        gh_cli::discover_repos_with(|page| {
            rest.rest_get(
                "user/repos",
                &[
                    ("affiliation", "owner,collaborator,organization_member"),
                    ("per_page", "100"),
                    ("sort", "pushed"),
                    ("page", &page.to_string()),
                ],
            )
        })
    }

    fn fetch_view(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        pages: crate::board::PageSize,
    ) -> Result<BoardFetch, GhError> {
        board::fetch_view(
            self.transport.as_ref(),
            mode,
            scope,
            me,
            cfg,
            filter,
            tracked,
            pages,
        )
    }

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
    ) -> Result<BoardFetch, GhError> {
        board::fetch_view_with_progress(
            self.transport.as_ref(),
            mode,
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
    ) -> Result<BoardFetch, GhError> {
        board::fetch_more_board_scoped(self.transport.as_ref(), mode, scope, me, cfg, current)
    }

    fn fetch_tracked(
        &self,
        ids: &[String],
        me: &str,
        cfg: &BoardConfig,
    ) -> Result<TrackedFetch, GhError> {
        board::fetch_tracked(self.transport.as_ref(), ids, me, cfg)
    }

    fn fetch_tracked_status(&self, ids: &[String]) -> Result<TrackedFetch, GhError> {
        board::fetch_tracked_status(self.transport.as_ref(), ids)
    }

    fn resolve_pr(&self, repo: &str, number: u64) -> Result<String, GhError> {
        board::resolve_pull_request_id(self.transport.as_ref(), repo, number)
    }

    fn fetch_report(
        &self,
        scope: &BoardScope,
        me: &str,
        since: DateTime<Utc>,
    ) -> Result<ReportFetch, GhError> {
        report::fetch_report(self.transport.as_ref(), scope, me, since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reader seeds Viewed from GitHub's own marks only where it can
    /// read changes at all (1166).
    #[test]
    fn github_offers_its_viewed_marks_wherever_it_reads_changes() {
        let provider = GithubProvider::for_cli("github.com");
        assert!(provider.reads_changes());
        assert!(provider.reads_viewed_marks());
    }
}
