//! My PRs and the review queue of one repository, read from the PRs an All
//! open refresh of that repository already fetched (Oliver, 2026-12-22: All
//! open left open for hours, then a switch showed rows as old as the last
//! visit and waited 6–12 s for the view's own search).
//!
//! Each page of All open is read a second time, from the same raw nodes, the
//! way the other two views read their own pages: your own PRs as in My PRs,
//! the PRs that ask for your review (All open's first request carries the
//! review queue's own requested search) and the others nobody was asked to
//! review as in the review queue. All open's turns answer is applied to
//! both. Nothing here sends a request.
//!
//! The result is for showing only: a front end shows it in place of older
//! rows and still runs the view's own refresh, which replaces it. It is
//! handed over only when All open holds every open PR of the repository
//! ([`BoardFetch::take_other_views`]); otherwise the views would miss PRs
//! that their own searches find.

use std::collections::HashSet;
use std::sync::Arc;

use super::fetch::{merge_authored, merge_review};
use super::{
    apply_turns, board_order, is_own_pr, wants_turns, BoardConfig, BoardFetch, BoardRow, Mode,
    Turns,
};
use crate::github::query::{RawPr, MAX_ALL_OPEN_REQUESTED};

/// The two views as All open's pages so far read them.
#[derive(Debug, Clone, Default)]
pub(crate) struct DerivedViews {
    authored: Vec<BoardRow>,
    review: Vec<BoardRow>,
    turns: TurnsSettled,
}

/// Whether All open's turns request answered every row of the two views
/// that their own refresh would have asked about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum TurnsSettled {
    /// Not asked yet, or a page came in since, or the request failed.
    #[default]
    No,
    /// Asked and answered for every row that wants it.
    Yes,
    /// Some row the view would ask about was left out of All open's request
    /// (its [`crate::github::query::MAX_TURN_IDS`] bound fell elsewhere).
    Partly,
}

/// My PRs and the review queue of the repository an All open refresh
/// covered, in each view's own order, with its own categories, Notes and
/// stacks. Their sync time is All open's.
#[derive(Debug, Clone)]
pub struct OtherViews {
    pub authored: Vec<BoardRow>,
    pub review: Vec<BoardRow>,
}

impl DerivedViews {
    /// Read one page of All open: `requested` holds the ids its first
    /// request found asking for your review (teams included).
    pub(super) fn add_page(
        &mut self,
        prs: &[RawPr],
        requested: &[String],
        repo: &str,
        me: &str,
        cfg: &BoardConfig,
    ) {
        let asked: HashSet<&str> = requested.iter().map(String::as_str).collect();
        let own: Vec<RawPr> = prs.iter().filter(|pr| is_own_pr(pr, me)).cloned().collect();
        let (requested_prs, available_prs): (Vec<RawPr>, Vec<RawPr>) = prs
            .iter()
            .filter(|pr| !is_own_pr(pr, me))
            .cloned()
            .partition(|pr| pr.id.as_deref().is_some_and(|id| asked.contains(id)));
        merge_authored(&mut self.authored, &own, repo, me, cfg);
        merge_review(
            &mut self.review,
            &requested_prs,
            &available_prs,
            repo,
            me,
            cfg,
        );
        self.turns = TurnsSettled::No;
    }

    /// All open's turns request was answered: `asked` are the ids it sent
    /// and `answers` what came back. A row that either view would ask about
    /// and All open did not leaves the views unsettled.
    pub(super) fn settle_turns(
        &mut self,
        asked: &[String],
        answers: &[(String, Turns)],
        me: &str,
        cfg: &BoardConfig,
    ) {
        let asked: HashSet<&str> = asked.iter().map(String::as_str).collect();
        let covered = |rows: &[BoardRow], mode: Mode| {
            rows.iter()
                .filter(|row| wants_turns(row, mode, me))
                .all(|row| asked.contains(row.id.as_str()))
        };
        if !covered(&self.authored, Mode::Authored) || !covered(&self.review, Mode::Review) {
            self.turns = TurnsSettled::Partly;
            return;
        }
        for (rows, mode) in [
            (&mut self.authored, Mode::Authored),
            (&mut self.review, Mode::Review),
        ] {
            // Only the rows the view's own refresh asks about: All open also
            // asks about other people's threads, which the review queue
            // leaves on the plain rule.
            for (id, turns) in answers {
                if let Some(row) = rows
                    .iter_mut()
                    .find(|row| &row.id == id && wants_turns(row, mode, me))
                {
                    apply_turns(row, turns.clone(), mode, me, cfg);
                }
            }
            rows.sort_by(board_order(mode, false));
        }
        self.turns = TurnsSettled::Yes;
    }
}

impl BoardFetch {
    /// My PRs and the review queue read from this All open refresh, when it
    /// is one of a whole repository: every page in, as many rows as GitHub
    /// counted, no PR the token could not read, the requested search below
    /// its bound, no label or author chip sent to GitHub, and the turns of
    /// every row the views would ask about answered. `None` otherwise, and
    /// for every other view. Taking them leaves none behind, so they are
    /// handed over once.
    pub fn take_other_views(&mut self) -> Option<OtherViews> {
        let views = self.pagination.derived.take()?;
        let whole = !self.pagination.authored.has_next
            && !self.truncated
            && self.total == Some(self.rows.len() as u64)
            && self.pagination.requested_ids.len() < MAX_ALL_OPEN_REQUESTED
            && self.access.pull_requests == 0
            && views.turns == TurnsSettled::Yes;
        whole.then(|| {
            let views = Arc::unwrap_or_clone(views);
            OtherViews {
                authored: views.authored,
                review: views.review,
            }
        })
    }
}

/// Apply All open's turns answer to the views it carries, if any.
pub(super) fn settle_derived_turns(
    fetched: &mut BoardFetch,
    asked: &[String],
    answers: &[(String, Turns)],
    me: &str,
    cfg: &BoardConfig,
) {
    if let Some(views) = fetched.pagination.derived.as_mut() {
        Arc::make_mut(views).settle_turns(asked, answers, me, cfg);
    }
}

#[cfg(test)]
mod tests;
