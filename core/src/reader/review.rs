//! Read-only review threads for one reader (spec §6 "Core, review", R24-R34):
//! the model, its bounds, the order the Threads list steps through, counts
//! per path, whose turn a thread is on and what is new since the last
//! Threads visit. No request lives here; nothing here reads the clock.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use super::place::Side;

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
    /// Every page GitHub has has arrived.
    pub complete: bool,
    /// A count or byte bound stopped further pages.
    pub capped: bool,
}

impl ReviewIndex {
    /// Add one page. Threads already present are skipped; threads past the
    /// per-reader bounds are refused and mark the index capped.
    pub fn add_page(&mut self, page: Vec<Thread>, last_page: bool) {
        for mut thread in page {
            if !self.seen.insert(thread.id.clone()) {
                continue;
            }
            let cost = usize::from(thread.root.is_some()) + thread.replies.len();
            if self.threads.len() >= MAX_THREADS_PER_READER
                || self.comments + cost > MAX_COMMENTS_PER_READER
            {
                self.seen.remove(&thread.id);
                self.capped = true;
                continue;
            }
            thread
                .replies
                .truncate(MAX_COMMENTS_PER_THREAD.saturating_sub(1));
            self.comments += usize::from(thread.root.is_some()) + thread.replies.len();
            self.threads.push(thread);
        }
        self.complete = last_page && !self.capped;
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
    /// bound is refused and marks the index capped. `next` is GitHub's
    /// cursor when more replies exist.
    pub fn add_replies(&mut self, thread_id: &str, page: Vec<Comment>, next: Option<String>) {
        let room = self.reply_capacity(thread_id);
        let Some(thread) = self.threads.iter_mut().find(|t| t.id == thread_id) else {
            return;
        };
        let mut added = 0;
        let mut refused = false;
        for reply in page {
            let duplicate = thread.replies.iter().any(|r| r.id == reply.id)
                || thread.root.as_ref().is_some_and(|r| r.id == reply.id);
            if duplicate {
                continue;
            }
            if added == room {
                refused = true;
                break;
            }
            thread.replies.push(reply);
            added += 1;
        }
        self.comments += added;
        if refused {
            self.capped = true;
        }
        thread.replies_complete = next.is_none() && !refused;
        thread.replies_cursor = if refused { None } else { next };
    }

    /// Whether More threads may be offered: GitHub has more and there is room.
    pub fn may_load_more(&self) -> bool {
        !self.complete && !self.capped && self.threads.len() < MAX_THREADS_PER_READER
    }

    pub fn threads(&self) -> &[Thread] {
        &self.threads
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
            t.line.unwrap_or(0),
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

#[cfg(test)]
mod tests {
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
        }
    }

    #[test]
    fn replies_are_added_once_and_bounded() {
        let mut index = ReviewIndex::default();
        index.add_page(vec![thread("a", "x.rs", 1, Side::New)], true);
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
        assert!(index.capped);
        assert!(!a.replies_complete);
        assert_eq!(a.replies_cursor, None);
        assert_eq!(index.reply_capacity("a"), 0);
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
}
