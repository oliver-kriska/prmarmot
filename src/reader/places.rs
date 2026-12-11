//! The reader's side of reading places (spec R35-R46): what a checkpoint
//! saves and what the resume policy is given. The policy itself is core's
//! (`prmarmot_core::reader::resume`); storage is `prmarmot_local`'s.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use gpui_component::diff::{DiffFile, DiffSide};
use prmarmot_core::reader::comparison::PullIdentity;
use prmarmot_core::reader::files::FileEntry;
use prmarmot_core::reader::place::{Anchor, AnchorKind, Place, Side};
use prmarmot_core::reader::viewed;

pub fn side(side: DiffSide) -> Side {
    match side {
        DiffSide::Original => Side::Old,
        DiffSide::Modified => Side::New,
    }
}

/// Each side's supplied lines as runs `(side, first, last)`: a run breaks
/// where the numbers on that side stop being consecutive (a gap between
/// hunks). Bounded by the file's admitted lines.
pub fn side_runs(lines: impl Iterator<Item = (Side, u32)>) -> Vec<(Side, u32, u32)> {
    let mut runs: Vec<(Side, u32, u32)> = Vec::new();
    let mut open: [Option<usize>; 2] = [None, None];
    for (side, line) in lines {
        let slot = match side {
            Side::Old => 0,
            Side::New => 1,
        };
        match open[slot] {
            Some(at) if runs[at].2.checked_add(1) == Some(line) => runs[at].2 = line,
            _ => {
                open[slot] = Some(runs.len());
                runs.push((side, line, line));
            }
        }
    }
    runs
}

/// What resume needs of one parsed file: its runs and its header blobs.
pub type Evidence = (Vec<(Side, u32, u32)>, (Option<String>, Option<String>));

pub use prmarmot_core::reader::copy::{CONTINUE_READING, ROW_MARKER_NAME, SESSION_ONLY};

/// The runs of one parsed file.
pub fn file_runs(file: &DiffFile) -> Vec<(Side, u32, u32)> {
    side_runs(file.source_lines().filter_map(|(position, _)| {
        let line = u32::try_from(position.line()).ok()?;
        Some((side(position.side()), line))
    }))
}

/// The blob a file's header names on each side, from `index a..b` (whole
/// diffs; abbreviated) when present.
pub fn header_blobs(file: &DiffFile) -> (Option<String>, Option<String>) {
    for header in file.extended_headers() {
        let Some(rest) = header.strip_prefix("index ") else {
            continue;
        };
        let pair = rest.split_whitespace().next().unwrap_or("");
        if let Some((old, new)) = pair.split_once("..") {
            let keep = |id: &str| {
                (id.len() >= 7
                    && id.bytes().all(|c| c.is_ascii_hexdigit())
                    && id.bytes().any(|c| c != b'0'))
                .then(|| id.to_owned())
            };
            return (keep(old), keep(new));
        }
    }
    (None, None)
}

/// What marking a file viewed did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Marked,
    Unmarked,
    /// Unticked, but at [`viewed::MAX_VIEWED_FILES`] there is no room to
    /// remember it: the untick holds for this visit; the reader says so.
    UnmarkedThisVisit,
    /// Over [`viewed::MAX_VIEWED_FILES`]: nothing changed; the reader says
    /// why.
    Refused,
}

/// Mark or unmark one file. A file without a known blob is viewed for this
/// visit only: there is nothing to tell its next version apart by.
pub fn toggle_mark(
    viewed: &mut HashSet<String>,
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    seeded: &HashSet<String>,
    entry: &FileEntry,
) -> Toggle {
    let digest = viewed::digest(&entry.path);
    let unmark = |marks: &mut Vec<String>| {
        marks.retain(|m| m.split_once('.').is_none_or(|(d, _)| d != digest));
    };
    if viewed.remove(&entry.path) {
        unmark(marks);
        // Remembered at this version, so GitHub's mark never re-checks it.
        unmark(unviewed);
        if let Some(uncheck) = viewed::mark(&entry.path, entry.version.as_deref()) {
            // Only an untick of the forge's mark adds an entry; at the cap
            // it is not saved (never dropped later at the save).
            if marks.len() + unviewed.len() >= viewed::MAX_VIEWED_FILES {
                return Toggle::UnmarkedThisVisit;
            }
            unviewed.push(uncheck);
        }
        return Toggle::Unmarked;
    }
    // What is saved, marks and unchecks together, stays within the cap:
    // refused here rather than dropped at the save (Q10). This file's own
    // mark or uncheck makes room for its new one.
    let theirs = |m: &String| m.split_once('.').is_some_and(|(d, _)| d == digest);
    let saved = marks
        .iter()
        .chain(unviewed.iter())
        .filter(|m| !theirs(m))
        .count();
    let adds = usize::from(entry.version.is_some());
    // The forge's marks are not the reader's and never take its room (S5).
    let own = viewed.iter().filter(|path| !seeded.contains(*path)).count();
    if own >= viewed::MAX_VIEWED_FILES || saved + adds > viewed::MAX_VIEWED_FILES {
        return Toggle::Refused;
    }
    viewed.insert(entry.path.clone());
    unmark(marks);
    unmark(unviewed);
    marks.extend(viewed::mark(&entry.path, entry.version.as_deref()));
    Toggle::Marked
}

/// Saved marks against the files now listed: the paths that stay viewed
/// and the paths whose mark was lost because the file may have changed
/// (their marks are removed). A visit-only mark on a file still without a
/// blob carries on.
pub fn reconcile_marks(
    marks: &mut Vec<String>,
    entries: &[FileEntry],
    session: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut changed = Vec::new();
    for entry in entries {
        match viewed::reconcile(marks, &entry.path, entry.version.as_deref()) {
            Some(viewed::Saved::Viewed) => kept.push(entry.path.clone()),
            Some(viewed::Saved::Changed) => {
                let digest = viewed::digest(&entry.path);
                marks.retain(|m| m.split_once('.').is_none_or(|(d, _)| d != digest));
                changed.push(entry.path.clone());
            }
            None if entry.version.is_none() && session.contains(&entry.path) => {
                kept.push(entry.path.clone())
            }
            None => {}
        }
    }
    (kept, changed)
}

/// The Viewed ticks after the files or GitHub's marks change.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Settled {
    pub viewed: HashSet<String>,
    /// Files whose mark was lost because they may have changed.
    pub changed: HashSet<String>,
    /// Files to fold now, in list order.
    pub fold: Vec<String>,
    /// Viewed because the forge says so, with no decision of the reader's:
    /// never saved (S5).
    pub seeded: HashSet<String>,
}

/// One rule for every path that changes the files or the marks: an open, a
/// rebuild (Reload changes, Load latest), GitHub's marks arriving, a Try
/// again page. `before` and `changed_before` are the ticks and notes
/// shown until now; `on_github` is GitHub's marks for this head only.
/// `fresh` says the diff was just built with every file open: every
/// viewed file folds. Otherwise only files newly ticked fold, never the
/// one being read (Q1, Q4).
#[allow(clippy::too_many_arguments)]
pub fn settle_viewed(
    marks: &mut Vec<String>,
    unviewed: &[String],
    entries: &[FileEntry],
    before: &HashSet<String>,
    changed_before: &HashSet<String>,
    on_github: Option<&[String]>,
    current: Option<&str>,
    fresh: bool,
) -> Settled {
    let (kept, newly_changed) = reconcile_marks(marks, entries, before);
    let mut viewed: HashSet<String> = kept.into_iter().collect();
    let listed: HashSet<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    let mut changed: HashSet<String> = changed_before
        .iter()
        .filter(|path| listed.contains(path.as_str()) && !viewed.contains(*path))
        .cloned()
        .collect();
    changed.extend(newly_changed);
    // GitHub's marks seed files with no local decision; a seed is never a
    // visit, never sent back (1166) and never saved: the forge keeps it and
    // it is read again on every open, so it never takes the room the
    // reader's own marks need (S5).
    let mut seeded = HashSet::new();
    if let Some(on_github) = on_github {
        let files: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.path.as_str(), e.version.as_deref()))
            .collect();
        let chosen: HashSet<String> = viewed::seed(on_github, &files, marks, unviewed)
            .into_iter()
            .collect();
        for entry in entries {
            if viewed::mark(&entry.path, entry.version.as_deref())
                .is_some_and(|mark| chosen.contains(&mark))
            {
                viewed.insert(entry.path.clone());
                changed.remove(&entry.path);
                seeded.insert(entry.path.clone());
            }
        }
    }
    let reading = |path: &str| current == Some(path);
    let fold = entries
        .iter()
        .map(|e| &e.path)
        .filter(|path| viewed.contains(*path))
        .filter(|path| {
            if fresh {
                // A seed never folds the file being read.
                !(seeded.contains(*path) && reading(path))
            } else {
                !before.contains(*path) && !reading(path)
            }
        })
        .cloned()
        .collect();
    Settled {
        viewed,
        changed,
        fold,
        seeded,
    }
}

/// Where the code rests and whether the reader moved it (P3, P10, Q3). Our
/// own scroll or rebuild settles: the top line it lands on, clamping
/// included, is the new rest. After input from the reader (a code key, a
/// wheel packet) only a top line other than the rest is a move; input that
/// moved no line is not.
#[derive(Debug)]
pub struct Motion<T> {
    rest: Option<T>,
    settling: bool,
    /// Which files were folded at the last look (S1).
    folds: Option<u64>,
}

impl<T> Default for Motion<T> {
    fn default() -> Self {
        Self {
            rest: None,
            settling: true,
            folds: None,
        }
    }
}

impl<T: PartialEq> Motion<T> {
    /// A scroll or rebuild of ours.
    pub fn own_scroll(&mut self) {
        self.rest = None;
        self.settling = true;
    }

    /// Which files are folded now, as a fingerprint. A change is a rebuild:
    /// the top line it moves is a new rest, whoever asked for the fold (the
    /// kit's header chevron, a late Viewed seed), so a fold is never a move
    /// (S1, hub 1200).
    /// Whether the folds changed since the last look.
    pub fn folds(&mut self, folds: u64) -> bool {
        let changed = self.folds.is_some_and(|before| before != folds);
        if changed {
            self.own_scroll();
        }
        self.folds = Some(folds);
        changed
    }

    /// A code key or a wheel packet from the reader.
    pub fn input(&mut self) {
        self.settling = false;
    }

    /// A scroll or rebuild of ours not yet followed by the reader's own
    /// input: the kit's top line may still be from before it (hub 1302).
    pub fn settling(&self) -> bool {
        self.settling
    }

    /// The top line now; whether the reader moved the code to it.
    pub fn at(&mut self, top: T) -> bool {
        if self.settling {
            self.rest = Some(top);
            return false;
        }
        match &self.rest {
            Some(at) if *at == top => false,
            Some(_) => {
                // The next move is measured from here.
                self.rest = Some(top);
                true
            }
            None => {
                self.rest = Some(top);
                false
            }
        }
    }
}

/// The place an unmoved visit saves when nothing was saved before, and the
/// thread it names: a thread the reader chose, else the file whose Viewed
/// mark was toggled last, else the first file. A thread Read threads
/// landed on by itself is not a choice (Q9, hub 1200).
pub fn unmoved_place<'a>(
    visit: &'a Visit,
    thread_file: Option<&str>,
    listed: impl Fn(&str) -> bool,
    first: &str,
) -> (Anchor, Option<&'a str>) {
    let thread = visit.thread.as_deref().filter(|_| visit.chose_thread);
    let thread_file = thread_file.filter(|path| thread.is_some() && listed(path));
    let marked = visit.header.as_deref().filter(|path| listed(path));
    (
        header_anchor(thread_file.or(marked).unwrap_or(first)),
        thread,
    )
}

/// Once every file is listed, forget marks and unchecks for files no
/// longer in the pull request (Q10); with pages missing, keep them.
pub fn forget_unlisted(
    marks: &mut Vec<String>,
    unviewed: &mut Vec<String>,
    entries: &[FileEntry],
    complete: bool,
) {
    if !complete {
        return;
    }
    let listed: HashSet<String> = entries.iter().map(|e| viewed::digest(&e.path)).collect();
    let here = |m: &String| m.split_once('.').is_some_and(|(d, _)| listed.contains(d));
    marks.retain(here);
    unviewed.retain(here);
}

/// What a deliberate visit saves: the comparison's identity and where the
/// reader is. Never source, comment text, title, URL or a scroll offset.
pub fn checkpoint(
    pull: &PullIdentity,
    anchor: Anchor,
    cutoff: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Place {
    Place {
        pr_id: pull.node_id.clone(),
        repo: pull.repo.clone(),
        number: pull.number,
        inserted: 0,
        visited_at: now,
        base_ref: pull.base_ref.clone(),
        base_oid: (!pull.base_oid.is_empty()).then(|| pull.base_oid.clone()),
        head_oid: (!pull.head_oid.is_empty()).then(|| pull.head_oid.clone()),
        anchor,
        threads_visit_cutoff: cutoff,
        viewed: Vec::new(),
        unviewed: Vec::new(),
        finished_at: None,
    }
}

/// A source line, its side's blob as evidence when known.
pub fn line_anchor(path: &str, side: Side, line: u32, blob: Option<String>) -> Anchor {
    Anchor {
        kind: AnchorKind::Line,
        path: path.to_owned(),
        side: Some(side),
        line: Some(line),
        blob,
        renamed_from: None,
        thread_id: None,
    }
}

pub fn header_anchor(path: &str) -> Anchor {
    Anchor {
        kind: AnchorKind::Header,
        path: path.to_owned(),
        side: None,
        line: None,
        blob: None,
        renamed_from: None,
        thread_id: None,
    }
}

/// An explicitly opened thread, with the code place as its fallback.
pub fn thread_anchor(mut fallback: Anchor, thread_id: &str) -> Anchor {
    fallback.kind = AnchorKind::Thread;
    fallback.thread_id = Some(thread_id.to_owned());
    fallback
}

/// How long ago a visit was, for Recent reads: whole days past two days,
/// otherwise the board's own "3m ago" / "2h 15m ago".
pub fn age(visited: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - visited).num_seconds().max(0);
    let days = secs / 86_400;
    if days >= 2 {
        format!("{days}d ago")
    } else {
        prmarmot_core::status::relative(secs)
    }
}

/// "{ref} · {path} · {age}" or "{ref} · {age}" (spec §5, Recent reads).
/// A Recent reads entry in the menu bar: no age, so the menu is rebuilt
/// only when the places change, not as time passes.
/// `sign` is the provider's reference sign (`#`, `!`).
pub fn menu_label(place: &Place, sign: char) -> String {
    let reference = format!("{} {sign}{}", place.repo, place.number);
    if place.anchor.path.is_empty() {
        reference
    } else {
        format!("{reference} \u{b7} {}", place.anchor.path)
    }
}

pub fn recent_label(place: &Place, sign: char, age: &str) -> String {
    let reference = format!("{} {sign}{}", place.repo, place.number);
    match place.anchor.kind {
        AnchorKind::Header | AnchorKind::Line | AnchorKind::Thread
            if !place.anchor.path.is_empty() =>
        {
            format!("{reference} \u{b7} {} \u{b7} {age}", place.anchor.path)
        }
        _ => format!("{reference} \u{b7} {age}"),
    }
}

/// What one visit saves (R38, R42). A peek saves nothing (design 1169 #1:
/// only a move, a chosen thread or a Viewed toggle makes a visit). Unmoved, a resumed place is kept
/// exactly (only its cutoff follows the visit), so an automatic landing
/// never replaces it; a fresh unmoved open saves what `here` names (its
/// first file). Moved, `here` is the new place.
pub fn visit_place(
    saved: Option<&Place>,
    visit: &Visit,
    cutoff: Option<DateTime<Utc>>,
    here: impl FnOnce() -> Option<Place>,
) -> Option<Place> {
    // A peek (1169 #1): nothing written, a saved place left as it was.
    if !visit.qualified {
        return None;
    }
    let moved = visit.replaces_saved();
    match saved {
        Some(saved) if !moved => {
            let mut place = saved.clone();
            place.threads_visit_cutoff = cutoff;
            Some(place)
        }
        _ => here(),
    }
}

/// How a thread came to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadOpen {
    /// Reopening the saved thread on resume: neither a move nor a visit
    /// (R42, R31).
    Resume,
    /// Read threads landing on its entry thread: a visit, but the landing
    /// is automatic and never replaces a saved place (R39, R42).
    Entry,
    /// A thread the reader chose: a place even when it is not on the code
    /// (R39), and a visit.
    Chosen,
}

/// What this visit has done. It belongs to the reader, not to the loaded
/// code, so Reload and Load latest keep it (P2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Visit {
    /// The code was deliberately moved.
    pub moved: bool,
    /// Threads were deliberately visited (R31).
    pub threads_visited: bool,
    /// The thread opened last: the saved target until a move in the code.
    pub thread: Option<String>,
    /// A thread was chosen this visit.
    pub chose_thread: bool,
    /// Something the reader did makes this a visit, not a peek.
    pub qualified: bool,
    /// The file whose Viewed mark was toggled last, saved as its header
    /// when nothing else names a place.
    pub header: Option<String>,
    /// The line deliberately reached before a fold reflowed the code: the
    /// place's line until the next deliberate move (hub 1209 #2).
    pub held: Option<Anchor>,
    /// A deliberate move the view has not taken in yet: a fold seen before
    /// it settles is the move's own (it unfolded its target), not one to
    /// hold the earlier line across (review b8ef629 #1).
    jumping: bool,
}

impl Visit {
    /// A deliberate move in the code replaces the thread target (R39).
    pub fn moved_in_code(&mut self) {
        self.moved = true;
        self.qualified = true;
        self.thread = None;
        self.held = None;
        self.jumping = true;
    }

    /// A fold (one file's, or Collapse/Expand all) reflowed the code: what
    /// is visible changed, not where reading stopped. The line reached
    /// before it, `before`, stays the place's line; nothing else changes
    /// (hub 1209 #2). Before any deliberate move there is nothing to hold.
    /// A fold the last deliberate move made itself holds nothing.
    pub fn reflowed(&mut self, before: Option<Anchor>) {
        if self.moved && self.held.is_none() && !self.jumping {
            self.held = before;
        }
    }

    /// The view has taken in what the last deliberate move did: the
    /// reader calls this once per viewport change, after the fold check.
    pub fn settled(&mut self) {
        self.jumping = false;
    }

    /// The line and thread a moved visit saves: the line held across a
    /// fold, else the line now at the top.
    pub fn moved_place(&self, top: Option<Anchor>) -> Option<(Anchor, Option<&str>)> {
        Some((self.held.clone().or(top)?, self.thread.as_deref()))
    }

    pub fn open_thread(&mut self, id: &str, how: ThreadOpen, lands_in_code: bool) {
        self.thread = Some(id.to_owned());
        match how {
            ThreadOpen::Resume => {}
            ThreadOpen::Entry => self.threads_visited = true,
            ThreadOpen::Chosen => {
                self.threads_visited = true;
                self.chose_thread = true;
                self.qualified = true;
                self.moved |= lands_in_code;
                self.held = None;
                // Only a thread that lands in the code moves the view; an
                // unplaced one sends no viewport change to settle it, so it
                // must not swallow the next fold (review 0c5ed7a M1).
                self.jumping |= lands_in_code;
            }
        }
    }

    /// The Viewed checkbox was toggled on `path`: a visit, not a move.
    pub fn toggled_viewed(&mut self, path: &str) {
        self.qualified = true;
        self.header = Some(path.to_owned());
    }

    /// Whether this visit saves a new place instead of keeping the saved
    /// one (R42).
    pub fn replaces_saved(&self) -> bool {
        self.moved || self.chose_thread
    }
}

/// Collapse or Expand all loaded files (More, View): a fold, not a move
/// (hub 1209 #2). `before` is the line at the top before the reflow.
pub fn bulk_fold(visit: &mut Visit, before: Option<Anchor>) {
    visit.reflowed(before);
}

/// Load file on the file a resumed place points into, held on reopen,
/// goes on to the saved line while the visit has not replaced the place
/// (R41: "load to return" keeps its word).
pub fn returns_to_place(held: Option<&str>, loaded: &str, visit: &Visit) -> bool {
    held == Some(loaded) && !visit.replaces_saved()
}

/// GitHub says the pull request is closed or merged: its place goes, and
/// this visit saves none (R44). Missing, inaccessible or unknown is not
/// closed.
pub fn confirmed_closed(pull: &PullIdentity) -> bool {
    matches!(
        pull.state,
        prmarmot_core::reader::comparison::PullState::Closed
            | prmarmot_core::reader::comparison::PullState::Merged
    )
}

/// Whether `place` was saved for this pull request (§6: verify identity
/// after the route lookup, P13). A provider without stable IDs is taken at
/// its route.
pub fn names_this_pull(place: &Place, pull: &PullIdentity) -> bool {
    pull.node_id.is_empty() || place.pr_id == pull.node_id
}

/// Reload and Load latest rebuild the code at its top, an automatic
/// landing (R42): the place this visit chose so far, `here`, becomes the
/// saved one and the rebuilt view starts unmoved (P2). `None` when the
/// visit chose nothing yet.
pub fn after_rebuild(visit: &Visit, here: Option<Place>) -> Option<(Place, Visit)> {
    if !visit.replaces_saved() {
        return None;
    }
    let after = Visit {
        threads_visited: visit.threads_visited,
        qualified: visit.qualified,
        ..Visit::default()
    };
    here.map(|place| (place, after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn pull() -> PullIdentity {
        PullIdentity {
            repo: "tools/demo".into(),
            number: 42,
            node_id: "PR_1".into(),
            title: String::new(),
            html_url: String::new(),
            state: prmarmot_core::reader::comparison::PullState::Open,
            base_ref: "main".into(),
            head_ref: "x".into(),
            base_oid: "b".repeat(40),
            head_oid: "c".repeat(40),
            changed_files: 1,
            author: None,
        }
    }

    /// The board marks a row by the place's id; Continue and Recent reads
    /// name it by the place's number. Both come from the one identity
    /// GitHub returned for the opened PR, so they name the same PR (the
    /// demo serves one fixture for every row, which is why a demo capture
    /// can show #166785 beside a book on #409).
    #[test]
    fn the_marked_row_and_the_continue_label_name_the_same_pr() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let place = checkpoint(&pull(), header_anchor("src/a.rs"), None, now);
        assert_eq!((place.pr_id.as_str(), place.number), ("PR_1", 42));
        assert_eq!(place.repo, "tools/demo");
        assert!(recent_label(&place, '#', "now").starts_with("tools/demo #42 "));
        assert!(recent_label(&place, '!', "now").starts_with("tools/demo !42 "));
        assert_eq!(menu_label(&place, '!'), "tools/demo !42 \u{b7} src/a.rs");
        // Continue names it in the forge's sign too.
        assert_eq!(
            crate::app::chrome::continue_label('#', place.number, false),
            "Continue #42"
        );
        assert_eq!(
            crate::app::chrome::continue_label('!', place.number, false),
            "Continue !42"
        );
        assert_eq!(
            crate::app::chrome::continue_label('!', place.number, true),
            "Continue"
        );
        let mut places = prmarmot_core::reader::place::Places::default();
        places.save(place, now);
        assert_eq!(places.marked(now), ["PR_1"]);
    }

    /// Design 1169 #1: opening and backing straight out saves nothing and
    /// leaves a saved place exactly as it was.
    #[test]
    fn a_peek_saves_nothing_and_leaves_the_saved_place_alone() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let here = || Some(checkpoint(&pull(), header_anchor("src/a.rs"), None, now));
        let saved = checkpoint(
            &pull(),
            line_anchor("src/b.rs", Side::New, 9, None),
            None,
            now,
        );
        // Untouched open, with and without a saved place.
        let untouched = Visit::default();
        assert_eq!(visit_place(None, &untouched, Some(now), here), None);
        assert_eq!(visit_place(Some(&saved), &untouched, Some(now), here), None);
        // Landing on the saved thread, or Read threads landing on its
        // entry thread: automatic, so still a peek.
        for how in [ThreadOpen::Resume, ThreadOpen::Entry] {
            let mut landed = Visit::default();
            landed.open_thread("T", how, true);
            assert_eq!(
                visit_place(Some(&saved), &landed, Some(now), here),
                None,
                "{how:?}"
            );
            assert_eq!(visit_place(None, &landed, Some(now), here), None, "{how:?}");
        }
        // Reload of an untouched visit has nothing to carry.
        assert!(after_rebuild(&untouched, here()).is_none());
    }

    /// Design 1169 #1: a move in the code, a chosen thread or a Viewed
    /// toggle makes it a visit; a toggle saves that file's header.
    #[test]
    fn a_move_a_chosen_thread_or_a_viewed_toggle_makes_a_visit() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let here = || Some(checkpoint(&pull(), header_anchor("src/a.rs"), None, now));
        let mut moved = Visit::default();
        moved.moved_in_code();
        assert!(visit_place(None, &moved, None, here).is_some());
        let mut chosen = Visit::default();
        chosen.open_thread("T", ThreadOpen::Chosen, false);
        assert!(visit_place(None, &chosen, None, here).is_some());
        let mut viewed = Visit::default();
        viewed.toggled_viewed("src/c.rs");
        assert_eq!(viewed.header.as_deref(), Some("src/c.rs"));
        assert!(!viewed.replaces_saved(), "a mark is not a move");
        assert!(visit_place(None, &viewed, None, here).is_some());
        // A rebuild after a visit keeps it a visit.
        let (_, after) = after_rebuild(&moved, here()).unwrap();
        assert!(after.qualified);
    }

    /// Hub 1200 (Amp, call 1197): a Viewed toggle by click, by Space on the
    /// focused checkbox or by `v` is one input: all three call
    /// `Reader::toggle_viewed`, so this one path stands for them (which
    /// input reaches it is the listeners' business, not tested here).
    /// Space is not a code key, so it is no input to the code; the toggle
    /// folds the file by our own scroll, so the top line it lands on is a
    /// new rest, never a move.
    fn toggle(visit: &mut Visit, motion: &mut Motion<(&'static str, u32)>) {
        motion.at(("src/a.rs", 40));
        visit.toggled_viewed("src/b.rs");
        motion.own_scroll();
        if motion.at(("src/c.rs", 3)) {
            visit.moved_in_code();
        }
    }

    /// Hub 1209 #2: a thread chosen, then every file collapsed, then Back
    /// at once: Continue reopens that thread, with the line reached before
    /// the reflow as its fallback, not the header that rose to the top.
    #[test]
    fn a_bulk_fold_keeps_the_chosen_thread_and_its_line() {
        let reached = line_anchor("src/t.rs", Side::New, 12, None);
        let risen = header_anchor("src/z.rs");
        let mut visit = Visit::default();
        visit.open_thread("PRRT_t", ThreadOpen::Chosen, true);
        // The view takes the jump in before the next command.
        visit.settled();
        bulk_fold(&mut visit, Some(reached.clone()));
        assert_eq!(visit.thread.as_deref(), Some("PRRT_t"));
        assert!(visit.chose_thread);
        assert_eq!(
            visit.moved_place(Some(risen)),
            Some((reached, Some("PRRT_t")))
        );
    }

    /// Hub 1209 #2: an untouched open, a bulk fold and Back save nothing.
    #[test]
    fn an_untouched_open_folded_in_bulk_is_still_a_peek() {
        let mut visit = Visit::default();
        bulk_fold(&mut visit, Some(header_anchor("src/a.rs")));
        assert!(!visit.qualified);
        assert_eq!(visit_place(None, &visit, None, || unreachable!()), None);
    }

    /// Hub 1209 #2: a later deliberate move still sets the place, and a
    /// single fold holds a line reached but not yet checkpointed (S1).
    #[test]
    fn a_held_line_gives_way_to_the_next_move_only() {
        let reached = line_anchor("src/a.rs", Side::New, 40, None);
        let later = line_anchor("src/b.rs", Side::New, 7, None);
        let mut visit = Visit::default();
        visit.moved_in_code();
        // The view settles at the line reached; then one file's fold,
        // before any checkpoint.
        visit.settled();
        visit.reflowed(Some(reached.clone()));
        visit.reflowed(Some(header_anchor("src/c.rs")));
        assert_eq!(visit.moved_place(None), Some((reached, None)));
        bulk_fold(&mut visit, Some(header_anchor("src/d.rs")));
        visit.moved_in_code();
        assert_eq!(visit.moved_place(Some(later.clone())), Some((later, None)));
    }

    /// Review b8ef629 #1: a jump that unfolds its target (a thread in a
    /// Viewed-folded file, Load file on a held one) reaches the observer
    /// as a fold, after the jump, with the line from before it. That fold
    /// is the jump's own: nothing is held, the place is where it landed.
    #[test]
    fn a_fold_made_by_a_jump_holds_nothing() {
        let before = line_anchor("src/a.rs", Side::New, 40, None);
        let landed = line_anchor("src/b.rs", Side::New, 12, None);
        // Load file, or any deliberate move.
        let mut visit = Visit::default();
        visit.moved_in_code();
        visit.reflowed(Some(before.clone()));
        visit.settled();
        assert_eq!(
            visit.moved_place(Some(landed.clone())),
            Some((landed.clone(), None))
        );
        // A thread opened in a folded file.
        let mut visit = Visit::default();
        visit.open_thread("t1", ThreadOpen::Chosen, true);
        visit.reflowed(Some(before.clone()));
        visit.settled();
        assert_eq!(
            visit.moved_place(Some(landed.clone())),
            Some((landed, Some("t1")))
        );
        // Once settled, a fold of the reader's own holds the line again.
        visit.reflowed(Some(before.clone()));
        assert_eq!(visit.moved_place(None), Some((before, Some("t1"))));
    }

    /// Review 0c5ed7a M1: choosing a thread that has no place in the code
    /// moves nothing, so no viewport change comes to settle it; the user's
    /// own fold right after still holds the line read.
    #[test]
    fn a_fold_after_choosing_an_unplaced_thread_holds_the_line() {
        let read = line_anchor("src/a.rs", Side::New, 40, None);
        let after = line_anchor("src/z.rs", Side::New, 1, None);
        let mut visit = Visit::default();
        visit.moved_in_code();
        visit.settled();
        visit.open_thread("t9", ThreadOpen::Chosen, false);
        // Collapse all: the line at the top before it is the one read.
        bulk_fold(&mut visit, Some(read.clone()));
        assert_eq!(visit.moved_place(Some(after)), Some((read, Some("t9"))));
    }

    #[test]
    fn a_viewed_toggle_keeps_a_saved_line() {
        let now = Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap();
        let saved = checkpoint(
            &pull(),
            line_anchor("src/a.rs", Side::New, 40, None),
            None,
            now,
        );
        let mut visit = Visit::default();
        let mut motion = Motion::default();
        toggle(&mut visit, &mut motion);
        let kept = visit_place(Some(&saved), &visit, None, || None).unwrap();
        assert_eq!(kept.anchor, saved.anchor);
    }

    #[test]
    fn with_no_saved_place_a_viewed_toggle_saves_that_files_header() {
        let mut visit = Visit::default();
        let mut motion = Motion::default();
        toggle(&mut visit, &mut motion);
        assert!(visit.qualified && !visit.replaces_saved());
        let place = unmoved_place(&visit, None, |_| true, "src/a.rs");
        assert_eq!(place, (header_anchor("src/b.rs"), None));
        // Several toggles: the last one that went through.
        let mut visit = Visit::default();
        visit.toggled_viewed("src/b.rs");
        visit.toggled_viewed("src/c.rs");
        assert_eq!(
            unmoved_place(&visit, None, |_| true, "src/a.rs").0,
            header_anchor("src/c.rs")
        );
    }

    /// Q9: Read threads lands on its first thread by itself; a Viewed toggle
    /// in that visit saves the toggled header, not the automatic thread.
    #[test]
    fn a_toggle_in_a_read_threads_visit_saves_the_header_not_the_automatic_thread() {
        let mut visit = Visit::default();
        visit.open_thread("PRRT_auto", ThreadOpen::Entry, false);
        visit.toggled_viewed("src/b.rs");
        assert_eq!(
            unmoved_place(&visit, Some("src/t.rs"), |_| true, "src/a.rs"),
            (header_anchor("src/b.rs"), None)
        );
        // A thread the reader chose is a deliberate place: it stays.
        let mut chosen = Visit::default();
        chosen.open_thread("PRRT_2", ThreadOpen::Chosen, false);
        chosen.toggled_viewed("src/b.rs");
        assert_eq!(
            unmoved_place(&chosen, Some("src/t.rs"), |_| true, "src/a.rs"),
            (header_anchor("src/t.rs"), Some("PRRT_2"))
        );
    }

    /// Q3: a wheel packet or a key the code did not act on is input, not a
    /// move; only a new settled top line is.
    #[test]
    fn only_a_new_settled_top_line_is_a_move() {
        let mut motion = Motion::default();
        assert!(!motion.at(("a.rs", 1)), "our own layout settles");
        motion.input();
        assert!(!motion.at(("a.rs", 1)), "a brush that moved no line");
        assert!(motion.at(("a.rs", 9)), "a line change after input");
        motion.own_scroll();
        assert!(!motion.at(("b.rs", 1)), "our own scroll settles");
        assert!(!motion.at(("b.rs", 4)), "clamping before any input");
        motion.input();
        assert!(motion.at(("b.rs", 30)));
    }

    /// S1 (review 11fc2f9): folding a file from the kit's own header
    /// chevron starts with the reader's mouse-down, then the kit rebuilds and
    /// the top line changes. That change comes with the fold, so it is a new
    /// rest, not a move; the next wheel after it is one again.
    #[test]
    fn a_top_line_that_changes_with_a_fold_is_not_a_move() {
        let mut motion = Motion::default();
        motion.folds(0);
        motion.at(("a.rs", 40));
        motion.input();
        motion.folds(1);
        assert!(
            !motion.at(("b.rs", 3)),
            "the fold moved the line, not the reader"
        );
        motion.folds(1);
        assert!(!motion.at(("b.rs", 3)));
        motion.input();
        assert!(motion.at(("b.rs", 20)), "a wheel after the fold is a move");
        // The same folds again change nothing.
        motion.folds(1);
        assert!(!motion.at(("b.rs", 20)));
    }

    /// R42's rule: a visit with no move writes nothing, so the place saved
    /// before stays (Back writes only `Some`). A failed or cancelled open
    /// relies on it, having had no code to move in; the open itself is not
    /// modelled here (review b8ef629).
    #[test]
    fn a_visit_without_a_move_writes_no_place() {
        let then = Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        let saved = checkpoint(
            &pull(),
            line_anchor("src/a.rs", Side::New, 40, None),
            None,
            then,
        );
        let never_built = || -> Option<Place> { unreachable!("no code, no place here") };
        assert_eq!(
            visit_place(Some(&saved), &Visit::default(), None, never_built),
            None
        );
    }

    #[test]
    fn only_a_deliberate_move_replaces_a_saved_place() {
        let then = Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let saved = checkpoint(
            &pull(),
            thread_anchor(
                line_anchor("src/a.rs", Side::New, 40, Some("abcdef1".into())),
                "PRRT_1",
            ),
            None,
            then,
        );
        let landed = || {
            Some(checkpoint(
                &pull(),
                line_anchor("src/a.rs", Side::New, 38, None),
                None,
                now,
            ))
        };
        // Reopened, a visit but not moved: the saved line and thread stay,
        // even though resume landed nearby; only the visit cutoff follows.
        let mut marked = Visit::default();
        marked.toggled_viewed("src/z.rs");
        let kept = visit_place(Some(&saved), &marked, Some(now), landed).unwrap();
        assert_eq!(kept.anchor, saved.anchor);
        assert_eq!(kept.anchor.thread_id.as_deref(), Some("PRRT_1"));
        assert_eq!(kept.threads_visit_cutoff, Some(now));
        // Moved: the new place replaces it.
        let mut moving = Visit::default();
        moving.moved_in_code();
        let moved = visit_place(Some(&saved), &moving, None, landed).unwrap();
        assert_eq!(moved.anchor.line, Some(38));
        assert_eq!(moved.anchor.thread_id, None);
        // Nothing saved: the visit's own place.
        assert_eq!(
            visit_place(None, &moving, None, landed)
                .unwrap()
                .anchor
                .line,
            Some(38)
        );
    }

    #[test]
    fn reopening_a_saved_thread_is_neither_a_move_nor_a_visit() {
        let mut visit = Visit::default();
        visit.open_thread("T", ThreadOpen::Resume, true);
        assert_eq!(visit.thread.as_deref(), Some("T"));
        assert!(!visit.moved && !visit.threads_visited && !visit.replaces_saved());
        // P10: the saved place comes back as it was.
        let saved = checkpoint(
            &pull(),
            line_anchor("src/a.rs", Side::New, 12, None),
            None,
            Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap(),
        );
        // Design 1169 #1: and, untouched, nothing is written at all.
        assert_eq!(visit_place(Some(&saved), &visit, None, || None), None);
    }

    /// P4: a thread the reader chose is a place even off the code; the
    /// Read threads entry is a visit but not a choice, so a saved place
    /// keeps its anchor and its cutoff.
    #[test]
    fn a_chosen_thread_replaces_the_saved_place_and_an_entry_does_not() {
        let mut chosen = Visit::default();
        chosen.open_thread("T", ThreadOpen::Chosen, false);
        assert!(chosen.threads_visited && chosen.replaces_saved() && !chosen.moved);
        chosen.open_thread("U", ThreadOpen::Chosen, true);
        assert!(chosen.moved);
        assert_eq!(chosen.thread.as_deref(), Some("U"));

        let mut entry = Visit::default();
        entry.open_thread("T", ThreadOpen::Entry, true);
        assert!(entry.threads_visited && !entry.replaces_saved() && !entry.moved);
        let cutoff = Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        let mut saved = checkpoint(
            &pull(),
            line_anchor("src/a.rs", Side::New, 12, None),
            None,
            Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap(),
        );
        saved.threads_visit_cutoff = Some(cutoff);
        // The entry alone is a peek (1169 #1): nothing written.
        assert_eq!(
            visit_place(Some(&saved), &entry, Some(cutoff), || None),
            None
        );
        // With a mark toggled too, the saved anchor stays.
        entry.toggled_viewed("src/a.rs");
        let kept = visit_place(Some(&saved), &entry, Some(cutoff), || None).unwrap();
        assert_eq!(kept.anchor, saved.anchor);
        assert_eq!(kept.threads_visit_cutoff, Some(cutoff));
    }

    /// R41 (review nit): a place saved in a file held on reopen returns to
    /// its line when that file is loaded, unless the visit has already
    /// replaced the saved place.
    #[test]
    fn load_file_returns_to_a_held_place_only_before_a_move() {
        let unmoved = Visit::default();
        assert!(returns_to_place(Some("big.lock"), "big.lock", &unmoved));
        assert!(!returns_to_place(Some("big.lock"), "other.rs", &unmoved));
        assert!(!returns_to_place(None, "big.lock", &unmoved));
        let mut moved = Visit::default();
        moved.moved_in_code();
        assert!(!returns_to_place(Some("big.lock"), "big.lock", &moved));
        let mut chose = Visit::default();
        chose.open_thread("t1", ThreadOpen::Chosen, true);
        assert!(!returns_to_place(Some("big.lock"), "big.lock", &chose));
    }

    /// R44 (P12): only GitHub's own word that the pull request is closed
    /// or merged removes its place.
    #[test]
    fn only_a_confirmed_close_or_merge_removes_a_place() {
        use prmarmot_core::reader::comparison::PullState;
        for (state, removes) in [
            (PullState::Open, false),
            (PullState::Closed, true),
            (PullState::Merged, true),
            (PullState::Unknown, false),
        ] {
            let pull = PullIdentity { state, ..pull() };
            assert_eq!(confirmed_closed(&pull), removes, "{state:?}");
        }
    }

    /// P13: a place resumes only the pull request it was saved for; the
    /// same route naming another (a renamed or transferred repository)
    /// opens without it.
    #[test]
    fn a_place_resumes_only_its_own_pull_request() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let saved = checkpoint(&pull(), header_anchor("src/a.rs"), None, now);
        assert!(names_this_pull(&saved, &pull()));
        let other = PullIdentity {
            node_id: "PR_other".into(),
            ..pull()
        };
        assert!(!names_this_pull(&saved, &other));
    }

    /// P2: Reload and Load latest rebuild the code at its top. What the
    /// visit chose before is kept; the rebuilt view's own landing is not.
    #[test]
    fn a_rebuild_keeps_the_place_chosen_before_it() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let file7 = checkpoint(
            &pull(),
            line_anchor("src/g.rs", Side::New, 70, None),
            None,
            now,
        );
        let mut visit = Visit {
            threads_visited: true,
            ..Visit::default()
        };
        visit.moved_in_code();
        let (kept, after) = after_rebuild(&visit, Some(file7.clone())).unwrap();
        assert_eq!(kept.anchor, file7.anchor);
        assert!(!after.replaces_saved() && after.threads_visited);
        // Back, without touching the rebuilt code: file 7, not the top.
        let top = || Some(checkpoint(&pull(), header_anchor("src/a.rs"), None, now));
        let saved = visit_place(Some(&kept), &after, None, top).unwrap();
        assert_eq!(saved.anchor, file7.anchor);
        // An unmoved visit has nothing of its own to keep.
        assert!(after_rebuild(&Visit::default(), Some(file7)).is_none());
    }

    /// P3: any move in the code replaces the thread target.
    #[test]
    fn a_move_in_the_code_replaces_the_thread() {
        let mut visit = Visit::default();
        visit.open_thread("T", ThreadOpen::Chosen, true);
        visit.moved_in_code();
        assert_eq!(visit.thread, None);
        assert!(visit.moved && visit.replaces_saved() && visit.threads_visited);
    }

    #[test]
    fn recent_ages_count_days_past_two() {
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let ago = |secs: i64| age(now - chrono::Duration::seconds(secs), now);
        assert_eq!(ago(180), "3m ago");
        assert_eq!(ago(8_100), "2h 15m ago");
        assert_eq!(ago(3 * 86_400 + 60), "3d ago");
        // A clock that moved backwards is never "in the future".
        assert_eq!(age(now + chrono::Duration::seconds(60), now), age(now, now));
    }

    #[test]
    fn runs_break_at_gaps_and_keep_sides_apart() {
        let lines = [
            (Side::Old, 10),
            (Side::New, 10),
            (Side::Old, 11),
            (Side::New, 11),
            (Side::New, 12),
            (Side::Old, 40),
            (Side::New, 41),
        ];
        assert_eq!(
            side_runs(lines.into_iter()),
            vec![
                (Side::Old, 10, 11),
                (Side::New, 10, 12),
                (Side::Old, 40, 40),
                (Side::New, 41, 41),
            ]
        );
    }

    #[test]
    fn a_whole_diff_header_names_both_blobs() {
        let text = "diff --git a/x.rs b/x.rs\nindex 3f2a9c1..b4d5e6f 100644\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\n";
        let file = &DiffFile::parse(text).unwrap()[0];
        assert_eq!(
            header_blobs(file),
            (Some("3f2a9c1".into()), Some("b4d5e6f".into()))
        );
        // A new file's old side is all zeros: no blob.
        let added = "diff --git a/y.rs b/y.rs\nnew file mode 100644\nindex 0000000..b4d5e6f\n--- /dev/null\n+++ b/y.rs\n@@ -0,0 +1 @@\n+b\n";
        let file = &DiffFile::parse(added).unwrap()[0];
        assert_eq!(header_blobs(file).0, None);
    }

    #[test]
    fn a_recent_entry_names_its_path_when_known() {
        let mut pull = pull();
        pull.head_oid = String::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        let place = checkpoint(&pull, header_anchor("src/a.rs"), None, now);
        assert_eq!(
            place.head_oid, None,
            "an unknown commit is not saved as one"
        );
        assert_eq!(
            recent_label(&place, '#', "2d ago"),
            "tools/demo #42 \u{b7} src/a.rs \u{b7} 2d ago"
        );
    }

    fn listed(path: &str, version: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: None,
            kind: prmarmot_core::reader::patch::ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: prmarmot_core::reader::files::FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: version.map(str::to_owned),
        }
    }

    #[test]
    fn marking_viewed_saves_a_mark_unmarking_removes_it_and_the_cap_refuses() {
        let mut viewed = HashSet::new();
        let mut marks = Vec::new();
        let mut unviewed = Vec::new();
        let a = listed("a.rs", Some("1111111"));
        let a_mark = viewed::mark("a.rs", Some("1111111")).unwrap();
        let mut toggle =
            |viewed: &mut HashSet<String>, marks: &mut Vec<String>, entry: &FileEntry| {
                toggle_mark(viewed, marks, &mut unviewed, &HashSet::new(), entry)
            };
        assert_eq!(toggle(&mut viewed, &mut marks, &a), Toggle::Marked);
        assert!(viewed.contains("a.rs"));
        assert_eq!(marks, vec![a_mark.clone()]);
        assert_eq!(toggle(&mut viewed, &mut marks, &a), Toggle::Unmarked);
        assert!(viewed.is_empty() && marks.is_empty());
        // No blob: viewed for this visit, nothing saved.
        let b = listed("b.rs", None);
        assert_eq!(toggle(&mut viewed, &mut marks, &b), Toggle::Marked);
        assert!(viewed.contains("b.rs") && marks.is_empty());
        for n in 1..viewed::MAX_VIEWED_FILES {
            toggle(
                &mut viewed,
                &mut marks,
                &listed(&format!("f{n}"), Some("2222222")),
            );
        }
        let over = listed("over.rs", Some("3333333"));
        assert_eq!(toggle(&mut viewed, &mut marks, &over), Toggle::Refused);
        assert!(!viewed.contains("over.rs"));
    }

    /// S5 (review 11fc2f9): the forge's marks never take the reader's
    /// room. A hundred seeds are viewed and folded but not saved (the forge
    /// keeps them, and they are read again on every open), so the reader's
    /// own mark still fits; unchecking a seed is the reader's decision and
    /// is saved.
    #[test]
    fn seeds_never_fill_the_room_the_readers_own_marks_need() {
        let entries: Vec<FileEntry> = (0..viewed::MAX_VIEWED_FILES + 1)
            .map(|n| listed(&format!("f{n}.rs"), Some("1111111")))
            .collect();
        let on_github: Vec<String> = entries[..viewed::MAX_VIEWED_FILES]
            .iter()
            .map(|e| e.path.clone())
            .collect();
        let mut marks = Vec::new();
        let mut unviewed = Vec::new();
        let settled = settle_viewed(
            &mut marks,
            &unviewed,
            &entries,
            &HashSet::new(),
            &HashSet::new(),
            Some(&on_github),
            None,
            true,
        );
        assert_eq!(settled.viewed.len(), viewed::MAX_VIEWED_FILES);
        assert_eq!(settled.seeded, settled.viewed);
        assert!(marks.is_empty(), "a seed is not saved");
        let mut viewed = settled.viewed;
        let last = &entries[viewed::MAX_VIEWED_FILES];
        assert_eq!(
            toggle_mark(
                &mut viewed,
                &mut marks,
                &mut unviewed,
                &settled.seeded,
                last
            ),
            Toggle::Marked
        );
        assert_eq!(marks.len(), 1);
        assert_eq!(
            toggle_mark(
                &mut viewed,
                &mut marks,
                &mut unviewed,
                &settled.seeded,
                &entries[0]
            ),
            Toggle::Unmarked
        );
        assert_eq!(unviewed.len(), 1, "the reader's uncheck is saved");
    }

    /// Q10: the cap is on what is saved, marks and unchecks together, so
    /// the save never drops one silently; saved marks for files not listed
    /// count too.
    #[test]
    fn marking_is_refused_when_the_saved_marks_and_unchecks_are_full() {
        let mut viewed = HashSet::new();
        // Marks for files on pages not loaded, and 40 unchecks: full.
        let mut marks: Vec<String> = (0..viewed::MAX_VIEWED_FILES - 40)
            .map(|n| viewed::mark(&format!("away{n}.rs"), Some("1111111")).unwrap())
            .collect();
        let mut unviewed: Vec<String> = (0..40)
            .map(|n| viewed::mark(&format!("no{n}.rs"), Some("2222222")).unwrap())
            .collect();
        let one = listed("one.rs", Some("3333333"));
        assert_eq!(
            toggle_mark(
                &mut viewed,
                &mut marks,
                &mut unviewed,
                &HashSet::new(),
                &one
            ),
            Toggle::Refused
        );
        assert_eq!(marks.len() + unviewed.len(), viewed::MAX_VIEWED_FILES);
        // Checking a file unchecked before frees its uncheck: room.
        let again = listed("no0.rs", Some("2222222"));
        assert_eq!(
            toggle_mark(
                &mut viewed,
                &mut marks,
                &mut unviewed,
                &HashSet::new(),
                &again
            ),
            Toggle::Marked
        );
        // GitHub's seed is not saved, so a full saved list never stops it.
        assert_eq!(
            viewed::seed(
                &["x.rs".into()],
                &[("x.rs", Some("4444444"))],
                &marks,
                &unviewed
            )
            .len(),
            1
        );
    }

    /// Q10: with every file listed, marks and unchecks for files that left
    /// the pull request are forgotten; with pages missing they stay.
    #[test]
    fn marks_for_files_that_left_go_once_the_list_is_complete() {
        let mut marks = vec![
            viewed::mark("here.rs", Some("1111111")).unwrap(),
            viewed::mark("gone.rs", Some("2222222")).unwrap(),
        ];
        let mut unviewed = vec![viewed::mark("left.rs", Some("3333333")).unwrap()];
        let entries = [listed("here.rs", Some("1111111"))];
        forget_unlisted(&mut marks, &mut unviewed, &entries, false);
        assert_eq!((marks.len(), unviewed.len()), (2, 1));
        forget_unlisted(&mut marks, &mut unviewed, &entries, true);
        assert_eq!(marks, [viewed::mark("here.rs", Some("1111111")).unwrap()]);
        assert!(unviewed.is_empty());
    }

    /// Hub 1166: an uncheck is remembered at its version, so GitHub's mark
    /// never re-checks it; checking again forgets the uncheck.
    #[test]
    fn unchecking_is_remembered_at_its_version_and_checking_forgets_it() {
        let (mut viewed, mut marks, mut unviewed) = (HashSet::new(), Vec::new(), Vec::new());
        let a = listed("a.rs", Some("1111111"));
        let a_mark = viewed::mark("a.rs", Some("1111111")).unwrap();
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &HashSet::new(), &a);
        assert!(unviewed.is_empty());
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &HashSet::new(), &a);
        assert_eq!(unviewed, vec![a_mark.clone()]);
        toggle_mark(&mut viewed, &mut marks, &mut unviewed, &HashSet::new(), &a);
        assert!(unviewed.is_empty() && marks == vec![a_mark]);
    }

    fn set(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    /// Q1: a rebuilt diff (Reload changes, Load latest) starts with every
    /// file open, so every file still viewed folds again; a file whose
    /// blob changed loses its tick and says so.
    #[test]
    fn a_rebuild_folds_every_viewed_file_again_and_unticks_a_changed_one() {
        let mut marks = vec![
            viewed::mark("a.rs", Some("1111111")).unwrap(),
            viewed::mark("b.rs", Some("2222222")).unwrap(),
        ];
        let entries = [
            listed("a.rs", Some("1111111")),
            listed("b.rs", Some("9999999")),
        ];
        let settled = settle_viewed(
            &mut marks,
            &[],
            &entries,
            &set(&["a.rs", "b.rs"]),
            &set(&[]),
            None,
            Some("a.rs"),
            true,
        );
        assert_eq!(settled.viewed, set(&["a.rs"]));
        assert_eq!(settled.changed, set(&["b.rs"]));
        assert_eq!(settled.fold, ["a.rs"]);
        assert_eq!(marks, [viewed::mark("a.rs", Some("1111111")).unwrap()]);
    }

    /// Q4: marks arriving later (GitHub's, or a Try again page) fold only
    /// the files they newly tick, never one already ticked (it may be open
    /// by hand) and never the file being read.
    #[test]
    fn a_later_settle_folds_only_newly_viewed_files_and_not_the_one_being_read() {
        let mut marks = vec![viewed::mark("a.rs", Some("1111111")).unwrap()];
        let entries = [
            listed("a.rs", Some("1111111")),
            listed("c.rs", Some("3333333")),
            listed("d.rs", Some("4444444")),
        ];
        let on_github = ["c.rs".to_owned(), "d.rs".to_owned()];
        let settled = settle_viewed(
            &mut marks,
            &[],
            &entries,
            &set(&["a.rs"]),
            &set(&[]),
            Some(&on_github),
            Some("d.rs"),
            false,
        );
        assert_eq!(settled.viewed, set(&["a.rs", "c.rs", "d.rs"]));
        assert_eq!(settled.fold, ["c.rs"]);
    }

    /// The "Changed since viewed" notes are rebuilt, not only added to: a
    /// file marked again, or no longer listed, drops its note.
    #[test]
    fn changed_notes_last_until_the_file_is_marked_again_or_leaves() {
        let mut marks = vec![viewed::mark("again.rs", Some("5555555")).unwrap()];
        let entries = [
            listed("again.rs", Some("5555555")),
            listed("still.rs", Some("6666666")),
        ];
        let settled = settle_viewed(
            &mut marks,
            &[],
            &entries,
            &set(&["again.rs"]),
            &set(&["again.rs", "still.rs", "gone.rs"]),
            None,
            None,
            false,
        );
        assert_eq!(settled.changed, set(&["still.rs"]));
    }

    #[test]
    fn a_saved_mark_folds_its_file_until_the_blob_changes() {
        let mut marks = vec![
            viewed::mark("same.rs", Some("1111111")).unwrap(),
            viewed::mark("edited.rs", Some("2222222")).unwrap(),
            viewed::mark("elsewhere.rs", Some("3333333")).unwrap(),
        ];
        let entries = [
            listed("same.rs", Some("1111111aaaa")),
            listed("edited.rs", Some("9999999")),
            listed("session.rs", None),
            listed("plain.rs", Some("4444444")),
        ];
        let session: HashSet<String> = ["session.rs".to_owned()].into();
        let (kept, changed) = reconcile_marks(&mut marks, &entries, &session);
        assert_eq!(kept, ["same.rs", "session.rs"]);
        assert_eq!(changed, ["edited.rs"]);
        // The lost mark is gone; a mark for a file not listed stays.
        assert_eq!(
            marks,
            [
                viewed::mark("same.rs", Some("1111111")).unwrap(),
                viewed::mark("elsewhere.rs", Some("3333333")).unwrap(),
            ]
        );
    }
}

/// The desktop's Viewed rules against core's copy for the iPad
/// (`prmarmot_core::reader::marks`): the same ticks, notes, folds, seeds
/// and saved marks over generated scenarios.
#[cfg(test)]
mod marks_parity {
    use std::collections::HashSet;

    use prmarmot_core::reader::files::{FileEntry, FileState};
    use prmarmot_core::reader::marks;
    use prmarmot_core::reader::patch::ChangeKind;
    use prmarmot_core::reader::viewed::{self, MAX_VIEWED_FILES};

    /// A small deterministic generator: the same scenarios every run.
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
    }

    const PATHS: [&str; 6] = ["a.rs", "b.rs", "c/d.rs", "e.md", "f.toml", "g.lock"];
    const VERSIONS: [&str; 2] = ["1111111", "2222222"];

    fn entry(path: &str, version: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: version.map(str::to_owned),
        }
    }

    fn some_mark(rng: &mut Lcg) -> String {
        let path = PATHS[rng.next(PATHS.len() as u64) as usize];
        viewed::mark(path, Some(VERSIONS[rng.next(2) as usize])).unwrap()
    }

    fn subset(rng: &mut Lcg) -> HashSet<String> {
        PATHS
            .iter()
            .filter(|_| rng.next(3) == 0)
            .map(|p| (*p).to_owned())
            .collect()
    }

    #[test]
    fn settle_and_forget_agree() {
        let mut rng = Lcg(7);
        for round in 0..2_000 {
            let mut entries: Vec<FileEntry> = Vec::new();
            for p in PATHS {
                if rng.next(4) == 0 {
                    continue;
                }
                let version = match rng.next(3) {
                    0 => None,
                    v => Some(VERSIONS[v as usize - 1]),
                };
                entries.push(entry(p, version));
            }
            let marks: Vec<String> = (0..rng.next(5)).map(|_| some_mark(&mut rng)).collect();
            let unviewed: Vec<String> = (0..rng.next(3)).map(|_| some_mark(&mut rng)).collect();
            let before = subset(&mut rng);
            let changed_before = subset(&mut rng);
            let on_github: Option<Vec<String>> =
                rng.chance().then(|| subset(&mut rng).into_iter().collect());
            let current = rng.chance().then(|| PATHS[rng.next(6) as usize]);
            let fresh = rng.chance();
            let complete = rng.chance();

            let (mut d_marks, mut c_marks) = (marks.clone(), marks.clone());
            let d = super::settle_viewed(
                &mut d_marks,
                &unviewed,
                &entries,
                &before,
                &changed_before,
                on_github.as_deref(),
                current,
                fresh,
            );
            let c = marks::settle_viewed(
                &mut c_marks,
                &unviewed,
                &entries,
                &before,
                &changed_before,
                on_github.as_deref(),
                current,
                fresh,
            );
            assert_eq!(
                (&d.viewed, &d.changed, &d.fold, &d.seeded),
                (&c.viewed, &c.changed, &c.fold, &c.seeded),
                "round {round}"
            );
            assert_eq!(d_marks, c_marks, "round {round}");

            let (mut dm, mut du) = (marks.clone(), unviewed.clone());
            let (mut cm, mut cu) = (marks.clone(), unviewed.clone());
            super::forget_unlisted(&mut dm, &mut du, &entries, complete);
            marks::forget_unlisted(&mut cm, &mut cu, &entries, complete);
            assert_eq!((dm, du), (cm, cu), "round {round}");
        }
    }

    #[test]
    fn toggles_agree_up_to_the_cap() {
        let mut rng = Lcg(11);
        // Many files, so the cap is reached.
        let entries: Vec<FileEntry> = (0..MAX_VIEWED_FILES + 20)
            .map(|i| {
                let version = (i % 7 != 0).then_some(VERSIONS[i % 2]);
                entry(&format!("src/f{i:03}.rs"), version)
            })
            .collect();
        let seeded: HashSet<String> = entries.iter().take(3).map(|e| e.path.clone()).collect();
        let (mut dv, mut dm, mut du) = (HashSet::new(), Vec::new(), Vec::new());
        let (mut cv, mut cm, mut cu) = (HashSet::new(), Vec::new(), Vec::new());
        let mut refused = 0;
        // Every file in turn first, so the cap is reached, then at random.
        let steps = entries.len() + 1_500;
        for step in 0..steps {
            let at = match step.checked_sub(entries.len()) {
                None => step,
                Some(_) => rng.next(entries.len() as u64) as usize,
            };
            let d = super::toggle_mark(&mut dv, &mut dm, &mut du, &seeded, &entries[at]);
            let c = marks::toggle_mark(&mut cv, &mut cm, &mut cu, &seeded, &entries[at]);
            let same = matches!(
                (d, c),
                (super::Toggle::Marked, marks::Toggle::Marked)
                    | (super::Toggle::Unmarked, marks::Toggle::Unmarked)
                    | (
                        super::Toggle::UnmarkedThisVisit,
                        marks::Toggle::UnmarkedThisVisit
                    )
                    | (super::Toggle::Refused, marks::Toggle::Refused)
            );
            assert!(same, "step {step}: {d:?} / {c:?}");
            refused += usize::from(c == marks::Toggle::Refused);
            assert_eq!((&dv, &dm, &du), (&cv, &cm, &cu), "step {step}");
        }
        assert!(refused > 0, "the cap was reached");
    }
}
