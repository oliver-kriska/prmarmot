use super::*;
use crate::reader::admission::{self, Admission, Budget, Measure, Used};
use crate::reader::lines::{self, LineKind};

/// Lines 1..=n, "line 1\n" … "line n\n".
fn file(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

const HEADERS: &str = "diff --git a/src/x.rs b/src/x.rs\nindex 1111111..2222222 100644\n--- a/src/x.rs\n+++ b/src/x.rs\n";

/// `file(40)` with line 10 changed and line 30 removed, as Git writes it:
/// two hunks, three unchanged lines around each change.
fn two_hunks() -> String {
    format!(
        "{HEADERS}@@ -7,7 +7,7 @@ fn first\n line 7\n line 8\n line 9\n-old 10\n+line 10\n line 11\n line 12\n line 13\n@@ -27,7 +27,6 @@ fn second\n line 27\n line 28\n line 29\n-line 30\n line 31\n line 32\n line 33\n"
    )
}

/// The head file `two_hunks` describes: line 30 gone.
fn head_of_two_hunks() -> String {
    (1..=40)
        .filter(|&i| i != 30)
        .map(|i| format!("line {i}\n"))
        .collect()
}

/// Every row of `patch` as (kind, old, new, text).
fn rows(patch: &str) -> Vec<(LineKind, u32, u32, String)> {
    lines::parse(patch)
        .expect("parses")
        .into_iter()
        .filter(|row| row.kind != LineKind::Hunk)
        .map(|row| (row.kind, row.old, row.new, row.text(patch).to_owned()))
        .collect()
}

#[test]
fn every_gap_is_filled_with_the_head_files_lines() {
    let patch = two_hunks();
    let head = head_of_two_hunks();
    let spliced = splice(&patch, &head).expect("splices");
    assert!(
        spliced.starts_with(HEADERS),
        "the headers are kept as they were"
    );
    assert!(spliced[HEADERS.len()..].starts_with("@@ -1,40 +1,39 @@\n"));
    let after = rows(&spliced);
    // One row per head line, plus the removed ones.
    assert_eq!(after.len(), 39 + 2);
    // Every unchanged row is the head file's line at its new number, and
    // its old number follows the changes above it.
    let head_lines: Vec<&str> = head.lines().collect();
    for (kind, old, new, text) in &after {
        if *kind == LineKind::Context {
            assert_eq!(text, head_lines[*new as usize - 1]);
            let shift = if *new >= 30 { 1 } else { 0 };
            assert_eq!(*old, *new + shift, "line {new}");
        }
    }
    // The changes are the same rows with the same numbers.
    let changed = |rows: &[(LineKind, u32, u32, String)]| -> Vec<_> {
        rows.iter()
            .filter(|row| row.0 != LineKind::Context)
            .cloned()
            .collect()
    };
    assert_eq!(changed(&after), changed(&rows(&patch)));
}

#[test]
fn gaps_above_between_and_below_are_offered() {
    // Above: the first hunk starts below line 1.
    assert!(offered(&two_hunks()));
    // Only below: one hunk from line 1 ending on three unchanged lines.
    let below =
        format!("{HEADERS}@@ -1,5 +1,5 @@\n line 1\n-old 2\n+line 2\n line 3\n line 4\n line 5\n");
    assert!(offered(&below));
    // At the very end: fewer than three unchanged lines after the change
    // means the file ends there; nothing above either.
    let whole = format!("{HEADERS}@@ -1,3 +1,3 @@\n line 1\n-old 2\n+line 2\n line 3\n");
    assert!(!offered(&whole));
}

#[test]
fn added_and_removed_files_are_never_offered() {
    let added = "diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1,4 @@\n+a\n+b\n+c\n+d\n";
    let removed = "diff --git a/o b/o\ndeleted file mode 100644\n--- a/o\n+++ /dev/null\n@@ -1,4 +0,0 @@\n-a\n-b\n-c\n-d\n";
    assert!(!offered(added));
    assert!(!offered(removed));
    // No hunks at all: a rename, a mode change, a binary file.
    assert!(!offered(
        "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n"
    ));
    assert!(!offered(""));
}

#[test]
fn a_hunk_cut_short_is_never_offered_or_spliced() {
    // GitHub cut the hunk after two of its seven lines.
    let cut = format!("{HEADERS}@@ -7,7 +7,7 @@\n line 7\n line 8\ndiff --git a/y b/y\n");
    assert!(!offered(&cut));
    assert_eq!(splice(&cut, &file(40)), Err(Refused::Unreadable));
    // The patch simply stops inside a hunk.
    let stops = format!("{HEADERS}@@ -7,7 +7,7 @@\n line 7\n");
    assert_eq!(splice(&stops, &file(40)), Err(Refused::Unreadable));
}

#[test]
fn another_files_text_is_refused() {
    let patch = two_hunks();
    // A line of a hunk differs: another revision of the file.
    let other = head_of_two_hunks().replace("line 12\n", "line twelve\n");
    assert_eq!(splice(&patch, &other), Err(Refused::Mismatch));
    // A submodule's answer is JSON, never the patch's lines.
    let json = "{\"name\":\"cargo\",\"type\":\"submodule\",\"size\":0}";
    assert_eq!(splice(&patch, json), Err(Refused::Mismatch));
    // Shorter than the hunks reach.
    assert_eq!(splice(&patch, &file(20)), Err(Refused::Mismatch));
    // The added line is checked too.
    let wrong_add = head_of_two_hunks().replace("line 10\n", "line ten\n");
    assert_eq!(splice(&patch, &wrong_add), Err(Refused::Mismatch));
}

#[test]
fn gaps_of_unequal_length_are_refused() {
    // The second hunk's old start says one more line went before it than
    // the new start does: the patch lies about its own gap.
    let patch = format!(
        "{HEADERS}@@ -7,3 +7,3 @@\n line 7\n line 8\n line 9\n@@ -21,3 +20,3 @@\n line 20\n line 21\n line 22\n"
    );
    assert_eq!(splice(&patch, &file(40)), Err(Refused::Mismatch));
}

#[test]
fn a_file_without_a_last_newline_ends_with_the_marker() {
    let patch = format!("{HEADERS}@@ -2,3 +2,3 @@\n line 2\n-old 3\n+line 3\n line 4\n");
    let head = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6";
    let spliced = splice(&patch, head).unwrap();
    assert!(
        spliced.ends_with(" line 6\n\\ No newline at end of file\n"),
        "{spliced}"
    );
    let parsed = lines::parse(&spliced).unwrap();
    let last = parsed.last().unwrap();
    assert!(last.no_newline && last.kind == LineKind::Context && last.new == 6);
    // The patch saying the file ends with a newline when it does not.
    let ends = format!("{HEADERS}@@ -4,3 +4,3 @@\n line 4\n-old 5\n+line 5\n line 6\n");
    assert_eq!(splice(&ends, head), Err(Refused::Mismatch));
}

#[test]
fn a_marker_inside_the_last_hunk_stays_where_it_was() {
    // The last line lost its newline in this change.
    let patch = format!(
        "{HEADERS}@@ -4,3 +4,3 @@\n line 4\n line 5\n-line 6\n+line 6\n\\ No newline at end of file\n"
    );
    let head = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6";
    let spliced = splice(&patch, head).unwrap();
    assert!(spliced.ends_with("+line 6\n\\ No newline at end of file\n"));
    assert_eq!(rows(&spliced).len(), 7);
    // The file going on after a side's last line is another file.
    assert_eq!(
        splice(
            &patch,
            "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7"
        ),
        Err(Refused::Mismatch)
    );
}

#[test]
fn crlf_lines_keep_their_carriage_returns() {
    let patch = format!("{HEADERS}@@ -3,3 +3,3 @@\n c\r\n-d\r\n+D\r\n e\r\n");
    let head = "a\r\nb\r\nc\r\nD\r\ne\r\nf\r\n";
    let spliced = splice(&patch, head).unwrap();
    assert!(
        spliced.contains("\n a\r\n b\r\n c\r\n-d\r\n+D\r\n e\r\n f\r\n"),
        "{spliced:?}"
    );
    assert_eq!(rows(&spliced).len(), 7);
}

#[test]
fn a_blank_unchanged_line_and_an_insertion_hunk_line_up() {
    // An unchanged empty line whose space was stripped, then a hunk that
    // only inserts (`-5,0`): two lines after old line 5.
    let patch = format!("{HEADERS}@@ -1,2 +1,2 @@\n line 1\n\n@@ -5,0 +6,2 @@\n+new a\n+new b\n");
    let head = "line 1\n\nline 3\nline 4\nline 5\nnew a\nnew b\nline 6\nline 7\n";
    let spliced = splice(&patch, head).unwrap();
    let after = rows(&spliced);
    assert_eq!(after.len(), 9);
    assert_eq!(
        after[5],
        (LineKind::Added, 0, 6, "new a".to_owned()),
        "the insertion keeps its numbers"
    );
    assert_eq!(after[7], (LineKind::Context, 6, 8, "line 6".to_owned()));
}

#[test]
fn trailing_blank_lines_after_the_last_hunk_are_not_its_lines() {
    let patch = format!("{}\n\n", two_hunks());
    let spliced = splice(&patch, &head_of_two_hunks()).unwrap();
    assert_eq!(rows(&spliced).len(), 41);
}

#[test]
fn a_second_files_text_is_not_read() {
    let patch = format!("{}diff --git a/y b/y\n@@ -1 +1 @@\n-a\n+b\n", two_hunks());
    let spliced = splice(&patch, &head_of_two_hunks()).unwrap();
    assert!(!spliced.contains("diff --git a/y"));
}

#[test]
fn held_patches_give_way_oldest_first() {
    let mut held = Held::default();
    held.hold("a", Arc::from("aaaa"));
    held.hold("b", Arc::from("bb"));
    held.hold("a", Arc::from("a"));
    assert_eq!(
        (held.len(), held.bytes()),
        (2, 3),
        "a replacement is not kept twice"
    );
    assert_eq!(held.get("a").map(|t| &**t), Some("a"));
    // Past the byte bound the oldest goes until it fits: "b", held
    // before "a" was replaced.
    let big: Arc<str> = Arc::from("x".repeat(MAX_HELD_PATCH_BYTES - 1));
    assert_eq!(held.hold("big", big), ["b"], "what gave way is said");
    assert!(held.get("b").is_none() && held.get("a").is_some());
    assert_eq!((held.len(), held.bytes()), (2, MAX_HELD_PATCH_BYTES));
    // A patch larger than the bound alone is not kept at all.
    held.hold("huge", Arc::from("y".repeat(MAX_HELD_PATCH_BYTES + 1)));
    assert!(held.get("huge").is_none() && held.get("big").is_some());
    // Past the count bound, too.
    let mut held = Held::default();
    for i in 0..=MAX_HELD_PATCHES {
        held.hold(&i.to_string(), Arc::from("p"));
    }
    assert_eq!(held.len(), MAX_HELD_PATCHES);
    assert!(held.get("0").is_none() && held.get("1").is_some());
    // A file that took its patch out frees its bytes.
    assert_eq!(held.take("1").as_deref(), Some("p"));
    assert_eq!(
        (held.len(), held.bytes()),
        (MAX_HELD_PATCHES - 1, MAX_HELD_PATCHES - 1)
    );
    assert!(held.take("1").is_none());
}

fn measure(lines: usize) -> Measure<'static> {
    Measure {
        path: "a.rs",
        bytes: lines * 10,
        lines,
        longest_line: 9,
        binary: false,
        patch_present: true,
    }
}

#[test]
fn the_spliced_patch_is_charged_in_place_of_the_original() {
    let budget = Budget::DEFAULT;
    let original = measure(10);
    let mut used = Used {
        bytes: 100,
        lines: 10,
    };
    assert!(has_room(&original, &budget, used));
    let spliced = measure(400);
    assert_eq!(
        charge(cost(&original), &spliced, &budget, &mut used),
        Admission::Admit
    );
    assert_eq!(used, cost(&spliced), "the original is not charged twice");
    give_back(cost(&original), cost(&spliced), &mut used);
    assert_eq!(used, cost(&original));
}

#[test]
fn a_reader_without_room_sends_no_read_and_keeps_its_charge() {
    let budget = Budget::DEFAULT;
    let original = measure(10);
    let full = Used {
        bytes: 100,
        lines: budget.max_total_lines,
    };
    assert!(!has_room(&original, &budget, full));
    let mut used = Used {
        bytes: 100,
        lines: budget.max_total_lines - 100,
    };
    let before = used;
    let spliced = measure(1_000);
    assert_ne!(
        charge(cost(&original), &spliced, &budget, &mut used),
        Admission::Admit
    );
    assert_eq!(used, before);
    // A file past the per-file ceiling is refused even with room.
    let mut empty = cost(&original);
    let huge = measure(admission::MAX_FILE_LINES + 1);
    assert_eq!(
        charge(cost(&original), &huge, &budget, &mut empty),
        Admission::Withhold(admission::Withheld::TooLarge)
    );
}

#[test]
fn spliced_files_past_the_bound_give_the_oldest_back() {
    let mut spliced = Spliced::default();
    for i in 0..MAX_SPLICED_FILES {
        assert_eq!(spliced.push(&format!("f{i}")), None);
    }
    // Loading one again moves it to the end, without giving anything back.
    assert_eq!(spliced.push("f0"), None);
    assert_eq!(spliced.push("new"), Some("f1".to_owned()));
    assert_eq!(spliced.len(), MAX_SPLICED_FILES);
    assert!(spliced.contains("f0") && !spliced.contains("f1"));
    spliced.remove("f0");
    assert!(!spliced.contains("f0"));
}

/// A transport no read may reach.
struct Unused;

impl crate::github::GithubTransport for Unused {
    fn graphql(
        &self,
        _: &str,
        _: &[(&str, &str)],
    ) -> Result<serde_json::Value, crate::github::GhError> {
        panic!("no request to ask what a provider offers")
    }
}

impl crate::github::RestTransport for Unused {
    fn rest_get(
        &self,
        _: &str,
        _: &[(&str, &str)],
    ) -> Result<serde_json::Value, crate::github::GhError> {
        panic!("no request to ask what a provider offers")
    }
}

#[test]
fn github_and_gitlab_read_a_files_lines() {
    use crate::provider::Provider;
    let github = crate::github::provider::GithubProvider::for_cli("github.com");
    assert!(github.reads_file_lines());
    // A GitHub provider that reads no changes reads no file either.
    let bare = crate::github::provider::GithubProvider::new(Arc::new(Unused), None);
    assert!(!bare.reads_file_lines());
    let gitlab = crate::gitlab::GitlabProvider::new(Arc::new(Unused));
    assert!(gitlab.reads_changes() && gitlab.reads_file_lines());
    let pushin = crate::pushin::PushinProvider::new(Arc::new(Unused));
    assert!(!pushin.reads_file_lines());
}

#[test]
fn a_failed_or_refused_read_says_why() {
    use crate::github::diff::ReaderError;
    use crate::github::GhError;
    use crate::reader::copy;
    let said = |error: ReaderError| copy::unchanged_lines_failure(&error);
    assert_eq!(said(ReaderError::TooLarge), copy::UNCHANGED_LINES_TOO_LARGE);
    assert_eq!(
        said(ReaderError::Gh(GhError::Timeout("t".into()))),
        copy::TIMED_OUT
    );
    let denied = GhError::Http {
        status: 403,
        message: "no".into(),
    };
    // The changes are on screen, so the refusal names the files, not the
    // changes as the reader's own refusal does.
    assert_eq!(
        said(ReaderError::Gh(denied)),
        copy::UNCHANGED_LINES_NO_ACCESS
    );
    assert_ne!(copy::UNCHANGED_LINES_NO_ACCESS, copy::NO_ACCESS);
    let missing = GhError::Http {
        status: 404,
        message: "Not Found".into(),
    };
    assert_eq!(
        said(ReaderError::Gh(missing)),
        copy::COULD_NOT_LOAD_UNCHANGED_LINES
    );
    assert_eq!(
        copy::unchanged_lines_refused(Refused::Mismatch),
        copy::UNCHANGED_LINES_MISMATCH
    );
}
