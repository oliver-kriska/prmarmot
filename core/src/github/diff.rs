//! The diff reader's requests to GitHub. None of them is part of a board
//! refresh: each is sent only when someone opens a reader, one at a time.
//!
//! FACT (measured 2026-12-08 against rust-lang/rust#166785): the compare
//! endpoint asked for `{base}...{head}` as a diff returns the same bytes as
//! the pull request's own diff, so the reader asks by commit IDs and its
//! bytes cannot describe another revision. Both refuse more than 300 files
//! (HTTP 406), and the compare JSON lists at most 300 files with no further
//! pages, so larger pull requests are read from the paged files list.

use serde_json::Value;

use super::{GhError, TextBody};
use crate::reader::admission::{MAX_MANIFEST_FILES, MAX_RESPONSE_BYTES};
use crate::reader::comparison::{ManifestFile, PullIdentity, PullState};
use crate::reader::patch::ChangeKind;

pub const DIFF_ACCEPT: &str = "application/vnd.github.diff";
pub const JSON_ACCEPT: &str = "application/vnd.github+json";
/// GitHub's largest page of the files list.
pub const MANIFEST_PAGE_SIZE: usize = 100;
/// A whole diff is asked for only up to this many files; GitHub refuses more.
pub const WHOLE_DIFF_MAX_FILES: usize = 300;
/// One pull request's JSON: a few kilobytes in practice.
const MAX_PULL_BYTES: usize = 1024 * 1024;

/// One GET as text: the provider's [`crate::provider::Provider::get_text`].
pub type GetText<'a> = &'a dyn Fn(&str, &[(&str, &str)], &str, usize) -> Result<TextBody, GhError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderError {
    Gh(GhError),
    /// GitHub would not produce one diff for this many files.
    TooManyFiles,
    /// The response was longer than this reader may hold.
    TooLarge,
    /// An argument that cannot name a repository or commit.
    Invalid(String),
}

impl From<GhError> for ReaderError {
    fn from(error: GhError) -> Self {
        ReaderError::Gh(error)
    }
}

/// `owner/name` with the characters GitHub allows, so it can sit in a path.
pub fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |part: Option<&str>| {
        part.is_some_and(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

fn valid_oid(oid: &str) -> bool {
    (7..=64).contains(&oid.len()) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The pull request's identity and current revision.
pub fn fetch_identity(get: GetText, repo: &str, number: u64) -> Result<PullIdentity, ReaderError> {
    if !valid_repo(repo) {
        return Err(ReaderError::Invalid(format!("not a repository: {repo}")));
    }
    let path = format!("repos/{repo}/pulls/{number}");
    let text = match get(&path, &[], JSON_ACCEPT, MAX_PULL_BYTES)? {
        TextBody::Complete(text) => text,
        TextBody::TooLarge => return Err(ReaderError::TooLarge),
    };
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| GhError::Parse(format!("pull request {number} was not JSON: {e}")))?;
    parse_identity(repo, &value)
}

fn parse_identity(repo: &str, value: &Value) -> Result<PullIdentity, ReaderError> {
    let text = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| GhError::Parse(format!("pull request without {pointer}")))
    };
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| GhError::Parse("pull request without a number".into()))?;
    let merged = value.get("merged_at").is_some_and(|v| !v.is_null());
    let state = match (text("/state")?.as_str(), merged) {
        (_, true) => PullState::Merged,
        ("open", _) => PullState::Open,
        _ => PullState::Closed,
    };
    let base_oid = text("/base/sha")?;
    let head_oid = text("/head/sha")?;
    if !valid_oid(&base_oid) || !valid_oid(&head_oid) {
        return Err(ReaderError::Invalid(
            "a commit ID that is not hexadecimal".into(),
        ));
    }
    Ok(PullIdentity {
        repo: repo.to_owned(),
        number,
        node_id: text("/node_id")?,
        title: text("/title")?,
        html_url: text("/html_url")?,
        state,
        base_ref: text("/base/ref")?,
        head_ref: text("/head/ref")?,
        base_oid,
        head_oid,
        changed_files: value
            .get("changed_files")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
    })
}

/// The whole comparison as one git diff, asked for by its two commits.
pub fn fetch_whole(
    get: GetText,
    pull: &PullIdentity,
    max_bytes: usize,
) -> Result<String, ReaderError> {
    if pull.changed_files > WHOLE_DIFF_MAX_FILES {
        return Err(ReaderError::TooManyFiles);
    }
    let path = format!(
        "repos/{}/compare/{}...{}",
        pull.repo, pull.base_oid, pull.head_oid
    );
    match get(&path, &[], DIFF_ACCEPT, max_bytes.min(MAX_RESPONSE_BYTES)) {
        Ok(TextBody::Complete(text)) => Ok(text),
        Ok(TextBody::TooLarge) => Err(ReaderError::TooLarge),
        Err(GhError::Http { status: 406, .. }) => Err(ReaderError::TooManyFiles),
        Err(error) => Err(error.into()),
    }
}

/// One page of the files list, 1-based, and whether another may follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestPage {
    pub files: Vec<ManifestFile>,
    pub more: bool,
}

/// The last page GitHub will serve under [`MAX_MANIFEST_FILES`].
pub const fn last_manifest_page() -> usize {
    MAX_MANIFEST_FILES.div_ceil(MANIFEST_PAGE_SIZE)
}

pub fn fetch_manifest_page(
    get: GetText,
    pull: &PullIdentity,
    page: usize,
    max_bytes: usize,
) -> Result<ManifestPage, ReaderError> {
    let path = format!("repos/{}/pulls/{}/files", pull.repo, pull.number);
    let page_text = page.to_string();
    let per_page = MANIFEST_PAGE_SIZE.to_string();
    let query = [
        ("per_page", per_page.as_str()),
        ("page", page_text.as_str()),
    ];
    let text = match get(
        &path,
        &query,
        JSON_ACCEPT,
        max_bytes.min(MAX_RESPONSE_BYTES),
    )? {
        TextBody::Complete(text) => text,
        TextBody::TooLarge => return Err(ReaderError::TooLarge),
    };
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| GhError::Parse(format!("files page {page} was not JSON: {e}")))?;
    let items = value
        .as_array()
        .ok_or_else(|| GhError::Parse(format!("files page {page} was not a list")))?;
    let files = items
        .iter()
        .map(parse_manifest_file)
        .collect::<Result<Vec<_>, _>>()?;
    let more = items.len() == MANIFEST_PAGE_SIZE && page < last_manifest_page();
    Ok(ManifestPage { files, more })
}

fn parse_manifest_file(item: &Value) -> Result<ManifestFile, ReaderError> {
    let path = item
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| GhError::Parse("a changed file without a name".into()))?
        .to_owned();
    let kind = match item.get("status").and_then(Value::as_str) {
        Some("added") => ChangeKind::Added,
        Some("removed") => ChangeKind::Removed,
        Some("renamed") => ChangeKind::Renamed,
        Some("copied") => ChangeKind::Copied,
        _ => ChangeKind::Modified,
    };
    let count = |key: &str| item.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
    Ok(ManifestFile {
        former_path: item
            .get("previous_filename")
            .and_then(Value::as_str)
            .map(str::to_owned),
        kind,
        additions: count("additions"),
        deletions: count("deletions"),
        blob: item.get("sha").and_then(Value::as_str).map(str::to_owned),
        patch: item.get("patch").and_then(Value::as_str).map(str::to_owned),
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const PULL: &str = r#"{"number":42,"node_id":"PR_x","title":"Limit retries",
        "html_url":"https://github.com/tools/demo/pull/42","state":"open","merged_at":null,
        "changed_files":2,
        "base":{"ref":"main","sha":"1111111111111111111111111111111111111111"},
        "head":{"ref":"retry","sha":"2222222222222222222222222222222222222222"}}"#;

    fn identity() -> PullIdentity {
        parse_identity("tools/demo", &serde_json::from_str(PULL).unwrap()).unwrap()
    }

    #[test]
    fn the_identity_carries_both_commits_and_both_branches() {
        let pull = identity();
        assert_eq!(pull.number, 42);
        assert_eq!(pull.state, PullState::Open);
        assert_eq!(
            (pull.base_ref.as_str(), pull.head_ref.as_str()),
            ("main", "retry")
        );
        assert_eq!(pull.reference(), "tools/demo#42");
        let merged = PULL.replace(
            r#""merged_at":null"#,
            r#""merged_at":"2026-12-01T00:00:00Z""#,
        );
        let merged = parse_identity("tools/demo", &serde_json::from_str(&merged).unwrap()).unwrap();
        assert_eq!(merged.state, PullState::Merged);
    }

    #[test]
    fn the_whole_diff_is_asked_for_by_commit_ids() {
        let asked = RefCell::new(Vec::new());
        let get = |path: &str, _: &[(&str, &str)], accept: &str, _: usize| {
            asked
                .borrow_mut()
                .push((path.to_owned(), accept.to_owned()));
            Ok(TextBody::Complete("diff --git a/x b/x\n".into()))
        };
        let text = fetch_whole(&get, &identity(), 1 << 20).unwrap();
        assert!(text.starts_with("diff --git"));
        assert_eq!(
            asked.borrow()[0],
            (
                "repos/tools/demo/compare/1111111111111111111111111111111111111111...2222222222222222222222222222222222222222".into(),
                DIFF_ACCEPT.into()
            )
        );
    }

    #[test]
    fn refusals_become_reader_errors_without_a_second_request() {
        let calls = RefCell::new(0);
        let refuse = |_: &str, _: &[(&str, &str)], _: &str, _: usize| {
            *calls.borrow_mut() += 1;
            Err(GhError::Http {
                status: 406,
                message: "too many files".into(),
            })
        };
        assert_eq!(
            fetch_whole(&refuse, &identity(), 1),
            Err(ReaderError::TooManyFiles)
        );
        let big = |_: &str, _: &[(&str, &str)], _: &str, _: usize| Ok(TextBody::TooLarge);
        assert_eq!(
            fetch_whole(&big, &identity(), 1),
            Err(ReaderError::TooLarge)
        );
        let mut wide = identity();
        wide.changed_files = 301;
        assert_eq!(
            fetch_whole(&refuse, &wide, 1),
            Err(ReaderError::TooManyFiles)
        );
        assert_eq!(
            *calls.borrow(),
            1,
            "over 300 files is refused before asking"
        );
    }

    #[test]
    fn a_files_page_keeps_absent_patches_absent() {
        let page = r#"[
          {"filename":"a.rs","status":"modified","additions":1,"deletions":1,"sha":"abc","patch":"@@ -1 +1 @@\n-a\n+b"},
          {"filename":"big.json","status":"modified","additions":9000,"deletions":0,"sha":"def"},
          {"filename":"new/b.rs","previous_filename":"old/b.rs","status":"renamed","additions":0,"deletions":0,"sha":"123","patch":""}
        ]"#;
        let get = |path: &str, query: &[(&str, &str)], _: &str, _: usize| {
            assert_eq!(path, "repos/tools/demo/pulls/42/files");
            assert_eq!(query, &[("per_page", "100"), ("page", "2")]);
            Ok(TextBody::Complete(page.into()))
        };
        let got = fetch_manifest_page(&get, &identity(), 2, 1 << 20).unwrap();
        assert!(!got.more, "a short page is the last");
        assert_eq!(got.files.len(), 3);
        assert!(got.files[1].patch.is_none());
        assert_eq!(got.files[2].kind, ChangeKind::Renamed);
        assert_eq!(got.files[2].former_path.as_deref(), Some("old/b.rs"));
    }

    #[test]
    fn only_plain_repository_names_reach_a_path() {
        assert!(valid_repo("rust-lang/rust"));
        assert!(valid_repo("a.b/c_d"));
        for bad in ["rust", "a/b/c", "../x", "a/..", "a/b?x=1", "a /b", "/b"] {
            assert!(!valid_repo(bad), "{bad}");
        }
        let get = |_: &str, _: &[(&str, &str)], _: &str, _: usize| -> Result<TextBody, GhError> {
            unreachable!("no request for an invalid name")
        };
        assert!(matches!(
            fetch_identity(&get, "a/b/c", 1),
            Err(ReaderError::Invalid(_))
        ));
    }

    #[test]
    fn the_last_page_stops_at_githubs_file_limit() {
        assert_eq!(last_manifest_page(), 30);
    }
}
