//! The data behind a view: config and scope resolution (same precedence as the
//! app), one bounded GitHub fetch, and the read-only attention overlay.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use prmarmot_core::attention::{Observation, SnapshotNamespace};
use prmarmot_core::board::{
    BoardConfig, BoardFetch, BoardRow, BoardScope, Mode, PageSize, Tracked,
};
use prmarmot_core::github::rate_limit::RateLimitInfo;
use prmarmot_core::github::GhError;
use prmarmot_core::layout::{LayoutItem, SectionOrder, Sort};
use prmarmot_core::pickup::{is_stale, DEFAULT_STALE_AFTER_DAYS};
use prmarmot_core::provider::{Provider, RequestNoun};
use prmarmot_core::search::{
    local_only_terms, take_filter_chips, FilterChip, Qualifier, RemoteFilter, Search, StaleRule,
};
use prmarmot_core::stack_order::{stack_orders, StackOrder};
use prmarmot_local::attention_state::AttentionState;
use prmarmot_local::config::{self, AuthMode, AuthSettings, FileConfig};
use prmarmot_local::session::{self, Session, SignInNotes};

/// Everything resolved before talking to GitHub.
pub struct Setup {
    pub file: FileConfig,
    pub scope: BoardScope,
    pub board: BoardConfig,
    pub auth: AuthSettings,
    /// `section_order` from the file: the app's order, so both show the same.
    pub sections: SectionOrder,
    pub warnings: Vec<String>,
}

pub fn setup(
    file: crate::ConfigFile,
    cli_scope: Option<BoardScope>,
    cli_host: Option<&str>,
    cli_auth: Option<AuthMode>,
) -> Setup {
    let mut warnings = Vec::new();
    let file = file.unwrap_or_else(|warning| {
        warnings.push(warning);
        FileConfig::default()
    });
    let env = config::EnvOverrides::current();
    let scope = config::resolve_scope(cli_scope, env.repo, env.scope.as_deref(), &file);
    let (board, warning) = config::board_config(&file);
    warnings.extend(warning);
    let auth = config::auth_settings(&file, cli_host, cli_auth, &mut warnings);
    let (sections, ignored) = SectionOrder::from_keys(&file.section_order);
    warnings.extend(ignored);
    Setup {
        file,
        scope,
        board,
        auth,
        sections,
        warnings,
    }
}

/// Open the GitHub connection this setup asks for: the `gh` CLI, or direct
/// HTTPS with a token this machine stored. `notes` gets what a GitLab
/// sign-in learnt on the way (a public project's board signs in to nothing).
pub fn connect(
    setup: &Setup,
    public_project: bool,
    notes: &mut SignInNotes,
) -> Result<Session, GhError> {
    let agent = session::user_agent("prmarmot-cli", env!("CARGO_PKG_VERSION"));
    if public_project {
        session::connect_project_board(&setup.auth, &agent)
    } else {
        session::connect_noting(&setup.auth, &agent, notes)
    }
    .map_err(|error| pushin_refusal(error, &setup.auth))
}

/// Pushin's missing token in the run's words: the host it looked for (flag
/// or config, port included) and the command that saves a token under that
/// host's key. Every other error as it is.
pub fn pushin_refusal(error: GhError, auth: &config::AuthSettings) -> GhError {
    match error {
        GhError::Network(message)
            if auth.provider == config::ProviderKind::Pushin
                && message == session::PUSHIN_NEEDS_TOKEN =>
        {
            GhError::Network(prmarmot_core::pushin::terminal_no_token(&auth.host))
        }
        other => other,
    }
}

/// What this run's GitLab sign-in was and learnt, for wording its refusal;
/// `None` for every other provider. The settings, and so the token from
/// `PRMARMOT_GITLAB_TOKEN`, are read again on every run.
pub fn sign_in_facts(
    auth: &config::AuthSettings,
    notes: SignInNotes,
) -> Option<prmarmot_core::gitlab::SignInFacts> {
    use prmarmot_core::gitlab::SignInMode;
    (auth.provider == config::ProviderKind::Gitlab).then(|| prmarmot_core::gitlab::SignInFacts {
        host: auth.host.clone(),
        mode: match auth.mode {
            config::AuthMode::Auto => SignInMode::Automatic,
            config::AuthMode::Token => SignInMode::Token,
            config::AuthMode::Glab => SignInMode::Glab,
            config::AuthMode::Gh | config::AuthMode::Device => SignInMode::Other,
        },
        notes,
    })
}

/// The app's attention file for this account, loaded for reading only.
/// The view's key in [`prmarmot_local::small_pages`]: whose board, which scope
/// and which view, the authored-only search counted apart.
pub fn small_pages_key(
    host: &str,
    login: &str,
    scope: &BoardScope,
    mode: Mode,
    authored_only: bool,
) -> String {
    let scope = match scope {
        BoardScope::AllRepositories => "all",
        BoardScope::Repository(repo) => repo.as_str(),
    };
    let view = format!(
        "{}{}",
        crate::render::mode_key(mode),
        if authored_only { "-authored" } else { "" }
    );
    prmarmot_local::small_pages::key(host, login, scope, &view)
}

pub fn attention(host: &str, login: &str) -> AttentionState {
    AttentionState::load(SnapshotNamespace::new(host, login))
}

/// The attention file's write stamp (`attention_state::file_stamp`).
pub fn attention_stamp(host: &str, login: &str) -> Option<(std::time::SystemTime, u64)> {
    prmarmot_local::attention_state::file_stamp(&SnapshotNamespace::new(host, login))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    pub changed: bool,
    pub watched: bool,
    /// Only PRs that have waited `stale_after_days` or longer for a reviewer.
    pub stale: bool,
    /// `Some(true)`: only PRs a coding agent or bot opened (`--agent`);
    /// `Some(false)`: only a person's (`--no-agent`).
    pub agent: Option<bool>,
    /// What stale means, also for each PR's `stale` mark.
    pub stale_after_days: u64,
    /// `agent_authors` names someone: `--agent` is served by those patterns
    /// even where the provider cannot tell a bot.
    pub agent_patterns: bool,
    /// `--filter`: the app's search grammar, from `prmarmot_core::search`.
    /// Free words plus `label:`, `author:`, `repo:`, `is:`, `state:` and
    /// `ci:`, ANDed, except that one of several `author:`, `repo:`, `state:`
    /// or `ci:` terms is enough.
    pub query: Option<String>,
}

impl Filters {
    pub fn search(&self) -> Search {
        let mut chips = Vec::new();
        if self.stale {
            chips.push(FilterChip::new(Qualifier::Is, "stale"));
        }
        if let Some(agent) = self.agent {
            chips.push(FilterChip::new(
                Qualifier::Is,
                if agent { "agent" } else { "human" },
            ));
        }
        Search::new(self.query.as_deref().unwrap_or_default(), &chips)
    }

    /// What of `--filter` GitHub answers itself, for All open: its `label:`
    /// and `author:` terms, which then cover the whole repository. The other
    /// views load everything they show, so nothing goes to GitHub for them.
    pub fn remote(&self, mode: Mode) -> RemoteFilter {
        match (mode, self.query.as_deref()) {
            (Mode::AllOpen, Some(query)) => {
                RemoteFilter::from_chips(&take_filter_chips(query, true).0)
            }
            _ => RemoteFilter::default(),
        }
    }
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            changed: false,
            watched: false,
            stale: false,
            agent: None,
            stale_after_days: DEFAULT_STALE_AFTER_DAYS,
            agent_patterns: false,
            query: None,
        }
    }
}

/// Per-row attention facts as the app would show them right now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks {
    pub watched: bool,
    /// Snooze description while the snooze is still in effect.
    pub snoozed: Option<String>,
    pub changed: bool,
    pub changes: Vec<String>,
    /// Waited `stale_after_days` or longer for a reviewer.
    pub stale: bool,
    /// What every loaded row of the view proves about this one's place in
    /// its stack: Review first, and the open PR it builds on. Default where
    /// no board was loaded around the PR (`pr`).
    pub order: StackOrder,
}

/// A fetched, filtered, attention-annotated board ready to render.
pub struct BoardView {
    pub mode: Mode,
    pub scope: BoardScope,
    pub provider_name: &'static str,
    pub noun: RequestNoun,
    pub capabilities: prmarmot_core::provider::Capabilities,
    pub viewer: String,
    pub generated_at: DateTime<Utc>,
    pub rows: Vec<BoardRow>,
    pub marks: Vec<Marks>,
    pub rate: Option<RateLimitInfo>,
    pub truncated: bool,
    pub can_load_more: bool,
    pub attention_error: Option<String>,
    pub filters: Filters,
    /// Rows dropped by `filters`.
    pub filtered_out: usize,
    pub excluded_unknown_conflicts: usize,
    /// All-repositories My PRs searched only your PRs (`--authored`); set by
    /// the caller from the `BoardConfig` it fetched with.
    pub authored_only: bool,
    /// The order inside the review queue's pickup sections (`--sort`); set by
    /// the caller.
    pub sort: Sort,
    /// The order of the sections themselves (`section_order` in config.toml);
    /// set by the caller.
    pub sections: SectionOrder,
    /// How many PRs GitHub's search matched, loaded or not (My PRs and All
    /// open; `None` for the review queue and when GitHub did not say).
    pub total: Option<u64>,
    /// What of `--filter` went to GitHub with the search (All open only).
    pub remote: RemoteFilter,
}

impl BoardView {
    pub fn all_repos(&self) -> bool {
        self.scope.is_all()
    }

    /// GitLab IIDs are only unique within a project, not within a group.
    pub fn qualify_references(&self, noun: RequestNoun) -> bool {
        self.all_repos()
            || (noun == RequestNoun::Merge
                && self
                    .scope
                    .repository()
                    .is_some_and(|repo| repo.starts_with("group:")))
    }

    /// Rows GitHub returned, before the local filters.
    pub fn loaded(&self) -> usize {
        self.rows.len() + self.filtered_out
    }

    /// The filter terms checked only against the loaded rows, spelled as the
    /// reader wrote them: all but what went to GitHub, plus `is:stale` for
    /// `--stale` and `is:agent` / `is:human` for `--agent` / `--no-agent`. In
    /// All open these can miss a match that is not loaded yet.
    pub fn local_only_terms(&self) -> Vec<String> {
        let mut terms = match self.filters.query.as_deref() {
            Some(query) => {
                let (chips, rest) = take_filter_chips(query, true);
                local_only_terms(&rest, &chips, &self.remote)
            }
            None => Vec::new(),
        };
        let stale = FilterChip::new(Qualifier::Is, "stale").term();
        if self.filters.stale && !terms.contains(&stale) {
            terms.push(stale);
        }
        if let Some(agent) = self.filters.agent {
            let term = FilterChip::new(Qualifier::Is, if agent { "agent" } else { "human" }).term();
            if !terms.contains(&term) {
                terms.push(term);
            }
        }
        terms
    }

    pub fn snoozed_ids(&self) -> HashSet<String> {
        self.rows
            .iter()
            .zip(&self.marks)
            .filter(|(_, marks)| marks.snoozed.is_some())
            .map(|(row, _)| row.id.clone())
            .collect()
    }

    pub fn layout(&self, show_snoozed: bool, noun: RequestNoun) -> Vec<LayoutItem> {
        noun.layout_ordered(
            &self.rows,
            self.mode,
            self.qualify_references(noun),
            &self.snoozed_ids(),
            show_snoozed,
            self.sort,
            &self.sections,
        )
    }
}

/// Why All open refuses to run across all repositories, and how to pick one.
pub fn all_open_needs_repository(noun: RequestNoun) -> String {
    let repo = noun.choose("OWNER/NAME", "GROUP/PROJECT");
    format!(
        "{} Pass --repo {repo}, or set `repo` in ~/.config/prmarmot/config.toml.",
        noun.all_open_needs_repository()
    )
}

/// One request, plus up to `pages - 1` user-requested pages. All open sends
/// `filter` with its search, so GitHub answers those terms for the whole
/// repository and Load more pages the same search. `pages` is the last
/// fetch's `pagination.pages()` for a caller that polls (full once).
#[allow(clippy::too_many_arguments)]
pub fn fetch(
    transport: &dyn Provider,
    mode: Mode,
    scope: &BoardScope,
    viewer: &str,
    config: &BoardConfig,
    filter: &RemoteFilter,
    pages: u8,
    page_size: PageSize,
) -> Result<BoardFetch, GhError> {
    let mut board = transport.fetch_view(
        mode,
        scope,
        viewer,
        config,
        filter,
        Tracked::default(),
        page_size,
    )?;
    for _ in 1..pages {
        if !board.pagination.can_load_more(mode) {
            break;
        }
        board = transport.fetch_more(mode, scope, viewer, config, &board)?;
    }
    Ok(board)
}

/// The page size to remember for a view after `fetched`: what answered, or
/// the last step of the ladder when `provider` gave up even on that
/// (GitHub's 15 rows, GitLab's 30 without `stack`), or full pages after any
/// other failure.
pub fn gave_up(provider: &dyn Provider, fetched: &Result<BoardFetch, GhError>) -> PageSize {
    match fetched {
        Ok(fetch) => fetch.pagination.pages(),
        Err(error) if provider.gave_up(error) => PageSize::Tiny,
        Err(_) => PageSize::Full,
    }
}

/// Annotate and filter a fetch. Change detection replays this fetch against a
/// copy of the app's snapshots, so "changed" means changed since the person
/// last acknowledged the PR in the app — and nothing is written back.
#[allow(clippy::too_many_arguments)]
pub fn build(
    board: BoardFetch,
    provider_name: &'static str,
    noun: RequestNoun,
    attention: &AttentionState,
    mode: Mode,
    scope: BoardScope,
    viewer: String,
    filters: Filters,
    now: DateTime<Utc>,
) -> BoardView {
    let mut snapshots = attention.snapshots.clone();
    let mut rows = Vec::with_capacity(board.rows.len());
    let mut marks = Vec::with_capacity(board.rows.len());
    let total = board.rows.len();
    let capabilities = board
        .rows
        .first()
        .map(|row| row.capabilities)
        .unwrap_or_default();
    let search = filters.search();
    let excluded_unknown_conflicts = search.excluded_unknown_conflicts(&board.rows);
    let stale = StaleRule {
        now,
        after_days: filters.stale_after_days,
    };
    // Over every loaded row, before the filters, as the app does.
    let orders = stack_orders(&board.rows, mode, |row| snoozed_now(row, attention, now));
    for (row, order) in board.rows.into_iter().zip(orders) {
        let mut row_marks = marks_for(&row, attention, &mut snapshots, now, provider_name);
        row_marks.stale = is_stale(&row, now, filters.stale_after_days);
        row_marks.order = order;
        if (filters.changed && !row_marks.changed)
            || (filters.watched && !row_marks.watched)
            || !search.matches(&row, stale)
        {
            continue;
        }
        rows.push(row);
        marks.push(row_marks);
    }
    let can_load_more = board.pagination.can_load_more(mode);
    let remote = filters.remote(mode);
    BoardView {
        mode,
        scope,
        provider_name,
        noun,
        capabilities,
        viewer,
        generated_at: now,
        filtered_out: total - rows.len(),
        excluded_unknown_conflicts,
        rows,
        marks,
        rate: board.rate,
        truncated: board.truncated,
        can_load_more,
        attention_error: attention.storage_error.clone(),
        filters,
        authored_only: false,
        sort: Sort::Wait,
        sections: SectionOrder::default(),
        total: board.total,
        remote,
    }
}

/// One pull request in full (`prmarmot-cli pr`): the row as the board would
/// show it in Involving me, with the attention marks, and whether GitHub
/// still has it open.
pub struct PrDetail {
    pub repo: String,
    pub number: u64,
    pub noun: RequestNoun,
    pub url: String,
    pub status: prmarmot_core::board::TrackedPrStatus,
    /// Present whenever GitHub returned the PR, open or not.
    pub row: Option<BoardRow>,
    pub marks: Marks,
    pub viewer: String,
    pub generated_at: DateTime<Utc>,
    pub rate: Option<RateLimitInfo>,
}

#[allow(clippy::too_many_arguments)]
pub fn pr_detail(
    fetched: prmarmot_core::board::TrackedFetch,
    provider: &str,
    noun: RequestNoun,
    repo: &str,
    number: u64,
    fallback_url: String,
    attention: &AttentionState,
    viewer: String,
    stale_after_days: u64,
    now: DateTime<Utc>,
) -> PrDetail {
    use prmarmot_core::board::TrackedPrStatus;
    let tracked = fetched.tracked.into_iter().next();
    let status = tracked
        .as_ref()
        .map_or(TrackedPrStatus::Inaccessible, |tracked| tracked.status);
    let row = tracked.and_then(|tracked| tracked.row);
    let mut snapshots = attention.snapshots.clone();
    let marks = row
        .as_ref()
        .map(|row| {
            let mut marks = marks_for(row, attention, &mut snapshots, now, provider);
            marks.stale = is_stale(row, now, stale_after_days);
            marks
        })
        .unwrap_or_default();
    let url = row.as_ref().map_or(fallback_url, |row| row.url.clone());
    PrDetail {
        repo: repo.to_owned(),
        number,
        noun,
        url,
        status,
        row,
        marks,
        viewer,
        generated_at: now,
        rate: fetched.rate,
    }
}

/// `prmarmot-cli report`: what merged and what you opened since a moment,
/// and what still needs you now.
pub struct ReportView {
    pub since: DateTime<Utc>,
    pub scope: BoardScope,
    pub viewer: String,
    pub generated_at: DateTime<Utc>,
    pub merged: Vec<prmarmot_core::report::ReportPr>,
    pub opened: Vec<prmarmot_core::report::ReportPr>,
    /// Your open PRs in Needs action, as the board classifies them, with marks.
    pub blocked: Vec<(BoardRow, Marks)>,
    /// Your open PRs in Awaiting review: waiting on someone else, with marks.
    pub waiting: Vec<(BoardRow, Marks)>,
    /// Every open PR the board fetch returned, for the opened list's status.
    pub open_rows: Vec<BoardRow>,
    /// A search matched more than the 100 rows its list holds, or the
    /// review-read cap left rows unread: the lists are not all of it.
    pub truncated: bool,
    /// Truncated by a page limit, the reason the page-limit note gives.
    pub page_truncated: bool,
    /// Merged rows whose reviews the provider's cap left unread (Pushin).
    pub skipped_review_reads: usize,
    /// Your open PRs filled more than the one page read, so `blocked`,
    /// `waiting` and the opened list's statuses come from that page only.
    pub open_truncated: bool,
    pub rate: Option<RateLimitInfo>,
    /// The forge's word and reference sign for one change.
    pub noun: RequestNoun,
}

#[allow(clippy::too_many_arguments)]
pub fn report_view(
    report: prmarmot_core::report::ReportFetch,
    board: BoardFetch,
    since: DateTime<Utc>,
    scope: BoardScope,
    attention: &AttentionState,
    viewer: String,
    stale_after_days: u64,
    now: DateTime<Utc>,
) -> ReportView {
    let mut snapshots = attention.snapshots.clone();
    let orders = stack_orders(&board.rows, Mode::Authored, |row| {
        snoozed_now(row, attention, now)
    });
    let mut in_category = |category: prmarmot_core::board::Category| -> Vec<(BoardRow, Marks)> {
        board
            .rows
            .iter()
            .zip(&orders)
            .filter(|(row, _)| row.category == category)
            .map(|(row, order)| {
                let mut marks = marks_for(
                    row,
                    attention,
                    &mut snapshots,
                    now,
                    prmarmot_core::provider::GITHUB_NAME,
                );
                marks.stale = is_stale(row, now, stale_after_days);
                marks.order = order.clone();
                (row.clone(), marks)
            })
            .collect()
    };
    let blocked = in_category(prmarmot_core::board::Category::Action);
    let waiting = in_category(prmarmot_core::board::Category::Await);
    let truncated = report.truncated();
    let page_truncated = report.page_truncated();
    let skipped_review_reads = report.skipped_review_reads;
    ReportView {
        since,
        scope,
        viewer,
        generated_at: now,
        merged: report.merged,
        opened: report.opened,
        blocked,
        waiting,
        open_rows: board.rows,
        truncated,
        page_truncated,
        skipped_review_reads,
        open_truncated: board.truncated,
        rate: report.rate.or(board.rate),
        noun: RequestNoun::Pull,
    }
}

/// Snoozed in the app and still in effect: [`Marks::snoozed`]'s rule.
fn snoozed_now(row: &BoardRow, attention: &AttentionState, now: DateTime<Utc>) -> bool {
    attention
        .snooze(&row.id)
        .is_some_and(|snooze| !snooze.should_wake(Some(row), now))
}

pub fn marks_for(
    row: &BoardRow,
    attention: &AttentionState,
    snapshots: &mut prmarmot_core::attention::SnapshotStore,
    now: DateTime<Utc>,
    provider: &str,
) -> Marks {
    // A PR this store cannot hold (validation) simply shows as unchanged.
    let _ = snapshots.observe(row.id.clone(), Observation::from_row(row));
    let snapshot = snapshots.snapshot(&row.id);
    Marks {
        watched: attention.is_watched(&row.id),
        // A snooze whose condition is already met would be woken by the app on
        // its next refresh; don't hide the PR behind it.
        snoozed: attention
            .snooze(&row.id)
            .filter(|snooze| !snooze.should_wake(Some(row), now))
            .map(|snooze| snooze.description_utc()),
        order: StackOrder::default(),
        changed: snapshot.is_some_and(|s| s.changed_since_acknowledgement),
        changes: snapshot
            .map(|s| s.change_summary_for(provider))
            .unwrap_or_default(),
        stale: false,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A run's GitLab sign-in facts are the ones its connect learnt: a
    /// token from the environment that GitLab refused (401, from a local
    /// stand-in) is named as such, token mode with none sends nothing, and
    /// other providers carry no facts.
    #[test]
    fn a_run_keeps_what_its_gitlab_sign_in_learnt() {
        use prmarmot_core::gitlab::http::TokenOrigin;
        use prmarmot_core::gitlab::SignInMode;
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let mut buffer = [0u8; 4096];
                let _ = socket.read(&mut buffer);
                let _ = socket.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });
        let file = config::FileConfig::from_toml_str(&format!(
            "repo = \"demo-labs/atlas\"\n[auth]\nprovider = \"gitlab\"\nhost = \"{host}\"\nstore = \"file\"\n"
        ));
        let mut setup = setup(file, None, None, Some(AuthMode::Auto));
        // Made up; never a real token.
        setup.auth.inline_token = Some("fixture-only".into());
        let mut notes = SignInNotes::default();
        // The token is first sent when the run asks who is signed in.
        assert_eq!(
            connect(&setup, false, &mut notes).and_then(|session| session.login()),
            Err(GhError::GitlabNotAuthenticated)
        );
        let facts = sign_in_facts(&setup.auth, notes).expect("GitLab");
        assert_eq!(facts.host, host);
        assert_eq!(facts.mode, SignInMode::Automatic);
        assert_eq!(facts.notes.token, Some(TokenOrigin::Environment));
        assert_eq!(facts.notes.glab, None);

        setup.auth.inline_token = None;
        setup.auth.mode = AuthMode::Token;
        setup.auth.host = "127.0.0.1:9".into();
        let mut notes = SignInNotes::default();
        assert!(connect(&setup, false, &mut notes).is_err());
        let facts = sign_in_facts(&setup.auth, notes).expect("GitLab");
        assert_eq!(
            (facts.mode, facts.notes),
            (SignInMode::Token, SignInNotes::default())
        );

        // Another provider gets no facts, even for a token passed to
        // `auth login --with-token`, so its refusal keeps its own text.
        let supplied = SignInNotes {
            glab: None,
            token: Some(TokenOrigin::Supplied),
            ..SignInNotes::default()
        };
        for provider in [config::ProviderKind::Github, config::ProviderKind::Pushin] {
            setup.auth.provider = provider;
            assert_eq!(sign_in_facts(&setup.auth, SignInNotes::default()), None);
            assert_eq!(sign_in_facts(&setup.auth, supplied.clone()), None);
        }
    }

    pub fn build(
        board: BoardFetch,
        attention: &AttentionState,
        mode: Mode,
        scope: BoardScope,
        viewer: String,
        filters: Filters,
        now: DateTime<Utc>,
    ) -> BoardView {
        super::build(
            board,
            prmarmot_core::provider::GITHUB_NAME,
            RequestNoun::Pull,
            attention,
            mode,
            scope,
            viewer,
            filters,
            now,
        )
    }
    use prmarmot_core::board::{
        BoardPagination, Category, Ci, QueueProvenance, ReviewState, ReviewSummary,
    };
    use prmarmot_local::attention_state::SnoozeCondition;

    pub fn row(number: u64, category: Category) -> BoardRow {
        BoardRow {
            id: format!("PR_{number}"),
            repo: "acme/widgets".into(),
            updated_at: Some("2026-09-11T10:00:00Z".into()),
            head_oid: Some("head-1".into()),
            number,
            url: format!("https://github.com/acme/widgets/pull/{number}"),
            title: format!("Change number {number}"),
            author: Some("alice".into()),
            queue_provenance: Some(QueueProvenance::Requested),
            draft: category == Category::Draft,
            category,
            ci: Ci::Pass,
            review_state: ReviewState::Waiting,
            requested: vec!["bob".into()],
            reviews: vec![ReviewSummary {
                login: Some("carol".into()),
                state: "COMMENTED".into(),
                submitted_at: Some("2026-09-10T10:00:00Z".into()),
                bot: false,
            }],
            created_at: "2026-09-01T10:00:00Z".into(),
            note: "🟡 waiting on bob".into(),
            ..Default::default()
        }
    }

    pub fn fetch_of(rows: Vec<BoardRow>) -> BoardFetch {
        BoardFetch {
            rows,
            rate: None,
            truncated: false,
            pagination: BoardPagination::default(),
            tracked: Vec::new(),
            access: Default::default(),
            total: None,
        }
    }

    fn namespace() -> SnapshotNamespace {
        SnapshotNamespace::new("github.com", "me")
    }

    #[test]
    fn marks_reflect_the_apps_watches_snoozes_and_acknowledged_snapshots() {
        let mut attention = AttentionState::empty(namespace());
        let watched = row(1, Category::Await);
        let snoozed = row(2, Category::Await);
        let changed = row(3, Category::Action);
        attention.toggle_watch(&watched);
        attention.set_snooze(AttentionState::snooze_for(
            &snoozed,
            SnoozeCondition::Until {
                deadline: Utc::now() + chrono::Duration::hours(3),
            },
        ));
        let mut before = Observation::from_row(&changed);
        before.semantic.ci = prmarmot_core::attention::ObservedCi::Running;
        attention.snapshots.observe(&changed.id, before).unwrap();

        let view = build(
            fetch_of(vec![watched, snoozed, changed]),
            &attention,
            Mode::Authored,
            BoardScope::Repository("acme/widgets".into()),
            "me".into(),
            Filters::default(),
            Utc::now(),
        );
        assert!(view.marks[0].watched && !view.marks[0].changed);
        assert!(view.marks[1]
            .snoozed
            .as_deref()
            .is_some_and(|d| d.starts_with("Snoozed until")));
        assert!(view.marks[2].changed);
        assert_eq!(view.marks[2].changes, vec!["CI running → passing"]);
        // Read-only: the app's own snapshot still holds the old observation.
        assert!(!attention.is_changed("PR_3"));
        assert_eq!(view.snoozed_ids(), HashSet::from(["PR_2".to_string()]));
    }

    #[test]
    fn a_snooze_whose_condition_is_met_no_longer_hides_the_pr() {
        let mut attention = AttentionState::empty(namespace());
        let mut pr = row(4, Category::Await);
        pr.ci = Ci::Running;
        attention.set_snooze(AttentionState::snooze_for(
            &pr,
            AttentionState::waiting_ci(&pr),
        ));
        pr.ci = Ci::Pass;
        let view = build(
            fetch_of(vec![pr]),
            &attention,
            Mode::Authored,
            BoardScope::AllRepositories,
            "me".into(),
            Filters::default(),
            Utc::now(),
        );
        assert_eq!(view.marks[0].snoozed, None);
    }

    #[test]
    fn the_filter_query_uses_the_apps_search_grammar() {
        let attention = AttentionState::empty(namespace());
        let mut labelled = row(1, Category::Await);
        labelled.labels = vec!["help wanted".into()];
        let mut other_author = row(2, Category::Await);
        other_author.author = Some("bob".into());
        let plain = row(3, Category::Await);

        let filtered = |query: &str, rows: Vec<BoardRow>| {
            build(
                fetch_of(rows),
                &attention,
                Mode::Authored,
                BoardScope::AllRepositories,
                "me".into(),
                Filters {
                    query: Some(query.into()),
                    ..Filters::default()
                },
                Utc::now(),
            )
        };

        let rows = vec![labelled.clone(), other_author.clone(), plain.clone()];
        // A quoted qualifier value, the same one the app's search box takes.
        let view = filtered("label:\"help wanted\"", rows.clone());
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].number, 1);
        assert_eq!(view.filtered_out, 2);

        // Free words match the title, and every term must match.
        assert_eq!(filtered("number 2", rows.clone()).rows.len(), 1);
        assert_eq!(filtered("author:bob", rows.clone()).rows.len(), 1);
        assert_eq!(filtered("author:bob number 1", rows.clone()).rows.len(), 0);
        assert_eq!(filtered("repo:acme/widgets", rows.clone()).rows.len(), 3);
        // `state:` reads the reviews, the viewer's own approval included.
        let mut approved = plain.clone();
        approved.number = 4;
        approved.my_review = Some(prmarmot_core::board::ReviewVerdict::Approved);
        let with_approved = vec![labelled.clone(), approved];
        let view = filtered("state:approved", with_approved.clone());
        assert_eq!(view.rows.iter().map(|r| r.number).collect::<Vec<_>>(), [4]);
        assert_eq!(
            filtered("state:commented", with_approved.clone())
                .rows
                .len(),
            1
        );
        // `ci:` reads the CI column, `is:draft` the draft flag.
        let mut failing = plain.clone();
        failing.number = 5;
        failing.ci = prmarmot_core::board::Ci::Fail;
        failing.draft = true;
        let with_failing = vec![labelled.clone(), failing];
        let numbers = |query: &str| -> Vec<u64> {
            filtered(query, with_failing.clone())
                .rows
                .iter()
                .map(|r| r.number)
                .collect()
        };
        assert_eq!(numbers("ci:fail"), [5]);
        assert_eq!(numbers("is:draft"), [5]);
        assert_eq!(numbers("ci:fail is:conflict"), Vec::<u64>::new());
        assert_eq!(filtered("   ", rows).rows.len(), 3);
    }

    #[test]
    fn filters_keep_only_changed_or_watched_rows_and_count_the_rest() {
        let mut attention = AttentionState::empty(namespace());
        let watched = row(1, Category::Await);
        attention.toggle_watch(&watched);
        let view = build(
            fetch_of(vec![
                watched,
                row(2, Category::Await),
                row(3, Category::Draft),
            ]),
            &attention,
            Mode::Authored,
            BoardScope::AllRepositories,
            "me".into(),
            Filters {
                watched: true,
                ..Filters::default()
            },
            Utc::now(),
        );
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.filtered_out, 2);

        let view = build(
            fetch_of(vec![row(5, Category::Await)]),
            &attention,
            Mode::Authored,
            BoardScope::AllRepositories,
            "me".into(),
            Filters {
                changed: true,
                ..Filters::default()
            },
            Utc::now(),
        );
        assert!(view.rows.is_empty());
    }

    #[test]
    fn stale_marks_follow_the_configured_days_and_filter() {
        let now = DateTime::parse_from_rfc3339("2026-09-15T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let waited = |number, since: Option<&str>| {
            let mut pr = row(number, Category::Todo);
            pr.waiting_since = since.map(str::to_owned);
            pr
        };
        let rows = || {
            vec![
                waited(1, Some("2026-09-10T10:00:00Z")),
                waited(2, Some("2026-09-13T10:00:00Z")),
                waited(3, None),
            ]
        };
        let attention = AttentionState::empty(namespace());
        let view = |filters| {
            build(
                fetch_of(rows()),
                &attention,
                Mode::Review,
                BoardScope::AllRepositories,
                "me".into(),
                filters,
                now,
            )
        };
        let all = view(Filters::default());
        let stale: Vec<bool> = all.marks.iter().map(|marks| marks.stale).collect();
        assert_eq!(stale, [true, false, false]);

        let only = view(Filters {
            stale: true,
            stale_after_days: 2,
            ..Filters::default()
        });
        let numbers: Vec<u64> = only.rows.iter().map(|row| row.number).collect();
        assert_eq!(numbers, [1, 2]);
        assert_eq!(only.filtered_out, 1);
    }

    #[test]
    fn agent_keeps_the_agents_prs_and_no_agent_the_peoples() {
        let by = |number, agent| {
            let mut pr = row(number, Category::Todo);
            pr.agent = agent;
            pr
        };
        let rows = || vec![by(1, true), by(2, false), by(3, true)];
        let attention = AttentionState::empty(namespace());
        let view = |filters| {
            build(
                fetch_of(rows()),
                &attention,
                Mode::Review,
                BoardScope::AllRepositories,
                "me".into(),
                filters,
                Utc::now(),
            )
        };
        let numbers = |view: &BoardView| view.rows.iter().map(|row| row.number).collect::<Vec<_>>();
        let agents = view(Filters {
            agent: Some(true),
            ..Filters::default()
        });
        assert_eq!(numbers(&agents), [1, 3]);
        assert_eq!(agents.filtered_out, 1);
        assert_eq!(agents.local_only_terms(), ["is:agent"]);
        let people = view(Filters {
            agent: Some(false),
            query: Some("is:human".into()),
            ..Filters::default()
        });
        assert_eq!(numbers(&people), [2]);
        assert_eq!(people.local_only_terms(), ["is:human"], "said once");
        assert_eq!(numbers(&view(Filters::default())), [1, 2, 3]);
    }
}
