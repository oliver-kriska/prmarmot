//! The reader's side of reading places (spec R35-R46): what a checkpoint
//! saves and what the resume policy is given. The policy itself is core's
//! (`prmarmot_core::reader::resume`); storage is `prmarmot_local`'s.

use chrono::{DateTime, Utc};
use gpui_component::diff::{DiffFile, DiffSide};
use prmarmot_core::reader::comparison::PullIdentity;
use prmarmot_core::reader::place::{Anchor, AnchorKind, Place, Side};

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
pub fn menu_label(place: &Place) -> String {
    let reference = format!("{} #{}", place.repo, place.number);
    if place.anchor.path.is_empty() {
        reference
    } else {
        format!("{reference} \u{b7} {}", place.anchor.path)
    }
}

pub fn recent_label(place: &Place, age: &str) -> String {
    let reference = format!("{} #{}", place.repo, place.number);
    match place.anchor.kind {
        AnchorKind::Header | AnchorKind::Line | AnchorKind::Thread
            if !place.anchor.path.is_empty() =>
        {
            format!("{reference} \u{b7} {} \u{b7} {age}", place.anchor.path)
        }
        _ => format!("{reference} \u{b7} {age}"),
    }
}

/// What one visit saves (R38, R42). Unmoved, a resumed place is kept
/// exactly (only its cutoff follows the visit), so an automatic landing
/// never replaces it; a fresh unmoved open saves what `here` names (its
/// first file). Moved, `here` is the new place.
pub fn visit_place(
    saved: Option<&Place>,
    moved: bool,
    cutoff: Option<DateTime<Utc>>,
    here: impl FnOnce() -> Option<Place>,
) -> Option<Place> {
    match saved {
        Some(saved) if !moved => {
            let mut place = saved.clone();
            place.threads_visit_cutoff = cutoff;
            Some(place)
        }
        _ => here(),
    }
}

/// What counts about a visit: whether the code was deliberately moved and
/// whether Threads were deliberately visited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Visit {
    pub moved: bool,
    pub threads_visited: bool,
}

impl Visit {
    /// After opening a thread: a deliberate open is a move and a visit
    /// (R39, R31); reopening a saved thread on resume is neither (R42).
    pub fn after_thread_open(self, deliberate: bool, lands_in_code: bool) -> Visit {
        if !deliberate {
            return self;
        }
        Visit {
            moved: self.moved || lands_in_code,
            threads_visited: true,
        }
    }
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
        assert!(recent_label(&place, "now").starts_with("tools/demo #42 "));
        let mut places = prmarmot_core::reader::place::Places::default();
        places.save(place, now);
        assert_eq!(places.marked(), ["PR_1"]);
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
        // Reopened and not moved: the saved line and thread stay, even
        // though resume landed nearby; only the visit cutoff follows.
        let kept = visit_place(Some(&saved), false, Some(now), landed).unwrap();
        assert_eq!(kept.anchor, saved.anchor);
        assert_eq!(kept.anchor.thread_id.as_deref(), Some("PRRT_1"));
        assert_eq!(kept.threads_visit_cutoff, Some(now));
        // Moved: the new place replaces it.
        let moved = visit_place(Some(&saved), true, None, landed).unwrap();
        assert_eq!(moved.anchor.line, Some(38));
        assert_eq!(moved.anchor.thread_id, None);
        // Nothing saved: the visit's own place.
        assert_eq!(
            visit_place(None, false, None, landed).unwrap().anchor.line,
            Some(38)
        );
    }

    #[test]
    fn reopening_a_saved_thread_is_neither_a_move_nor_a_visit() {
        let fresh = Visit::default();
        assert_eq!(fresh.after_thread_open(false, true), fresh);
        assert_eq!(
            fresh.after_thread_open(true, true),
            Visit {
                moved: true,
                threads_visited: true
            }
        );
        // Opened in Threads (no line in code): a visit, not a move.
        assert_eq!(
            fresh.after_thread_open(true, false),
            Visit {
                moved: false,
                threads_visited: true
            }
        );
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
            recent_label(&place, "2d ago"),
            "tools/demo #42 \u{b7} src/a.rs \u{b7} 2d ago"
        );
    }
}
