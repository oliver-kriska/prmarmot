//! Command-line parsing. Hand-rolled like the app's: a handful of flags does
//! not justify a parser dependency, and the grammar stays easy to test.

use std::path::PathBuf;
use std::time::Duration;

use prmarmot_core::board::{BoardScope, Mode, MAX_PAGES_PER_ALIAS};
use prmarmot_core::layout::Sort;

use crate::auth;
use crate::completions::Shell;
use crate::skill::Agent;
use crate::until::{parse_duration, Condition};
use prmarmot_core::github::rate_limit::MIN_REFRESH_SECS;
use prmarmot_local::config::{self, AuthMode, FileConfig, ProviderKind};

pub const USAGE: &str = "\
prmarmot-cli — PR Marmot's views for terminals and coding agents

Usage:
  prmarmot-cli mine   [options]          PRs you authored (My PRs); with --all-repos,
                                         every open PR involving you (Involving me)
                                         unless --authored
  prmarmot-cli review [options]          PRs waiting for your review (Review queue)
  prmarmot-cli all    [options]          Every open PR in one repository (All open);
                                         needs --repo
  prmarmot-cli watch  [mine|review] [options]
                                         Poll and print what changes, one event per line
  prmarmot-cli watch --pr OWNER/NAME#N   Follow one pull request until it merges or closes
  prmarmot-cli watch --pr OWNER/NAME#N --until ci-pass [--timeout 30m]
                                         Wait for a condition instead of polling in a loop
  prmarmot-cli pr OWNER/NAME#N [options]  One pull request in full: its Note and the
                                         evidence behind it, reviews, checks, and wait
  prmarmot-cli report [--since 1d] [options]
                                         Standup Markdown: merged, opened, still needs you
                                         (--since takes 12h, 3d, 1w, or YYYY-MM-DD; default 1d)
  prmarmot-cli auth login [--with-token] Sign in to GitHub without the `gh` CLI
  prmarmot-cli auth status               Show which account and token this machine uses
  prmarmot-cli auth logout [--yes]       Remove the account in use: its stored token,
                                         watches and snoozes, reading places, and saved
                                         boards; asks first
  prmarmot-cli skill                     Print the coding-agent skill (SKILL.md)
  prmarmot-cli skill install [--agent AGENT | --dir DIR] [--force]
                                         Install it as a user-level skill
  prmarmot-cli completions SHELL         Print a completion script for bash, zsh, or fish

Sign-in (default: --auth > PRMARMOT_AUTH > [auth] mode > auto):
      --auth MODE           auto (PRMARMOT_TOKEN, a pasted token, the GitHub
                            CLI login, then a device-flow sign-in), gh,
                            device, or token
      --host HOST           github.com (default) or a GitHub Enterprise Server host

Scope (default: --repo/--all-repos > PRMARMOT_REPO/PRMARMOT_SCOPE > config file):
      --repo OWNER/NAME     One repository
      --all-repos           Every repository involving you
      --authored            With `mine --all-repos`: only PRs you authored (My PRs)

View options:
  -f, --format FORMAT       table | markdown | json
                            (default: table on a terminal, markdown when piped)
      --json                Same as --format json
      --changed             Only PRs changed since you last looked in PR Marmot
      --watched             Only PRs you watch in PR Marmot
      --stale               Only PRs that have waited stale_after_days (default 3)
                            or longer for a reviewer
      --agent               Only PRs opened by a coding agent or bot (GitHub's
                            Bot accounts, plus config agent_authors)
      --no-agent            Only PRs a person opened
      --filter QUERY        Only PRs matching the app's search box: words match the
                            number, repository, title, author, labels, linked issue
                            and Note; label:NAME, author:LOGIN, repo:OWNER/NAME,
                            is:stale, is:agent, is:human, is:draft and
                            is:conflict match a whole field; state:approved,
                            state:changes, state:commented, state:waiting and
                            state:none match the PR's review state, your own
                            standing review included; ci:pass, ci:fail,
                            ci:running, ci:none and ci:hidden match the CI
                            column; quote a value that has spaces; every term
                            must match, except that one of several author:,
                            repo:, state: or ci: terms is enough. With `all`, GitHub matches label: and
                            author: across the whole repository; other terms
                            check only the loaded PRs
      --snoozed             Show snoozed PRs instead of collapsing them
      --sort ORDER          Order inside each section: wait (default: longest
                            wait first), updated (most recently updated on
                            GitHub first, stacks kept whole) or, in review,
                            smallest (Small, then Medium, then Large changes;
                            see the size band in the README)
      --pages N             Result pages to load per queue, 1-5 (default 1)
      --no-color            Plain text (also honors NO_COLOR)

Watch options:
  -f, --format FORMAT       text | json (default: text on a terminal, JSON lines when piped)
      --json                Same as --format json
      --interval SECONDS    Poll interval, at least 30 (default: refresh_secs, 300)
      --events N            Exit after N change events
      --watched             Only events for PRs you watch in PR Marmot
      --snoozed             Include events for snoozed PRs
      --pr OWNER/NAME#N     One pull request (or its URL), in any repository; the watch
                            ends with a `removed` event when it merges, closes, or
                            becomes inaccessible. Not combined with scope, --watched,
                            or --authored
      --until CONDITION     With --pr: stop with an `until` event once the PR is
                            ci-pass (check rollup green; no checks never is),
                            approved (GitHub's review decision; without branch
                            protection, the latest reviews, yours included, approve
                            and none request changes; a later comment keeps an
                            approval), mergeable (approved, CI green,
                            no conflict, not a draft, nothing blocking), or merged.
                            Repeat or comma-separate for any of them. A merge meets
                            any of them (the `until` event then names merged). Checked
                            on every poll, the first included; not with --events
      --timeout DURATION    With --pr: give up after 90s, 30m, 2h, 1h30m, ...

Auth options:
      --host HOST           The host to sign in to (default github.com)
      --client-id ID        The OAuth client ID for that host; the device flow
                            has no client secret, so this value is public
      --with-token          Read a personal access token from standard input
                            instead of running the device flow
      --yes                 With logout: remove without asking. Required when
                            there is no terminal to ask on

Skill install options:
      --agent AGENT         claude (default): $CLAUDE_CONFIG_DIR/skills or ~/.claude/skills
                            agents: ~/.agents/skills, read by Codex, Copilot, Cursor,
                            Gemini CLI, OpenCode, and Amp (their names work too)
                            all: both
      --dir DIR             Any other skills directory
      --force               Replace a copy that differs or is a symlink

  -h, --help                Show this help
  -V, --version             Show the version

Exit codes: 0 ok, 1 GitHub, network, or file error, 2 usage error,
            3 gh missing or not signed in, 4 rate limited,
            5 --until can no longer be met (CI failed, changes requested, or the
              PR closed without merging or became inaccessible),
            6 --timeout reached.

Reads ~/.config/prmarmot/config.toml and PR Marmot's watch/snooze state, never
writes them (except `auth login`, which stores a token, and `auth logout`,
which removes it with the account's watches, reading places, and saved boards).
Authentication comes from PRMARMOT_TOKEN or a token pasted with `auth login
--with-token`, else the GitHub CLI login (`gh auth login`), else signing in
here with `prmarmot-cli auth login`.";

pub fn usage(provider: ProviderKind) -> String {
    let (host, scope, sign_in) = match provider {
        ProviderKind::Gitlab => (
            "gitlab.com or a self-managed host",
            "Use --repo GROUP/PROJECT (nested projects allowed). For mine or review,\nuse --repo group:GROUP or --all-repos (authored MRs or requested reviews).\nFor pr and watch --pr, use PROJECT!IID or an HTTPS merge request URL on the configured host.",
            "Auto uses PRMARMOT_GITLAB_TOKEN, then a stored read_api token, then a glab login\nfor this host. Without any of these, `all --repo GROUP/PROJECT` can read a public project.\nUse --auth glab or --auth token to select one sign-in method explicitly.",
        ),
        ProviderKind::Pushin => (
            "pushin.eu",
            "Select one repository with --repo OWNER/NAME; --all-repos is unavailable.",
            "Use a Pushin personal access token.",
        ),
        _ => return USAGE.to_owned(),
    };
    let name = provider.display_name();
    let reference = pr_reference(provider == ProviderKind::Gitlab);
    let noun = provider.noun().short();
    let served = provider_filters(capabilities(provider), noun);
    // GitLab keeps merge requests in projects; the others in repositories.
    let place = provider.noun().choose("repository", "project");
    // Both GitLab and Pushin have the standup report.
    let report = "\n  prmarmot-cli report [--since 1d] [options]\n                                         Standup: merged, opened, still needs you";
    format!(
        "\
prmarmot-cli — PR Marmot's views for {name}

Usage:
  prmarmot-cli mine   [options]          {noun}s you authored
  prmarmot-cli review [options]          Review queue
  prmarmot-cli all    [options]          Every open {noun} in one {place}
  prmarmot-cli pr {reference} [options]  One {noun} in full{report}
  prmarmot-cli watch [mine|review] [options]
  prmarmot-cli watch --pr {reference} [--until CONDITION] [--timeout 30m]
  prmarmot-cli auth login --with-token   Read and store a token from standard input
  prmarmot-cli auth status               Check sign-in
  prmarmot-cli auth logout [--yes]       Remove the account in use: its stored token,
                                         watches, reading places, and saved boards
  prmarmot-cli skill [install [--agent AGENT | --dir DIR] [--force]]
  prmarmot-cli completions bash|zsh|fish

{scope}

Sign-in: --host HOST ({host}); --auth MODE ({}).
{sign_in}
Set {} or run `prmarmot-cli auth login --with-token`.

Views: -f, --format table|markdown|json; --json; --no-color.
  --watched, --changed, --snoozed       PR Marmot's local attention state
  --filter QUERY                        Words, label:, author:, repo:, is:, state: or ci:
{filters}
{sort}
  --pages N                             Load 1–{pages} pages per queue (default 1)

Watch: -f, --format text|json; --json; --no-color; --watched; --snoozed.
  --interval SECONDS                    Poll interval, at least 30 seconds
  --events N                            Stop after N change events
  --until CONDITION                     With --pr: {until}
  --timeout DURATION                    With --pr: e.g. 90s, 30m or 2h

-h, --help: show help. -V, --version: show version.
Exit codes: 0 ok, 1 provider/network/file error, 2 usage error, 3 sign-in error,
            4 rate limited, 5 --until can no longer be met, 6 --timeout reached.",
        provider.auth_mode_choices(),
        provider.token_env(),
        filters = served.filters,
        until = served.until,
        sort = served.sort,
        pages = page_bound(name),
    )
}

/// What a provider serves, for its help (GitHub's help is [`USAGE`]).
fn capabilities(provider: ProviderKind) -> prmarmot_core::provider::Capabilities {
    use prmarmot_core::provider::Capabilities;
    match provider {
        ProviderKind::Gitlab => Capabilities::GITLAB,
        ProviderKind::Pushin => Capabilities::PUSHIN,
        ProviderKind::Github | ProviderKind::Unsupported => Capabilities::GITHUB,
    }
}

/// The help's filter and `--until` lines, naming only the options and
/// values the provider can serve. `--authored` is left out: neither other
/// provider has an Involving me view for it to narrow (GitLab's mine is
/// always authored-only; Pushin has no all-repositories scope).
struct ServedHelp {
    filters: String,
    until: &'static str,
    sort: String,
}

fn provider_filters(capabilities: prmarmot_core::provider::Capabilities, noun: &str) -> ServedHelp {
    let pad = |text: &str| format!("{text:<40}");
    let mut is = Vec::new();
    if capabilities.review_request_times {
        is.push("is:stale");
    }
    is.push("is:draft");
    if capabilities.mergeability {
        is.push("is:conflict");
    }
    let is_values = if capabilities.bot_identity {
        is.extend(["is:agent", "is:human"]);
        join_or(&is)
    } else {
        format!("{}, or is:agent with agent_authors set", is.join(", "))
    };
    let states = if capabilities.reviewer_requests {
        "approved, changes, commented, waiting or none"
    } else {
        "approved, changes, commented or none"
    };
    let mut lines = vec![
        format!("{}{is_values}", pad("")),
        format!("{}state:{states}", pad("")),
    ];
    if capabilities.review_request_times {
        lines.push(format!(
            "{}Only {noun}s waiting stale_after_days for a reviewer",
            pad("  --stale")
        ));
    }
    if capabilities.bot_identity {
        lines.push(format!(
            "{}Only {noun}s a coding agent or bot opened, or a person's",
            pad("  --agent, --no-agent")
        ));
    } else {
        lines.push(format!(
            "{}Only {noun}s whose author matches agent_authors",
            pad("  --agent")
        ));
        lines.push(format!("{}(requires agent_authors in the config)", pad("")));
    }
    ServedHelp {
        // Smallest first needs a change's size.
        sort: if capabilities.change_size {
            "  --sort wait|updated|smallest           Smallest first applies to the review queue"
                .to_owned()
        } else {
            format!(
                "{}Longest wait (default) or latest update first",
                pad("  --sort wait|updated")
            )
        },
        filters: lines.join("\n"),
        until: if capabilities.mergeability {
            "ci-pass, approved, mergeable or merged"
        } else {
            "ci-pass, approved or merged"
        },
    }
}

/// Why `--sort` asks for an order the provider can't serve (Smallest first
/// without change sizes), refused before any request; `None` when served.
fn unserved_sort(sort: Sort, provider: ProviderKind) -> Option<String> {
    (sort == Sort::Smallest && !capabilities(provider).change_size).then(|| {
        format!(
            "{} doesn't report {} sizes. Use --sort wait or --sort updated.",
            provider.display_name(),
            provider.noun().short()
        )
    })
}

/// The most pages a queue loads for the provider named `provider_name`:
/// Pushin's board stops at its own bound, every other provider at
/// [`MAX_PAGES_PER_ALIAS`]. The footer and the help name this number, so
/// neither offers pages the provider won't load.
pub(crate) fn page_bound(provider_name: &str) -> u8 {
    if provider_name == prmarmot_core::provider::PUSHIN_NAME {
        prmarmot_core::pushin::MAX_BOARD_PAGES
    } else {
        MAX_PAGES_PER_ALIAS
    }
}

/// "a, b or c".
fn join_or(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Table,
    Markdown,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventFormat {
    Text,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewArgs {
    pub mode: Mode,
    pub scope: Option<BoardScope>,
    /// `--authored`: all-repositories My PRs lists only your PRs.
    pub authored: bool,
    /// `None` picks by whether stdout is a terminal.
    pub format: Option<Format>,
    pub changed: bool,
    pub watched: bool,
    pub stale: bool,
    /// `--agent` / `--no-agent`: only agent-authored PRs, or only a person's.
    pub agent: Option<bool>,
    pub snoozed: bool,
    /// `--filter`: the app's search grammar over the loaded rows; All open
    /// also sends its `label:` and `author:` terms to GitHub.
    pub filter: Option<String>,
    /// `--sort`: the order inside each section; `smallest` is the review
    /// queue's only.
    pub sort: Sort,
    pub pages: u8,
    pub no_color: bool,
    /// `--host`: overrides the configured GitHub host.
    pub host: Option<String>,
    /// `--auth`: overrides how this run gets a token.
    pub auth: Option<AuthMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchArgs {
    pub mode: Mode,
    pub scope: Option<BoardScope>,
    pub authored: bool,
    pub pr: Option<PrRef>,
    /// `--until`, any-of, in the order given; empty = follow until it closes.
    pub until: Vec<Condition>,
    pub timeout: Option<Duration>,
    pub format: Option<EventFormat>,
    pub interval_secs: Option<u64>,
    pub max_events: Option<u64>,
    pub watched: bool,
    pub snoozed: bool,
    pub no_color: bool,
    pub host: Option<String>,
    pub auth: Option<AuthMode>,
}

/// `watch --pr`: one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRef {
    pub repo: String,
    pub number: u64,
}

/// `prmarmot-cli report --since`: how far back the report looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    /// `12h`, `3d`, `1w`: this long before now.
    Ago(Duration),
    /// `YYYY-MM-DD`: from the start of that day, local time.
    Date(chrono::NaiveDate),
}

/// The longest `--since` span: a century (36,525 days). Longer is a typo,
/// and it keeps every accepted span inside what chrono can subtract from now.
const MAX_SINCE_HOURS: u64 = 36_525 * 24;
const MAX_SINCE: Duration = Duration::from_secs(MAX_SINCE_HOURS * 60 * 60);

impl Since {
    pub const DEFAULT: Since = Since::Ago(Duration::from_secs(24 * 60 * 60));

    pub fn parse(value: &str) -> Result<Since, String> {
        let value = value.trim();
        if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
            return Ok(Since::Date(date));
        }
        let invalid =
            || format!("--since needs 12h, 3d, 1w, or a date such as 2026-10-01, got: {value}");
        let (digits, unit) = value.split_at(
            value
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .len(),
        );
        let count: u64 = digits.parse().map_err(|_| invalid())?;
        if count == 0 {
            return Err(invalid());
        }
        let hours = match unit {
            "h" => Some(count),
            "d" => count.checked_mul(24),
            "w" => count.checked_mul(24 * 7),
            _ => return Err(invalid()),
        }
        .filter(|hours| *hours <= MAX_SINCE_HOURS)
        .ok_or_else(invalid)?;
        // At most MAX_SINCE_HOURS, so the seconds cannot overflow.
        Ok(Since::Ago(Duration::from_secs(hours * 60 * 60)))
    }

    /// The moment the report starts at.
    pub fn resolve(self, now: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
        use chrono::TimeZone;
        match self {
            // `parse` never makes a span past MAX_SINCE; one built in code
            // reaches back the full century, never collapsing to now.
            Since::Ago(duration) => {
                let span = chrono::Duration::from_std(duration.min(MAX_SINCE))
                    .expect("a century fits in chrono::Duration");
                now.checked_sub_signed(span)
                    .unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC)
            }
            Since::Date(date) => {
                let midnight = date.and_hms_opt(0, 0, 0).expect("midnight exists");
                chrono::Local
                    .from_local_datetime(&midnight)
                    .single()
                    .map_or_else(
                        || chrono::Utc.from_utc_datetime(&midnight),
                        |local| local.with_timezone(&chrono::Utc),
                    )
            }
        }
    }
}

/// `prmarmot-cli report`: what merged, what you opened, what still needs you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportArgs {
    pub since: Since,
    pub scope: Option<BoardScope>,
    /// `None` picks by whether stdout is a terminal.
    pub format: Option<Format>,
    pub no_color: bool,
    pub host: Option<String>,
    pub auth: Option<AuthMode>,
}

/// `prmarmot-cli pr OWNER/NAME#N`: one pull request in full.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrArgs {
    pub pr: PrRef,
    /// `None` picks by whether stdout is a terminal.
    pub format: Option<Format>,
    pub no_color: bool,
    pub host: Option<String>,
    pub auth: Option<AuthMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillAction {
    Show,
    Install {
        dir: Option<PathBuf>,
        agent: Option<Agent>,
        force: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    View(ViewArgs),
    Watch(WatchArgs),
    Pr(PrArgs),
    Report(ReportArgs),
    Auth(auth::Action, auth::Options),
    Skill(SkillAction),
    Completions(Shell),
    Help,
    Version,
}

pub fn parse(args: impl IntoIterator<Item = String>, file: &FileConfig) -> Result<Command, String> {
    let provider = file.provider();
    let gitlab = provider == ProviderKind::Gitlab;
    // `--flag=value` is accepted everywhere a value is.
    let mut tokens = Vec::new();
    for arg in args {
        match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                tokens.push(flag.to_owned());
                tokens.push(value.to_owned());
            }
            _ => tokens.push(arg),
        }
    }
    if tokens.iter().any(|t| t == "-h" || t == "--help") {
        return Ok(Command::Help);
    }
    if tokens.iter().any(|t| t == "-V" || t == "--version") {
        return Ok(Command::Version);
    }
    let mut tokens = tokens.into_iter().peekable();
    let Some(command) = tokens.next() else {
        return Ok(Command::Help);
    };
    let watch = match command.as_str() {
        "help" => return Ok(Command::Help),
        "auth" => return parse_auth(tokens),
        "skill" => return parse_skill(tokens),
        "completions" => return parse_completions(tokens),
        "pr" => return parse_pr_command(tokens, file),
        "report" => return parse_report(tokens, provider),
        "watch" => true,
        _ => false,
    };
    let mode = if watch {
        match tokens.peek().map(String::as_str) {
            Some(word) if !word.starts_with('-') => {
                let mode = parse_mode(word)?;
                if mode == Mode::AllOpen {
                    let noun = provider.noun().short();
                    return Err(format!(
                        "watch follows `mine` or `review`, not `{word}`: every open {noun} in a \
                         repository would be a stream of notifications. Use `watch --pr \
                         {}` to follow one {noun}",
                        pr_reference(gitlab)
                    ));
                }
                tokens.next();
                mode
            }
            _ => Mode::Authored,
        }
    } else {
        parse_mode(&command)?
    };

    let mut scope = None;
    let mut authored = false;
    let mut pr = None;
    let mut format = None;
    let mut changed = false;
    let mut watched = false;
    let mut stale = false;
    let mut agent = None;
    let mut snoozed = false;
    let mut filter = None;
    let mut sort = Sort::Wait;
    let mut pages = None;
    let mut no_color = false;
    let mut interval_secs = None;
    let mut max_events = None;
    let mut host = None;
    let mut auth = None;
    let mut until: Vec<Condition> = Vec::new();
    let mut timeout = None;

    while let Some(flag) = tokens.next() {
        let mut value = |name: &str| tokens.next().ok_or_else(|| format!("{name} needs a value"));
        match flag.as_str() {
            "--repo" => {
                scope = Some(BoardScope::Repository(parse_repo(
                    &value("--repo")?,
                    gitlab,
                    mode != Mode::AllOpen,
                )?))
            }
            "--all-repos" => scope = Some(BoardScope::AllRepositories),
            "--authored" if mode == Mode::Authored => authored = true,
            "--authored" => {
                return Err(format!(
                    "--authored applies to `mine`, not `{}`",
                    command_name(mode)
                ))
            }
            "-f" | "--format" => format = Some(value("--format")?),
            "--json" => format = Some("json".into()),
            "--watched" => watched = true,
            "--snoozed" => snoozed = true,
            "--no-color" => no_color = true,
            "--host" => host = Some(value("--host")?),
            "--auth" => {
                let word = value("--auth")?;
                auth = Some(parse_auth_mode(&word, provider)?);
            }
            "--changed" if !watch => changed = true,
            "--stale" if !watch => stale = true,
            "--agent" if !watch => agent = Some(true),
            "--no-agent" if !watch => agent = Some(false),
            "--filter" if !watch => filter = Some(value("--filter")?),
            "--pages" if !watch => pages = Some(parse_pages(&value("--pages")?)?),
            "--sort" if watch => {
                return Err("--sort applies to `mine`, `review` and `all`, not `watch`".into())
            }
            "--sort" => {
                sort = parse_sort(&value("--sort")?)?;
                if !sort.applies_to(mode) {
                    return Err(format!(
                        "--sort {} applies to `review`, not `{}`",
                        sort.key(),
                        command_name(mode)
                    ));
                }
                if let Some(refused) = unserved_sort(sort, provider) {
                    return Err(refused);
                }
            }
            "--interval" if watch => {
                interval_secs = Some(parse_interval(
                    &value("--interval")?,
                    provider.display_name(),
                )?)
            }
            "--events" if watch => max_events = Some(parse_events(&value("--events")?)?),
            "--pr" if watch => pr = Some(parse_pr(&value("--pr")?, gitlab)?),
            "--pr" => return Err("--pr applies to `watch`".into()),
            "--until" if watch => {
                let words = value("--until")?;
                let mut words = words.split(',').filter(|w| !w.trim().is_empty()).peekable();
                if words.peek().is_none() {
                    return Err(
                        "--until needs a condition: ci-pass, approved, mergeable, or merged".into(),
                    );
                }
                for word in words {
                    let condition = Condition::parse(word)?;
                    if !until.contains(&condition) {
                        until.push(condition);
                    }
                }
            }
            "--timeout" if watch => timeout = Some(parse_duration(&value("--timeout")?)?),
            "--until" | "--timeout" => {
                return Err(format!("{flag} applies to `watch --pr`"));
            }
            "--changed" | "--stale" | "--agent" | "--no-agent" | "--pages" | "--filter" => {
                return Err(format!(
                    "{flag} applies to `mine`, `review`, and `all`, not `watch`"
                ))
            }
            "--interval" | "--events" => {
                return Err(format!("{flag} applies to `watch`"));
            }
            other if other.starts_with('-') => return Err(format!("unknown option: {other}")),
            other => return Err(format!("unexpected argument: {other}")),
        }
    }

    if pr.is_some() && (scope.is_some() || watched || authored) {
        return Err(format!(
            "--pr follows one {}; drop --repo, --all-repos, --watched, and --authored",
            provider.noun().long()
        ));
    }

    if (!until.is_empty() || timeout.is_some()) && pr.is_none() {
        return Err(format!(
            "--until and --timeout need --pr {}",
            pr_reference(gitlab)
        ));
    }
    if !until.is_empty() && max_events.is_some() {
        return Err("--until and --events both end the watch; pass one".into());
    }

    if watch {
        let format = match format.as_deref() {
            None => None,
            Some("text") => Some(EventFormat::Text),
            Some("json") | Some("jsonl") | Some("ndjson") => Some(EventFormat::Json),
            Some(other) => return Err(format!("unknown watch format: {other} (use text or json)")),
        };
        Ok(Command::Watch(WatchArgs {
            mode,
            scope,
            authored,
            pr: pr
                .map(|pr| check_pr_host(pr, file, host.as_deref()))
                .transpose()?,
            until,
            timeout,
            format,
            interval_secs,
            max_events,
            watched,
            snoozed,
            no_color,
            host,
            auth,
        }))
    } else {
        let format = format.as_deref().map(parse_format).transpose()?;
        Ok(Command::View(ViewArgs {
            mode,
            scope,
            authored,
            format,
            changed,
            watched,
            stale,
            agent,
            snoozed,
            filter,
            sort,
            pages: pages.unwrap_or(1),
            no_color,
            host,
            auth,
        }))
    }
}

fn parse_format(word: &str) -> Result<Format, String> {
    match word {
        "table" => Ok(Format::Table),
        "markdown" | "md" => Ok(Format::Markdown),
        "json" => Ok(Format::Json),
        other => Err(format!(
            "unknown format: {other} (use table, markdown, or json)"
        )),
    }
}

/// `pr OWNER/NAME#N` (or the PR's URL), with the view options that apply to
/// one PR. `--pr` is accepted too, as `watch` spells it.
fn parse_pr_command(
    mut tokens: impl Iterator<Item = String>,
    file: &FileConfig,
) -> Result<Command, String> {
    let provider = file.provider();
    let gitlab = provider == ProviderKind::Gitlab;
    let mut pr = None;
    let mut format = None;
    let mut no_color = false;
    let mut host = None;
    let mut auth = None;
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "-f" | "--format" => {
                let word = tokens.next().ok_or("--format needs a value")?;
                format = Some(parse_format(&word)?);
            }
            "--json" => format = Some(Format::Json),
            "--no-color" => no_color = true,
            "--host" => host = Some(tokens.next().ok_or("--host needs a value")?),
            "--auth" => {
                let word = tokens.next().ok_or("--auth needs a value")?;
                auth = Some(parse_auth_mode(&word, provider)?);
            }
            "--pr" => {
                let value = tokens.next().ok_or("--pr needs a value")?;
                pr = Some(parse_pr(&value, gitlab)?);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option for `pr`: {other}"))
            }
            other if pr.is_none() => {
                pr = Some(
                    parse_pr(other, gitlab)
                        .map_err(|error| error.replace("--pr needs", "pr needs"))?,
                )
            }
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    let pr = pr.ok_or(if gitlab {
        "pr needs a merge request: PROJECT!IID or its merge request URL"
    } else {
        "pr needs a pull request: OWNER/NAME#NUMBER or its URL"
    })?;
    Ok(Command::Pr(PrArgs {
        pr: check_pr_host(pr, file, host.as_deref())?,
        format,
        no_color,
        host,
        auth,
    }))
}

/// `report [--since 1d] [--repo OWNER/NAME | --all-repos]` with the output
/// options of a view.
fn parse_report(
    mut tokens: impl Iterator<Item = String>,
    provider: ProviderKind,
) -> Result<Command, String> {
    let gitlab = provider == ProviderKind::Gitlab;
    let mut since = Since::DEFAULT;
    let mut scope = None;
    let mut format = None;
    let mut no_color = false;
    let mut host = None;
    let mut auth = None;
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--since" => {
                let word = tokens.next().ok_or("--since needs a value")?;
                since = Since::parse(&word)?;
            }
            "--repo" => {
                let word = tokens.next().ok_or("--repo needs a value")?;
                scope = Some(BoardScope::Repository(parse_repo(&word, gitlab, true)?));
            }
            "--all-repos" => scope = Some(BoardScope::AllRepositories),
            "-f" | "--format" => {
                let word = tokens.next().ok_or("--format needs a value")?;
                format = Some(parse_format(&word)?);
            }
            "--json" => format = Some(Format::Json),
            "--no-color" => no_color = true,
            "--host" => host = Some(tokens.next().ok_or("--host needs a value")?),
            "--auth" => {
                let word = tokens.next().ok_or("--auth needs a value")?;
                auth = Some(parse_auth_mode(&word, provider)?);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option for `report`: {other}"))
            }
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    Ok(Command::Report(ReportArgs {
        since,
        scope,
        format,
        no_color,
        host,
        auth,
    }))
}

fn parse_auth(mut tokens: impl Iterator<Item = String>) -> Result<Command, String> {
    let word = tokens
        .next()
        .ok_or("auth needs an action: login, status, or logout")?;
    let mut with_token = false;
    let mut yes = false;
    let mut options = auth::Options::default();
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "--with-token" => with_token = true,
            "--yes" => yes = true,
            "--host" => options.host = Some(tokens.next().ok_or("--host needs a value")?),
            "--client-id" => {
                options.client_id = Some(tokens.next().ok_or("--client-id needs a value")?)
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option for `auth`: {other}"))
            }
            other => return Err(format!("unexpected argument: {other}")),
        }
    }
    let action = match word.as_str() {
        "login" => auth::Action::Login { with_token },
        "status" => auth::Action::Status,
        "logout" => auth::Action::Logout { yes },
        other => {
            return Err(format!(
                "unknown auth action: {other} (use login, status, or logout)"
            ))
        }
    };
    if with_token && action != (auth::Action::Login { with_token: true }) {
        return Err("--with-token applies to `auth login`".into());
    }
    if yes && !matches!(action, auth::Action::Logout { .. }) {
        return Err("--yes applies to `auth logout`".into());
    }
    Ok(Command::Auth(action, options))
}

fn parse_sort(word: &str) -> Result<Sort, String> {
    Sort::from_key(word)
        .ok_or_else(|| format!("unknown sort: {word} (use wait, updated or smallest)"))
}

fn parse_skill(mut tokens: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut install = false;
    let mut dir = None;
    let mut agent = None;
    let mut force = false;
    while let Some(token) = tokens.next() {
        match token.as_str() {
            "install" if !install => install = true,
            "--dir" => {
                let value = tokens.next().ok_or("--dir needs a value")?;
                dir = Some(PathBuf::from(value));
            }
            "--agent" => {
                let value = tokens.next().ok_or("--agent needs a value")?;
                agent = Some(Agent::parse(&value)?);
            }
            "--force" => force = true,
            other if other.starts_with('-') => {
                return Err(format!("unknown option for `skill`: {other}"))
            }
            other => {
                return Err(format!(
                    "unknown skill action: {other} (use `skill` or `skill install`)"
                ))
            }
        }
    }
    if !install && (dir.is_some() || agent.is_some() || force) {
        return Err("--agent, --dir, and --force apply to `skill install`".into());
    }
    if dir.is_some() && agent.is_some() {
        return Err("pass --agent or --dir, not both".into());
    }
    Ok(Command::Skill(if install {
        SkillAction::Install { dir, agent, force }
    } else {
        SkillAction::Show
    }))
}

fn parse_completions(mut tokens: impl Iterator<Item = String>) -> Result<Command, String> {
    let shell = tokens
        .next()
        .ok_or("completions needs a shell: bash, zsh, or fish")?;
    if let Some(extra) = tokens.next() {
        return Err(format!("unexpected argument: {extra}"));
    }
    Ok(Command::Completions(Shell::parse(&shell)?))
}

fn parse_mode(word: &str) -> Result<Mode, String> {
    match word {
        "mine" | "authored" => Ok(Mode::Authored),
        "review" | "reviews" => Ok(Mode::Review),
        "all" | "all-open" => Ok(Mode::AllOpen),
        other => Err(format!(
            "unknown command: {other} (use mine, review, all, watch, skill, or completions)"
        )),
    }
}

/// The command a view is asked for by, for messages about it.
fn command_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Authored => "mine",
        Mode::Review => "review",
        Mode::AllOpen => "all",
    }
}

fn parse_repo(value: &str, gitlab: bool, allow_group: bool) -> Result<String, String> {
    let repo = value.trim();
    if gitlab {
        let valid = match repo.strip_prefix("group:") {
            Some(group) => allow_group && prmarmot_core::gitlab::valid_group_path(group),
            None => prmarmot_core::gitlab::valid_project_path(repo),
        };
        return valid
            .then(|| repo.to_owned())
            .ok_or_else(|| format!("Invalid GitLab project or group scope: {value}"));
    }
    match repo.split_once('/') {
        Some((owner, name)) if !owner.is_empty() && !name.is_empty() && !name.contains('/') => {
            Ok(repo.to_owned())
        }
        _ => Err(format!("--repo needs OWNER/NAME, got: {value}")),
    }
}

fn parse_auth_mode(word: &str, provider: ProviderKind) -> Result<AuthMode, String> {
    AuthMode::parse(word).ok_or_else(|| {
        format!(
            "unknown auth mode: {word} (use {})",
            provider.auth_mode_choices()
        )
    })
}

fn pr_reference(gitlab: bool) -> &'static str {
    if gitlab {
        "PROJECT!IID"
    } else {
        "OWNER/NAME#N"
    }
}

/// Check the authority after all flags, including a trailing `--host`, are known.
/// The URL identifies a PR; it must never select the destination of a credential.
fn check_pr_host(
    (pr, authority): (PrRef, Option<String>),
    file: &FileConfig,
    cli_host: Option<&str>,
) -> Result<PrRef, String> {
    if let Some(authority) = authority {
        let expected = config::auth_settings(file, cli_host, None, &mut Vec::new()).host;
        prmarmot_core::gitlab::http::check_host(&expected).map_err(|e| e.to_string())?;
        if !authority
            .strip_suffix(":443")
            .unwrap_or(&authority)
            .eq_ignore_ascii_case(expected.strip_suffix(":443").unwrap_or(&expected))
        {
            return Err(format!("Merge request URL names {authority}, but the configured GitLab host is {expected}."));
        }
    }
    Ok(pr)
}

/// Short PR reference or a provider-specific URL. Only GitLab binds a URL to its host.
fn parse_pr(value: &str, gitlab: bool) -> Result<(PrRef, Option<String>), String> {
    let invalid = || {
        if gitlab {
            "--pr needs PROJECT!IID or an HTTPS merge request URL on the configured GitLab host"
                .to_owned()
        } else {
            format!("--pr needs OWNER/NAME#NUMBER or a pull request URL, got: {value}")
        }
    };
    let value = value.trim();
    let mut authority = None;
    let (repo, number) = match value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    {
        Some(rest) if gitlab => {
            let path = rest.split(['?', '#']).next().unwrap_or_default();
            let (host, path) = path.split_once('/').ok_or_else(invalid)?;
            if !value.starts_with("https://")
                || prmarmot_core::gitlab::http::check_host(host).is_err()
            {
                return Err(invalid());
            }
            let (repo, suffix) = path.split_once("/-/merge_requests/").ok_or_else(invalid)?;
            let iid = suffix.split('/').next().unwrap_or_default();
            if !iid.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            authority = Some(host.to_owned());
            (repo.to_owned(), iid)
        }
        Some(rest) => {
            let parts: Vec<&str> = rest.split(['/', '?', '#']).collect();
            match parts.as_slice() {
                [_host, owner, name, "pull", number, ..] => (format!("{owner}/{name}"), *number),
                _ => return Err(invalid()),
            }
        }
        None => {
            // On GitLab `#` names an issue: say so, with the reference to use.
            if gitlab {
                if let Some(sentence) = prmarmot_core::gitlab::open::project_issue_sentence(value) {
                    return Err(sentence);
                }
            }
            let (repo, number) = if gitlab {
                value.rsplit_once(['#', '!'])
            } else {
                value.split_once('#')
            }
            .ok_or_else(invalid)?;
            (repo.to_owned(), number)
        }
    };
    let number = number
        .parse::<u64>()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(invalid)?;
    let repo = parse_repo(&repo, gitlab, false).map_err(|_| invalid())?;
    Ok((PrRef { repo, number }, authority))
}

fn parse_pages(value: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=MAX_PAGES_PER_ALIAS).contains(n))
        .ok_or_else(|| format!("--pages must be 1-{MAX_PAGES_PER_ALIAS}, got: {value}"))
}

fn parse_interval(value: &str, provider: &str) -> Result<u64, String> {
    let secs = value
        .parse::<u64>()
        .map_err(|_| format!("--interval needs whole seconds, got: {value}"))?;
    if secs < MIN_REFRESH_SECS {
        return Err(format!(
            "--interval must be at least {MIN_REFRESH_SECS} seconds; PR Marmot shares your {provider} API budget"
        ));
    }
    Ok(secs)
}

fn parse_events(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("--events needs a positive number, got: {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(line: &str) -> Result<Command, String> {
        parse(
            line.split_whitespace().map(str::to_owned),
            &FileConfig::default(),
        )
    }

    /// For arguments that contain spaces, which `parse_str` would split.
    fn argv(words: &[&str]) -> Result<Command, String> {
        parse(
            words.iter().map(|w| (*w).to_owned()),
            &FileConfig::default(),
        )
    }

    fn view(line: &str) -> ViewArgs {
        match parse_str(line).unwrap() {
            Command::View(args) => args,
            other => panic!("expected a view, got {other:?}"),
        }
    }

    fn watch(line: &str) -> WatchArgs {
        match parse_str(line).unwrap() {
            Command::Watch(args) => args,
            other => panic!("expected watch, got {other:?}"),
        }
    }

    #[test]
    fn views_default_to_one_page_and_automatic_format() {
        let args = view("mine");
        assert_eq!(args.mode, Mode::Authored);
        assert_eq!(args.scope, None);
        assert_eq!(args.format, None);
        assert_eq!(args.pages, 1);
        assert_eq!(view("review").mode, Mode::Review);
        assert_eq!(view("authored").mode, Mode::Authored);
        assert_eq!(view("all").mode, Mode::AllOpen);
    }

    #[test]
    fn the_search_filter_takes_a_query_and_belongs_to_the_views() {
        // The query is one argument, quoted by the shell, so it keeps its
        // spaces all the way to `prmarmot_core::search`.
        let args = match argv(&["mine", "--filter", "label:bug is:stale"]).unwrap() {
            Command::View(args) => args,
            other => panic!("expected a view, got {other:?}"),
        };
        assert_eq!(args.filter.as_deref(), Some("label:bug is:stale"));

        assert_eq!(
            view("review --filter=author:alice").filter.as_deref(),
            Some("author:alice")
        );
        assert_eq!(view("mine").filter, None);
        assert!(argv(&["mine", "--filter"]).is_err());
        let error = argv(&["watch", "--filter", "label:bug"]).unwrap_err();
        assert!(error.contains("not `watch`"), "{error}");
    }

    #[test]
    fn scope_format_and_filters_parse_in_any_order() {
        let args =
            view("review --json --changed --repo acme/api --watched --pages=3 --snoozed --stale");
        assert_eq!(args.scope, Some(BoardScope::Repository("acme/api".into())));
        assert_eq!(args.format, Some(Format::Json));
        assert!(args.changed && args.watched && args.snoozed && args.stale);
        assert_eq!(args.pages, 3);
        assert_eq!(
            view("mine --repo acme/api --all-repos").scope,
            Some(BoardScope::AllRepositories)
        );
        assert_eq!(view("mine -f md").format, Some(Format::Markdown));
    }

    #[test]
    fn sort_orders_every_board_and_smallest_only_the_review_queue() {
        assert_eq!(view("review").sort, Sort::Wait);
        assert_eq!(view("review --sort smallest").sort, Sort::Smallest);
        assert_eq!(view("review --sort=wait").sort, Sort::Wait);
        assert_eq!(view("review --sort updated").sort, Sort::Updated);
        assert_eq!(view("mine --sort updated").sort, Sort::Updated);
        assert_eq!(view("mine --all-repos --sort=updated").sort, Sort::Updated);
        assert_eq!(view("all --repo o/n --sort updated").sort, Sort::Updated);
        assert_eq!(view("mine --sort wait").sort, Sort::Wait);
        assert_eq!(
            parse_str("review --sort size").unwrap_err(),
            "unknown sort: size (use wait, updated or smallest)"
        );
        assert_eq!(
            parse_str("mine --sort smallest").unwrap_err(),
            "--sort smallest applies to `review`, not `mine`"
        );
        assert_eq!(
            parse_str("all --repo o/n --sort smallest").unwrap_err(),
            "--sort smallest applies to `review`, not `all`"
        );
        assert_eq!(
            parse_str("watch review --sort smallest").unwrap_err(),
            "--sort applies to `mine`, `review` and `all`, not `watch`"
        );
    }

    #[test]
    fn all_lists_one_repository_and_names_itself_in_errors() {
        let args = match argv(&[
            "all",
            "--repo",
            "acme/api",
            "--filter",
            "label:\"help wanted\" login",
            "--pages",
            "2",
            "--json",
        ])
        .unwrap()
        {
            Command::View(args) => args,
            other => panic!("expected a view, got {other:?}"),
        };
        assert_eq!(args.mode, Mode::AllOpen);
        assert_eq!(args.scope, Some(BoardScope::Repository("acme/api".into())));
        assert_eq!(args.filter.as_deref(), Some("label:\"help wanted\" login"));
        assert_eq!(args.pages, 2);
        assert_eq!(args.format, Some(Format::Json));
        assert_eq!(view("all-open --stale --changed").mode, Mode::AllOpen);
        // The scope is checked once it is resolved (config and environment
        // count), not here.
        assert_eq!(
            view("all --all-repos").scope,
            Some(BoardScope::AllRepositories)
        );
        assert_eq!(
            parse_str("all --authored").unwrap_err(),
            "--authored applies to `mine`, not `all`"
        );
        assert_eq!(
            parse_str("all --sort smallest").unwrap_err(),
            "--sort smallest applies to `review`, not `all`"
        );
        assert_eq!(
            parse_str("all --interval 60").unwrap_err(),
            "--interval applies to `watch`"
        );
    }

    #[test]
    fn watch_refuses_all_and_points_at_one_pr() {
        for line in ["watch all", "watch all-open --repo acme/api"] {
            let error = parse_str(line).unwrap_err();
            assert!(
                error.starts_with("watch follows `mine` or `review`, not `all"),
                "{line}: {error}"
            );
            assert!(error.contains("`watch --pr OWNER/NAME#N`"), "{error}");
        }
        let error = parse_str("watch --stale").unwrap_err();
        assert_eq!(
            error,
            "--stale applies to `mine`, `review`, and `all`, not `watch`"
        );
    }

    #[test]
    fn authored_narrows_mine_and_watch_but_not_review() {
        assert!(!view("mine --all-repos").authored);
        assert!(view("mine --all-repos --authored").authored);
        assert!(watch("watch mine --authored --all-repos").authored);
        assert!(watch("watch --authored").authored);
        for line in ["review --authored", "watch review --authored"] {
            assert_eq!(
                parse_str(line).unwrap_err(),
                "--authored applies to `mine`, not `review`"
            );
        }
    }

    #[test]
    fn help_describes_the_configured_provider() {
        for (provider, host, reference) in [
            (ProviderKind::Gitlab, "gitlab.com", "PROJECT!IID"),
            (ProviderKind::Pushin, "pushin.eu", "OWNER/NAME#N"),
        ] {
            let help = usage(provider);
            for word in [host, reference, provider.token_env(), "--with-token"] {
                assert!(help.contains(word), "missing {word} for {provider:?}");
            }
            for word in ["GitHub", "gh auth", "PRMARMOT_TOKEN", "--client-id"] {
                assert!(!help.contains(word), "{word} for {provider:?}");
            }
            assert_eq!(help.contains("glab"), provider == ProviderKind::Gitlab);
            let noun = if provider == ProviderKind::Gitlab {
                "MR"
            } else {
                "PR"
            };
            assert!(help.contains(&format!("{noun}s you authored")));
            assert!(help.contains(&format!("One {noun} in full")));
            // GitLab names a project wherever GitHub and Pushin name a repository.
            let place = if provider == ProviderKind::Gitlab {
                "project"
            } else {
                "repository"
            };
            assert!(help.contains(&format!("Every open {noun} in one {place}\n")));
            assert_eq!(
                help.contains("repositor"),
                provider != ProviderKind::Gitlab,
                "{provider:?}"
            );
            // Both have the standup report and neither says it is missing.
            assert!(help.contains("prmarmot-cli report [--since 1d]"));
            assert!(!help.contains("Standup reports are unavailable"));
        }
    }

    /// The other providers' help lists only the options and values each
    /// serves; GitHub's help is byte for byte what it was.
    #[test]
    fn provider_help_lists_only_what_the_provider_serves() {
        // FNV-1a over GitHub's help as it was before provider-aware lines.
        let fnv = |text: &str| {
            text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
        };
        let github = usage(ProviderKind::Github);
        assert_eq!(github, USAGE);
        assert_eq!((github.len(), fnv(&github)), GITHUB_HELP_FINGERPRINT);

        let pushin = usage(ProviderKind::Pushin);
        for word in [
            "--agent ",
            "requires agent_authors",
            "is:draft",
            "ci-pass, approved or merged",
        ] {
            assert!(pushin.contains(word), "missing {word:?}:\n{pushin}");
        }
        for word in [
            "--no-agent",
            "--stale",
            "mergeable",
            "--authored",
            "is:human",
            "is:conflict",
            "is:stale",
            "waiting",
        ] {
            assert!(!pushin.contains(word), "{word:?} offered:\n{pushin}");
        }

        let gitlab = usage(ProviderKind::Gitlab);
        for word in [
            "--agent, --no-agent",
            "is:conflict",
            "is:human",
            "waiting",
            "ci-pass, approved, mergeable or merged",
        ] {
            assert!(gitlab.contains(word), "missing {word:?}:\n{gitlab}");
        }
        // mine is always authored-only on GitLab: --authored is accepted but
        // changes nothing, so the help leaves it out.
        for word in [
            "--stale",
            "is:stale",
            "requires agent_authors",
            "--authored",
        ] {
            assert!(!gitlab.contains(word), "{word:?} offered:\n{gitlab}");
        }
    }

    fn parse_for(provider: &str, line: &str) -> Result<Command, String> {
        let file = FileConfig {
            auth: Some(prmarmot_local::config::AuthSection {
                provider: Some(provider.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        parse(line.split_whitespace().map(str::to_owned), &file)
    }

    /// Pushin reports no change sizes, so Smallest first would list its
    /// review queue in the default order under a "smallest first" label:
    /// refused before any request, while the other orders and the
    /// providers with sizes are unchanged.
    #[test]
    fn smallest_first_is_refused_where_the_provider_has_no_sizes() {
        assert_eq!(
            parse_for("pushin", "review --sort smallest").unwrap_err(),
            "Pushin doesn't report PR sizes. Use --sort wait or --sort updated."
        );
        for line in [
            "review --sort wait",
            "review --sort updated",
            "mine --sort updated",
        ] {
            assert!(parse_for("pushin", line).is_ok(), "{line}");
        }
        for provider in ["github", "gitlab"] {
            match parse_for(provider, "review --sort smallest") {
                Ok(Command::View(args)) => assert_eq!(args.sort, Sort::Smallest),
                other => panic!("{provider}: {other:?}"),
            }
        }
    }

    /// The help's sort line names only the orders the provider serves; a
    /// provider with sizes keeps the line it had.
    #[test]
    fn the_help_offers_smallest_first_only_with_change_sizes() {
        let pushin = usage(ProviderKind::Pushin);
        assert!(pushin.contains(
            "\n  --sort wait|updated                   \
             Longest wait (default) or latest update first\n"
        ));
        assert!(!pushin.contains("smallest"), "{pushin}");
        assert!(usage(ProviderKind::Gitlab).contains(
            "\n  --sort wait|updated|smallest           \
             Smallest first applies to the review queue\n"
        ));
    }

    /// The help's `--pages` range is the pages the provider loads: Pushin's
    /// board stops at three; GitLab's line is the one it had (GitHub's help
    /// is pinned whole above).
    #[test]
    fn the_help_offers_the_pages_the_provider_loads() {
        assert!(usage(ProviderKind::Pushin).contains(
            "\n  --pages N                             Load 1–3 pages per queue (default 1)\n"
        ));
        assert!(usage(ProviderKind::Gitlab).contains(
            "\n  --pages N                             Load 1–5 pages per queue (default 1)\n"
        ));
        assert_eq!(
            page_bound(prmarmot_core::provider::PUSHIN_NAME),
            prmarmot_core::pushin::MAX_BOARD_PAGES
        );
    }

    /// Before the refusal, Pushin's Smallest first was the default order:
    /// with no sizes every row ties on size, so the rows come out as the
    /// longest wait first puts them. This holds on both sides of the fix.
    #[test]
    fn without_sizes_smallest_first_is_the_wait_order() {
        use prmarmot_core::board::{BoardRow, Category};
        use prmarmot_core::layout::{layout, LayoutItem};
        let row = |number: u64, waiting: Option<&str>| BoardRow {
            id: format!("PR_{number}"),
            number,
            category: Category::Todo,
            waiting_since: waiting.map(str::to_owned),
            capabilities: prmarmot_core::provider::Capabilities::PUSHIN,
            ..Default::default()
        };
        let rows = vec![
            row(1, Some("2026-12-09T10:00:00Z")),
            row(2, None),
            row(3, Some("2026-12-01T10:00:00Z")),
            row(4, Some("2026-12-05T10:00:00Z")),
        ];
        let order = |sort| -> Vec<u64> {
            layout(&rows, Mode::Review, false, &Default::default(), false, sort)
                .into_iter()
                .filter_map(|item| match item {
                    LayoutItem::Row(i) => Some(rows[i].number),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(order(Sort::Wait), [3, 4, 1, 2]);
        assert_eq!(order(Sort::Smallest), order(Sort::Wait));
    }

    /// GitHub's help: its length and FNV-1a hash, so a change made for another
    /// provider cannot alter it unnoticed. Update it with a change meant for
    /// GitHub's help (last: `auth logout --yes`).
    const GITHUB_HELP_FINGERPRINT: (usize, u64) = (8380, 12_190_336_338_132_820_946);

    #[test]
    fn gitlab_request_errors_use_merge_request_terms() {
        let gitlab = FileConfig::from_toml_str("[auth]\nprovider='gitlab'").unwrap();
        let gitlab_error =
            |line: &str| parse(line.split_whitespace().map(str::to_owned), &gitlab).unwrap_err();
        assert_eq!(
            gitlab_error("pr"),
            "pr needs a merge request: PROJECT!IID or its merge request URL"
        );
        assert!(gitlab_error("watch all").contains("every open MR"));
        assert!(gitlab_error("watch --pr org/sub/project!7 --all-repos")
            .starts_with("--pr follows one merge request"));
        // `#` names an issue on GitLab: refused before anything is fetched,
        // with the reference to use instead.
        let issue = "org/sub/project#7 refers to an issue. \
            To open a merge request, use org/sub/project!7.";
        assert_eq!(gitlab_error("pr org/sub/project#7"), issue);
        assert_eq!(gitlab_error("watch --pr org/sub/project#7"), issue);
        // GitHub and Pushin read `#` as their own request, as before.
        let pushin = FileConfig::from_toml_str("[auth]\nprovider='pushin'").unwrap();
        for file in [&FileConfig::default(), &pushin] {
            for line in ["pr org/project#7", "watch --pr org/project#7"] {
                assert!(
                    parse(line.split_whitespace().map(str::to_owned), file).is_ok(),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn nested_project_and_group_scopes_are_gitlab_only() {
        let gitlab = FileConfig::from_toml_str("[auth]\nprovider='gitlab'").unwrap();
        let args =
            |line: &str, file: &FileConfig| parse(line.split_whitespace().map(str::to_owned), file);
        for line in [
            "all --repo group/sub/project",
            "review --repo group:org/sub/team",
            "pr group/sub/project!7",
        ] {
            assert!(args(line, &gitlab).is_ok(), "{line}");
            assert!(args(line, &FileConfig::default()).is_err(), "{line}");
        }
        for line in [
            "all --repo group:org/sub",
            "all --repo org/../else",
            "pr org/sub/proj!0",
            "pr https://other.invalid/org/sub/proj/-/merge_requests/7",
        ] {
            assert!(args(line, &gitlab).is_err(), "{line}");
        }
    }

    #[test]
    fn pr_and_watch_resolve_gitlab_urls_only_on_the_selected_host() {
        let file =
            FileConfig::from_toml_str("[auth]\nprovider='gitlab'\nhost='forge.example'").unwrap();
        let parse = |line: &str| parse(line.split_whitespace().map(str::to_owned), &file);
        for command in ["pr", "watch --pr"] {
            let good = format!("{command} https://FORGE.example:8443/group/sub/project/-/merge_requests/19/diffs#note_4 --host forge.example:8443");
            let reference = match parse(&good).unwrap() {
                Command::Pr(args) => args.pr,
                Command::Watch(args) => args.pr.unwrap(),
                other => panic!("{other:?}"),
            };
            assert_eq!(
                reference,
                PrRef {
                    repo: "group/sub/project".into(),
                    number: 19
                }
            );
            let wrong = format!("{command} https://other.example/group/sub/project/-/merge_requests/19 --host forge.example:8443");
            let error = parse(&wrong).unwrap_err();
            assert!(error.contains("other.example") && error.contains("forge.example:8443"));
            for url in [
                "http://forge.example/g/p/-/merge_requests/1",
                "https://forge.example/g/p/-/merge_requests/0",
                "https://forge.example/g/p#/-/merge_requests/1",
            ] {
                assert!(parse(&format!("{command} {url} --host forge.example")).is_err());
            }
        }
    }

    #[test]
    fn the_pr_command_takes_one_reference_and_the_single_pr_options() {
        let parsed = |line: &str| match parse_str(line) {
            Ok(Command::Pr(args)) => args,
            other => panic!("{line}: {other:?}"),
        };
        let args = parsed("pr acme/api#12");
        assert_eq!(args.pr.repo, "acme/api");
        assert_eq!(args.pr.number, 12);
        assert_eq!(
            (args.format, args.no_color, args.host, args.auth),
            (None, false, None, None)
        );
        let args =
            parsed("pr https://github.com/acme/api/pull/12 --json --no-color --host ghe.acme.test");
        assert_eq!(args.pr.number, 12);
        assert_eq!(args.format, Some(Format::Json));
        assert!(args.no_color);
        assert_eq!(args.host.as_deref(), Some("ghe.acme.test"));
        assert_eq!(
            parsed("pr --pr acme/api#3 -f markdown").format,
            Some(Format::Markdown)
        );
        assert_eq!(
            parse_str("pr").unwrap_err(),
            "pr needs a pull request: OWNER/NAME#NUMBER or its URL"
        );
        assert!(parse_str("pr acme#1")
            .unwrap_err()
            .starts_with("pr needs OWNER/NAME#NUMBER"));
        assert_eq!(
            parse_str("pr acme/api#1 --stale").unwrap_err(),
            "unknown option for `pr`: --stale"
        );
        assert_eq!(
            parse_str("pr acme/api#1 acme/api#2").unwrap_err(),
            "unexpected argument: acme/api#2"
        );
    }

    #[test]
    fn the_report_command_reads_its_window_and_scope() {
        use chrono::TimeZone;
        let parsed = |line: &str| match parse_str(line) {
            Ok(Command::Report(args)) => args,
            other => panic!("{line}: {other:?}"),
        };
        let args = parsed("report");
        assert_eq!(args.since, Since::DEFAULT);
        assert_eq!(args.scope, None);
        let args = parsed("report --since 3d --all-repos --json");
        assert_eq!(args.since, Since::Ago(Duration::from_secs(3 * 24 * 3600)));
        assert_eq!(args.scope, Some(BoardScope::AllRepositories));
        assert_eq!(args.format, Some(Format::Json));
        let args = parsed("report --since 2026-10-01 --repo acme/api -f markdown --no-color");
        assert_eq!(
            args.since,
            Since::Date(chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap())
        );
        assert_eq!(args.scope, Some(BoardScope::Repository("acme/api".into())));
        assert_eq!(
            Since::parse("12h"),
            Ok(Since::Ago(Duration::from_secs(12 * 3600)))
        );
        assert_eq!(
            Since::parse("2w"),
            Ok(Since::Ago(Duration::from_secs(14 * 24 * 3600)))
        );
        for bad in ["0d", "3", "3m", "soon", "2026-13-01"] {
            assert!(Since::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_str("report --stale").unwrap_err(),
            "unknown option for `report`: --stale"
        );
        let now = chrono::Utc.with_ymd_and_hms(2026, 10, 2, 12, 0, 0).unwrap();
        assert_eq!(
            Since::Ago(Duration::from_secs(36 * 3600)).resolve(now),
            chrono::Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap()
        );
        // A date starts at local midnight: somewhere within a day of UTC midnight.
        let from_date =
            Since::Date(chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap()).resolve(now);
        let utc_midnight = chrono::Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap();
        assert!(
            (from_date - utc_midnight).num_hours().abs() <= 14,
            "{from_date}"
        );
    }

    #[test]
    fn since_rejects_a_span_that_overflows_or_passes_a_century() {
        let invalid = |value: &str| {
            format!("--since needs 12h, 3d, 1w, or a date such as 2026-10-01, got: {value}")
        };
        // Too many digits for u64; fits u64 but overflows once multiplied
        // into hours; fits in hours but is far past the cap.
        for bad in [
            "99999999999999999999h",
            "18446744073709551615h",
            "768614336404564651d",
            "109802048057794951w",
            "9999999999999999w",
        ] {
            assert_eq!(Since::parse(bad), Err(invalid(bad)), "{bad}");
        }
        assert_eq!(
            parse_str("report --since 99999999999999999999h").unwrap_err(),
            invalid("99999999999999999999h")
        );
        // The cap is a century: 36,525 days, in any unit.
        let century = Duration::from_secs(36_525 * 24 * 3600);
        assert_eq!(Since::parse("36525d"), Ok(Since::Ago(century)));
        assert_eq!(Since::parse("876600h"), Ok(Since::Ago(century)));
        assert_eq!(Since::parse("36526d"), Err(invalid("36526d")));
        assert_eq!(Since::parse("876601h"), Err(invalid("876601h")));
        assert_eq!(Since::parse("5218w"), Err(invalid("5218w")));
        assert!(Since::parse("5217w").is_ok());
        // Every accepted span resolves to a moment that far back, not to now.
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2026, 10, 2, 12, 0, 0).unwrap();
        let start = Since::parse("36525d").unwrap().resolve(now);
        assert_eq!((now - start).num_days(), 36_525);
        // A longer span made in code reaches back the century, not zero.
        let huge = Since::Ago(Duration::from_secs(u64::MAX)).resolve(now);
        assert_eq!(huge, start);
        assert!(huge < now);
    }

    #[test]
    fn pr_accepts_a_reference_or_url_and_stands_alone() {
        let expected = Some(PrRef {
            repo: "acme/api".into(),
            number: 12,
        });
        assert_eq!(watch("watch --pr acme/api#12").pr, expected);
        assert_eq!(
            watch("watch --pr https://github.com/acme/api/pull/12/files?w=1").pr,
            expected
        );
        for bad in [
            "acme#12",
            "acme/api#0",
            "acme/api#x",
            "https://github.com/acme/api/issues/12",
        ] {
            assert!(
                parse_str(&format!("watch --pr {bad}"))
                    .unwrap_err()
                    .starts_with("--pr needs"),
                "{bad}"
            );
        }
        assert_eq!(
            parse_str("mine --pr acme/api#12").unwrap_err(),
            "--pr applies to `watch`"
        );
        assert!(parse_str("watch --pr acme/api#12 --repo acme/api").is_err());
        assert!(parse_str("watch --pr acme/api#12 --watched").is_err());
    }

    #[test]
    fn until_and_timeout_wait_on_one_pr() {
        let args = watch(
            "watch --pr acme/api#12 --until ci-pass,approved --until merged --until=ci_pass --timeout 1h30m",
        );
        assert_eq!(
            args.until,
            [Condition::CiPass, Condition::Approved, Condition::Merged]
        );
        assert_eq!(args.timeout, Some(Duration::from_secs(5400)));
        let args = watch("watch --pr acme/api#12");
        assert!(args.until.is_empty() && args.timeout.is_none());
        // A deadline alone bounds a plain follow.
        assert_eq!(
            watch("watch --pr acme/api#12 --timeout 90").timeout,
            Some(Duration::from_secs(90))
        );
        for (line, needle) in [
            ("watch --until ci-pass", "need --pr"),
            ("watch mine --timeout 30m", "need --pr"),
            ("mine --until ci-pass", "applies to `watch --pr`"),
            ("review --timeout 5m", "applies to `watch --pr`"),
            (
                "watch --pr acme/api#12 --until green",
                "unknown --until condition: green",
            ),
            ("watch --pr acme/api#12 --until", "needs a value"),
            (
                "watch --pr acme/api#12 --until=,",
                "--until needs a condition",
            ),
            (
                "watch --pr acme/api#12 --timeout 0",
                "--timeout needs a duration",
            ),
            (
                "watch --pr acme/api#12 --timeout soon",
                "--timeout needs a duration",
            ),
            (
                "watch --pr acme/api#12 --until merged --events 1",
                "both end the watch",
            ),
        ] {
            let error = parse_str(line).unwrap_err();
            assert!(error.contains(needle), "{line}: {error}");
        }
    }

    #[test]
    fn watch_takes_an_optional_mode_and_its_own_options() {
        let args = watch("watch");
        assert_eq!(args.mode, Mode::Authored);
        let args = watch("watch review --json --interval 60 --events 1 --watched");
        assert_eq!(args.mode, Mode::Review);
        assert_eq!(args.format, Some(EventFormat::Json));
        assert_eq!(args.interval_secs, Some(60));
        assert_eq!(args.max_events, Some(1));
        assert!(args.watched);
        assert_eq!(watch("watch --format text").format, Some(EventFormat::Text));
    }

    #[test]
    fn skill_shows_by_default_and_installs_with_options() {
        assert_eq!(
            parse_str("skill").unwrap(),
            Command::Skill(SkillAction::Show)
        );
        assert_eq!(
            parse_str("skill install").unwrap(),
            Command::Skill(SkillAction::Install {
                dir: None,
                agent: None,
                force: false
            })
        );
        assert_eq!(
            parse_str("skill install --dir=/tmp/skills --force").unwrap(),
            Command::Skill(SkillAction::Install {
                dir: Some(PathBuf::from("/tmp/skills")),
                agent: None,
                force: true
            })
        );
        assert_eq!(
            parse_str("skill install --agent codex").unwrap(),
            Command::Skill(SkillAction::Install {
                dir: None,
                agent: Some(Agent::Agents),
                force: false
            })
        );
        assert_eq!(
            parse_str("skill install --agent all --dir /tmp/x").unwrap_err(),
            "pass --agent or --dir, not both"
        );
    }

    #[test]
    fn completions_take_exactly_one_known_shell() {
        assert_eq!(
            parse_str("completions fish").unwrap(),
            Command::Completions(Shell::Fish)
        );
        assert_eq!(
            parse_str("completions").unwrap_err(),
            "completions needs a shell: bash, zsh, or fish"
        );
        assert!(parse_str("completions tcsh")
            .unwrap_err()
            .contains("unknown shell"));
        assert!(parse_str("completions zsh bash")
            .unwrap_err()
            .contains("unexpected argument"));
    }

    #[test]
    fn help_and_version_win_anywhere() {
        assert_eq!(parse_str("").unwrap(), Command::Help);
        assert_eq!(parse_str("help").unwrap(), Command::Help);
        assert_eq!(parse_str("mine --bogus --help").unwrap(), Command::Help);
        assert_eq!(parse_str("watch -V").unwrap(), Command::Version);
    }

    #[test]
    fn invalid_input_is_explained() {
        for (line, needle) in [
            ("list", "unknown command"),
            ("mine --repo acme", "OWNER/NAME"),
            ("mine --repo acme/api/extra", "OWNER/NAME"),
            ("mine --pages 6", "--pages must be 1-5"),
            ("mine --pages 0", "--pages must be 1-5"),
            ("mine --format yaml", "unknown format"),
            ("mine --interval 60", "applies to `watch`"),
            ("watch --changed", "not `watch`"),
            ("watch --interval 10", "at least 30"),
            ("watch --events 0", "positive"),
            ("watch --format table", "unknown watch format"),
            ("mine --repo", "needs a value"),
            ("mine extra", "unexpected argument"),
            ("skill uninstall", "unknown skill action"),
            ("skill --force", "apply to `skill install`"),
            ("skill --agent all", "apply to `skill install`"),
            ("skill install --agent vim", "unknown agent: vim"),
            ("skill install --json", "unknown option for `skill`"),
            ("skill install --dir", "needs a value"),
            ("auth", "needs an action"),
            ("auth signin", "unknown auth action"),
            ("auth login --host", "needs a value"),
            ("auth status --json", "unknown option for `auth`"),
            ("mine --auth magic", "unknown auth mode"),
            ("mine --host", "needs a value"),
        ] {
            let error = parse_str(line).unwrap_err();
            assert!(error.contains(needle), "{line}: {error}");
        }
    }

    #[test]
    fn auth_actions_and_their_options_parse() {
        assert_eq!(
            parse_str("auth login").unwrap(),
            Command::Auth(
                auth::Action::Login { with_token: false },
                auth::Options::default()
            )
        );
        assert_eq!(
            parse_str("auth login --with-token --host ghe.acme.test --client-id abc").unwrap(),
            Command::Auth(
                auth::Action::Login { with_token: true },
                auth::Options {
                    host: Some("ghe.acme.test".into()),
                    client_id: Some("abc".into()),
                }
            )
        );
        assert_eq!(
            parse_str("auth logout --host=ghe.acme.test").unwrap(),
            Command::Auth(
                auth::Action::Logout { yes: false },
                auth::Options {
                    host: Some("ghe.acme.test".into()),
                    client_id: None,
                }
            )
        );
        assert_eq!(
            parse_str("auth logout --yes").unwrap(),
            Command::Auth(auth::Action::Logout { yes: true }, auth::Options::default())
        );
        assert!(parse_str("auth status --yes").is_err());
        assert!(matches!(
            parse_str("auth status").unwrap(),
            Command::Auth(auth::Action::Status, _)
        ));
    }

    #[test]
    fn host_and_auth_mode_reach_both_views_and_the_watch() {
        let Command::View(view) = parse_str("mine --host ghe.acme.test --auth token").unwrap()
        else {
            panic!("expected a view");
        };
        assert_eq!(view.host.as_deref(), Some("ghe.acme.test"));
        assert_eq!(view.auth, Some(AuthMode::Token));

        let Command::Watch(watch) = parse_str("watch --auth=gh").unwrap() else {
            panic!("expected a watch");
        };
        assert_eq!(watch.auth, Some(AuthMode::Gh));
        assert_eq!(watch.host, None);
    }
}
