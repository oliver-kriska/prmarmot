//! Review threads in the reader (spec R24–R34): the state of the reader's
//! own review request, where each thread's card goes, and the Threads list.
//! Nothing here gates the code: the review request runs beside it, and a
//! refused or slow answer leaves the code exactly as it is (R24).

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use super::{places, Body};
use chrono::{DateTime, Local, Utc};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, ElementId, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::diff::{DiffAnnotation, DiffLinePosition, DiffSide};
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, Sizable, StyledExt};
use prmarmot_core::github::diff::ReaderError;
use prmarmot_core::github::review_threads::{ReplyPage, ThreadPage};
use prmarmot_core::reader::comment::{self, Block, Inline};
use prmarmot_core::reader::copy;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::review::{
    self, Comment, FileShown, Placement, ReviewIndex, Thread, Turn, MAX_COMMENTS_PER_THREAD,
    MAX_THREADS_PER_READER,
};

/// The first page's state: the Threads list shows it, never the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Loading,
    Loaded,
    /// `retry`: whether asking again could succeed (not for size, N10).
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
    /// Refused for size: asking again would be refused again (N10).
    Refused,
    /// This sign-in may not read it: asking again would be denied again
    /// (P14).
    Denied,
}

/// Everything the reader knows about its pull request's review threads.
pub struct Review {
    /// The saved Threads-visit cutoff, frozen for this visit: what labels
    /// of new activity are judged against (R31). `None`: no labels.
    pub prior_cutoff: Option<chrono::DateTime<chrono::Utc>>,
    pub index: ReviewIndex,
    pub status: Status,
    /// Where More threads starts, only while it is worth offering.
    pub next: Option<String>,
    /// The head GitHub answered for; `None` when pages disagreed.
    pub answered_head: Option<String>,
    pub more: Option<Paging>,
    /// Replies loading or refused, per thread; bounded by the threads held.
    pub replies: HashMap<String, Paging>,
    /// Cards opened to their whole conversation; bounded likewise.
    pub expanded: HashSet<String>,
    pub include_resolved: bool,
    /// The thread last chosen in the list or by a step.
    pub current: Option<String>,
    /// Each held comment's body, parsed once when it arrives (R32), keyed by
    /// comment ID; bounded by the comments the index holds.
    pub bodies: HashMap<String, Rc<ParsedBody>>,
    /// Replies requests waiting for the one in flight (N17); each held thread
    /// at most once, so bounded by the threads held.
    pub waiting: VecDeque<String>,
    /// Comments expanded, collapsed or hidden, and cards folded by hand.
    pub folds: CardFolds,
}

/// How cards on the code are drawn for this visit (Oliver, 2026-12-09;
/// design 1169 #4): as today, one line each, or not at all (the header
/// still counts them, the Threads list lists them, and choosing one or
/// stepping to it shows that one).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Comments {
    #[default]
    Expanded,
    Collapsed,
    Hidden,
}

/// The comments mode, each card the reader collapsed, expanded or hid by
/// hand since (bounded by the threads held), and the one thread chosen or
/// stepped to, which shows even when hidden.
#[derive(Debug, Clone, Default)]
pub struct CardFolds {
    pub mode: Comments,
    by_hand: HashMap<String, Comments>,
    revealed: Option<String>,
    /// The mode and hand-made exceptions Hide all replaced, which its Show
    /// returns to (hub 1219 A); bounded as `by_hand` is.
    before_hide_all: Option<(Comments, HashMap<String, Comments>)>,
}

impl CardFolds {
    fn state(&self, id: &str) -> Comments {
        self.by_hand.get(id).copied().unwrap_or(self.mode)
    }

    /// A card shows one line, not its conversation.
    pub fn folded(&self, id: &str) -> bool {
        self.state(id) == Comments::Collapsed
    }

    /// A card is on the code: unless hidden, all at once or by hand; the
    /// thread chosen or stepped to shows anyway.
    pub fn shown(&self, id: &str) -> bool {
        self.state(id) != Comments::Hidden || self.revealed.as_deref() == Some(id)
    }

    /// False when refused: [`MAX_THREADS_PER_READER`] cards already hold a
    /// state of their own (review b8ef629 #7). A card set to the mode
    /// itself keeps no entry, so it frees its slot.
    #[must_use]
    fn set(&mut self, id: &str, state: Comments) -> bool {
        if state == self.mode {
            self.by_hand.remove(id);
            return true;
        }
        if self.by_hand.len() < MAX_THREADS_PER_READER || self.by_hand.contains_key(id) {
            self.by_hand.insert(id.to_owned(), state);
            return true;
        }
        false
    }

    /// Collapse thread / Expand thread on one card; false when refused.
    #[must_use]
    pub fn toggle(&mut self, id: &str) -> bool {
        let next = if self.folded(id) {
            Comments::Expanded
        } else {
            Comments::Collapsed
        };
        self.set(id, next)
    }

    /// Hide thread on one card: off the code until chosen again; false
    /// when refused, and then nothing changes.
    #[must_use]
    pub fn hide(&mut self, id: &str) -> bool {
        if !self.set(id, Comments::Hidden) {
            return false;
        }
        if self.revealed.as_deref() == Some(id) {
            self.revealed = None;
        }
        true
    }

    /// Hidden by hand with Hide thread, while the others show: the threads
    /// a gutter marker and a header's Show bring back (hub 1219 A).
    pub fn hidden_by_hand(&self, id: &str) -> bool {
        self.mode != Comments::Hidden
            && self.by_hand.get(id) == Some(&Comments::Hidden)
            && self.revealed.as_deref() != Some(id)
    }

    /// Show one hidden thread: back as the mode draws the others.
    pub fn show(&mut self, id: &str) {
        self.by_hand.remove(id);
    }

    /// Hide all's Show: the mode and hand-made exceptions from before;
    /// Expanded when comments started hidden.
    pub fn show_all(&mut self) {
        let (mode, by_hand) = self
            .before_hide_all
            .take()
            .unwrap_or((Comments::Expanded, HashMap::new()));
        self.mode = mode;
        self.by_hand = by_hand;
        self.revealed = None;
    }

    /// The thread chosen in the list or stepped to shows, whatever the mode.
    pub fn reveal(&mut self, id: &str) {
        self.revealed = Some(id.to_owned());
    }

    /// All at once: the hand-made exceptions go. Hide all keeps what it
    /// replaced for its Show.
    pub fn set_mode(&mut self, mode: Comments) {
        if mode != Comments::Hidden {
            self.before_hide_all = None;
        } else if self.mode != Comments::Hidden {
            self.before_hide_all = Some((self.mode, std::mem::take(&mut self.by_hand)));
        }
        self.mode = mode;
        self.by_hand.clear();
        self.revealed = None;
    }
}

/// Where Show takes a hidden thread (hub 1219 A): to its line or its
/// header on the code, or to its entry in Threads when it has no place
/// there (held, unmappable, an earlier version), never a guessed line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowAt {
    Code,
    Threads,
}

/// A held thread as Hide and Show see it, in stepping order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hideable {
    pub id: String,
    pub path: String,
    pub placement: Placement,
    /// A file-level thread drawn under its header.
    pub under_header: bool,
}

impl Hideable {
    pub fn at(&self) -> ShowAt {
        match self.placement {
            Placement::Line { .. } => ShowAt::Code,
            _ if self.under_header => ShowAt::Code,
            _ => ShowAt::Threads,
        }
    }
}

/// One gutter marker: the threads hidden by hand on one line, in stepping
/// order. The kit's lane holds one marker per line, so a line's threads
/// share one, with their count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenMarker {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub ids: Vec<String>,
}

impl HiddenMarker {
    /// The marker's element ID, also what focus after Hide looks for.
    pub fn key(&self) -> String {
        marker_key(&self.path, self.side, self.line)
    }

    /// Its tooltip.
    pub fn name(&self) -> String {
        copy::hidden_marker_name(self.ids.len(), self.side, self.line)
    }

    /// Its accessible name: the tooltip and the file.
    pub fn accessible_name(&self) -> String {
        copy::hidden_marker_accessible_name(self.ids.len(), self.side, self.line, &self.path)
    }
}

fn marker_key(path: &str, side: Side, line: u32) -> String {
    format!("hidden:{side:?}:{line}:{path}")
}

/// Where the diff draws a line, as `(side, line)`: Unified draws an
/// unchanged old line on its new line's row (the kit keeps one marker per
/// row, review b8ef629 #2); Split gives each side its own cell.
pub type RowOf<'a> = &'a dyn Fn(&str, Side, u32) -> (Side, u32);

/// Every line on a row of its own, as Split draws them.
#[cfg(test)]
pub fn own_row(_: &str, side: Side, line: u32) -> (Side, u32) {
    (side, line)
}

/// The markers for threads hidden by hand, one per row they are drawn on
/// (`row`); none under Hide all, which has its one control instead.
pub fn hidden_markers(threads: &[Hideable], folds: &CardFolds, row: RowOf) -> Vec<HiddenMarker> {
    let mut markers: Vec<HiddenMarker> = Vec::new();
    if folds.mode == Comments::Hidden {
        return markers;
    }
    for thread in threads.iter().filter(|t| folds.hidden_by_hand(&t.id)) {
        let Placement::Line { side, line } = thread.placement else {
            continue;
        };
        let (side, line) = row(&thread.path, side, line);
        match markers
            .iter_mut()
            .find(|m| m.path == thread.path && m.side == side && m.line == line)
        {
            Some(marker) => marker.ids.push(thread.id.clone()),
            None => markers.push(HiddenMarker {
                path: thread.path.clone(),
                side,
                line,
                ids: vec![thread.id.clone()],
            }),
        }
    }
    markers
}

/// Hub 1229 #1: where an inert marker keeps the marker lane, so code does
/// not move when a thread is hidden or shown. The lane depends on whether
/// any thread has a place on a drawn line, never on how many are hidden:
/// the first such thread's own row, when no hidden marker already holds
/// the lane. None without such a thread (outdated, file-level, unplaced
/// and not-loaded threads never reserve it). The reader draws nothing in
/// it: no control, no name, no click target.
pub fn lane_anchor(
    threads: &[Hideable],
    markers: &[HiddenMarker],
    row: RowOf,
) -> Option<(String, Side, u32)> {
    if !markers.is_empty() {
        return None;
    }
    threads.iter().find_map(|thread| match thread.placement {
        Placement::Line { side, line } => {
            let (side, line) = row(&thread.path, side, line);
            Some((thread.path.clone(), side, line))
        }
        _ => None,
    })
}

/// A file header's Show while threads of that file are hidden by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderShow {
    pub label: String,
    /// The threads it shows, in stepping order; focus goes to the first.
    pub ids: Vec<String>,
    pub first: ShowAt,
}

/// [`HeaderShow`] for `path`, when it applies.
pub fn header_show(path: &str, threads: &[Hideable], folds: &CardFolds) -> Option<HeaderShow> {
    if folds.mode == Comments::Hidden {
        return None;
    }
    let mut hidden = threads
        .iter()
        .filter(|t| t.path == path && folds.hidden_by_hand(&t.id))
        .peekable();
    let first = hidden.peek()?.at();
    let ids: Vec<String> = hidden.map(|t| t.id.clone()).collect();
    Some(HeaderShow {
        label: copy::show_hidden_threads(ids.len()),
        ids,
        first,
    })
}

/// Where keyboard focus goes after Hide or Show (hub 1219 A).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusAfter {
    /// The gutter marker with this key.
    Marker(String),
    /// The Show action in this file's header.
    Header(String),
    /// The chevron of this thread's restored card (its first control).
    Card(String),
    /// The code.
    Code,
}

/// After Hide thread: the marker that now stands for it, the header's Show
/// for a file-level card, the code under Hide all.
pub fn after_hide(hidden: &Hideable, folds: &CardFolds, row: RowOf) -> FocusAfter {
    if folds.mode == Comments::Hidden {
        return FocusAfter::Code;
    }
    match hidden.placement {
        Placement::Line { side, line } => {
            let (side, line) = row(&hidden.path, side, line);
            FocusAfter::Marker(marker_key(&hidden.path, side, line))
        }
        _ if hidden.under_header => FocusAfter::Header(hidden.path.clone()),
        _ => FocusAfter::Code,
    }
}

/// Where the header's Show takes the view (review b8ef629 #3): never a
/// move and never a load, wherever the first thread sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShowRoute {
    /// Stay where the reader is (a marker's Show: the card is there).
    Stay,
    /// Our own scroll to its line or header (P10: not a move).
    Code,
    /// Its entry selected in Threads, as it is, nothing loaded.
    ThreadsEntry(String),
}

/// The route for Show: from a marker the view stays; from the header it
/// goes to the first thread shown.
pub fn show_route(first: Option<&Hideable>, go: bool) -> ShowRoute {
    match first {
        Some(thread) if go => match thread.at() {
            ShowAt::Code => ShowRoute::Code,
            ShowAt::Threads => ShowRoute::ThreadsEntry(thread.id.clone()),
        },
        _ => ShowRoute::Stay,
    }
}

/// After Show: the first restored card.
pub fn after_show(ids: &[String]) -> FocusAfter {
    ids.first()
        .map_or(FocusAfter::Code, |id| FocusAfter::Card(id.clone()))
}

/// A comment body as cards draw it: inert blocks, and the first line for a
/// closed card.
#[derive(Debug, Default)]
pub struct ParsedBody {
    pub blocks: Vec<Block>,
    pub first: String,
    /// The first line says it all: one plain paragraph of one line, no link
    /// to follow, nothing cut. Otherwise a closed card offers to open (N3).
    pub whole: bool,
}

impl ParsedBody {
    pub fn of(comment: &prmarmot_core::reader::review::Comment) -> ParsedBody {
        let blocks = comment.blocks();
        let plain = comment::plain_text(&blocks);
        let first = first_line(&plain);
        let plain_paragraph = match blocks.as_slice() {
            [Block::Paragraph(inlines)] => !inlines
                .iter()
                .any(|i| matches!(i, Inline::Link { .. } | Inline::Break)),
            _ => false,
        };
        let whole = plain_paragraph && first == plain && !comment.body_truncated;
        ParsedBody {
            blocks,
            first,
            whole,
        }
    }
}

/// How a later page or replies request failed: retried, or not (N10).
fn paging_failure(error: &ReaderError) -> Paging {
    if copy::review_failure(error).1 {
        Paging::Denied
    } else if copy::retry_helps(error) {
        Paging::Failed
    } else {
        Paging::Refused
    }
}

/// The way on from a refused first page of threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recover {
    Retry,
    SignIn,
    Browser,
}

impl Default for Review {
    fn default() -> Self {
        Self {
            prior_cutoff: None,
            index: ReviewIndex::default(),
            status: Status::Loading,
            next: None,
            answered_head: None,
            more: None,
            replies: HashMap::new(),
            expanded: HashSet::new(),
            include_resolved: false,
            current: None,
            bodies: HashMap::new(),
            waiting: VecDeque::new(),
            folds: CardFolds::default(),
        }
    }
}

impl Review {
    /// One page of threads, or the reason it did not come. A refused first
    /// page fails the list; a refused later page keeps every loaded card
    /// and offers to try that page again (R34).
    pub fn add_page(&mut self, page: Result<ThreadPage, ReaderError>, first: bool) {
        match page {
            Ok(page) => {
                if first {
                    self.answered_head = page.head_oid.clone();
                } else if self.answered_head != page.head_oid {
                    // Pages from two heads place nothing (R25).
                    self.answered_head = None;
                }
                // A page GitHub answered only in part never completes the
                // list (N8).
                if page.partial {
                    self.index.note_partial();
                }
                // No cursor is the last page even when answered in part:
                // `note_partial` keeps it incomplete, and a full one is
                // not "the first 100" (review nit).
                let last = page.next.is_none();
                self.index.add_page(page.threads, last);
                self.parse_bodies();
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
                self.parse_bodies();
                self.replies.remove(thread_id);
            }
            Err(error) => {
                self.replies
                    .insert(thread_id.to_owned(), paging_failure(&error));
            }
        }
    }

    /// Parse the bodies of comments that arrived since the last call. Only
    /// what the index admitted is parsed, so this is bounded by it.
    fn parse_bodies(&mut self) {
        let Review { index, bodies, .. } = self;
        for thread in index.threads() {
            for comment in thread.root.iter().chain(thread.replies.iter()) {
                if !bodies.contains_key(&comment.id) {
                    bodies.insert(comment.id.clone(), Rc::new(ParsedBody::of(comment)));
                }
            }
        }
    }

    fn body(&self, comment: &prmarmot_core::reader::review::Comment) -> Rc<ParsedBody> {
        self.bodies
            .get(&comment.id)
            .cloned()
            .unwrap_or_else(|| Rc::new(ParsedBody::of(comment)))
    }

    /// Ask for a thread's next replies. With a request in flight (`busy`)
    /// it waits its turn, shown as loading; returns whether to send now.
    pub fn ask_replies(&mut self, id: &str, busy: bool) -> bool {
        if self.thread(id).is_none() || self.waiting.iter().any(|w| w == id) {
            return false;
        }
        self.replies.insert(id.to_owned(), Paging::Loading);
        if busy {
            self.waiting.push_back(id.to_owned());
            false
        } else {
            true
        }
    }

    /// The next waiting replies request whose thread is still held.
    pub fn next_waiting(&mut self) -> Option<String> {
        while let Some(id) = self.waiting.pop_front() {
            if self.thread(&id).is_some() {
                return Some(id);
            }
            self.replies.remove(&id);
        }
        None
    }

    pub fn thread(&self, id: &str) -> Option<&Thread> {
        self.index.threads().iter().find(|t| t.id == id)
    }

    /// Open or close a card. Only a held thread can be opened, so the set
    /// never outgrows the index.
    pub fn toggle(&mut self, id: &str) {
        if !self.expanded.remove(id) && self.thread(id).is_some() {
            self.expanded.insert(id.to_owned());
        }
    }

    /// What a new comparison or Try again starts from: the visit's choices
    /// (Include resolved, the current thread, the cutoff, comments and the
    /// threads hidden by hand), nothing that was fetched.
    pub fn restarted(&mut self) -> Review {
        Review {
            include_resolved: self.include_resolved,
            current: self.current.take(),
            prior_cutoff: self.prior_cutoff,
            folds: std::mem::take(&mut self.folds),
            ..Review::default()
        }
    }

    /// Whether the list shows `thread`: resolved ones only on request (R27).
    pub fn shows(&self, thread: &Thread) -> bool {
        !thread.resolved || self.include_resolved
    }

    /// Unresolved threads per path and whether the count is exact (R29).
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

    fn list_status(&self, no_turns: bool) -> Option<String> {
        if !no_turns || self.status != Status::Loaded {
            return self.coverage_text();
        }
        match self.coverage_text() {
            Some(coverage) if self.index.capped || !self.index.complete => {
                Some(format!("{coverage} {}", copy::NO_YOUR_TURN_SHOWN))
            }
            _ => Some(copy::NO_YOUR_TURN.into()),
        }
    }

    /// The sentence under the list's heading, if any (spec §5, T rows).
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
}

/// One thread as the list and its card show it.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub placement: Placement,
}

/// The visible Threads list in stepping order (R28): what `review` holds
/// and shows, placed by `place`, ordered by manifest path through
/// `manifest`. Earlier versions come last.
pub fn items(
    review: &Review,
    manifest: impl Fn(&str) -> Option<usize>,
    place: impl Fn(&Thread) -> Placement,
) -> Vec<Item> {
    let threads = review.index.threads();
    let placements: Vec<Placement> = threads.iter().map(&place).collect();
    let placed = |t: &Thread| {
        threads
            .iter()
            .position(|o| o.id == t.id)
            .is_some_and(|ix| matches!(placements[ix], Placement::Line { .. } | Placement::File))
    };
    review::thread_order(threads, manifest, placed)
        .into_iter()
        .filter(|&ix| review.shows(&threads[ix]))
        .map(|ix| Item {
            id: threads[ix].id.clone(),
            placement: placements[ix],
        })
        .collect()
}

/// The thread before or after `current` in `items`, never wrapping (R28).
/// With no current thread, Next starts at the first and Previous at none.
pub fn step(items: &[Item], current: Option<&str>, forward: bool) -> Option<usize> {
    let at = current.and_then(|id| items.iter().position(|item| item.id == id));
    match (at, forward) {
        (None, true) => (!items.is_empty()).then_some(0),
        (None, false) => None,
        (Some(at), true) => (at + 1 < items.len()).then_some(at + 1),
        (Some(at), false) => at.checked_sub(1),
    }
}

/// View inline thread: the listed thread holding a review's first inline
/// comment, as its first comment or a reply already read.
pub fn named_thread(review: &Review, items: &[Item], comment: &str) -> Option<String> {
    items
        .iter()
        .filter_map(|item| review.thread(&item.id))
        .find(|thread| {
            thread.root.as_ref().is_some_and(|root| root.id == comment)
                || thread.replies.iter().any(|reply| reply.id == comment)
        })
        .map(|thread| thread.id.clone())
}

/// The thread Read threads opens at (R2): the first your-turn thread in
/// list order, else the first unresolved one; `None` leaves Threads open
/// on its coverage instead of jumping elsewhere.
pub fn entry_thread(
    review: &Review,
    items: &[Item],
    turns: impl Fn(&Thread) -> Option<Turn>,
) -> Option<String> {
    let unresolved = items
        .iter()
        .filter_map(|item| review.thread(&item.id))
        .filter(|t| !t.resolved);
    let mut first = None;
    for thread in unresolved {
        if turns(thread) == Some(Turn::YourTurn) {
            return Some(thread.id.clone());
        }
        first.get_or_insert_with(|| thread.id.clone());
    }
    first
}

/// "Dec 8, 14:21" in local time. No clock is read: the date is always
/// shown, so nothing here goes stale at midnight.
pub fn time_text(at: Option<DateTime<Utc>>) -> String {
    match at {
        Some(at) => at.with_timezone(&Local).format("%b %-d, %H:%M").to_string(),
        None => copy::TIME_UNAVAILABLE.into(),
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

/// Where a thread is, in words (spec §5): current anchor, or the original
/// one for Earlier versions.
pub fn location(thread: &Thread) -> String {
    located(thread, &thread.path)
}

fn located(thread: &Thread, path: &str) -> String {
    if thread.subject == review::Subject::File {
        return copy::thread_location(path, None, None, None);
    }
    if thread.outdated {
        let place = copy::earlier_place(
            thread.side,
            thread.original_start_line,
            thread.original_line,
        );
        return format!("{path} \u{b7} {place}");
    }
    copy::thread_location(path, thread.side, thread.start_line, thread.line)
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

/// Where the Threads list starts a file heading: at each row whose file
/// (or section) differs from the row above, so one file's threads sit
/// under one heading instead of repeating its name on every row.
/// Where one thread's card goes (R25): on its verified line, or under its
/// file's header (1162). Each card is keyed by its own thread ID, so two
/// threads on one line are two cards.
fn card_annotation(
    id: &SharedString,
    path: &str,
    placement: Placement,
    listed: bool,
) -> Option<DiffAnnotation> {
    match placement {
        Placement::Line { side, line } => Some(DiffAnnotation::line(
            ElementId::Name(id.clone()),
            DiffLinePosition::new(
                SharedString::from(path.to_owned()),
                diff_side(side),
                line as usize,
            ),
        )),
        other if review::under_header(other, listed) => Some(DiffAnnotation::file(
            ElementId::Name(id.clone()),
            SharedString::from(path.to_owned()),
        )),
        _ => None,
    }
}

pub fn heading_starts(keys: &[&str]) -> Vec<bool> {
    keys.iter()
        .enumerate()
        .map(|(ix, key)| ix == 0 || keys[ix - 1] != *key)
        .collect()
}

/// The cap sentence under a conversation, when one applies (spec §5).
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

/// Which list the navigator shows (spec §2: `[Files | Threads]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Files,
    Threads,
}

/// A thread as a card draws it: cut to what is shown, so a frame copies a
/// first line rather than a conversation unless the card is open.
#[derive(Clone)]
pub struct Card {
    pub id: String,
    pub resolved: bool,
    pub turn: Option<Turn>,
    /// New since the previous Threads visit, on evidence only (R31).
    pub activity: Option<&'static str>,
    pub location: String,
    /// The place alone ("New 86"), for a row under its file's heading.
    pub place: String,
    /// Why it is not on a line, or that it is on an earlier version.
    pub reason: Option<&'static str>,
    pub author: String,
    pub time: String,
    pub body: Rc<ParsedBody>,
    pub body_truncated: bool,
    pub expanded: bool,
    pub excerpt: Option<String>,
    /// Author, time, body and whether the body was cut, oldest first.
    pub replies: Vec<(String, String, Rc<ParsedBody>, bool)>,
    pub replies_state: Option<Paging>,
    pub more_replies: bool,
    pub cap: Option<String>,
    pub permalink: Option<String>,
    pub current: bool,
    /// The open/close control, when the card has anything to open.
    pub toggle: Option<CardToggle>,
    /// One line only: state, author, first words, reply count (Oliver).
    pub folded: bool,
    /// Replies, as GitHub counts them when it said.
    pub reply_count: usize,
}

impl Card {
    pub fn of(thread: &Thread, review: &Review, placement: Placement, turn: Option<Turn>) -> Card {
        let expanded = review.expanded.contains(&thread.id);
        let root = thread.root.as_ref();
        let body = root.map(|c| review.body(c)).unwrap_or_default();
        let reason = match placement {
            Placement::Earlier => Some(copy::ON_EARLIER_VERSION),
            Placement::Unplaced(why) => Some(why.text()),
            _ => None,
        };
        let replies = if expanded {
            thread
                .replies
                .iter()
                .map(|c| {
                    (
                        author_text(c),
                        time_text(c.created_at),
                        review.body(c),
                        c.body_truncated,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let has_replies =
            !thread.replies.is_empty() || thread.total_comments.is_some_and(|n| n > 1);
        let hides = !body.whole || root.is_some_and(|c| c.body_truncated);
        let toggle = (thread.resolved || has_replies || hides || expanded).then_some(
            match (thread.resolved, has_replies, expanded) {
                (false, true, false) => CardToggle::ShowReplies,
                (false, true, true) => CardToggle::HideReplies,
                // "Hide thread" now takes a card off the code (1169 #4).
                (_, _, false) => CardToggle::ShowConversation,
                (_, _, true) => CardToggle::HideConversation,
            },
        );
        Card {
            id: thread.id.clone(),
            resolved: thread.resolved,
            turn,
            activity: review::activity(thread, review.prior_cutoff).map(|a| a.text()),
            location: location(thread),
            place: place_text(thread),
            reason,
            author: root
                .map(author_text)
                .unwrap_or_else(|| copy::AUTHOR_UNAVAILABLE.into()),
            time: time_text(root.and_then(|c| c.created_at)),
            body,
            body_truncated: root.is_some_and(|c| c.body_truncated),
            expanded,
            excerpt: expanded
                .then(|| thread.excerpt.clone())
                .flatten()
                .filter(|_| reason.is_some()),
            replies,
            replies_state: review.replies.get(&thread.id).copied(),
            more_replies: more_replies(thread),
            cap: conversation_cap(thread),
            // Both Open and Copy use only the root link the browser can open.
            permalink: root
                .and_then(|c| c.permalink.as_ref())
                .filter(|url| prmarmot_core::board::is_web_url(url))
                .cloned(),
            current: review.current.as_deref() == Some(thread.id.as_str()),
            toggle,
            folded: review.folds.folded(&thread.id),
            reply_count: thread
                .total_comments
                .map(|n| n.saturating_sub(1))
                .unwrap_or(thread.replies.len()),
        }
    }
}

impl super::ReaderView {
    /// Start the reader's own review request (R24): one page, beside the
    /// code, never before it. `after` continues from a cursor.
    pub(super) fn spawn_review(
        &mut self,
        after: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let provider = self.provider.clone();
        let repo = self.target.repo.clone();
        let number = self.target.number;
        let web_url = self.target.url.clone();
        let first = after.is_none();
        if first {
            self.review.status = Status::Loading;
        } else {
            self.review.more = Some(Paging::Loading);
        }
        self._review = Some(cx.spawn_in(window, async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    provider.reader_threads(&repo, number, &web_url, after.as_deref())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this._review = None;
                this.review.add_page(page, first);
                this.offer_latest_for_threads();
                if this.suspended {
                    return;
                }
                this.resume_thread(window, cx);
                this.enter_threads(window, cx);
                cx.notify();
            });
        }));
    }

    /// A new comparison or Try again: the list starts over.
    pub(super) fn restart_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review = self.review.restarted();
        self._replies = None;
        self.spawn_review(None, window, cx);
        cx.notify();
    }

    fn load_more_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self._review.is_some() {
            return;
        }
        if let Some(next) = self.review.next.clone() {
            self.spawn_review(Some(next), window, cx);
            cx.notify();
        }
    }

    fn load_replies(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cursor) = self
            .review
            .thread(id)
            .and_then(|t| t.replies_cursor.clone())
        else {
            return;
        };
        // One request at a time; another card's waits its turn (N17).
        if !self.review.ask_replies(id, self._replies.is_some()) {
            cx.notify();
            return;
        }
        let provider = self.provider.clone();
        let thread = id.to_owned();
        self._replies = Some(cx.spawn_in(window, async move |this, cx| {
            let id = thread.clone();
            let page = cx
                .background_spawn(async move { provider.reader_replies(&id, &cursor) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this._replies = None;
                this.review.add_replies(&thread, page);
                this.next_replies(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn next_replies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.suspended || self._replies.is_some() {
            return;
        }
        if let Some(next) = self.review.next_waiting() {
            // Its slot was marked loading when it was asked for.
            self.review.replies.remove(&next);
            self.load_replies(&next, window, cx);
        }
    }

    fn toggle_thread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.review.toggle(id);
        self.review.current = Some(id.to_owned());
        if self.review.expanded.contains(id) {
            self.first_replies(id, window, cx);
            self.visit
                .open_thread(id, places::ThreadOpen::Chosen, false);
            self.schedule_checkpoint(cx);
        }
        cx.notify();
    }

    /// Open a card as its Show replies does (scenes only).
    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_open_card(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.review.expanded.contains(id) {
            self.toggle_thread(id, window, cx);
        }
    }

    /// Opening a card is a deliberate action: it reads the thread's first
    /// replies if none are loaded. Later pages come on Load more replies.
    fn first_replies(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self
            .review
            .thread(id)
            .is_some_and(|t| t.replies.is_empty() && more_replies(t));
        if wanted && !self.review.replies.contains_key(id) {
            self.load_replies(id, window, cx);
        }
    }

    fn turn_of(&self, thread: &Thread) -> Option<Turn> {
        let me = self.target.me.as_deref()?;
        review::turn(thread, me, self.target.author.as_deref())
    }

    /// Whether `path` has a header in the code.
    pub(super) fn listed(&self, path: &str) -> bool {
        match &self.body {
            Body::Ready(ready) => ready.index.contains_key(path),
            _ => false,
        }
    }

    /// Where each held thread goes in the code being read.
    fn placement_of(&self, thread: &Thread, cx: &App) -> Placement {
        let Body::Ready(ready) = &self.body else {
            return Placement::Unplaced(review::Unplaced::NotLoaded);
        };
        let state = ready.state.read(cx);
        review::placement(
            thread,
            &ready.pull.head_oid,
            self.review.answered_head.as_deref(),
            // The reader's path index, not a scan: this runs for every
            // thread on every frame (review b8ef629 #5).
            FileShown::of(
                ready
                    .index
                    .get(thread.path.as_str())
                    .and_then(|&at| ready.entries.get(at)),
            ),
            |side, line| {
                state.has_line(&DiffLinePosition::new(
                    thread.path.clone(),
                    diff_side(side),
                    line as usize,
                ))
            },
        )
    }

    /// The visible Threads list, in stepping order (R28).
    pub(super) fn thread_items(&self, cx: &App) -> Vec<Item> {
        let index = match &self.body {
            Body::Ready(ready) => Some(ready.index.clone()),
            _ => None,
        };
        items(
            &self.review,
            |path| index.as_ref().and_then(|i| i.get(path).copied()),
            |thread| self.placement_of(thread, cx),
        )
    }

    /// Reveal a thread: its card on the code when it has a place there,
    /// otherwise open in the Threads list, never on a guessed line.
    /// Open a thread: on its line, at its file, or in Threads. `how` says
    /// whether it was chosen, the Read threads entry, or the saved thread
    /// reopened on resume (R39, R42, R31).
    pub(super) fn go_to_thread(
        &mut self,
        id: &str,
        placement: Placement,
        how: places::ThreadOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.current = Some(id.to_owned());
        // Chosen or stepped to: shown even when comments are hidden, and in
        // a folded (viewed) file, which opens without losing its mark.
        self.review.folds.reveal(id);
        let path = self.review.thread(id).map(|t| t.path.clone());
        let under_header = path
            .as_deref()
            .is_some_and(|path| review::under_header(placement, self.listed(path)));
        let in_code =
            path.is_some() && (matches!(placement, Placement::Line { .. }) || under_header);
        if self.review.thread(id).is_some() {
            self.review.expanded.insert(id.to_owned());
            self.first_replies(id, window, cx);
            // A chosen thread is a place (R39) and a visit; reopening the
            // saved one is neither, and the Read threads entry is a visit.
            self.visit.open_thread(id, how, in_code);
            if how == places::ThreadOpen::Chosen {
                self.schedule_checkpoint(cx);
            }
        }
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        if how == places::ThreadOpen::Chosen && in_code && ready.thread_origin.is_none() {
            let top = self.painted.borrow().top_file();
            if let Some(origin) = ready.jump_line(top, cx) {
                ready.thread_origin = Some(super::ThreadJump::Pending(origin));
                self.painted.borrow_mut().look = true;
            }
        }
        match (placement, path) {
            (Placement::Line { side, line }, Some(path)) => {
                let file = SharedString::from(path.clone());
                let position = DiffLinePosition::new(path, diff_side(side), line as usize);
                ready.state.update(cx, |state, cx| {
                    if state.is_file_collapsed(&file) {
                        state.set_file_collapsed(&file, false, cx);
                    }
                    state.scroll_to_line(position, cx)
                });
                // The thread's file is held (Amp, hub 1363): where the code
                // clamps short of it, it stays current for `v` and the tree.
                ready.hold_path(&file);
                // Our own scroll: not a move away from the thread (P10).
                super::own_scroll(ready);
                ready.state.focus_handle(cx).focus(window, cx);
                self.picker_open = false;
            }
            (_, Some(path)) if under_header => {
                ready
                    .state
                    .update(cx, |state, cx| state.scroll_to_file(&path, cx));
                ready.hold_path(&path);
                super::own_scroll(ready);
                ready.state.focus_handle(cx).focus(window, cx);
                self.picker_open = false;
            }
            _ => {
                // Shown in Threads, where its reason and conversation are.
                // Reopening the saved thread there is not a visit (P10).
                let visited = self.visit.threads_visited;
                self.show_list(Nav::Threads, window);
                if how == places::ThreadOpen::Resume {
                    self.visit.threads_visited = visited;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn jump_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let Some(origin) = ready.jump_target().cloned() else {
            return;
        };
        ready.thread_origin = None;
        cx.notify();
        if !ready.state.read(cx).has_line(&origin) {
            return;
        }
        ready.hold_path(origin.path());
        ready
            .state
            .update(cx, |state, cx| state.scroll_to_line(origin, cx));
        super::own_scroll(ready);
        ready.state.focus_handle(cx).focus(window, cx);
        self.picker_open = false;
        self.moved_to_code(cx);
    }

    fn matches_turn_filter(&self, id: &str) -> bool {
        !self.your_turn_only
            || self.review.thread(id).and_then(|t| self.turn_of(t)) == Some(Turn::YourTurn)
    }

    fn set_your_turn_only(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.your_turn_only = checked;
        cx.emit(super::ReaderEvent::ResolvedChanged);
        cx.notify();
    }

    /// Start in the full order: the current thread may have just been filtered out.
    pub(super) fn thread_destination<'a>(
        &self,
        items: &'a [Item],
        forward: bool,
    ) -> Option<&'a Item> {
        let at = step(items, self.review.current.as_deref(), forward)?;
        if forward {
            items[at..]
                .iter()
                .find(|item| self.matches_turn_filter(&item.id))
        } else {
            items[..=at]
                .iter()
                .rfind(|item| self.matches_turn_filter(&item.id))
        }
    }

    /// Shift+N / Shift+P: the next or previous thread in the list (R28).
    pub(super) fn step_thread(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.thread_items(cx);
        match self.thread_destination(&items, forward) {
            Some(item) => {
                self.go_to_thread(
                    &item.id,
                    item.placement,
                    places::ThreadOpen::Chosen,
                    window,
                    cx,
                );
            }
            None => cx.notify(),
        }
    }

    /// Read threads (R2): once both the code and the first page are in,
    /// open at the first your-turn thread, else the first unresolved one;
    /// with none, show Threads and its coverage rather than jump.
    pub(super) fn enter_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.target.threads || !matches!(self.body, Body::Ready(_)) {
            return;
        }
        if self.review.status == Status::Loading {
            return;
        }
        self.target.threads = false;
        self.nav = Nav::Threads;
        let items = self.thread_items(cx);
        // View inline thread: the thread that review's first inline comment
        // opened, when it is among those read; else as Read threads.
        let asked = self.target.thread_comment.take();
        let named = asked
            .as_deref()
            .and_then(|comment| named_thread(&self.review, &items, comment));
        // Not found: said where Read threads says what it opened, so its
        // usual entry does not read as the review's thread.
        if asked.is_some() && named.is_none() {
            self.notice = Some(super::Notice {
                text: copy::INLINE_THREAD_NOT_LOADED.into(),
                action: None,
            });
        }
        match named.or_else(|| entry_thread(&self.review, &items, |t| self.turn_of(t))) {
            Some(id) => {
                let placement = items
                    .iter()
                    .find(|item| item.id == id)
                    .map_or(Placement::Unplaced(review::Unplaced::NotLoaded), |i| {
                        i.placement
                    });
                self.go_to_thread(&id, placement, places::ThreadOpen::Entry, window, cx);
            }
            None => {
                self.show_list(Nav::Threads, window);
                cx.notify();
            }
        }
    }

    /// The threads the list shows, in stepping order, as Hide and Show see
    /// them (hub 1219 A).
    pub(super) fn hideables(&self, cx: &App) -> Vec<Hideable> {
        self.thread_items(cx)
            .into_iter()
            .filter_map(|item| {
                let path = self.review.thread(&item.id)?.path.clone();
                let under_header = review::under_header(item.placement, self.listed(&path));
                Some(Hideable {
                    id: item.id,
                    path,
                    placement: item.placement,
                    under_header,
                })
            })
            .collect()
    }

    /// Show hidden threads (hub 1219 A): back on the code as the mode draws
    /// the others, without loading replies or touching Viewed or resolved;
    /// focus on the first restored card. From the header (`go`) the view
    /// goes to the first: its line (its file unfolded), its header, or its
    /// entry in Threads when it has no place on the code, never a guessed
    /// line, and nothing is loaded.
    pub(super) fn show_hidden(
        &mut self,
        ids: &[String],
        go: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let threads = self.hideables(cx);
        let show = |this: &mut Self| {
            for id in ids {
                this.review.folds.show(id);
            }
        };
        // List-only cards don't change the code's height. Re-anchoring
        // its first visible line would scroll the diff under the reader.
        if threads
            .iter()
            .any(|t| t.at() == ShowAt::Code && ids.contains(&t.id))
        {
            self.hold_line(cx, show);
        } else {
            show(self);
        }
        let first = ids
            .first()
            .and_then(|id| threads.into_iter().find(|t| &t.id == id));
        match (show_route(first.as_ref(), go), first) {
            (ShowRoute::Code, Some(thread)) => self.scroll_to_hideable(&thread, cx),
            (ShowRoute::ThreadsEntry(id), _) => {
                // The header's explicit Show must have a row to focus.
                if !self.matches_turn_filter(&id) {
                    self.set_your_turn_only(false, cx);
                }
                // Its entry in Threads, as it is: no replies are loaded and
                // the visit is untouched (not a choice, not a move).
                self.review.current = Some(id);
                let visited = self.visit.threads_visited;
                self.show_list(Nav::Threads, window);
                self.visit.threads_visited = visited;
                // The Show control stops drawing: focus goes to the entry
                // it brought up, never left on nothing (review 0c5ed7a L4).
                self.thread_entry_focus.focus(window, cx);
                cx.notify();
                return;
            }
            _ => {}
        }
        self.focus_to(after_show(ids), window, cx);
        cx.notify();
    }

    /// Our own scroll to a thread's line (its file unfolded) or header.
    fn scroll_to_hideable(&mut self, thread: &Hideable, cx: &mut Context<Self>) {
        let Body::Ready(ready) = &mut self.body else {
            return;
        };
        let file = SharedString::from(thread.path.clone());
        match thread.placement {
            Placement::Line { side, line } => {
                let position = DiffLinePosition::new(file.clone(), diff_side(side), line as usize);
                ready.state.update(cx, |state, cx| {
                    if state.is_file_collapsed(&file) {
                        state.set_file_collapsed(&file, false, cx);
                    }
                    state.scroll_to_line(position, cx)
                });
            }
            _ => ready
                .state
                .update(cx, |state, cx| state.scroll_to_file(&thread.path, cx)),
        }
        // Where the thread is, its file is held (Amp, hub 1363).
        ready.hold_path(&thread.path);
        // Not a move away from the place being read (P10).
        super::own_scroll(ready);
    }

    /// Cards on the code: unresolved threads on a verified line or file,
    /// and resolved ones folded when Include resolved is on (R25, R27).
    pub(super) fn annotations(
        &self,
        cx: &App,
    ) -> (Vec<DiffAnnotation>, Rc<HashMap<SharedString, Card>>) {
        let mut annotations = Vec::new();
        let mut cards = HashMap::new();
        for thread in self.review.index.threads() {
            if !self.review.shows(thread) || !self.review.folds.shown(&thread.id) {
                continue;
            }
            let placement = self.placement_of(thread, cx);
            let id = SharedString::from(thread.id.clone());
            let listed = self.listed(&thread.path);
            let Some(annotation) = card_annotation(&id, &thread.path, placement, listed) else {
                continue;
            };
            annotations.push(annotation);
            cards.insert(
                id,
                Card::of(thread, &self.review, placement, self.turn_of(thread)),
            );
        }
        (annotations, Rc::new(cards))
    }

    /// The Threads list: Include resolved, coverage, threads in stepping
    /// order with placed ones first, then Earlier versions (R26–R28).
    pub(super) fn render_threads(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let mut items = self.thread_items(cx);
        items.retain(|item| self.matches_turn_filter(&item.id));
        let entry_focus = self.thread_entry_focus.clone();
        let include = self.review.include_resolved;
        let mut list = v_flex().gap_0p5();
        let mut earlier_heading = false;
        // One heading per file (per section for Earlier versions).
        let keys: Vec<String> = items
            .iter()
            .map(|item| {
                let path = self
                    .review
                    .thread(&item.id)
                    .map(|t| t.path.as_str())
                    .unwrap_or("");
                if item.placement == Placement::Earlier {
                    format!("earlier:{path}")
                } else {
                    path.to_owned()
                }
            })
            .collect();
        let starts = heading_starts(&keys.iter().map(String::as_str).collect::<Vec<_>>());
        for (ix, item) in items.iter().enumerate() {
            let Some(thread) = self.review.thread(&item.id) else {
                continue;
            };
            if item.placement == Placement::Earlier && !earlier_heading {
                earlier_heading = true;
                let count = items
                    .iter()
                    .filter(|i| i.placement == Placement::Earlier)
                    .count();
                list = list.child(
                    div()
                        .px_3()
                        .pt_2()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.muted_foreground)
                        .child(format!("{} ({count})", copy::EARLIER_VERSIONS)),
                );
            }
            let card = Card::of(thread, &self.review, item.placement, self.turn_of(thread));
            let label = if card.resolved {
                Some(copy::RESOLVED.to_owned())
            } else {
                let parts: Vec<&str> = card
                    .turn
                    .map(|t| t.text())
                    .into_iter()
                    .chain(card.activity)
                    .collect();
                (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
            };
            if starts.get(ix).copied().unwrap_or(false) {
                let (dir, name) = match thread.path.rsplit_once('/') {
                    Some((dir, name)) => (dir.to_owned(), name.to_owned()),
                    None => (String::new(), thread.path.clone()),
                };
                list = list.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .px_3()
                        .pt_1p5()
                        .child(div().flex_none().text_sm().font_semibold().child(name))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(dir),
                        ),
                );
            }
            let placement = item.placement;
            let id = item.id.clone();
            let row_view = view.clone();
            let in_code = matches!(placement, Placement::Line { .. })
                || review::under_header(placement, self.listed(&thread.path));
            list = list.child(
                v_flex()
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("thread-row-{}", item.id)))
                            .w_full()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded(theme.radius)
                            .cursor_pointer()
                            .when(card.current, |row| {
                                row.bg(theme.list_active).track_focus(&entry_focus)
                            })
                            .hover(|row| row.bg(theme.list_hover))
                            // Under its file's heading: the place, a short
                            // preview, then whose turn (the preview gives way).
                            .child(div().flex_none().pl_2().text_xs().child(card.place.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(card.body.first.clone()),
                            )
                            .children(label.map(|label| {
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(label)
                            }))
                            .on_click(move |_, window, cx| {
                                let id = id.clone();
                                let _ = row_view.update(cx, |this, cx| {
                                    if in_code {
                                        this.go_to_thread(
                                            &id,
                                            placement,
                                            places::ThreadOpen::Chosen,
                                            window,
                                            cx,
                                        );
                                    } else {
                                        this.toggle_thread(&id, window, cx);
                                    }
                                });
                            }),
                    )
                    // A thread with no place in the code opens here (spec T).
                    .when(!in_code && card.expanded, |row| {
                        row.child(
                            div()
                                .px_2()
                                .pb_1()
                                .child(render_card(&card, &view, None, cx)),
                        )
                    }),
            );
        }
        let coverage = self
            .review
            .list_status(self.your_turn_only && items.is_empty());
        // A refusal offers Try again, a denial Check sign-in (T row), and a
        // refusal for size the browser (N10).
        let retry = match &self.review.status {
            Status::Failed { denied: true, .. } => Some((copy::CHECK_SIGN_IN, Recover::SignIn)),
            Status::Failed { retry: true, .. } => Some((copy::TRY_AGAIN, Recover::Retry)),
            Status::Failed { .. } => Some((copy::OPEN_IN_BROWSER, Recover::Browser)),
            _ => None,
        };
        let more = self
            .review
            .next
            .is_some()
            .then_some(match self.review.more {
                Some(Paging::Loading) => (copy::LOADING_THREADS, false),
                Some(Paging::Failed) => (copy::THREADS_FAILED, true),
                // Refused for size: say so; the list keeps what it has.
                Some(Paging::Refused) => (copy::THREADS_FAILED, false),
                Some(Paging::Denied) => (copy::THREADS_DENIED, false),
                None => (copy::LOAD_MORE_THREADS, true),
            });
        v_flex()
            .id("reader-threads")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb_2()
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .child(
                        Checkbox::new("reader-your-turn-only")
                            .small()
                            .checked(self.your_turn_only)
                            .label(copy::YOUR_TURN_ONLY)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_your_turn_only(*checked, cx);
                            })),
                    )
                    .children(crate::app::shots_probe("reader-your-turn-only")),
            )
            .child(
                h_flex().px_3().py_1().child(
                    Checkbox::new("reader-include-resolved")
                        .small()
                        .checked(include)
                        .disabled(self.your_turn_only)
                        .label(copy::INCLUDE_RESOLVED)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_include_resolved(*checked, cx);
                        })),
                ),
            )
            .children(coverage.map(|text| {
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(text)
            }))
            .children(retry.map(|(label, recover)| {
                h_flex().px_3().child(
                    Button::new("reader-threads-retry")
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, window, cx| match recover {
                            Recover::SignIn => cx.emit(super::ReaderEvent::CheckSignIn),
                            Recover::Retry => this.restart_review(window, cx),
                            Recover::Browser => {
                                crate::open::open_web_url(cx, &this.target.url);
                            }
                        })),
                )
            }))
            .child(list)
            .children(more.map(|(label, actionable)| {
                h_flex().px_3().pt_1().child(
                    Button::new("reader-threads-more")
                        .xsmall()
                        .label(if actionable && label == copy::THREADS_FAILED {
                            copy::TRY_AGAIN
                        } else {
                            label
                        })
                        .disabled(!actionable)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.review.more = None;
                            this.load_more_threads(window, cx)
                        })),
                )
            }))
            .into_any_element()
    }
}

pub(super) fn diff_side_of(side: Side) -> DiffSide {
    diff_side(side)
}

fn diff_side(side: Side) -> DiffSide {
    match side {
        Side::Old => DiffSide::Original,
        Side::New => DiffSide::Modified,
    }
}

/// The disclosure chevron's name, for its label and tooltip.
pub(super) fn fold_label(folded: bool) -> &'static str {
    if folded {
        copy::EXPAND_THREAD
    } else {
        copy::COLLAPSE_THREAD
    }
}

/// A card's open/close control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardToggle {
    ShowReplies,
    HideReplies,
    ShowConversation,
    HideConversation,
}

impl CardToggle {
    /// Its label: Show replies with the count when there are replies.
    pub(super) fn label(self, replies: usize) -> String {
        match self {
            Self::ShowReplies if replies > 0 => copy::show_replies(replies),
            Self::ShowReplies => copy::SHOW_REPLIES.into(),
            Self::HideReplies => copy::HIDE_REPLIES.into(),
            Self::ShowConversation => copy::SHOW_CONVERSATION.into(),
            Self::HideConversation => copy::HIDE_CONVERSATION.into(),
        }
    }
}

/// One entry of a card's thread menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MenuEntry {
    Hide,
    CopyLink(String),
    Separator,
    Link { label: String, url: String },
}

/// Keep the thread's own actions separate from links in the comments.
pub(super) fn thread_menu(
    permalink: Option<&str>,
    links: &[prmarmot_core::reader::comment::LinkRef],
) -> Vec<MenuEntry> {
    std::iter::once(MenuEntry::Hide)
        .chain(permalink.map(|url| MenuEntry::CopyLink(url.to_owned())))
        .chain((!links.is_empty()).then_some(MenuEntry::Separator))
        .chain(links.iter().map(|link| MenuEntry::Link {
            label: prmarmot_core::reader::comment::link_label(link),
            url: link.url.clone(),
        }))
        .collect()
}

/// One thread's card, on the code or inside the Threads list (R27, R34).
pub(super) fn render_card(
    card: &Card,
    view: &WeakEntity<super::ReaderView>,
    focus: Option<&FocusHandle>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let status = if card.resolved {
        copy::RESOLVED
    } else {
        copy::UNRESOLVED
    };
    let mut heading = vec![status.to_owned()];
    if let Some(turn) = card.turn {
        heading.push(turn.text().to_owned());
    }
    if let Some(activity) = card.activity {
        heading.push(activity.to_owned());
    }
    let id = card.id.clone();
    let fold_view = view.clone();
    let fold_id = id.clone();
    // A disclosure chevron, named for what it does (hub 1198 #6): a
    // button, so Tab reaches it and Space or Return works it.
    let fold = Button::new(SharedString::from(format!("thread-fold-{id}")))
        .xsmall()
        .ghost()
        .icon(if card.folded {
            gpui_component::IconName::ChevronRight
        } else {
            gpui_component::IconName::ChevronDown
        })
        .accessibility_label(fold_label(card.folded))
        .tooltip(fold_label(card.folded))
        .aria_expanded(!card.folded)
        // A card just shown takes focus on its first control (hub 1219 A).
        .when_some(focus, |button, handle| button.track_focus(handle))
        .on_click(move |_, _, cx| {
            let _ = fold_view.update(cx, |this, cx| this.toggle_card(&fold_id, cx));
        });
    if card.folded {
        // One line: state, author, the first words, how many replies.
        let mut name = copy::thread_name(
            status,
            card.turn.map(|t| t.text()),
            &card.location,
            &card.author,
        );
        name.push_str(". ");
        name.push_str(copy::COLLAPSED);
        return h_flex()
            .id(SharedString::from(format!("thread-card-{id}")))
            .role(gpui::Role::Group)
            .aria_label(name)
            .aria_expanded(false)
            .my_0p5()
            .mx_2()
            .px_2()
            .py_0p5()
            .gap_2()
            .max_w(px(760.))
            .rounded(theme.radius)
            .border_1()
            .border_color(if card.current {
                theme.ring
            } else {
                theme.border
            })
            .bg(theme.secondary)
            .text_xs()
            .child(fold)
            .child(
                div()
                    .flex_none()
                    .text_color(muted)
                    .child(heading.join(" \u{b7} ")),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(muted)
                    .child(card.author.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(card.body.first.clone()),
            )
            .when(card.reply_count > 0, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(copy::reply_count(card.reply_count)),
                )
            })
            .into_any_element();
    }
    let toggle_view = view.clone();
    let toggle = card.toggle.map(|toggle| {
        let id = id.clone();
        Button::new(SharedString::from(format!("thread-toggle-{id}")))
            .xsmall()
            .ghost()
            .label(toggle.label(card.reply_count))
            .on_click(move |_, window, cx| {
                let _ = toggle_view.update(cx, |this, cx| this.toggle_thread(&id, window, cx));
            })
    });
    let browser = card.permalink.clone().map(|link| {
        Button::new(SharedString::from(format!("thread-open-{id}")))
            .xsmall()
            .ghost()
            .label(copy::OPEN_THREAD_IN_BROWSER)
            .children(crate::app::shots_probe("thread-open"))
            .on_click(move |_, _, cx| {
                crate::open::open_web_url(cx, &link);
            })
    });
    // The comments' links, for the keyboard; a click in the text opens them too.
    let card_links = if card.expanded {
        prmarmot_core::reader::comment::links(
            std::iter::once(card.body.blocks.as_slice()).chain(
                card.replies
                    .iter()
                    .map(|(_, _, body, _)| body.blocks.as_slice()),
            ),
        )
    } else {
        Vec::new()
    };
    let entries = thread_menu(card.permalink.as_deref(), &card_links);
    let menu_view = view.clone();
    let menu_id = id.clone();
    let menu = {
        use gpui_component::menu::{DropdownMenu, PopupMenuItem};
        // Its own outlined hit area, set apart from the links before it,
        // so the dots never read as their trailing punctuation (hub 1209
        // #3); the kit draws its focus ring.
        Button::new(SharedString::from(format!("thread-menu-{id}")))
            .xsmall()
            .outline()
            .border_color(crate::design::control_edge(
                theme.secondary,
                theme.muted_foreground,
            ))
            .ml_2()
            .icon(gpui_component::IconName::Ellipsis)
            .accessibility_label(copy::thread_menu_name(&card.location))
            .tooltip(copy::THREAD_MENU)
            .dropdown_menu(move |mut menu, _, _| {
                for entry in &entries {
                    menu = match entry {
                        MenuEntry::Hide => {
                            crate::app::shots_drawn("thread-menu-hide");
                            let view = menu_view.clone();
                            let id = menu_id.clone();
                            menu.item(PopupMenuItem::new(copy::HIDE_THREAD).on_click(
                                move |_, window, cx| {
                                    let _ =
                                        view.update(cx, |this, cx| this.hide_card(&id, window, cx));
                                },
                            ))
                        }
                        MenuEntry::CopyLink(url) => {
                            crate::app::shots_drawn("thread-menu-copy");
                            let view = menu_view.clone();
                            let url = url.clone();
                            menu.item(PopupMenuItem::new(copy::COPY_THREAD_LINK).on_click(
                                move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            url.clone(),
                                        ));
                                        this.notice = Some(super::Notice {
                                            text: copy::THREAD_LINK_COPIED.into(),
                                            action: Some(super::NoticeAction::Note),
                                        });
                                        cx.notify();
                                    });
                                },
                            ))
                        }
                        MenuEntry::Separator => menu.separator(),
                        MenuEntry::Link { label, url } => {
                            let url = url.clone();
                            menu.item(PopupMenuItem::new(label.clone()).on_click(
                                move |_, window, cx| {
                                    crate::app::links::follow(&url, window, cx);
                                },
                            ))
                        }
                    };
                }
                menu
            })
    };
    // Even an absolute child makes Button switch from icon to label sizing.
    #[cfg(all(test, feature = "shots"))]
    let menu = div()
        .relative()
        .flex_none()
        .child(menu)
        .children(crate::app::shots_probe("thread-menu"));
    let replies_view = view.clone();
    let more = (card.expanded && card.more_replies).then(|| {
        let id = id.clone();
        let (label, enabled) = match card.replies_state {
            Some(Paging::Loading) => (copy::LOADING_REPLIES, false),
            Some(Paging::Failed) => (copy::TRY_AGAIN, true),
            Some(Paging::Refused) => (copy::REPLIES_FAILED, false),
            Some(Paging::Denied) => (copy::THREADS_DENIED, false),
            None => (copy::LOAD_MORE_REPLIES, true),
        };
        Button::new(SharedString::from(format!("thread-more-{id}")))
            .xsmall()
            .label(label)
            .disabled(!enabled)
            .on_click(move |_, window, cx| {
                let _ = replies_view.update(cx, |this, cx| this.load_replies(&id, window, cx));
            })
    });
    let replies_failed =
        (card.replies_state == Some(Paging::Failed)).then_some(copy::REPLIES_FAILED);
    // Refused for size: the label says it; "Open thread in browser" is the
    // way on (N10).
    let quiet = |text: String| div().text_xs().text_color(muted).child(text);
    let folded = card.resolved && !card.expanded;
    let mut name = copy::thread_name(
        status,
        card.turn.map(|t| t.text()),
        &card.location,
        &card.author,
    );
    if let Some(activity) = card.activity {
        name.push_str(". ");
        name.push_str(activity);
    }
    v_flex()
        .id(SharedString::from(format!("thread-card-{id}")))
        .role(gpui::Role::Group)
        .aria_label(name)
        .aria_expanded(card.expanded)
        .my_1()
        .mx_2()
        .px_3()
        .py_2()
        .gap_1()
        .max_w(px(760.))
        .rounded(theme.radius)
        .border_1()
        .border_color(if card.current {
            theme.ring
        } else {
            theme.border
        })
        .bg(theme.secondary)
        .text_color(theme.foreground)
        .child(quiet(heading.join(" \u{b7} ")))
        .children(card.reason.map(|reason| quiet(reason.to_owned())))
        .children(card.reason.map(|_| quiet(card.location.clone())))
        // GitHub's quoted lines, labelled as such: not the file now.
        .children(card.excerpt.clone().map(|excerpt| {
            v_flex()
                .gap_0p5()
                .child(quiet(copy::QUOTED_CONTEXT.to_owned()))
                .child(
                    div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(muted)
                        .whitespace_normal()
                        .child(excerpt),
                )
        }))
        .child(
            h_flex()
                .gap_2()
                .items_start()
                .child(quiet(format!("{} \u{b7} {}", card.author, card.time)).flex_none())
                .when(!card.expanded, |row| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(card.body.first.clone()),
                    )
                }),
        )
        .when(card.expanded && !folded, |c| {
            c.child(
                div()
                    .id(SharedString::from(format!("thread-root-{id}")))
                    .role(gpui::Role::Comment)
                    .aria_label(copy::comment_name(&card.author, &card.time))
                    .child(super::markdown::render_blocks(
                        &format!("{id}-root"),
                        &card.body.blocks,
                        cx,
                    )),
            )
        })
        .when(card.expanded && card.body_truncated, |c| {
            c.child(quiet(copy::PART_OF_COMMENT.to_owned()))
        })
        .children(
            card.replies
                .iter()
                .enumerate()
                .map(|(n, (author, time, body, cut))| {
                    v_flex()
                        .id(SharedString::from(format!("thread-reply-{id}-{n}")))
                        .role(gpui::Role::Comment)
                        .aria_label(copy::comment_name(author, time))
                        .pl_3()
                        .border_l_2()
                        .border_color(theme.border)
                        .child(quiet(format!("{author} \u{b7} {time}")))
                        .child(super::markdown::render_blocks(
                            &format!("{id}-r{n}"),
                            &body.blocks,
                            cx,
                        ))
                        .when(*cut, |c| c.child(quiet(copy::PART_OF_COMMENT.to_owned())))
                }),
        )
        .children(replies_failed.map(|text| quiet(text.to_owned())))
        .children(
            (card.expanded)
                .then(|| card.cap.clone())
                .flatten()
                .map(quiet),
        )
        .child(
            h_flex()
                .gap_1()
                .child(fold)
                .children(toggle)
                .children(more)
                .children(browser)
                .child(menu),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prmarmot_core::github::GhError;

    /// R25: two threads on one line are two cards, each under its own ID
    /// at that line; a thread on another revision gets no card on the code.
    #[test]
    fn two_threads_on_one_line_are_two_cards() {
        use prmarmot_core::reader::place::Side;
        use prmarmot_core::reader::review::Unplaced;
        let on_12 = Placement::Line {
            side: Side::New,
            line: 12,
        };
        let (a, b) = (SharedString::from("PRRT_a"), SharedString::from("PRRT_b"));
        let first = card_annotation(&a, "src/x.rs", on_12, true).unwrap();
        let second = card_annotation(&b, "src/x.rs", on_12, true).unwrap();
        assert_ne!(first.id(), second.id());
        assert_eq!(first.position(), second.position());
        assert_eq!(first.position().map(|at| at.line()), Some(12));
        let other = Placement::Unplaced(Unplaced::OtherRevision);
        assert!(card_annotation(&a, "src/x.rs", other, true).is_none());
        // A file subject sits under its listed header, and nowhere unlisted.
        assert!(card_annotation(&a, "src/x.rs", Placement::File, true)
            .is_some_and(|card| card.position().is_none()));
        assert!(card_annotation(&a, "src/x.rs", Placement::File, false).is_none());
    }

    #[test]
    fn comments_fold_one_by_one_or_all_at_once_and_hide_but_for_the_chosen() {
        let mut folds = CardFolds::default();
        assert!(!folds.folded("a") && folds.shown("a"));
        assert!(folds.toggle("a"));
        assert!(folds.folded("a") && !folds.folded("b"));
        folds.set_mode(Comments::Collapsed);
        assert!(folds.folded("a") && folds.folded("b"));
        assert!(folds.toggle("b"));
        assert!(!folds.folded("b"), "one expanded by hand");
        folds.set_mode(Comments::Expanded);
        assert!(!folds.folded("a") && !folds.folded("b"), "all at once wins");
        // Hide thread on one card; choosing it shows it again.
        assert!(folds.hide("a"));
        assert!(!folds.shown("a") && folds.shown("b"));
        folds.reveal("a");
        assert!(folds.shown("a"));
        assert!(folds.hide("a"));
        assert!(!folds.shown("a"), "hiding the chosen card hides it");
        folds.set_mode(Comments::Hidden);
        assert!(!folds.shown("a") && !folds.shown("b"));
        folds.reveal("b");
        assert!(folds.shown("b") && !folds.shown("a"));
        folds.set_mode(Comments::Expanded);
        assert!(folds.shown("a"), "all at once forgets the hidden card");
    }

    #[test]
    fn the_threads_list_names_each_file_once() {
        assert_eq!(
            heading_starts(&["a.rs", "a.rs", "b.rs", "a.rs", "earlier:a.rs"]),
            [true, false, true, true, true]
        );
        assert!(heading_starts(&[]).is_empty());
    }
    use prmarmot_core::reader::review::{Subject, Unplaced, MAX_THREADS_PER_READER};

    fn on_line(id: &str, path: &str, line: u32) -> Hideable {
        Hideable {
            id: id.into(),
            path: path.into(),
            placement: Placement::Line {
                side: Side::New,
                line,
            },
            under_header: false,
        }
    }

    fn hidden(folds: &mut CardFolds, ids: &[&str]) {
        for id in ids {
            assert!(folds.hide(id));
        }
    }

    /// Hub 1219 A: a thread hidden by hand leaves a marker at its line;
    /// a shown one, and one only stepped to, leaves none.
    /// Review b8ef629 #7: past the cap a Hide is refused and says so (the
    /// caller keeps focus); a card set back to the mode frees its slot.
    #[test]
    fn a_hide_past_the_cap_is_refused_and_a_return_to_the_mode_frees_a_slot() {
        let mut folds = CardFolds::default();
        for n in 0..MAX_THREADS_PER_READER {
            assert!(folds.hide(&format!("t{n}")));
        }
        assert!(!folds.hide("late"), "the cap refuses a new hand-made state");
        assert!(folds.shown("late"));
        assert!(folds.hide("t0"), "a card already held may change");
        assert!(folds.toggle("t1"), "t1 hidden → collapsed");
        assert!(
            folds.toggle("t1"),
            "t1 collapsed → expanded, the mode itself"
        );
        assert!(folds.hide("late"), "t1 back at the mode freed its slot");
        assert!(!folds.shown("late"));
    }

    #[test]
    fn a_thread_hidden_by_hand_has_a_marker_and_others_have_none() {
        let threads = [on_line("a", "x.rs", 10), on_line("b", "x.rs", 20)];
        let mut folds = CardFolds::default();
        assert!(hidden_markers(&threads, &folds, &own_row).is_empty());
        hidden(&mut folds, &["a"]);
        let markers = hidden_markers(&threads, &folds, &own_row);
        assert_eq!(markers.len(), 1);
        assert_eq!((markers[0].path.as_str(), markers[0].line), ("x.rs", 10));
        assert_eq!(markers[0].ids, ["a"]);
        assert_eq!(markers[0].name(), "Show hidden thread at new line 10");
        // Chosen in Threads: shown again, so no marker.
        folds.reveal("a");
        assert!(hidden_markers(&threads, &folds, &own_row).is_empty());
        // Shown from its marker: back, no marker.
        assert!(folds.hide("a"));
        folds.show("a");
        assert!(!folds.hidden_by_hand("a"));
        assert!(hidden_markers(&threads, &folds, &own_row).is_empty());
        // No line to stand on: no marker, never a guessed one.
        let earlier = Hideable {
            placement: Placement::Earlier,
            ..on_line("c", "x.rs", 30)
        };
        assert!(folds.hide("c"));
        assert!(hidden_markers(&[earlier], &folds, &own_row).is_empty());
    }

    /// Review b8ef629 #2: Unified draws old line 10 and new line 12 of an
    /// unchanged line as one row, where the kit keeps one marker: threads
    /// hidden on both sides share it, with their count, and focus after
    /// Hide goes to that drawn marker. Split keeps a marker per side.
    #[test]
    fn hidden_threads_on_both_sides_of_one_unified_row_share_its_marker() {
        let old = Hideable {
            placement: Placement::Line {
                side: Side::Old,
                line: 10,
            },
            ..on_line("a", "x.rs", 10)
        };
        let new = on_line("b", "x.rs", 12);
        let unified = |_: &str, side: Side, line: u32| match (side, line) {
            (Side::Old, 10) => (Side::New, 12),
            other => other,
        };
        let mut folds = CardFolds::default();
        hidden(&mut folds, &["a", "b"]);
        let markers = hidden_markers(&[old.clone(), new.clone()], &folds, &unified);
        assert_eq!(markers.len(), 1, "one row, one marker, none dropped");
        assert_eq!(markers[0].ids, ["a", "b"]);
        assert_eq!((markers[0].side, markers[0].line), (Side::New, 12));
        assert_eq!(markers[0].name(), "Show 2 hidden threads at new line 12");
        assert_eq!(
            after_hide(&old, &folds, &unified),
            FocusAfter::Marker(markers[0].key())
        );
        assert_eq!(
            hidden_markers(&[old, new], &folds, &own_row).len(),
            2,
            "Split: a cell per side"
        );
    }

    /// Hub 1229 #1: the lane is kept by the first thread with a place on
    /// a line, on its own drawn row, until a hidden marker holds it; never
    /// for threads without a line.
    #[test]
    fn the_marker_lane_is_kept_by_a_thread_on_a_line() {
        let earlier = Hideable {
            placement: Placement::Earlier,
            ..on_line("e", "x.rs", 3)
        };
        let file = Hideable {
            placement: Placement::File,
            ..on_line("f", "x.rs", 4)
        };
        let unified = |_: &str, side: Side, line: u32| match (side, line) {
            (Side::Old, 10) => (Side::New, 12),
            other => other,
        };
        assert_eq!(lane_anchor(&[], &[], &unified), None);
        assert_eq!(
            lane_anchor(&[earlier.clone(), file.clone()], &[], &unified),
            None,
            "no thread on a line, no lane"
        );
        let old = Hideable {
            placement: Placement::Line {
                side: Side::Old,
                line: 10,
            },
            ..on_line("a", "y.rs", 10)
        };
        let threads = [earlier, file, old, on_line("b", "z.rs", 7)];
        assert_eq!(
            lane_anchor(&threads, &[], &unified),
            Some(("y.rs".to_owned(), Side::New, 12)),
            "the first thread on a line, at its drawn row"
        );
        let mut folds = CardFolds::default();
        hidden(&mut folds, &["b"]);
        let markers = hidden_markers(&threads, &folds, &unified);
        assert_eq!(markers.len(), 1);
        assert_eq!(
            lane_anchor(&threads, &markers, &unified),
            None,
            "a hidden marker holds it"
        );
        // Hide all draws no marker; the lane stays.
        folds.mode = Comments::Hidden;
        let markers = hidden_markers(&threads, &folds, &unified);
        assert!(markers.is_empty());
        assert!(lane_anchor(&threads, &markers, &unified).is_some());
    }

    /// Review b8ef629 #3: the header's Show goes to the first thread as
    /// our own scroll when it has a place on the code, else to its entry
    /// in Threads; neither branch is a move or loads replies.
    #[test]
    fn show_from_the_header_is_never_a_move_or_a_load() {
        let line = on_line("a", "x.rs", 10);
        let unplaced = Hideable {
            placement: Placement::Earlier,
            ..on_line("b", "x.rs", 30)
        };
        assert_eq!(show_route(Some(&line), false), ShowRoute::Stay);
        assert_eq!(show_route(Some(&line), true), ShowRoute::Code);
        assert_eq!(
            show_route(Some(&unplaced), true),
            ShowRoute::ThreadsEntry("b".into())
        );
        assert_eq!(show_route(None, true), ShowRoute::Stay);
    }

    #[test]
    fn two_hidden_threads_on_one_line_share_one_marker_with_their_count() {
        let threads = [
            on_line("a", "x.rs", 10),
            on_line("b", "x.rs", 10),
            on_line("c", "y.rs", 10),
        ];
        let mut folds = CardFolds::default();
        hidden(&mut folds, &["a", "b", "c"]);
        let markers = hidden_markers(&threads, &folds, &own_row);
        assert_eq!(markers.len(), 2, "one per line, none dropped");
        assert_eq!(markers[0].ids, ["a", "b"]);
        assert_eq!(markers[0].name(), "Show 2 hidden threads at new line 10");
        assert_eq!(markers[1].ids, ["c"]);
        assert_ne!(markers[0].key(), markers[1].key());
    }

    #[test]
    fn the_header_offers_to_show_its_hidden_threads_and_goes_to_the_first() {
        let file = Hideable {
            placement: Placement::File,
            under_header: true,
            ..on_line("f", "x.rs", 0)
        };
        let threads = [on_line("a", "x.rs", 10), file, on_line("b", "y.rs", 5)];
        let mut folds = CardFolds::default();
        assert_eq!(header_show("x.rs", &threads, &folds), None);
        hidden(&mut folds, &["a"]);
        assert_eq!(
            header_show("x.rs", &threads, &folds),
            Some(HeaderShow {
                label: "Show 1 hidden thread".into(),
                ids: vec!["a".into()],
                first: ShowAt::Code,
            })
        );
        assert_eq!(header_show("y.rs", &threads, &folds), None);
        hidden(&mut folds, &["f"]);
        let show = header_show("x.rs", &threads, &folds).unwrap();
        assert_eq!(show.label, "Show 2 hidden threads");
        assert_eq!(show.ids, ["a", "f"]);
    }

    #[test]
    fn a_hidden_thread_with_no_place_on_the_code_goes_to_threads() {
        let held = Hideable {
            placement: Placement::Unplaced(Unplaced::NotLoaded),
            ..on_line("h", "big.rs", 3)
        };
        let earlier = Hideable {
            placement: Placement::Earlier,
            ..on_line("e", "big.rs", 9)
        };
        let threads = [held, earlier];
        let mut folds = CardFolds::default();
        hidden(&mut folds, &["h", "e"]);
        assert!(hidden_markers(&threads, &folds, &own_row).is_empty());
        let show = header_show("big.rs", &threads, &folds).unwrap();
        assert_eq!(show.first, ShowAt::Threads);
        assert_eq!(show.ids, ["h", "e"]);
    }

    #[test]
    fn hide_all_shows_one_control_and_show_returns_to_the_previous_mode() {
        let threads = [on_line("a", "x.rs", 10), on_line("b", "x.rs", 20)];
        let mut folds = CardFolds::default();
        folds.set_mode(Comments::Collapsed);
        hidden(&mut folds, &["a"]);
        folds.set_mode(Comments::Hidden);
        // No gutter full of marks and no header Show: the footer's control.
        assert!(hidden_markers(&threads, &folds, &own_row).is_empty());
        assert_eq!(header_show("x.rs", &threads, &folds), None);
        assert!(!folds.shown("b"));
        folds.show_all();
        assert_eq!(folds.mode, Comments::Collapsed);
        assert!(folds.shown("b") && folds.folded("b"));
        assert!(
            folds.hidden_by_hand("a"),
            "the hand-hidden one stays hidden"
        );
        assert_eq!(hidden_markers(&threads, &folds, &own_row).len(), 1);
        // Hide all twice still returns to the mode before the first.
        folds.set_mode(Comments::Hidden);
        folds.set_mode(Comments::Hidden);
        folds.show_all();
        assert_eq!(folds.mode, Comments::Collapsed);
    }

    #[test]
    fn focus_goes_to_the_marker_on_hide_and_to_the_card_on_show() {
        let line = on_line("a", "x.rs", 10);
        let file = Hideable {
            placement: Placement::File,
            under_header: true,
            ..on_line("f", "x.rs", 0)
        };
        let mut folds = CardFolds::default();
        assert!(folds.hide("a"));
        let markers = hidden_markers(std::slice::from_ref(&line), &folds, &own_row);
        assert_eq!(
            after_hide(&line, &folds, &own_row),
            FocusAfter::Marker(markers[0].key())
        );
        assert_eq!(
            after_hide(&file, &folds, &own_row),
            FocusAfter::Header("x.rs".into())
        );
        assert_eq!(
            after_show(&["a".into(), "b".into()]),
            FocusAfter::Card("a".into())
        );
        assert_eq!(after_show(&[]), FocusAfter::Code);
        folds.set_mode(Comments::Hidden);
        assert_eq!(after_hide(&line, &folds, &own_row), FocusAfter::Code);
    }

    /// A Reload and a later page of threads keep which threads are hidden
    /// for the visit.
    #[test]
    fn hidden_threads_survive_a_reload_and_a_later_page() {
        let mut review = Review::default();
        review
            .index
            .add_page(vec![thread("a", "x.rs", 10, false)], false);
        assert!(review.folds.hide("a"));
        review
            .index
            .add_page(vec![thread("b", "x.rs", 20, false)], true);
        assert!(review.folds.hidden_by_hand("a"));
        let restarted = review.restarted();
        assert!(restarted.folds.hidden_by_hand("a"));
        assert!(
            restarted.index.threads().is_empty(),
            "nothing fetched is kept"
        );
    }

    fn thread(id: &str, path: &str, line: u32, resolved: bool) -> Thread {
        Thread {
            id: id.into(),
            path: path.into(),
            subject: Subject::Line,
            resolved,
            outdated: false,
            side: Some(Side::New),
            line: Some(line),
            start_side: None,
            start_line: None,
            original_line: Some(line),
            original_start_line: None,
            excerpt: None,
            root: Some(Comment {
                id: format!("{id}-root"),
                author: Some("mae".into()),
                created_at: None,
                body: "Does this time out?".into(),
                body_truncated: false,
                original_commit: None,
                permalink: None,
                place: None,
            }),
            latest: None,
            total_comments: Some(1),
            replies: Vec::new(),
            replies_complete: true,
            replies_cursor: None,
        }
    }

    /// R26: an Earlier versions card says so, names the line on the
    /// version it was left on, and once opened shows GitHub's excerpt of
    /// that code. A card on the current code shows no excerpt.
    #[test]
    fn an_earlier_versions_card_names_its_original_line_and_shows_its_excerpt() {
        let mut old = thread("t1", "src/a.rs", 40, false);
        old.outdated = true;
        old.line = None;
        old.excerpt = Some("@@ -38,3 +38,3 @@\n-let x = 1;".into());
        let card = |thread: &Thread, placement, expanded: bool| {
            let mut review = Review::default();
            review.add_page(Ok(page(vec![thread.clone()], None, "h")), true);
            if expanded {
                review.toggle(&thread.id);
            }
            Card::of(thread, &review, placement, None)
        };
        let shut = card(&old, Placement::Earlier, false);
        assert_eq!(shut.reason, Some(copy::ON_EARLIER_VERSION));
        let place = copy::earlier_place(Some(Side::New), None, Some(40));
        assert_eq!(shut.location, format!("src/a.rs \u{b7} {place}"));
        assert_eq!(shut.excerpt, None, "shut, it shows its first line only");
        let open = card(&old, Placement::Earlier, true);
        assert_eq!(open.excerpt, old.excerpt);
        let current = thread("t2", "src/a.rs", 3, false);
        let mut current = current;
        current.excerpt = Some("@@ -1 +1 @@".into());
        let on_line = Placement::Line {
            side: Side::New,
            line: 3,
        };
        assert_eq!(card(&current, on_line, true).excerpt, None);
    }

    /// N3: a card can always be opened to whatever its closed first line
    /// hides, and names what it opens: a thread with no replies never says
    /// "replies".
    #[test]
    fn a_single_comment_card_opens_when_its_comment_is_longer_than_a_line() {
        let line = Placement::Line {
            side: Side::New,
            line: 3,
        };
        let card = |thread: &Thread, expanded: bool| {
            let mut review = Review::default();
            review.add_page(Ok(page(vec![thread.clone()], None, "h")), true);
            if expanded {
                review.toggle(&thread.id);
            }
            let card = Card::of(thread, &review, line, None);
            card.toggle
        };
        // One line, nothing hidden: no toggle.
        let short = thread("t1", "a.rs", 3, false);
        assert_eq!(card(&short, false), None);
        // Several paragraphs: Show conversation, then Hide conversation.
        let mut long = thread("t2", "a.rs", 3, false);
        long.root.as_mut().unwrap().body = "Two things.\n\nFirst, the timeout.".into();
        assert_eq!(card(&long, false), Some(CardToggle::ShowConversation));
        assert_eq!(card(&long, true), Some(CardToggle::HideConversation));
        // A cut comment or a suggestion has more than its first line too.
        let mut cut = thread("t3", "a.rs", 3, false);
        cut.root.as_mut().unwrap().body_truncated = true;
        assert_eq!(card(&cut, false), Some(CardToggle::ShowConversation));
        let mut suggestion = thread("t4", "a.rs", 3, false);
        suggestion.root.as_mut().unwrap().body = "```suggestion\nlet x = 1;\n```".into();
        assert_eq!(card(&suggestion, false), Some(CardToggle::ShowConversation));
        // With replies the toggle names them.
        let mut replied = thread("t5", "a.rs", 3, false);
        replied.total_comments = Some(3);
        assert_eq!(card(&replied, false), Some(CardToggle::ShowReplies));
        assert_eq!(card(&replied, true), Some(CardToggle::HideReplies));
    }

    /// Hub 1198 #6: the card keeps a labelled chevron, the replies toggle
    /// with its count and the browser exit in line; Hide thread and the
    /// comments' links sit in one labelled thread menu, Hide first.
    #[test]
    fn a_card_keeps_its_exits_in_line_and_the_rest_in_its_menu() {
        assert_eq!(fold_label(false), copy::COLLAPSE_THREAD);
        assert_eq!(fold_label(true), copy::EXPAND_THREAD);
        assert_eq!(CardToggle::ShowReplies.label(3), "Show replies (3)");
        assert_eq!(CardToggle::ShowReplies.label(0), "Show replies");
        assert_eq!(CardToggle::HideReplies.label(3), "Hide replies");
        assert_eq!(copy::THREAD_MENU, "Thread actions");
        // Hub 1209 #3: announced alone, the button still says which card.
        assert_eq!(
            copy::thread_menu_name("src/a.rs, line 12"),
            "Thread actions, src/a.rs, line 12"
        );
        let links = vec![prmarmot_core::reader::comment::LinkRef {
            label: "the issue".into(),
            url: "https://example.com/issues/7".into(),
        }];
        let link = MenuEntry::Link {
            label: prmarmot_core::reader::comment::link_label(&links[0]),
            url: "https://example.com/issues/7".into(),
        };
        assert_eq!(
            thread_menu(None, &links),
            [MenuEntry::Hide, MenuEntry::Separator, link.clone()]
        );
        let url = "https://github.com/demo-labs/atlas/pull/128#discussion_r1";
        assert_eq!(
            thread_menu(Some(url), &links),
            [
                MenuEntry::Hide,
                MenuEntry::CopyLink(url.into()),
                MenuEntry::Separator,
                link
            ]
        );
        assert_eq!(thread_menu(None, &[]), [MenuEntry::Hide]);
    }

    #[test]
    fn copy_thread_link_uses_the_browser_permalink_verbatim() {
        for url in [
            "https://github.com/demo-labs/atlas/pull/128?view=all#discussion_r1",
            "https://gitlab.example.com:8443/team/atlas/-/merge_requests/12#note_10",
        ] {
            let mut thread = thread("t", "a.rs", 3, false);
            thread.root.as_mut().unwrap().permalink = Some(url.into());
            let card = Card::of(&thread, &Review::default(), Placement::File, None);
            assert_eq!(card.permalink.as_deref(), Some(url));
            assert_eq!(
                thread_menu(card.permalink.as_deref(), &[]),
                [MenuEntry::Hide, MenuEntry::CopyLink(url.into())]
            );
        }
    }

    #[test]
    fn copy_thread_link_never_falls_back_to_a_reply() {
        let mut thread = thread("t", "a.rs", 3, false);
        let mut reply = thread.root.clone().unwrap();
        reply.id = "reply".into();
        reply.permalink = Some("https://github.com/demo-labs/atlas/pull/128#discussion_r2".into());
        thread.replies.push(reply);
        for url in [None, Some("https://"), Some("file:///tmp/a.rs")] {
            thread.root.as_mut().unwrap().permalink = url.map(str::to_owned);
            let card = Card::of(&thread, &Review::default(), Placement::File, None);
            assert_eq!(card.permalink, None);
            assert_eq!(
                thread_menu(card.permalink.as_deref(), &[]),
                [MenuEntry::Hide]
            );
        }
    }

    fn page(threads: Vec<Thread>, next: Option<&str>, head: &str) -> ThreadPage {
        ThreadPage {
            threads,
            total: None,
            next: next.map(str::to_owned),
            head_oid: Some(head.into()),
            partial: false,
        }
    }

    /// N17: replies are asked for one request at a time; a second card's
    /// request waits its turn, shown as loading, instead of being dropped.
    #[test]
    fn a_second_replies_request_waits_its_turn() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(
                vec![thread("a", "x.rs", 1, false), thread("b", "x.rs", 2, false)],
                None,
                "h",
            )),
            true,
        );
        assert!(review.ask_replies("a", false), "nothing in flight: send");
        assert!(!review.ask_replies("b", true), "one in flight: wait");
        assert_eq!(review.replies.get("b"), Some(&Paging::Loading));
        // Asking again while waiting queues nothing twice.
        assert!(!review.ask_replies("b", true));
        review.add_replies(
            "a",
            Ok(ReplyPage {
                replies: Vec::new(),
                next: None,
                partial: false,
            }),
        );
        assert_eq!(review.next_waiting().as_deref(), Some("b"));
        assert_eq!(review.next_waiting(), None);
    }

    /// P14: a denial on a later page or on replies says so and offers no
    /// Try again that would be denied again.
    #[test]
    fn a_denied_later_page_or_reply_says_so_without_a_retry() {
        let denied = || {
            ReaderError::Gh(GhError::Http {
                status: 403,
                message: "Forbidden".into(),
            })
        };
        let mut later = Review::default();
        later.add_page(
            Ok(page(vec![thread("t1", "a.rs", 1, false)], Some("c"), "h")),
            true,
        );
        later.add_page(Err(denied()), false);
        assert_eq!(later.more, Some(Paging::Denied));
        later.add_replies("t1", Err(denied()));
        assert_eq!(later.replies.get("t1"), Some(&Paging::Denied));
    }

    /// N10: a refusal for size offers the browser, never a Try again that
    /// would be refused again; first page, later page and replies alike.
    #[test]
    fn a_size_refusal_offers_the_browser_not_a_retry() {
        let mut first = Review::default();
        first.add_page(Err(ReaderError::TooLarge), true);
        assert!(matches!(first.status, Status::Failed { retry: false, .. }));
        let mut later = Review::default();
        later.add_page(
            Ok(page(vec![thread("t1", "a.rs", 1, false)], Some("c"), "h")),
            true,
        );
        later.add_page(Err(ReaderError::TooLarge), false);
        assert_eq!(later.more, Some(Paging::Refused));
        later.add_replies("t1", Err(ReaderError::TooLarge));
        assert_eq!(later.replies.get("t1"), Some(&Paging::Refused));
        // Anything else is worth another try.
        later.add_page(Err(ReaderError::Gh(GhError::Timeout("x".into()))), false);
        assert_eq!(later.more, Some(Paging::Failed));
    }

    /// N8: a last page GitHub answered only in part leaves the list
    /// incomplete, so no count or "No unresolved review threads" is claimed
    /// over the gap.
    #[test]
    fn a_partial_last_page_never_completes_the_list() {
        let mut review = Review::default();
        let mut last = page(vec![thread("t1", "a.rs", 1, false)], None, "h");
        last.partial = true;
        review.add_page(Ok(last), true);
        assert!(!review.index.complete);
        let mut whole = Review::default();
        whole.add_page(
            Ok(page(vec![thread("t1", "a.rs", 1, false)], None, "h")),
            true,
        );
        assert!(whole.index.complete);
    }

    #[test]
    fn an_empty_turn_filter_keeps_coverage_and_recovery() {
        let mut review = Review::default();
        assert_eq!(
            review.list_status(true).as_deref(),
            Some(copy::LOADING_THREADS)
        );
        review.add_page(Ok(page(vec![], Some("next"), "h")), true);
        assert_eq!(
            review.list_status(true).unwrap(),
            format!("{} {}", copy::MORE_THREADS, copy::NO_YOUR_TURN_SHOWN)
        );
        assert_eq!(review.next.as_deref(), Some("next"));
        review.add_page(Ok(page(vec![], None, "h")), false);
        assert_eq!(
            review.list_status(true).as_deref(),
            Some(copy::NO_YOUR_TURN)
        );
        assert_eq!(review.list_status(false).as_deref(), Some(copy::NO_THREADS));
        review.index.note_partial();
        assert_eq!(
            review.list_status(true).unwrap(),
            format!("{} {}", copy::PARTIAL_THREADS, copy::NO_YOUR_TURN_SHOWN)
        );
        let mut capped = Review::default();
        let full = (0..MAX_THREADS_PER_READER)
            .map(|n| thread(&format!("r{n}"), "x.rs", 1, true))
            .collect();
        capped.add_page(Ok(page(full, Some("next"), "h")), true);
        assert_eq!(
            capped.list_status(true).unwrap(),
            format!(
                "{} {}",
                copy::first_threads_shown(MAX_THREADS_PER_READER),
                copy::NO_YOUR_TURN_SHOWN
            )
        );
    }

    /// Review nit: a full last page GitHub answered only in part reads
    /// as partial, not "first 100 shown"; an empty partial page never
    /// claims there are no threads.
    #[test]
    fn a_partial_last_page_says_partial() {
        let full: Vec<_> = (0..MAX_THREADS_PER_READER)
            .map(|n| thread(&format!("t{n}"), "a.rs", n as u32 + 1, false))
            .collect();
        let mut review = Review::default();
        let mut last = page(full, None, "h");
        last.partial = true;
        review.add_page(Ok(last), true);
        assert!(!review.index.capped);
        assert_eq!(
            review.coverage_text().as_deref(),
            Some(copy::PARTIAL_THREADS)
        );
        let mut empty = Review::default();
        let mut last = page(Vec::new(), None, "h");
        last.partial = true;
        empty.add_page(Ok(last), true);
        assert_eq!(
            empty.coverage_text().as_deref(),
            Some(copy::PARTIAL_THREADS)
        );
    }

    #[test]
    fn a_refused_later_page_keeps_the_loaded_threads() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(vec![thread("a", "x.rs", 1, false)], Some("c1"), "h")),
            true,
        );
        assert_eq!(review.status, Status::Loaded);
        assert_eq!(review.next.as_deref(), Some("c1"));
        review.add_page(Err(ReaderError::Gh(GhError::Timeout("t".into()))), false);
        assert_eq!(review.index.threads().len(), 1);
        assert_eq!(review.status, Status::Loaded);
        assert_eq!(review.more, Some(Paging::Failed));
        assert_eq!(review.next.as_deref(), Some("c1"));
    }

    #[test]
    fn a_refused_first_page_says_why_and_whether_it_is_a_denial() {
        let mut review = Review::default();
        review.add_page(
            Err(ReaderError::Gh(GhError::Http {
                status: 403,
                message: String::new(),
            })),
            true,
        );
        assert_eq!(
            review.status,
            Status::Failed {
                text: copy::THREADS_DENIED,
                denied: true,
                retry: false,
            }
        );
        assert_eq!(
            review.list_status(true).as_deref(),
            Some(copy::THREADS_DENIED)
        );
        assert!(review.counts().is_empty(), "unknown is not zero");
    }

    #[test]
    fn pages_from_two_heads_place_nothing() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(vec![thread("a", "x.rs", 1, false)], Some("c1"), "h1")),
            true,
        );
        review.add_page(
            Ok(page(vec![thread("b", "x.rs", 2, false)], None, "h2")),
            false,
        );
        assert_eq!(review.answered_head, None);
    }

    #[test]
    fn counts_are_exact_only_on_complete_coverage() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(
                vec![
                    thread("a", "x.rs", 1, false),
                    thread("b", "x.rs", 2, true),
                    thread("c", "y.rs", 2, false),
                ],
                Some("c1"),
                "h",
            )),
            true,
        );
        let counts = review.counts();
        assert_eq!(counts.get("x.rs"), Some(&(1, false)));
        assert_eq!(counts.get("y.rs"), Some(&(1, false)));
        // A repeated thread on the last page is not counted twice.
        review.add_page(
            Ok(page(vec![thread("a", "x.rs", 1, false)], None, "h")),
            false,
        );
        assert_eq!(review.counts().get("x.rs"), Some(&(1, true)));
    }

    /// R39: a thread left on an earlier version (no line any more) is still
    /// held, so a place saved on it finds it on resume instead of
    /// reporting it gone. The claim under test is the holding; how resume
    /// words a found thread is core's (review b8ef629).
    #[test]
    fn an_earlier_versions_thread_is_held_for_resume() {
        let mut old = thread("PRRT_old", "src/a.rs", 40, false);
        old.outdated = true;
        old.line = None;
        let mut review = Review::default();
        review.add_page(Ok(page(vec![old], None, "h")), true);
        let held = review.thread("PRRT_old").expect("held");
        assert!(held.outdated && held.line.is_none());
    }

    /// R31: opening a card is not a new baseline. A thread new since the
    /// previous Threads visit stays marked new while its card is opened and
    /// shut; only the next deliberate visit moves the cutoff. (The reader
    /// holds no handle on the board's attention state, so it cannot
    /// acknowledge a board change either; only selecting a row does.)
    #[test]
    fn opening_a_card_keeps_its_new_badge_until_the_next_visit() {
        use chrono::TimeZone;
        let cutoff = chrono::Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        let mut fresh = thread("t1", "a.rs", 3, false);
        fresh.root.as_mut().unwrap().created_at = Some(cutoff + chrono::Duration::hours(1));
        let mut review = Review::default();
        review.add_page(Ok(page(vec![fresh.clone()], None, "h")), true);
        review.prior_cutoff = Some(cutoff);
        let line = Placement::Line {
            side: Side::New,
            line: 3,
        };
        let badge = |review: &Review| Card::of(&fresh, review, line, None).activity;
        let new = badge(&review);
        assert!(new.is_some());
        review.toggle(&fresh.id);
        assert_eq!(badge(&review), new);
        review.toggle(&fresh.id);
        assert_eq!(badge(&review), new);
        assert_eq!(review.prior_cutoff, Some(cutoff));
    }

    /// R28: a later page that sorts threads ahead of the current one keeps
    /// the current thread by its ID, and stepping goes on from where that
    /// thread now is, never from its old position.
    #[test]
    fn a_new_page_keeps_the_current_thread_by_id() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(
                vec![thread("a", "a.rs", 3, false), thread("b", "b.rs", 5, false)],
                Some("c1"),
                "h",
            )),
            true,
        );
        review.current = Some("b".into());
        let manifest = |path: &str| ["a.rs", "b.rs"].iter().position(|p| *p == path);
        let place = |t: &Thread| Placement::Line {
            side: Side::New,
            line: t.line.unwrap(),
        };
        let before = items(&review, manifest, place);
        assert_eq!(step(&before, review.current.as_deref(), false), Some(0));
        review.add_page(
            Ok(page(vec![thread("a0", "a.rs", 1, false)], None, "h")),
            false,
        );
        let after = items(&review, manifest, place);
        let ids: Vec<&str> = after.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["a0", "a", "b"]);
        assert_eq!(review.current.as_deref(), Some("b"));
        assert_eq!(step(&after, review.current.as_deref(), false), Some(1));
        assert_eq!(step(&after, review.current.as_deref(), true), None);
    }

    #[test]
    fn the_list_hides_resolved_until_asked_and_steps_without_wrapping() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(
                vec![
                    thread("b", "b.rs", 5, false),
                    thread("r", "a.rs", 9, true),
                    thread("a", "a.rs", 3, false),
                ],
                None,
                "h",
            )),
            true,
        );
        let manifest = |path: &str| ["a.rs", "b.rs"].iter().position(|p| *p == path);
        let place = |t: &Thread| Placement::Line {
            side: Side::New,
            line: t.line.unwrap(),
        };
        let ids = |items: &[Item]| items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        let list = items(&review, manifest, place);
        assert_eq!(ids(&list), ["a", "b"]);
        assert_eq!(step(&list, None, true), Some(0));
        assert_eq!(step(&list, None, false), None);
        assert_eq!(step(&list, Some("b"), true), None);
        assert_eq!(step(&list, Some("b"), false), Some(0));
        review.include_resolved = true;
        assert_eq!(ids(&items(&review, manifest, place)), ["a", "r", "b"]);
    }

    #[test]
    fn read_threads_prefers_your_turn_then_the_first_unresolved() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(
                vec![thread("a", "a.rs", 1, false), thread("b", "b.rs", 1, false)],
                None,
                "h",
            )),
            true,
        );
        let manifest = |path: &str| ["a.rs", "b.rs"].iter().position(|p| *p == path);
        let place = |_: &Thread| Placement::File;
        let list = items(&review, manifest, place);
        let b_is_yours = |t: &Thread| (t.id == "b").then_some(Turn::YourTurn);
        assert_eq!(
            entry_thread(&review, &list, b_is_yours).as_deref(),
            Some("b")
        );
        assert_eq!(entry_thread(&review, &list, |_| None).as_deref(), Some("a"));
        assert_eq!(entry_thread(&Review::default(), &[], |_| None), None);
    }

    /// View inline thread opens at the thread holding the review's first
    /// inline comment; one not read names none (Read threads' entry then).
    #[test]
    fn view_inline_thread_names_the_thread_holding_the_comment() {
        let mut review = Review::default();
        let mut b = thread("b", "b.rs", 1, false);
        b.replies.push(Comment {
            id: "b-reply".into(),
            ..b.root.clone().expect("a root")
        });
        review.add_page(
            Ok(page(vec![thread("a", "a.rs", 1, false), b], None, "h")),
            true,
        );
        let manifest = |path: &str| ["a.rs", "b.rs"].iter().position(|p| *p == path);
        let list = items(&review, manifest, |_: &Thread| Placement::File);
        assert_eq!(named_thread(&review, &list, "b-root").as_deref(), Some("b"));
        assert_eq!(
            named_thread(&review, &list, "b-reply").as_deref(),
            Some("b")
        );
        assert_eq!(named_thread(&review, &list, "a-root").as_deref(), Some("a"));
        assert_eq!(named_thread(&review, &list, "elsewhere"), None);
    }

    #[test]
    fn rows_under_a_file_heading_lead_with_their_place() {
        let dir = "src/tools/rust-analyzer/crates/hir-def/src";
        let a = thread("a", &format!("{dir}/attrs.rs"), 262, false);
        let top = thread("c", "Cargo.toml", 3, false);
        // The heading names the file once; each row says where in it.
        assert_eq!(place_text(&a), "New 262");
        assert_eq!(place_text(&top), "New 3");
        // The card itself keeps the whole path.
        assert_eq!(location(&a), format!("{dir}/attrs.rs \u{b7} New 262"));
    }

    #[test]
    fn a_card_opens_only_for_a_held_thread() {
        let mut review = Review::default();
        review.add_page(
            Ok(page(vec![thread("a", "a.rs", 1, false)], None, "h")),
            true,
        );
        review.toggle("zz");
        assert!(review.expanded.is_empty());
        review.toggle("a");
        assert!(review.expanded.contains("a"));
        review.toggle("a");
        assert!(review.expanded.is_empty());
    }
}

/// The desktop's review paging and card words against core's copy for the
/// iPad (`prmarmot_core::reader::review_state`), over generated threads and
/// generated sequences of pages, replies and refusals.
#[cfg(test)]
mod review_parity {
    use chrono::{TimeZone, Utc};
    use prmarmot_core::github::diff::ReaderError;
    use prmarmot_core::github::review_threads::{ReplyPage, ThreadPage};
    use prmarmot_core::github::GhError;
    use prmarmot_core::reader::place::Side;
    use prmarmot_core::reader::review::{Comment, Subject, Thread};
    use prmarmot_core::reader::review_state as core;

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
        fn chance(&mut self) -> bool {
            self.next(2) == 0
        }
        fn line(&mut self) -> Option<u32> {
            (self.next(4) != 0).then(|| 1 + self.next(300) as u32)
        }
    }

    fn comment(rng: &mut Lcg, id: String) -> Comment {
        let bodies = [
            String::new(),
            "Looks good.".to_owned(),
            "\n\n   \nSecond line first.\nmore".to_owned(),
            "x".repeat(170),
            format!("{}é", "ü".repeat(159)),
            "**Bold** first line".to_owned(),
            "[a link](https://e.org) only".to_owned(),
            "line one  \nline two".to_owned(),
            "> quoted\n\n- item".to_owned(),
            "```\ncode\n```".to_owned(),
        ];
        Comment {
            id,
            author: rng.chance().then(|| "sam".to_owned()),
            created_at: Utc
                .timestamp_opt(1_765_000_000 + rng.next(9_999) as i64, 0)
                .single(),
            body: bodies[rng.next(bodies.len() as u64) as usize].clone(),
            body_truncated: rng.chance(),
            original_commit: None,
            permalink: None,
            place: None,
        }
    }

    fn thread(rng: &mut Lcg, id: usize) -> Thread {
        let side = match rng.next(3) {
            0 => None,
            1 => Some(Side::Old),
            _ => Some(Side::New),
        };
        let replies: Vec<Comment> = (0..rng.next(3))
            .map(|r| comment(rng, format!("c{id}-{r}")))
            .collect();
        Thread {
            id: format!("t{id:03}"),
            path: ["src/a.rs", "src/b.rs", "docs/c.md"][rng.next(3) as usize].to_owned(),
            subject: if rng.next(5) == 0 {
                Subject::File
            } else {
                Subject::Line
            },
            resolved: rng.next(3) == 0,
            outdated: rng.next(4) == 0,
            side,
            line: rng.line(),
            start_side: side,
            start_line: rng.line(),
            original_line: rng.line(),
            original_start_line: rng.line(),
            excerpt: None,
            root: rng.chance().then(|| comment(rng, format!("c{id}-root"))),
            latest: None,
            total_comments: rng.chance().then(|| rng.next(8) as usize),
            replies,
            replies_complete: rng.chance(),
            replies_cursor: rng.chance().then(|| format!("cur{id}")),
        }
    }

    #[test]
    fn card_words_agree() {
        let mut rng = Lcg(3);
        for id in 0..3_000 {
            let t = thread(&mut rng, id);
            assert_eq!(super::location(&t), core::location(&t), "{t:?}");
            assert_eq!(super::place_text(&t), core::place_text(&t), "{t:?}");
            assert_eq!(
                super::conversation_cap(&t),
                core::conversation_cap(&t),
                "{t:?}"
            );
            assert_eq!(super::more_replies(&t), core::more_replies(&t), "{t:?}");
            for c in t.root.iter().chain(t.replies.iter()) {
                assert_eq!(super::author_text(c), core::author_text(c));
                assert_eq!(super::first_line(&c.body), core::first_line(&c.body));
                let parsed = super::ParsedBody::of(c);
                let blocks = prmarmot_core::reader::comment::parse(&c.body, c.body_truncated);
                assert_eq!(
                    (parsed.first, parsed.whole),
                    prmarmot_core::reader::comment_view::first_line_of(&blocks, c.body_truncated),
                    "{c:?}"
                );
            }
        }
    }

    fn error(rng: &mut Lcg) -> ReaderError {
        match rng.next(4) {
            0 => ReaderError::TooLarge,
            1 => ReaderError::Gh(GhError::Http {
                status: 403,
                message: "Forbidden".into(),
            }),
            2 => ReaderError::Gh(GhError::Timeout("slow".into())),
            _ => ReaderError::Gh(GhError::Http {
                status: 502,
                message: "Bad gateway".into(),
            }),
        }
    }

    fn paging(p: Option<super::Paging>) -> Option<&'static str> {
        p.map(|p| match p {
            super::Paging::Loading => "loading",
            super::Paging::Failed => "failed",
            super::Paging::Refused => "refused",
            super::Paging::Denied => "denied",
        })
    }

    fn core_paging(p: Option<core::Paging>) -> Option<&'static str> {
        p.map(|p| match p {
            core::Paging::Loading => "loading",
            core::Paging::Failed => "failed",
            core::Paging::Refused => "refused",
            core::Paging::Denied => "denied",
        })
    }

    fn status(s: &super::Status) -> String {
        format!("{s:?}")
    }

    /// The Threads list's four labels are core's, one copy: the file's code
    /// (everything before its tests) names none of them in quotes.
    #[test]
    fn labels_are_cores() {
        use prmarmot_core::reader::copy;
        let source = include_str!("threads.rs");
        let code = source
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .expect("code before the tests");
        assert!(code.len() < source.len(), "the tests' marker moved");
        for label in [
            copy::LOAD_MORE_THREADS,
            copy::LOAD_MORE_REPLIES,
            copy::TRY_AGAIN,
            copy::OPEN_IN_BROWSER,
            copy::CHECK_SIGN_IN,
            copy::INCLUDE_RESOLVED,
        ] {
            let quoted = format!("\"{label}\"");
            assert!(!code.contains(&quoted), "{quoted} is a second copy");
        }
    }

    #[test]
    fn paging_agrees() {
        let mut rng = Lcg(5);
        for round in 0..400 {
            let mut desktop = super::Review::default();
            let mut ours = core::ReviewState::default();
            let resolved = rng.chance();
            desktop.include_resolved = resolved;
            ours.include_resolved = resolved;
            let mut next_id = 0;
            for step in 0..6 {
                let first = step == 0 || rng.next(5) == 0;
                if rng.next(3) == 0 {
                    // A replies page or refusal for a held thread.
                    let held: Vec<String> =
                        ours.index.threads().iter().map(|t| t.id.clone()).collect();
                    if let Some(id) = held.get(rng.next(held.len().max(1) as u64) as usize) {
                        let page = if rng.chance() {
                            Ok(ReplyPage {
                                replies: (0..rng.next(3))
                                    .map(|r| comment(&mut rng, format!("{id}-r{step}-{r}")))
                                    .collect(),
                                next: rng.chance().then(|| "more".to_owned()),
                                partial: rng.next(4) == 0,
                            })
                        } else {
                            Err(error(&mut rng))
                        };
                        desktop.add_replies(id, clone_reply(&page));
                        ours.add_replies(id, page);
                    }
                } else {
                    let page = if rng.next(4) == 0 {
                        Err(error(&mut rng))
                    } else {
                        let threads = (0..rng.next(4))
                            .map(|_| {
                                next_id += 1;
                                thread(&mut rng, round * 100 + next_id)
                            })
                            .collect();
                        Ok(ThreadPage {
                            threads,
                            total: None,
                            next: rng.chance().then(|| format!("p{step}")),
                            head_oid: Some(if rng.next(5) == 0 { "other" } else { "head" }.into()),
                            partial: rng.next(5) == 0,
                        })
                    };
                    desktop.add_page(clone_page(&page), first);
                    ours.add_page(page, first);
                }
                let at = format!("round {round} step {step}");
                assert_eq!(
                    status(&desktop.status),
                    format!("{:?}", ours.status),
                    "{at}"
                );
                assert_eq!(desktop.next, ours.next, "{at}");
                assert_eq!(desktop.answered_head, ours.answered_head, "{at}");
                assert_eq!(paging(desktop.more), core_paging(ours.more), "{at}");
                let mut d: Vec<_> = desktop
                    .replies
                    .iter()
                    .map(|(k, v)| (k.clone(), paging(Some(*v))))
                    .collect();
                let mut c: Vec<_> = ours
                    .replies
                    .iter()
                    .map(|(k, v)| (k.clone(), core_paging(Some(*v))))
                    .collect();
                d.sort();
                c.sort();
                assert_eq!(d, c, "{at}");
                assert_eq!(desktop.index.threads(), ours.index.threads(), "{at}");
                assert_eq!(desktop.index.complete, ours.index.complete, "{at}");
                assert_eq!(desktop.counts(), ours.counts(), "{at}");
                assert_eq!(desktop.coverage_text(), ours.coverage_text(), "{at}");
            }
        }
    }

    fn clone_page(page: &Result<ThreadPage, ReaderError>) -> Result<ThreadPage, ReaderError> {
        match page {
            Ok(page) => Ok(page.clone()),
            Err(error) => Err(error.clone()),
        }
    }

    fn clone_reply(page: &Result<ReplyPage, ReaderError>) -> Result<ReplyPage, ReaderError> {
        match page {
            Ok(page) => Ok(page.clone()),
            Err(error) => Err(error.clone()),
        }
    }
}
