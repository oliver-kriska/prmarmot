//! `BoardClient` — the one stateful object Swift holds.
//!
//! It owns the foreign transport and token source, the host, and the last
//! fetch for each mode (which is how **Load more** knows where it got to;
//! GraphQL cursors never cross the boundary). Everything else in this crate is
//! a pure function.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use prmarmot_core::board as core_board;
use prmarmot_core::provider::Provider;
use prmarmot_core::search::RemoteFilter;

use crate::error::FfiError;
use crate::transport::{self, GithubTransport, TokenSource};
use crate::types::{
    Board, BoardScope, BoardSettings, FetchStep, FilterChip, Mode, PullRequest, RateLimit,
};

/// Told what a running fetch is doing, so the iPad can say "Loading review
/// requests (1 of 2)… 4 s" ([`crate::fetch_progress_text`]) and show rows
/// before the last request answers. Implemented in Swift. Called from the
/// fetch's own async task — in request order, never from the fetch thread —
/// and only while that fetch runs; hop to the main actor before touching UI.
/// Hold the store weakly (the cycle rule in `ffi/README.md`).
#[uniffi::export(with_foreign)]
pub trait FetchObserver: Send + Sync {
    /// A request is about to go out. `retry` is true when GitHub gave up on
    /// the full page and this asks again with fewer rows.
    fn step(&self, step: FetchStep, retry: bool);
    /// Rows a later step will add to or refine: the requested half of the
    /// all-repositories review queue, and every view's rows before
    /// [`FetchStep::Turns`]. Never the result — that is what the method
    /// returns. Show them only to a view with no rows yet, and count,
    /// observe, cache or notify nothing from them (the desktop's rule).
    /// Not called once `reset` has run since the fetch began.
    fn rows(&self, board: Board);
}

/// What became of a PR that is watched or snoozed but not on the board.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TrackedStatus {
    Open,
    Closed,
    Merged,
    /// Deleted, or in a repository this account can no longer see.
    Inaccessible,
}

impl From<core_board::TrackedPrStatus> for TrackedStatus {
    fn from(status: core_board::TrackedPrStatus) -> Self {
        match status {
            core_board::TrackedPrStatus::Open => Self::Open,
            core_board::TrackedPrStatus::Closed => Self::Closed,
            core_board::TrackedPrStatus::Merged => Self::Merged,
            core_board::TrackedPrStatus::Inaccessible => Self::Inaccessible,
        }
    }
}

/// One tracked PR as this refresh found it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrackedPr {
    pub pr_id: String,
    pub status: TrackedStatus,
    /// The row, when the PR is still visible. Absent for an inaccessible one.
    pub row: Option<PullRequest>,
}

/// The repositories this account can see, and whether the walk hit its bound.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RepoList {
    pub repos: Vec<String>,
    /// True when there are more than the walk is willing to fetch, so the
    /// picker must not pretend it is the whole list.
    pub truncated: bool,
}

/// Who this client is and where it is talking.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ClientConfig {
    /// `github.com` or a GitHub Enterprise Server host. Accepts an
    /// `api.`-prefixed or scheme-prefixed spelling and normalizes it.
    #[uniffi(default = "github.com")]
    pub host: String,
    /// The signed-in login. Every board is relative to a person: "PRs you
    /// authored", "reviews GitHub asked *you* for".
    pub viewer: String,
    /// Sent as `User-Agent` on every request, e.g. `PRMarmot-iPad/1.0`.
    pub user_agent: String,
}

/// The board's data layer, as one object per signed-in account.
#[derive(uniffi::Object)]
pub struct BoardClient {
    transport: Arc<dyn GithubTransport>,
    tokens: Arc<dyn TokenSource>,
    config: ClientConfig,
    /// The last fetch per mode, so `load_more` can continue it.
    last: Mutex<Pages>,
    /// What core said about the errors this client's calls failed with, for
    /// [`BoardClient::is_transient`]. Newest last, one entry per distinct
    /// error, at most [`MAX_VERDICTS`].
    verdicts: Mutex<VecDeque<(FfiError, bool)>>,
}

/// How many failed calls [`BoardClient::is_transient`] still knows about.
/// Swift asks about the error it just caught, so a handful is plenty; the
/// bound keeps the record from growing with every failure.
const MAX_VERDICTS: usize = 16;

/// What `load_more` continues, and which `reset` it belongs to.
#[derive(Default)]
struct Pages {
    /// Bumped by every `reset`. A fetch remembers its board only if no reset
    /// ran while it was on its way: one that started before is for a board
    /// the caller has left, and its cursor is for the scope it left. A Swift
    /// task cancelled at a scope switch does not stop the Rust future under
    /// it, which then lands after the reset (iPad review, 2026-09-21).
    generation: u64,
    /// Three entries at most, one per mode — bounded like every other cache
    /// in this project.
    fetches: BTreeMap<u8, core_board::BoardFetch>,
    /// Modes GitHub gave up on even at the small page, so the next fetch
    /// starts small although nothing was fetched to remember it by. Three
    /// entries at most.
    gave_up: BTreeSet<u8>,
}

/// On the way out of a fetch: whether GitHub gave up on it, for
/// [`BoardClient::settled`].
fn note_give_up(
    flag: &AtomicBool,
    error: prmarmot_core::github::GhError,
) -> prmarmot_core::github::GhError {
    if error.is_query_timeout() {
        flag.store(true, Ordering::Relaxed);
    }
    error
}

/// On the way out of a call: core's [`GhError::is_transient`] on the error
/// it failed with, before the error becomes an [`FfiError`] and loses the
/// difference between, say, a 503 and a 404.
///
/// [`GhError::is_transient`]: prmarmot_core::github::GhError::is_transient
fn judge(
    verdict: &OnceLock<bool>,
    error: prmarmot_core::github::GhError,
) -> prmarmot_core::github::GhError {
    let _ = verdict.set(error.is_transient());
    error
}

#[uniffi::export]
impl BoardClient {
    /// `transport` and `tokens` are yours; this object keeps a strong
    /// reference to both. Neither may keep a strong reference back — see the
    /// cycle rule in `ffi/README.md`.
    #[uniffi::constructor]
    pub fn new(
        config: ClientConfig,
        transport: Arc<dyn GithubTransport>,
        tokens: Arc<dyn TokenSource>,
    ) -> Arc<Self> {
        Arc::new(Self {
            transport,
            tokens,
            config,
            last: Mutex::new(Pages::default()),
            verdicts: Mutex::new(VecDeque::new()),
        })
    }

    /// The login GitHub says this token belongs to. Worth calling once after
    /// sign-in rather than trusting what the user typed.
    pub async fn viewer_login(&self) -> Result<String, FfiError> {
        self.run(|core| core.viewer_login(false)).await
    }

    /// One complete board. `now_epoch` is Unix seconds and decides every
    /// "waiting 3d" and `is:stale` on the returned rows; core never reads a
    /// clock of its own.
    pub async fn fetch_board(
        &self,
        mode: Mode,
        scope: BoardScope,
        settings: BoardSettings,
        now_epoch: i64,
    ) -> Result<Board, FfiError> {
        let cfg = settings.to_core()?;
        let core_mode: core_board::Mode = mode.into();
        let core_scope: core_board::BoardScope = scope.into();
        let viewer = self.config.viewer.clone();
        let generation = self.generation();
        let page_size = self.page_size(core_mode);
        let gave_up = Arc::new(AtomicBool::new(false));
        let flag = gave_up.clone();
        let fetched = self
            .run(move |core| {
                core.fetch_view(
                    core_mode,
                    &core_scope,
                    &viewer,
                    &cfg,
                    &RemoteFilter::default(),
                    core_board::Tracked::default(),
                    page_size,
                )
                .map_err(|error| note_give_up(&flag, error))
            })
            .await;
        let fetched = self.settled(core_mode, generation, &gave_up, fetched)?;
        self.remember(core_mode, &fetched, generation);
        board(mode, fetched, now_epoch, settings.stale_after_days)
    }

    /// One more page for each queue that still has one, merged into the board
    /// this client last fetched for `mode`. Returns the whole board again, so
    /// a caller can replace its rows rather than splice them.
    ///
    /// Fails with [`FfiError::Invalid`] when nothing has been fetched yet:
    /// there is no page to come after.
    pub async fn load_more(
        &self,
        mode: Mode,
        scope: BoardScope,
        settings: BoardSettings,
        now_epoch: i64,
    ) -> Result<Board, FfiError> {
        let cfg = settings.to_core()?;
        let core_mode: core_board::Mode = mode.into();
        let core_scope: core_board::BoardScope = scope.into();
        let viewer = self.config.viewer.clone();
        let generation = self.generation();
        let current = self.recall(core_mode).ok_or_else(|| {
            FfiError::invalid("load_more needs a board to continue; fetch one first")
        })?;
        let fetched = self
            .run(move |core| core.fetch_more(core_mode, &core_scope, &viewer, &cfg, &current))
            .await?;
        self.remember(core_mode, &fetched, generation);
        board(mode, fetched, now_epoch, settings.stale_after_days)
    }

    /// One board plus whatever watched or snoozed PRs are not on it, in a
    /// single GraphQL operation — the desktop's batched refresh. `tracked_ids`
    /// comes from `AttentionStore.trackedIds`.
    pub async fn fetch_board_tracking(
        &self,
        mode: Mode,
        scope: BoardScope,
        settings: BoardSettings,
        now_epoch: i64,
        tracked_ids: Vec<String>,
    ) -> Result<TrackedBoard, FfiError> {
        self.fetch_tracking(
            mode,
            scope.into(),
            Vec::new(),
            settings,
            now_epoch,
            tracked_ids,
            None,
        )
        .await
    }

    /// [`Self::fetch_board_tracking`], telling `observer` which request it
    /// waits for and handing it rows as soon as part of the board is known.
    /// Sends exactly the same requests.
    pub async fn fetch_board_tracking_with_progress(
        &self,
        mode: Mode,
        scope: BoardScope,
        settings: BoardSettings,
        now_epoch: i64,
        tracked_ids: Vec<String>,
        observer: Arc<dyn FetchObserver>,
    ) -> Result<TrackedBoard, FfiError> {
        self.fetch_tracking(
            mode,
            scope.into(),
            Vec::new(),
            settings,
            now_epoch,
            tracked_ids,
            Some(observer),
        )
        .await
    }

    /// All open for one repository, with the `label:` and `author:` chips in
    /// `filter` answered by GitHub so the rows, `total` and Load more cover
    /// the whole repository. Every other chip filters only the loaded rows —
    /// `local_only_terms` names them and `all_open_local_filter_notice` says
    /// so. Call it again when the committed chips change, never per keystroke;
    /// `load_more(.allOpen, …)` continues whichever search ran last.
    pub async fn fetch_all_open(
        &self,
        repository: String,
        filter: Vec<FilterChip>,
        settings: BoardSettings,
        now_epoch: i64,
        tracked_ids: Vec<String>,
    ) -> Result<TrackedBoard, FfiError> {
        self.fetch_tracking(
            Mode::AllOpen,
            core_board::BoardScope::Repository(repository),
            filter,
            settings,
            now_epoch,
            tracked_ids,
            None,
        )
        .await
    }

    /// [`Self::fetch_all_open`] with progress, as
    /// [`Self::fetch_board_tracking_with_progress`].
    pub async fn fetch_all_open_with_progress(
        &self,
        repository: String,
        filter: Vec<FilterChip>,
        settings: BoardSettings,
        now_epoch: i64,
        tracked_ids: Vec<String>,
        observer: Arc<dyn FetchObserver>,
    ) -> Result<TrackedBoard, FfiError> {
        self.fetch_tracking(
            Mode::AllOpen,
            core_board::BoardScope::Repository(repository),
            filter,
            settings,
            now_epoch,
            tracked_ids,
            Some(observer),
        )
        .await
    }

    /// Every repository this account is involved in, for the picker. A REST
    /// walk bounded at ten pages of a hundred, exactly as the desktop bounds
    /// it, and deliberately not a GraphQL point.
    pub async fn discover_repos(&self) -> Result<RepoList, FfiError> {
        let found = self.run(|core| core.discover_repos()).await?;
        Ok(RepoList {
            repos: found.repos,
            truncated: found.truncated,
        })
    }

    /// Whether [`BoardClient::load_more`] would fetch anything for `mode`.
    /// False before the first fetch.
    pub fn has_more(&self, mode: Mode) -> bool {
        let core_mode: core_board::Mode = mode.into();
        self.last
            .lock()
            .expect("board cache")
            .fetches
            .get(&key(core_mode))
            .is_some_and(|fetch| fetch.pagination.can_load_more(core_mode))
    }

    /// Forget the pagination state, e.g. when the scope or the account
    /// changes. The next `fetch_board` starts from page one regardless; this
    /// only stops `load_more` continuing a board the user has left — including
    /// one a fetch still on its way would otherwise remember when it lands.
    pub fn reset(&self) {
        let mut pages = self.last.lock().expect("board cache");
        pages.generation = pages.generation.wrapping_add(1);
        pages.fetches.clear();
        pages.gave_up.clear();
    }

    /// Whether `error`, thrown by one of this client's calls, is worth
    /// another try without anyone changing anything — the rule the desktop
    /// schedules its automatic retry by (`refresh_retry_wait_secs`). The
    /// answer is core's own judgement of the error behind it, taken when the
    /// call failed, so a 503 and a 404 that both reach Swift as
    /// `FfiError.network` get different answers.
    ///
    /// Ask with the error exactly as it was caught. Each failed call is
    /// judged on its own, so two fetches in flight at once do not overwrite
    /// each other. False for an error this client did not throw, or one it
    /// threw long ago (it remembers the last 16 distinct ones), and for one
    /// that never reached GitHub, such as `Invalid` for settings it could not
    /// use. An error the foreign transport throws (no connection, a
    /// cancelled request) reaches core as a network failure and is transient;
    /// one the token source throws (a Keychain failure) ends the call before
    /// core runs, so it is not judged and is not transient.
    pub fn is_transient(&self, error: FfiError) -> bool {
        self.verdicts
            .lock()
            .expect("verdicts")
            .iter()
            .rev()
            .find(|(known, _)| *known == error)
            .is_some_and(|(_, transient)| *transient)
    }
}

impl BoardClient {
    async fn run<T, F>(&self, work: F) -> Result<T, FfiError>
    where
        F: FnOnce(&dyn Provider) -> Result<T, prmarmot_core::github::GhError> + Send + 'static,
        T: Send + 'static,
    {
        let verdict = Arc::new(OnceLock::new());
        let seen = verdict.clone();
        let result = transport::run_provider(
            self.transport.clone(),
            self.tokens.clone(),
            &self.config.host,
            &self.config.user_agent,
            move |core| work(core).map_err(|error| judge(&seen, error)),
        )
        .await;
        self.record(&verdict, result)
    }

    /// Keep core's verdict on the error `result` failed with, for
    /// [`BoardClient::is_transient`]. Nothing is kept for an error that core
    /// did not produce (`verdict` unset).
    fn record<T>(
        &self,
        verdict: &OnceLock<bool>,
        result: Result<T, FfiError>,
    ) -> Result<T, FfiError> {
        if let (Err(error), Some(&transient)) = (&result, verdict.get()) {
            let mut verdicts = self.verdicts.lock().expect("verdicts");
            verdicts.retain(|(known, _)| known != error);
            verdicts.push_back((error.clone(), transient));
            while verdicts.len() > MAX_VERDICTS {
                verdicts.pop_front();
            }
        }
        result
    }

    /// The tracked fetches, with or without an observer: core's
    /// `fetch_view_with_progress`, which for All open is the same search and
    /// follow-up as `fetch_all_open` (the chips go only with All open).
    #[allow(clippy::too_many_arguments)]
    async fn fetch_tracking(
        &self,
        mode: Mode,
        scope: core_board::BoardScope,
        filter: Vec<FilterChip>,
        settings: BoardSettings,
        now_epoch: i64,
        tracked_ids: Vec<String>,
        observer: Option<Arc<dyn FetchObserver>>,
    ) -> Result<TrackedBoard, FfiError> {
        let cfg = settings.to_core()?;
        let core_mode: core_board::Mode = mode.into();
        let remote = RemoteFilter::from_chips(&core_chips(&filter));
        let viewer = self.config.viewer.clone();
        let generation = self.generation();
        let page_size = self.page_size(core_mode);
        let gave_up = Arc::new(AtomicBool::new(false));
        let flag = gave_up.clone();
        let stale_after_days = settings.stale_after_days;
        let on_progress = |event: core_board::FetchProgress| {
            let Some(observer) = &observer else {
                return;
            };
            match event {
                core_board::FetchProgress::Step { step, retry } => {
                    observer.step(step.into(), retry);
                }
                core_board::FetchProgress::Rows(fetched) => {
                    // Rows of a board the caller has left are not shown.
                    if self.generation() != generation {
                        return;
                    }
                    if let Ok(early) = board(mode, *fetched, now_epoch, stale_after_days) {
                        observer.rows(early);
                    }
                }
            }
        };
        let verdict = Arc::new(OnceLock::new());
        let seen = verdict.clone();
        let fetched = transport::run_with_progress(
            self.transport.clone(),
            self.tokens.clone(),
            &self.config.host,
            &self.config.user_agent,
            move |core, report| {
                core.fetch_view_with_progress(
                    core_mode,
                    &scope,
                    &viewer,
                    &cfg,
                    &remote,
                    core_board::Tracked::rows(&tracked_ids),
                    page_size,
                    report,
                )
                .map_err(|error| judge(&seen, note_give_up(&flag, error)))
            },
            on_progress,
        )
        .await;
        let fetched = self.record(&verdict, fetched);
        let fetched = self.settled(core_mode, generation, &gave_up, fetched)?;
        self.tracked_board(mode, fetched, now_epoch, &settings, generation)
    }

    /// Which `reset` a fetch starting now belongs to.
    fn generation(&self) -> u64 {
        self.last.lock().expect("board cache").generation
    }

    fn tracked_board(
        &self,
        mode: Mode,
        mut fetched: core_board::BoardFetch,
        now_epoch: i64,
        settings: &BoardSettings,
        generation: u64,
    ) -> Result<TrackedBoard, FfiError> {
        // Before `remember`, which keeps none: core hands them over once, and
        // only for a whole All open of one repository.
        let other_views = fetched
            .take_other_views()
            .map(|views| OtherViews::from_core(&views, now_epoch, settings.stale_after_days))
            .transpose()?;
        self.remember(mode.into(), &fetched, generation);
        let now = crate::types::instant(now_epoch)?;
        let tracked = fetched
            .tracked
            .iter()
            .map(|tracked| TrackedPr {
                pr_id: tracked.pr_id.clone(),
                status: tracked.status.into(),
                row: tracked
                    .row
                    .as_ref()
                    .map(|row| PullRequest::from_row(row, now, settings.stale_after_days)),
            })
            .collect();
        Ok(TrackedBoard {
            board: board(mode, fetched, now_epoch, settings.stale_after_days)?,
            tracked,
            other_views,
        })
    }

    /// Keep `fetched` for `load_more`, unless a reset ran since `generation`.
    fn remember(&self, mode: core_board::Mode, fetched: &core_board::BoardFetch, generation: u64) {
        let mut pages = self.last.lock().expect("board cache");
        if pages.generation == generation {
            pages.fetches.insert(key(mode), fetched.clone());
            // My PRs and the review queue read from All open went out with
            // the board (`TrackedBoard.other_views`): Load more continues
            // each view's own pages and needs none of their rows.
            if let Some(kept) = pages.fetches.get_mut(&key(mode)) {
                let _ = kept.take_other_views();
            }
        }
    }

    /// The page size this mode's next fetch asks for: what the last one
    /// answered at since the last `reset`, or 15 rows when GitHub gave up
    /// even on those (the last step down, Oliver 2026-12-10).
    fn page_size(&self, mode: core_board::Mode) -> core_board::PageSize {
        let pages = self.last.lock().expect("board cache");
        if pages.gave_up.contains(&key(mode)) {
            return core_board::PageSize::Tiny;
        }
        pages
            .fetches
            .get(&key(mode))
            .map(|fetched| fetched.pagination.pages())
            .unwrap_or_default()
    }

    /// A fetch GitHub gave up on even at the 15-row page is remembered for
    /// `mode` although it brought no board, so the next one starts there —
    /// what the desktop's `mark_small_pages` and the CLI's
    /// `small_pages::remember` do on the same error. A reset meanwhile means
    /// the caller has left that board, and nothing is kept.
    fn settled<T>(
        &self,
        mode: core_board::Mode,
        generation: u64,
        gave_up: &AtomicBool,
        result: Result<T, FfiError>,
    ) -> Result<T, FfiError> {
        if gave_up.load(Ordering::Relaxed) {
            let mut pages = self.last.lock().expect("board cache");
            if pages.generation == generation {
                pages.gave_up.insert(key(mode));
            }
        }
        result
    }

    fn recall(&self, mode: core_board::Mode) -> Option<core_board::BoardFetch> {
        self.last
            .lock()
            .expect("board cache")
            .fetches
            .get(&key(mode))
            .cloned()
    }
}

/// A board and the tracked PRs that came with it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrackedBoard {
    pub board: Board,
    pub tracked: Vec<TrackedPr>,
    /// My PRs and the review queue of the same repository, when `board` is
    /// All open and holds every open PR of it. `None` for every other view,
    /// across all repositories, with a `label:` or `author:` chip sent to
    /// GitHub, and whenever core cannot vouch that the two are complete.
    #[uniffi(default = None)]
    pub other_views: Option<OtherViews>,
}

/// My PRs and the review queue as a whole All open read them: the rows, order
/// and Notes their own refreshes would give, without a request. For showing
/// at a switch in place of older rows, with All open's sync time; the view's
/// own refresh still runs and replaces them. `load_more` does not know them.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OtherViews {
    /// My PRs.
    pub authored: Board,
    /// The review queue.
    pub review: Board,
}

impl OtherViews {
    fn from_core(
        views: &core_board::OtherViews,
        now_epoch: i64,
        stale_after_days: u64,
    ) -> Result<Self, FfiError> {
        let now = crate::types::instant(now_epoch)?;
        // Whole by core's rule, so nothing is truncated and no page is left.
        // The budget and what the token could not read are All open's to say.
        let whole = |mode, rows: &[core_board::BoardRow], total| Board {
            mode,
            rows: rows
                .iter()
                .map(|row| PullRequest::from_row(row, now, stale_after_days))
                .collect(),
            rate_limit: None,
            truncated: false,
            more_pages_available: false,
            page_limit_reached: false,
            access_notice: None,
            total,
        };
        Ok(Self {
            authored: whole(
                Mode::Authored,
                &views.authored,
                Some(views.authored.len() as u64),
            ),
            review: whole(Mode::Review, &views.review, None),
        })
    }
}

fn key(mode: core_board::Mode) -> u8 {
    match mode {
        core_board::Mode::Authored => 0,
        core_board::Mode::Review => 1,
        core_board::Mode::AllOpen => 2,
    }
}

fn core_chips(chips: &[FilterChip]) -> Vec<prmarmot_core::search::FilterChip> {
    chips
        .iter()
        .map(|chip| prmarmot_core::search::FilterChip::new(chip.qualifier.into(), &chip.value))
        .collect()
}

fn board(
    mode: Mode,
    fetched: core_board::BoardFetch,
    now_epoch: i64,
    stale_after_days: u64,
) -> Result<Board, FfiError> {
    let now = crate::types::instant(now_epoch)?;
    let core_mode: core_board::Mode = mode.into();
    Ok(Board {
        mode,
        rows: fetched
            .rows
            .iter()
            .map(|row| PullRequest::from_row(row, now, stale_after_days))
            .collect(),
        rate_limit: fetched.rate.as_ref().map(|rate| RateLimit {
            limit: rate.limit,
            remaining: rate.remaining,
            cost: rate.cost,
            // `None` only when GitHub sent something that is not a timestamp;
            // 0 then reads as "unknown" rather than inventing a reset time.
            reset_epoch: rate.reset_epoch().unwrap_or_default() as i64,
        }),
        truncated: fetched.truncated,
        more_pages_available: fetched.pagination.can_load_more(core_mode),
        page_limit_reached: fetched.pagination.page_limit_reached(core_mode),
        access_notice: prmarmot_core::status::access_notice(&fetched.access),
        total: fetched.total,
    })
}

#[cfg(test)]
mod other_views_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use prmarmot_core::github::GhError;

    use super::{BoardClient, ClientConfig, MAX_VERDICTS};
    use crate::error::FfiError;
    use crate::transport::{
        GithubTransport, GraphqlRequest, HttpResponse, RestRequest, TokenSource,
    };

    /// Never asked: every call below fails before it sends anything.
    struct Nowhere;

    #[async_trait::async_trait]
    impl GithubTransport for Nowhere {
        async fn send(&self, _: GraphqlRequest) -> Result<HttpResponse, FfiError> {
            unreachable!("nothing is sent")
        }
        async fn get(&self, _: RestRequest) -> Result<HttpResponse, FfiError> {
            unreachable!("nothing is sent")
        }
    }

    struct Token;

    #[async_trait::async_trait]
    impl TokenSource for Token {
        async fn token(&self) -> Result<String, FfiError> {
            Ok("ghu_test".into())
        }
    }

    /// A token source whose Keychain read fails.
    struct Locked;

    #[async_trait::async_trait]
    impl TokenSource for Locked {
        async fn token(&self) -> Result<String, FfiError> {
            Err(FfiError::Network {
                message: "Keychain.Failure.read(-25300)".into(),
            })
        }
    }

    fn client() -> Arc<BoardClient> {
        client_with(Arc::new(Token))
    }

    fn client_with(tokens: Arc<dyn TokenSource>) -> Arc<BoardClient> {
        BoardClient::new(
            ClientConfig {
                host: "github.com".into(),
                viewer: "me".into(),
                user_agent: "prmarmot-ffi-test/0".into(),
            },
            Arc::new(Nowhere),
            tokens,
        )
    }

    /// A call on `client` that core ends with `error`, as Swift catches it.
    fn fail(client: &BoardClient, error: GhError) -> FfiError {
        futures::executor::block_on(client.run(move |_| Err::<(), _>(error))).unwrap_err()
    }

    fn http(status: u16, message: &str) -> GhError {
        GhError::Http {
            status,
            message: message.into(),
        }
    }

    /// Every class of failure core can end a call with, each on a client of
    /// its own: what `is_transient` says about the `FfiError` Swift catches is
    /// what `GhError::is_transient` said about the error behind it — the
    /// rule the desktop schedules its automatic retry by.
    #[test]
    fn swift_learns_cores_retry_verdict_for_every_class_of_failure() {
        let classes = [
            ("5xx", http(503, "GitHub is having trouble (503)"), true),
            ("cut-off 502", http(502, "GitHub is having trouble (502)"), true),
            ("cut-off 504", http(504, "GitHub is having trouble (504)"), true),
            (
                "cut-off as a GraphQL error",
                GhError::GraphqlErrors(vec![
                    "Something went wrong while executing your query. This may be the result of a timeout".into(),
                ]),
                true,
            ),
            ("4xx 404", http(404, "GitHub returned 404"), false),
            ("4xx 403", http(403, "GitHub refused the request (403)"), false),
            ("4xx 422", http(422, "GitHub returned 422"), false),
            ("timeout", GhError::Timeout("GitHub did not answer within 60s".into()), true),
            ("network", GhError::Network("The Internet connection appears to be offline.".into()), true),
            ("parse", GhError::Parse("GitHub returned 200 with a body that is not JSON".into()), true),
            ("storage", GhError::Storage("could not read the saved sign-in".into()), false),
            (
                "rate limit",
                GhError::RateLimited {
                    reset_epoch: Some(1_750),
                    retry_after_secs: Some(30),
                },
                false,
            ),
            ("not signed in", GhError::NotAuthenticated, false),
            (
                "GraphQL error about the query",
                GhError::GraphqlErrors(vec!["Field 'nope' doesn't exist on type 'Query'".into()]),
                false,
            ),
        ];
        for (class, error, expected) in classes {
            assert_eq!(
                error.is_transient(),
                expected,
                "{class}: the table is core's rule"
            );
            let client = client();
            let caught = fail(&client, error.clone());
            // Recorded, not defaulted: a `false` here is core's answer too.
            assert_eq!(
                client.verdicts.lock().unwrap().back(),
                Some(&(caught.clone(), expected)),
                "{class}"
            );
            assert_eq!(
                client.is_transient(caught.clone()),
                error.is_transient(),
                "{class}: {caught:?}"
            );
        }
    }

    /// The case Swift could not tell apart before: a 503 and a 404 both reach
    /// it as `FfiError.network`, from two fetches failing at once, and each
    /// keeps its own answer whichever landed last.
    #[test]
    fn two_failures_in_flight_keep_their_own_verdicts() {
        let client = client();
        let server = fail(&client, http(503, "GitHub is having trouble (503)"));
        let refused = fail(&client, http(404, "GitHub returned 404"));
        assert!(matches!(server, FfiError::Network { .. }), "{server:?}");
        assert!(matches!(refused, FfiError::Network { .. }), "{refused:?}");
        assert!(!client.is_transient(refused.clone()));
        assert!(client.is_transient(server.clone()));
        // Asked again, in the other order: nothing was consumed.
        assert!(client.is_transient(server));
        assert!(!client.is_transient(refused));
    }

    /// No verdict without a failed call behind it: an error Swift built
    /// itself, one another client threw, or one that never reached core.
    #[test]
    fn an_error_this_client_did_not_throw_is_not_transient() {
        let client = client();
        let network = FfiError::Network {
            message: "The Internet connection appears to be offline.".into(),
        };
        assert!(!client.is_transient(network.clone()));
        let other = self::client();
        assert_eq!(
            fail(
                &other,
                GhError::Network("The Internet connection appears to be offline.".into())
            ),
            network
        );
        assert!(!client.is_transient(network.clone()));
        assert!(other.is_transient(network));
    }

    /// Bounded like every other cache here: the oldest verdict goes first,
    /// and the same error failing again counts once, with its newest verdict.
    #[test]
    fn the_record_keeps_the_newest_sixteen_failures() {
        let client = client();
        let first = fail(&client, GhError::Network("first".into()));
        for n in 0..MAX_VERDICTS - 1 {
            fail(&client, GhError::Network(format!("failure {n}")));
        }
        // The same error again replaces its entry rather than adding one.
        fail(&client, GhError::Network("failure 0".into()));
        assert_eq!(client.verdicts.lock().unwrap().len(), MAX_VERDICTS);
        assert!(client.is_transient(first.clone()));
        fail(&client, GhError::Network("one too many".into()));
        assert_eq!(client.verdicts.lock().unwrap().len(), MAX_VERDICTS);
        assert!(!client.is_transient(first));
    }

    /// The token is read before core runs, so a token source that throws ends
    /// the call with its own error, unjudged: nothing is recorded and the
    /// answer is false — no automatic retry for a Keychain failure. The
    /// `Network` case it throws is the same one a transport throws, which is
    /// transient; only where it was thrown tells them apart.
    #[test]
    fn a_token_source_failure_is_not_judged_and_not_transient() {
        let client = client_with(Arc::new(Locked));
        let caught = futures::executor::block_on(client.fetch_board(
            crate::types::Mode::Authored,
            crate::types::BoardScope::AllRepositories,
            crate::default_board_settings(),
            1_785_067_200,
        ))
        .unwrap_err();
        assert_eq!(
            caught,
            FfiError::Network {
                message: "Keychain.Failure.read(-25300)".into(),
            }
        );
        assert!(client.verdicts.lock().unwrap().is_empty());
        assert!(!client.is_transient(caught));
    }
}
