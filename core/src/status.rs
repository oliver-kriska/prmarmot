//! The sentences that describe the board rather than a pull request: the
//! header's count line and its explanation, the toolbar toggles' tooltips, the
//! blue marker's, the sync line, and the two duration phrasings.
//!
//! These are shared for the same reason [`crate::detail`] is: two front ends
//! that each write "1 needs you" by hand will eventually write two different
//! sentences, and the difference will be found by a user rather than by a test.
//!
//! Nothing here reads a clock. Elapsed seconds arrive as a parameter.

use crate::board::{BoardRow, Category, FetchStep, Mode};
use crate::github::access::AccessGaps;
use crate::layout::group_label;
use crate::provider::RequestNoun;

// Keep the sentence in one place without allocating where callers need static text.
macro_rules! request_text {
    ($noun:expr, $before:literal, $after:literal) => {
        request_text!($noun, $before, "PR", "MR", $after)
    };
    ($noun:expr, long, $before:literal, $after:literal) => {
        request_text!($noun, $before, "pull request", "merge request", $after)
    };
    ($noun:expr, $before:literal, $pull:literal, $merge:literal, $after:literal) => {
        $noun.choose(
            concat!($before, $pull, $after),
            concat!($before, $merge, $after),
        )
    };
}

/// Whether a row of this category can count toward the header's "need you",
/// from the category alone: Needs action in My PRs and Involving me,
/// Requested from you in the review queue, Involving me and All open. Available to review never counts: nobody asked
/// you. Needs action in Involving me and All open also holds other people's
/// PRs, which only the row tells apart ([`row_needs_you`]).
pub fn needs_you_here(mode: Mode, category: Category) -> bool {
    match mode {
        Mode::Authored => matches!(category, Category::Action | Category::Todo),
        Mode::Review | Mode::AllOpen => category == Category::Todo,
    }
}

/// Whether this row counts toward the header's "need you": the Dock badge's
/// rule, applied to the view on screen. That is Requested from you, plus your
/// own PRs under Needs action; a teammate's merge conflict is not yours to act
/// on. Your own are the rows with blockers, because someone else's PR carries
/// facts and never blockers. The rule is the same in every view.
pub fn row_needs_you(row: &BoardRow) -> bool {
    row.category == Category::Todo || (row.category == Category::Action && !row.blockers.is_empty())
}

/// How many of these rows need you, snoozed ones excluded: the header's "need
/// you" and the Needs you quick filter's count, which must be one number.
pub fn need_you_count<'a>(
    rows: impl IntoIterator<Item = &'a BoardRow>,
    snoozed: impl Fn(&BoardRow) -> bool,
) -> usize {
    rows.into_iter()
        .filter(|row| row_needs_you(row) && !snoozed(row))
        .count()
}

/// The numbers behind the header's count line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderCounts {
    pub loaded: usize,
    pub truncated: bool,
    pub mode: Mode,
    pub all_repos: bool,
    /// Rows of this view that need you ([`row_needs_you`]), snoozed ones
    /// excluded.
    pub need_you: usize,
    /// The badge, across My PRs and the review queue: your PRs that need
    /// action plus reviews requested from you, snoozed ones excluded.
    pub badge: usize,
    /// Both views have loaded, so `badge` is the whole count.
    pub badge_complete: bool,
    /// Rows of this view you watch or snoozed.
    pub followed: usize,
    /// Of every PR you watch or snoozed, in any view, how many the last
    /// refresh checked (up to 50 at a time) and how many there are.
    pub tracked_loaded: usize,
    pub tracked_total: usize,
    /// How many open PRs GitHub's search found, when the view asked (All
    /// open does; the other views count what they load).
    pub total: Option<u64>,
    /// A `label:` or `author:` filter went to GitHub with the search, so
    /// `total` counts the matches rather than every open PR.
    pub filtered: bool,
}

/// The header's short mark of a board that is not complete, kept beside the
/// attention phrase when a narrow header gives up the count that said so
/// ("60 of 119 open"). "Nothing needs you" reads differently on such a board.
pub const HEADER_PARTIAL_SHORT: &str = "Partial";

impl HeaderCounts {
    /// Whether the board shows less than the view holds: GitHub has more
    /// (`truncated`), or All open has loaded fewer than it found.
    pub fn is_partial(&self) -> bool {
        self.truncated
            || (self.mode == Mode::AllOpen
                && self.total.is_some_and(|total| (self.loaded as u64) < total))
    }
}

/// What the badge is called where the reader is looking: the desktop has a
/// Dock, the iPad has an app icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeName {
    Dock,
    AppIcon,
}

impl BadgeName {
    fn words(self) -> &'static str {
        match self {
            Self::Dock => "The Dock badge",
            Self::AppIcon => "The app icon badge",
        }
    }
}

/// All open's count against what GitHub's search found: "60 of 759 open", or
/// "40 match" when a `label:` or `author:` filter went with the search. The
/// app's header and the CLI's status line both start with it.
pub fn all_open_count(loaded: usize, total: u64, filtered: bool) -> String {
    let found = if filtered { "match" } else { "open" };
    if loaded as u64 >= total {
        format!("{total} {found}")
    } else {
        format!("{loaded} of {total} {found}")
    }
}

/// The header's count line and the explanation behind it.
pub fn header_counts(c: &HeaderCounts, badge_name: BadgeName) -> (String, String) {
    RequestNoun::Pull.header_counts(c, badge_name)
}

pub fn header_counts_for(
    c: &HeaderCounts,
    badge_name: BadgeName,
    provider: &str,
    can_load_more: bool,
) -> (String, String) {
    RequestNoun::Pull.header_counts_for(c, badge_name, provider, can_load_more)
}

impl RequestNoun {
    pub fn header_counts(self, c: &HeaderCounts, badge_name: BadgeName) -> (String, String) {
        self.header_counts_for(c, badge_name, crate::provider::GITHUB_NAME, true)
    }

    pub fn header_counts_for(
        self,
        c: &HeaderCounts,
        badge_name: BadgeName,
        provider: &str,
        can_load_more: bool,
    ) -> (String, String) {
        let request = self.short();
        let need_you = match c.need_you {
            0 => "nothing needs you".to_owned(),
            1 => "1 needs you".to_owned(),
            n => format!("{n} need you"),
        };
        let total = c.total.filter(|_| c.mode == Mode::AllOpen);
        let mut line = match total {
            Some(total) => all_open_count(c.loaded, total, c.filtered),
            None => format!("{} loaded", c.loaded),
        };
        if c.truncated && total.is_none() {
            line.push_str(" · partial results");
        }
        line.push_str(&format!(" · {need_you}"));
        let followed = (c.followed > 0).then(|| format!("{} watched/snoozed", c.followed));
        if let Some(followed) = &followed {
            line.push_str(&format!(" · {followed}"));
        }

        let mut tip = match total {
            Some(total) => {
                let which = if c.filtered {
                    "match the filter"
                } else {
                    self.choose("are open in this repository", "are open in this project")
                };
                format!(
                    "{} of the {total} {request}s that {which} are loaded",
                    c.loaded
                )
            }
            None => format!("{} {request}s loaded in this view", c.loaded),
        };
        if !c.truncated {
            tip.push('.');
        } else if provider != crate::provider::GITHUB_NAME && !can_load_more {
            tip.push_str(&format!("; these are partial results from {provider}."));
        } else if total.is_some() {
            tip.push_str("; Load more fetches the next ones.");
        } else {
            tip.push_str(&format!("; {provider} has more (Load more)."));
        }
        let todo = group_label(c.mode, Category::Todo, c.all_repos);
        let action = group_label(c.mode, Category::Action, c.all_repos);
        let counted = match c.mode {
            // Involving me (all repositories, where the forge has it) holds
            // a review asked of you, as All open does.
            Mode::Authored if c.all_repos && self == Self::Pull => {
                format!("{todo} and your own {request}s under {action}")
            }
            Mode::Authored => format!("your {request}s under {action}"),
            Mode::Review => format!("the {request}s under {todo}"),
            Mode::AllOpen => format!("{todo} and your own {request}s under {action}"),
        };
        tip.push_str(&format!(
            "\n{}: {counted}, not counting snoozed ones.",
            upper_first(&need_you)
        ));
        match c.mode {
            Mode::Review => tip.push_str(" Available to review never counts: nobody asked you."),
            Mode::Authored | Mode::AllOpen => {}
        }
        tip.push_str(&format!(
            "\n{} shows {}: your {request}s that need action plus reviews requested from \
         you, not counting snoozed ones.",
            badge_name.words(),
            c.badge
        ));
        if !c.badge_complete {
            tip.push_str(" Only the views loaded since launch are counted so far.");
        }
        if let Some(followed) = followed {
            let plural = if c.followed == 1 { "" } else { "s" };
            tip.push_str(&format!(
                "\n{}: the {request}{plural} in this view you watch or snoozed.",
                upper_first(&followed)
            ));
        }
        match (c.tracked_loaded, c.tracked_total) {
            (_, 0) => {}
            (_, 1) => tip.push_str(&format!(
                "\nEach refresh also checks the {request} you watch or snoozed, in any view."
            )),
            (loaded, total) if loaded >= total => tip.push_str(&format!(
            "\nEach refresh also checks all {total} {request}s you watch or snoozed, in any view."
        )),
            (loaded, total) => tip.push_str(&format!(
            "\nEach refresh also checks {loaded} of the {total} {request}s you watch or snoozed, \
             in any view, taking turns."
        )),
        }
        (line, tip)
    }
}

pub fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What every quick-filter tooltip ends with: its count is over every loaded
/// PR, so a number beside a table the search has emptied is not a mistake.
pub const QUICK_FILTER_COUNT_NOTE: &str = RequestNoun::Pull.quick_filter_count_note();

/// What a quick filter's tooltip says while it is on. Not "show all": a
/// search or another filter may still be narrowing the board. No "click":
/// the iPad reads these sentences to VoiceOver on a touch screen.
pub const QUICK_FILTER_OFF: &str = "Turn off this filter.";

/// The Changed toggle's tooltip.
pub fn changed_toggle_tooltip(on: bool, count: usize) -> String {
    RequestNoun::Pull.changed_toggle_tooltip(on, count)
}

/// The Snoozed toggle's tooltip. Snoozed shows or folds its group rather
/// than filtering, so it says that.
pub fn snoozed_toggle_tooltip(on: bool, count: usize) -> String {
    RequestNoun::Pull.snoozed_toggle_tooltip(on, count)
}

/// The quick filter that keeps only the rows counted in the header's "need
/// you" ([`row_needs_you`], snoozed rows excluded).
pub const NEEDS_YOU_TOGGLE_LABEL: &str = "Needs you";

/// The quick filter that adds or removes the `is:stale` search chip.
pub const STALE_TOGGLE_LABEL: &str = "Stale";

/// The quick filter that adds or removes the `is:agent` search chip.
pub const AGENT_TOGGLE_LABEL: &str = "Agents";

/// The quick filter that adds or removes the `state:approved` search chip.
pub const APPROVED_TOGGLE_LABEL: &str = "Approved";

/// The toggle that lists the most recently updated rows first in each
/// section; sections and stacks keep their order.
pub const RECENT_FIRST_TOGGLE_LABEL: &str = "Recent first";

/// The Recent first toggle's tooltip. It reorders rather than filters, so it
/// carries no count and no count note.
pub const fn recent_first_toggle_tooltip(on: bool) -> &'static str {
    RequestNoun::Pull.recent_first_toggle_tooltip(on)
}

/// The Needs you toggle's tooltip. `count` is the header's "need you".
pub fn needs_you_toggle_tooltip(on: bool, count: usize) -> String {
    RequestNoun::Pull.needs_you_toggle_tooltip(on, count)
}

/// What the header's "API 4937/5000" readout means, on hover: GitHub's
/// hourly GraphQL budget, what a refresh costs, and where PR Marmot stops
/// ([`crate::github::rate_limit::RATE_LIMIT_RESERVE`]) so the rest of the
/// hour stays with the person's own tools on the same token (critique
/// 2026-10-21: the figure was permanent and never explained).
pub fn api_budget_tooltip(remaining: u32, limit: u32) -> String {
    format!(
        "GitHub API points left this hour: {remaining} of {limit}. A refresh spends a few; \
         refreshing pauses at {} so the rest stays for your own tools, and GitHub starts \
         a fresh hour on its own.",
        crate::github::rate_limit::RATE_LIMIT_RESERVE
    )
}

/// The Stale toggle's tooltip: `is:stale`, said in words. `count` is how many
/// loaded rows have waited `stale_after_days` or longer for a reviewer.
pub fn stale_toggle_tooltip(on: bool, count: usize, stale_after_days: u64) -> String {
    RequestNoun::Pull.stale_toggle_tooltip(on, count, stale_after_days)
}

/// The Agents toggle's tooltip: `is:agent`, said in words. `count` is how
/// many loaded rows a coding agent or bot opened.
pub fn agent_toggle_tooltip(on: bool, count: usize) -> String {
    RequestNoun::Pull.agent_toggle_tooltip(on, count)
}

/// The Approved toggle's tooltip: `state:approved`, said in words. `count`
/// is how many loaded rows stand approved, your own approval included
/// ([`crate::board::effective_review_state`]).
pub fn approved_toggle_tooltip(on: bool, count: usize) -> String {
    RequestNoun::Pull.approved_toggle_tooltip(on, count)
}

impl RequestNoun {
    pub const fn quick_filter_count_note(self) -> &'static str {
        request_text!(
            self,
            "The count includes all loaded ",
            "s, including those hidden by your search."
        )
    }

    fn quick_filter_tooltip(self, sentence: &str) -> String {
        format!("{sentence} {}", self.quick_filter_count_note())
    }

    pub fn changed_toggle_tooltip(self, on: bool, count: usize) -> String {
        self.quick_filter_tooltip(match (on, count) {
            (true, _) => QUICK_FILTER_OFF,
            (false, 0) => request_text!(self, "No loaded ", "s changed since you looked."),
            (false, _) => request_text!(self, "Show only ", "s changed since you looked."),
        })
    }

    pub fn snoozed_toggle_tooltip(self, on: bool, count: usize) -> String {
        self.quick_filter_tooltip(match (on, count) {
            (true, _) => request_text!(self, "Collapse the snoozed ", "s."),
            (false, 0) => request_text!(self, "No snoozed ", "s here."),
            (false, _) => request_text!(self, "Show the snoozed ", "s."),
        })
    }

    pub const fn recent_first_toggle_tooltip(self, on: bool) -> &'static str {
        if on {
            request_text!(
                self,
                "Listing the most recently updated ",
                "s first in each section. Click to go back to the default order."
            )
        } else {
            request_text!(
                self,
                "List the most recently updated ",
                "s first in each section; sections and stacks stay as they are"
            )
        }
    }

    pub fn needs_you_toggle_tooltip(self, on: bool, count: usize) -> String {
        self.quick_filter_tooltip(match (on, count) {
            (true, _) => QUICK_FILTER_OFF,
            (false, 0) => "Nothing loaded here needs you.",
            (false, _) => request_text!(self, "Show only ", "s that need you."),
        })
    }

    pub fn stale_toggle_tooltip(self, on: bool, count: usize, stale_after_days: u64) -> String {
        let request = self.short();
        let days = match stale_after_days {
            1 => "a day".to_owned(),
            n => format!("{n} days"),
        };
        self.quick_filter_tooltip(&match (on, count) {
            (true, _) => QUICK_FILTER_OFF.to_owned(),
            (false, 0) => {
                format!("No loaded {request} has waited {days} or longer for a reviewer.")
            }
            (false, _) => format!("Show only {request}s waiting {days} or longer for a reviewer."),
        })
    }

    /// The Agents toggle's tooltip where only `agent_authors` names agents
    /// (the provider cannot tell a bot): what the setting matches, whether
    /// or not a loaded row does.
    pub fn agent_authors_toggle_tooltip(self, on: bool) -> String {
        self.quick_filter_tooltip(if on {
            QUICK_FILTER_OFF
        } else {
            request_text!(
                self,
                "Show ",
                "s whose author matches your agent_authors setting."
            )
        })
    }

    pub fn agent_toggle_tooltip(self, on: bool, count: usize) -> String {
        self.quick_filter_tooltip(match (on, count) {
            (true, _) => QUICK_FILTER_OFF,
            (false, 0) => {
                request_text!(self, "No loaded ", " was opened by a coding agent or bot.")
            }
            (false, _) => request_text!(self, "Show only ", "s opened by a coding agent or bot."),
        })
    }

    pub fn approved_toggle_tooltip(self, on: bool, count: usize) -> String {
        self.quick_filter_tooltip(match (on, count) {
            (true, _) => QUICK_FILTER_OFF,
            (false, 0) => request_text!(self, "No loaded ", " is approved."),
            (false, _) => request_text!(
                self,
                "Show only approved ",
                "s, your own approvals included."
            ),
        })
    }
}

/// The sync status's hover text, after the status itself: what Details and
/// the board are drawn from.
pub const SYNC_STATUS_NOTE: &str =
    "The board and details show information from the last successful sync.";

/// What refreshing does to rows fetched with Load more, on the Load more
/// button and in the shortcut list.
pub const REFRESH_NOTE: &str =
    "Refresh the board. Extra results loaded with Load more are cleared; use Load more again to fetch them.";

/// The blue marker's hover text: what changed, and how to clear it.
pub fn changed_marker_tooltip(changes: &[String]) -> String {
    RequestNoun::Pull.changed_marker_tooltip(changes)
}

pub fn changed_marker_tooltip_for(changes: &[String], provider: &str) -> String {
    RequestNoun::Pull.changed_marker_tooltip_for(changes, provider)
}

impl RequestNoun {
    pub fn changed_marker_tooltip(self, changes: &[String]) -> String {
        self.changed_marker_tooltip_for(changes, crate::provider::GITHUB_NAME)
    }

    pub fn changed_marker_tooltip_for(self, changes: &[String], provider: &str) -> String {
        let what = if changes.is_empty() {
            format!("Changed on {provider}")
        } else {
            changes.join(" · ")
        };
        format!(
            "Changed since you last selected it: {what}. Select the {} to clear.",
            self.short()
        )
    }
}

/// "just now", "3m ago", "2h 15m ago".
pub fn relative(secs_ago: i64) -> String {
    match secs_ago.max(0) {
        0..=59 => "just now".to_string(),
        secs @ 60..=3599 => format!("{}m ago", secs / 60),
        secs => format!("{}h {}m ago", secs / 3600, (secs % 3600) / 60),
    }
}

/// "45s", "7m", "1h 5m" — a wait ahead rather than a time behind.
pub fn human_duration(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}h {}m", secs / 3600, (secs % 3600) / 60),
    }
}

/// Why an organization's repositories can be missing after signing in with
/// PR Marmot's own OAuth app: an organization that restricts OAuth apps
/// hides them until an owner approves, and GitHub offers that request on the
/// page where you authorize. Both front ends show it on the one-time-code
/// screen. The GitHub CLI's login is exempt from that restriction, so the
/// sentence says nothing about it.
pub fn organization_approval_note() -> &'static str {
    "An organization that restricts OAuth apps hides its repositories from this sign-in until an \
     owner approves PR Marmot. GitHub offers the request next to the organization when you \
     authorize."
}

/// What the one-time-code screen says while PR Marmot waits for someone to
/// authorize it on GitHub. Both front ends show it as static text: the wait
/// is on the person, who is usually in a browser entering the code, not on
/// the app, so nothing on that screen needs to move to prove it is alive.
///
/// "Enter", not "type": on an iPad the code is pasted.
pub fn device_code_waiting_note(verification_uri: &str) -> String {
    format!(
        "Open {verification_uri}, sign in to GitHub, and enter the code. PR Marmot is waiting and \
         will continue on its own."
    )
}

/// What the one-time-code screen says when the code ran out before anyone
/// entered it.
pub fn device_code_expired_text() -> &'static str {
    "The code expired. Start again to get a new one."
}

/// What the one-time-code screen says when the person declined at GitHub:
/// the fact, then the two ways on (critique 2026-10-21: it was a dead end).
pub fn device_request_declined_text() -> &'static str {
    "The request was declined at GitHub. Start again, or sign in with a token."
}

/// Before a Disconnect: what goes, for one account on one host. `token` is
/// whether PR Marmot holds one for it; the GitHub CLI's login is not ours to
/// remove. Names no device, so every front end can show it.
pub fn disconnect_removes_text(login: &str, host: &str, token: bool) -> String {
    let token = if token { ", and the stored token" } else { "" };
    format!(
        "This removes PR Marmot's watches and snoozes, reading places and Viewed marks, and saved \
         boards for {login} on {host}{token}. It cannot be undone."
    )
}

/// Before a Disconnect, after [`disconnect_removes_text`]: what stays.
/// `login` names a sign-in PR Marmot uses but does not hold ("the GitHub CLI
/// login", "PRMARMOT_TOKEN").
pub fn disconnect_keeps_text(login: Option<&str>) -> String {
    match login {
        None => "Your settings and themes stay.".to_owned(),
        Some(login) => format!(
            "Your settings and themes stay, and so does {login}: PR Marmot uses it again the next \
             time it opens."
        ),
    }
}

/// The sign-in screen after a Disconnect. `login` is a sign-in PR Marmot can
/// use again at once, so nobody is told to sign in to it first.
pub fn after_disconnect_text(login: Option<&str>) -> String {
    match login {
        None => "You disconnected.".to_owned(),
        Some(login) => {
            format!("You disconnected. Choose Retry to connect again with {login}.")
        }
    }
}

/// Before removing a stored token that is not the login in use. `live` is the
/// account that is; `files` is whether what PR Marmot keeps for the token's
/// own account goes too.
pub fn remove_unused_token_text(
    login: Option<&str>,
    host: &str,
    live: Option<&str>,
    files: bool,
) -> String {
    let whose = login
        .map(|login| format!(" for {login}"))
        .unwrap_or_default();
    let files = if files {
        ", with that account's watches and snoozes, reading places and Viewed marks, and saved \
         boards"
    } else {
        ""
    };
    let stays = live
        .map(|live| format!(" {live} stays signed in and keeps everything."))
        .unwrap_or_default();
    format!(
        "This removes the stored token{whose} on {host}, which is not in use{files}. It cannot be \
         undone.{stays}"
    )
}

/// Before removing the stored token in use when nobody can say whose it is.
pub fn remove_token_only_text(host: &str) -> String {
    format!(
        "This removes the stored token for {host}. PR Marmot could not find out which account it \
         belongs to, so watches, reading places and saved boards stay. It cannot be undone."
    )
}

/// After a Disconnect that could not remove everything. The front end lists
/// what stayed under it.
pub fn disconnect_incomplete_text(login: &str, host: &str) -> String {
    format!(
        "Not everything could be removed, so {login} on {host} is still connected. Try again. What \
         stayed:"
    )
}

/// After a Disconnect that removed the token but could not tell whose it was.
pub fn disconnect_unidentified_text(host: &str) -> String {
    format!(
        "The stored token for {host} is removed. Watches, reading places and saved boards stay, \
         because PR Marmot could not find out which account it belonged to."
    )
}

/// What every front end says when GitHub gave up on a request before it
/// finished ([`crate::github::GhError::is_query_timeout`]): the status line,
/// the CLI's stderr and the iPad's error all read this instead of the
/// transport's bare `gh: HTTP 502`. It names GitHub's cut-off, not a page
/// size: by the time this shows, the smaller page and the second try
/// (`crate::board::fetch`) have been asked and refused too.
pub fn query_timeout_text() -> &'static str {
    "GitHub gave up on this request before it finished — it stops answering after about 10 \
     seconds. Try again in a moment."
}

/// What the token was not allowed to read on this board, in one line, or
/// `None` when it read everything. The rows still show; this says why some of
/// their CI reads "hidden" and what would show it.
pub fn access_notice(gaps: &AccessGaps) -> Option<String> {
    RequestNoun::Pull.access_notice(gaps)
}

impl RequestNoun {
    pub fn access_notice(self, gaps: &AccessGaps) -> Option<String> {
        let requests = |count| counted_requests(count, self.long());
        let mut refused = Vec::new();
        if gaps.ci > 0 {
            refused.push(format!("CI on {}", requests(gaps.ci)));
        }
        if gaps.teams > 0 {
            refused.push(format!(
                "which teams were asked to review {}",
                requests(gaps.teams)
            ));
        }
        if gaps.other > 0 {
            refused.push(format!("some details of {}", requests(gaps.other)));
        }
        if gaps.pull_requests > 0 {
            refused.push(format!("{} at all", requests(gaps.pull_requests)));
        }
        let (last, rest) = refused.split_last()?;
        let what = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and {last}", rest.join(", "))
        };
        let remedy = if gaps.ci > 0 {
            " Fine-grained tokens never see check runs; a classic token with repo and read:org does."
        } else if gaps.teams > 0 {
            " A classic token with read:org sees them, as does a fine-grained token with the \
         organization's Members: read."
        } else {
            ""
        };
        Some(format!("This token can't read {what}.{remedy}"))
    }
}

/// What a fine-grained token reaches, for the sign-in screen and the docs.
///
/// A fine-grained token reaches one resource owner, chosen when it is created:
/// with you as the owner it sees your repositories, and an organization's
/// private repositories need that organization as the owner. Nothing marks
/// their absence, which is the trap. "A token you own" would misread as "any
/// token you made", so the sentence uses GitHub's own term.
///
/// Its own sentence, not half of a paragraph: a front end that shows the two
/// kinds of token side by side would read a classic clause here as a mistake.
pub fn fine_grained_reach_note() -> &'static str {
    "A token whose resource owner is you cannot see an organization's private repositories — they do \
     not appear, with no error to explain it. To reach them, choose that organization as the resource \
     owner when you create the token."
}

/// What a classic token reaches, the companion to [`fine_grained_reach_note`].
///
/// The scopes are named by the surrounding screen, so the sentence does not
/// repeat them. CI is the one capability worth contrasting: the `gh` login and
/// a device-flow token read it too, so this does not claim to be the only kind
/// that can.
pub fn classic_reach_note() -> &'static str {
    "Reaches every organization you belong to, including their private repositories and ones that \
     restrict OAuth apps, and reads CI, which a fine-grained token cannot."
}

/// Shown under the header when a pasted token is carrying the board while the
/// GitHub CLI is signed in to the same host: the board may be missing an
/// organization's private repositories and would say nothing.
pub fn pasted_token_reach_notice() -> &'static str {
    "Using your pasted token; the gh login on this Mac would also reach organization private repositories."
}

/// What Load more added, once it lands. New rows join their sections rather
/// than the bottom of the list, so without this sentence nothing on screen
/// says where they went, or that a page brought none.
pub fn loaded_more_text(added: usize) -> String {
    RequestNoun::Pull.loaded_more_text(added)
}

impl RequestNoun {
    pub fn loaded_more_text(self, added: usize) -> String {
        let request = self.short();
        match added {
            0 => format!("The next page added no {request}s to this view"),
            1 => format!("1 more {request} loaded, sorted into its section"),
            n => format!("{n} more {request}s loaded, sorted into their sections"),
        }
    }
}

/// Open together on GitHub at most this many of a selection. Past it, the
/// browser gets the first ones and the footer says how many were left: a
/// selection of a hundred rows is a copy, not a hundred tabs.
pub const MAX_OPEN_TOGETHER: usize = 10;

fn counted_requests(count: usize, singular: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {singular}{plural}")
}

/// The footer while several rows are selected: "3 selected".
pub fn selected_count_text(count: usize) -> String {
    format!("{count} selected")
}

/// What a selection's action did, for the footer. `Opened` says when the
/// cap left some PRs unopened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionDone {
    /// `opened` of `selected` PRs went to the browser.
    Opened {
        opened: usize,
        selected: usize,
    },
    UrlsCopied(usize),
    Watching(usize),
    Unwatched(usize),
    Snoozed(usize),
    SnoozesCancelled(usize),
}

pub fn selection_done_text(done: SelectionDone) -> String {
    RequestNoun::Pull.selection_done_text(done)
}

pub fn selection_done_text_for(done: SelectionDone, provider: &str) -> String {
    RequestNoun::Pull.selection_done_text_for(done, provider)
}

impl RequestNoun {
    pub fn selection_done_text(self, done: SelectionDone) -> String {
        self.selection_done_text_for(done, crate::provider::GITHUB_NAME)
    }

    pub fn selection_done_text_for(self, done: SelectionDone, provider: &str) -> String {
        let request = self.short();
        let requests = |count| counted_requests(count, request);
        match done {
            SelectionDone::Opened { opened, selected } if opened < selected => {
                format!("Opened the first {opened} of {selected} {request}s on {provider}")
            }
            SelectionDone::Opened { opened, .. } => {
                format!("Opened {} on {provider}", requests(opened))
            }
            SelectionDone::UrlsCopied(1) => format!("{request} URL copied"),
            SelectionDone::UrlsCopied(n) => format!("{n} {request} URLs copied"),
            SelectionDone::Watching(n) => format!("Watching {}", requests(n)),
            SelectionDone::Unwatched(n) => format!("Stopped watching {}", requests(n)),
            SelectionDone::Snoozed(n) => format!("Snoozed {}", requests(n)),
            SelectionDone::SnoozesCancelled(n) => format!("Snooze cancelled for {}", requests(n)),
        }
    }
}

/// Why All open cannot show while All repositories is selected: the view is
/// one repository's open PRs, and every repository's would be most of GitHub.
/// The desktop's disabled tab and the error both say it.
pub fn all_open_needs_repository() -> &'static str {
    RequestNoun::Pull.all_open_needs_repository()
}

/// All open's line under the filter when part of the filter could not go to
/// GitHub — free words, `is:stale`, `repo:` — and GitHub has more open PRs
/// than are loaded: those parts were checked against the loaded PRs only, so
/// an empty or short result is not the repository's answer. `None` when
/// every loaded PR is every PR, or the whole filter went to GitHub.
pub fn all_open_local_filter_notice(
    local_terms: &[String],
    loaded: usize,
    total: Option<u64>,
    can_load_more: bool,
) -> Option<String> {
    RequestNoun::Pull.all_open_local_filter_notice(local_terms, loaded, total, can_load_more)
}

impl RequestNoun {
    pub fn all_open_needs_repository(self) -> &'static str {
        self.choose(
            "Pick a repository to see all of its open PRs.",
            "Pick a project to see all of its open MRs.",
        )
    }

    pub fn all_open_local_filter_notice(
        self,
        local_terms: &[String],
        loaded: usize,
        total: Option<u64>,
        can_load_more: bool,
    ) -> Option<String> {
        let total = total.filter(|&total| (loaded as u64) < total)?;
        let (last, rest) = local_terms.split_last()?;
        let terms = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and {last}", rest.join(", "))
        };
        let request = self.short();
        let mut notice =
            format!("Only the {loaded} loaded {request}s of {total} are checked for {terms}.");
        if can_load_more {
            notice.push_str(" Load more to check more.");
        }
        Some(notice)
    }
}

/// The centered body copy shown before a queue's first rows ever arrive.
pub fn queue_loading_text(mode: Mode, all_repos: bool) -> &'static str {
    RequestNoun::Pull.queue_loading_text(mode, all_repos)
}

/// The view's name: the desktop's switcher, the CLI's heading and its JSON
/// `view`. Across all repositories My PRs widens to every open PR involving
/// you and is called Involving me, unless `authored_only` (the CLI's
/// `--authored`) keeps it to yours.
pub fn view_title(mode: Mode, all_repos: bool, authored_only: bool) -> &'static str {
    RequestNoun::Pull.view_title(mode, all_repos, authored_only)
}

/// The centered body copy when a queue has loaded and holds nothing:
/// [`queue_empty`]'s sentence when nothing more can load.
pub fn queue_empty_text(mode: Mode, all_repos: bool) -> &'static str {
    RequestNoun::Pull.queue_empty_text(mode, all_repos)
}

/// What an empty board offers to do about being empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyAction {
    /// One repository's review queue is empty; another repository may be
    /// asking for you.
    ShowAllRepositories,
    /// Only part of GitHub's answer is loaded, and the rest may hold some.
    LoadMore,
}

impl EmptyAction {
    /// The button's label.
    pub fn label(self) -> &'static str {
        self.label_for(RequestNoun::Pull)
    }

    /// [`Self::label`] in the provider's words: GitLab's picker names
    /// projects, so its button does too.
    pub fn label_for(self, noun: RequestNoun) -> &'static str {
        match self {
            Self::ShowAllRepositories => noun.choose("Show all repositories", "Show all projects"),
            Self::LoadMore => "Load more",
        }
    }
}

/// An empty queue's body: what it says and the one thing it offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueEmpty {
    pub text: &'static str,
    pub action: Option<EmptyAction>,
}

/// The centered body when a queue has loaded and holds nothing. Each queue
/// says its own "nothing here", so an empty review queue never reads as "you
/// have no PRs", and says what it looked for. `can_load_more` is GitHub having
/// another page for this view: the review queue leaves out candidates that
/// already have a reviewer, so one page can hold none of them while the next
/// does.
pub fn queue_empty(mode: Mode, all_repos: bool, can_load_more: bool) -> QueueEmpty {
    RequestNoun::Pull.queue_empty(mode, all_repos, can_load_more)
}

/// What this provider actually looked for, even when there is no first row
/// from which the front end could learn its capabilities.
pub fn queue_empty_for(
    mode: Mode,
    all_repos: bool,
    can_load_more: bool,
    caps: crate::provider::Capabilities,
    personal_connections_only: bool,
) -> QueueEmpty {
    RequestNoun::Pull.queue_empty_for(
        mode,
        all_repos,
        can_load_more,
        caps,
        personal_connections_only,
    )
}

impl RequestNoun {
    pub fn queue_loading_text(self, mode: Mode, all_repos: bool) -> &'static str {
        match (mode, all_repos) {
            (Mode::Authored, true) if self == Self::Pull => "Loading pull requests involving you…",
            (Mode::Authored, _) => request_text!(self, "Loading your open ", "s…"),
            (Mode::Review, _) => "Loading review queue…",
            (Mode::AllOpen, true) => self.all_open_needs_repository(),
            (Mode::AllOpen, false) => request_text!(self, "Loading open ", "s…"),
        }
    }

    pub fn view_title(self, mode: Mode, all_repos: bool, authored_only: bool) -> &'static str {
        match mode {
            Mode::Authored if all_repos && !authored_only => "Involving me",
            Mode::Authored => request_text!(self, "My ", "s"),
            Mode::Review => "Review queue",
            Mode::AllOpen => "All open",
        }
    }

    pub fn queue_empty_text(self, mode: Mode, all_repos: bool) -> &'static str {
        self.queue_empty(mode, all_repos, false).text
    }

    pub fn queue_empty(self, mode: Mode, all_repos: bool, can_load_more: bool) -> QueueEmpty {
        self.queue_empty_for(
            mode,
            all_repos,
            can_load_more,
            crate::provider::Capabilities::GITHUB,
            false,
        )
    }

    pub fn queue_empty_for(
        self,
        mode: Mode,
        all_repos: bool,
        can_load_more: bool,
        caps: crate::provider::Capabilities,
        personal_connections_only: bool,
    ) -> QueueEmpty {
        let authored_empty = request_text!(self, "You have no open ", "s");
        let text = match (mode, all_repos) {
            (Mode::Review, _) if can_load_more => {
                return QueueEmpty {
                    text: request_text!(
                        self,
                        "Nothing in the ",
                        "s loaded so far needs your review."
                    ),
                    action: Some(EmptyAction::LoadMore),
                }
            }
            (Mode::Review, _) if !caps.reviewer_requests => {
                request_text!(
                    self,
                    "No review-request notifications or ",
                    "s available for a first review were found."
                )
            }
            (Mode::Review, true) if personal_connections_only => {
                "No one has asked for your review."
            }
            (Mode::Authored, true) if personal_connections_only => authored_empty,
            (Mode::Review, false) => {
                return QueueEmpty {
                    text: request_text!(
                        self,
                        "No one has asked for your review, and no open ",
                        " here is waiting for a reviewer."
                    ),
                    action: Some(EmptyAction::ShowAllRepositories),
                }
            }
            (Mode::Review, true) => {
                request_text!(
                    self,
                    "No one has asked for your review, and no ",
                    " involving you is waiting for a reviewer."
                )
            }
            (Mode::Authored, true) => request_text!(self, long, "No open ", "s involve you"),
            (Mode::Authored, false) => authored_empty,
            (Mode::AllOpen, true) => self.all_open_needs_repository(),
            (Mode::AllOpen, false) => self.choose(
                "No open PRs in this repository",
                "No open MRs in this project",
            ),
        };
        QueueEmpty { text, action: None }
    }
}

/// The empty body when the search matched none of the loaded PRs and GitHub
/// may have more: a statement about what is loaded, not about the
/// repository. `filter` is the search as the reader wrote it.
pub fn no_loaded_match_text(filter: &str) -> String {
    RequestNoun::Pull.no_loaded_match_text(filter)
}

/// [`no_loaded_match_text`], suggesting loading more only when `more`:
/// there is another page to load. Otherwise it ends at clearing the search.
pub fn no_loaded_match_text_paged(filter: &str, more: bool) -> String {
    RequestNoun::Pull.no_loaded_match_text_paged(filter, more)
}

/// Why fetching waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    /// GitHub refused a request as rate limited.
    RateLimited,
    ProviderRateLimited {
        provider: &'static str,
    },
    /// The hourly budget is down to the reserve kept for the person's own
    /// `gh` and `git` use; `remaining` points are left.
    BudgetLow {
        remaining: u32,
    },
}

/// The one sentence for a fetch that waits, with how long: the desktop's
/// status line and empty board, the CLI's `watch` stream. Front ends that
/// redraw it pass the time left, so it counts down.
pub fn paused_text(reason: PauseReason, retry_in_secs: u64) -> String {
    paused_text_for(reason, retry_in_secs, crate::provider::GITHUB_NAME)
}

pub fn paused_text_for(reason: PauseReason, retry_in_secs: u64, provider: &str) -> String {
    let wait = human_duration(retry_in_secs);
    match reason {
        PauseReason::RateLimited => format!("{provider} rate limited — retrying in {wait}"),
        PauseReason::ProviderRateLimited { provider } => {
            format!("{provider} rate limited — retrying in {wait}")
        }
        PauseReason::BudgetLow { remaining } => {
            format!("{provider} API budget low ({remaining} left) — retrying in {wait}")
        }
    }
}

/// A failed refresh, said whole where its reason (`retrying_text` or the
/// bare error) has no room: the reason goes to the tooltip and to
/// assistive technology. The state may not elide; the explanation may.
pub const REFRESH_FAILED_SHORT: &str = "Refresh failed";

/// A paused refresh, said whole where [`paused_text_for`] has no room:
/// "Paused · retry in 2m".
pub fn paused_short_text(retry_in_secs: u64) -> String {
    format!("Paused \u{b7} retry in {}", human_duration(retry_in_secs))
}

/// A failed check that will be tried again: `message` is the error.
pub fn retrying_text(message: &str, retry_in_secs: u64) -> String {
    format!("{message} — retrying in {}", human_duration(retry_in_secs))
}

/// An unavailable fact is not evidence that no PR satisfies the filter.
pub fn unavailable_filter_text(terms: &[&str]) -> Option<String> {
    (!terms.is_empty()).then(|| {
        format!(
            "This provider cannot determine matches for {}.",
            terms.join(", ")
        )
    })
}

/// Empty search result when the absence of a confirmed match isn't a clear board.
pub const NO_CONFIRMED_CONFLICT_TEXT: &str = RequestNoun::Pull.no_confirmed_conflict_text();

/// Explain why an unchecked PR isn't listed, including when a known conflict is.
pub fn unknown_conflict_notice(count: usize) -> Option<String> {
    RequestNoun::Pull.unknown_conflict_notice(count)
}

/// All open's empty body when GitHub answered the whole filter, or every open
/// PR is loaded, and nothing matched: a statement about the repository, not
/// about what happens to be loaded. `filter` is the search as the reader
/// wrote it.
pub fn all_open_no_match_text(filter: &str) -> String {
    RequestNoun::Pull.all_open_no_match_text(filter)
}

/// The status line specific to the active queue. Keeps the "synced Xm ago"
/// anchor visible during a background refresh, so switching views feels like
/// navigation rather than a command re-run.
pub fn queue_sync_text(
    mode: Mode,
    all_repos: bool,
    syncing: bool,
    synced_secs_ago: Option<i64>,
) -> String {
    RequestNoun::Pull.queue_sync_text(mode, all_repos, syncing, synced_secs_ago)
}

impl RequestNoun {
    pub const fn no_confirmed_conflict_text(self) -> &'static str {
        request_text!(
            self,
            "No loaded ",
            " has a confirmed conflict matching the filter."
        )
    }

    pub fn unknown_conflict_notice(self, count: usize) -> Option<String> {
        (count > 0).then(|| {
            format!(
                "is:conflict excludes {} with unknown conflict status.",
                counted_requests(count, self.short())
            )
        })
    }

    pub fn no_loaded_match_text(self, filter: &str) -> String {
        let request = self.short();
        format!("No loaded {request}s match {filter} — clear the search or load more.")
    }

    /// [`Self::no_loaded_match_text`], suggesting loading more only when
    /// there is another page to load; otherwise it ends at clearing the
    /// search.
    pub fn no_loaded_match_text_paged(self, filter: &str, more: bool) -> String {
        if more {
            return self.no_loaded_match_text(filter);
        }
        let request = self.short();
        format!("No loaded {request}s match {filter} — clear the search.")
    }

    pub fn all_open_no_match_text(self, filter: &str) -> String {
        let request = self.short();
        let place = self.choose("repository", "project");
        format!("No open {request}s in this {place} match {filter}.")
    }

    pub fn queue_sync_text(
        self,
        mode: Mode,
        all_repos: bool,
        syncing: bool,
        synced_secs_ago: Option<i64>,
    ) -> String {
        match (syncing, synced_secs_ago) {
            (_, None) => self.queue_loading_text(mode, all_repos).to_string(),
            (true, Some(secs)) => {
                let what = match (mode, all_repos) {
                    (Mode::Authored, true) if self == Self::Pull => "involving PRs",
                    (Mode::Authored, _) => request_text!(self, "your ", "s"),
                    (Mode::Review, _) => "review queue",
                    (Mode::AllOpen, _) => self.open_requests(),
                };
                format!("Updating {what}… · synced {}", relative(secs))
            }
            (false, Some(secs)) => format!("synced {}", relative(secs)),
        }
    }

    fn open_requests(self) -> &'static str {
        request_text!(self, "open ", "s")
    }
}

/// The status while a refresh runs, once it knows which request it waits
/// for ([`FetchStep`]): what it is loading and for how many seconds, so a
/// search GitHub takes 10 s over reads as progress, not a hang. `retry` is a
/// full page GitHub gave up on, asked again with fewer rows. A board already
/// on screen keeps its "synced" anchor, as in [`queue_sync_text`].
pub fn fetch_progress_text(
    mode: Mode,
    all_repos: bool,
    step: FetchStep,
    retry: bool,
    elapsed_secs: u64,
    synced_secs_ago: Option<i64>,
) -> String {
    RequestNoun::Pull.fetch_progress_text(
        mode,
        all_repos,
        step,
        retry,
        elapsed_secs,
        synced_secs_ago,
    )
}

pub fn fetch_progress_text_for(
    mode: Mode,
    all_repos: bool,
    step: FetchStep,
    retry: bool,
    elapsed_secs: u64,
    synced_secs_ago: Option<i64>,
    provider: &str,
) -> String {
    RequestNoun::Pull.fetch_progress_text_for(
        mode,
        all_repos,
        step,
        retry,
        elapsed_secs,
        synced_secs_ago,
        provider,
    )
}

impl RequestNoun {
    pub fn fetch_progress_text(
        self,
        mode: Mode,
        all_repos: bool,
        step: FetchStep,
        retry: bool,
        elapsed_secs: u64,
        synced_secs_ago: Option<i64>,
    ) -> String {
        self.fetch_progress_text_for(
            mode,
            all_repos,
            step,
            retry,
            elapsed_secs,
            synced_secs_ago,
            crate::provider::GITHUB_NAME,
        )
    }

    #[allow(clippy::too_many_arguments)] // The provider-aware method keeps the existing arguments.
    pub fn fetch_progress_text_for(
        self,
        mode: Mode,
        all_repos: bool,
        step: FetchStep,
        retry: bool,
        elapsed_secs: u64,
        synced_secs_ago: Option<i64>,
        provider: &str,
    ) -> String {
        let request = self.short();
        let verb = if synced_secs_ago.is_some() {
            "Updating"
        } else {
            "Loading"
        };
        let doing = match step {
            FetchStep::Search | FetchStep::ReviewRequested | FetchStep::MorePages { .. }
                if retry =>
            {
                // GitHub steps down twice, 30 rows and then 15 (Oliver,
                // 2026-12-10), so the sentence names no number.
                format!("{provider} took too long; asking for fewer {request}s at a time")
            }
            FetchStep::Search => {
                let what = match (mode, all_repos) {
                    (Mode::Authored, true) if self == Self::Pull => "pull requests involving you",
                    (Mode::Authored, _) => request_text!(self, "your open ", "s"),
                    (Mode::Review, _) => "review queue",
                    (Mode::AllOpen, _) => self.open_requests(),
                };
                format!("{verb} {what}")
            }
            FetchStep::ReviewRequested => format!("{verb} review requests (1 of 2)"),
            FetchStep::ReviewAvailable => format!("{verb} {request}s available to review (2 of 2)"),
            FetchStep::MorePages { loaded, total } => {
                let count = match total {
                    Some(total) => format!("{loaded} of {total}"),
                    None => loaded.to_string(),
                };
                if synced_secs_ago.is_some() {
                    format!("Updating ({count} {request}s so far)")
                } else {
                    format!("Loading more {request}s ({count} so far)")
                }
            }
            FetchStep::Turns => "Checking who answered last on open threads".to_owned(),
        };
        let mut text = if elapsed_secs == 0 {
            format!("{doing}…")
        } else {
            format!("{doing}… {elapsed_secs} s")
        };
        if let Some(secs) = synced_secs_ago {
            text.push_str(&format!(" · synced {}", relative(secs)));
        }
        text
    }
}

/// The older-data notice's button: one refresh, now.
pub const REFRESH_NOW_LABEL: &str = "Refresh now";

/// Where the next refresh stands, for the line under the older-data notice's
/// title ([`stale_board_notice`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshProgress<'a> {
    /// A refresh is under way.
    Syncing,
    /// Refreshing is paused; the text is [`paused_text`]'s.
    Paused(&'a str),
    /// The last refresh failed; `retry_in_secs` counts down to the automatic
    /// retry when one is scheduled.
    Failed { retry_in_secs: Option<u64> },
    /// Nothing is under way and nothing failed.
    Idle,
}

/// The line under the older-data notice's title on GitHub: where the next
/// refresh stands, then what may have happened since the last one.
pub fn stale_board_detail(progress: RefreshProgress<'_>) -> String {
    RequestNoun::Pull.stale_board_detail(crate::provider::GITHUB_NAME, progress)
}

impl RequestNoun {
    pub fn stale_board_detail(self, provider: &str, progress: RefreshProgress<'_>) -> String {
        let progress = match progress {
            RefreshProgress::Syncing => format!("Updating from {provider}…"),
            RefreshProgress::Paused(paused) => format!("Refresh paused: {paused}."),
            RefreshProgress::Failed {
                retry_in_secs: Some(secs),
            } => format!(
                "Couldn't refresh from {provider} — retrying in {}.",
                human_duration(secs)
            ),
            RefreshProgress::Failed {
                retry_in_secs: None,
            } => format!("Couldn't refresh from {provider}."),
            RefreshProgress::Idle => format!("Refresh to check {provider}."),
        };
        format!("{progress} {}s may have changed or merged.", self.short())
    }
}

/// A visible warning once the displayed snapshot is at least one configured
/// refresh interval old. It remains true even if a refresh fails or pauses,
/// and applies to empty snapshots too. No snapshot is still initial loading.
pub fn stale_board_notice(
    synced_secs_ago: Option<i64>,
    refresh_interval_secs: u64,
) -> Option<String> {
    let age = u64::try_from(synced_secs_ago?).ok()?;
    (age >= refresh_interval_secs).then(|| {
        format!(
            "Showing older data · last synced {} ago",
            human_duration(age)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disconnect_names_what_goes_and_what_stays() {
        let own = disconnect_removes_text("octo", "github.com", true);
        for part in [
            "watches and snoozes",
            "reading places and Viewed marks",
            "saved boards",
            "for octo on github.com",
            "and the stored token",
            "cannot be undone",
        ] {
            assert!(own.contains(part), "{part}: {own}");
        }
        assert!(!disconnect_removes_text("octo", "github.com", false).contains("token"));
        assert_eq!(
            disconnect_keeps_text(None),
            "Your settings and themes stay."
        );
        // Retry alone is enough while a login is left: no other step is named.
        assert_eq!(
            after_disconnect_text(Some("the GitHub CLI login")),
            "You disconnected. Choose Retry to connect again with the GitHub CLI login."
        );
        assert_eq!(after_disconnect_text(None), "You disconnected.");
        assert!(disconnect_keeps_text(Some("the GitHub CLI login"))
            .contains("so does the GitHub CLI login"));

        assert_eq!(
            remove_unused_token_text(None, "github.com", None, false),
            "This removes the stored token on github.com, which is not in use. It cannot be undone."
        );
        let other = remove_unused_token_text(Some("hubot"), "github.com", Some("octo"), true);
        assert!(other.contains("token for hubot on github.com"), "{other}");
        assert!(other.contains("that account's watches"), "{other}");
        assert!(
            other.ends_with("octo stays signed in and keeps everything."),
            "{other}"
        );

        assert!(disconnect_incomplete_text("octo", "github.com").contains("still connected"));
        assert!(disconnect_unidentified_text("github.com").contains("saved boards stay"));
    }

    #[test]
    fn the_agents_toggle_names_the_setting_where_only_it_names_agents() {
        let pull = RequestNoun::Pull;
        assert_eq!(
            pull.agent_authors_toggle_tooltip(false),
            format!(
                "Show PRs whose author matches your agent_authors setting. {}",
                pull.quick_filter_count_note()
            )
        );
        assert_eq!(
            pull.agent_authors_toggle_tooltip(true),
            pull.agent_toggle_tooltip(true, 0)
        );
    }
    use crate::provider::{Capabilities, GITLAB_NAME, PUSHIN_NAME};

    #[test]
    fn recent_first_wording_is_the_desktop_text() {
        assert_eq!(RECENT_FIRST_TOGGLE_LABEL, "Recent first");
        assert_eq!(
            recent_first_toggle_tooltip(true),
            "Listing the most recently updated PRs first in each section. Click to go back to the default order."
        );
        assert_eq!(
            recent_first_toggle_tooltip(false),
            "List the most recently updated PRs first in each section; sections and stacks stay as they are"
        );
        for noun in [RequestNoun::Pull, RequestNoun::Merge] {
            let request = noun.short();
            assert_eq!(
                noun.recent_first_toggle_tooltip(true),
                format!("Listing the most recently updated {request}s first in each section. Click to go back to the default order.")
            );
            assert_eq!(
                noun.recent_first_toggle_tooltip(false),
                format!("List the most recently updated {request}s first in each section; sections and stacks stay as they are")
            );
        }
    }

    #[test]
    fn merge_request_status_has_static_copy_and_keeps_the_empty_queue_action() {
        use crate::provider::said;
        let noun = RequestNoun::Merge;
        let title: &'static str = noun.view_title(Mode::Authored, true, true);
        assert_eq!(title, said("My MRs", "My PRs"));
        assert_eq!(
            noun.queue_sync_text(Mode::Authored, true, false, None),
            said("Loading your open MRs…", "Loading your open PRs…")
        );
        assert_eq!(
            noun.queue_empty_for(Mode::Review, true, true, Capabilities::GITLAB, true),
            QueueEmpty {
                text: said(
                    "Nothing in the MRs loaded so far needs your review.",
                    "Nothing in the PRs loaded so far needs your review."
                ),
                action: Some(EmptyAction::LoadMore),
            }
        );
        assert_eq!(
            noun.no_confirmed_conflict_text(),
            said(
                "No loaded MR has a confirmed conflict matching the filter.",
                "No loaded PR has a confirmed conflict matching the filter."
            )
        );
        assert_eq!(noun.unknown_conflict_notice(0), None);
        assert_eq!(
            noun.unknown_conflict_notice(1).as_deref(),
            Some(said(
                "is:conflict excludes 1 MR with unknown conflict status.",
                "is:conflict excludes 1 PR with unknown conflict status."
            ))
        );
        assert_eq!(
            noun.unknown_conflict_notice(3).as_deref(),
            Some(said(
                "is:conflict excludes 3 MRs with unknown conflict status.",
                "is:conflict excludes 3 PRs with unknown conflict status."
            ))
        );
    }

    /// GitLab's unit is a project: the All open texts, the empty-queue
    /// button and the count tooltip name one; GitHub's (and Pushin's, which
    /// reads as a pull request) say what they always said.
    #[test]
    fn gitlab_names_the_project_where_github_names_the_repository() {
        let all_open = |total: Option<u64>, filtered: bool| HeaderCounts {
            mode: Mode::AllOpen,
            total,
            filtered,
            truncated: false,
            loaded: 60,
            ..counts(0, true, 0, (0, 0))
        };
        let tip = |noun: RequestNoun, filtered: bool| {
            noun.header_counts_for(
                &all_open(Some(119), filtered),
                BadgeName::Dock,
                "GitLab",
                true,
            )
            .1
        };
        for (noun, place, request) in [
            (RequestNoun::Pull, "repository", "PR"),
            (
                RequestNoun::Merge,
                crate::provider::said("project", "repository"),
                crate::provider::said("MR", "PR"),
            ),
        ] {
            assert_eq!(
                noun.all_open_needs_repository(),
                format!("Pick a {place} to see all of its open {request}s.")
            );
            assert_eq!(
                noun.queue_empty(Mode::AllOpen, false, false).text,
                format!("No open {request}s in this {place}")
            );
            assert_eq!(
                noun.all_open_no_match_text("label:x"),
                format!("No open {request}s in this {place} match label:x.")
            );
            assert!(
                tip(noun, false).starts_with(&format!(
                    "60 of the 119 {request}s that are open in this {place} are loaded"
                )),
                "{}",
                tip(noun, false)
            );
            // The loaded/total distinction stays: a filtered total counts
            // matches, not the project.
            assert!(tip(noun, true).starts_with(&format!(
                "60 of the 119 {request}s that match the filter are loaded"
            )));
        }
        assert_eq!(
            EmptyAction::ShowAllRepositories.label(),
            "Show all repositories"
        );
        assert_eq!(
            EmptyAction::ShowAllRepositories.label_for(RequestNoun::Pull),
            "Show all repositories"
        );
        assert_eq!(
            EmptyAction::ShowAllRepositories.label_for(RequestNoun::Merge),
            crate::provider::said("Show all projects", "Show all repositories")
        );
        assert_eq!(
            EmptyAction::LoadMore.label_for(RequestNoun::Merge),
            "Load more"
        );
    }

    #[test]
    fn merge_request_copy_does_not_rewrite_interpolated_text() {
        use crate::provider::said;
        let noun = RequestNoun::Merge;
        let filter = "label:PRs \"pull request #23\"";
        assert_eq!(
            noun.all_open_no_match_text(filter),
            said(
                "No open MRs in this project match label:PRs \"pull request #23\".",
                "No open PRs in this repository match label:PRs \"pull request #23\"."
            )
        );
        assert_eq!(
            noun.changed_marker_tooltip_for(&["New PRs from #23".into()], GITLAB_NAME),
            said(
                "Changed since you last selected it: New PRs from #23. Select the MR to clear.",
                "Changed since you last selected it: New PRs from #23. Select the PR to clear."
            )
        );
        assert_eq!(
            noun.selection_done_text_for(
                SelectionDone::Opened {
                    opened: 1,
                    selected: 1
                },
                "PR Tools",
            ),
            said("Opened 1 MR on PR Tools", "Opened 1 PR on PR Tools")
        );
        assert_eq!(
            noun.changed_toggle_tooltip(false, 2),
            said(
                "Show only MRs changed since you looked. The count includes all loaded MRs, including those hidden by your search.",
                "Show only PRs changed since you looked. The count includes all loaded PRs, including those hidden by your search."
            )
        );
        assert_eq!(
            noun.access_notice(&AccessGaps { other: 2, pull_requests: 1, ..Default::default() }).as_deref(),
            Some(said(
                "This token can't read some details of 2 merge requests and 1 merge request at all.",
                "This token can't read some details of 2 pull requests and 1 pull request at all."
            ))
        );
    }

    #[test]
    fn fetch_retry_changes_only_the_request_noun_not_the_provider_behavior() {
        let retry = |noun: RequestNoun, provider| {
            noun.fetch_progress_text_for(
                Mode::AllOpen,
                false,
                FetchStep::Search,
                true,
                7,
                Some(180),
                provider,
            )
        };
        assert_eq!(
            retry(RequestNoun::Merge, GITLAB_NAME),
            crate::provider::said(
                "GitLab took too long; asking for fewer MRs at a time… 7 s · synced 3m ago",
                "GitLab took too long; asking for fewer PRs at a time… 7 s · synced 3m ago"
            )
        );
        assert_eq!(
            retry(RequestNoun::Pull, PUSHIN_NAME),
            "Pushin took too long; asking for fewer PRs at a time… 7 s · synced 3m ago"
        );
    }

    #[test]
    fn a_selection_s_footer_says_what_happened_and_counts_in_prs() {
        assert_eq!(selected_count_text(3), "3 selected");
        assert_eq!(
            selection_done_text(SelectionDone::Opened {
                opened: 3,
                selected: 3
            }),
            "Opened 3 PRs on GitHub"
        );
        assert_eq!(
            selection_done_text(SelectionDone::Opened {
                opened: MAX_OPEN_TOGETHER,
                selected: 23
            }),
            "Opened the first 10 of 23 PRs on GitHub"
        );
        assert_eq!(
            selection_done_text(SelectionDone::UrlsCopied(1)),
            "PR URL copied"
        );
        assert_eq!(
            selection_done_text(SelectionDone::UrlsCopied(4)),
            "4 PR URLs copied"
        );
        assert_eq!(
            selection_done_text(SelectionDone::Watching(1)),
            "Watching 1 PR"
        );
        assert_eq!(
            selection_done_text(SelectionDone::Unwatched(2)),
            "Stopped watching 2 PRs"
        );
        assert_eq!(
            selection_done_text(SelectionDone::Snoozed(2)),
            "Snoozed 2 PRs"
        );
        assert_eq!(
            selection_done_text(SelectionDone::SnoozesCancelled(2)),
            "Snooze cancelled for 2 PRs"
        );
    }

    #[test]
    fn the_token_reach_notes_stand_alone_one_per_kind_of_token() {
        let fine = fine_grained_reach_note();
        assert!(fine.contains("no error to explain it"), "{fine}");
        assert!(
            fine.contains("resource owner") && !fine.contains("you own"),
            "GitHub's term, not one that reads as any token you made: {fine}"
        );
        assert!(
            !fine.to_lowercase().contains("classic"),
            "a card for one kind of token must not describe the other: {fine}"
        );
        let classic = classic_reach_note();
        assert!(classic.contains("reads CI"), "{classic}");
        assert!(
            !classic.contains("only kind"),
            "the gh login and a device-flow token read CI too: {classic}"
        );
        for note in [fine, classic] {
            assert!(
                !note.contains('\n'),
                "one paragraph, wrapped by the front end"
            );
        }
        assert!(pasted_token_reach_notice().starts_with("Using your pasted token"));
    }

    #[test]
    fn the_device_code_waiting_note_names_the_page_and_says_it_continues() {
        let note = device_code_waiting_note("https://github.com/login/device");
        assert_eq!(
            note,
            "Open https://github.com/login/device, sign in to GitHub, and enter the code. PR \
             Marmot is waiting and will continue on its own."
        );
        assert!(
            !note.contains("type"),
            "the code is pasted on an iPad, not typed: {note}"
        );
        assert!(
            !note.contains('\n'),
            "one paragraph, wrapped by the front end"
        );
    }

    #[test]
    fn the_organization_approval_note_is_one_plain_sentence_pair() {
        assert_eq!(
            organization_approval_note(),
            "An organization that restricts OAuth apps hides its repositories from this sign-in \
             until an owner approves PR Marmot. GitHub offers the request next to the organization \
             when you authorize."
        );
        assert!(!organization_approval_note().contains("CLI"));
    }

    fn counts(
        need_you: usize,
        complete: bool,
        followed: usize,
        tracked: (usize, usize),
    ) -> HeaderCounts {
        HeaderCounts {
            loaded: 56,
            truncated: true,
            mode: Mode::Authored,
            all_repos: false,
            need_you,
            badge: need_you,
            badge_complete: complete,
            followed,
            tracked_loaded: tracked.0,
            tracked_total: tracked.1,
            total: None,
            filtered: false,
        }
    }

    #[test]
    fn the_header_says_who_needs_you_in_plain_words() {
        let line = |c: HeaderCounts| header_counts(&c, BadgeName::Dock).0;
        assert_eq!(
            line(counts(0, true, 0, (0, 0))),
            "56 loaded · partial results · nothing needs you"
        );
        assert_eq!(
            line(counts(1, false, 2, (2, 2))),
            "56 loaded · partial results · 1 needs you · 2 watched/snoozed"
        );
        let (_, tip) = header_counts(&counts(3, false, 2, (2, 2)), BadgeName::Dock);
        assert_eq!(
            tip,
            "56 PRs loaded in this view; GitHub has more (Load more).\n\
             3 need you: your PRs under Needs action, not counting snoozed ones.\n\
             The Dock badge shows 3: your PRs that need action plus reviews requested \
             from you, not counting snoozed ones. Only the views loaded \
             since launch are counted so far.\n\
             2 watched/snoozed: the PRs in this view you watch or snoozed.\n\
             Each refresh also checks all 2 PRs you watch or snoozed, in any view."
        );
    }

    /// The watched/snoozed count is this view's, like every other number in
    /// the line; the ones followed elsewhere are only in the explanation.
    #[test]
    fn the_watched_count_is_the_views_and_the_rest_are_explained() {
        let (line, tip) = header_counts(&counts(3, true, 0, (50, 64)), BadgeName::Dock);
        assert_eq!(line, "56 loaded · partial results · 3 need you");
        assert!(!tip.contains("watched/snoozed"), "{tip}");
        assert!(
            tip.ends_with(
                "\nEach refresh also checks 50 of the 64 PRs you watch or snoozed, in any \
                 view, taking turns."
            ),
            "{tip}"
        );
        let (line, tip) = header_counts(&counts(0, true, 1, (1, 1)), BadgeName::Dock);
        assert_eq!(
            line,
            "56 loaded · partial results · nothing needs you · 1 watched/snoozed"
        );
        assert!(
            tip.ends_with(
                "\n1 watched/snoozed: the PR in this view you watch or snoozed.\n\
                 Each refresh also checks the PR you watch or snoozed, in any view."
            ),
            "{tip}"
        );
    }

    fn row(category: Category, yours: bool) -> BoardRow {
        use crate::board::{Blocker, Ci, ReviewState};
        BoardRow {
            id: format!("PR_{category:?}_{yours}"),
            repo: "acme/widgets".into(),
            number: 1,
            url: "https://github.com/acme/widgets/pull/1".into(),
            title: "Change".into(),
            author: Some(if yours { "me" } else { "bob" }.into()),
            draft: category == Category::Draft,
            category,
            ci: Ci::Pass,
            conflict: !yours,
            review_state: ReviewState::Waiting,
            // Your own PR under Needs action says why; someone else's carries
            // the fact (a conflict) and no blockers.
            blockers: if yours && category == Category::Action {
                vec![Blocker::MergeConflict]
            } else {
                Vec::new()
            },
            created_at: "2026-09-01T10:00:00Z".into(),
            ..Default::default()
        }
    }

    /// Every view counts what the badge counts: your own PRs under Needs
    /// action and the reviews asked of you. A teammate's Needs action PR
    /// (Involving me, All open) and Available to review never count.
    #[test]
    fn every_view_counts_what_the_badge_counts() {
        let rows = [
            row(Category::Action, true),
            row(Category::Action, false),
            row(Category::Todo, false),
            row(Category::Available, false),
            row(Category::Await, true),
            row(Category::Await, false),
            row(Category::Done, false),
            row(Category::Draft, true),
        ];
        let counted: Vec<_> = rows
            .iter()
            .filter(|row| row_needs_you(row))
            .map(|row| row.id.as_str())
            .collect();
        assert_eq!(counted, ["PR_Action_true", "PR_Todo_false"]);
        assert!(needs_you_here(Mode::Authored, Category::Action));
        assert!(needs_you_here(Mode::Review, Category::Todo));
        assert!(!needs_you_here(Mode::Review, Category::Available));
        assert!(!needs_you_here(Mode::AllOpen, Category::Available));
    }

    /// The header's "need you" and the Needs you filter's count are one
    /// number: the rows `row_needs_you` counts, minus the snoozed ones.
    #[test]
    fn the_need_you_count_leaves_out_snoozed_rows() {
        let rows = [
            row(Category::Action, true),
            row(Category::Todo, false),
            row(Category::Available, false),
        ];
        assert_eq!(need_you_count(&rows, |_| false), 2);
        assert_eq!(
            need_you_count(&rows, |row| row.category == Category::Todo),
            1
        );
    }

    /// Once both views have loaded, the badge is the total, but the header
    /// still counts only the view on screen.
    #[test]
    fn the_header_counts_this_view_even_when_the_badge_covers_both() {
        let both_loaded = |mode, need_you| HeaderCounts {
            loaded: 5,
            truncated: false,
            mode,
            all_repos: true,
            need_you,
            badge: 3,
            badge_complete: true,
            followed: 0,
            tracked_loaded: 0,
            tracked_total: 0,
            total: None,
            filtered: false,
        };
        let (line, tip) = header_counts(&both_loaded(Mode::Review, 1), BadgeName::Dock);
        assert_eq!(line, "5 loaded · 1 needs you");
        assert_eq!(
            tip,
            "5 PRs loaded in this view.\n\
             1 needs you: the PRs under Requested from you, not counting snoozed ones. \
             Available to review never counts: nobody asked you.\n\
             The Dock badge shows 3: your PRs that need action plus reviews requested \
             from you, not counting snoozed ones."
        );
        let (line, tip) = header_counts(&both_loaded(Mode::Authored, 2), BadgeName::Dock);
        assert_eq!(line, "5 loaded · 2 need you");
        // Involving me holds a review asked of you, as All open does.
        assert!(tip.contains(
            "2 need you: Requested from you and your own PRs under Needs action, not counting"
        ));
        assert!(tip.contains("The Dock badge shows 3: your PRs"));
        assert!(!tip.contains("so far"));
        // My PRs, one repository, holds only your own.
        let mine = HeaderCounts {
            all_repos: false,
            ..both_loaded(Mode::Authored, 2)
        };
        let (_, tip) = header_counts(&mine, BadgeName::Dock);
        assert!(tip.contains("2 need you: your PRs under Needs action, not counting"));
    }

    #[test]
    fn a_board_is_partial_while_the_view_holds_more_than_it_loaded() {
        let counts = |mode, loaded, total, truncated| HeaderCounts {
            loaded,
            truncated,
            mode,
            all_repos: false,
            need_you: 0,
            badge: 0,
            badge_complete: true,
            followed: 0,
            tracked_loaded: 0,
            tracked_total: 0,
            total,
            filtered: false,
        };
        assert!(counts(Mode::Authored, 60, None, true).is_partial());
        assert!(!counts(Mode::Authored, 4, None, false).is_partial());
        assert!(counts(Mode::AllOpen, 60, Some(119), false).is_partial());
        assert!(!counts(Mode::AllOpen, 119, Some(119), false).is_partial());
        // A total only All open asks for counts nowhere else.
        assert!(!counts(Mode::Review, 7, Some(119), false).is_partial());
        assert_eq!(HEADER_PARTIAL_SHORT, "Partial");
    }

    #[test]
    fn all_open_counts_against_what_github_found() {
        let all_open = |loaded, total, filtered, truncated| HeaderCounts {
            loaded,
            truncated,
            mode: Mode::AllOpen,
            all_repos: false,
            need_you: 1,
            badge: 4,
            badge_complete: true,
            followed: 0,
            tracked_loaded: 0,
            tracked_total: 0,
            total: Some(total),
            filtered,
        };
        let (line, tip) = header_counts(&all_open(60, 759, false, true), BadgeName::Dock);
        assert_eq!(line, "60 of 759 open · 1 needs you");
        assert_eq!(
            tip,
            "60 of the 759 PRs that are open in this repository are loaded; Load more \
             fetches the next ones.\n\
             1 needs you: Requested from you and your own PRs under Needs action, not \
             counting snoozed ones.\n\
             The Dock badge shows 4: your PRs that need action plus reviews requested \
             from you, not counting snoozed ones."
        );
        let (line, tip) = header_counts(&all_open(12, 12, true, false), BadgeName::Dock);
        assert_eq!(line, "12 match · 1 needs you");
        assert!(tip.starts_with("12 of the 12 PRs that match the filter are loaded."));
        let mine = HeaderCounts {
            mode: Mode::Authored,
            ..all_open(60, 759, false, true)
        };
        assert_eq!(
            header_counts(&mine, BadgeName::Dock).0,
            "60 loaded · partial results · 1 needs you",
            "My PRs keeps its own line"
        );
    }

    #[test]
    fn partial_results_name_the_provider_even_before_any_rows_match() {
        let c = HeaderCounts {
            loaded: 0,
            ..counts(0, true, 0, (0, 0))
        };
        let tip = |provider, more| header_counts_for(&c, BadgeName::Dock, provider, more).1;
        assert!(tip("GitHub", false).contains("; GitHub has more (Load more)."));
        assert!(tip("Pushin", true).contains("; Pushin has more (Load more)."));
        assert!(tip("GitLab", false).contains("; these are partial results from GitLab."));
    }

    #[test]
    fn load_more_says_how_many_joined_their_sections() {
        assert_eq!(
            loaded_more_text(60),
            "60 more PRs loaded, sorted into their sections"
        );
        assert_eq!(
            loaded_more_text(1),
            "1 more PR loaded, sorted into its section"
        );
        assert_eq!(
            loaded_more_text(0),
            "The next page added no PRs to this view"
        );
    }

    #[test]
    fn all_open_says_when_a_filter_only_looked_at_the_loaded_prs() {
        let terms = ["“login”".to_owned(), "is:stale".to_owned()];
        assert_eq!(
            all_open_local_filter_notice(&terms, 60, Some(759), true).as_deref(),
            Some("Only the 60 loaded PRs of 759 are checked for “login” and is:stale. Load more to check more.")
        );
        assert_eq!(
            all_open_local_filter_notice(&terms[..1], 300, Some(759), false).as_deref(),
            Some("Only the 300 loaded PRs of 759 are checked for “login”.")
        );
        assert_eq!(
            all_open_local_filter_notice(&terms, 59, Some(59), false),
            None
        );
        assert_eq!(all_open_local_filter_notice(&[], 60, Some(759), true), None);
    }

    #[test]
    fn the_ipad_says_app_icon_where_the_desktop_says_dock() {
        let (_, tip) = header_counts(&counts(3, true, 0, (0, 0)), BadgeName::AppIcon);
        assert!(
            tip.contains("The app icon badge shows 3: your PRs"),
            "{tip}"
        );
        assert!(!tip.contains("Dock"));
    }

    #[test]
    fn the_toggles_say_what_they_will_do_and_that_they_count_everything_loaded() {
        let note = " The count includes all loaded PRs, including those hidden by your search.";
        let said = |sentence: &str| format!("{sentence}{note}");
        assert_eq!(
            changed_toggle_tooltip(false, 0),
            said("No loaded PRs changed since you looked.")
        );
        assert_eq!(
            changed_toggle_tooltip(false, 4),
            said("Show only PRs changed since you looked.")
        );
        assert_eq!(
            changed_toggle_tooltip(true, 4),
            said("Turn off this filter.")
        );
        // Snoozed folds its group rather than filtering.
        assert_eq!(
            snoozed_toggle_tooltip(false, 0),
            said("No snoozed PRs here.")
        );
        assert_eq!(
            snoozed_toggle_tooltip(false, 3),
            said("Show the snoozed PRs.")
        );
        assert_eq!(
            snoozed_toggle_tooltip(true, 3),
            said("Collapse the snoozed PRs.")
        );
    }

    #[test]
    fn the_api_budget_readout_explains_itself_on_hover() {
        assert_eq!(
            api_budget_tooltip(4937, 5000),
            "GitHub API points left this hour: 4937 of 5000. A refresh spends a few; \
             refreshing pauses at 50 so the rest stays for your own tools, and GitHub \
             starts a fresh hour on its own."
        );
    }

    #[test]
    fn the_quick_filters_say_what_they_will_do_and_that_they_count_everything_loaded() {
        let note = " The count includes all loaded PRs, including those hidden by your search.";
        let said = |sentence: &str| format!("{sentence}{note}");
        assert_eq!(NEEDS_YOU_TOGGLE_LABEL, "Needs you");
        assert_eq!(STALE_TOGGLE_LABEL, "Stale");
        assert_eq!(
            needs_you_toggle_tooltip(false, 0),
            said("Nothing loaded here needs you.")
        );
        assert_eq!(
            needs_you_toggle_tooltip(false, 5),
            said("Show only PRs that need you.")
        );
        assert_eq!(
            needs_you_toggle_tooltip(true, 5),
            said("Turn off this filter.")
        );
        assert_eq!(
            stale_toggle_tooltip(false, 0, 3),
            said("No loaded PR has waited 3 days or longer for a reviewer.")
        );
        assert_eq!(
            stale_toggle_tooltip(false, 1, 1),
            said("Show only PRs waiting a day or longer for a reviewer.")
        );
        assert_eq!(
            stale_toggle_tooltip(true, 4, 7),
            said("Turn off this filter.")
        );
        assert_eq!(
            agent_toggle_tooltip(false, 0),
            said("No loaded PR was opened by a coding agent or bot.")
        );
        assert_eq!(
            agent_toggle_tooltip(false, 2),
            said("Show only PRs opened by a coding agent or bot.")
        );
        assert_eq!(agent_toggle_tooltip(true, 2), said("Turn off this filter."));
        assert_eq!(
            approved_toggle_tooltip(false, 0),
            said("No loaded PR is approved.")
        );
        assert_eq!(
            approved_toggle_tooltip(false, 3),
            said("Show only approved PRs, your own approvals included.")
        );
        assert_eq!(
            approved_toggle_tooltip(true, 3),
            said("Turn off this filter.")
        );
    }

    #[test]
    fn the_marker_says_what_changed_and_how_to_clear_it() {
        assert_eq!(
            changed_marker_tooltip(&["New commits".into(), "CI passing → failing".into()]),
            "Changed since you last selected it: New commits · CI passing → failing. \
             Select the PR to clear."
        );
        assert_eq!(
            changed_marker_tooltip(&[]),
            "Changed since you last selected it: Changed on GitHub. Select the PR to clear."
        );
    }

    #[test]
    fn durations_read_as_words_in_both_directions() {
        assert_eq!(relative(0), "just now");
        assert_eq!(relative(59), "just now");
        assert_eq!(relative(180), "3m ago");
        assert_eq!(relative(8_100), "2h 15m ago");
        assert_eq!(relative(-5), "just now");
        assert_eq!(human_duration(45), "45s");
        assert_eq!(human_duration(600), "10m");
        assert_eq!(human_duration(3_900), "1h 5m");
    }

    #[test]
    fn the_sync_line_keeps_the_anchor_while_it_refreshes() {
        assert_eq!(
            queue_sync_text(Mode::Authored, true, false, None),
            "Loading pull requests involving you…"
        );
        assert_eq!(
            queue_sync_text(Mode::Authored, false, true, None),
            "Loading your open PRs…"
        );
        assert_eq!(
            queue_sync_text(Mode::Review, true, true, Some(300)),
            "Updating review queue… · synced 5m ago"
        );
        assert_eq!(
            queue_sync_text(Mode::Authored, true, false, Some(120)),
            "synced 2m ago"
        );
    }

    #[test]
    fn the_short_states_say_the_state_whole() {
        assert_eq!(REFRESH_FAILED_SHORT, "Refresh failed");
        assert_eq!(paused_short_text(120), "Paused · retry in 2m");
        assert_eq!(paused_short_text(15), "Paused · retry in 15s");
    }

    #[test]
    fn retrying_text_is_the_desktop_and_cli_text() {
        assert_eq!(
            retrying_text("Couldn't reach GitHub", 15),
            "Couldn't reach GitHub — retrying in 15s"
        );
        assert_eq!(retrying_text("x", 60), "x — retrying in 1m");
    }

    #[test]
    fn older_data_detail_and_button_are_the_desktop_text() {
        assert_eq!(REFRESH_NOW_LABEL, "Refresh now");
        let paused = paused_text(PauseReason::RateLimited, 90);
        for (progress, github) in [
            (
                RefreshProgress::Syncing,
                "Updating from GitHub… PRs may have changed or merged.",
            ),
            (
                RefreshProgress::Paused(&paused),
                "Refresh paused: GitHub rate limited — retrying in 1m. PRs may have changed or merged.",
            ),
            (
                RefreshProgress::Failed {
                    retry_in_secs: Some(15),
                },
                "Couldn't refresh from GitHub — retrying in 15s. PRs may have changed or merged.",
            ),
            (
                RefreshProgress::Failed {
                    retry_in_secs: None,
                },
                "Couldn't refresh from GitHub. PRs may have changed or merged.",
            ),
            (
                RefreshProgress::Idle,
                "Refresh to check GitHub. PRs may have changed or merged.",
            ),
        ] {
            assert_eq!(stale_board_detail(progress), github);
        }
        // Another provider keeps its own name and noun, as the desktop wrote it.
        assert_eq!(
            RequestNoun::Merge.stale_board_detail(
                GITLAB_NAME,
                RefreshProgress::Failed {
                    retry_in_secs: Some(60)
                }
            ),
            format!(
                "Couldn't refresh from {GITLAB_NAME} — retrying in {}. {} may have changed or merged.",
                human_duration(60),
                crate::provider::said("MRs", "PRs")
            )
        );
    }

    #[test]
    fn old_board_data_is_flagged_at_the_configured_refresh_interval() {
        for age in [None, Some(-10), Some(0), Some(299)] {
            assert_eq!(stale_board_notice(age, 300), None);
        }
        assert_eq!(
            stale_board_notice(Some(300), 300).as_deref(),
            Some("Showing older data · last synced 5m ago")
        );
        assert_eq!(stale_board_notice(Some(300), 600), None);
        assert_eq!(
            stale_board_notice(Some(86_400), 300).as_deref(),
            Some("Showing older data · last synced 24h 0m ago")
        );
        // A 30-second refresh must not call old data "synced just now".
        assert_eq!(stale_board_notice(Some(29), 30), None);
        assert_eq!(
            stale_board_notice(Some(30), 30).as_deref(),
            Some("Showing older data · last synced 30s ago")
        );
    }

    #[test]
    fn an_empty_queue_says_which_queue_is_empty() {
        assert_eq!(
            queue_empty_text(Mode::Authored, true),
            "No open pull requests involve you"
        );
        assert_eq!(
            queue_empty_text(Mode::Authored, false),
            "You have no open PRs"
        );
        assert_eq!(
            queue_empty_text(Mode::Review, true),
            "No one has asked for your review, and no PR involving you is waiting for a reviewer.",
            "an empty review queue must never read as having no PRs at all"
        );
    }

    #[test]
    fn an_empty_review_queue_says_what_it_looked_for_and_offers_the_next_step() {
        assert_eq!(
            queue_empty(Mode::Review, false, false),
            QueueEmpty {
                text: "No one has asked for your review, and no open PR here is waiting for a \
                       reviewer.",
                action: Some(EmptyAction::ShowAllRepositories),
            }
        );
        assert_eq!(queue_empty(Mode::Review, true, false).action, None);
        for all_repos in [false, true] {
            assert_eq!(
                queue_empty(Mode::Review, all_repos, true),
                QueueEmpty {
                    text: "Nothing in the PRs loaded so far needs your review.",
                    action: Some(EmptyAction::LoadMore),
                },
                "a page of candidates that all have reviewers is not the whole answer"
            );
        }
        assert_eq!(
            EmptyAction::ShowAllRepositories.label(),
            "Show all repositories"
        );
        assert_eq!(EmptyAction::LoadMore.label(), "Load more");
        assert_eq!(queue_empty(Mode::Authored, false, true).action, None);
    }

    #[test]
    fn the_view_is_called_involving_me_only_across_all_repositories() {
        assert_eq!(view_title(Mode::Authored, false, false), "My PRs");
        assert_eq!(view_title(Mode::Authored, true, false), "Involving me");
        assert_eq!(view_title(Mode::Authored, true, true), "My PRs");
        assert_eq!(view_title(Mode::Review, true, false), "Review queue");
        assert_eq!(view_title(Mode::AllOpen, false, false), "All open");
    }

    #[test]
    fn a_paused_fetch_says_why_and_for_how_long() {
        assert_eq!(
            paused_text(PauseReason::RateLimited, 240),
            "GitHub rate limited — retrying in 4m"
        );
        assert_eq!(
            paused_text(PauseReason::BudgetLow { remaining: 42 }, 900),
            "GitHub API budget low (42 left) — retrying in 15m"
        );
        assert_eq!(
            retrying_text("network unreachable", 60),
            "network unreachable — retrying in 1m"
        );
        assert_eq!(
            no_loaded_match_text("label:bug"),
            "No loaded PRs match label:bug — clear the search or load more."
        );
    }

    #[test]
    fn no_match_suggests_loading_more_only_when_there_is_more() {
        let noun = RequestNoun::Pull;
        assert_eq!(
            noun.no_loaded_match_text_paged("label:bug", true),
            "No loaded PRs match label:bug — clear the search or load more."
        );
        assert_eq!(
            noun.no_loaded_match_text_paged("label:bug", false),
            "No loaded PRs match label:bug — clear the search."
        );
        for noun in [RequestNoun::Pull, RequestNoun::Merge] {
            assert_eq!(
                noun.no_loaded_match_text_paged("x", true),
                noun.no_loaded_match_text("x")
            );
        }
        // The free function, the iPad's, is the PR noun's.
        for more in [true, false] {
            assert_eq!(
                no_loaded_match_text_paged("label:bug", more),
                RequestNoun::Pull.no_loaded_match_text_paged("label:bug", more)
            );
        }
    }

    #[test]
    fn a_token_refused_nothing_gets_no_notice() {
        assert_eq!(access_notice(&AccessGaps::default()), None);
    }

    #[test]
    fn what_a_token_was_refused_reads_as_one_line_with_the_remedy() {
        let ci_only = AccessGaps {
            ci: 24,
            ..Default::default()
        };
        assert_eq!(
            access_notice(&ci_only).as_deref(),
            Some(
                "This token can't read CI on 24 pull requests. Fine-grained tokens never see \
                 check runs; a classic token with repo and read:org does."
            )
        );
        let teams_only = AccessGaps {
            teams: 1,
            ..Default::default()
        };
        assert_eq!(
            access_notice(&teams_only).as_deref(),
            Some(
                "This token can't read which teams were asked to review 1 pull request. A \
                 classic token with read:org sees them, as does a fine-grained token with the \
                 organization's Members: read."
            )
        );
        let everything = AccessGaps {
            ci: 3,
            teams: 2,
            other: 1,
            pull_requests: 1,
        };
        assert_eq!(
            access_notice(&everything).as_deref(),
            Some(
                "This token can't read CI on 3 pull requests, which teams were asked to review \
                 2 pull requests, some details of 1 pull request and 1 pull request at all. \
                 Fine-grained tokens never see check runs; a classic token with repo and \
                 read:org does."
            )
        );
    }

    #[test]
    fn fetch_progress_names_the_request_and_counts_seconds() {
        assert_eq!(
            fetch_progress_text(
                Mode::Review,
                true,
                FetchStep::ReviewRequested,
                false,
                0,
                None
            ),
            "Loading review requests (1 of 2)…"
        );
        assert_eq!(
            fetch_progress_text(
                Mode::Review,
                true,
                FetchStep::ReviewAvailable,
                false,
                7,
                None
            ),
            "Loading PRs available to review (2 of 2)… 7 s"
        );
        assert_eq!(
            fetch_progress_text(
                Mode::Authored,
                false,
                FetchStep::Search,
                false,
                3,
                Some(240)
            ),
            format!("Updating your open PRs… 3 s · synced {}", relative(240))
        );
        assert_eq!(
            fetch_progress_text(Mode::Authored, true, FetchStep::Search, true, 11, None),
            "GitHub took too long; asking for fewer PRs at a time… 11 s"
        );
        assert_eq!(
            fetch_progress_text(Mode::Review, false, FetchStep::Turns, false, 12, None),
            "Checking who answered last on open threads… 12 s"
        );
        let more = |total| FetchStep::MorePages { loaded: 60, total };
        assert_eq!(
            fetch_progress_text(Mode::AllOpen, false, more(Some(119)), false, 3, None),
            "Loading more PRs (60 of 119 so far)… 3 s"
        );
        assert_eq!(
            fetch_progress_text(Mode::Review, true, more(None), false, 0, Some(240)),
            "Updating (60 PRs so far)… · synced 4m ago"
        );
        assert_eq!(
            fetch_progress_text(Mode::AllOpen, false, more(Some(119)), true, 9, None),
            "GitHub took too long; asking for fewer PRs at a time… 9 s"
        );
    }
}
