//! Durable, bounded attention state. Preferences stay in config TOML; mutable
//! snapshots, watches and snoozes live under XDG_STATE_HOME and are replaced
//! atomically. A corrupt or newer file is locked against writes for this run.
//!
//! The desktop app is the only writer. The CLI loads this file read-only and
//! never calls [`AttentionState::save`], so the two can run side by side.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, Offset, TimeZone, Utc};
use prmarmot_core::attention::{Observation, PersistedStore, SnapshotNamespace, SnapshotStore};
use prmarmot_core::board::{BoardRow, Category, Ci, Mode, ReviewDecision, ReviewVerdict};
use serde::{Deserialize, Serialize};

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const MAX_WATCHES: usize = 50;
pub const MAX_SNOOZES: usize = 200;
const MAX_STATE_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub status: TrackedStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedStatus {
    #[default]
    Open,
    Closed,
    Merged,
    Inaccessible,
    Unknown,
}

/// Core's, built by [`AttentionState::marks`].
pub use prmarmot_core::attention::Marks;

/// What [`AttentionState::apply_tracked_status`] changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackedUpdate {
    /// The watch's status before, when this changed it: the news.
    pub changed_from: Option<TrackedStatus>,
    /// A snooze held the PR when the status arrived. Snoozed PRs never
    /// notify, and a merge or close that ends the snooze is no exception.
    pub was_snoozed: bool,
    /// The PR merged or closed, and its snooze ended here.
    pub snooze_ended: bool,
}

impl TrackedUpdate {
    /// Whether the saved state changed.
    pub fn changed(&self) -> bool {
        self.changed_from.is_some() || self.snooze_ended
    }
}

impl TrackedStatus {
    /// The status as a reader sees it, after the PR: "acme/widgets#7 ·
    /// merged".
    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
            Self::Inaccessible => "no longer available",
            Self::Unknown => "status unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snooze {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub condition: SnoozeCondition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnoozeCondition {
    Until {
        deadline: DateTime<Utc>,
    },
    WaitingPerson {
        login: String,
        baseline_submitted_at: Option<String>,
    },
    WaitingCi {
        baseline: ObservedCi,
    },
    ReviewAgainChanged {
        baseline: ReviewRelevant,
    },
}

/// Core's, so the snooze file and the snapshot store spell CI one way.
pub use prmarmot_core::attention::ObservedCi;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRelevant {
    head_oid: Option<String>,
    review_decision: Option<ReviewDecision>,
    requested: Vec<String>,
    reviews: Vec<(Option<String>, ReviewVerdict, Option<String>)>,
    unresolved: usize,
    draft: bool,
}

impl ReviewRelevant {
    fn from_row(row: &BoardRow) -> Self {
        let mut requested = row.requested.clone();
        requested.sort();
        let mut reviews = row
            .reviews
            .iter()
            .map(|review| {
                (
                    review.login.clone(),
                    review.state.clone(),
                    review.submitted_at.clone(),
                )
            })
            .collect::<Vec<_>>();
        reviews.sort();
        Self {
            head_oid: row.head_oid.clone(),
            review_decision: row.review_decision.clone(),
            requested,
            reviews,
            unresolved: row.unresolved,
            draft: row.draft,
        }
    }
}

/// The snooze menu's words, in the desktop's order: one place, so the
/// desktop's dialog and the iPad's menu say the same thing. A person to wait
/// on is [`waiting_on`], which is also that snooze's own description.
pub const SNOOZE_ONE_HOUR: &str = "One hour";
pub const SNOOZE_UNTIL_TOMORROW: &str = "Until tomorrow";
pub const SNOOZE_WAITING_CI: &str = "Waiting for CI";
pub const SNOOZE_REVIEW_AGAIN: &str = "Review again when changed";
pub const SNOOZE_CANCEL: &str = "Cancel snooze";

/// "Waiting on alice", on the menu and as the snooze's description.
pub fn waiting_on(login: &str) -> String {
    format!("Waiting on {login}")
}

/// One choice of the snooze menu, apart from [`SNOOZE_CANCEL`], which follows
/// them while any of the rows is already snoozed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnoozeOffer {
    OneHour,
    UntilTomorrow,
    WaitingCi,
    ReviewAgain,
    /// "Waiting on <author>", from [`AttentionState::waiting_on_author`].
    WaitingOnAuthor,
}

/// The snooze menu's choices for `rows`, in menu order. "Waiting for CI"
/// only while one of them has CI running: a snooze on checks that already
/// finished could never wake (critique 2026-10-21). "Waiting on <author>"
/// only when `waiting_on_author`: one row, someone else's, with an author.
pub fn snooze_offers(rows: &[BoardRow], waiting_on_author: bool) -> Vec<SnoozeOffer> {
    let mut offers = vec![SnoozeOffer::OneHour, SnoozeOffer::UntilTomorrow];
    if rows.iter().any(|row| row.ci == Ci::Running) {
        offers.push(SnoozeOffer::WaitingCi);
    }
    offers.push(SnoozeOffer::ReviewAgain);
    if waiting_on_author {
        offers.push(SnoozeOffer::WaitingOnAuthor);
    }
    offers
}

/// The hour "Until tomorrow" wakes at, in the reader's time zone.
pub const SNOOZE_WAKE_HOUR: u32 = 9;

/// "Until tomorrow": 09:00 on the next calendar day in the reader's time
/// zone (`tz_offset_secs` east of UTC), rather than twenty-four hours from
/// now, so a snooze at 17:30 wakes with the morning and not at 17:30
/// (critique 2026-10-21). A fixed offset cannot describe a daylight-saving
/// transition; callers with a time zone should use [`until_tomorrow_in`].
pub fn until_tomorrow(now: DateTime<Utc>, tz_offset_secs: i32) -> DateTime<Utc> {
    let zone = FixedOffset::east_opt(tz_offset_secs).unwrap_or_else(|| Utc.fix());
    until_tomorrow_in(now, &zone)
}

/// 09:00 tomorrow in a time zone, using tomorrow's offset if clocks change.
pub fn until_tomorrow_in<Tz: TimeZone>(now: DateTime<Utc>, zone: &Tz) -> DateTime<Utc> {
    let today = now.with_timezone(zone).date_naive();
    today
        .succ_opt()
        .and_then(|tomorrow| tomorrow.and_hms_opt(SNOOZE_WAKE_HOUR, 0, 0))
        .and_then(|wake| zone.from_local_datetime(&wake).earliest())
        .map_or_else(
            // An unrepresentable local morning: retain a bounded snooze.
            || now + chrono::Duration::hours(24),
            |wake| wake.with_timezone(&Utc),
        )
}

impl Snooze {
    /// The sentence the desktop and the iPad show for this snooze. A deadline
    /// reads in the reader's time zone, `tz_offset_secs` east of UTC, like the
    /// Details panel's "(since …)".
    pub fn description(&self, tz_offset_secs: i32) -> String {
        self.describe(|deadline| {
            let zone = FixedOffset::east_opt(tz_offset_secs).unwrap_or_else(|| Utc.fix());
            deadline
                .with_timezone(&zone)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
    }

    /// The same sentence with a deadline in UTC, marked as such, for output
    /// that may be read on another machine or by a program (`prmarmot-cli`).
    pub fn description_utc(&self) -> String {
        self.describe(|deadline| format!("{} UTC", deadline.format("%Y-%m-%d %H:%M")))
    }

    fn describe(&self, until: impl FnOnce(&DateTime<Utc>) -> String) -> String {
        match &self.condition {
            SnoozeCondition::Until { deadline } => format!("Snoozed until {}", until(deadline)),
            SnoozeCondition::WaitingPerson { login, .. } => waiting_on(login),
            SnoozeCondition::WaitingCi { .. } => "Waiting for CI to finish".into(),
            SnoozeCondition::ReviewAgainChanged { .. } => SNOOZE_REVIEW_AGAIN.into(),
        }
    }

    /// Missing GitHub evidence never wakes a conditional snooze. Timed snoozes
    /// are evaluated from UTC alone, so restart and machine sleep are harmless.
    pub fn should_wake(&self, row: Option<&BoardRow>, now: DateTime<Utc>) -> bool {
        match &self.condition {
            SnoozeCondition::Until { deadline } => now >= *deadline,
            SnoozeCondition::WaitingPerson {
                login,
                baseline_submitted_at,
            } => row.is_some_and(|row| {
                row.reviews.iter().any(|review| {
                    review.login.as_deref() == Some(login)
                        && review.submitted_at.is_some()
                        && review.submitted_at > *baseline_submitted_at
                })
            }),
            SnoozeCondition::WaitingCi { baseline } => row.is_some_and(|row| {
                // CI this token can't see reads as none: the snooze waits.
                let current = ObservedCi::from(row.ci);
                current != *baseline && matches!(current, ObservedCi::Pass | ObservedCi::Fail)
            }),
            SnoozeCondition::ReviewAgainChanged { baseline } => {
                row.is_some_and(|row| ReviewRelevant::from_row(row) != *baseline)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttentionState {
    pub snapshots: SnapshotStore,
    pub watches: VecDeque<Watch>,
    pub snoozes: VecDeque<Snooze>,
    pub storage_error: Option<String>,
    writable: bool,
}

#[derive(Deserialize)]
struct Header {
    schema_version: u32,
}

#[derive(Deserialize)]
struct Envelope {
    namespace: SnapshotNamespace,
    snapshots: PersistedStore,
    #[serde(default)]
    watches: VecDeque<Watch>,
    #[serde(default)]
    snoozes: VecDeque<Snooze>,
}

/// [`Envelope`] as written: borrowed, so a save serializes the state in one
/// pass without copying it.
#[derive(Serialize)]
struct EnvelopeRef<'a> {
    schema_version: u32,
    namespace: &'a SnapshotNamespace,
    snapshots: &'a SnapshotStore,
    watches: &'a VecDeque<Watch>,
    snoozes: &'a VecDeque<Snooze>,
}

impl AttentionState {
    pub fn empty(namespace: SnapshotNamespace) -> Self {
        Self {
            snapshots: SnapshotStore::new(namespace),
            watches: VecDeque::new(),
            snoozes: VecDeque::new(),
            storage_error: None,
            writable: true,
        }
    }

    pub fn load(namespace: SnapshotNamespace) -> Self {
        let path = state_path(&namespace);
        match read_bounded(&path) {
            Ok(bytes) => match Self::from_bytes(namespace.clone(), &bytes) {
                Ok(state) => state,
                Err(error) => Self {
                    storage_error: Some(format!(
                        "Attention state wasn't loaded; {} is preserved: {error}",
                        path.display()
                    )),
                    writable: false,
                    ..Self::empty(namespace)
                },
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::empty(namespace),
            Err(error) => Self {
                storage_error: Some(format!("Couldn't read {}: {error}", path.display())),
                writable: false,
                ..Self::empty(namespace)
            },
        }
    }

    /// Restore what `to_bytes` wrote. Public because a front end that keeps
    /// this file somewhere of its own (the iPad, in its app container) needs
    /// the same validation the desktop's `load` gets.
    pub fn from_bytes(namespace: SnapshotNamespace, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_STATE_BYTES {
            return Err(format!("file is too large ({} bytes)", bytes.len()));
        }
        // The version first, so a newer release's file is named as that
        // rather than as whatever shape it no longer matches.
        let header: Header = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if header.schema_version != STATE_SCHEMA_VERSION {
            return Err(format!("unsupported schema {}", header.schema_version));
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if envelope.namespace != namespace {
            return Err("account/host namespace mismatch".into());
        }
        if envelope.watches.len() > MAX_WATCHES || envelope.snoozes.len() > MAX_SNOOZES {
            return Err("persisted collection exceeds its bound".into());
        }
        let snapshots =
            SnapshotStore::restore(namespace, envelope.snapshots).map_err(|e| e.to_string())?;
        Ok(Self {
            snapshots,
            watches: envelope.watches,
            snoozes: envelope.snoozes,
            storage_error: None,
            writable: true,
        })
    }

    /// Compact JSON, written in one pass; `from_bytes` also reads the
    /// pretty-printed files earlier versions wrote.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        self.snapshots.validate().map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(&EnvelopeRef {
            schema_version: STATE_SCHEMA_VERSION,
            namespace: self.snapshots.namespace(),
            snapshots: &self.snapshots,
            watches: &self.watches,
            snoozes: &self.snoozes,
        })
        .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_STATE_BYTES {
            return Err(format!("state is too large ({} bytes)", bytes.len()));
        }
        Ok(bytes)
    }

    /// Write the file. Dropped, as if written, once the account was
    /// disconnected ([`crate::account_files`]).
    pub fn save(&self) -> Result<(), String> {
        if !self.writable {
            return Err(self
                .storage_error
                .clone()
                .unwrap_or_else(|| "attention state is read-only".into()));
        }
        let path = state_path(self.snapshots.namespace());
        crate::account_files::write(&path, &self.to_bytes()?)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn is_changed(&self, pr_id: &str) -> bool {
        self.snapshots
            .snapshot(pr_id)
            .is_some_and(|snapshot| snapshot.changed_since_acknowledgement)
    }

    /// What changed since the PR was last acknowledged; empty if unchanged.
    pub fn change_summary(&self, pr_id: &str) -> Vec<String> {
        self.change_summary_for(pr_id, prmarmot_core::provider::GITHUB_NAME)
    }

    pub fn change_summary_for(&self, pr_id: &str, provider: &str) -> Vec<String> {
        self.snapshots
            .snapshot(pr_id)
            .map(|snapshot| snapshot.change_summary_for(provider))
            .unwrap_or_default()
    }

    /// The PR ids each mark applies to, gathered once, so a board of
    /// hundreds of rows looks each row up in a set rather than scanning the
    /// stores (up to 1,000 snapshots, 50 watches, 200 snoozes) per row.
    pub fn marks(&self) -> Marks<'_> {
        Marks {
            changed: self
                .snapshots
                .iter()
                .filter(|snapshot| snapshot.changed_since_acknowledgement)
                .map(|snapshot| snapshot.pr_id.as_str())
                .collect(),
            watched: self
                .watches
                .iter()
                .map(|watch| watch.pr_id.as_str())
                .collect(),
            snoozed: self
                .snoozes
                .iter()
                .map(|snooze| snooze.pr_id.as_str())
                .collect(),
        }
    }

    pub fn is_watched(&self, pr_id: &str) -> bool {
        self.watches.iter().any(|watch| watch.pr_id == pr_id)
    }

    /// Whether a fetched row of a `mode` view is observed: recorded, marked
    /// changed when it differs, and considered for a notification. Every
    /// view's rows are, except All open's. All open lists everyone's work, and
    /// remembering all of it would push the snapshots of your own PRs out of
    /// their bounded store, so there only the PRs that already have a
    /// snapshot, that you watch, that ask for your review, or that are yours
    /// (this state's account) are.
    pub fn observes(&self, mode: Mode, row: &BoardRow) -> bool {
        mode != Mode::AllOpen
            || self.snapshots.snapshot(&row.id).is_some()
            || self.is_watched(&row.id)
            || row.category == Category::Todo
            || row.author.as_deref() == Some(self.snapshots.namespace().account.as_str())
    }

    pub fn watch(&self, pr_id: &str) -> Option<&Watch> {
        self.watches.iter().find(|watch| watch.pr_id == pr_id)
    }

    /// The watched and snoozed PRs a refresh asks GitHub about, at most
    /// `limit` of them starting at `offset` (rotating through the rest), and
    /// how many there are in all. A watch already seen merged is left out:
    /// merged is final, so fetching it again only spends points and time. A
    /// closed one stays, because a closed PR can be reopened.
    pub fn tracked_ids(&self, limit: usize, offset: usize) -> (Vec<String>, usize) {
        let mut ids = Vec::new();
        for id in self
            .watches
            .iter()
            .filter(|watch| watch.status != TrackedStatus::Merged)
            .map(|watch| &watch.pr_id)
            .chain(self.snoozes.iter().map(|snooze| &snooze.pr_id))
        {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        let total = ids.len();
        if total <= limit {
            return (ids, total);
        }
        let selected = (0..limit)
            .map(|index| ids[(offset + index) % total].clone())
            .collect();
        (selected, total)
    }

    pub fn update_watch_status(
        &mut self,
        pr_id: &str,
        status: TrackedStatus,
    ) -> Option<TrackedStatus> {
        let watch = self.watches.iter_mut().find(|watch| watch.pr_id == pr_id)?;
        let previous = watch.status;
        watch.status = status;
        (previous != status).then_some(previous)
    }

    /// What GitHub said about a followed PR (watched, snoozed, or both). The
    /// watch takes the new status, and a snooze on a PR that merged or closed
    /// ends with it: it could never wake on a board, and would ride every
    /// refresh. Both front ends call this, so neither keeps its own copy of
    /// the rule.
    pub fn apply_tracked_status(&mut self, pr_id: &str, status: TrackedStatus) -> TrackedUpdate {
        let changed_from = self.update_watch_status(pr_id, status);
        let was_snoozed = self.snooze(pr_id).is_some();
        let snooze_ended = matches!(status, TrackedStatus::Merged | TrackedStatus::Closed)
            && self.cancel_snooze(pr_id);
        TrackedUpdate {
            changed_from,
            was_snoozed,
            snooze_ended,
        }
    }

    /// Stop watching a PR by its id alone. A watch outlives the board that
    /// showed it: a merged, closed or long-idle PR may be on no board a
    /// front end has loaded, and the list of watches is where it is removed.
    pub fn unwatch(&mut self, pr_id: &str) -> Option<Watch> {
        let index = self.watches.iter().position(|watch| watch.pr_id == pr_id)?;
        self.watches.remove(index)
    }

    pub fn toggle_watch(&mut self, row: &BoardRow) -> Option<Watch> {
        if self.unwatch(&row.id).is_some() {
            return None;
        }
        let evicted = (self.watches.len() == MAX_WATCHES)
            .then(|| self.watches.pop_front())
            .flatten();
        self.watches.push_back(Watch {
            pr_id: row.id.clone(),
            repo: row.repo.clone(),
            number: row.number,
            url: row.url.clone(),
            title: row.title.clone(),
            status: TrackedStatus::Open,
        });
        evicted
    }

    pub fn snooze(&self, pr_id: &str) -> Option<&Snooze> {
        self.snoozes.iter().find(|snooze| snooze.pr_id == pr_id)
    }

    pub fn set_snooze(&mut self, snooze: Snooze) {
        if let Some(index) = self
            .snoozes
            .iter()
            .position(|entry| entry.pr_id == snooze.pr_id)
        {
            self.snoozes.remove(index);
        } else if self.snoozes.len() == MAX_SNOOZES {
            self.snoozes.pop_front();
        }
        self.snoozes.push_back(snooze);
    }

    pub fn cancel_snooze(&mut self, pr_id: &str) -> bool {
        self.snoozes
            .iter()
            .position(|entry| entry.pr_id == pr_id)
            .and_then(|index| self.snoozes.remove(index))
            .is_some()
    }

    pub fn wake_due<R: Borrow<BoardRow>>(&mut self, rows: &[R], now: DateTime<Utc>) -> Vec<String> {
        let mut woke = Vec::new();
        self.snoozes.retain(|snooze| {
            let row = rows
                .iter()
                .map(Borrow::borrow)
                .find(|row| row.id == snooze.pr_id);
            if snooze.should_wake(row, now) {
                woke.push(snooze.pr_id.clone());
                false
            } else {
                true
            }
        });
        woke
    }

    pub fn snooze_for(row: &BoardRow, condition: SnoozeCondition) -> Snooze {
        Snooze {
            pr_id: row.id.clone(),
            repo: row.repo.clone(),
            number: row.number,
            title: row.title.clone(),
            created_at: Utc::now(),
            condition,
        }
    }

    pub fn waiting_ci(row: &BoardRow) -> SnoozeCondition {
        SnoozeCondition::WaitingCi {
            baseline: row.ci.into(),
        }
    }

    /// "Waiting on <author>" for a row, or `None` when there is no one to wait
    /// on: the author is unknown or is `me`. Your own reviews never reach a
    /// row, so a snooze waiting on yourself could never wake.
    pub fn waiting_on_author(row: &BoardRow, me: &str) -> Option<SnoozeCondition> {
        let author = row.author.as_deref()?;
        (!author.eq_ignore_ascii_case(me)).then(|| Self::waiting_person(row, author.to_owned()))
    }

    pub fn waiting_person(row: &BoardRow, login: String) -> SnoozeCondition {
        let baseline_submitted_at = row
            .reviews
            .iter()
            .filter(|review| review.login.as_deref() == Some(&login))
            .filter_map(|review| review.submitted_at.clone())
            .max();
        SnoozeCondition::WaitingPerson {
            login,
            baseline_submitted_at,
        }
    }

    pub fn review_again(row: &BoardRow) -> SnoozeCondition {
        SnoozeCondition::ReviewAgainChanged {
            baseline: ReviewRelevant::from_row(row),
        }
    }
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take((MAX_STATE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file is too large (more than {MAX_STATE_BYTES} bytes)"),
        ));
    }
    Ok(bytes)
}

/// When the state file was last written, and its length: a reader that
/// polls it (the CLI's `watch`) reads it again only when this changes.
/// `None` when there is no file to look at.
pub fn file_stamp(namespace: &SnapshotNamespace) -> Option<(std::time::SystemTime, u64)> {
    let metadata = fs::metadata(state_path(namespace)).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

pub fn state_path(namespace: &SnapshotNamespace) -> PathBuf {
    namespaced_path("attention", namespace)
}

pub(crate) fn namespaced_path(prefix: &str, namespace: &SnapshotNamespace) -> PathBuf {
    crate::config::state_root().join(namespaced_name(prefix, namespace))
}

/// `<prefix>-<host>-<account>.json`, with anything but letters, digits, `.`,
/// `-` and `_` in the two names replaced.
pub(crate) fn namespaced_name(prefix: &str, namespace: &SnapshotNamespace) -> String {
    let safe = |value: &str| {
        value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    if let Some(host) = namespace.host.strip_prefix("gitlab/") {
        // '+' cannot occur in a sanitized component. Besides separating the
        // providers this keeps (a-b, c) distinct from (a, b-c).
        return format!(
            "{prefix}-gitlab+{}+{}.json",
            safe(host),
            safe(&namespace.account)
        );
    }
    format!(
        "{prefix}-{}-{}.json",
        safe(&namespace.host),
        safe(&namespace.account)
    )
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}-{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("state"),
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Never reuse an old, permissive temporary file or follow its symlink.
    // Only clean up after creating our own file successfully.
    let mut file = options.open(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn observation(row: &BoardRow) -> Observation {
    Observation::from_row(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prmarmot_core::board::{Category, Ci, QueueProvenance, ReviewState, ReviewSummary};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn snooze_menu_offers_waiting_for_ci_only_while_ci_runs() {
        use SnoozeOffer::*;
        let mut running = row(2);
        running.ci = Ci::Running;
        let mut passed = row(3);
        passed.ci = Ci::Pass;
        assert_eq!(
            snooze_offers(&[passed.clone()], false),
            [OneHour, UntilTomorrow, ReviewAgain]
        );
        assert_eq!(
            snooze_offers(&[passed.clone(), running.clone()], false),
            [OneHour, UntilTomorrow, WaitingCi, ReviewAgain]
        );
        assert_eq!(
            snooze_offers(&[running], true),
            [
                OneHour,
                UntilTomorrow,
                WaitingCi,
                ReviewAgain,
                WaitingOnAuthor
            ]
        );
        assert_eq!(
            snooze_offers(&[passed], true),
            [OneHour, UntilTomorrow, ReviewAgain, WaitingOnAuthor]
        );
    }

    fn row(number: u64) -> BoardRow {
        BoardRow {
            id: format!("PR_{number}"),
            repo: "acme/widgets".into(),
            updated_at: Some("2026-09-11T10:00:00Z".into()),
            head_oid: Some("head-1".into()),
            number,
            url: format!("https://github.com/acme/widgets/pull/{number}"),
            title: format!("PR {number}"),
            author: Some("alice".into()),
            queue_provenance: Some(QueueProvenance::Requested),
            category: Category::Todo,
            ci: Ci::Running,
            review_state: ReviewState::Waiting,
            requested: vec!["me".into()],
            note: "needs your review".into(),
            ..Default::default()
        }
    }

    #[test]
    fn all_open_observes_only_what_involves_you_and_every_other_view_everything() {
        let mut state = AttentionState::empty(SnapshotNamespace::new("github.com", "me"));
        let others = |number| BoardRow {
            category: Category::Await,
            queue_provenance: None,
            requested: Vec::new(),
            ..row(number)
        };
        let watched = others(4);
        let recorded = others(5);
        state.toggle_watch(&watched);
        state
            .snapshots
            .observe(recorded.id.clone(), observation(&recorded))
            .unwrap();
        let rows = [
            others(1),
            row(2),
            BoardRow {
                author: Some("me".into()),
                agent: false,
                ..others(3)
            },
            watched,
            recorded,
        ];
        let kept: Vec<_> = rows
            .iter()
            .filter(|row| state.observes(Mode::AllOpen, row))
            .map(|row| row.number)
            .collect();
        assert_eq!(
            kept,
            [2, 3, 4, 5],
            "a teammate's PR you never followed is not remembered"
        );
        for mode in [Mode::Authored, Mode::Review] {
            assert!(rows.iter().all(|row| state.observes(mode, row)), "{mode:?}");
        }
    }

    #[test]
    fn provider_and_host_account_boundaries_survive_filename_sanitizing() {
        let path = |host, account| state_path(&SnapshotNamespace::new(host, account));
        assert_ne!(path("gitlab/lab", "a-b"), path("gitlab/lab-a", "b"));
        assert_ne!(path("gitlab/lab", "me"), path("gitlab-lab", "me"));
        assert_ne!(path("gitlab/lab", "me"), path("lab", "me"));
    }

    #[test]
    fn newer_or_corrupt_state_is_read_only_and_preserved() {
        let namespace = SnapshotNamespace::new("github.com", "me");
        assert!(AttentionState::from_bytes(namespace.clone(), b"not json").is_err());
        let bytes = br#"{"schema_version":99,"namespace":{"host":"github.com","account":"me"},"snapshots":{},"watches":[],"snoozes":[]}"#;
        assert!(AttentionState::from_bytes(namespace, bytes)
            .unwrap_err()
            .contains("unsupported schema"));
    }

    #[test]
    fn empty_state_round_trips() {
        let namespace = SnapshotNamespace::new("github.com", "me");
        let state = AttentionState::empty(namespace.clone());
        let restored = AttentionState::from_bytes(namespace, &state.to_bytes().unwrap()).unwrap();
        assert!(restored.snapshots.is_empty());
        assert!(restored.watches.is_empty());
        assert!(restored.snoozes.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn saved_state_is_owner_only_even_when_replacing_a_permissive_file() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!(
            "prmarmot-private-state-{}.json",
            std::process::id()
        ));
        atomic_write(&path, b"first snapshot").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        atomic_write(&path, b"replacement snapshot").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"replacement snapshot");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn bounded_read_rejects_oversized_files_without_reading_the_remainder() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "prmarmot-attention-state-{}-{unique}.json",
            std::process::id()
        ));
        let mut file = File::create(&path).unwrap();
        file.write_all(&vec![b'x'; MAX_STATE_BYTES + 2]).unwrap();
        drop(file);

        let error = read_bounded(&path).unwrap_err();
        let _ = fs::remove_file(path);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("file is too large"));
    }

    #[test]
    fn watches_are_fifo_bounded_and_tracked_ids_are_deduplicated() {
        let mut state = AttentionState::empty(SnapshotNamespace::new("github.com", "me"));
        for number in 0..MAX_WATCHES as u64 {
            assert!(state.toggle_watch(&row(number)).is_none());
        }
        let evicted = state.toggle_watch(&row(999)).unwrap();
        assert_eq!(evicted.pr_id, "PR_0");
        assert_eq!(state.watches.len(), MAX_WATCHES);
        state.set_snooze(AttentionState::snooze_for(
            &row(1000),
            AttentionState::review_again(&row(1000)),
        ));
        let (ids, total) = state.tracked_ids(MAX_WATCHES, 0);
        assert_eq!(ids.len(), MAX_WATCHES);
        assert_eq!(total, MAX_WATCHES + 1);
        let (rotated, _) = state.tracked_ids(MAX_WATCHES, MAX_WATCHES);
        assert_eq!(rotated.first().map(String::as_str), Some("PR_1000"));
    }

    #[test]
    fn a_watch_seen_merged_is_not_asked_about_again() {
        let mut state = AttentionState::empty(SnapshotNamespace::new("github.com", "me"));
        for number in 1..=3 {
            state.toggle_watch(&row(number));
        }
        state.update_watch_status("PR_1", TrackedStatus::Merged);
        state.update_watch_status("PR_2", TrackedStatus::Closed);
        let (ids, total) = state.tracked_ids(MAX_WATCHES, 0);
        // Merged is final; a closed PR can be reopened, so it stays.
        assert_eq!(ids, ["PR_2", "PR_3"]);
        assert_eq!(total, 2);
        // The watch itself stays, with its status, until it is removed.
        assert_eq!(
            state.watch("PR_1").map(|watch| watch.status),
            Some(TrackedStatus::Merged)
        );
    }

    #[test]
    fn a_snooze_ends_when_its_pr_merges_or_closes_and_stays_quiet() {
        let mut state = AttentionState::empty(SnapshotNamespace::new("github.com", "me"));
        for number in 1..=4 {
            let pr = row(number);
            state.set_snooze(AttentionState::snooze_for(
                &pr,
                AttentionState::waiting_ci(&pr),
            ));
        }
        state.toggle_watch(&row(1));

        let merged = state.apply_tracked_status("PR_1", TrackedStatus::Merged);
        assert_eq!(
            merged,
            TrackedUpdate {
                changed_from: Some(TrackedStatus::Open),
                was_snoozed: true,
                snooze_ended: true,
            },
            "news for the watch, but it was snoozed: no notification"
        );
        assert!(state.snooze("PR_1").is_none());

        // Snoozed and not watched: the snooze still ends.
        let closed = state.apply_tracked_status("PR_2", TrackedStatus::Closed);
        assert_eq!(closed.changed_from, None);
        assert!(closed.snooze_ended && closed.changed());
        assert!(state.snooze("PR_2").is_none());

        // Open or out of sight is no end: the snooze stays.
        for (id, status) in [
            ("PR_3", TrackedStatus::Open),
            ("PR_4", TrackedStatus::Inaccessible),
        ] {
            let update = state.apply_tracked_status(id, status);
            assert!(update.was_snoozed && !update.snooze_ended && !update.changed());
            assert!(state.snooze(id).is_some());
        }
    }

    #[test]
    fn a_watch_is_removed_by_id_without_its_row() {
        let mut state = AttentionState::empty(SnapshotNamespace::new("github.com", "me"));
        state.toggle_watch(&row(1));
        state.toggle_watch(&row(2));
        let removed = state.unwatch("PR_1").unwrap();
        assert_eq!(removed.number, 1);
        assert!(!state.is_watched("PR_1"));
        assert!(state.is_watched("PR_2"), "only that one");
        assert!(state.unwatch("PR_1").is_none(), "twice is not an unwatch");
    }

    #[test]
    fn there_is_no_waiting_on_yourself() {
        let mut own = row(1);
        own.author = Some("Me".into());
        assert_eq!(AttentionState::waiting_on_author(&own, "me"), None);
        own.author = None;
        assert_eq!(AttentionState::waiting_on_author(&own, "me"), None);
        own.author = Some("bob".into());
        assert_eq!(
            AttentionState::waiting_on_author(&own, "me"),
            Some(AttentionState::waiting_person(&own, "bob".into()))
        );
    }

    #[test]
    fn a_deadline_reads_in_the_readers_time_zone_and_the_utc_form_says_utc() {
        let deadline = DateTime::parse_from_rfc3339("2026-07-26T23:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let snooze = AttentionState::snooze_for(&row(1), SnoozeCondition::Until { deadline });
        assert_eq!(snooze.description(0), "Snoozed until 2026-07-26 23:30");
        assert_eq!(
            snooze.description(2 * 3600),
            "Snoozed until 2026-07-27 01:30",
            "east of UTC, past midnight"
        );
        assert_eq!(
            snooze.description(-(5 * 3600 + 30 * 60)),
            "Snoozed until 2026-07-26 18:00"
        );
        assert_eq!(
            snooze.description(i32::MAX),
            "Snoozed until 2026-07-26 23:30",
            "an impossible offset falls back to UTC"
        );
        assert_eq!(
            snooze.description_utc(),
            "Snoozed until 2026-07-26 23:30 UTC"
        );

        let waiting = AttentionState::snooze_for(&row(1), AttentionState::waiting_ci(&row(1)));
        assert_eq!(waiting.description(3600), waiting.description_utc());
    }

    #[test]
    fn conditional_snoozes_require_positive_evidence() {
        let base = row(1);
        let ci = AttentionState::snooze_for(&base, AttentionState::waiting_ci(&base));
        assert!(!ci.should_wake(None, Utc::now()));
        assert!(!ci.should_wake(Some(&base), Utc::now()));
        let mut passed = base.clone();
        passed.ci = Ci::Pass;
        assert!(ci.should_wake(Some(&passed), Utc::now()));

        let person =
            AttentionState::snooze_for(&base, AttentionState::waiting_person(&base, "bob".into()));
        let mut unrelated = base.clone();
        unrelated.reviews.push(ReviewSummary {
            login: Some("carol".into()),
            state: "APPROVED".into(),
            submitted_at: Some("2026-09-11T11:00:00Z".into()),
            bot: false,
        });
        assert!(!person.should_wake(Some(&unrelated), Utc::now()));
        unrelated.reviews.push(ReviewSummary {
            login: Some("bob".into()),
            state: "COMMENTED".into(),
            submitted_at: Some("2026-09-11T11:00:00Z".into()),
            bot: false,
        });
        assert!(person.should_wake(Some(&unrelated), Utc::now()));
    }

    #[test]
    fn until_tomorrow_is_nine_in_the_morning_of_the_next_day_in_the_readers_zone() {
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        // 17:30 in Bratislava (UTC+2): 09:00 tomorrow there, 07:00 UTC.
        assert_eq!(
            until_tomorrow(at("2026-10-22T15:30:00Z"), 7200),
            at("2026-10-23T07:00:00Z")
        );
        // 01:30 there is already the 23rd, so "tomorrow" is the 24th.
        assert_eq!(
            until_tomorrow(at("2026-10-22T23:30:00Z"), 7200),
            at("2026-10-24T07:00:00Z")
        );
        // West of Greenwich, late evening of the 22nd local time.
        assert_eq!(
            until_tomorrow(at("2026-10-23T02:00:00Z"), -7 * 3600),
            at("2026-10-23T16:00:00Z")
        );
        // An offset chrono refuses falls back to UTC rather than panicking.
        assert_eq!(
            until_tomorrow(at("2026-10-22T15:30:00Z"), 100_000),
            at("2026-10-23T09:00:00Z")
        );
    }

    #[test]
    fn timed_snooze_wakes_at_utc_deadline_without_a_row() {
        let deadline = Utc::now();
        let snooze = AttentionState::snooze_for(&row(1), SnoozeCondition::Until { deadline });
        assert!(snooze.should_wake(None, deadline));
        assert!(!snooze.should_wake(None, deadline - chrono::Duration::seconds(1)));
    }
}
