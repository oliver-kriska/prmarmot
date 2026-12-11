//! Where a saved place reopens (spec R38–R42): exact only on evidence, then
//! a verified nearby change, then the file's start, then the first file, and
//! always a sentence saying which happened. Pure: the front end supplies what
//! the open comparison holds; nothing here fetches.

use super::copy;
use super::place::{AnchorKind, Place, Side};

/// The comparison now open.
#[derive(Debug, Clone, Copy)]
pub struct Current<'a> {
    pub base_ref: &'a str,
    pub base_oid: Option<&'a str>,
    pub head_oid: Option<&'a str>,
    /// Every file of the comparison is listed (no page still to come).
    pub complete: bool,
    /// "pull request" or the provider's own noun.
    pub noun: &'a str,
}

/// One listed file, as the reader holds it.
#[derive(Debug, Clone)]
pub struct FileFacts<'a> {
    pub path: &'a str,
    /// The path before a rename or copy GitHub reported.
    pub former_path: Option<&'a str>,
    /// Its code is on screen (admitted); otherwise only its header is.
    pub shown: bool,
    pub old_blob: Option<&'a str>,
    pub new_blob: Option<&'a str>,
    /// Each hunk's supplied lines on each side, as `(side, first, last)`.
    pub hunks: &'a [(Side, u32, u32)],
}

impl FileFacts<'_> {
    fn blob(&self, side: Side) -> Option<&str> {
        match side {
            Side::Old => self.old_blob,
            Side::New => self.new_blob,
        }
    }

    fn has_line(&self, side: Side, line: u32) -> bool {
        self.hunks
            .iter()
            .any(|&(s, first, last)| s == side && first <= line && line <= last)
    }

    /// The first line of the supplied hunk on `side` nearest to `line`.
    fn nearest(&self, side: Side, line: u32) -> Option<u32> {
        self.hunks
            .iter()
            .filter(|&&(s, ..)| s == side)
            .min_by_key(|&&(_, first, last)| {
                if line < first {
                    first - line
                } else {
                    line.saturating_sub(last)
                }
            })
            .map(|&(_, first, _)| first)
    }
}

/// The blob a file's header names on each side, from its first `index
/// a..b` line before the first hunk (whole diffs give abbreviated ids):
/// only an id of at least seven hex digits, not all zeros.
pub fn header_blobs(file_text: &str) -> (Option<String>, Option<String>) {
    for line in file_text.lines() {
        if line.starts_with("@@") {
            break;
        }
        let Some(rest) = line.strip_prefix("index ") else {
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

/// Where the reader lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// The saved line itself.
    Line { path: String, side: Side, line: u32 },
    /// A verified nearby change in the same file and side.
    Nearby { path: String, side: Side, line: u32 },
    /// The file's header.
    Header { path: String },
    /// The first file: the saved one is absent, or not loaded so far.
    FirstFile,
}

/// What is still pending, so the reader can offer the way to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    None,
    /// The file is listed but its code isn't loaded: Load file.
    File {
        path: String,
    },
    /// The file may be on a page not loaded yet: Load more files.
    Page,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    pub landing: Landing,
    pub pending: Pending,
    /// The comparison sentence (changed or retargeted), then the destination
    /// sentence; at most two, joined by a space where shown together.
    pub notices: Vec<String>,
    /// Whether the landing is the saved destination itself. Only an exact
    /// landing may be saved again without a deliberate move (R42).
    pub exact: bool,
}

/// Where `place` reopens in the comparison now open.
pub fn resume(place: &Place, current: Current<'_>, files: &[FileFacts<'_>]) -> Resume {
    let mut notices = Vec::new();
    let same = match (
        place.base_oid.as_deref(),
        place.head_oid.as_deref(),
        current.base_oid,
        current.head_oid,
    ) {
        (Some(b), Some(h), Some(cb), Some(ch)) => b == cb && h == ch,
        _ => false,
    };
    if place.base_ref != current.base_ref {
        notices.push(copy::now_targets(current.noun, current.base_ref));
    } else if !same {
        notices.push(copy::changed_since_you_stopped(current.noun));
    }
    let anchor = &place.anchor;
    // The file by its path, or the file a confirmed rename now names.
    let file = files.iter().find(|f| f.path == anchor.path).or_else(|| {
        files
            .iter()
            .find(|f| f.former_path.is_some_and(|former| former == anchor.path))
    });
    let Some(file) = file else {
        let (landing, pending, text) = if current.complete {
            (Landing::FirstFile, Pending::None, copy::RESUME_FILE_GONE)
        } else {
            (Landing::FirstFile, Pending::Page, copy::RESUME_FILE_NOT_YET)
        };
        notices.push(text.into());
        return Resume {
            landing,
            pending,
            notices,
            exact: false,
        };
    };
    let path = file.path.to_owned();
    let header = |notices: Vec<String>, exact: bool| Resume {
        landing: Landing::Header { path: path.clone() },
        pending: Pending::None,
        notices,
        exact,
    };
    let line_and_side = match (anchor.kind, anchor.side, anchor.line) {
        (AnchorKind::Header, ..) => None,
        (_, Some(side), Some(line)) => Some((side, line)),
        _ => None,
    };
    let Some((side, line)) = line_and_side else {
        notices.push(copy::resumed_at_file(&path));
        // A header on the same comparison is the saved destination.
        return header(notices, same && file.path == anchor.path);
    };
    if !file.shown {
        notices.push(copy::load_to_return_to(line));
        return Resume {
            landing: Landing::Header { path: path.clone() },
            pending: Pending::File { path },
            notices,
            exact: false,
        };
    }
    // The line is evidence only on this comparison, or on the same side
    // blob (a confirmed rename included): never a same-numbered line on
    // another revision (R40).
    let same_blob = match (anchor.blob.as_deref(), file.blob(side)) {
        (Some(saved), Some(now)) => same_object(saved, now),
        _ => false,
    };
    let renamed = file.path != anchor.path;
    if (same && !renamed) || same_blob {
        if file.has_line(side, line) {
            notices.push(copy::resumed_at_line(&path, line));
            return Resume {
                landing: Landing::Line { path, side, line },
                pending: Pending::None,
                notices,
                exact: true,
            };
        }
        // Same text on that side: a supplied hunk nearby is verified (R41).
        if let Some(near) = file.nearest(side, line) {
            notices.push(copy::resume_nearby(&path));
            return Resume {
                landing: Landing::Nearby {
                    path,
                    side,
                    line: near,
                },
                pending: Pending::None,
                notices,
                exact: false,
            };
        }
    }
    notices.push(copy::RESUME_FILE_CHANGED.into());
    header(notices, false)
}

/// Two object IDs name the same blob: equal, or one an abbreviation (at
/// least 7 hex digits, as git writes them) of the other.
fn same_object(a: &str, b: &str) -> bool {
    const MIN: usize = 7;
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.len() >= MIN && short.bytes().all(|c| c.is_ascii_hexdigit()) && long.starts_with(short)
}

/// Where a saved thread stands once threads are in (R39).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadResume {
    /// Held: reopen it.
    Found,
    /// Not among the threads loaded so far; more exist.
    NotYet,
    /// The list is complete and it isn't there.
    Gone,
}

impl ThreadResume {
    pub fn of(held: bool, complete: bool) -> Self {
        match (held, complete) {
            (true, _) => Self::Found,
            (false, false) => Self::NotYet,
            (false, true) => Self::Gone,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Found => copy::RESUMED_AT_THREAD,
            Self::NotYet => copy::THREAD_NOT_YET,
            Self::Gone => copy::THREAD_GONE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::place::Anchor;
    use chrono::{TimeZone, Utc};

    const HUNKS: &[(Side, u32, u32)] = &[(Side::New, 10, 20), (Side::New, 80, 90)];

    fn place(kind: AnchorKind, line: Option<u32>, blob: Option<&str>) -> Place {
        Place {
            pr_id: "PR_1".into(),
            repo: "tools/demo".into(),
            number: 42,
            inserted: 0,
            visited_at: Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap(),
            base_ref: "main".into(),
            base_oid: Some("b1".into()),
            head_oid: Some("h1".into()),
            anchor: Anchor {
                kind,
                path: "src/a.rs".into(),
                side: line.map(|_| Side::New),
                line,
                blob: blob.map(str::to_owned),
                renamed_from: None,
                thread_id: None,
            },
            threads_visit_cutoff: None,
            viewed: Vec::new(),
            unviewed: Vec::new(),
            finished_at: None,
        }
    }

    fn current(head: &str) -> Current<'static> {
        Current {
            base_ref: "main",
            base_oid: Some("b1"),
            head_oid: Some(if head == "h1" { "h1" } else { "h2" }),
            complete: true,
            noun: "pull request",
        }
    }

    fn file(path: &'static str, blob: Option<&'static str>) -> FileFacts<'static> {
        FileFacts {
            path,
            former_path: None,
            shown: true,
            old_blob: None,
            new_blob: blob,
            hunks: HUNKS,
        }
    }

    #[test]
    fn the_same_comparison_restores_the_exact_line() {
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            current("h1"),
            &[file("src/a.rs", None)],
        );
        assert!(r.exact);
        assert_eq!(
            r.landing,
            Landing::Line {
                path: "src/a.rs".into(),
                side: Side::New,
                line: 15
            }
        );
        assert_eq!(r.notices, vec!["Resumed at src/a.rs:15.".to_owned()]);
    }

    #[test]
    fn another_revision_needs_the_same_blob_not_the_same_number() {
        // Same number, another revision, no blob evidence: the file's start.
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            current("h2"),
            &[file("src/a.rs", Some("abcdef1"))],
        );
        assert_eq!(
            r.landing,
            Landing::Header {
                path: "src/a.rs".into()
            }
        );
        assert!(!r.exact);
        assert_eq!(
            r.notices,
            vec![
                "This pull request changed since you stopped.".to_owned(),
                "This file changed. Showing the start of its diff.".to_owned()
            ]
        );
        // The same blob carries the line across revisions.
        let r = resume(
            &place(AnchorKind::Line, Some(15), Some("abcdef1")),
            current("h2"),
            &[file("src/a.rs", Some("abcdef1"))],
        );
        assert!(r.exact);
    }

    /// A whole diff names blobs abbreviated, the files list in full: the
    /// same blob either way, as git itself reads an abbreviation.
    #[test]
    fn an_abbreviated_blob_is_the_same_blob() {
        let full = "3f2a9c1d0e8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f";
        let r = resume(
            &place(AnchorKind::Line, Some(15), Some("3f2a9c1")),
            current("h2"),
            &[file("src/a.rs", Some(full))],
        );
        assert!(r.exact);
        // Too short to identify anything.
        let r = resume(
            &place(AnchorKind::Line, Some(15), Some("3f2a")),
            current("h2"),
            &[file("src/a.rs", Some(full))],
        );
        assert!(!r.exact);
    }

    #[test]
    fn a_line_out_of_the_diff_lands_on_the_nearest_same_side_change() {
        let r = resume(
            &place(AnchorKind::Line, Some(70), Some("abcdef1")),
            current("h2"),
            &[file("src/a.rs", Some("abcdef1"))],
        );
        assert_eq!(
            r.landing,
            Landing::Nearby {
                path: "src/a.rs".into(),
                side: Side::New,
                line: 80
            }
        );
        assert!(r.notices[1].starts_with("Your line is no longer in the diff."));
    }

    #[test]
    fn a_confirmed_rename_carries_the_place() {
        let mut renamed = file("src/b.rs", Some("abcdef1"));
        renamed.former_path = Some("src/a.rs");
        let r = resume(
            &place(AnchorKind::Line, Some(15), Some("abcdef1")),
            current("h2"),
            &[renamed.clone()],
        );
        assert!(r.exact);
        // Without blob evidence a rename lands at the renamed file's start.
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            current("h1"),
            &[renamed],
        );
        assert_eq!(
            r.landing,
            Landing::Header {
                path: "src/b.rs".into()
            }
        );
    }

    #[test]
    fn a_file_not_loaded_or_not_listed_says_so() {
        let mut held = file("src/a.rs", None);
        held.shown = false;
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            current("h1"),
            &[held],
        );
        assert_eq!(
            r.pending,
            Pending::File {
                path: "src/a.rs".into()
            }
        );
        assert_eq!(
            r.notices,
            vec!["Load this file to return to line 15.".to_owned()]
        );
        let mut partial = current("h1");
        partial.complete = false;
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            partial,
            &[file("src/z.rs", None)],
        );
        assert_eq!(
            (r.landing.clone(), r.pending.clone()),
            (Landing::FirstFile, Pending::Page)
        );
        let r = resume(
            &place(AnchorKind::Line, Some(15), None),
            current("h1"),
            &[file("src/z.rs", None)],
        );
        assert_eq!(r.pending, Pending::None);
        assert_eq!(
            r.notices,
            vec!["Your previous file is no longer in this diff.".to_owned()]
        );
    }

    #[test]
    fn a_retarget_is_named_and_unknown_commits_never_count_as_the_same() {
        let mut moved = current("h1");
        moved.base_ref = "release";
        let r = resume(
            &place(AnchorKind::Header, None, None),
            moved,
            &[file("src/a.rs", None)],
        );
        assert_eq!(r.notices[0], "This pull request now targets release.");
        let mut unknown = place(AnchorKind::Line, Some(15), None);
        unknown.head_oid = None;
        let r = resume(&unknown, current("h1"), &[file("src/a.rs", None)]);
        assert!(!r.exact, "unknown IDs do not qualify for an exact restore");
    }

    #[test]
    fn a_saved_thread_is_found_pending_or_gone() {
        assert_eq!(ThreadResume::of(true, false), ThreadResume::Found);
        assert_eq!(
            ThreadResume::of(false, false).text(),
            "Your saved thread isn\u{2019}t in the threads loaded so far."
        );
        assert_eq!(
            ThreadResume::of(false, true).text(),
            "Your saved thread is no longer available here."
        );
    }
}
