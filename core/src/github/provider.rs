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
        board::fetch_cold_all_open(
            self.transport.as_ref(),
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
    use crate::github::diff;
    use crate::github::review_threads;
    use crate::github::TextBody;
    use crate::reader::admission::MAX_REVIEW_RESPONSE_BYTES;
    use crate::reader::comparison::PullIdentity;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Logs every reader request as text and answers from a script.
    #[derive(Default)]
    struct Recorder {
        log: Mutex<Vec<String>>,
        texts: Mutex<VecDeque<Result<TextBody, GhError>>>,
    }

    impl Recorder {
        fn scripted(texts: Vec<Result<TextBody, GhError>>) -> Arc<Self> {
            Arc::new(Self {
                log: Mutex::default(),
                texts: Mutex::new(texts.into()),
            })
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.log.lock().unwrap())
        }
    }

    impl RestTransport for Recorder {
        fn rest_get(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
            unreachable!("the reader reads text")
        }
        fn get_text(
            &self,
            path: &str,
            query: &[(&str, &str)],
            accept: &str,
            max_bytes: usize,
        ) -> Result<TextBody, GhError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("GET {path} {query:?} {accept} {max_bytes}"));
            let next = self.texts.lock().unwrap().pop_front();
            next.unwrap_or_else(|| Err(GhError::Network("unscripted".into())))
        }
    }

    impl GithubTransport for Recorder {
        fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
            unreachable!("the reader's GraphQL is bounded")
        }
        fn graphql_bounded(
            &self,
            query: &str,
            variables: &[(&str, &str)],
            max_bytes: usize,
        ) -> Result<Option<serde_json::Value>, GhError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("GQL {query} {variables:?} {max_bytes}"));
            Ok(Some(serde_json::json!({"data": {
                "repository": {"pullRequest": {"headRefOid": "b".repeat(40),
                    "reviewThreads": {"totalCount": 0, "pageInfo": {"hasNextPage": false}, "nodes": []}}},
                "node": {"comments": {"pageInfo": {"hasNextPage": false}, "nodes": []}}
            }})))
        }
    }

    fn pull_json(changed_files: u64) -> Result<TextBody, GhError> {
        Ok(TextBody::Complete(
            serde_json::json!({
                "number": 5, "node_id": "PR_5", "title": "t", "html_url": "https://github.com/o/r/pull/5",
                "state": "open", "merged_at": null, "changed_files": changed_files,
                "user": {"login": "a"},
                "base": {"ref": "main", "sha": "a".repeat(40)},
                "head": {"ref": "topic", "sha": "b".repeat(40)},
            })
            .to_string(),
        ))
    }

    fn page(files: usize) -> Result<TextBody, GhError> {
        let list: Vec<_> = (0..files)
            .map(|i| {
                serde_json::json!({"filename": format!("f{i:04}"), "status": "modified",
                "additions": 1, "deletions": 0, "patch": "@@ -1 +1,2 @@\n a\n+b"})
            })
            .collect();
        Ok(TextBody::Complete(
            serde_json::Value::from(list).to_string(),
        ))
    }

    fn whole() -> Result<TextBody, GhError> {
        Ok(TextBody::Complete(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n a\n+b\n".into(),
        ))
    }

    /// Every script the reader can meet: a whole diff, a refused whole diff
    /// read in pages (two pages, then a third that fails), Try again, Open
    /// PR…'s identity, and the review and reply reads.
    fn scripts() -> Vec<Vec<Result<TextBody, GhError>>> {
        let refused = || {
            Err(GhError::Http {
                status: 406,
                message: "too many files".into(),
            })
        };
        vec![
            vec![pull_json(3), whole()],
            vec![
                pull_json(250),
                refused(),
                page(100),
                page(100),
                Err(GhError::Network("down".into())),
                pull_json(250),
            ],
            vec![page(30), pull_json(250)],
            vec![pull_json(3)],
        ]
    }

    /// The reader's requests before the seam: the same functions the app
    /// called with `get_text` and `reader_graphql` (a0859f0).
    fn before(provider: &GithubProvider, step: usize, pull: &PullIdentity) {
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            provider.get_text(path, query, accept, max)
        };
        let graphql = |query: &str, vars: &[(&str, &str)]| {
            provider.reader_graphql(query, vars, MAX_REVIEW_RESPONSE_BYTES)
        };
        let never = || false;
        match step {
            0 | 1 => drop(diff::fetch_comparison(&get, "o/r", 5, &never)),
            2 => drop(diff::fetch_more(&get, pull, 3, &never)),
            _ => {
                drop(diff::fetch_identity(&get, "o/r", 5));
                drop(review_threads::fetch_threads(&graphql, "o/r", 5, None));
                drop(review_threads::fetch_threads(
                    &graphql,
                    "o/r",
                    5,
                    Some("c1"),
                ));
                drop(review_threads::fetch_replies(&graphql, "T_1", "c2"));
            }
        }
    }

    fn after(provider: &GithubProvider, step: usize, pull: &PullIdentity) {
        let never = || false;
        match step {
            0 | 1 => drop(provider.reader_comparison("o/r", 5, None, &never)),
            2 => drop(provider.reader_more(pull, 3, &never)),
            _ => {
                drop(provider.reader_identity("o/r", 5));
                let url = "https://github.com/o/r/pull/5";
                drop(provider.reader_threads("o/r", 5, url, None));
                drop(provider.reader_threads("o/r", 5, url, Some("c1")));
                drop(provider.reader_replies("T_1", "c2"));
            }
        }
    }

    /// GitHub's reader requests are unchanged by the provider seam: each
    /// script sends the same requests, in the same order, with the same
    /// paths, queries, Accept headers and byte ceilings, through the
    /// provider methods as through the direct calls the app made before.
    #[test]
    fn github_reader_requests_are_unchanged_by_the_provider_seam() {
        let pull = diff::fetch_identity(
            &|_: &str, _: &[(&str, &str)], _: &str, _: usize| pull_json(250),
            "o/r",
            5,
        )
        .unwrap();
        for (step, script) in scripts().into_iter().enumerate() {
            let old = Recorder::scripted(script.clone());
            before(
                &GithubProvider::new(old.clone(), Some(old.clone())),
                step,
                &pull,
            );
            let new = Recorder::scripted(script);
            after(
                &GithubProvider::new(new.clone(), Some(new.clone())),
                step,
                &pull,
            );
            let (old, new) = (old.take(), new.take());
            assert!(!old.is_empty());
            assert_eq!(old, new, "script {step}");
        }
        // And what those requests are, spelled out.
        let rec = Recorder::scripted(scripts().remove(1));
        let provider = GithubProvider::new(rec.clone(), Some(rec.clone()));
        let fetched = provider
            .reader_comparison("o/r", 5, None, &|| false)
            .unwrap();
        assert!(matches!(fetched, diff::Fetched::Manifest { .. }));
        let json = "application/vnd.github+json";
        assert_eq!(
            rec.take(),
            [
                format!("GET repos/o/r/pulls/5 [] {json} 1048576"),
                format!(
                    "GET repos/o/r/compare/{}...{} [] application/vnd.github.diff 33554432",
                    "a".repeat(40),
                    "b".repeat(40)
                ),
                format!("GET repos/o/r/pulls/5/files [(\"per_page\", \"100\"), (\"page\", \"1\")] {json} 33554432"),
                format!("GET repos/o/r/pulls/5/files [(\"per_page\", \"100\"), (\"page\", \"2\")] {json} 33554432"),
                format!("GET repos/o/r/pulls/5/files [(\"per_page\", \"100\"), (\"page\", \"3\")] {json} 33554432"),
                format!("GET repos/o/r/pulls/5 [] {json} 1048576"),
            ]
        );
        let rec = Recorder::scripted(Vec::new());
        let provider = GithubProvider::new(rec.clone(), Some(rec.clone()));
        provider
            .reader_threads("o/r", 5, "https://github.com/o/r/pull/5", Some("c1"))
            .unwrap();
        assert_eq!(
            rec.take(),
            [format!(
                "GQL {} [(\"owner\", \"o\"), (\"name\", \"r\"), (\"after\", \"c1\")] 4194304",
                review_threads::threads_query(5, true)
            )]
        );
    }

    /// The reader seeds Viewed from GitHub's own marks only where it can
    /// read changes at all (1166).
    #[test]
    fn github_offers_its_viewed_marks_wherever_it_reads_changes() {
        let provider = GithubProvider::for_cli("github.com");
        assert!(provider.reads_changes());
        assert!(provider.reads_viewed_marks());
    }
}
