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
use crate::reader::admission::{MAX_MANIFEST_FILES, MAX_RESPONSE_BYTES, PAGED_PATCH_HOLD_BYTES};
use crate::reader::comparison::{append_sorted, Evidence, ManifestFile, PullIdentity, PullState};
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
    /// The reader was closed; nothing more was fetched or parsed.
    Cancelled,
    /// The head moved while pages were loading, twice in a row: no page set
    /// can be shown as one revision.
    Changed,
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

pub(crate) fn valid_oid(oid: &str) -> bool {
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
        ("closed", _) => PullState::Closed,
        _ => PullState::Unknown,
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
        author: value
            .pointer("/user/login")
            .and_then(Value::as_str)
            .map(str::to_owned),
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
        held_back: None,
        path,
    })
}

/// What one open fetched: a whole diff, or the paged files list with how
/// far it got and how it knows the pages describe one revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    Whole {
        pull: PullIdentity,
        text: String,
    },
    Manifest {
        pull: PullIdentity,
        /// Sorted batch by batch (spec R10).
        files: Vec<ManifestFile>,
        evidence: Evidence,
        /// Why paging stopped before GitHub's last page, if it did.
        stopped: Option<Stopped>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// A later page failed; the pages before it are kept (spec R22).
    PageFailed { page: usize, error: ReaderError },
    /// GitHub serves no files past [`MAX_MANIFEST_FILES`].
    SourceCap,
}

/// Open a comparison: one whole diff when GitHub will produce it, else the
/// paged files list. A size refusal also falls back to pages (spec §7).
/// `cancelled` is checked before every request, so Back stops the work
/// rather than only discarding its result.
pub fn fetch_comparison(
    get: GetText,
    repo: &str,
    number: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Fetched, ReaderError> {
    let pull = fetch_identity(get, repo, number)?;
    fetch_comparison_from(get, pull, cancelled)
}

/// [`fetch_comparison`] from an identity read moments ago (Open PR… reads it
/// before it leaves the board, so a failure keeps the reader that was open):
/// the comparison without a second identity read. A paged comparison still
/// brackets its pages with one.
pub fn fetch_comparison_from(
    get: GetText,
    pull: PullIdentity,
    cancelled: &dyn Fn() -> bool,
) -> Result<Fetched, ReaderError> {
    let (repo, number) = (pull.repo.clone(), pull.number);
    let (repo, number) = (repo.as_str(), number);
    if cancelled() {
        return Err(ReaderError::Cancelled);
    }
    match fetch_whole(get, &pull, MAX_RESPONSE_BYTES) {
        Ok(text) => return Ok(Fetched::Whole { pull, text }),
        Err(ReaderError::TooManyFiles | ReaderError::TooLarge) => {}
        Err(error) => return Err(error),
    }
    // One automatic retry when the head moves while paging; a second move
    // is reported rather than chased.
    let mut pull = pull;
    for _ in 0..2 {
        let (files, stopped) = fetch_pages(get, &pull, 1, cancelled)?;
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        // Paged by number, so bracket the pages with a second identity read.
        match fetch_identity(get, repo, number) {
            Ok(after) if after.revision() == pull.revision() => {
                return Ok(Fetched::Manifest {
                    pull,
                    files,
                    evidence: Evidence::HeadUnchanged,
                    stopped,
                });
            }
            Ok(after) => pull = after,
            // The pages are kept but cannot be proven one revision.
            Err(_) => {
                return Ok(Fetched::Manifest {
                    pull,
                    files,
                    evidence: Evidence::Unverified,
                    stopped,
                });
            }
        }
    }
    Err(ReaderError::Changed)
}

/// The pages after a failed one, for Try again (spec R22): from `page` on,
/// bracketed by the identity like the first pass. A head that moved since
/// `pull` is [`ReaderError::Changed`], so the reader keeps the code it has
/// and offers the newer comparison instead of mixing revisions (R8).
pub fn fetch_more(
    get: GetText,
    pull: &PullIdentity,
    page: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<ManifestFile>, Option<Stopped>, Evidence), ReaderError> {
    let (files, stopped) = fetch_pages(get, pull, page, cancelled)?;
    if cancelled() {
        return Err(ReaderError::Cancelled);
    }
    let evidence = match fetch_identity(get, &pull.repo, pull.number) {
        Ok(after) if after.revision() == pull.revision() => Evidence::HeadUnchanged,
        Ok(_) => return Err(ReaderError::Changed),
        Err(_) => Evidence::Unverified,
    };
    Ok((files, stopped, evidence))
}

/// Holds patch text up to `cap` bytes in all, in list order. The first patch
/// that does not fit, and every one after it, is dropped and the file marked
/// held back, so the files held are always the first ones (N15).
pub(crate) fn hold_patches(files: &mut [ManifestFile], held: &mut usize, cap: usize) {
    use crate::reader::admission::{Withheld, MAX_FILE_BYTES};
    for file in files {
        let Some(len) = file.patch.as_ref().map(String::len) else {
            continue;
        };
        if len > MAX_FILE_BYTES {
            // Admission would withhold it anyway: drop it as too large
            // without filling the hold for the files after it (P11).
            file.patch = None;
            file.held_back = Some(Withheld::TooLarge);
        } else if *held < cap && *held + len <= cap {
            *held += len;
        } else {
            *held = cap;
            file.patch = None;
            file.held_back = Some(Withheld::OverReaderLimit);
        }
    }
}

fn fetch_pages(
    get: GetText,
    pull: &PullIdentity,
    first: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<ManifestFile>, Option<Stopped>), ReaderError> {
    let mut files = Vec::new();
    let mut held = 0;
    for page in first..=last_manifest_page() {
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        match fetch_manifest_page(get, pull, page, MAX_RESPONSE_BYTES) {
            Ok(got) => {
                let more = got.more;
                let from = files.len();
                append_sorted(&mut files, got.files, |f| f.path.as_str());
                hold_patches(&mut files[from..], &mut held, PAGED_PATCH_HOLD_BYTES);
                if !more {
                    let capped = page == last_manifest_page() && pull.changed_files > files.len();
                    return Ok((files, capped.then_some(Stopped::SourceCap)));
                }
            }
            Err(error) if page == first => return Err(error),
            Err(error) => return Ok((files, Some(Stopped::PageFailed { page, error }))),
        }
    }
    Ok((files, None))
}

/// A file's raw text, as GitHub serves it from the contents API.
pub const RAW_ACCEPT: &str = "application/vnd.github.raw";

/// `path` with every byte outside the unreserved set percent-encoded, one
/// segment at a time, so a space or a non-ASCII name sits in a URL path.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One file's text at the comparison's head commit, asked for by its ID so
/// it is the revision the reader shows: the unchanged lines around the
/// file's changes come from it. FACT (live, 2026-12-23): a fork's head
/// commit is served through the base repository, the raw form has no 1 MB
/// limit, and a missing path is 404. A submodule answers JSON and a symlink
/// its target's text; the caller's check against the patch refuses both.
pub fn fetch_file(
    get: GetText,
    pull: &PullIdentity,
    path: &str,
    max_bytes: usize,
) -> Result<String, ReaderError> {
    if !valid_repo(&pull.repo) || !valid_oid(&pull.head_oid) {
        return Err(ReaderError::Invalid(pull.repo.clone()));
    }
    let named = !path.is_empty()
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if !named {
        return Err(ReaderError::Invalid(path.to_owned()));
    }
    let route = format!("repos/{}/contents/{}", pull.repo, encode_path(path));
    let query = [("ref", pull.head_oid.as_str())];
    match get(
        &route,
        &query,
        RAW_ACCEPT,
        max_bytes.min(MAX_RESPONSE_BYTES),
    ) {
        Ok(TextBody::Complete(text)) => Ok(text),
        Ok(TextBody::TooLarge) => Err(ReaderError::TooLarge),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const PULL: &str = r#"{"number":42,"node_id":"PR_x","title":"Limit retries",
        "html_url":"https://github.com/tools/demo/pull/42","state":"open","merged_at":null,
        "changed_files":2,"user":{"login":"octocat"},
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
        assert_eq!(pull.author.as_deref(), Some("octocat"));
        let merged = PULL.replace(
            r#""merged_at":null"#,
            r#""merged_at":"2026-12-01T00:00:00Z""#,
        );
        let merged = parse_identity("tools/demo", &serde_json::from_str(&merged).unwrap()).unwrap();
        assert_eq!(merged.state, PullState::Merged);
    }

    /// R44: only GitHub's own "closed" (or a merge time) is closed. A state
    /// it has never sent is not taken as closed, so it never removes a
    /// saved place.
    #[test]
    fn only_a_closed_state_or_a_merge_reads_as_closed() {
        let with = |state: &str| {
            let text = PULL.replace(r#""state":"open""#, &format!(r#""state":"{state}""#));
            parse_identity("tools/demo", &serde_json::from_str(&text).unwrap())
                .unwrap()
                .state
        };
        assert_eq!(with("closed"), PullState::Closed);
        assert_eq!(with("open"), PullState::Open);
        assert_ne!(with("locked"), PullState::Closed);
        assert_ne!(with(""), PullState::Closed);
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

    /// A scripted GitHub: the identity's head per read, the whole diff's
    /// answer, and one answer per files page.
    struct Script {
        heads: RefCell<Vec<&'static str>>,
        whole: Result<TextBody, GhError>,
        pages: Vec<Result<usize, GhError>>,
        changed: usize,
        log: RefCell<Vec<String>>,
    }

    impl Script {
        fn get(
            &self,
            path: &str,
            query: &[(&str, &str)],
            _: &str,
            _: usize,
        ) -> Result<TextBody, GhError> {
            self.log.borrow_mut().push(path.to_owned());
            if path.ends_with("/pulls/42") {
                let mut heads = self.heads.borrow_mut();
                let head = if heads.len() > 1 {
                    heads.remove(0)
                } else {
                    heads[0]
                };
                let changed = self.changed;
                let json = PULL
                    .replace("2222222222222222222222222222222222222222", &head.repeat(40))
                    .replace(
                        r#""changed_files":2"#,
                        &format!(r#""changed_files":{changed}"#),
                    );
                return Ok(TextBody::Complete(json));
            }
            if path.contains("/compare/") {
                return self.whole.clone();
            }
            let page: usize = query
                .iter()
                .find(|(k, _)| *k == "page")
                .unwrap()
                .1
                .parse()
                .unwrap();
            match &self.pages[page - 1] {
                Ok(count) => {
                    let items: Vec<String> = (0..*count)
                        .map(|n| format!(r#"{{"filename":"p{page}/f{n:03}","status":"modified","additions":1,"deletions":1,"patch":"@@ -1 +1 @@\n-a\n+b"}}"#))
                        .collect();
                    Ok(TextBody::Complete(format!("[{}]", items.join(","))))
                }
                Err(error) => Err(error.clone()),
            }
        }
    }

    fn script(
        heads: Vec<&'static str>,
        whole: Result<TextBody, GhError>,
        pages: Vec<Result<usize, GhError>>,
    ) -> Script {
        // Over 300 files unless the whole diff is to be asked for.
        let changed = match whole {
            Ok(_) => 120,
            Err(_) => 301 + pages.len() * MANIFEST_PAGE_SIZE,
        };
        Script {
            heads: RefCell::new(heads),
            whole,
            pages,
            changed,
            log: RefCell::new(Vec::new()),
        }
    }

    fn open(script: &Script, cancelled: &dyn Fn() -> bool) -> Result<Fetched, ReaderError> {
        let get = |p: &str, q: &[(&str, &str)], a: &str, m: usize| script.get(p, q, a, m);
        fetch_comparison(&get, "tools/demo", 42, cancelled)
    }

    fn refused() -> Result<TextBody, GhError> {
        Err(GhError::Http {
            status: 406,
            message: "too many files".into(),
        })
    }

    fn manifest(fetched: Fetched) -> (Vec<ManifestFile>, Evidence, Option<Stopped>) {
        match fetched {
            Fetched::Manifest {
                files,
                evidence,
                stopped,
                ..
            } => (files, evidence, stopped),
            other => panic!("expected pages, got {other:?}"),
        }
    }

    /// N15: paging holds at most a running total of patch text; past it a
    /// file keeps its metadata and is marked held back, so pages never hold
    /// more than admission could ever keep.
    #[test]
    fn paging_holds_patch_text_only_up_to_its_total() {
        let file = |path: &str, patch: Option<&str>| ManifestFile {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: None,
            patch: patch.map(str::to_owned),
            held_back: None,
        };
        let ten = "0123456789";
        let mut page = vec![file("a", Some(ten)), file("b", None), file("c", Some(ten))];
        let mut held = 0;
        hold_patches(&mut page, &mut held, 25);
        assert_eq!(held, 20);
        assert!(page.iter().all(|f| f.held_back.is_none()));
        // The next page goes on from the running total.
        let mut next = vec![file("d", Some(ten)), file("e", Some("x"))];
        hold_patches(&mut next, &mut held, 25);
        assert!(next[0].held_back.is_some() && next[0].patch.is_none());
        // Once the total is reached, every later patch is held back too.
        assert!(next[1].held_back.is_some() && next[1].patch.is_none());
    }

    /// P11: a patch over the per-file ceiling is dropped as too large
    /// and does not fill the hold, so the files after it keep theirs.
    #[test]
    fn an_oversized_patch_does_not_hold_back_the_files_after_it() {
        use crate::reader::admission::{Withheld, MAX_FILE_BYTES};
        let file = |path: &str, patch: String| ManifestFile {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            blob: None,
            patch: Some(patch),
            held_back: None,
        };
        let mut page = vec![
            file("big", "x".repeat(MAX_FILE_BYTES + 1)),
            file("small", "0123456789".into()),
        ];
        let mut held = 0;
        hold_patches(&mut page, &mut held, 25);
        assert_eq!(page[0].held_back, Some(Withheld::TooLarge));
        assert_eq!(page[0].patch, None);
        assert_eq!(page[1].held_back, None);
        assert_eq!(held, 10);
    }

    #[test]
    fn pages_bracketed_by_an_unchanged_head_are_one_revision() {
        let s = script(vec!["2"], refused(), vec![Ok(100), Ok(7)]);
        let (files, evidence, stopped) = manifest(open(&s, &|| false).unwrap());
        assert_eq!(files.len(), 107);
        assert_eq!(evidence, Evidence::HeadUnchanged);
        assert_eq!(stopped, None);
        // identity, two pages, identity again: over 300 files, no whole diff.
        assert_eq!(s.log.borrow().len(), 4);
    }

    #[test]
    fn a_head_that_moves_during_paging_restarts_once_then_reports_the_change() {
        // Moves once: the second pass is bracketed by the new head.
        let once = script(vec!["2", "3"], refused(), vec![Ok(100), Ok(1)]);
        let fetched = open(&once, &|| false).unwrap();
        let Fetched::Manifest { pull, evidence, .. } = &fetched else {
            panic!()
        };
        assert_eq!(pull.head_oid, "3".repeat(40));
        assert_eq!(*evidence, Evidence::HeadUnchanged);
        // Keeps moving: nothing mixed is shown.
        let twice = script(vec!["2", "3", "4"], refused(), vec![Ok(100), Ok(1)]);
        assert_eq!(open(&twice, &|| false), Err(ReaderError::Changed));
    }

    #[test]
    fn a_size_refusal_falls_back_to_pages() {
        let s = script(vec!["2"], Ok(TextBody::TooLarge), vec![Ok(3)]);
        let (files, ..) = manifest(open(&s, &|| false).unwrap());
        assert_eq!(files.len(), 3);
        assert!(s.log.borrow().iter().any(|p| p.contains("/compare/")));
    }

    #[test]
    fn a_failed_later_page_keeps_the_pages_before_it() {
        let timeout = GhError::Http {
            status: 502,
            message: "bad gateway".into(),
        };
        let s = script(vec!["2"], refused(), vec![Ok(100), Err(timeout.clone())]);
        let (files, evidence, stopped) = manifest(open(&s, &|| false).unwrap());
        assert_eq!(files.len(), 100);
        assert_eq!(evidence, Evidence::HeadUnchanged);
        assert_eq!(
            stopped,
            Some(Stopped::PageFailed {
                page: 2,
                error: ReaderError::Gh(timeout.clone())
            })
        );
        // The first page failing is a failed open.
        let first = script(vec!["2"], refused(), vec![Err(timeout.clone())]);
        assert_eq!(open(&first, &|| false), Err(ReaderError::Gh(timeout)));
    }

    #[test]
    fn try_again_continues_from_the_failed_page_and_refuses_a_moved_head() {
        let s = script(vec!["2"], refused(), vec![Ok(100), Ok(100), Ok(4)]);
        let get = |p: &str, q: &[(&str, &str)], a: &str, m: usize| s.get(p, q, a, m);
        let mut pull = identity();
        pull.changed_files = s.changed;
        let (files, stopped, evidence) = fetch_more(&get, &pull, 2, &|| false).unwrap();
        assert_eq!(files.len(), 104);
        assert_eq!((stopped, evidence), (None, Evidence::HeadUnchanged));
        // Pages 2 and 3 only, then the identity.
        assert_eq!(s.log.borrow().len(), 3);
        let moved = script(vec!["3"], refused(), vec![Ok(100), Ok(1)]);
        let get = |p: &str, q: &[(&str, &str)], a: &str, m: usize| moved.get(p, q, a, m);
        assert_eq!(
            fetch_more(&get, &pull, 2, &|| false),
            Err(ReaderError::Changed)
        );
    }

    #[test]
    fn closing_the_reader_stops_paging_before_the_next_request() {
        let s = script(vec!["2"], refused(), vec![Ok(100), Ok(100), Ok(100)]);
        let asked = std::cell::Cell::new(0);
        let cancelled = || {
            asked.set(asked.get() + 1);
            // Back after the first page arrived.
            s.log
                .borrow()
                .iter()
                .filter(|p| p.ends_with("/files"))
                .count()
                >= 1
        };
        assert_eq!(open(&s, &cancelled), Err(ReaderError::Cancelled));
        assert_eq!(
            s.log
                .borrow()
                .iter()
                .filter(|p| p.ends_with("/files"))
                .count(),
            1
        );
    }

    #[test]
    fn the_last_page_github_serves_is_a_source_cap_only_when_files_remain() {
        let pages: Vec<Result<usize, GhError>> =
            (0..last_manifest_page()).map(|_| Ok(100)).collect();
        let s = script(vec!["2"], refused(), pages);
        let (files, _, stopped) = manifest(open(&s, &|| false).unwrap());
        assert_eq!(files.len(), MAX_MANIFEST_FILES);
        assert_eq!(stopped, Some(Stopped::SourceCap));
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use std::cell::RefCell;

    fn pull() -> PullIdentity {
        let text = r#"{"number":42,"node_id":"PR_x","title":"t",
            "html_url":"https://github.com/tools/demo/pull/42","state":"open","merged_at":null,
            "changed_files":1,"user":{"login":"octocat"},
            "base":{"ref":"main","sha":"1111111111111111111111111111111111111111"},
            "head":{"ref":"retry","sha":"2222222222222222222222222222222222222222"}}"#;
        parse_identity("tools/demo", &serde_json::from_str(text).unwrap()).unwrap()
    }

    #[test]
    fn a_file_is_read_raw_at_the_head_commit_with_its_path_encoded() {
        let asked = RefCell::new(Vec::new());
        let get = |path: &str, query: &[(&str, &str)], accept: &str, max: usize| {
            asked.borrow_mut().push((
                path.to_owned(),
                query
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>(),
                accept.to_owned(),
                max,
            ));
            Ok(TextBody::Complete("one\ntwo\n".into()))
        };
        let text = fetch_file(&get, &pull(), "docs/Read me/Товары.md", 1 << 20).unwrap();
        assert_eq!(text, "one\ntwo\n");
        let (path, query, accept, max) = asked.borrow()[0].clone();
        assert_eq!(
            path,
            "repos/tools/demo/contents/docs/Read%20me/%D0%A2%D0%BE%D0%B2%D0%B0%D1%80%D1%8B.md"
        );
        assert_eq!(query, ["ref=2222222222222222222222222222222222222222"]);
        assert_eq!(accept, RAW_ACCEPT);
        assert_eq!(max, 1 << 20);
    }

    #[test]
    fn a_path_that_could_leave_the_repository_is_never_asked_for() {
        let get = |_: &str, _: &[(&str, &str)], _: &str, _: usize| -> Result<TextBody, GhError> {
            panic!("no request for a path like this")
        };
        for path in ["", "../secrets", "a//b", "a/./b", "/abs", "a/"] {
            assert!(
                matches!(
                    fetch_file(&get, &pull(), path, 1),
                    Err(ReaderError::Invalid(_))
                ),
                "{path:?}"
            );
        }
        // `?` and `#` are encoded, never read as a query or a fragment.
        assert_eq!(encode_path("a?b#c%d"), "a%3Fb%23c%25d");
    }

    #[test]
    fn a_missing_file_and_a_too_large_one_say_so() {
        let missing = |_: &str, _: &[(&str, &str)], _: &str, _: usize| {
            Err(GhError::Http {
                status: 404,
                message: "Not Found".into(),
            })
        };
        assert!(matches!(
            fetch_file(&missing, &pull(), "a.rs", 1),
            Err(ReaderError::Gh(GhError::Http { status: 404, .. }))
        ));
        let large = |_: &str, _: &[(&str, &str)], _: &str, _: usize| Ok(TextBody::TooLarge);
        assert_eq!(
            fetch_file(&large, &pull(), "a.rs", 1),
            Err(ReaderError::TooLarge)
        );
    }
}
