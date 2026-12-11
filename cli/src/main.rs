//! `prmarmot-cli`: PR Marmot's My PRs, Review queue, and All open for
//! terminals and coding agents. Same query, categorization, sections, and
//! watch/snooze state as the desktop app; no GPUI, no runtime, read-only.

// The flat public PR JSON record exceeds serde_json's default macro depth.
#![recursion_limit = "256"]

mod args;
mod auth;
mod completions;
mod render;
mod skill;
mod term;
mod until;
mod view;
mod watch;

/// The published JSON Schemas, checked against output by unit tests too.
#[cfg(test)]
#[path = "../tests/support/schema.rs"]
mod schema_check;

use std::io::Write;
use std::process::ExitCode;

use chrono::Utc;
use prmarmot_core::board::{
    carry_forward_conflicts, Mode, PageSize, TrackedFetch, TrackedPrStatus,
};
use prmarmot_core::github::GhError;
use prmarmot_local::config;
use prmarmot_local::session::Session;

use args::PrArgs;
use args::ReportArgs;
use args::{Command, EventFormat, Format, SkillAction, ViewArgs, WatchArgs};
use term::Paint;
use view::Filters;

const EXIT_GITHUB: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_AUTH: u8 = 3;
const EXIT_RATE_LIMITED: u8 = 4;
/// `watch --until`: no condition asked for can be met any more.
const EXIT_UNMET: u8 = 5;
/// `watch --timeout` passed first.
const EXIT_TIMED_OUT: u8 = 6;

type ConfigFile = Result<config::FileConfig, String>;

fn main() -> ExitCode {
    let file = config::try_load();
    let fallback = config::FileConfig::default();
    let config = file.as_ref().unwrap_or(&fallback);
    let provider = config.provider();
    match args::parse(std::env::args().skip(1), config) {
        Err(message) => {
            eprintln!("prmarmot-cli: {message}\nRun `prmarmot-cli --help` for usage.");
            ExitCode::from(EXIT_USAGE)
        }
        Ok(Command::Help) => print(&args::usage(provider)),
        Ok(Command::Version) => print(&format!("prmarmot-cli {}", env!("CARGO_PKG_VERSION"))),
        Ok(Command::View(args)) => run_view(file, args),
        Ok(Command::Watch(args)) => run_watch(file, args),
        Ok(Command::Pr(args)) => run_pr(file, args),
        Ok(Command::Report(args)) => run_report(file, args),
        Ok(Command::Auth(action, options)) => run_auth(file, provider, action, options),
        Ok(Command::Skill(SkillAction::Show)) => print(skill::SKILL_MD),
        Ok(Command::Completions(shell)) => print(shell.script()),
        Ok(Command::Skill(SkillAction::Install { dir, agent, force })) => {
            run_skill_install(dir, agent, force)
        }
    }
}

fn run_auth(
    file: ConfigFile,
    provider: config::ProviderKind,
    action: auth::Action,
    options: auth::Options,
) -> ExitCode {
    match auth::run(file, action, options, env!("CARGO_PKG_VERSION")) {
        auth::Outcome::Ok => ExitCode::SUCCESS,
        auth::Outcome::NotSignedIn => ExitCode::from(EXIT_AUTH),
        auth::Outcome::Failed(error) => fail(&error, provider.display_name()),
    }
}

fn run_skill_install(
    dir: Option<std::path::PathBuf>,
    agent: Option<skill::Agent>,
    force: bool,
) -> ExitCode {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(std::path::PathBuf::from);
    let targets = match dir {
        Some(dir) => Some(vec![(skill::expand_home(dir, home), "")]),
        None => skill::skills_dirs(
            agent.unwrap_or(skill::Agent::Claude),
            std::env::var_os("CLAUDE_CONFIG_DIR").map(Into::into),
            home,
        ),
    };
    let Some(targets) = targets else {
        eprintln!("prmarmot-cli: cannot find your home directory; pass --dir");
        return ExitCode::from(EXIT_GITHUB);
    };
    let mut failed = false;
    for (skills_dir, readers) in targets {
        match skill::install(&skills_dir, skill::SKILL_MD, force) {
            Ok((file, outcome)) => {
                let file = file.display();
                let name = skill::NAME;
                let line = match outcome {
                    skill::Outcome::Created => format!("Installed the {name} skill at {file}"),
                    skill::Outcome::Updated => format!("Updated the {name} skill at {file}"),
                    skill::Outcome::Unchanged => {
                        format!("The {name} skill at {file} is already up to date")
                    }
                };
                if readers.is_empty() {
                    write_line(&line);
                } else {
                    write_line(&format!("{line} (for {readers})"));
                }
            }
            Err(message) => {
                eprintln!("prmarmot-cli: {message}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::from(EXIT_GITHUB)
    } else {
        ExitCode::SUCCESS
    }
}

/// Write to stdout; a reader that went away (`| head`) is not an error.
fn print(text: &str) -> ExitCode {
    write_line(text);
    ExitCode::SUCCESS
}

fn write_line(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let text = text.strip_suffix('\n').unwrap_or(text);
    let _ = writeln!(stdout, "{text}").and_then(|_| stdout.flush());
}

fn exit_code_for(error: &GhError) -> u8 {
    match error {
        GhError::NotInstalled
        | GhError::NotAuthenticated
        | GhError::PushinTokenRejected
        | GhError::GitlabNotAuthenticated
        | GhError::GlabNotAuthenticated(_) => EXIT_AUTH,
        GhError::NeedsRepository => EXIT_USAGE,
        GhError::RateLimited { .. } | GhError::ProviderRateLimited { .. } => EXIT_RATE_LIMITED,
        _ => EXIT_GITHUB,
    }
}

fn fail(error: &GhError, provider: &str) -> ExitCode {
    // Server error text can reach the terminal; clean it as we do titles.
    eprintln!(
        "prmarmot-cli: {}",
        term::clean(&error.message_for(provider))
    );
    ExitCode::from(exit_code_for(error))
}

fn setup(
    file: ConfigFile,
    cli_scope: Option<prmarmot_core::board::BoardScope>,
    cli_host: Option<&str>,
    cli_auth: Option<config::AuthMode>,
) -> view::Setup {
    let setup = view::setup(file, cli_scope, cli_host, cli_auth);
    for warning in &setup.warnings {
        eprintln!("prmarmot-cli: {warning}");
    }
    setup
}

fn connect(setup: &view::Setup, public_project: bool) -> Result<(Session, String), GhError> {
    let session = view::connect(setup, public_project)?;
    let login = if session.connection == prmarmot_local::session::Connection::Anonymous {
        String::new()
    } else {
        session.login_cached()?
    };
    Ok((session, login))
}

fn resolve(
    file: ConfigFile,
    cli_scope: Option<prmarmot_core::board::BoardScope>,
    cli_host: Option<&str>,
    cli_auth: Option<config::AuthMode>,
) -> Result<(view::Setup, Session, String), (GhError, &'static str)> {
    let setup = setup(file, cli_scope, cli_host, cli_auth);
    let (session, login) =
        connect(&setup, false).map_err(|error| (error, setup.auth.provider.display_name()))?;
    Ok((setup, session, login))
}

fn run_view(file: ConfigFile, args: ViewArgs) -> ExitCode {
    let mut setup = setup(file, args.scope.clone(), args.host.as_deref(), args.auth);
    // All open is one repository's PRs; say so before asking GitHub anything.
    if args.mode == Mode::AllOpen && setup.scope.is_all() {
        eprintln!(
            "prmarmot-cli: {}",
            view::all_open_needs_repository(setup.auth.provider.noun())
        );
        return ExitCode::from(EXIT_USAGE);
    }
    let public_project =
        args.mode == Mode::AllOpen && args.scope.as_ref().and_then(|s| s.repository()).is_some();
    let (session, login) = match connect(&setup, public_project) {
        Ok(connected) => connected,
        Err(error) => return fail(&error, setup.auth.provider.display_name()),
    };
    setup.board.authored_only =
        args.authored || setup.auth.provider == config::ProviderKind::Gitlab;
    let filters = Filters {
        changed: args.changed,
        watched: args.watched,
        stale: args.stale,
        agent: args.agent,
        stale_after_days: setup.board.stale_after_days,
        agent_patterns: !setup.board.agent_authors.is_empty(),
        query: args.filter.clone(),
    };
    // A view GitHub could not answer at full pages in the last hour starts at
    // small ones, as it would in the app, instead of paying the timeout again.
    let state_host = setup.auth.provider.state_host(&setup.auth.host);
    let anonymous = session.connection == prmarmot_local::session::Connection::Anonymous;
    let small_pages_key =
        view::small_pages_key(&state_host, &login, &setup.scope, args.mode, args.authored);
    let now = Utc::now().timestamp();
    let fetched = view::fetch(
        session.provider(),
        args.mode,
        &setup.scope,
        &login,
        &setup.board,
        &filters.remote(args.mode),
        args.pages,
        if anonymous {
            PageSize::Full
        } else {
            prmarmot_local::small_pages::remembered(&small_pages_key, now)
        },
    );
    if !anonymous {
        prmarmot_local::small_pages::remember(
            &small_pages_key,
            now,
            view::gave_up(session.provider(), &fetched),
        );
    }
    let mut fetch = match fetched {
        Ok(fetch) => fetch,
        Err(error) => {
            let code = fail(&error, session.provider().display_name());
            if anonymous && matches!(error, GhError::GitlabScopeInaccessible(_)) {
                eprintln!(
                    "If this is a private project, sign in to {} and try again.",
                    session.host
                );
            }
            return code;
        }
    };
    let attention = if anonymous {
        prmarmot_local::attention_state::AttentionState::empty(
            prmarmot_core::attention::SnapshotNamespace::new(state_host, ""),
        )
    } else {
        view::attention(&state_host, &login)
    };
    // GitHub reports mergeability as UNKNOWN while it recomputes; show the
    // conflict the app saw last instead of a momentarily clean PR.
    carry_forward_conflicts(
        &mut fetch.rows,
        |id| attention.snapshots.last_conflict(id),
        args.mode,
        &login,
        &setup.board,
    );
    let mut board = view::build(
        fetch,
        session.provider().display_name(),
        session.provider().noun(),
        &attention,
        args.mode,
        setup.scope,
        login,
        filters,
        Utc::now(),
    );
    board.capabilities = session.provider().capabilities();
    board.authored_only = setup.board.authored_only;
    board.sort = args.sort;
    board.sections = setup.sections.clone();
    let format = args.format.unwrap_or(if term::stdout_is_terminal() {
        Format::Table
    } else {
        Format::Markdown
    });
    let text = match format {
        Format::Json => serde_json::to_string_pretty(&render::board_json(&board))
            .expect("board JSON is always serializable"),
        Format::Markdown => render::markdown(&board, args.snoozed),
        Format::Table => render::table(
            &board,
            term::width(),
            Paint::new(term::color_enabled(args.no_color)),
            args.snoozed,
        ),
    };
    print(&text)
}

fn run_watch(file: ConfigFile, args: WatchArgs) -> ExitCode {
    let (mut setup, session, login) =
        match resolve(file, args.scope.clone(), args.host.as_deref(), args.auth) {
            Ok(resolved) => resolved,
            Err((error, provider)) => return fail(&error, provider),
        };
    setup.board.authored_only =
        args.authored || setup.auth.provider == config::ProviderKind::Gitlab;
    let interval = args
        .interval_secs
        .map(std::time::Duration::from_secs)
        .unwrap_or_else(|| config::refresh_interval(setup.file.refresh_secs));
    let output = match args.format.unwrap_or(if term::stdout_is_terminal() {
        EventFormat::Text
    } else {
        EventFormat::Json
    }) {
        EventFormat::Json => watch::Output::Json,
        EventFormat::Text => watch::Output::Text(Paint::new(term::color_enabled(args.no_color))),
    };
    let watch_session = watch::Session {
        transport: session.provider_arc(),
        provider: setup.auth.provider,
        host: setup.auth.host.clone(),
        viewer: login,
        // A followed PR is classified as in Involving me, whatever the mode word.
        mode: if args.pr.is_some() {
            Mode::Authored
        } else {
            args.mode
        },
        scope: setup.scope,
        board: setup.board,
        interval,
        filter: watch::EventFilter {
            watched_only: args.watched,
            // A PR asked for by name is never hidden by its snooze.
            include_snoozed: args.snoozed || args.pr.is_some(),
        },
        pr: args.pr,
        until: args.until,
        timeout: args.timeout,
        max_events: args.max_events,
        output,
    };
    let provider = session.provider().display_name();
    // A condition the provider can never report would wait out --timeout:
    // refused before the watch starts, like any other usage error.
    if let Some(refused) = until::refusal(
        &watch_session.until,
        session.provider().capabilities(),
        provider,
        session.provider().noun(),
    ) {
        eprintln!("prmarmot-cli: {refused}\nRun `prmarmot-cli --help` for usage.");
        return ExitCode::from(EXIT_USAGE);
    }
    let mut stdout = std::io::stdout().lock();
    let stop = watch::run(watch_session, &mut stdout, &mut watch::SystemClock::start());
    match stop {
        watch::Stop::Failed(error) => fail(&error, provider),
        stop => ExitCode::from(watch_exit_code(&stop)),
    }
}

/// `prmarmot-cli pr OWNER/NAME#N`: resolve the id, fetch that one PR the way
/// `watch --pr` does, and print it in full.
fn run_pr(file: ConfigFile, args: PrArgs) -> ExitCode {
    let (setup, session, login) = match resolve(file, None, args.host.as_deref(), args.auth) {
        Ok(resolved) => resolved,
        Err((error, provider)) => return fail(&error, provider),
    };
    let transport = session.provider();
    // A PR GitHub doesn't return still gets its document (status
    // inaccessible, pr null), so a `--json` reader sees why; the exit is 1.
    let mut fetched = match transport.resolve_pr(&args.pr.repo, args.pr.number) {
        Ok(id) => match transport.fetch_tracked(&[id], &login, &setup.board) {
            Ok(fetched) => fetched,
            Err(error) => return fail(&error, transport.display_name()),
        },
        Err(GhError::PullRequestNotFound(_)) => TrackedFetch {
            tracked: Vec::new(),
            rate: None,
            access: Default::default(),
        },
        Err(error) => return fail(&error, transport.display_name()),
    };
    let attention = view::attention(&setup.auth.provider.state_host(&setup.auth.host), &login);
    for tracked in &mut fetched.tracked {
        if let Some(row) = tracked.row.as_mut() {
            carry_forward_conflicts(
                std::slice::from_mut(row),
                |id| attention.snapshots.last_conflict(id),
                Mode::Authored,
                &login,
                &setup.board,
            );
        }
    }
    let detail = view::pr_detail(
        fetched,
        transport.display_name(),
        transport.noun(),
        &args.pr.repo,
        args.pr.number,
        setup
            .auth
            .provider
            .pr_url(&setup.auth.host, &args.pr.repo, args.pr.number),
        &attention,
        login,
        setup.board.stale_after_days,
        Utc::now(),
    );
    let format = args.format.unwrap_or(if term::stdout_is_terminal() {
        Format::Table
    } else {
        Format::Markdown
    });
    let text = match format {
        Format::Json => serde_json::to_string_pretty(&render::pr_document_json(&detail))
            .expect("PR JSON is always serializable"),
        Format::Markdown => render::pr_markdown(&detail),
        Format::Table => render::pr_text(&detail, Paint::new(term::color_enabled(args.no_color))),
    };
    let printed = print(&text);
    if detail.status == TrackedPrStatus::Inaccessible {
        eprintln!(
            "prmarmot-cli: {}{}{} not found, or this token cannot see it",
            args.pr.repo,
            detail.noun.prefix(),
            args.pr.number
        );
        return ExitCode::from(1);
    }
    printed
}

/// `prmarmot-cli report --since`: one report request (merged, opened) and
/// one board fetch of your open PRs (still needs you), then one document.
fn run_report(file: ConfigFile, args: ReportArgs) -> ExitCode {
    let (mut setup, session, login) =
        match resolve(file, args.scope.clone(), args.host.as_deref(), args.auth) {
            Ok(resolved) => resolved,
            Err((error, provider)) => return fail(&error, provider),
        };
    // Across every repository the board is your PRs, not everything
    // involving you: "still needs you" is about your own work.
    setup.board.authored_only = true;
    let now = Utc::now();
    let since = args.since.resolve(now);
    let transport = session.provider();
    let report = match transport.fetch_report(&setup.scope, &login, since) {
        Ok(report) => report,
        Err(error) => return fail(&error, transport.display_name()),
    };
    let state_host = setup.auth.provider.state_host(&setup.auth.host);
    let small_pages_key =
        view::small_pages_key(&state_host, &login, &setup.scope, Mode::Authored, true);
    let fetched = view::fetch(
        transport,
        Mode::Authored,
        &setup.scope,
        &login,
        &setup.board,
        &prmarmot_core::search::RemoteFilter::default(),
        1,
        prmarmot_local::small_pages::remembered(&small_pages_key, now.timestamp()),
    );
    prmarmot_local::small_pages::remember(
        &small_pages_key,
        now.timestamp(),
        view::gave_up(transport, &fetched),
    );
    let mut board = match fetched {
        Ok(fetch) => fetch,
        Err(error) => return fail(&error, transport.display_name()),
    };
    let attention = view::attention(&state_host, &login);
    carry_forward_conflicts(
        &mut board.rows,
        |id| attention.snapshots.last_conflict(id),
        Mode::Authored,
        &login,
        &setup.board,
    );
    let mut view = view::report_view(
        report,
        board,
        since,
        setup.scope.clone(),
        &attention,
        login,
        setup.board.stale_after_days,
        now,
    );
    view.noun = transport.noun();
    let format = args.format.unwrap_or(if term::stdout_is_terminal() {
        Format::Table
    } else {
        Format::Markdown
    });
    let text = match format {
        Format::Json => serde_json::to_string_pretty(&render::report_json(&view))
            .expect("report JSON is always serializable"),
        Format::Markdown => render::report_markdown(&view),
        Format::Table => render::report_text(&view, Paint::new(term::color_enabled(args.no_color))),
    };
    print(&text)
}

fn watch_exit_code(stop: &watch::Stop) -> u8 {
    match stop {
        watch::Stop::Done | watch::Stop::Met => 0,
        watch::Stop::Failed(error) => exit_code_for(error),
        watch::Stop::Unmet => EXIT_UNMET,
        watch::Stop::TimedOut => EXIT_TIMED_OUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_the_app() {
        let manifest = include_str!("../../Cargo.toml");
        let app_version = manifest
            .lines()
            .skip_while(|line| line.trim() != "[package]")
            .find_map(|line| line.strip_prefix("version = "))
            .map(|value| value.trim().trim_matches('"'))
            .expect("root Cargo.toml has a package version");
        assert_eq!(env!("CARGO_PKG_VERSION"), app_version);
    }

    #[test]
    fn github_failures_map_to_documented_exit_codes() {
        assert_eq!(exit_code_for(&GhError::NotInstalled), EXIT_AUTH);
        assert_eq!(exit_code_for(&GhError::NotAuthenticated), EXIT_AUTH);
        assert_eq!(
            exit_code_for(&GhError::RateLimited {
                reset_epoch: None,
                retry_after_secs: None,
            }),
            EXIT_RATE_LIMITED
        );
        assert_eq!(
            exit_code_for(&GhError::Network("timeout".into())),
            EXIT_GITHUB
        );
        assert_eq!(exit_code_for(&GhError::NeedsRepository), EXIT_USAGE);
        assert!(args::usage(config::ProviderKind::Github)
            .contains("0 ok, 1 GitHub, network, or file error, 2 usage error"));
    }

    #[test]
    fn rate_limit_display_names_the_forge_without_changing_the_exit_code() {
        for (reset_epoch, retry_after_secs, suffix) in [
            (Some(99), Some(2), " (retry after 2s)"),
            (Some(99), None, " (resets at epoch 99)"),
            (None, None, ""),
        ] {
            let github = GhError::RateLimited {
                reset_epoch,
                retry_after_secs,
            };
            let pushin = GhError::ProviderRateLimited {
                provider: "Pushin",
                reset_epoch,
                retry_after_secs,
            };
            assert_eq!(github.to_string(), format!("GitHub rate limited{suffix}"));
            assert_eq!(pushin.to_string(), format!("Pushin rate limited{suffix}"));
            assert_eq!(exit_code_for(&pushin), EXIT_RATE_LIMITED);
        }
    }

    #[test]
    fn a_watch_ends_with_the_exit_code_its_help_documents() {
        assert_eq!(watch_exit_code(&watch::Stop::Done), 0);
        assert_eq!(watch_exit_code(&watch::Stop::Met), 0);
        assert_eq!(watch_exit_code(&watch::Stop::Unmet), 5);
        assert_eq!(watch_exit_code(&watch::Stop::TimedOut), 6);
        assert_eq!(
            watch_exit_code(&watch::Stop::Failed(GhError::NotAuthenticated)),
            EXIT_AUTH
        );
        let help = args::usage(config::ProviderKind::Github);
        assert!(help.contains("5 --until can no longer be met"));
        assert!(help.contains("6 --timeout reached"));
    }
}
