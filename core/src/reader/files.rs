//! The reader's file list: one entry per changed file, in the order the list
//! and the stream share (spec R10), with what the header says about it and
//! how the list is filtered and stepped through. Presentation-neutral; the
//! wording here is shared by both front ends (spec §5, owner C).

use super::admission::{Admission, Deferred, Withheld};
use super::patch::ChangeKind;

/// Whether a file's code is in the reader, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    /// Admitted and handed to the renderer.
    Shown,
    /// A header with Load file (soft limit or name pattern).
    Deferred(Deferred),
    /// A header with a reason and the browser route.
    Withheld(Withheld),
    /// Admitted, but the renderer could not read its patch.
    Unsupported,
}

impl From<Admission> for FileState {
    fn from(admission: Admission) -> Self {
        match admission {
            Admission::Admit => FileState::Shown,
            Admission::Defer(reason) => FileState::Deferred(reason),
            Admission::Withhold(reason) => FileState::Withheld(reason),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    /// The path before a rename or copy.
    pub former_path: Option<String>,
    pub kind: ChangeKind,
    pub additions: usize,
    pub deletions: usize,
    pub state: FileState,
    /// No hunks and not binary: a rename, copy, mode or empty-file change.
    pub metadata_only: bool,
    /// Only the file's mode changed.
    pub mode_changed: bool,
    /// Its blob, for Viewed marks ([`super::viewed`]); `None` when unknown.
    pub version: Option<String>,
}

impl FileEntry {
    /// The sentence a header shows in place of code, if any.
    pub fn note(&self) -> Option<String> {
        match self.state {
            FileState::Deferred(reason) => Some(reason.text().to_owned()),
            FileState::Withheld(reason) => Some(reason.text().to_owned()),
            FileState::Unsupported => Some(super::copy::UNSUPPORTED_PATCH.to_owned()),
            FileState::Shown if self.metadata_only => Some(metadata_note(self)),
            FileState::Shown => None,
        }
    }

    /// Load file is offered only where loading could succeed.
    pub fn loadable(&self) -> bool {
        matches!(self.state, FileState::Deferred(_))
    }
}

fn metadata_note(entry: &FileEntry) -> String {
    match (&entry.former_path, entry.kind) {
        (Some(former), ChangeKind::Renamed) => {
            format!("Renamed from {former}. No content changes.")
        }
        (Some(former), ChangeKind::Copied) => format!("Copied from {former}. No content changes."),
        _ if entry.mode_changed => FILE_MODE_CHANGED.to_owned(),
        _ => NO_CONTENT_CHANGES.to_owned(),
    }
}

pub const FILE_MODE_CHANGED: &str = "File permissions changed.";
pub const NO_CONTENT_CHANGES: &str = "No content changes.";

/// Added; Modified; Removed; Renamed; Copied.
pub fn kind_label(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "Added",
        ChangeKind::Modified => "Modified",
        ChangeKind::Removed => "Removed",
        ChangeKind::Renamed => "Renamed",
        ChangeKind::Copied => "Copied",
    }
}

/// "Renamed from {path}." for a header that also shows code.
pub fn former_path_text(entry: &FileEntry) -> Option<String> {
    let former = entry.former_path.as_ref()?;
    Some(match entry.kind {
        ChangeKind::Copied => format!("Copied from {former}."),
        _ => format!("Renamed from {former}."),
    })
}

/// "+12 −3", with a true minus sign; known counts only.
pub fn counts_text(additions: usize, deletions: usize) -> String {
    format!("+{additions} \u{2212}{deletions}")
}

/// Entries whose current or former full path contains `query`, ignoring
/// case (spec R12). An empty query keeps every entry. Indices are in list
/// order.
pub fn filter(entries: &[FileEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            query.is_empty()
                || entry.path.to_lowercase().contains(&query)
                || entry
                    .former_path
                    .as_ref()
                    .is_some_and(|former| former.to_lowercase().contains(&query))
        })
        .map(|(index, _)| index)
        .collect()
}

/// "No loaded files match “{query}”."
pub fn no_match_text(query: &str) -> String {
    format!("No loaded files match \u{201c}{}\u{201d}.", query.trim())
}

/// Previous/Next file: steps from `current`, stopping at the ends rather
/// than wrapping (spec R15). With no current file, Next is the first file
/// and Previous the last.
pub fn step(len: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match (current, forward) {
        (None, true) => Some(0),
        (None, false) => Some(len - 1),
        (Some(at), true) => (at + 1 < len).then_some(at + 1),
        (Some(at), false) => at.checked_sub(1),
    }
}

/// A header-only diff for a file whose code is not in the reader, so the
/// renderer still lists it once, in order, under its own header (spec R10).
/// It carries no hunks and no counts of its own; the header shows the
/// entry's.
pub fn placeholder_diff(entry: &FileEntry) -> String {
    use super::comparison::git_path;
    let old = entry.former_path.as_deref().unwrap_or(&entry.path);
    let mut text = format!(
        "diff --git {} {}\n",
        git_path("a/", old),
        git_path("b/", &entry.path)
    );
    match entry.kind {
        ChangeKind::Added => {
            text.push_str("new file mode 100644\n--- /dev/null\n");
            text.push_str(&format!("+++ {}\n", git_path("b/", &entry.path)));
        }
        ChangeKind::Removed => {
            text.push_str("deleted file mode 100644\n");
            text.push_str(&format!("--- {}\n+++ /dev/null\n", git_path("a/", old)));
        }
        kind => {
            if old != entry.path {
                let verb = if kind == ChangeKind::Copied {
                    "copy"
                } else {
                    "rename"
                };
                text.push_str(&format!(
                    "{verb} from {}\n{verb} to {}\n",
                    git_path("", old),
                    git_path("", &entry.path)
                ));
            }
            text.push_str(&format!(
                "--- {}\n+++ {}\n",
                git_path("a/", old),
                git_path("b/", &entry.path)
            ));
        }
    }
    text
}

/// The file name at the end of a path, for a narrow list.
pub fn short_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The parent folders a header shows beside a file's name (hub 1165 B4,
/// adopted in hub 1198 #4): the fewest trailing folders that tell this path
/// apart from every other listed path with the same name, and at least its
/// own folder. Empty at the root. The full path stays reachable from the
/// header.
pub fn distinguishing_parent<'a>(path: &'a str, listed: &[&str]) -> &'a str {
    let Some((parent, name)) = path.rsplit_once('/') else {
        return "";
    };
    let folders = |p: &'a str| p.split('/').rev();
    let rivals: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|other| *other != path && short_name(other) == name)
        .map(|other| other.rsplit_once('/').map_or("", |(dir, _)| dir))
        .collect();
    let depth = parent.split('/').count();
    for k in 1..depth {
        let mine: Vec<&str> = folders(parent).take(k).collect();
        let clash = rivals.iter().any(|dir| {
            let theirs: Vec<&str> = dir
                .split('/')
                .rev()
                .filter(|f| !f.is_empty())
                .take(k)
                .collect();
            theirs == mine
        });
        if !clash {
            // The last k folders, as a slice of the path itself.
            let start = parent
                .rmatch_indices('/')
                .nth(k - 1)
                .map_or(0, |(ix, _)| ix + 1);
            return &parent[start..];
        }
    }
    parent
}

/// [`distinguishing_parent`] for every listed path at once, in order:
/// each path is compared only with the paths sharing its name, so a
/// listing costs one pass, not one pass per header.
pub fn distinguishing_parents<'a>(paths: &[&'a str]) -> Vec<&'a str> {
    let mut by_name: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for path in paths {
        by_name.entry(short_name(path)).or_default().push(path);
    }
    paths
        .iter()
        .map(|path| distinguishing_parent(path, &by_name[short_name(path)]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review nit (11fc2f9): the headers' parents come from one pass over
    /// the listing, and say what the per-path rule says.
    #[test]
    fn every_parent_at_once_matches_each_alone() {
        let listed = [
            "src/a/mod.rs",
            "src/b/mod.rs",
            "lib/x/b/mod.rs",
            "README.md",
            "docs/README.md",
            "src/one.rs",
        ];
        let each: Vec<&str> = listed
            .iter()
            .map(|p| distinguishing_parent(p, &listed))
            .collect();
        assert_eq!(distinguishing_parents(&listed), each);
    }

    #[test]
    fn a_header_shows_the_fewest_parents_that_tell_a_file_apart() {
        let listed = [
            "core/src/reader/copy.rs",
            "src/reader/copy.rs",
            "src/app.rs",
            "core/src/lib.rs",
            "local/src/lib.rs",
            "a/x/mod.rs",
            "b/x/mod.rs",
            "README.md",
        ];
        let parent = |p| distinguishing_parent(p, &listed);
        assert_eq!(parent("src/app.rs"), "src", "unique name: its own folder");
        assert_eq!(parent("README.md"), "", "at the root");
        assert_eq!(parent("core/src/lib.rs"), "core/src");
        assert_eq!(parent("local/src/lib.rs"), "local/src");
        assert_eq!(parent("core/src/reader/copy.rs"), "core/src/reader");
        assert_eq!(parent("src/reader/copy.rs"), "src/reader");
        assert_eq!(parent("a/x/mod.rs"), "a/x");
        // A name listed once more at the root needs no extra folder.
        assert_eq!(
            distinguishing_parent("lib/a.rs", &["lib/a.rs", "a.rs"]),
            "lib"
        );
    }

    fn entry(path: &str, former: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: former.map(str::to_owned),
            kind: if former.is_some() {
                ChangeKind::Renamed
            } else {
                ChangeKind::Modified
            },
            additions: 3,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: None,
        }
    }

    #[test]
    fn the_filter_matches_current_or_former_paths_ignoring_case() {
        let list = vec![
            entry("src/Retry.rs", None),
            entry("src/net/client.rs", Some("src/http/Client.rs")),
            entry("README.md", None),
        ];
        assert_eq!(filter(&list, "retry"), vec![0]);
        assert_eq!(filter(&list, "HTTP/"), vec![1]);
        assert_eq!(filter(&list, "  "), vec![0, 1, 2]);
        assert!(filter(&list, "nothing").is_empty());
        assert_eq!(no_match_text(" x "), "No loaded files match “x”.");
    }

    #[test]
    fn stepping_stops_at_the_ends() {
        assert_eq!(step(3, None, true), Some(0));
        assert_eq!(step(3, None, false), Some(2));
        assert_eq!(step(3, Some(2), true), None);
        assert_eq!(step(3, Some(0), false), None);
        assert_eq!(step(3, Some(1), true), Some(2));
        assert_eq!(step(0, None, true), None);
    }

    #[test]
    fn a_header_says_why_code_is_missing_and_never_offers_a_futile_load() {
        let mut held = entry("Cargo.lock", None);
        held.state = FileState::Deferred(Deferred::Lockfile);
        assert_eq!(
            held.note().as_deref(),
            Some("Lockfile. Changes are hidden.")
        );
        assert!(held.loadable());
        held.state = FileState::Withheld(Withheld::Binary);
        assert_eq!(held.note().as_deref(), Some("Binary file. No text diff."));
        assert!(!held.loadable());

        let mut moved = entry("b.rs", Some("a.rs"));
        moved.metadata_only = true;
        assert_eq!(
            moved.note().as_deref(),
            Some("Renamed from a.rs. No content changes.")
        );
        let mut mode = entry("run.sh", None);
        mode.metadata_only = true;
        mode.mode_changed = true;
        assert_eq!(mode.note().as_deref(), Some(FILE_MODE_CHANGED));
        assert_eq!(entry("x", None).note(), None);
        assert_eq!(counts_text(12, 3), "+12 −3");
        assert_eq!(short_name("a/b/c.rs"), "c.rs");
    }

    #[test]
    fn a_placeholder_reads_back_as_the_same_file_without_code() {
        use crate::reader::patch::scan;
        let mut cases = vec![entry("src/a b.rs", None), entry("new.rs", Some("old.rs"))];
        let mut added = entry("dir/q\"uote.rs", None);
        added.kind = ChangeKind::Added;
        cases.push(added);
        let mut removed = entry("gone.rs", None);
        removed.kind = ChangeKind::Removed;
        cases.push(removed);
        for case in cases {
            let text = placeholder_diff(&case);
            let scanned = scan(&text);
            assert_eq!(scanned.len(), 1, "{text}");
            assert_eq!(scanned[0].path, case.path, "{text}");
            assert_eq!(scanned[0].kind, case.kind, "{text}");
            assert!(!scanned[0].has_hunks);
        }
    }
}
