//! Review threads in the iPad's reader (hub 1517 (c2)): pages and replies
//! read through the reader transport, each thread placed on a verified
//! line of the code this session holds, ordered for stepping and put in
//! core's words (`prmarmot_core::reader::review_state`, `review`).

use std::sync::Arc;

use chrono::{DateTime, Utc};
use prmarmot_core::github::diff::ReaderError;
use prmarmot_core::github::review_threads;
use prmarmot_core::reader::admission::MAX_REVIEW_RESPONSE_BYTES;
use prmarmot_core::reader::comment_view;
use prmarmot_core::reader::copy;
use prmarmot_core::reader::lines;
use prmarmot_core::reader::place::Side;
use prmarmot_core::reader::review::{self, Comment, FileShown, Placement, Thread};
use prmarmot_core::reader::review_state::{self, Paging, Recover, ReviewState, Status};

use super::{ReaderCancel, ReaderSession, State};
use crate::error::FfiError;
use crate::places::ReadingSide;

/// The session's review threads, and which load they belong to: a result
/// from before a restart is dropped.
#[derive(Debug, Default)]
pub(super) struct Review {
    state: ReviewState,
    generation: u64,
    /// Whether a first page was ever asked for.
    started: bool,
}

/// A hidden thread marker's short and spoken names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderHiddenMarker {
    pub name: String,
    pub accessible_name: String,
}

#[uniffi::export]
pub fn reader_hidden_marker(
    count: u32,
    side: ReadingSide,
    line: u32,
    path: String,
) -> ReaderHiddenMarker {
    let side = match side {
        ReadingSide::Old => Side::Old,
        ReadingSide::New => Side::New,
    };
    ReaderHiddenMarker {
        name: copy::hidden_marker_name(count as usize, side, line),
        accessible_name: copy::hidden_marker_accessible_name(count as usize, side, line, &path),
    }
}

#[uniffi::export]
pub fn reader_show_hidden_threads(count: u32) -> String {
    copy::show_hidden_threads(count as usize)
}

/// What a threads or replies load came to. Read [`ReaderSession::threads`]
/// after `Done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderThreadsLoad {
    Done,
    /// Cancelled, or a newer load started: nothing changed.
    Skipped,
    /// No later page or no more replies to ask for.
    Nothing,
}

/// The first page's state.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderThreadsStatus {
    /// Not asked for yet.
    NotLoaded,
    Loading,
    Loaded,
    /// `sentence` under the list; `recover` offers the way on.
    Failed {
        sentence: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderRecoverAction {
    TryAgain,
    CheckSignIn,
    OpenInBrowser,
}

/// A labelled control and whether it can be pressed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderAction {
    pub label: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderRecover {
    pub label: String,
    pub action: ReaderRecoverAction,
}

/// Where a thread's card goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderPlacement {
    /// Below this line of the code.
    Line { side: ReadingSide, line: u32 },
    /// Below its file's header.
    File,
    /// Under Earlier versions.
    Earlier,
    /// Listed in Threads with its reason, never on a guessed line.
    Unplaced,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderComment {
    pub id: String,
    /// The login, or "Author unavailable".
    pub author: String,
    pub created_at_epoch: Option<i64>,
    /// Markdown, cut under the reader's per-comment bound.
    pub body: String,
    /// "Only part of this comment is shown." applies.
    pub body_truncated: bool,
    /// The first non-blank line of the comment's text without markup, at
    /// most 160 characters, for a compact card.
    pub first_line: String,
    /// The first line says it all (one plain one-line paragraph, no link,
    /// nothing cut): a closed card need not offer to open.
    pub whole: bool,
    pub permalink: Option<String>,
}

/// One thread as the list and its card show it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderThread {
    pub id: String,
    pub path: String,
    /// "src/a.rs · New 12–14", or the original place for Earlier versions.
    pub location: String,
    /// Its place under its file's heading: "New 86", "File".
    pub place: String,
    pub placement: ReaderPlacement,
    /// Its card sits under its file's header in the code.
    pub under_header: bool,
    /// Why it is not on its line, when it is not.
    pub reason: Option<String>,
    pub resolved: bool,
    pub outdated: bool,
    /// "Resolved" or "Unresolved".
    pub status: String,
    /// Whose turn it is, when the viewer is known.
    pub turn: Option<String>,
    /// New since the previous Threads visit, on evidence only.
    pub newness: Option<String>,
    pub activity: Option<String>,
    pub root: Option<ReaderComment>,
    /// Replies loaded so far, oldest first.
    pub replies: Vec<ReaderComment>,
    /// "Showing 50 comments." when the conversation is capped.
    pub conversation_cap: Option<String>,
    /// Load more replies, while worth offering.
    pub more_replies: Option<ReaderAction>,
    /// The hunk GitHub kept with the root comment, for an unplaced card.
    pub excerpt: Option<String>,
}

/// Unresolved threads in one file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderThreadCount {
    pub path: String,
    pub count: u32,
    pub exact: bool,
    /// "3 unresolved", or with a "+" when more may exist.
    pub label: String,
}

/// The Threads list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderThreads {
    pub status: ReaderThreadsStatus,
    /// The sentence under the list's heading, if any.
    pub coverage: Option<String>,
    pub recover: Option<ReaderRecover>,
    /// More threads, while a later page is on offer.
    pub more: Option<ReaderAction>,
    /// Shown threads in stepping order: path order, then line; unplaced
    /// after placed; Earlier versions last.
    pub items: Vec<ReaderThread>,
    /// Unresolved per file, in list order; empty until the first page.
    pub counts: Vec<ReaderThreadCount>,
    /// The Threads-visit cutoff to save when this visit counts as one:
    /// set only from a complete snapshot.
    pub cutoff_epoch: Option<i64>,
}

fn epoch(at: Option<DateTime<Utc>>) -> Option<i64> {
    at.map(|at| at.timestamp())
}

fn side(side: Side) -> ReadingSide {
    match side {
        Side::Old => ReadingSide::Old,
        Side::New => ReadingSide::New,
    }
}

fn comment(c: &Comment) -> ReaderComment {
    let blocks = prmarmot_core::reader::comment::parse(&c.body, c.body_truncated);
    let (first_line, whole) = comment_view::first_line_of(&blocks, c.body_truncated);
    ReaderComment {
        id: c.id.clone(),
        author: review_state::author_text(c),
        created_at_epoch: epoch(c.created_at),
        body: c.body.clone(),
        body_truncated: c.body_truncated,
        first_line,
        whole,
        permalink: c.permalink.clone(),
    }
}

fn action((label, enabled): (&str, bool)) -> ReaderAction {
    ReaderAction {
        label: label.into(),
        enabled,
    }
}

/// Where `thread` goes in the code this session holds.
fn placement_of(state: &State, thread: &Thread) -> Placement {
    let entry = state.entries.iter().find(|e| e.path == thread.path);
    let shown = state.shown.get(&thread.path);
    review::placement(
        thread,
        &state.pull.head_oid,
        state.review.state.answered_head.as_deref(),
        FileShown::of(entry),
        |side, line| shown.is_some_and(|s| lines::has_line(&s.rows, side, line)),
    )
}

fn placement_enum(placement: Placement) -> ReaderPlacement {
    match placement {
        Placement::Line { side: s, line } => ReaderPlacement::Line {
            side: side(s),
            line,
        },
        Placement::File => ReaderPlacement::File,
        Placement::Earlier => ReaderPlacement::Earlier,
        Placement::Unplaced(_) => ReaderPlacement::Unplaced,
    }
}

/// Where `thread`'s card goes in the code this session holds.
pub(super) fn placement_record(state: &State, thread: &Thread) -> ReaderPlacement {
    placement_enum(placement_of(state, thread))
}

impl Review {
    pub(super) fn state(&self) -> &ReviewState {
        &self.state
    }
}

fn snapshot(state: &State, me: Option<&str>, cutoff: Option<DateTime<Utc>>) -> ReaderThreads {
    let review = &state.review.state;
    let threads = review.index.threads();
    let placements: Vec<Placement> = threads.iter().map(|t| placement_of(state, t)).collect();
    let listed = |path: &str| state.entries.iter().any(|e| e.path == path);
    let manifest = |path: &str| state.entries.iter().position(|e| e.path == path);
    let placed = |t: &Thread| {
        threads
            .iter()
            .position(|o| o.id == t.id)
            .is_some_and(|ix| matches!(placements[ix], Placement::Line { .. } | Placement::File))
    };
    let items = review::thread_order(threads, manifest, placed)
        .into_iter()
        .filter(|&ix| review.shows(&threads[ix]))
        .map(|ix| {
            let thread = &threads[ix];
            let placement = placements[ix];
            ReaderThread {
                id: thread.id.clone(),
                path: thread.path.clone(),
                location: review_state::location(thread),
                place: review_state::place_text(thread),
                placement: placement_enum(placement),
                under_header: review::under_header(placement, listed(&thread.path)),
                reason: review_state::reason(placement).map(str::to_owned),
                resolved: thread.resolved,
                outdated: thread.outdated,
                status: if thread.resolved {
                    copy::RESOLVED
                } else {
                    copy::UNRESOLVED
                }
                .into(),
                turn: me
                    .and_then(|me| review::turn(thread, me, state.pull.author.as_deref()))
                    .map(|t| t.text().to_owned()),
                newness: review::newness(thread, cutoff).map(|n| n.text().to_owned()),
                activity: review::activity(thread, cutoff).map(|a| a.text().to_owned()),
                root: thread.root.as_ref().map(comment),
                replies: thread.replies.iter().map(comment).collect(),
                conversation_cap: review_state::conversation_cap(thread),
                more_replies: review_state::more_replies(thread).then(|| {
                    action(review_state::replies_action(
                        review.replies.get(&thread.id).copied(),
                    ))
                }),
                excerpt: thread.excerpt.clone(),
            }
        })
        .collect();
    let counted = review.counts();
    let counts = state
        .entries
        .iter()
        .filter_map(|e| {
            let &(count, exact) = counted.get(&e.path)?;
            Some(ReaderThreadCount {
                path: e.path.clone(),
                count: count as u32,
                exact,
                label: review::unresolved_label(count, exact),
            })
        })
        .collect();
    let status = if !state.review.started {
        ReaderThreadsStatus::NotLoaded
    } else {
        match &review.status {
            Status::Loading => ReaderThreadsStatus::Loading,
            Status::Loaded => ReaderThreadsStatus::Loaded,
            Status::Failed { text, .. } => ReaderThreadsStatus::Failed {
                sentence: (*text).into(),
            },
        }
    };
    ReaderThreads {
        status,
        coverage: if state.review.started {
            review.coverage_text()
        } else {
            None
        },
        recover: review.recover().map(|(label, how)| ReaderRecover {
            label: label.into(),
            action: match how {
                Recover::Retry => ReaderRecoverAction::TryAgain,
                Recover::SignIn => ReaderRecoverAction::CheckSignIn,
                Recover::Browser => ReaderRecoverAction::OpenInBrowser,
            },
        }),
        more: review.more_action().map(action),
        items,
        counts,
        cutoff_epoch: epoch(review::snapshot_cutoff(threads, review.index.complete)),
    }
}

fn cutoff_of(epoch: Option<i64>) -> Option<DateTime<Utc>> {
    epoch.and_then(|e| DateTime::from_timestamp(e, 0))
}

#[uniffi::export]
impl ReaderSession {
    /// Read review threads: the first page (`more` false; the list starts
    /// over), or the next one (`more` true). One request; read
    /// [`Self::threads`] after `Done`.
    pub async fn load_threads(
        &self,
        more: bool,
        cancel: Arc<ReaderCancel>,
    ) -> Result<ReaderThreadsLoad, FfiError> {
        let (repo, number, after, generation) = {
            let mut state = self.lock();
            let review = &mut state.review;
            let after = if more {
                let Some(next) = review.state.next.clone() else {
                    return Ok(ReaderThreadsLoad::Nothing);
                };
                review.state.more = Some(Paging::Loading);
                Some(next)
            } else {
                review.state = ReviewState {
                    include_resolved: review.state.include_resolved,
                    ..ReviewState::default()
                };
                review.generation += 1;
                review.started = true;
                None
            };
            let generation = review.generation;
            (
                state.pull.repo.clone(),
                state.pull.number,
                after,
                generation,
            )
        };
        let cancelled = cancel.checker();
        let page = self
            .client
            .run_raw(move |provider| {
                if cancelled() {
                    return Err(ReaderError::Cancelled);
                }
                let graphql = |query: &str, vars: &[(&str, &str)]| {
                    provider.reader_graphql(query, vars, MAX_REVIEW_RESPONSE_BYTES)
                };
                review_threads::fetch_threads(&graphql, &repo, number, after.as_deref())
            })
            .await?;
        let mut state = self.lock();
        let review = &mut state.review;
        if review.generation != generation || matches!(page, Err(ReaderError::Cancelled)) {
            if review.generation == generation && more {
                review.state.more = None;
            }
            return Ok(ReaderThreadsLoad::Skipped);
        }
        review.state.add_page(page, !more);
        Ok(ReaderThreadsLoad::Done)
    }

    /// Read the next replies of one thread.
    pub async fn load_replies(
        &self,
        thread_id: String,
        cancel: Arc<ReaderCancel>,
    ) -> Result<ReaderThreadsLoad, FfiError> {
        let (cursor, generation) = {
            let mut state = self.lock();
            let review = &mut state.review;
            let Some(cursor) = review
                .state
                .thread(&thread_id)
                .filter(|t| review_state::more_replies(t))
                .and_then(|t| t.replies_cursor.clone())
            else {
                return Ok(ReaderThreadsLoad::Nothing);
            };
            review
                .state
                .replies
                .insert(thread_id.clone(), Paging::Loading);
            (cursor, review.generation)
        };
        let cancelled = cancel.checker();
        let id = thread_id.clone();
        let page = self
            .client
            .run_raw(move |provider| {
                if cancelled() {
                    return Err(ReaderError::Cancelled);
                }
                let graphql = |query: &str, vars: &[(&str, &str)]| {
                    provider.reader_graphql(query, vars, MAX_REVIEW_RESPONSE_BYTES)
                };
                review_threads::fetch_replies(&graphql, &id, &cursor)
            })
            .await?;
        let mut state = self.lock();
        let review = &mut state.review;
        if review.generation != generation {
            return Ok(ReaderThreadsLoad::Skipped);
        }
        if matches!(page, Err(ReaderError::Cancelled)) {
            review.state.replies.remove(&thread_id);
            return Ok(ReaderThreadsLoad::Skipped);
        }
        review.state.add_replies(&thread_id, page);
        Ok(ReaderThreadsLoad::Done)
    }

    /// The Threads list as it stands. `include_resolved`: the setting;
    /// `me`: the viewer's login, for whose turn it is; `prior_cutoff_epoch`:
    /// the reading place's saved Threads-visit cutoff, for what is new.
    pub fn threads(
        &self,
        include_resolved: bool,
        me: Option<String>,
        prior_cutoff_epoch: Option<i64>,
    ) -> ReaderThreads {
        let mut state = self.lock();
        state.review.state.include_resolved = include_resolved;
        snapshot(&state, me.as_deref(), cutoff_of(prior_cutoff_epoch))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::reader::tests::{answer, Script};
    use crate::reader_session::tests::{opened, pull, DIFF};
    use futures::executor::block_on;

    #[allow(clippy::too_many_arguments)]
    fn node(
        id: &str,
        path: &str,
        subject: &str,
        side: &str,
        line: Option<u32>,
        resolved: bool,
        outdated: bool,
        replies_after: Option<&str>,
    ) -> String {
        let line = line.map_or("null".to_owned(), |l| l.to_string());
        let (total, cursor) = match replies_after {
            Some(c) => (3, format!(r#""{c}""#)),
            None => (1, "null".to_owned()),
        };
        format!(
            r#"{{"id":"{id}","isResolved":{resolved},"isOutdated":{outdated},"path":"{path}",
            "subjectType":"{subject}","diffSide":"{side}","line":{line},"startDiffSide":null,
            "startLine":null,"originalLine":{line},"originalStartLine":null,
            "root":{{"totalCount":{total},"pageInfo":{{"endCursor":{cursor}}},"nodes":[{{
              "id":"{id}-c","author":{{"login":"mae"}},"createdAt":"2026-12-08T10:00:00Z",
              "body":"\n Does this time out?\nSecond.","url":"https://github.com/o/r/pull/5#discussion_r1"}}]}},
            "latest":{{"nodes":[{{"author":{{"login":"mae"}},"createdAt":"2026-12-08T10:00:00Z"}}]}}}}"#
        )
    }

    fn page(head: &str, nodes: &[String], next: Option<&str>) -> Vec<u8> {
        let info = match next {
            Some(c) => format!(r#"{{"hasNextPage":true,"endCursor":"{c}"}}"#),
            None => r#"{"hasNextPage":false,"endCursor":null}"#.to_owned(),
        };
        format!(
            r#"{{"data":{{"repository":{{"pullRequest":{{"headRefOid":"{head}","reviewThreads":{{"totalCount":{},"pageInfo":{info},"nodes":[{}]}}}}}}}}}}"#,
            nodes.len(),
            nodes.join(",")
        )
        .into_bytes()
    }

    pub(in crate::reader_session) fn first_page() -> Vec<u8> {
        page(
            "bbbbbbb2",
            &[
                node(
                    "T1",
                    "src/turns.rs",
                    "LINE",
                    "RIGHT",
                    Some(2),
                    false,
                    false,
                    Some("C1"),
                ),
                node(
                    "T2",
                    "src/turns.rs",
                    "LINE",
                    "LEFT",
                    Some(1),
                    false,
                    false,
                    None,
                ),
                node(
                    "T3",
                    "src/turns.rs",
                    "LINE",
                    "RIGHT",
                    Some(9),
                    false,
                    false,
                    None,
                ),
                node(
                    "T4",
                    "Cargo.lock",
                    "LINE",
                    "RIGHT",
                    Some(1),
                    false,
                    false,
                    None,
                ),
                node("T5", "docs/a.md", "FILE", "RIGHT", None, true, false, None),
                node(
                    "T6",
                    "docs/a.md",
                    "LINE",
                    "LEFT",
                    Some(4),
                    false,
                    true,
                    None,
                ),
            ],
            Some("P2"),
        )
    }

    fn session() -> (Arc<Script>, Arc<ReaderSession>) {
        let script = Script::new(vec![
            answer(200, pull(3).as_bytes(), false),
            answer(200, DIFF.as_bytes(), false),
        ]);
        let s = opened(&script);
        (script, s)
    }

    fn load(s: &ReaderSession, more: bool) -> ReaderThreadsLoad {
        block_on(s.load_threads(more, Arc::new(ReaderCancel::new()))).unwrap()
    }

    #[test]
    fn threads_are_placed_on_verified_lines_and_ordered_for_stepping() {
        let (script, s) = session();
        assert_eq!(
            s.threads(false, None, None).status,
            ReaderThreadsStatus::NotLoaded
        );
        script
            .answers
            .lock()
            .unwrap()
            .push(answer(200, &first_page(), false));
        assert_eq!(load(&s, false), ReaderThreadsLoad::Done);

        let list = s.threads(false, Some("sam".into()), None);
        assert_eq!(list.status, ReaderThreadsStatus::Loaded);
        let ids: Vec<_> = list.items.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["T2", "T1", "T4", "T3", "T6"],
            "placed, unplaced, earlier"
        );
        let by = |id: &str| list.items.iter().find(|t| t.id == id).unwrap().clone();
        assert_eq!(
            by("T1").placement,
            ReaderPlacement::Line {
                side: ReadingSide::New,
                line: 2
            }
        );
        // An unchanged line is on the old side too (the kit's has_line).
        assert_eq!(
            by("T2").placement,
            ReaderPlacement::Line {
                side: ReadingSide::Old,
                line: 1
            }
        );
        assert_eq!(by("T3").placement, ReaderPlacement::Unplaced);
        assert_eq!(
            by("T3").reason.as_deref(),
            Some("This line isn\u{2019}t in these changes.")
        );
        let held = by("T4");
        assert!(
            held.under_header,
            "a held file's thread sits under its header"
        );
        assert_eq!(by("T6").placement, ReaderPlacement::Earlier);
        assert_eq!(by("T1").status, "Unresolved");
        let root = by("T1").root.unwrap();
        assert_eq!(root.author, "mae");
        // From the text without markup, as the desktop's card reads it.
        assert_eq!(root.first_line, "Does this time out?");
        assert!(!root.whole, "two lines");
        assert_eq!(root.created_at_epoch, Some(1_796_724_000));
        assert_eq!(
            by("T1").more_replies,
            Some(ReaderAction {
                label: "Load more replies".into(),
                enabled: true
            })
        );
        assert_eq!(
            list.coverage.as_deref(),
            Some("More threads are available.")
        );
        assert_eq!(
            list.more,
            Some(ReaderAction {
                label: "Load more threads".into(),
                enabled: true
            })
        );
        let counts: Vec<_> = list
            .counts
            .iter()
            .map(|c| (c.path.as_str(), c.count, c.label.clone()))
            .collect();
        assert_eq!(
            counts,
            [
                ("Cargo.lock", 1, review::unresolved_label(1, false)),
                ("docs/a.md", 1, review::unresolved_label(1, false)),
                ("src/turns.rs", 3, review::unresolved_label(3, false)),
            ]
        );
        // Include resolved shows the resolved file thread too.
        assert_eq!(s.threads(true, None, None).items.len(), 6);
        {
            let seen = script.seen.lock().unwrap();
            assert_eq!(seen.last().unwrap().method, "POST");
        }

        // Replies, then a later page from another head: nothing is placed.
        script.answers.lock().unwrap().push(answer(
            200,
            br#"{"data":{"node":{"comments":{"nodes":[{"id":"R2","author":{"login":"sam"},"createdAt":"2026-12-08T11:00:00Z","body":"No.","url":"https://github.com/o/r/pull/5#discussion_r2"}],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}"#,
            false,
        ));
        assert_eq!(
            block_on(s.load_replies("T1".into(), Arc::new(ReaderCancel::new()))).unwrap(),
            ReaderThreadsLoad::Done
        );
        let t1 = s.threads(false, None, None);
        let t1 = t1.items.iter().find(|t| t.id == "T1").unwrap();
        assert_eq!(t1.replies.len(), 1);
        assert_eq!(t1.replies[0].author, "sam");

        script.answers.lock().unwrap().push(answer(
            200,
            &page(
                "cccccc3",
                &[node(
                    "T7",
                    "src/turns.rs",
                    "LINE",
                    "RIGHT",
                    Some(2),
                    false,
                    false,
                    None,
                )],
                None,
            ),
            false,
        ));
        assert_eq!(load(&s, true), ReaderThreadsLoad::Done);
        let list = s.threads(false, None, None);
        assert_eq!(list.items.len(), 6);
        assert!(list.items.iter().all(|t| matches!(
            t.placement,
            ReaderPlacement::Unplaced | ReaderPlacement::Earlier
        )));
        assert_eq!(list.more, None);
        assert_eq!(load(&s, true), ReaderThreadsLoad::Nothing);
    }

    #[test]
    fn a_denied_first_page_offers_check_sign_in() {
        let (script, s) = session();
        script.answers.lock().unwrap().push(answer(
            200,
            br#"{"data":{"repository":null},"errors":[{"type":"FORBIDDEN","path":["repository"],"message":"Resource not accessible by personal access token"}]}"#,
            false,
        ));
        assert_eq!(load(&s, false), ReaderThreadsLoad::Done);
        let list = s.threads(false, None, None);
        assert_eq!(
            list.status,
            ReaderThreadsStatus::Failed {
                sentence: "This sign-in can\u{2019}t read review threads.".into()
            }
        );
        assert_eq!(
            list.recover,
            Some(ReaderRecover {
                label: "Check sign-in".into(),
                action: ReaderRecoverAction::CheckSignIn
            })
        );
        assert!(list.counts.is_empty(), "unknown, not zero");

        let cancel = Arc::new(ReaderCancel::new());
        cancel.cancel();
        let before = script.seen.lock().unwrap().len();
        assert_eq!(
            block_on(s.load_threads(false, cancel)).unwrap(),
            ReaderThreadsLoad::Skipped
        );
        assert_eq!(script.seen.lock().unwrap().len(), before, "nothing sent");
    }
}
