//! Read-only review threads for one reader (spec §6 "Core, review", R24-R34):
//! the model, its bounds, the order the Threads list steps through, counts
//! per path, whose turn a thread is on and what is new since the last
//! Threads visit. No request lives here; nothing here reads the clock.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use super::admission::MAX_REVIEW_BYTES;
use super::comment::{self, Block};
use super::place::Side;
use crate::gitlab::place::ProjectPlace;

/// Proposed product maxima (spec §6), not measured throughput.
pub const THREADS_PER_PAGE: usize = 25;
pub const MAX_THREADS_PER_READER: usize = 100;
pub const REPLIES_PER_PAGE: usize = 10;
/// Including the root comment.
pub const MAX_COMMENTS_PER_THREAD: usize = 40;
/// Including roots.
pub const MAX_COMMENTS_PER_READER: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Line,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    /// `None` for a deleted or unavailable account.
    pub author: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    /// Markdown, cut on a character boundary under `MAX_COMMENT_BYTES`.
    pub body: String,
    pub body_truncated: bool,
    pub original_commit: Option<String>,
    pub permalink: Option<String>,
    /// The project the body was written in, shared by its page's comments,
    /// where a body leaves addresses short. GitHub's are whole: `None`.
    pub place: Option<Arc<ProjectPlace>>,
}

impl Comment {
    /// The body as cards draw it, read against its project when it has one.
    pub fn blocks(&self) -> Vec<Block> {
        match &self.place {
            Some(place) => comment::parse_at(&self.body, self.body_truncated, place.as_ref()),
            None => comment::parse(&self.body, self.body_truncated),
        }
    }
}

/// Who spoke last and when, read independently of paged replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub author: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub path: String,
    pub subject: Subject,
    pub resolved: bool,
    pub outdated: bool,
    /// Current anchor: the range's end and, for a range, its start.
    pub side: Option<Side>,
    pub line: Option<u32>,
    pub start_side: Option<Side>,
    pub start_line: Option<u32>,
    /// Where it was written, for Earlier versions.
    pub original_line: Option<u32>,
    pub original_start_line: Option<u32>,
    /// The hunk GitHub kept with the root comment, when supplied.
    pub excerpt: Option<String>,
    pub root: Option<Comment>,
    pub latest: Option<Edge>,
    /// GitHub's count of comments in the thread, when given.
    pub total_comments: Option<usize>,
    /// Replies loaded so far, oldest first; never a disguised gap.
    pub replies: Vec<Comment>,
    pub replies_complete: bool,
    /// Where the next page of replies starts: after the root, then after the
    /// last reply loaded. `None` once complete or when GitHub gave none.
    pub replies_cursor: Option<String>,
}

/// Truncate `body` on a character boundary under `max` bytes.
pub fn bounded_body(body: &str, max: usize) -> (String, bool) {
    if body.len() <= max {
        return (body.to_owned(), false);
    }
    let mut end = max;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    (body[..end].to_owned(), true)
}

/// The threads one reader has loaded, deduplicated and bounded.
#[derive(Debug, Clone, Default)]
pub struct ReviewIndex {
    threads: Vec<Thread>,
    seen: HashSet<String>,
    comments: usize,
    /// Text held, charged against `MAX_REVIEW_BYTES` (spec §7).
    bytes: usize,
    /// Every page GitHub has has arrived.
    pub complete: bool,
    /// A count or byte bound stopped further pages.
    pub capped: bool,
    /// A thread page GitHub answered only in part: the list is never
    /// complete after it (P6).
    saw_partial: bool,
    /// Conversations with a reply page GitHub answered only in part; at
    /// most one per held thread.
    partial_replies: HashSet<String>,
}

impl ReviewIndex {
    /// Add one page. Threads already present are skipped; the first thread
    /// past the per-reader bounds is refused, marks the index capped and ends
    /// admission.
    pub fn add_page(&mut self, page: Vec<Thread>, last_page: bool) {
        // Held threads are the first N in GitHub's order: after a refusal
        // nothing later is admitted, or the set would have a hole (N11).
        if self.capped {
            return;
        }
        for mut thread in page {
            if !self.seen.insert(thread.id.clone()) {
                continue;
            }
            thread
                .replies
                .truncate(MAX_COMMENTS_PER_THREAD.saturating_sub(1));
            let cost = usize::from(thread.root.is_some()) + thread.replies.len();
            let bytes = thread_bytes(&thread);
            if self.threads.len() >= MAX_THREADS_PER_READER
                || self.comments + cost > MAX_COMMENTS_PER_READER
                || self.bytes + bytes > MAX_REVIEW_BYTES
            {
                self.seen.remove(&thread.id);
                self.capped = true;
                break;
            }
            self.comments += cost;
            self.bytes += bytes;
            self.threads.push(thread);
        }
        // Full with more on GitHub: as capped as a refused thread (found
        // live on a 180-thread pull request).
        if !last_page && self.threads.len() >= MAX_THREADS_PER_READER {
            self.capped = true;
        }
        self.complete = last_page && !self.capped && !self.saw_partial;
    }

    /// Room for `n` more comments in this reader.
    pub fn reply_capacity(&self, thread_id: &str) -> usize {
        let Some(thread) = self.threads.iter().find(|t| t.id == thread_id) else {
            return 0;
        };
        let in_thread = usize::from(thread.root.is_some()) + thread.replies.len();
        MAX_COMMENTS_PER_THREAD
            .saturating_sub(in_thread)
            .min(MAX_COMMENTS_PER_READER.saturating_sub(self.comments))
    }

    /// Add one page of replies to `thread_id`, oldest first. Replies already
    /// present are skipped; what does not fit the per-thread or per-reader
    /// bound is refused. Only a per-reader bound marks the index capped. `next` is GitHub's
    /// cursor when more replies exist.
    pub fn add_replies(&mut self, thread_id: &str, page: Vec<Comment>, next: Option<String>) {
        let room = self.reply_capacity(thread_id);
        // Whether the reader's own comment bound is the one that binds; a
        // conversation at its own cap caps only itself (P5).
        let reader_room = MAX_COMMENTS_PER_READER.saturating_sub(self.comments);
        let Some(thread) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        let mut added = 0;
        let mut refused = false;
        let mut reader_bound = false;
        for reply in page {
            let duplicate = thread.replies.iter().any(|r| r.id == reply.id)
                || thread.root.as_ref().is_some_and(|r| r.id == reply.id);
            if duplicate {
                continue;
            }
            if self.bytes + reply.body.len() > MAX_REVIEW_BYTES {
                refused = true;
                reader_bound = true;
                break;
            }
            if added == room {
                refused = true;
                reader_bound = added == reader_room;
                break;
            }
            self.bytes += reply.body.len();
            thread.replies.push(reply);
            added += 1;
        }
        self.comments += added;
        if reader_bound {
            self.capped = true;
        }
        thread.replies_complete =
            next.is_none() && !refused && !self.partial_replies.contains(thread_id);
        thread.replies_cursor = if refused { None } else { next };
    }

    /// The thread page about to be added was answered only in part.
    pub fn note_partial(&mut self) {
        self.saw_partial = true;
        self.complete = false;
    }

    /// A reply page of `thread_id` was answered only in part.
    pub fn note_partial_replies(&mut self, thread_id: &str) {
        if let Some(thread) = self.threads.iter_mut().find(|t| t.id == thread_id) {
            thread.replies_complete = false;
            self.partial_replies.insert(thread.id.clone());
        }
    }

    /// Whether More threads may be offered: GitHub has more and there is room.
    pub fn may_load_more(&self) -> bool {
        !self.complete && !self.capped && self.threads.len() < MAX_THREADS_PER_READER
    }

    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    /// Comment and excerpt bytes held, charged against `MAX_REVIEW_BYTES`.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Unresolved threads on `path`, and whether that number is exact.
    pub fn unresolved_on(&self, path: &str) -> (usize, bool) {
        let n = self
            .threads
            .iter()
            .filter(|t| !t.resolved && t.path == path)
            .count();
        (n, self.complete)
    }
}

/// Why a current thread has no card on a line (R26): a location reason,
/// never "outdated".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unplaced {
    /// GitHub answered for another head than the one being read (R8).
    OtherRevision,
    /// GitHub supplied no side or line.
    NoAnchor,
    /// Its file is not loaded: held, refused or not reached yet.
    NotLoaded,
    /// Its file has no patch to place a line in.
    NoPatch,
    /// The patch does not carry that line on that side.
    LineNotInChanges,
}

impl Unplaced {
    pub fn text(self) -> &'static str {
        match self {
            Unplaced::OtherRevision | Unplaced::NoAnchor => {
                "This thread\u{2019}s line couldn\u{2019}t be verified."
            }
            Unplaced::NotLoaded => "This thread is in a file that hasn\u{2019}t been loaded.",
            Unplaced::NoPatch => "This thread\u{2019}s file has no patch.",
            Unplaced::LineNotInChanges => "This line isn\u{2019}t in these changes.",
        }
    }
}

/// Where a thread's card goes (R25, R26).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Below the end of its range on this side and line.
    Line { side: Side, line: u32 },
    /// Below its file's header: a true file subject.
    File,
    /// Under Earlier versions: GitHub marked it outdated.
    Earlier,
    /// Listed in Threads with its reason, never on a guessed line.
    Unplaced(Unplaced),
}

/// What the reader shows of one path, for [`placement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileShown {
    /// Not among the loaded files.
    Absent,
    /// A header whose code is held back or refused.
    Held,
    /// A header with no patch: metadata only, none supplied, or unreadable.
    NoPatch,
    Code,
}

impl FileShown {
    pub fn of(entry: Option<&super::files::FileEntry>) -> FileShown {
        use super::admission::Withheld;
        use super::files::FileState;
        let Some(entry) = entry else {
            return FileShown::Absent;
        };
        match &entry.state {
            FileState::Shown if entry.note().is_some() => FileShown::NoPatch,
            FileState::Shown => FileShown::Code,
            FileState::Unsupported | FileState::Withheld(Withheld::NoPatch) => FileShown::NoPatch,
            FileState::Deferred(_) | FileState::Withheld(_) => FileShown::Held,
        }
    }
}

/// Where `thread` goes in a reader showing `head`: `answered_head` is the
/// head GitHub answered the review page for, `file` what is shown of the
/// thread's path and `has_line` whether the loaded patch carries a line.
/// A card attaches only to a verified line of the same revision.
pub fn placement(
    thread: &Thread,
    head: &str,
    answered_head: Option<&str>,
    file: FileShown,
    has_line: impl Fn(Side, u32) -> bool,
) -> Placement {
    if thread.outdated {
        return Placement::Earlier;
    }
    if answered_head != Some(head) {
        return Placement::Unplaced(Unplaced::OtherRevision);
    }
    match (thread.subject, file) {
        (_, FileShown::Absent) => Placement::Unplaced(Unplaced::NotLoaded),
        (Subject::File, _) => Placement::File,
        (Subject::Line, FileShown::Held) => Placement::Unplaced(Unplaced::NotLoaded),
        (Subject::Line, FileShown::NoPatch) => Placement::Unplaced(Unplaced::NoPatch),
        (Subject::Line, FileShown::Code) => match (thread.side, thread.line) {
            (Some(side), Some(line)) if has_line(side, line) => Placement::Line { side, line },
            (Some(_), Some(_)) => Placement::Unplaced(Unplaced::LineNotInChanges),
            _ => Placement::Unplaced(Unplaced::NoAnchor),
        },
    }
}

/// Whether a thread's card belongs under its file's header in the code: a
/// file subject or a line thread whose file is listed but holds no code to
/// place it in (held, or without a patch); a file not listed has no header
/// to sit under (Q13). Its conversation then sits
/// where the file is, not below the Threads list (design review, 1162).
pub fn under_header(placement: Placement, listed: bool) -> bool {
    match placement {
        Placement::File | Placement::Unplaced(Unplaced::NotLoaded | Unplaced::NoPatch) => listed,
        _ => false,
    }
}

/// What one thread holds in text: root, replies and the supplied excerpt.
fn thread_bytes(thread: &Thread) -> usize {
    thread.root.as_ref().map_or(0, |c| c.body.len())
        + thread.excerpt.as_ref().map_or(0, String::len)
        + thread.replies.iter().map(|c| c.body.len()).sum::<usize>()
}

/// "3 unresolved", or "3 unresolved shown" when coverage is partial.
pub fn unresolved_label(count: usize, exact: bool) -> String {
    if exact {
        format!("{count} unresolved")
    } else {
        format!("{count} unresolved shown")
    }
}

/// Where a thread sits in the Threads list (R28).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Placed,
    Unplaced,
    Earlier,
}

/// The order Previous/Next thread steps through: manifest path order, then
/// range end (old before new on ties), then stable ID; unplaced after
/// placed, Earlier versions last. `manifest` gives a path's index, `placed`
/// whether its card is on a verified line.
pub fn thread_order(
    threads: &[Thread],
    manifest: impl Fn(&str) -> Option<usize>,
    placed: impl Fn(&Thread) -> bool,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..threads.len()).collect();
    let key = |t: &Thread| {
        let group = if t.outdated {
            Group::Earlier
        } else if placed(t) {
            Group::Placed
        } else {
            Group::Unplaced
        };
        let side = match t.side {
            Some(Side::Old) => 0,
            Some(Side::New) => 1,
            None => 2,
        };
        (
            group,
            manifest(&t.path).unwrap_or(usize::MAX),
            // Earlier versions are read by their original range (N13).
            if group == Group::Earlier {
                t.original_line.or(t.line).unwrap_or(0)
            } else {
                t.line.unwrap_or(0)
            },
            side,
            t.id.clone(),
        )
    };
    order.sort_by_key(|&i| key(&threads[i]));
    order
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    YourTurn,
    YouRepliedLast,
}

impl Turn {
    pub fn text(self) -> &'static str {
        match self {
            Turn::YourTurn => "Your turn",
            Turn::YouRepliedLast => "You replied last",
        }
    }
}

/// Whose turn an unresolved thread is on (R30), consistent with the board:
/// on your own pull request any other last speaker makes it yours; on
/// someone else's, only a thread you opened. Unknown identities, a
/// resolved thread or a missing last edge give no label.
pub fn turn(thread: &Thread, me: &str, pr_author: Option<&str>) -> Option<Turn> {
    if thread.resolved {
        return None;
    }
    let opener = thread.root.as_ref()?.author.as_deref()?;
    let latest = thread.latest.as_ref()?.author.as_deref()?;
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if same(latest, me) {
        return Some(Turn::YouRepliedLast);
    }
    let own_pr = pr_author.is_some_and(|author| same(author, me));
    (own_pr || same(opener, me)).then_some(Turn::YourTurn)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Newness {
    NewThread,
    NewReply,
}

impl Newness {
    pub fn text(self) -> &'static str {
        match self {
            Newness::NewThread => "New since last thread visit",
            Newness::NewReply => "New reply since last thread visit",
        }
    }
}

/// What is new against the previous complete Threads visit (R31): the
/// root first, else the latest reply, strictly after the cutoff. No cutoff
/// or no verified time, no label.
pub fn newness(thread: &Thread, cutoff: Option<DateTime<Utc>>) -> Option<Newness> {
    let cutoff = cutoff?;
    let root_at = thread.root.as_ref()?.created_at?;
    if root_at > cutoff {
        return Some(Newness::NewThread);
    }
    let latest_at = thread.latest.as_ref()?.created_at?;
    (latest_at > cutoff).then_some(Newness::NewReply)
}

/// New activity since the previous complete Threads visit (spec R31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// The thread itself was opened after the cutoff.
    NewThread,
    /// An older thread got a reply after the cutoff.
    NewReply,
}

impl Activity {
    pub fn text(self) -> &'static str {
        match self {
            Self::NewThread => super::copy::NEW_SINCE_VISIT,
            Self::NewReply => super::copy::NEW_REPLY_SINCE_VISIT,
        }
    }
}

/// The cutoff a complete, deliberately visited snapshot sets: the newest
/// creation time GitHub reported in it. GitHub's own clock, so no local skew,
/// and never later than the moment the snapshot was read. `None` without
/// full coverage or with any time unknown: no baseline, no labels.
pub fn snapshot_cutoff(threads: &[Thread], complete: bool) -> Option<DateTime<Utc>> {
    if !complete || threads.is_empty() {
        return None;
    }
    let mut newest: Option<DateTime<Utc>> = None;
    for thread in threads {
        let root = thread.root.as_ref()?.created_at?;
        let latest = match &thread.latest {
            Some(edge) => edge.created_at?,
            None => root,
        };
        newest = Some(newest.map_or(root.max(latest), |n| n.max(root).max(latest)));
    }
    newest
}

/// What is new on `thread` since `cutoff`: the root first, else the latest
/// reply; equal times are not new, unknown times never are.
pub fn activity(thread: &Thread, cutoff: Option<DateTime<Utc>>) -> Option<Activity> {
    let cutoff = cutoff?;
    let root = thread.root.as_ref()?.created_at?;
    if root > cutoff {
        return Some(Activity::NewThread);
    }
    let latest = thread.latest.as_ref()?.created_at?;
    (latest > cutoff).then_some(Activity::NewReply)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_held_or_patchless_files_thread_sits_under_its_header() {
        assert!(under_header(Placement::File, true));
        assert!(under_header(Placement::Unplaced(Unplaced::NotLoaded), true));
        assert!(under_header(Placement::Unplaced(Unplaced::NoPatch), true));
        // Not listed: nowhere in the code to put it, a file subject
        // included (Q13).
        assert!(!under_header(
            Placement::Unplaced(Unplaced::NotLoaded),
            false
        ));
        assert!(!under_header(Placement::File, false));
        for other in [
            Placement::Earlier,
            Placement::Line {
                side: Side::New,
                line: 3,
            },
            Placement::Unplaced(Unplaced::OtherRevision),
            Placement::Unplaced(Unplaced::NoAnchor),
            Placement::Unplaced(Unplaced::LineNotInChanges),
        ] {
            assert!(!under_header(other, true), "{other:?}");
        }
    }

    use super::*;
    use chrono::TimeZone;

    fn t(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 8, hour, 0, 0).unwrap()
    }

    fn comment(id: &str, author: Option<&str>, at: Option<DateTime<Utc>>) -> Comment {
        Comment {
            id: id.into(),
            author: author.map(str::to_owned),
            created_at: at,
            body: "Does this time out?".into(),
            body_truncated: false,
            original_commit: None,
            permalink: None,
            place: None,
        }
    }

    #[test]
    fn a_card_attaches_only_to_a_verified_line_of_the_same_revision() {
        let t = thread("a", "x.rs", 12, Side::Old);
        let only_old_12 = |side, line| side == Side::Old && line == 12;
        assert_eq!(
            placement(&t, "h1", Some("h1"), FileShown::Code, only_old_12),
            Placement::Line {
                side: Side::Old,
                line: 12
            }
        );
        // The same number on the opposite side is not this line.
        let only_new_12 = |side, line| side == Side::New && line == 12;
        assert_eq!(
            placement(&t, "h1", Some("h1"), FileShown::Code, only_new_12),
            Placement::Unplaced(Unplaced::LineNotInChanges)
        );
        // Another head: never attached, whatever the patch carries.
        assert_eq!(
            placement(&t, "h1", Some("h2"), FileShown::Code, only_old_12),
            Placement::Unplaced(Unplaced::OtherRevision)
        );
        assert_eq!(
            placement(&t, "h1", None, FileShown::Code, only_old_12),
            Placement::Unplaced(Unplaced::OtherRevision)
        );
        assert_eq!(
            placement(&t, "h1", Some("h1"), FileShown::Held, only_old_12),
            Placement::Unplaced(Unplaced::NotLoaded)
        );
        assert_eq!(
            placement(&t, "h1", Some("h1"), FileShown::NoPatch, only_old_12),
            Placement::Unplaced(Unplaced::NoPatch)
        );
        assert_eq!(
            placement(&t, "h1", Some("h1"), FileShown::Absent, only_old_12),
            Placement::Unplaced(Unplaced::NotLoaded)
        );
        let mut no_line = t.clone();
        no_line.line = None;
        assert_eq!(
            placement(&no_line, "h1", Some("h1"), FileShown::Code, only_old_12),
            Placement::Unplaced(Unplaced::NoAnchor)
        );
    }

    #[test]
    fn outdated_goes_to_earlier_versions_and_a_file_subject_under_its_header() {
        let mut old = thread("a", "x.rs", 12, Side::New);
        old.outdated = true;
        let any = |_, _| true;
        // Outdated wins even when still unresolved and the line exists.
        assert_eq!(
            placement(&old, "h1", Some("h1"), FileShown::Code, any),
            Placement::Earlier
        );
        let mut file = thread("b", "x.rs", 1, Side::New);
        file.subject = Subject::File;
        file.line = None;
        assert_eq!(
            placement(&file, "h1", Some("h1"), FileShown::Held, any),
            Placement::File
        );
        assert_eq!(
            placement(&file, "h1", Some("h1"), FileShown::Absent, any),
            Placement::Unplaced(Unplaced::NotLoaded)
        );
    }

    #[test]
    fn threads_past_the_byte_ceiling_are_refused() {
        use crate::reader::admission::{MAX_COMMENT_BYTES, MAX_REVIEW_BYTES};
        let heavy = |id: &str| {
            let mut t = thread(id, "x.rs", 1, Side::New);
            if let Some(root) = t.root.as_mut() {
                root.body = "x".repeat(MAX_COMMENT_BYTES);
            }
            t.excerpt = Some("y".repeat(MAX_COMMENT_BYTES));
            t
        };
        let per_thread = 2 * MAX_COMMENT_BYTES;
        let fit = MAX_REVIEW_BYTES / per_thread;
        let mut index = ReviewIndex::default();
        index.add_page(
            (0..fit + 4).map(|n| heavy(&format!("t{n}"))).collect(),
            true,
        );
        assert_eq!(index.threads().len(), fit);
        assert!(index.capped);
        assert!(!index.complete);
        assert!(!index.may_load_more());
        assert!(index.bytes() <= MAX_REVIEW_BYTES);
    }

    /// Found live (bevyengine/bevy#6587, 180 threads): a page that fills
    /// the reader exactly, with more on GitHub, is a capped list ("first
    /// 100"), not a quiet one that looks whole.
    #[test]
    fn filling_the_reader_with_more_on_github_is_capped() {
        let mut index = ReviewIndex::default();
        let page = |from: usize| -> Vec<Thread> {
            (from..from + 25)
                .map(|n| thread(&format!("t{n}"), "x.rs", n as u32 + 1, Side::New))
                .collect()
        };
        for from in [0, 25, 50, 75] {
            index.add_page(page(from), false);
        }
        assert_eq!(index.threads().len(), MAX_THREADS_PER_READER);
        assert!(index.capped, "more threads exist than the reader holds");
        assert!(!index.complete && !index.may_load_more());
        // Filling it on GitHub's last page is simply complete.
        let mut whole = ReviewIndex::default();
        for from in [0, 25, 50] {
            whole.add_page(page(from), false);
        }
        whole.add_page(page(75), true);
        assert!(whole.complete && !whole.capped);
    }

    /// N11: the held threads are always the first N in GitHub's order: a
    /// thread refused for size stops admission, so a lighter one after it
    /// cannot leave a hole that "the first N" and Shift+N would hide.
    #[test]
    fn a_refused_thread_stops_admission_so_the_held_set_has_no_hole() {
        let with_replies = |id: &str, replies: usize| {
            let mut thread = thread(id, "x.rs", 1, Side::New);
            thread.replies = (0..replies)
                .map(|n| comment(&format!("{id}-r{n}"), Some("kai"), Some(t(11))))
                .collect();
            thread
        };
        let mut index = ReviewIndex::default();
        let mut first: Vec<Thread> = (0..9).map(|n| with_replies(&format!("a{n}"), 39)).collect();
        first.push(with_replies("b", 29));
        index.add_page(first, false);
        assert_eq!(index.comments, MAX_COMMENTS_PER_READER - 10);
        // 40 comments do not fit; the 1-comment thread after it would.
        index.add_page(
            vec![with_replies("heavy", 39), with_replies("light", 0)],
            false,
        );
        assert!(index.capped);
        let ids: Vec<&str> = index.threads().iter().map(|t| t.id.as_str()).collect();
        assert!(!ids.contains(&"light"), "{ids:?}");
        assert_eq!(ids.len(), 10);
        // Nothing later is admitted either.
        index.add_page(vec![with_replies("later", 0)], true);
        assert_eq!(index.threads().len(), 10);
        assert!(!index.complete);
    }

    #[test]
    fn replies_past_the_byte_ceiling_are_refused() {
        use crate::reader::admission::{MAX_COMMENT_BYTES, MAX_REVIEW_BYTES};
        let mut index = ReviewIndex::default();
        index.add_page(vec![thread("a", "x.rs", 1, Side::New)], true);
        let before = index.bytes();
        let reply = |n: usize| {
            let mut c = comment(&format!("r{n}"), Some("kai"), Some(t(11)));
            c.body = "z".repeat(MAX_COMMENT_BYTES);
            c
        };
        let fit = (MAX_REVIEW_BYTES - before) / MAX_COMMENT_BYTES;
        assert!(
            fit < MAX_COMMENTS_PER_THREAD - 1,
            "the byte bound must bind first"
        );
        for page in 0..4 {
            let replies = (page * 10..page * 10 + 10).map(reply).collect();
            index.add_replies("a", replies, Some(format!("c{page}")));
        }
        assert_eq!(index.threads()[0].replies.len(), fit);
        assert!(index.capped);
        assert_eq!(index.threads()[0].replies_cursor, None);
        assert!(index.bytes() <= MAX_REVIEW_BYTES);
    }

    /// P6: a page GitHub answered only in part keeps the list and the
    /// conversation incomplete, even when a later page is clean and last.
    #[test]
    fn a_partial_page_is_never_followed_by_complete() {
        let mut index = ReviewIndex::default();
        index.note_partial();
        index.add_page(vec![thread("a", "x.rs", 1, Side::New)], false);
        index.add_page(vec![thread("b", "x.rs", 2, Side::New)], true);
        assert!(!index.complete);

        let mut index = ReviewIndex::default();
        index.add_page(vec![thread("a", "x.rs", 1, Side::New)], true);
        index.note_partial_replies("a");
        index.add_replies(
            "a",
            vec![comment("r1", Some("kai"), Some(t(11)))],
            Some("c1".into()),
        );
        index.add_replies("a", vec![comment("r2", Some("kai"), Some(t(12)))], None);
        assert!(!index.threads()[0].replies_complete);
    }

    #[test]
    fn replies_are_added_once_and_bounded() {
        let mut index = ReviewIndex::default();
        // More threads exist on GitHub.
        index.add_page(vec![thread("a", "x.rs", 1, Side::New)], false);
        let page = |from: usize, to: usize| {
            (from..to)
                .map(|n| comment(&format!("r{n}"), Some("kai"), Some(t(11 + (n % 12) as u32))))
                .collect::<Vec<_>>()
        };
        index.add_replies("a", page(0, 10), Some("c10".into()));
        // A page repeated by a retry adds nothing.
        index.add_replies("a", page(0, 10), Some("c10".into()));
        let a = &index.threads()[0];
        assert_eq!(a.replies.len(), 10);
        assert!(!a.replies_complete);
        assert_eq!(a.replies_cursor.as_deref(), Some("c10"));
        // The thread holds 40 comments with its root: 39 replies at most.
        index.add_replies("a", page(10, 45), Some("c45".into()));
        let a = &index.threads()[0];
        assert_eq!(a.replies.len(), MAX_COMMENTS_PER_THREAD - 1);
        assert!(!a.replies_complete);
        assert_eq!(a.replies_cursor, None);
        assert_eq!(index.reply_capacity("a"), 0);
        // One conversation at its own cap does not cap the reader (P5):
        // its card says so, More threads stays offered and admits.
        assert!(!index.capped);
        assert!(index.may_load_more());
        index.add_page(vec![thread("b", "y.rs", 2, Side::New)], true);
        assert_eq!(index.threads().len(), 2);
        assert!(index.complete);
        // An unknown thread changes nothing.
        index.add_replies("zz", page(0, 1), None);
    }

    fn thread(id: &str, path: &str, line: u32, side: Side) -> Thread {
        Thread {
            id: id.into(),
            path: path.into(),
            subject: Subject::Line,
            resolved: false,
            outdated: false,
            side: Some(side),
            line: Some(line),
            start_side: None,
            start_line: None,
            original_line: Some(line),
            original_start_line: None,
            excerpt: None,
            root: Some(comment(&format!("{id}-c"), Some("mae"), Some(t(10)))),
            latest: Some(Edge {
                author: Some("mae".into()),
                created_at: Some(t(10)),
            }),
            total_comments: Some(1),
            replies: Vec::new(),
            replies_complete: false,
            replies_cursor: Some(format!("{id}-root")),
        }
    }

    #[test]
    fn pages_are_deduplicated_and_bounded() {
        let mut index = ReviewIndex::default();
        let page: Vec<_> = (0..THREADS_PER_PAGE)
            .map(|i| thread(&format!("T{i}"), "a.rs", 1, Side::New))
            .collect();
        index.add_page(page.clone(), false);
        index.add_page(page, false);
        assert_eq!(
            index.threads().len(),
            THREADS_PER_PAGE,
            "a repeated page adds nothing"
        );
        assert!(index.may_load_more());
        for p in 1..10 {
            let page = (0..THREADS_PER_PAGE)
                .map(|i| thread(&format!("P{p}-{i}"), "a.rs", 1, Side::New))
                .collect();
            index.add_page(page, false);
        }
        assert_eq!(index.threads().len(), MAX_THREADS_PER_READER);
        assert!(index.capped && !index.may_load_more() && !index.complete);
    }

    /// N13: outdated threads usually come with `line: null`; under Earlier
    /// versions they are ordered by the end of their original range.
    #[test]
    fn earlier_threads_are_ordered_by_their_original_range() {
        let outdated = |id: &str, original: u32| {
            let mut thread = thread(id, "x.rs", 1, Side::New);
            thread.outdated = true;
            thread.line = None;
            thread.original_line = Some(original);
            thread
        };
        let threads = vec![outdated("A", 90), outdated("B", 5), outdated("C", 40)];
        let order = thread_order(&threads, |_| Some(0), |_| false);
        let ids: Vec<&str> = order.iter().map(|&i| threads[i].id.as_str()).collect();
        assert_eq!(ids, ["B", "C", "A"]);
    }

    #[test]
    fn the_list_order_is_manifest_then_range_then_side_then_id() {
        let mut earlier = thread("E", "a.rs", 1, Side::New);
        earlier.outdated = true;
        let threads = vec![
            thread("Z", "b.rs", 5, Side::New),
            thread("B", "a.rs", 9, Side::New),
            thread("A", "a.rs", 9, Side::Old),
            earlier,
            thread("U", "a.rs", 2, Side::New),
            thread("C", "a.rs", 9, Side::Old),
        ];
        let manifest = |path: &str| ["a.rs", "b.rs"].iter().position(|p| *p == path);
        let order = thread_order(&threads, manifest, |t| t.id != "U");
        let ids: Vec<_> = order.iter().map(|&i| threads[i].id.as_str()).collect();
        assert_eq!(ids, vec!["A", "C", "B", "Z", "U", "E"]);
    }

    #[test]
    fn turns_follow_the_board_and_need_known_identities() {
        let mut own = thread("T", "a.rs", 1, Side::New);
        assert_eq!(turn(&own, "me", Some("me")), Some(Turn::YourTurn));
        own.latest.as_mut().unwrap().author = Some("ME".into());
        assert_eq!(turn(&own, "me", Some("me")), Some(Turn::YouRepliedLast));
        // Someone else's PR, a thread someone else opened: not your turn.
        let theirs = thread("T", "a.rs", 1, Side::New);
        assert_eq!(turn(&theirs, "me", Some("lee")), None);
        // ...unless you opened it.
        let mut mine = thread("T", "a.rs", 1, Side::New);
        mine.root.as_mut().unwrap().author = Some("me".into());
        assert_eq!(turn(&mine, "me", Some("lee")), Some(Turn::YourTurn));
        let mut unknown = thread("T", "a.rs", 1, Side::New);
        unknown.latest.as_mut().unwrap().author = None;
        assert_eq!(turn(&unknown, "me", Some("me")), None);
        let mut resolved = thread("T", "a.rs", 1, Side::New);
        resolved.resolved = true;
        assert_eq!(turn(&resolved, "me", Some("me")), None);
    }

    #[test]
    fn newness_needs_a_cutoff_and_equality_is_not_new() {
        let mut th = thread("T", "a.rs", 1, Side::New);
        assert_eq!(newness(&th, None), None);
        assert_eq!(newness(&th, Some(t(10))), None, "equal is not new");
        assert_eq!(newness(&th, Some(t(9))), Some(Newness::NewThread));
        th.latest.as_mut().unwrap().created_at = Some(t(12));
        assert_eq!(newness(&th, Some(t(11))), Some(Newness::NewReply));
        th.latest.as_mut().unwrap().created_at = None;
        assert_eq!(
            newness(&th, Some(t(11))),
            None,
            "no verified time, no label"
        );
    }

    #[test]
    fn counts_say_when_they_are_partial() {
        let mut index = ReviewIndex::default();
        let mut resolved = thread("R", "a.rs", 1, Side::New);
        resolved.resolved = true;
        index.add_page(vec![thread("A", "a.rs", 1, Side::New), resolved], false);
        let (n, exact) = index.unresolved_on("a.rs");
        assert_eq!(unresolved_label(n, exact), "1 unresolved shown");
        index.add_page(vec![], true);
        let (n, exact) = index.unresolved_on("a.rs");
        assert_eq!(unresolved_label(n, exact), "1 unresolved");
    }

    #[test]
    fn a_body_is_cut_on_a_character_boundary() {
        let (body, cut) = bounded_body("aé", 2);
        assert_eq!((body.as_str(), cut), ("a", true));
        assert_eq!(bounded_body("ok", 2), ("ok".to_owned(), false));
    }

    #[test]
    fn new_activity_is_judged_against_the_previous_visit_only() {
        use chrono::TimeZone;
        let at = |h: u32| Utc.with_ymd_and_hms(2026, 12, 8, h, 0, 0).unwrap();
        let mut a = thread("a", "x.rs", 1, Side::New);
        a.root.as_mut().unwrap().created_at = Some(at(9));
        a.latest = Some(Edge {
            author: None,
            created_at: Some(at(11)),
        });
        let mut b = thread("b", "x.rs", 2, Side::New);
        b.root.as_mut().unwrap().created_at = Some(at(12));
        b.latest = Some(Edge {
            author: None,
            created_at: Some(at(12)),
        });
        // The cutoff a complete snapshot sets: GitHub's newest time in it.
        assert_eq!(snapshot_cutoff(&[a.clone(), b.clone()], true), Some(at(12)));
        assert_eq!(
            snapshot_cutoff(&[a.clone()], false),
            None,
            "partial: no baseline"
        );
        let mut unknown = a.clone();
        unknown.root.as_mut().unwrap().created_at = None;
        assert_eq!(
            snapshot_cutoff(&[unknown], true),
            None,
            "unknown time: no baseline"
        );
        // Against a cutoff of 10:00: b is a new thread, a has a new reply.
        assert_eq!(activity(&b, Some(at(10))), Some(Activity::NewThread));
        assert_eq!(activity(&a, Some(at(10))), Some(Activity::NewReply));
        // Equal is not new; no baseline means no label.
        assert_eq!(activity(&a, Some(at(11))), None);
        assert_eq!(activity(&b, None), None);
    }
}
