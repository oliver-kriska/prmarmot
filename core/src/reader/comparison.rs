//! What one reader shows: a pull request's All changes comparison, pinned to
//! the two commits its bytes describe, and where those bytes came from.

use super::patch::{ChangeKind, FilePatch};

/// The pull request as GitHub described it when the reader opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullIdentity {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    /// GitHub's stable node ID: the storage key for a reading place.
    pub node_id: String,
    pub title: String,
    pub html_url: String,
    pub state: PullState,
    /// Target branch and head branch names, for display.
    pub base_ref: String,
    pub head_ref: String,
    /// The target branch's commit and the head commit the comparison is
    /// between; the diff runs from their merge base to `head_oid`.
    pub base_oid: String,
    pub head_oid: String,
    /// GitHub's count of changed files, before anything is fetched.
    pub changed_files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    Open,
    Closed,
    Merged,
}

/// Two comparisons are the same revision only when both commits match;
/// equal branch names or times prove nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Revision {
    pub base_oid: String,
    pub head_oid: String,
}

impl PullIdentity {
    pub fn revision(&self) -> Revision {
        Revision {
            base_oid: self.base_oid.clone(),
            head_oid: self.head_oid.clone(),
        }
    }

    /// `owner/name#12`.
    pub fn reference(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

/// How the reader knows its bytes describe [`PullIdentity::revision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    /// Requested by the two commit IDs: the response cannot describe others.
    Pinned,
    /// Paged by pull request number; the head was the same before the first
    /// page and after the last one.
    HeadUnchanged,
    /// Paged by pull request number and not yet bracketed.
    Unverified,
}

/// One file from the paged files list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    pub former_path: Option<String>,
    pub kind: ChangeKind,
    pub additions: usize,
    pub deletions: usize,
    /// The new side's blob, when GitHub gave one.
    pub blob: Option<String>,
    /// Hunks only, without file headers; absent for files GitHub held back.
    pub patch: Option<String>,
}

impl ManifestFile {
    /// The patch as a one-file git diff, so the same parser reads both
    /// sources. Headers come from the manifest's own fields; nothing is
    /// invented beyond them. `None` without a patch.
    pub fn to_git_diff(&self) -> Option<String> {
        let patch = self.patch.as_deref()?;
        let old_path = self.former_path.as_deref().unwrap_or(&self.path);
        let old = |prefix: &str| git_path(prefix, old_path);
        let new = |prefix: &str| git_path(prefix, &self.path);
        let mut text = String::with_capacity(patch.len() + 4 * self.path.len() + 64);
        text.push_str(&format!("diff --git {} {}\n", old("a/"), new("b/")));
        match self.kind {
            ChangeKind::Added => {
                text.push_str("new file mode 100644\n");
                text.push_str(&format!("--- /dev/null\n+++ {}\n", new("b/")));
            }
            ChangeKind::Removed => {
                text.push_str("deleted file mode 100644\n");
                text.push_str(&format!("--- {}\n+++ /dev/null\n", old("a/")));
            }
            _ => {
                if old_path != self.path {
                    let verb = if self.kind == ChangeKind::Copied {
                        "copy"
                    } else {
                        "rename"
                    };
                    text.push_str(&format!("{verb} from {}\n{verb} to {}\n", old(""), new("")));
                }
                if !patch.is_empty() {
                    text.push_str(&format!("--- {}\n+++ {}\n", old("a/"), new("b/")));
                }
            }
        }
        text.push_str(patch);
        if !patch.is_empty() && !patch.ends_with('\n') {
            text.push('\n');
        }
        Some(text)
    }
}

/// A path as git writes it in a diff: C-quoted when it holds a quote, a
/// backslash or a control character, so the parser reads it back whole.
pub(crate) fn git_path(prefix: &str, path: &str) -> String {
    if !path
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return format!("{prefix}{path}");
    }
    let mut quoted = String::with_capacity(path.len() + prefix.len() + 4);
    quoted.push('"');
    quoted.push_str(prefix);
    for c in path.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_control() => {
                let mut buf = [0; 4];
                for byte in c.encode_utf8(&mut buf).bytes() {
                    quoted.push_str(&format!("\\{byte:03o}"));
                }
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The comparison's files, in the order the reader lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// One diff for every file: the text and where each file lies in it.
    Whole { text: String, files: Vec<FilePatch> },
    /// Paged files, appended batch by batch.
    Manifest {
        files: Vec<ManifestFile>,
        /// Every page up to GitHub's last one has arrived.
        complete: bool,
    },
}

/// Sort a new batch by full path and append it, so destinations already
/// listed never move (spec R10).
pub fn append_sorted<T>(list: &mut Vec<T>, mut batch: Vec<T>, path: impl Fn(&T) -> &str) {
    batch.sort_by(|a, b| path(a).cmp(path(b)));
    list.extend(batch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::patch::scan;

    fn manifest(kind: ChangeKind, former: Option<&str>, patch: Option<&str>) -> ManifestFile {
        ManifestFile {
            path: "src/new.rs".into(),
            former_path: former.map(str::to_owned),
            kind,
            additions: 1,
            deletions: 1,
            blob: None,
            patch: patch.map(str::to_owned),
        }
    }

    #[test]
    fn a_manifest_patch_scans_as_the_same_file() {
        let cases = [
            (ChangeKind::Modified, None, "@@ -1 +1 @@\n-a\n+b"),
            (ChangeKind::Added, None, "@@ -0,0 +1 @@\n+b\n"),
            (ChangeKind::Removed, None, "@@ -1 +0,0 @@\n-a\n"),
            (
                ChangeKind::Renamed,
                Some("src/old.rs"),
                "@@ -1 +1 @@\n-a\n+b\n",
            ),
        ];
        for (kind, former, patch) in cases {
            let file = manifest(kind, former, Some(patch));
            let text = file.to_git_diff().unwrap();
            let scanned = scan(&text);
            assert_eq!(scanned.len(), 1, "{text}");
            assert_eq!(scanned[0].kind, kind, "{text}");
            assert_eq!(scanned[0].path, "src/new.rs");
            assert_eq!(scanned[0].former_path.as_deref(), former);
            assert!(text.ends_with('\n'));
        }
    }

    #[test]
    fn a_copy_stays_a_copy_and_an_odd_path_survives_the_round_trip() {
        let copy = manifest(
            ChangeKind::Copied,
            Some("src/old.rs"),
            Some("@@ -1 +1 @@\n-a\n+b\n"),
        );
        let scanned = scan(&copy.to_git_diff().unwrap());
        assert_eq!(scanned[0].kind, ChangeKind::Copied);
        assert_eq!(scanned[0].former_path.as_deref(), Some("src/old.rs"));

        for path in [
            "dir/line\nbreak.rs",
            "dir/quote\"d.rs",
            "dir/back\\slash.rs",
            "dir/trailing .rs ",
        ] {
            let mut file = manifest(ChangeKind::Modified, None, Some("@@ -1 +1 @@\n-a\n+b\n"));
            file.path = path.into();
            let text = file.to_git_diff().unwrap();
            let scanned = scan(&text);
            assert_eq!(scanned.len(), 1, "{text}");
            assert_eq!(scanned[0].path, path, "{text}");
        }
    }

    #[test]
    fn a_rename_without_content_has_no_hunk_headers() {
        let file = manifest(ChangeKind::Renamed, Some("src/old.rs"), Some(""));
        let scanned = scan(&file.to_git_diff().unwrap());
        assert!(scanned[0].is_metadata_only());
        assert_eq!(scanned[0].former_path.as_deref(), Some("src/old.rs"));
        assert!(manifest(ChangeKind::Modified, None, None)
            .to_git_diff()
            .is_none());
    }

    #[test]
    fn a_new_batch_is_sorted_and_appended_after_the_old_one() {
        let mut list = vec!["b", "z"];
        append_sorted(&mut list, vec!["c", "a"], |s| s);
        assert_eq!(list, vec!["b", "z", "a", "c"]);
    }

    #[test]
    fn revisions_compare_both_commits() {
        let a = Revision {
            base_oid: "1".into(),
            head_oid: "2".into(),
        };
        let mut b = a.clone();
        assert_eq!(a, b);
        b.base_oid = "3".into();
        assert_ne!(
            a, b,
            "a moved target with the same head is another comparison"
        );
    }
}
