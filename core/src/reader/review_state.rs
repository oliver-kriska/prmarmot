//! What a reader knows about its pull request's review threads, and how a
//! thread is put in words: the first page and later pages, replies,
//! counts per file, the sentence under the list, and a card's location,
//! place, author and caps (spec R25–R34, §5 T rows).
//!
//! The same rules as the desktop's `src/reader/threads.rs` (`Review`'s
//! paging, `location`, `place_text`, `conversation_cap`, `more_replies`,
//! `first_line`, `author_text`), without what only a view keeps (parsed
//! bodies, folds, the current card), here for a front end without the
//! desktop's code (the iPad). A root-crate parity test holds the two to
//! each other.

use std::collections::HashMap;

use crate::github::diff::ReaderError;
use crate::github::review_threads::{ReplyPage, ThreadPage};
use crate::reader::copy;
use crate::reader::review::{
    self, Comment, Placement, ReviewIndex, Thread, MAX_COMMENTS_PER_THREAD,
};

/// The first page's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Loading,
    Loaded,
    /// `retry`: whether asking again could succeed (not for size).
    Failed {
        text: &'static str,
        denied: bool,
        retry: bool,
    },
}

/// A later page or a thread's replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paging {
    Loading,
    Failed,
    /// Refused for size: asking again would be refused again.
    Refused,
    /// This sign-in may not read it.
    Denied,
}

/// How a later page or replies request failed: retried, or not.
pub fn paging_failure(error: &ReaderError) -> Paging {
    if copy::review_failure(error).1 {
        Paging::Denied
    } else if copy::retry_helps(error) {
        Paging::Failed
    } else {
        Paging::Refused
    }
}

/// The review threads of one reader.
#[derive(Debug, Clone)]
pub struct ReviewState {
    pub index: ReviewIndex,
    pub status: Status,
    /// Where More threads starts, only while it is worth offering.
    pub next: Option<String>,
    /// The head GitHub answered for; `None` when pages disagreed.
    pub answered_head: Option<String>,
    pub more: Option<Paging>,
    /// Replies loading or refused, per held thread.
    pub replies: HashMap<String, Paging>,
    pub include_resolved: bool,
}

impl Default for ReviewState {
    fn default() -> Self {
        Self {
            index: ReviewIndex::default(),
            status: Status::Loading,
            next: None,
            answered_head: None,
            more: None,
            replies: HashMap::new(),
            include_resolved: false,
        }
    }
}

impl ReviewState {
    /// One page of threads, or the reason it did not come. A refused first
    /// page fails the list; a refused later page keeps every loaded card
    /// and offers to try that page again.
    pub fn add_page(&mut self, page: Result<ThreadPage, ReaderError>, first: bool) {
        match page {
            Ok(page) => {
                if first {
                    self.answered_head = page.head_oid.clone();
                } else if self.answered_head != page.head_oid {
                    // Pages from two heads place nothing.
                    self.answered_head = None;
                }
                if page.partial {
                    self.index.note_partial();
                }
                let last = page.next.is_none();
                self.index.add_page(page.threads, last);
                self.next = page.next.filter(|_| self.index.may_load_more());
                self.status = Status::Loaded;
                self.more = None;
            }
            Err(error) if first => {
                let (text, denied) = copy::review_failure(&error);
                let retry = !denied && copy::retry_helps(&error);
                self.status = Status::Failed {
                    text,
                    denied,
                    retry,
                };
            }
            Err(error) => self.more = Some(paging_failure(&error)),
        }
    }

    pub fn add_replies(&mut self, thread_id: &str, page: Result<ReplyPage, ReaderError>) {
        match page {
            Ok(page) => {
                if page.partial {
                    self.index.note_partial_replies(thread_id);
                }
                self.index.add_replies(thread_id, page.replies, page.next);
                self.replies.remove(thread_id);
            }
            // Only a held thread's state is kept: bounded by the index.
            Err(error) if self.thread(thread_id).is_some() => {
                self.replies
                    .insert(thread_id.to_owned(), paging_failure(&error));
            }
            Err(_) => {}
        }
    }

    pub fn thread(&self, id: &str) -> Option<&Thread> {
        self.index.threads().iter().find(|t| t.id == id)
    }

    /// Whether the list shows `thread`: resolved ones only on request.
    pub fn shows(&self, thread: &Thread) -> bool {
        !thread.resolved || self.include_resolved
    }

    /// Unresolved threads per path and whether the count is exact.
    /// Unknown, while the first page is missing, is no entry at all.
    pub fn counts(&self) -> HashMap<String, (usize, bool)> {
        let mut counts = HashMap::new();
        if self.status != Status::Loaded {
            return counts;
        }
        let exact = self.index.complete;
        for thread in self.index.threads().iter().filter(|t| !t.resolved) {
            counts.entry(thread.path.clone()).or_insert((0, exact)).0 += 1;
        }
        counts
    }

    /// The sentence under the list's heading, if any.
    pub fn coverage_text(&self) -> Option<String> {
        match &self.status {
            Status::Loading => return Some(copy::LOADING_THREADS.into()),
            Status::Failed { text, .. } => return Some((*text).into()),
            Status::Loaded => {}
        }
        let held = self.index.threads();
        if self.index.capped {
            return Some(copy::first_threads_shown(held.len()));
        }
        if self.next.is_some() {
            return Some(copy::MORE_THREADS.into());
        }
        if !self.index.complete {
            return Some(copy::PARTIAL_THREADS.into());
        }
        if held.is_empty() {
            return Some(copy::NO_THREADS.into());
        }
        if !self.include_resolved && held.iter().all(|t| t.resolved) {
            return Some(copy::NO_UNRESOLVED.into());
        }
        None
    }

    /// The way on from a failed first page: its label and what it does.
    pub fn recover(&self) -> Option<(&'static str, Recover)> {
        match &self.status {
            Status::Failed { denied: true, .. } => Some((copy::CHECK_SIGN_IN, Recover::SignIn)),
            Status::Failed { retry: true, .. } => Some((copy::TRY_AGAIN, Recover::Retry)),
            Status::Failed { .. } => Some((copy::OPEN_IN_BROWSER, Recover::Browser)),
            _ => None,
        }
    }

    /// The More threads control while a later page is on offer: its label
    /// and whether it can be pressed.
    pub fn more_action(&self) -> Option<(&'static str, bool)> {
        self.next.is_some().then_some(match self.more {
            Some(Paging::Loading) => (copy::LOADING_THREADS, false),
            Some(Paging::Failed) => (copy::THREADS_FAILED, true),
            Some(Paging::Refused) => (copy::THREADS_FAILED, false),
            Some(Paging::Denied) => (copy::THREADS_DENIED, false),
            None => (copy::LOAD_MORE_THREADS, true),
        })
    }
}

/// The way on from a refused first page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recover {
    Retry,
    SignIn,
    Browser,
}

/// A thread's Load more replies control: its label and whether it can be
/// pressed, by the replies request's state.
pub fn replies_action(state: Option<Paging>) -> (&'static str, bool) {
    match state {
        Some(Paging::Loading) => (copy::LOADING_REPLIES, false),
        Some(Paging::Failed) => (copy::TRY_AGAIN, true),
        Some(Paging::Refused) => (copy::REPLIES_FAILED, false),
        Some(Paging::Denied) => (copy::THREADS_DENIED, false),
        None => (copy::LOAD_MORE_REPLIES, true),
    }
}

pub fn author_text(comment: &Comment) -> String {
    comment
        .author
        .clone()
        .unwrap_or_else(|| copy::AUTHOR_UNAVAILABLE.into())
}

/// The first line of a body, for a compact card.
pub fn first_line(body: &str) -> String {
    let line = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut text: String = line.chars().take(160).collect();
    if line.chars().count() > 160 {
        text.push('\u{2026}');
    }
    text
}

/// Where a thread is, in words: current anchor, or the original one for
/// Earlier versions.
pub fn location(thread: &Thread) -> String {
    if thread.subject == review::Subject::File {
        return copy::thread_location(&thread.path, None, None, None);
    }
    if thread.outdated {
        let place = copy::earlier_place(
            thread.side,
            thread.original_start_line,
            thread.original_line,
        );
        return format!("{} \u{b7} {place}", thread.path);
    }
    copy::thread_location(&thread.path, thread.side, thread.start_line, thread.line)
}

/// A Threads row's place under its file's heading: "New 86", "File".
pub fn place_text(thread: &Thread) -> String {
    if thread.subject == review::Subject::File {
        return copy::thread_place(None, None, None);
    }
    if thread.outdated {
        return copy::earlier_place(
            thread.side,
            thread.original_start_line,
            thread.original_line,
        );
    }
    copy::thread_place(thread.side, thread.start_line, thread.line)
}

/// Why a card is not on its line, if it is not.
pub fn reason(placement: Placement) -> Option<&'static str> {
    match placement {
        Placement::Earlier => Some(copy::ON_EARLIER_VERSION),
        Placement::Unplaced(why) => Some(why.text()),
        _ => None,
    }
}

/// The cap sentence under a conversation, when one applies.
pub fn conversation_cap(thread: &Thread) -> Option<String> {
    let held = usize::from(thread.root.is_some()) + thread.replies.len();
    let more = thread.total_comments.is_some_and(|total| total > held);
    (more && (held >= MAX_COMMENTS_PER_THREAD || thread.replies_cursor.is_none()))
        .then(|| copy::comments_shown(held))
}

/// Whether Load more replies is worth offering.
pub fn more_replies(thread: &Thread) -> bool {
    !thread.replies_complete
        && thread.replies_cursor.is_some()
        && usize::from(thread.root.is_some()) + thread.replies.len() < MAX_COMMENTS_PER_THREAD
}
