//! What each column of the board says about one row.
//!
//! This used to live in the desktop's `src/table.rs`, on the reasoning that
//! severity is a presentation concern. With two front ends that reasoning
//! inverts: if the iPad decides for itself which blocker is the exceptional
//! one, or which glyph a dismissed review gets, the two products disagree
//! about the same pull request and a user finds the difference before a test
//! does. So the *decisions* live here — tone, order, glyph, wording — and each
//! front end only maps a [`Tone`] to its own colours and draws the strings.
//!
//! Everything here is a pure function of a [`BoardRow`]: no clock, no theme,
//! no widths. Eliding a long cell is still the front end's job, which is why
//! the primary phrase and the context facts are returned separately — the
//! caller shortens the tail and never the phrase that carries the exception.

use crate::board::strip_note_glyphs;
use crate::board::{
    Blocker, BoardRow, Category, Ci, ReviewState, ReviewVerdict, StackInfo, CANNOT_REBASE_NOTE,
};
use crate::provider::RequestNoun;

/// How alarming a cell is. Each front end maps this to its own palette; the
/// decision about which is which is made here so both make it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Exceptional blocker — merge conflict / CI failure / changes requested.
    /// It should interrupt the scan.
    Danger,
    /// Routine action needed — reviewers to assign, comments to resolve, a
    /// review still owed. Visible but peripheral, so a column of them never
    /// forms a wall of alarm.
    Warning,
    /// Merged-path good news — approved, or awaiting review after approval.
    Success,
    /// Completed but neutral — you already reviewed, nothing outstanding on
    /// you.
    Routine,
    /// Draft or inactive: no dot, dim text.
    Muted,
}

/// A Note cell decomposed for exception-first rendering: one emphasised
/// `primary` phrase, an optional inline `remedy`, and muted `context` facts so
/// no blocker disappears into the tooltip alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotePresentation {
    pub tone: Tone,
    pub primary: String,
    pub remedy: Option<String>,
    pub context: Vec<String>,
    /// The full, glyph-stripped canonical note — always the hover text.
    pub tooltip: String,
}

/// Presentation priority — deliberately different from the canonical note
/// order: the most operationally urgent blocker is shown first and coloured.
fn blocker_rank(blocker: &Blocker) -> u8 {
    match blocker {
        Blocker::MergeConflict => 0,
        Blocker::CannotRebase => 1,
        Blocker::CiFailing => 2,
        Blocker::ChangesRequested => 3,
        Blocker::UnresolvedComments(_) => 4,
        Blocker::NoReviewers { .. } => 5,
    }
}

/// Merge conflict / a branch that can't be rebased / CI failure /
/// changes-requested interrupt the scan (danger); unresolved comments and
/// missing reviewers are routine follow-up (warning).
fn is_exceptional(blocker: &Blocker) -> bool {
    matches!(
        blocker,
        Blocker::MergeConflict
            | Blocker::CannotRebase
            | Blocker::CiFailing
            | Blocker::ChangesRequested
    )
}

/// The blocker as the emphasised primary phrase (+ optional muted remedy).
fn blocker_primary(blocker: &Blocker, row: &BoardRow) -> (String, Option<String>) {
    let unresolved_capped = row.unresolved_capped;
    match blocker {
        Blocker::MergeConflict => ("merge conflict".into(), Some("rebase".into())),
        Blocker::CannotRebase => (CANNOT_REBASE_NOTE.into(), Some("rebase locally".into())),
        // The failing checks' names take the muted remedy slot: what to look at.
        Blocker::CiFailing => ("CI failing".into(), crate::board::failed_checks_text(row)),
        Blocker::ChangesRequested => (crate::board::changes_requested_text(row), None),
        Blocker::UnresolvedComments(n) if unresolved_capped => {
            (format!("resolve {n}+ comments"), None)
        }
        Blocker::UnresolvedComments(n) => (
            format!("resolve {n} comment{}", if *n == 1 { "" } else { "s" }),
            None,
        ),
        Blocker::NoReviewers { suggested } => {
            if suggested.is_empty() {
                ("assign reviewers".into(), None)
            } else {
                (format!("assign {}", suggested.join(" + ")), None)
            }
        }
    }
}

/// The blocker as a compact muted context fact (shown when a higher-priority
/// blocker is the primary), so it stays visible on the row, not only on hover.
fn blocker_context(blocker: &Blocker, unresolved_capped: bool) -> String {
    match blocker {
        Blocker::MergeConflict => "merge conflict".into(),
        Blocker::CannotRebase => CANNOT_REBASE_NOTE.into(),
        Blocker::CiFailing => "CI failing".into(),
        Blocker::ChangesRequested => "changes requested".into(),
        Blocker::UnresolvedComments(n) => unresolved_fact(*n, unresolved_capped),
        Blocker::NoReviewers { .. } => "reviewers missing".into(),
    }
}

/// "2 unresolved": open review threads as a short fact, the Note's context
/// word and what a front end with no column for the count says instead.
pub fn unresolved_label(count: usize) -> String {
    unresolved_fact(count, false)
}

/// [`unresolved_label`] for a count that may be low: "5+ unresolved" when
/// the PR has more review threads than the newest 100 that were read.
pub fn unresolved_fact(count: usize, capped: bool) -> String {
    if capped {
        return format!("{count}+ unresolved");
    }
    format!("{count} unresolved")
}

/// Split a note into a primary phrase and an optional " — " remedy, for the
/// review-queue exceptional notes ("CI red — maybe wait for green").
fn split_remedy(text: &str) -> (String, Option<String>) {
    match text.split_once(" — ") {
        Some((head, tail)) => (head.to_string(), Some(tail.to_string())),
        None => (text.to_string(), None),
    }
}

/// Exception-first decomposition of an authored **Action** row: the highest
/// presentation-priority blocker becomes the primary (danger-coloured when it
/// is exceptional), and every remaining blocker becomes a muted context fact in
/// priority order — nothing is dropped.
fn action_presentation(row: &BoardRow, tooltip: String) -> NotePresentation {
    let mut ranked: Vec<&Blocker> = row.blockers.iter().collect();
    ranked.sort_by_key(|b| blocker_rank(b));
    let Some((primary_blocker, rest)) = ranked.split_first() else {
        // An Action row always carries >=1 blocker; degrade calmly if not.
        return NotePresentation {
            tone: Tone::Warning,
            primary: tooltip.clone(),
            remedy: None,
            context: Vec::new(),
            tooltip,
        };
    };
    let tone = if is_exceptional(primary_blocker) {
        Tone::Danger
    } else {
        Tone::Warning
    };
    let (primary, remedy) = blocker_primary(primary_blocker, row);
    let context = rest
        .iter()
        .map(|b| blocker_context(b, row.unresolved_capped))
        .collect();
    NotePresentation {
        tone,
        primary,
        remedy,
        context,
        tooltip,
    }
}

/// A one-phrase note: the whole (stripped) note as the primary, no remedy or
/// context. Used for the calm await/done/draft/routine states.
fn plain_note(tone: Tone, tooltip: String) -> NotePresentation {
    NotePresentation {
        tone,
        primary: tooltip.clone(),
        remedy: None,
        context: Vec::new(),
        tooltip,
    }
}

/// Turn a row into its calm-then-exception Note presentation.
pub fn note_presentation(row: &BoardRow) -> NotePresentation {
    RequestNoun::Pull.note_presentation(row)
}

impl RequestNoun {
    /// The canonical Note also goes to machines. Change only the leading
    /// author phrase generated by `classify_other_author`, never check names.
    ///
    /// Only the Merge noun rewrites anything, so without the `providers`
    /// feature (the iPad) that branch is not compiled and every note is the
    /// glyph-stripped original. A GitHub row is unaffected: its noun is always
    /// Pull (`Provider::noun`'s default; ffi never names a noun), which never
    /// took this branch.
    pub(crate) fn plain_note(self, row: &BoardRow) -> String {
        let note = &row.note;
        #[cfg(feature = "providers")]
        if self == Self::Merge {
            let author = row.author.as_deref().unwrap_or("Unknown author");
            if let Some(state) = note
                .strip_prefix(author)
                .and_then(|rest| rest.strip_prefix("'s PR · "))
            {
                return format!("{author}'s MR · {}", strip_note_glyphs(state));
            }
        }
        strip_note_glyphs(note)
    }

    pub fn note_presentation(self, row: &BoardRow) -> NotePresentation {
        let tooltip = self.plain_note(row);
        match row.category {
            Category::Action => action_presentation(row, tooltip),
            // Review queue: a red health signal interrupts; otherwise it is a
            // routine "please review", warned but calm — never a wall of alarm.
            Category::Todo | Category::Available => {
                if row.ci == Ci::Fail || row.conflict {
                    // A PR the author's reply returned to you leads with the
                    // turn and carries the breakage after it as a fact
                    // (`review_note`): the fact becomes context, the tone stays
                    // the breakage's.
                    let (head, context) = match tooltip.rsplit_once(" · ") {
                        Some((head, fact)) if row.returned() > 0 => {
                            (head.to_string(), vec![fact.to_string()])
                        }
                        _ => (tooltip.clone(), Vec::new()),
                    };
                    let (primary, remedy) = split_remedy(&head);
                    NotePresentation {
                        tone: Tone::Danger,
                        primary,
                        remedy,
                        context,
                        tooltip,
                    }
                } else {
                    plain_note(Tone::Warning, tooltip)
                }
            }
            // "can't rebase" on an approved PR is a muted fact beside the
            // state, so eliding a narrow cell never hides the state itself.
            // Someone else's PR that waits on its author alone is routine
            // for you, not good news (Oliver, 2026-12-09).
            Category::Await if row.waits_on_its_author() => plain_note(Tone::Routine, tooltip),
            // A potential first review is neither good news nor a task given
            // to you: routine (Amp, hub 1402). Where the sentence follows a
            // review asked of you, that request decides the tone above.
            Category::Await if row.only_no_human_looked() => plain_note(Tone::Routine, tooltip),
            Category::Await => match tooltip.strip_suffix(&format!(" · {CANNOT_REBASE_NOTE}")) {
                Some(state) => NotePresentation {
                    tone: Tone::Success,
                    primary: state.to_string(),
                    remedy: None,
                    context: vec![CANNOT_REBASE_NOTE.to_string()],
                    tooltip,
                },
                None => plain_note(Tone::Success, tooltip),
            },
            // "You approved" is good news; "you commented / requested changes" is
            // neutral — the ball is on the author, nothing is wrong.
            Category::Done => {
                if row.my_review == Some(ReviewVerdict::Approved) {
                    plain_note(Tone::Success, tooltip)
                } else {
                    plain_note(Tone::Routine, tooltip)
                }
            }
            Category::Draft => plain_note(Tone::Muted, tooltip),
        }
    }
}

/// One reviewer's mark in the Review column: the glyph comes first so that the
/// state survives truncation, and it is never the only thing that says what
/// happened — [`ReviewCell::summary`] spells it out in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewMark {
    pub glyph: String,
    pub tone: Tone,
    pub login: String,
}

/// What the Review column shows for one row.
///
/// Completed reviews win over a pending request: a review supersedes the
/// invitation to give it. Merging the two into one column was what recovered
/// the width Title and Note needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewCell {
    /// Somebody has reviewed. `summary` is the aggregate state, already
    /// prefixed with the em dash the row shows ("— approved").
    Reviewed {
        marks: Vec<ReviewMark>,
        summary: String,
        hover: String,
    },
    /// Nobody has reviewed yet, but reviewers were asked.
    Requested {
        /// The logins, comma-separated, for the front end to elide.
        names: String,
        arrow: String,
        suffix: String,
        hover: String,
    },
    /// Nobody was asked. The one state that is worth saying out loud, because
    /// an empty cell reads as "not loaded".
    NotRequested { text: String },
}

/// Calm reviewer-state glyph and its tone. Rendered before the login: on
/// truncation the glyph is the information.
fn review_glyph(state: &ReviewVerdict) -> (&'static str, Tone) {
    match state {
        ReviewVerdict::Approved => ("✓", Tone::Success),
        ReviewVerdict::Commented => ("·", Tone::Muted),
        ReviewVerdict::ChangesRequested => ("±", Tone::Danger),
        // ✕, not "–": a bare dash reads as "nothing" — dismissed is an
        // invalidated review, which is information.
        ReviewVerdict::Dismissed => ("✕", Tone::Muted),
        _ => ("·", Tone::Muted),
    }
}

/// Aggregate review-state word for the merged Review column ("✓ alice —
/// approved"). Requested-but-unreviewed is handled separately.
fn review_state_word_aggregate(state: ReviewState) -> &'static str {
    match state {
        ReviewState::Approved => "approved",
        ReviewState::Changes => "changes requested",
        ReviewState::Commented => "commented",
        ReviewState::Waiting => "requested",
        ReviewState::None => "reviewed",
    }
}

/// One reviewer's state, in the words the hover text uses.
fn review_state_word(state: &ReviewVerdict) -> &'static str {
    match state {
        ReviewVerdict::Approved => "approved",
        ReviewVerdict::Commented => "commented",
        ReviewVerdict::ChangesRequested => "requested changes",
        ReviewVerdict::Dismissed => "dismissed",
        _ => "reviewed",
    }
}

/// The Review column for one row.
pub fn review_cell(row: &BoardRow) -> ReviewCell {
    if !row.reviews.is_empty() {
        let marks = row
            .reviews
            .iter()
            .map(|review| {
                let (glyph, tone) = review_glyph(&review.state);
                ReviewMark {
                    glyph: glyph.to_owned(),
                    tone,
                    login: review.login.clone().unwrap_or_else(|| "?".into()),
                }
            })
            .collect();
        let hover = row
            .reviews
            .iter()
            .map(|review| {
                format!(
                    "{} {}",
                    review.login.as_deref().unwrap_or("?"),
                    review_state_word(&review.state)
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        return ReviewCell::Reviewed {
            marks,
            summary: format!("— {}", review_state_word_aggregate(row.review_state)),
            hover,
        };
    }
    if !row.requested.is_empty() {
        let names = row.requested.join(", ");
        return ReviewCell::Requested {
            hover: format!("requested: {names}"),
            names,
            arrow: "→".to_owned(),
            suffix: "— requested".to_owned(),
        };
    }
    ReviewCell::NotRequested {
        text: if row.capabilities.reviewer_requests {
            "Not requested"
        } else {
            "Requests unavailable"
        }
        .to_owned(),
    }
}

/// The CI column: the word, and how loud it is. `None` is an em dash rather
/// than an empty cell, because "no checks" and "not loaded" must not look the
/// same; `Hidden` is a word, because "the token may not read the checks" must
/// not look like either.
pub fn ci_cell(ci: Ci) -> (&'static str, Tone) {
    match ci {
        Ci::Pass => ("pass", Tone::Success),
        Ci::Fail => ("fail", Tone::Danger),
        Ci::Running => ("running", Tone::Warning),
        Ci::None => ("—", Tone::Muted),
        Ci::Hidden => ("hidden", Tone::Muted),
    }
}

/// How alarming a section is, as a whole. The board's sections are core's and
/// so is their order; this says which of them a front end should decorate as
/// urgent, so that the iPad and the desktop cannot disagree about whether
/// "needs action" reads louder than "awaiting review". A front end maps the
/// [`Tone`] to its own palette and decides nothing else.
///
/// Deliberately not a function of the rows inside the section: the section's
/// own meaning is the signal, and a section with no red rows in it is still
/// the section you have to act on.
pub fn section_tone(kind: &crate::layout::SectionKind) -> Tone {
    use crate::layout::SectionKind;
    match kind {
        SectionKind::Approved => Tone::Success,
        SectionKind::Category(Category::Action) => Tone::Danger,
        // Waiting on somebody else, and waiting on you, are both "not done
        // yet" rather than "broken": visible, never a wall of alarm.
        SectionKind::Category(Category::Await) | SectionKind::Category(Category::Todo) => {
            Tone::Warning
        }
        // Nobody has been asked yet, so nothing is late; it is work you may
        // pick up, not work that is waiting on you.
        SectionKind::Category(Category::Available) | SectionKind::Category(Category::Done) => {
            Tone::Routine
        }
        SectionKind::Category(Category::Draft) | SectionKind::Stack | SectionKind::Snoozed => {
            Tone::Muted
        }
    }
}

/// The line under a stack sub-header, and the hover text that explains why a
/// layer may be missing from the group.
pub fn stack_layer_hover(number: u64, position: Option<u64>, size: u64, base_ref: &str) -> String {
    RequestNoun::Pull.stack_layer_hover(number, position, size, base_ref)
}

impl RequestNoun {
    pub fn stack_layer_hover(
        self,
        number: u64,
        position: Option<u64>,
        size: u64,
        base_ref: &str,
    ) -> String {
        let position = position
            .map(|p| p.to_string())
            .unwrap_or_else(|| "?".into());
        let noun = self.short();
        let stack = self.stack_name(number);
        format!(
            "{stack} · layer {position}/{size} · base {base_ref}. \
         Only matching {noun}s are shown; layers may be in other sections."
        )
    }
}

/// The branch prefix drawn before a stacked row's title: `└─ 3/3` for the last
/// layer on screen, `├─ 2/3` for one with more below it.
pub fn stack_branch(position: Option<u64>, size: u64, last_in_group: bool) -> String {
    let branch = if last_in_group { "└─" } else { "├─" };
    let position = position
        .map(|p| p.to_string())
        .unwrap_or_else(|| "?".into());
    format!("{branch} {position}/{size}")
}

/// The layer marker before a stacked row's title. A branch tree draws the
/// same `├─ 2/3` markers as a native stack, in parent-first order, so a
/// chain reads the same whichever way GitHub knows it; the parent of a row
/// is named in Details and in `stack_hover`, not in the prefix (Oliver,
/// 2026-10-19: indentation and arrows looked chaotic next to native stacks).
pub fn stack_prefix(stack: &StackInfo, last_in_group: bool) -> String {
    stack_branch(stack.position, stack.size, last_in_group)
}

pub fn stack_hover(stack: &StackInfo) -> String {
    stack_hover_for(stack, crate::provider::GITHUB_NAME)
}

pub fn stack_hover_for(stack: &StackInfo, provider: &str) -> String {
    RequestNoun::Pull.stack_hover_for(stack, provider)
}

impl RequestNoun {
    pub fn stack_hover_for(self, stack: &StackInfo, provider: &str) -> String {
        let noun = self.short();
        let prefix = self.prefix();
        match stack.branch {
            Some(layer) => {
                let relation = match layer.parent {
                    Some(parent) => format!("based on {prefix}{parent}"),
                    None => format!("root among loaded {noun}s"),
                };
                let position = stack
                    .position
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "?".into());
                format!(
                "Branch tree {prefix}{} · {position}/{} · {relation} · base {}. Matched by base/head branches, not {provider} stack metadata. Only loaded {noun}s are known; related {noun}s may be in other sections.",
                stack.number, stack.size, stack.base_ref_name
            )
            }
            None => self.stack_layer_hover(
                stack.number,
                stack.position,
                stack.size,
                &stack.base_ref_name,
            ),
        }
    }
}

/// Fewer rows than this and no label counts as common: in a short list every
/// label still tells one row from another.
const COMMON_LABEL_MIN_ROWS: usize = 10;

/// The labels more than half of `rows` carry, once there are at least ten
/// rows. On a busy repository a label such as `cla-signed` sits on nearly
/// every PR and says nothing about any one of them, yet it would take the one
/// chip slot a narrow Labels column has. Counted over the rows on screen, so a
/// label the list is already filtered by counts as common too. At most 40 can
/// qualify, since a row carries at most 20 labels.
pub fn common_labels(rows: &[BoardRow]) -> Vec<String> {
    if rows.len() < COMMON_LABEL_MIN_ROWS {
        return Vec::new();
    }
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for row in rows {
        for label in &row.labels {
            match counts.iter_mut().find(|(name, _)| *name == label.as_str()) {
                Some((_, count)) => *count += 1,
                None => counts.push((label.as_str(), 1)),
            }
        }
    }
    counts
        .into_iter()
        .filter(|&(_, count)| count * 2 > rows.len())
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// The order a row's label chips are drawn in, so the chips that fit say the
/// most: `bug` first, then the row's other labels as GitHub lists them, then
/// the `common` ones. Whatever doesn't fit goes behind "+n".
pub fn label_order(labels: &[String], common: &[String]) -> Vec<String> {
    let mut ordered = labels.to_vec();
    ordered.sort_by_key(|label| match label.as_str() {
        "bug" => 0,
        _ if common.contains(label) => 2,
        _ => 1,
    });
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::ReviewSummary;

    fn row() -> BoardRow {
        BoardRow {
            id: "PR_1".into(),
            repo: "demo-labs/atlas".into(),
            number: 1,
            url: "https://github.com/demo-labs/atlas/pull/1".into(),
            title: "A change".into(),
            author: Some("alice".into()),
            category: Category::Action,
            ci: Ci::Pass,
            review_state: ReviewState::Waiting,
            created_at: "2026-09-01T10:00:00Z".into(),
            note: "⚠ merge conflict".into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_worst_blocker_is_the_one_that_is_coloured() {
        let mut r = row();
        r.blockers = vec![
            Blocker::NoReviewers { suggested: vec![] },
            Blocker::MergeConflict,
            Blocker::UnresolvedComments(3),
        ];
        let p = note_presentation(&r);
        assert_eq!(p.tone, Tone::Danger);
        assert_eq!(p.primary, "merge conflict");
        assert_eq!(p.remedy.as_deref(), Some("rebase"));
        // Nothing is dropped: the rest trail as muted context, in priority
        // order rather than the order the note happened to list them.
        assert_eq!(p.context, vec!["3 unresolved", "reviewers missing"]);
    }

    #[test]
    fn a_branch_that_cannot_be_rebased_is_a_fact_or_a_red_blocker() {
        // Other merge methods still work: the state leads, the fact trails.
        let mut r = row();
        r.category = Category::Await;
        r.note = "🟢 approved — mergeable · can't rebase".into();
        let p = note_presentation(&r);
        assert_eq!(p.tone, Tone::Success);
        assert_eq!(p.primary, "approved — mergeable");
        assert_eq!(p.context, vec!["can't rebase"]);
        assert_eq!(p.tooltip, "approved — mergeable · can't rebase");

        // Rebase is the only way to merge: it blocks, in red, after a conflict.
        let mut r = row();
        r.blockers = vec![Blocker::CannotRebase, Blocker::UnresolvedComments(1)];
        let p = note_presentation(&r);
        assert_eq!(p.tone, Tone::Danger);
        assert_eq!(p.primary, "can't rebase");
        assert_eq!(p.remedy.as_deref(), Some("rebase locally"));
        assert_eq!(p.context, vec!["1 unresolved"]);
    }

    #[test]
    fn a_count_from_only_the_newest_threads_says_it_may_be_more() {
        let mut r = row();
        r.unresolved = 2;
        r.unresolved_capped = true;
        r.blockers = vec![Blocker::UnresolvedComments(2)];
        assert_eq!(note_presentation(&r).primary, "resolve 2+ comments");
        r.blockers = vec![Blocker::CiFailing, Blocker::UnresolvedComments(2)];
        assert_eq!(note_presentation(&r).context, vec!["2+ unresolved"]);
        assert_eq!(unresolved_fact(1, true), "1+ unresolved");
        assert_eq!(unresolved_fact(1, false), unresolved_label(1));
    }

    #[test]
    fn a_routine_blocker_is_amber_not_red() {
        let mut r = row();
        r.blockers = vec![Blocker::UnresolvedComments(1)];
        let p = note_presentation(&r);
        assert_eq!(p.tone, Tone::Warning);
        assert_eq!(p.primary, "resolve 1 comment");
        assert!(p.context.is_empty());
    }

    #[test]
    fn suggested_reviewers_are_named_in_the_primary() {
        let mut r = row();
        r.blockers = vec![Blocker::NoReviewers {
            suggested: vec!["alice".into(), "bob".into()],
        }];
        assert_eq!(note_presentation(&r).primary, "assign alice + bob");
    }

    #[test]
    fn a_review_row_is_only_red_when_something_is_actually_broken() {
        let mut r = row();
        r.category = Category::Todo;
        r.note = "please review".into();
        assert_eq!(note_presentation(&r).tone, Tone::Warning);
        r.ci = Ci::Fail;
        assert_eq!(note_presentation(&r).tone, Tone::Danger);
        r.ci = Ci::Pass;
        r.conflict = true;
        assert_eq!(note_presentation(&r).tone, Tone::Danger);
    }

    #[test]
    fn a_returned_pr_with_red_ci_keeps_the_turn_and_names_the_breakage() {
        let mut r = row();
        r.category = Category::Todo;
        r.ci = Ci::Fail;
        r.turns = Some(crate::board::Turns {
            replied: 0,
            returned: 1,
            returned_at: None,
        });
        r.note = "🔵 the author replied to your comment — your turn · ⚠️ CI red: lint".into();
        let p = note_presentation(&r);
        assert_eq!(p.tone, Tone::Danger);
        assert_eq!(p.primary, "the author replied to your comment");
        assert_eq!(p.remedy.as_deref(), Some("your turn"));
        assert_eq!(p.context, vec!["CI red: lint".to_string()]);
        // Without the turn, the breakage is the message, as before.
        r.turns = None;
        r.note = "⚠️ CI red: lint — maybe wait for green".into();
        let p = note_presentation(&r);
        assert_eq!(p.primary, "CI red: lint");
        assert_eq!(p.remedy.as_deref(), Some("maybe wait for green"));
        assert!(p.context.is_empty());
    }

    #[test]
    fn your_own_approval_is_good_news_and_your_comment_is_neutral() {
        let mut r = row();
        r.category = Category::Done;
        r.my_review = Some("APPROVED".into());
        assert_eq!(note_presentation(&r).tone, Tone::Success);
        r.my_review = Some("COMMENTED".into());
        assert_eq!(note_presentation(&r).tone, Tone::Routine);
    }

    #[test]
    fn a_draft_is_dim_and_carries_no_dot() {
        let mut r = row();
        r.category = Category::Draft;
        r.note = "draft".into();
        assert_eq!(note_presentation(&r).tone, Tone::Muted);
    }

    #[test]
    fn the_note_shown_never_keeps_the_status_ball() {
        // The row already carries its status as a tone; repeating it as an
        // emoji is noise, and the desktop strips it the same way.
        let mut r = row();
        r.category = Category::Await;
        r.note = "🟢 ⏳ waiting on alice".into();
        let p = note_presentation(&r);
        assert_eq!(p.primary, "⏳ waiting on alice");
        assert_eq!(p.tooltip, "⏳ waiting on alice");
    }

    #[test]
    fn a_completed_review_supersedes_a_pending_request() {
        let mut r = row();
        r.requested = vec!["carol".into()];
        r.reviews = vec![ReviewSummary {
            login: Some("alice".into()),
            state: "APPROVED".into(),
            submitted_at: None,
            bot: false,
        }];
        r.review_state = ReviewState::Approved;
        let ReviewCell::Reviewed {
            marks,
            summary,
            hover,
        } = review_cell(&r)
        else {
            panic!("expected a reviewed cell");
        };
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].glyph, "✓");
        assert_eq!(marks[0].tone, Tone::Success);
        assert_eq!(marks[0].login, "alice");
        assert_eq!(summary, "— approved");
        assert_eq!(hover, "alice approved");
    }

    #[test]
    fn a_dismissed_review_is_not_a_dash() {
        let mut r = row();
        r.reviews = vec![ReviewSummary {
            login: None,
            state: "DISMISSED".into(),
            submitted_at: None,
            bot: false,
        }];
        let ReviewCell::Reviewed { marks, .. } = review_cell(&r) else {
            panic!("expected a reviewed cell");
        };
        assert_eq!(marks[0].glyph, "✕");
        assert_eq!(marks[0].login, "?", "a deleted account still reviewed");
    }

    #[test]
    fn who_was_asked_is_named_when_nobody_has_reviewed() {
        let mut r = row();
        r.requested = vec!["mkurkov".into(), "abs".into()];
        let ReviewCell::Requested {
            names,
            arrow,
            suffix,
            hover,
        } = review_cell(&r)
        else {
            panic!("expected a requested cell");
        };
        assert_eq!(names, "mkurkov, abs");
        assert_eq!(arrow, "→");
        assert_eq!(suffix, "— requested");
        assert_eq!(hover, "requested: mkurkov, abs");
    }

    #[test]
    fn nobody_asked_says_so_rather_than_leaving_a_hole() {
        assert_eq!(
            review_cell(&row()),
            ReviewCell::NotRequested {
                text: "Not requested".into()
            }
        );
    }

    #[test]
    fn no_checks_is_a_dash_because_an_empty_cell_reads_as_not_loaded() {
        assert_eq!(ci_cell(Ci::None), ("—", Tone::Muted));
        assert_eq!(ci_cell(Ci::Hidden), ("hidden", Tone::Muted));
        assert_eq!(ci_cell(Ci::Pass), ("pass", Tone::Success));
        assert_eq!(ci_cell(Ci::Fail), ("fail", Tone::Danger));
        assert_eq!(ci_cell(Ci::Running), ("running", Tone::Warning));
    }

    #[test]
    fn a_stacked_row_says_which_layer_it_is_and_what_is_missing() {
        assert_eq!(stack_branch(Some(2), 3, false), "├─ 2/3");
        assert_eq!(stack_branch(Some(3), 3, true), "└─ 3/3");
        assert_eq!(stack_branch(None, 3, true), "└─ ?/3");
        assert!(stack_layer_hover(11776, Some(2), 3, "main")
            .starts_with("Stack #11776 · layer 2/3 · base main."));
        #[cfg(feature = "providers")]
        assert!(RequestNoun::Merge
            .stack_layer_hover(12, Some(2), 3, "main")
            .starts_with("Stack from !12 · layer 2/3 · base main."));
    }

    fn labelled(labels: &[&str]) -> BoardRow {
        BoardRow {
            labels: labels.iter().map(|l| l.to_string()).collect(),
            ..row()
        }
    }

    #[test]
    fn a_label_on_most_rows_gives_its_chip_to_one_that_tells_rows_apart() {
        let mut rows = vec![labelled(&["cla-signed", "area:editor"])];
        rows.extend((0..5).map(|_| labelled(&["cla-signed", "bug"])));
        rows.extend((0..4).map(|_| labelled(&["area:vim"])));
        // cla-signed is on 6 of 10 rows, bug on 5 (not more than half).
        assert_eq!(common_labels(&rows), vec!["cla-signed".to_string()]);
        let common = common_labels(&rows);
        assert_eq!(
            label_order(&rows[0].labels, &common),
            vec!["area:editor", "cla-signed"]
        );
        // bug still leads, common or not.
        assert_eq!(
            label_order(&rows[1].labels, &common),
            vec!["bug", "cla-signed"]
        );
        assert_eq!(
            label_order(&labelled(&["bug", "x"]).labels, &["bug".to_string()]),
            vec!["bug", "x"]
        );
    }

    #[test]
    fn a_short_list_keeps_github_order_apart_from_bug() {
        let rows: Vec<BoardRow> = (0..9).map(|_| labelled(&["cla-signed", "bug"])).collect();
        assert!(common_labels(&rows).is_empty());
        assert_eq!(label_order(&rows[0].labels, &[]), vec!["bug", "cla-signed"]);
    }
}

#[cfg(test)]
mod section_tone_tests {
    use super::*;
    use crate::layout::SectionKind;

    #[test]
    fn the_section_you_must_act_on_is_the_only_red_one() {
        assert_eq!(
            section_tone(&SectionKind::Category(Category::Action)),
            Tone::Danger
        );
        for kind in [
            SectionKind::Approved,
            SectionKind::Category(Category::Await),
            SectionKind::Category(Category::Todo),
            SectionKind::Category(Category::Available),
            SectionKind::Category(Category::Done),
            SectionKind::Category(Category::Draft),
            SectionKind::Stack,
            SectionKind::Snoozed,
        ] {
            assert_ne!(
                section_tone(&kind),
                Tone::Danger,
                "{kind:?} should not alarm"
            );
        }
    }

    #[test]
    fn waiting_is_warned_and_unasked_work_is_not() {
        assert_eq!(
            section_tone(&SectionKind::Category(Category::Await)),
            Tone::Warning
        );
        assert_eq!(
            section_tone(&SectionKind::Category(Category::Todo)),
            Tone::Warning
        );
        assert_eq!(
            section_tone(&SectionKind::Category(Category::Available)),
            Tone::Routine
        );
    }

    #[test]
    fn approved_is_the_good_news_and_drafts_are_quiet() {
        assert_eq!(section_tone(&SectionKind::Approved), Tone::Success);
        assert_eq!(
            section_tone(&SectionKind::Category(Category::Draft)),
            Tone::Muted
        );
        assert_eq!(section_tone(&SectionKind::Snoozed), Tone::Muted);
    }
}
