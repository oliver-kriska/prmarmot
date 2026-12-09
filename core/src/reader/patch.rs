//! A cheap first pass over a whole git diff, before any of it reaches the
//! diff widget: where each file's text starts and ends, what kind of change
//! it is, and how big it is. Nothing is copied; a [`FilePatch`] is a range
//! into the response plus the facts admission needs.

use std::ops::Range;

/// What a file's header says happened to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
    Renamed,
    Copied,
}

/// One file's part of a whole diff, measured without parsing its hunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    /// The new path, or the old one for a removed file.
    pub path: String,
    /// The path before a rename or copy.
    pub former_path: Option<String>,
    pub kind: ChangeKind,
    /// Byte range of this file's text (from its `diff --git` line) in the
    /// response, so admitted files can be handed on without copying others.
    pub range: Range<usize>,
    pub additions: usize,
    pub deletions: usize,
    /// Lines inside hunks: context, added and removed.
    pub hunk_lines: usize,
    /// The longest line in this file's text, in bytes.
    pub longest_line: usize,
    /// "Binary files … differ" or a `GIT binary patch`.
    pub binary: bool,
    /// Only a mode change: no hunks and no binary marker.
    pub mode_changed: bool,
    pub has_hunks: bool,
    /// The file's blob for Viewed marks, from its `index` line.
    pub version: Option<String>,
}

impl FilePatch {
    pub fn bytes(&self) -> usize {
        self.range.end - self.range.start
    }

    /// Header-only: a rename without content changes, a mode change, an
    /// empty added or removed file.
    pub fn is_metadata_only(&self) -> bool {
        !self.has_hunks && !self.binary
    }
}

/// Split `diff` at its `diff --git` lines. Text before the first one is
/// ignored; a diff without any yields no files.
pub fn scan(diff: &str) -> Vec<FilePatch> {
    let mut files = Vec::new();
    let mut current: Option<Builder> = None;
    let mut offset = 0;
    for line in diff.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let text = line.trim_end_matches(['\n', '\r']);
        if let Some(rest) = text.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                files.push(done.finish(start));
            }
            current = Some(Builder::new(start, rest));
            continue;
        }
        if let Some(file) = current.as_mut() {
            file.line(text, line.len());
        }
    }
    if let Some(done) = current.take() {
        files.push(done.finish(diff.len()));
    }
    files
}

struct Builder {
    start: usize,
    header_paths: Option<(String, String)>,
    old_path: Option<String>,
    new_path: Option<String>,
    rename_from: Option<String>,
    rename_to: Option<String>,
    copy_from: Option<String>,
    copy_to: Option<String>,
    new_file: bool,
    deleted_file: bool,
    mode_change: bool,
    in_hunk: bool,
    additions: usize,
    deletions: usize,
    hunk_lines: usize,
    longest_line: usize,
    binary: bool,
    has_hunks: bool,
    index: Option<String>,
}

impl Builder {
    fn new(start: usize, header: &str) -> Self {
        Self {
            start,
            header_paths: split_header(header),
            old_path: None,
            new_path: None,
            rename_from: None,
            rename_to: None,
            copy_from: None,
            copy_to: None,
            new_file: false,
            deleted_file: false,
            mode_change: false,
            in_hunk: false,
            additions: 0,
            deletions: 0,
            hunk_lines: 0,
            longest_line: 0,
            binary: false,
            has_hunks: false,
            index: None,
        }
    }

    fn line(&mut self, text: &str, raw_len: usize) {
        self.longest_line = self.longest_line.max(raw_len);
        if text.starts_with("@@") {
            self.in_hunk = true;
            self.has_hunks = true;
            return;
        }
        if self.in_hunk {
            match text.as_bytes().first() {
                Some(b'+') => {
                    self.additions += 1;
                    self.hunk_lines += 1;
                }
                Some(b'-') => {
                    self.deletions += 1;
                    self.hunk_lines += 1;
                }
                Some(b' ') | None => self.hunk_lines += 1,
                // "\ No newline at end of file" belongs to the line before.
                _ => {}
            }
            return;
        }
        if let Some(path) = text.strip_prefix("--- ") {
            self.old_path = side_path(path, "a/");
        } else if let Some(path) = text.strip_prefix("+++ ") {
            self.new_path = side_path(path, "b/");
        } else if let Some(path) = text.strip_prefix("rename from ") {
            self.rename_from = Some(unquote(path));
        } else if let Some(path) = text.strip_prefix("rename to ") {
            self.rename_to = Some(unquote(path));
        } else if let Some(path) = text.strip_prefix("copy from ") {
            self.copy_from = Some(unquote(path));
        } else if let Some(path) = text.strip_prefix("copy to ") {
            self.copy_to = Some(unquote(path));
        } else if text.starts_with("new file mode") {
            self.new_file = true;
        } else if text.starts_with("deleted file mode") {
            self.deleted_file = true;
        } else if text.starts_with("old mode") || text.starts_with("new mode") {
            self.mode_change = true;
        } else if let Some(pair) = text.strip_prefix("index ") {
            self.index = Some(pair.to_owned());
        } else if text.starts_with("Binary files ") || text == "GIT binary patch" {
            self.binary = true;
        }
    }

    fn finish(self, end: usize) -> FilePatch {
        let (header_old, header_new) = self.header_paths.clone().unzip();
        let kind = if self.rename_to.is_some() {
            ChangeKind::Renamed
        } else if self.copy_to.is_some() {
            ChangeKind::Copied
        } else if self.new_file {
            ChangeKind::Added
        } else if self.deleted_file {
            ChangeKind::Removed
        } else {
            ChangeKind::Modified
        };
        let new = self
            .rename_to
            .clone()
            .or(self.copy_to.clone())
            .or(self.new_path.clone())
            .or(header_new);
        let old = self
            .rename_from
            .clone()
            .or(self.copy_from.clone())
            .or(self.old_path.clone())
            .or(header_old);
        let path = match kind {
            ChangeKind::Removed => old.clone().or(new.clone()),
            _ => new.clone().or(old.clone()),
        }
        .unwrap_or_default();
        let former_path = match kind {
            ChangeKind::Renamed | ChangeKind::Copied => old.filter(|old| *old != path),
            _ => None,
        };
        FilePatch {
            path,
            former_path,
            kind,
            range: self.start..end,
            additions: self.additions,
            deletions: self.deletions,
            hunk_lines: self.hunk_lines,
            longest_line: self.longest_line,
            binary: self.binary,
            mode_changed: self.mode_change && !self.has_hunks && !self.binary,
            has_hunks: self.has_hunks,
            version: self.index.as_deref().and_then(|pair| {
                super::viewed::version_from_index(pair, kind == ChangeKind::Removed)
            }),
        }
    }
}

/// `a/x b/x` → (`x`, `x`). Unquoted, only the unambiguous form: both sides
/// the same length, so a path with " b/" in it is still split correctly.
/// Git C-quotes a side with unusual bytes (`"a/caf\303\251.png"`); either
/// side may be quoted, and a quoted side ends at its closing quote.
fn split_header(header: &str) -> Option<(String, String)> {
    if header.starts_with('"') || header.ends_with('"') {
        let (old, new) = split_quoted(header)?;
        let old = unquote(old);
        let new = unquote(new);
        let old = old.strip_prefix("a/")?.to_owned();
        let new = new.strip_prefix("b/")?.to_owned();
        return Some((old, new));
    }
    let rest = header.strip_prefix("a/")?;
    // "x b/x": the old path is everything before the middle " b/".
    let total = rest.len();
    if total < 4 {
        return None;
    }
    let old_len = (total - 3) / 2;
    if !rest.is_char_boundary(old_len) || rest.get(old_len..old_len + 3) != Some(" b/") {
        return None;
    }
    let old = &rest[..old_len];
    let new = &rest[old_len + 3..];
    (old == new).then(|| (old.to_owned(), new.to_owned()))
}

/// The two sides of a `diff --git` header where at least one is quoted:
/// `"a/x" "b/x"`, `"a/x" b/x` or `a/x "b/x"`.
fn split_quoted(header: &str) -> Option<(&str, &str)> {
    if header.starts_with('"') {
        let end = quoted_end(header)?;
        let (old, rest) = header.split_at(end);
        let new = rest.strip_prefix(' ')?;
        return (!new.is_empty()).then_some((old, new));
    }
    // Only the new side is quoted: it starts at the last ` "`.
    let start = header.rfind(" \"")?;
    let (old, new) = (&header[..start], &header[start + 1..]);
    (quoted_end(new)? == new.len()).then_some((old, new))
}

/// The byte just past the closing quote of the quoted string that starts
/// `text`, skipping escaped characters.
fn quoted_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// The path on a `---`/`+++` line: `/dev/null` is no path.
fn side_path(path: &str, prefix: &str) -> Option<String> {
    // Git ends the path with a tab when it contains a space; a real
    // trailing space is part of the name.
    let path = unquote(path.strip_suffix('\t').unwrap_or(path));
    if path == "/dev/null" {
        return None;
    }
    Some(path.strip_prefix(prefix).unwrap_or(&path).to_owned())
}

/// Git quotes a path with unusual bytes in C style: `"a/tab\there"`.
fn unquote(path: &str) -> String {
    let Some(inner) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return path.to_owned();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.bytes().peekable();
    while let Some(byte) = chars.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match chars.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(b'a') => bytes.push(0x07),
            Some(b'b') => bytes.push(0x08),
            Some(b'f') => bytes.push(0x0c),
            Some(b'r') => bytes.push(b'\r'),
            Some(b'v') => bytes.push(0x0b),
            Some(b'"') => bytes.push(b'"'),
            Some(b'\\') => bytes.push(b'\\'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    match chars.peek() {
                        Some(next @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(next - b'0');
                            chars.next();
                        }
                        _ => break,
                    }
                }
                bytes.push(value as u8);
            }
            Some(other) => {
                bytes.push(b'\\');
                bytes.push(other);
            }
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/src/retry.rs b/src/retry.rs
index 1111111..2222222 100644
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -84,3 +84,3 @@ fn send()
 let req = build();
-retry(req)
+retry_once(req)
 done();
\\ No newline at end of file
diff --git a/docs/old name.md b/docs/new name.md
similarity index 100%
rename from docs/old name.md
rename to docs/new name.md
diff --git a/assets/logo.png b/assets/logo.png
index 3333333..4444444 100644
Binary files a/assets/logo.png and b/assets/logo.png differ
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
index 5555555..0000000
--- a/gone.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-one
-two
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/new.rs b/new.rs
new file mode 100644
index 0000000..6666666
--- /dev/null
+++ b/new.rs
@@ -0,0 +1 @@
+fn main() {}
";

    #[test]
    fn each_file_carries_its_blob_for_viewed_marks() {
        let versions: Vec<_> = scan(DIFF).into_iter().map(|f| f.version).collect();
        let want = [
            Some("2222222"),
            None,
            Some("4444444"),
            Some("5555555"),
            None,
            Some("6666666"),
        ];
        assert_eq!(versions, want.map(|v| v.map(str::to_owned)));
    }

    #[test]
    fn every_file_is_found_with_its_kind_and_counts() {
        let files = scan(DIFF);
        let summary: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.additions, f.deletions))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("src/retry.rs", ChangeKind::Modified, 1, 1),
                ("docs/new name.md", ChangeKind::Renamed, 0, 0),
                ("assets/logo.png", ChangeKind::Modified, 0, 0),
                ("gone.txt", ChangeKind::Removed, 0, 2),
                ("run.sh", ChangeKind::Modified, 0, 0),
                ("new.rs", ChangeKind::Added, 1, 0),
            ]
        );
        assert_eq!(files[1].former_path.as_deref(), Some("docs/old name.md"));
        assert!(files[1].is_metadata_only());
        assert!(files[2].binary && !files[2].is_metadata_only());
        assert!(files[4].mode_changed && files[4].is_metadata_only());
        assert_eq!(
            files[0].hunk_lines, 4,
            "context, removal, addition, context"
        );
    }

    #[test]
    fn ranges_tile_the_diff_and_each_starts_at_its_header() {
        let files = scan(DIFF);
        assert_eq!(files[0].range.start, 0);
        for pair in files.windows(2) {
            assert_eq!(pair[0].range.end, pair[1].range.start);
        }
        assert_eq!(files.last().unwrap().range.end, DIFF.len());
        for file in &files {
            assert!(DIFF[file.range.clone()].starts_with("diff --git "));
        }
    }

    #[test]
    fn the_longest_line_is_measured_in_bytes() {
        let long = "x".repeat(500);
        let diff = format!(
            "diff --git a/a.min.js b/a.min.js\n--- a/a.min.js\n+++ b/a.min.js\n@@ -1 +1 @@\n-{long}\n+é{long}\n"
        );
        let files = scan(&diff);
        assert_eq!(files[0].longest_line, 1 + 2 + 500 + 1);
    }

    #[test]
    fn quoted_paths_are_unescaped() {
        let diff = "diff --git \"a/tab\\there\" \"b/tab\\there\"\n--- \"a/tab\\there\"\n+++ \"b/tab\\there\"\n@@ -1 +1 @@\n-a\n+b\n";
        assert_eq!(scan(diff)[0].path, "tab\there");
        assert_eq!(unquote("\"caf\\303\\251\""), "café");
    }

    #[test]
    fn a_quoted_header_names_a_file_with_no_side_lines() {
        // A binary file whose name git quotes: no ---/+++ lines to fall back on.
        let diff = "diff --git \"a/caf\\303\\251.png\" \"b/caf\\303\\251.png\"\nindex 1111111..2222222 100644\nBinary files \"a/caf\\303\\251.png\" and \"b/caf\\303\\251.png\" differ\n";
        let files = scan(diff);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "café.png");
        assert!(files[0].binary);
        // Either side alone may be quoted.
        assert_eq!(
            split_header("\"a/tab\\tx\" b/plain"),
            Some(("tab\tx".into(), "plain".into()))
        );
        assert_eq!(
            split_header("a/plain \"b/tab\\tx\""),
            Some(("plain".into(), "tab\tx".into()))
        );
        assert_eq!(split_header("\"a/unterminated b/x"), None);
    }

    #[test]
    fn a_side_path_keeps_its_own_trailing_space() {
        assert_eq!(side_path("a/name \t", "a/").as_deref(), Some("name "));
        assert_eq!(side_path("b/name ", "b/").as_deref(), Some("name "));
        assert_eq!(unquote("\"x\\ry\\az\""), "x\ry\u{7}z");
    }

    #[test]
    fn a_path_containing_the_separator_still_splits() {
        assert_eq!(
            split_header("a/x b/y b/x b/y"),
            Some(("x b/y".into(), "x b/y".into()))
        );
        assert_eq!(split_header("a/one b/two"), None);
    }

    #[test]
    fn text_before_the_first_file_and_an_empty_diff_yield_nothing_extra() {
        assert!(scan("").is_empty());
        assert!(scan("From abc\nSubject: x\n").is_empty());
    }
}
