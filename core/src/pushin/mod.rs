//! Experimental Pushin adapter, written from the published 2026-11-21 API and
//! corrected by a live run against an account the same day: `head.sha` is
//! null (CI is read by branch), rate-limit headers arrive on every success,
//! and `Link` URLs name `pushin.eu/api/v1` (only their `rel` is read). See
//! `scripts/pushin-mock.md` for the development-only server.

#[cfg(feature = "http")]
pub mod http;
mod model;
mod report;

#[cfg(feature = "providers")]
pub use report::review_cap_note;
pub use report::MAX_REPORT_REVIEW_READS;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

use crate::board::{
    BoardConfig, BoardFetch, BoardPagination, BoardScope, FetchProgress, Mode, Tracked,
    TrackedFetch, TrackedPr, TrackedPrStatus,
};
use crate::github::gh_cli::RepoDiscovery;
use crate::github::rate_limit::{RateLimitInfo, RATE_LIMIT_RESERVE};
use crate::github::{GhError, RestResponse, RestTransport};
use crate::provider::{Capabilities, Provider, RestPagination};
use crate::report::ReportFetch;
use crate::search::RemoteFilter;
use model::{Comment, Details, PullRequest, Review, Status};

// Every step that saves a token names `--host` with the host the run or the
// app used (its port included), so the token lands under the key that host
// is read from, whatever the other environment's PRMARMOT_HOST says.

/// The sign-in screen's sentence when no Pushin token is set or saved for
/// `host`. `auth login --with-token` reads standard input and never prompts.
#[cfg(feature = "providers")]
pub fn sign_in_no_token(host: &str) -> String {
    format!(
        "Pass your Pushin token to prmarmot-cli auth login --with-token --host {host} on \
         standard input, then choose Retry. Or launch PR Marmot with PRMARMOT_PUSHIN_TOKEN set."
    )
}

/// The sign-in screen's sentence when `host` refused (401) a token whose
/// origin the sign-in did not note: the token there is replaced, not
/// supplied. Retry reads a newly saved token, but the variable is read from
/// the app's own environment at launch, so a changed value needs a relaunch.
#[cfg(feature = "providers")]
pub fn sign_in_token_rejected(host: &str) -> String {
    format!(
        "Pushin rejected your token (HTTP 401). If PRMARMOT_PUSHIN_TOKEN is set, relaunch PR \
         Marmot with the new value. Otherwise, pass a new token to prmarmot-cli auth login \
         --with-token --host {host} on standard input, then choose Retry."
    )
}

/// The sign-in screen's sentence when `host` refused (401) the token from
/// `PRMARMOT_PUSHIN_TOKEN`. The app reads that variable once, at launch, so
/// Retry cannot pick up a new one: no Retry step.
#[cfg(feature = "providers")]
pub fn sign_in_environment_token_rejected(host: &str) -> String {
    format!(
        "{host} rejected the token in PRMARMOT_PUSHIN_TOKEN. Relaunch PR Marmot with that \
         variable set to a new Pushin token for {host}."
    )
}

/// The sign-in screen's sentence when `host` refused (401) the token PR
/// Marmot saved for it. Retry reads the saved token again.
#[cfg(feature = "providers")]
pub fn sign_in_saved_token_rejected(host: &str) -> String {
    format!(
        "{host} rejected your saved Pushin token. Pass a new token to prmarmot-cli auth login \
         --with-token --host {host} on standard input, then choose Retry."
    )
}

/// The command-line tool's line when no Pushin token is set or saved for
/// `host`. The variable is read for whichever host a run names.
#[cfg(feature = "providers")]
pub fn terminal_no_token(host: &str) -> String {
    format!(
        "No Pushin token found for {host}. Set PRMARMOT_PUSHIN_TOKEN to a token for {host}, or \
         pass one to `prmarmot-cli auth login --with-token --host {host}` on standard input."
    )
}

/// The command-line tool's line for `auth login` without `--with-token`.
#[cfg(feature = "providers")]
pub fn terminal_no_device_flow(host: &str) -> String {
    format!(
        "Pushin doesn't support device sign-in. Pass a Pushin token to `prmarmot-cli auth login \
         --with-token --host {host}` on standard input."
    )
}

pub const PAGE_SIZE: usize = 30;
pub const MAX_BOARD_PAGES: u8 = 3;
pub const MAX_DETAIL_PAGES: usize = 2;
pub const MAX_NOTIFICATION_PAGES: usize = 3;
pub const MAX_DISCOVERY_PAGES: usize = 10;
pub const MAX_REPOSITORIES: usize = 1000;
pub const MAX_TRACKED: usize = 20;
pub const MAX_REQUESTS: usize = 300;
// Holds two full 90-row boards (two entries per PR) under the entry limit.
pub const MAX_CACHE_ENTRIES: usize = 384;
/// Bound retained JSON payload as well as entry count. Response size is
/// bounded separately by the HTTP transport.
pub const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// The spec says new visible comments, replies and submitted reviews advance
/// updated_at; comment edits do not. Live, a reply did and a workflow result
/// did not; thread resolution is untested. Revalidate after three provider
/// reads even when keys match. CI is never cached.
pub const CACHE_FETCHES: u64 = 3;
const MAX_ROW_REQUESTS: usize = MAX_DETAIL_PAGES * 2 + 1;

#[derive(Clone, Serialize)]
enum Cached {
    Reviews(Vec<Review>, bool),
    Comments(Vec<Comment>, bool),
}

struct CacheEntry {
    key: String,
    version: String,
    fetched: u64,
    bytes: usize,
    data: Cached,
}

#[derive(Default)]
struct State {
    generation: u64,
    requests: usize,
    rate: Option<RateLimitInfo>,
    cache: VecDeque<CacheEntry>,
}

impl State {
    fn cached(&self, key: &str, version: &str) -> Option<Cached> {
        self.cache
            .iter()
            .find(|entry| {
                entry.key == key
                    && entry.version == version
                    && self.generation.saturating_sub(entry.fetched) < CACHE_FETCHES
            })
            .map(|entry| entry.data.clone())
    }

    fn remember(&mut self, key: String, version: String, data: Cached) {
        self.cache.retain(|entry| entry.key != key);
        let bytes = serde_json::to_vec(&data)
            .expect("cache data is serializable")
            .len()
            + key.len()
            + version.len();
        if bytes > MAX_CACHE_BYTES {
            return;
        }
        let mut retained: usize = self.cache.iter().map(|entry| entry.bytes).sum();
        while self.cache.len() >= MAX_CACHE_ENTRIES || retained + bytes > MAX_CACHE_BYTES {
            retained -= self.cache.front().expect("nonempty cache").bytes;
            self.cache.pop_front();
        }
        self.cache.push_back(CacheEntry {
            key,
            version,
            fetched: self.generation,
            bytes,
            data,
        });
    }
}

pub struct PushinProvider {
    transport: Arc<dyn RestTransport>,
    // Serialize reads from a shared account to avoid duplicate cache misses
    // and budget races. No timers or runtime; callers own scheduling.
    state: Mutex<State>,
}

impl PushinProvider {
    pub fn new(transport: Arc<dyn RestTransport>) -> Self {
        Self {
            transport,
            state: Mutex::new(State::default()),
        }
    }

    fn begin(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.generation = state.generation.saturating_add(1);
        state.requests = 0;
        // The caller applies the last budget's clamped pause. One new request
        // after that pause must be allowed to learn the reset budget.
        state.rate = None;
        state
    }

    fn get(
        &self,
        state: &mut State,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<RestResponse, GhError> {
        if state.requests >= MAX_REQUESTS {
            return Err(unsupported("Pushin fetch request limit reached"));
        }
        if let Some(rate) = &state.rate {
            if rate.remaining <= RATE_LIMIT_RESERVE {
                return Err(GhError::ProviderRateLimited {
                    provider: "Pushin",
                    reset_epoch: rate.reset_epoch(),
                    retry_after_secs: None,
                });
            }
        }
        state.requests += 1;
        let response = self.transport.rest_get_response(path, query)?;
        let number = |name: &str| response.header(name).and_then(|v| v.parse::<u32>().ok());
        if let (Some(limit), Some(remaining)) =
            (number("x-ratelimit-limit"), number("x-ratelimit-remaining"))
        {
            let reset = response
                .header("x-ratelimit-reset")
                .and_then(|v| v.parse::<i64>().ok())
                .and_then(|epoch| DateTime::from_timestamp(epoch, 0));
            state.rate = Some(RateLimitInfo {
                request_window: None,
                limit,
                remaining,
                cost: state.requests as u32,
                reset_at: reset.map(|time| time.to_rfc3339()).unwrap_or_default(),
            });
        }
        Ok(response)
    }

    fn list<T: DeserializeOwned>(
        &self,
        state: &mut State,
        path: &str,
        query: &[(&str, &str)],
        max_pages: usize,
    ) -> Result<(Vec<T>, bool), GhError> {
        let mut out = Vec::new();
        for page in 1..=max_pages {
            let page_text = page.to_string();
            let mut params = query.to_vec();
            params.extend([("page", page_text.as_str()), ("per_page", "100")]);
            let response = self.get(state, path, &params)?;
            let mut items: Vec<T> = decode(response.body.clone())?;
            let oversized = items.len() > 100;
            items.truncate(100);
            let empty = items.is_empty();
            out.extend(items);
            if oversized || (has_next(&response) && empty) {
                return Ok((out, true));
            }
            if !has_next(&response) {
                return Ok((out, false));
            }
        }
        Ok((out, true))
    }

    fn details(&self, state: &mut State, repo: &str, pr: &PullRequest) -> Result<Details, GhError> {
        let path = format!("repos/{repo}/pulls/{}", pr.number);
        let reviews_key = format!("{path}/reviews");
        let (reviews, reviews_capped) = match state.cached(&reviews_key, &pr.updated_at) {
            Some(Cached::Reviews(items, capped)) => (items, capped),
            _ => {
                let (items, capped) = self.list(state, &reviews_key, &[], MAX_DETAIL_PAGES)?;
                state.remember(
                    reviews_key,
                    pr.updated_at.clone(),
                    Cached::Reviews(items.clone(), capped),
                );
                (items, capped)
            }
        };
        let comments_key = format!("{path}/comments");
        let (comments, comments_capped) = match state.cached(&comments_key, &pr.updated_at) {
            Some(Cached::Comments(items, capped)) => (items, capped),
            _ => {
                let (items, capped) = self.list(state, &comments_key, &[], MAX_DETAIL_PAGES)?;
                state.remember(
                    comments_key,
                    pr.updated_at.clone(),
                    Cached::Comments(items.clone(), capped),
                );
                (items, capped)
            }
        };
        // A rerun can replace a terminal status without changing either the
        // commit or updated_at. Ask every read, by branch when SHA is absent.
        let head = pr
            .head
            .sha
            .as_deref()
            .filter(|sha| valid_segment(sha))
            .map(str::to_owned)
            .or_else(|| pr.head.name.as_deref().and_then(ref_segment));
        let status = match head {
            Some(head) => self.status(state, &format!("repos/{repo}/commits/{head}/status"))?,
            None => None,
        };
        Ok(Details {
            reviews,
            reviews_capped,
            comments,
            comments_capped,
            status,
        })
    }

    /// A missing commit or branch (deleted head, 404) or a token without
    /// the status permission (the spec's 403) is "no CI" on that row, not a
    /// failed board. A spent budget arrives as a rate error, not 403.
    fn status(&self, state: &mut State, path: &str) -> Result<Option<Status>, GhError> {
        let response = match self.get(state, path, &[("per_page", "100")]) {
            Err(GhError::Http {
                status: 403 | 404, ..
            }) => return Ok(None),
            result => result?,
        };
        let mut status: Status = decode(response.body)?;
        status.statuses.truncate(100);
        Ok(Some(status))
    }

    fn notifications(&self, state: &mut State, repo: &str) -> Result<(Vec<String>, bool), GhError> {
        let (items, capped) = self.list::<Value>(
            state,
            "notifications",
            &[("all", "true")],
            MAX_NOTIFICATION_PAGES,
        )?;
        let ids = items
            .iter()
            .filter(|n| {
                n["reason"] == "review_requested"
                    && n["subject"]["type"] == "PullRequest"
                    && n["repository"]["full_name"] == repo
            })
            .filter_map(|n| {
                // Parse just the identity; never follow a notification URL.
                let url = n["subject"]["url"].as_str()?;
                let suffix = format!("/repos/{repo}/pulls/");
                let (_, number) = url.rsplit_once(&suffix)?;
                let number = number.parse::<u64>().ok()?;
                (number > 0).then(|| format!("pushin:{repo}#{number}"))
            })
            .collect();
        Ok((ids, capped))
    }

    #[allow(clippy::too_many_arguments)]
    fn page(
        &self,
        state: &mut State,
        mode: Mode,
        repo: &str,
        me: &str,
        cfg: &BoardConfig,
        mut cursor: RestPagination,
    ) -> Result<BoardFetch, GhError> {
        let page = cursor.page.to_string();
        let labels = cursor.filter.labels().join(",");
        let mut query = vec![
            ("state", "open"),
            ("sort", "updated"),
            ("direction", "desc"),
            ("page", page.as_str()),
            ("per_page", "30"),
        ];
        if mode == Mode::Authored {
            query.push(("creator", me));
        }
        if !labels.is_empty() {
            query.push(("labels", &labels));
        }
        if mode != Mode::Authored && cursor.filter.authors().len() == 1 {
            query.push(("creator", cursor.filter.authors()[0].as_str()));
        }
        let response = self.get(state, &format!("repos/{repo}/pulls"), &query)?;
        let prs: Vec<PullRequest> = decode(response.body.clone())?;
        cursor.has_next = has_next(&response);
        cursor.capped = prs.len() > PAGE_SIZE
            || (cursor.has_next && (cursor.page >= MAX_BOARD_PAGES || prs.is_empty()));
        let mut rows = Vec::new();
        let mut incomplete = cursor.notifications_truncated || cursor.details_truncated;
        for pr in prs.into_iter().take(PAGE_SIZE) {
            if pr.state != "open" || pr.merged {
                continue;
            }
            if mode == Mode::Authored && pr.user.as_ref().is_none_or(|u| u.login != me) {
                continue;
            }
            if mode == Mode::Review && (pr.draft || pr.user.as_ref().is_some_and(|u| u.login == me))
            {
                continue;
            }
            if !cursor.filter.authors().is_empty()
                && !cursor.filter.authors().iter().any(|author| {
                    pr.user
                        .as_ref()
                        .is_some_and(|u| u.login.eq_ignore_ascii_case(author))
                })
            {
                continue;
            }
            if state.requests + MAX_ROW_REQUESTS > MAX_REQUESTS {
                cursor.capped = true;
                incomplete = true;
                break;
            }
            let details = self.details(state, repo, &pr)?;
            cursor.details_truncated |= details.incomplete();
            incomplete |= cursor.details_truncated;
            let notified = cursor
                .requested
                .contains(&format!("pushin:{repo}#{}", pr.number));
            // Availability is only known from a complete review window.
            if mode == Mode::Review
                && !notified
                && (details.reviews_capped || details.reviews.iter().any(|r| r.state.is_standing()))
            {
                continue;
            }
            let row = model::row(&pr, &details, repo, me, mode, cfg, notified);
            cursor.details_truncated |= row.unresolved_capped;
            incomplete |= cursor.details_truncated;
            if !rows
                .iter()
                .any(|old: &crate::board::BoardRow| old.id == row.id)
            {
                rows.push(row);
            }
        }
        Ok(BoardFetch {
            rows,
            rate: state.rate.clone(),
            truncated: incomplete || cursor.has_next || cursor.capped,
            pagination: BoardPagination::from_rest(cursor),
            tracked: Vec::new(),
            access: Default::default(),
            total: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        mut progress: Option<&mut dyn FnMut(FetchProgress)>,
    ) -> Result<BoardFetch, GhError> {
        let repo = repository(scope)?;
        let mut state = self.begin();
        let (requested, notifications_truncated) = if mode == Mode::Authored {
            (Vec::new(), false)
        } else {
            self.notifications(&mut state, repo)?
        };
        let cursor = RestPagination {
            page: 1,
            has_next: false,
            capped: false,
            filter: filter.clone(),
            requested,
            notifications_truncated,
            details_truncated: false,
        };
        let mut board = self.page(&mut state, mode, repo, me, cfg, cursor)?;
        crate::board::infer_branch_stacks(&mut board.rows);
        while progress.is_some() && board.pagination.can_load_more(mode) {
            if let Some(progress) = progress.as_mut() {
                progress(FetchProgress::Rows(Box::new(board.clone())));
            }
            let mut cursor = board.pagination.rest.clone().expect("Pushin pagination");
            cursor.page += 1;
            let next = self.page(&mut state, mode, repo, me, cfg, cursor)?;
            merge(&mut board, next);
        }
        let ids: Vec<_> = tracked
            .rows
            .iter()
            .map(|id| (id.as_str(), true))
            .chain(tracked.status.iter().map(|id| (id.as_str(), false)))
            .collect();
        board.truncated |= ids.len() > MAX_TRACKED;
        for (id, full) in ids.into_iter().take(MAX_TRACKED) {
            if state.requests + MAX_ROW_REQUESTS + 1 > MAX_REQUESTS {
                board.truncated = true;
                break;
            }
            // One PR whose read or detail read fails is left out of this
            // refresh, and the next one is read: the front end keeps its
            // last state. A missing PR (404) is still "unavailable".
            match self.tracked_one(&mut state, id, me, cfg, full) {
                Ok(tracked) => board.tracked.push(tracked),
                Err(e) if ends_refresh(&e) => return Err(e),
                Err(_) => {}
            }
        }
        board.rate = state.rate.clone();
        Ok(board)
    }

    fn tracked_one(
        &self,
        state: &mut State,
        id: &str,
        me: &str,
        cfg: &BoardConfig,
        full: bool,
    ) -> Result<TrackedPr, GhError> {
        let (repo, number) = parse_id(id)?;
        let response = match self.get(state, &format!("repos/{repo}/pulls/{number}"), &[]) {
            Err(GhError::Http { status: 404, .. }) => {
                return Ok(TrackedPr {
                    pr_id: id.into(),
                    status: TrackedPrStatus::Inaccessible,
                    row: None,
                })
            }
            result => result?,
        };
        let pr: PullRequest = decode(response.body)?;
        let status = if pr.merged {
            TrackedPrStatus::Merged
        } else if pr.state == "open" {
            TrackedPrStatus::Open
        } else {
            TrackedPrStatus::Closed
        };
        let row = if full && status == TrackedPrStatus::Open {
            let details = self.details(state, repo, &pr)?;
            Some(model::row(
                &pr,
                &details,
                repo,
                me,
                Mode::AllOpen,
                cfg,
                false,
            ))
        } else {
            None
        };
        Ok(TrackedPr {
            pr_id: id.into(),
            status,
            row,
        })
    }
}

/// A refused token (401) or a rate limit (429, or 403 with Pushin's limit
/// headers): every later read would meet it too, so it ends a refresh.
fn ends_refresh(error: &GhError) -> bool {
    matches!(
        error,
        GhError::PushinTokenRejected
            | GhError::ProviderRateLimited { .. }
            | GhError::RateLimited { .. }
    )
}

impl Provider for PushinProvider {
    fn display_name(&self) -> &'static str {
        crate::provider::PUSHIN_NAME
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::PUSHIN
    }

    fn max_tracked_per_refresh(&self) -> usize {
        MAX_TRACKED
    }

    fn viewer_login(&self, _cached: bool) -> Result<String, GhError> {
        let mut state = self.begin();
        let user: model::User = decode(self.get(&mut state, "user", &[])?.body)?;
        Ok(user.login)
    }

    fn discover_repos(&self) -> Result<RepoDiscovery, GhError> {
        let mut state = self.begin();
        // Ten repository pages total, not ten for each org. Org listing also
        // has its own ten-page ceiling. Never grow an unbounded repo picker.
        let (owned, mut truncated) =
            self.list::<Value>(&mut state, "user/repos", &[], MAX_DISCOVERY_PAGES)?;
        let used = state.requests;
        let mut repos: Vec<String> = owned.iter().filter_map(repo_name).collect();
        let (orgs, orgs_capped) =
            self.list::<Value>(&mut state, "user/orgs", &[], MAX_DISCOVERY_PAGES)?;
        truncated |= orgs_capped;
        let mut pages_left = MAX_DISCOVERY_PAGES.saturating_sub(used);
        for org in orgs {
            if pages_left == 0 || repos.len() >= MAX_REPOSITORIES {
                truncated = true;
                break;
            }
            let Some(login) = org["login"].as_str().filter(|login| valid_segment(login)) else {
                continue;
            };
            let before = state.requests;
            let (found, capped) =
                self.list::<Value>(&mut state, &format!("orgs/{login}/repos"), &[], pages_left)?;
            pages_left -= state.requests - before;
            truncated |= capped;
            repos.extend(found.iter().filter_map(repo_name));
        }
        repos.sort();
        repos.dedup();
        truncated |= repos.len() > MAX_REPOSITORIES;
        repos.truncate(MAX_REPOSITORIES);
        Ok(RepoDiscovery { repos, truncated })
    }

    fn fetch_view(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        _pages: crate::board::PageSize,
    ) -> Result<BoardFetch, GhError> {
        self.fetch(mode, scope, me, cfg, filter, tracked, None)
    }

    fn fetch_view_with_progress(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        filter: &RemoteFilter,
        tracked: Tracked<'_>,
        _pages: crate::board::PageSize,
        progress: &mut dyn FnMut(FetchProgress),
    ) -> Result<BoardFetch, GhError> {
        self.fetch(mode, scope, me, cfg, filter, tracked, Some(progress))
    }

    fn fetch_more(
        &self,
        mode: Mode,
        scope: &BoardScope,
        me: &str,
        cfg: &BoardConfig,
        current: &BoardFetch,
    ) -> Result<BoardFetch, GhError> {
        if !current.pagination.can_load_more(mode) {
            return Ok(current.clone());
        }
        let repo = repository(scope)?;
        let mut cursor = current
            .pagination
            .rest
            .clone()
            .ok_or_else(|| unsupported("Not a Pushin page"))?;
        cursor.page += 1;
        let mut state = self.begin();
        let next = self.page(&mut state, mode, repo, me, cfg, cursor)?;
        let mut board = current.clone();
        merge(&mut board, next);
        Ok(board)
    }

    fn fetch_tracked(
        &self,
        ids: &[String],
        me: &str,
        cfg: &BoardConfig,
    ) -> Result<TrackedFetch, GhError> {
        if ids.len() > MAX_TRACKED {
            return Err(unsupported(
                "Pushin supports at most 20 tracked PRs per read",
            ));
        }
        let mut state = self.begin();
        let tracked = ids
            .iter()
            .map(|id| self.tracked_one(&mut state, id, me, cfg, true))
            .collect::<Result<_, _>>()?;
        Ok(TrackedFetch {
            tracked,
            rate: state.rate.clone(),
            access: Default::default(),
        })
    }

    fn fetch_tracked_status(&self, ids: &[String]) -> Result<TrackedFetch, GhError> {
        if ids.len() > MAX_TRACKED {
            return Err(unsupported(
                "Pushin supports at most 20 tracked PRs per read",
            ));
        }
        let mut state = self.begin();
        let tracked = ids
            .iter()
            .map(|id| self.tracked_one(&mut state, id, "", &BoardConfig::default(), false))
            .collect::<Result<_, _>>()?;
        Ok(TrackedFetch {
            tracked,
            rate: state.rate.clone(),
            access: Default::default(),
        })
    }

    fn resolve_pr(&self, repo: &str, number: u64) -> Result<String, GhError> {
        if !valid_repo(repo) || number == 0 {
            return Err(unsupported("Invalid Pushin PR reference"));
        }
        Ok(format!("pushin:{repo}#{number}"))
    }

    fn fetch_report(
        &self,
        scope: &BoardScope,
        me: &str,
        since: DateTime<Utc>,
    ) -> Result<ReportFetch, GhError> {
        self.report(scope, me, since)
    }
}

fn merge(current: &mut BoardFetch, next: BoardFetch) {
    // The cursor carries detail gaps separately from 'more pages'.
    for row in next.rows {
        if let Some(old) = current.rows.iter_mut().find(|old| old.id == row.id) {
            *old = row;
        } else {
            current.rows.push(row);
        }
    }
    current.rate = next.rate;
    current.truncated = next.truncated;
    current.pagination = next.pagination;
    // A later page can hold the PR an earlier row's base branch belongs to.
    crate::board::infer_branch_stacks(&mut current.rows);
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, GhError> {
    serde_json::from_value(value)
        .map_err(|error| unsupported(&format!("Unexpected Pushin response: {error}")))
}

fn has_next(response: &RestResponse) -> bool {
    // We only test the relation; subsequent requests increment our own page
    // on the same path. Never follow a foreign Link URL with a bearer token.
    response.header("link").is_some_and(|header| {
        header.split(',').any(|link| {
            link.split(';')
                .skip(1)
                .any(|part| matches!(part.trim(), "rel=\"next\"" | "rel=next"))
        })
    })
}

/// A branch name as one path segment: every byte outside `[A-Za-z0-9._-]`
/// percent-encoded, so `test/x` becomes `test%2Fx` (Pushin answers 404 to
/// the unencoded slash). Names `git check-ref-format` refuses are not asked
/// for.
pub(crate) fn ref_segment(name: &str) -> Option<String> {
    let refused = name.is_empty()
        || name.len() > 255
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || name.contains("..")
        || name.contains("@{")
        || name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");
    (!refused).then(|| {
        name.bytes()
            .map(|c| match c {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' => {
                    char::from(c).to_string()
                }
                _ => format!("%{c:02X}"),
            })
            .collect()
    })
}

/// A path segment the transport may send: a plain identifier, or exactly
/// what `ref_segment` produces for some branch. The round trip refuses any
/// other escape (`%2e%2e`, `%3F`, lower-case forms) a caller could smuggle.
#[cfg(feature = "http")]
pub(crate) fn valid_path_segment(value: &str) -> bool {
    valid_segment(value)
        || percent_decode(value)
            .and_then(|name| ref_segment(&name))
            .as_deref()
            == Some(value)
}

#[cfg(feature = "http")]
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 255
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn valid_repo(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(owner, name)| valid_segment(owner) && valid_segment(name))
}

fn repository(scope: &BoardScope) -> Result<&str, GhError> {
    scope
        .repository()
        .filter(|repo| valid_repo(repo))
        .ok_or_else(|| unsupported("Pushin requires one repository; select owner/name"))
}

fn repo_name(value: &Value) -> Option<String> {
    value["full_name"]
        .as_str()
        .filter(|name| valid_repo(name))
        .map(str::to_owned)
}

fn parse_id(id: &str) -> Result<(&str, u64), GhError> {
    id.strip_prefix("pushin:")
        .and_then(|id| id.rsplit_once('#'))
        .and_then(|(repo, n)| {
            n.parse::<u64>()
                .ok()
                .filter(|n| *n > 0 && valid_repo(repo))
                .map(|n| (repo, n))
        })
        .ok_or_else(|| unsupported("Invalid Pushin PR identity"))
}

fn unsupported(message: &str) -> GhError {
    GhError::Network(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_does_not_change_fifo_eviction_order() {
        let mut state = State::default();
        for key in 0..MAX_CACHE_ENTRIES {
            state.remember(
                key.to_string(),
                "version".into(),
                Cached::Reviews(vec![], false),
            );
        }
        assert!(state.cached("0", "version").is_some());
        state.remember(
            "new".into(),
            "version".into(),
            Cached::Comments(vec![], false),
        );
        assert!(state.cached("0", "version").is_none());
        assert!(state.cached("1", "version").is_some());
        assert!(state.cached("new", "version").is_some());
    }

    #[test]
    fn branch_names_become_one_encoded_segment_or_none() {
        assert_eq!(
            ref_segment("test/readme-intro").as_deref(),
            Some("test%2Freadme-intro")
        );
        assert_eq!(
            ref_segment("feat/a+b@c").as_deref(),
            Some("feat%2Fa%2Bb%40c")
        );
        assert_eq!(ref_segment("é").as_deref(), Some("%C3%A9"));
        for refused in [
            "", "a//b", "../x", "x/..", ".", "a\nb", "/x", "x/", "a?b", "a b", "a..b", "a@{1}",
        ] {
            assert_eq!(ref_segment(refused), None, "{refused:?}");
        }
    }

    #[cfg(feature = "http")]
    #[test]
    fn only_canonical_branch_escapes_pass_the_transport_check() {
        for ok in ["repos", "test%2Freadme-intro", "%C3%A9", "a.b_c-d"] {
            assert!(valid_path_segment(ok), "{ok}");
        }
        for bad in [
            "..",
            "%2e%2e",
            "%2E%2E",
            "a%2fb",
            "a%3Fb%3D1",
            "a?b",
            "%",
            "%2",
            "%ZZ",
            "a%2F%2Fb",
            "%2Fx",
            "x%2F",
            "%FF",
            "a%2Db",
        ] {
            assert!(!valid_path_segment(bad), "{bad}");
        }
    }
}
