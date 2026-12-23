//! The diff reader for GitLab merge requests: read-only REST GETs, none of
//! them part of a board refresh, each sent only when someone opens a reader.
//!
//! FACT (measured 2026-12-10, gitlab.com): `raw_diffs` answers with the whole
//! merge request as one plain `diff --git` text, the same format the reader
//! already parses (411 files, 2.07 MB in 1.3 s), and keeps files the paged
//! `diffs` list leaves empty as too large. It is asked by number, not by
//! commits, so each answer is bracketed by a second identity read: the head
//! before and after must match. A server without the endpoint (404), a diff
//! over the reader's ceiling, or fewer files than the merge request counts
//! (GitLab's own diff limits) falls back to the paged list, which says how
//! far it got. Review threads come from the REST discussions list, every
//! note of a thread in one answer, with multi-line ranges GraphQL lacks.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::github::diff::{hold_patches, valid_oid, Fetched, ReaderError, Stopped};
use crate::github::review_threads::ThreadPage;
use crate::github::{GhError, GithubTransport, TextBody};
use crate::provider::ReaderPages;
use crate::reader::admission::{
    Withheld, MAX_COMMENT_BYTES, MAX_MANIFEST_FILES, MAX_RESPONSE_BYTES, MAX_REVIEW_RESPONSE_BYTES,
    PAGED_PATCH_HOLD_BYTES,
};
use crate::reader::comparison::{append_sorted, Evidence, ManifestFile, PullIdentity, PullState};
use crate::reader::description::{self, Description, MAX_DESCRIPTION_RESPONSE_BYTES};
use crate::reader::patch::ChangeKind;
use crate::reader::place::Side;
use crate::reader::review::{
    bounded_body, Comment, Edge, Subject, Thread, MAX_COMMENTS_PER_THREAD, THREADS_PER_PAGE,
};

use super::place::ProjectPlace;
use super::valid_project_path;

const JSON: &str = "application/json";
const TEXT: &str = "text/plain";
/// One merge request's JSON: a few kilobytes in practice.
const MAX_MR_BYTES: usize = 1024 * 1024;
/// Files a page of the paged diff list holds; GitLab accepted 100.
pub const PAGE_SIZE: usize = 100;
/// Discussions a page holds. Most are system notes, so one thread read
/// may go on to the next page, at most this many pages in all.
const DISCUSSION_PAGE_SIZE: usize = 100;
const DISCUSSION_PAGES_PER_READ: usize = 3;
/// The last discussions page asked for: 3,000 discussions.
const MAX_DISCUSSION_PAGE: usize = 30;

/// The last page of the paged diff list under [`MAX_MANIFEST_FILES`].
pub const fn last_page() -> usize {
    MAX_MANIFEST_FILES.div_ceil(PAGE_SIZE)
}

/// How many files GitLab counts in the merge request: `changes_count` is a
/// string, `N+` past its own limit, and empty until the diff is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Exact(usize),
    AtLeast(usize),
    Unknown,
}

impl Count {
    fn read(value: Option<&Value>) -> Count {
        let Some(text) = value.and_then(Value::as_str) else {
            return Count::Unknown;
        };
        let (digits, more) = match text.strip_suffix('+') {
            Some(digits) => (digits, true),
            None => (text, false),
        };
        match (digits.parse::<usize>(), more) {
            (Ok(n), false) => Count::Exact(n),
            (Ok(n), true) => Count::AtLeast(n),
            _ => Count::Unknown,
        }
    }

    /// Whether `files` received are fewer than the merge request holds.
    fn short_of(self, files: usize) -> bool {
        match self {
            Count::Exact(n) => files < n,
            Count::AtLeast(_) => true,
            Count::Unknown => false,
        }
    }
}

fn project(repo: &str) -> Result<String, ReaderError> {
    if !valid_project_path(repo) {
        return Err(ReaderError::Invalid(format!("not a project: {repo}")));
    }
    Ok(repo.replace('/', "%2F"))
}

fn mr_path(repo: &str, number: u64) -> Result<String, ReaderError> {
    if number == 0 {
        return Err(ReaderError::Invalid("no merge request number".into()));
    }
    Ok(format!(
        "projects/{}/merge_requests/{number}",
        project(repo)?
    ))
}

fn get(
    transport: &dyn GithubTransport,
    path: &str,
    query: &[(&str, &str)],
    accept: &str,
    max_bytes: usize,
) -> Result<(String, crate::github::Headers), ReaderError> {
    match transport.rest_text(path, query, accept, max_bytes)? {
        (TextBody::Complete(text), headers) => Ok((text, headers)),
        (TextBody::TooLarge, _) => Err(ReaderError::TooLarge),
    }
}

fn json(text: &str, what: &str) -> Result<Value, ReaderError> {
    serde_json::from_str(text)
        .map_err(|e| ReaderError::Gh(GhError::Parse(format!("{what} was not JSON: {e}"))))
}

/// One identity read: the merge request, GitLab's file count, and the
/// three commits its diff is between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub pull: PullIdentity,
    pub count: Count,
    pub refs: DiffRefs,
    /// Its project, which its comments' short addresses are read against.
    pub place: Option<ProjectPlace>,
}

/// The merge request's identity, current revision and file count.
pub fn identity(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
) -> Result<Read, ReaderError> {
    let (text, _) = get(transport, &mr_path(repo, number)?, &[], JSON, MAX_MR_BYTES)?;
    parse_identity(repo, number, &json(&text, "the merge request")?)
}

/// The error text of a merge request whose changes GitLab has not finished
/// preparing. Front ends compare it exactly to word that one case; every
/// other parse failure keeps the general sentence.
pub const NOT_READY: &str = "the changes are not ready yet; try again in a moment";

/// Whether `diff_refs` says GitLab is still preparing the diff: null, or an
/// object whose base or head revision is null.
fn not_prepared(refs: Option<&Value>) -> bool {
    match refs {
        Some(Value::Null) => true,
        Some(Value::Object(refs)) => {
            [refs.get("base_sha"), refs.get("head_sha")].contains(&Some(&Value::Null))
        }
        _ => false,
    }
}

pub fn parse_identity(repo: &str, number: u64, value: &Value) -> Result<Read, ReaderError> {
    let missing = |what: &str| ReaderError::Gh(GhError::Parse(format!("a reply without {what}")));
    let text = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| missing(pointer))
    };
    if value.get("iid").and_then(Value::as_u64) != Some(number) {
        return Err(missing("the number asked for"));
    }
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| missing("/id"))?;
    let state = match value.get("state").and_then(Value::as_str) {
        Some("opened") => PullState::Open,
        Some("merged") => PullState::Merged,
        Some("closed" | "locked") => PullState::Closed,
        _ => PullState::Unknown,
    };
    // Null until GitLab has prepared the diff of a new merge request: the
    // whole `diff_refs`, or a revision inside it. Anything else that is not
    // two strings is a malformed reply, not a wait.
    let (base_oid, head_oid) = match (text("/diff_refs/base_sha"), text("/diff_refs/head_sha")) {
        (Ok(base), Ok(head)) => (base, head),
        _ if not_prepared(value.get("diff_refs")) => {
            return Err(ReaderError::Gh(GhError::Parse(NOT_READY.into())))
        }
        _ => return Err(missing("/diff_refs")),
    };
    if !valid_oid(&base_oid) || !valid_oid(&head_oid) {
        return Err(ReaderError::Invalid(
            "a commit ID that is not hexadecimal".into(),
        ));
    }
    let web_url = text("/web_url")?;
    if !web_url.starts_with("https://") {
        return Err(ReaderError::Invalid("a link that is not https".into()));
    }
    let count = Count::read(value.get("changes_count"));
    let changed_files = match count {
        Count::Exact(n) | Count::AtLeast(n) => n,
        Count::Unknown => 0,
    };
    let refs = DiffRefs {
        base: base_oid.clone(),
        head: head_oid.clone(),
        start: text("/diff_refs/start_sha").ok().filter(|s| valid_oid(s)),
    };
    Ok(Read {
        pull: PullIdentity {
            repo: repo.to_owned(),
            number,
            node_id: format!("gid://gitlab/MergeRequest/{id}"),
            title: text("/title")?,
            html_url: web_url,
            state,
            base_ref: text("/target_branch")?,
            head_ref: text("/source_branch")?,
            base_oid,
            head_oid,
            changed_files,
            author: value
                .pointer("/author/username")
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        count,
        refs,
        place: ProjectPlace::of(value),
    })
}

/// One file's text at the merge request's head commit, at most `max_bytes`,
/// for its unchanged lines: one GET of the repository files raw route on
/// the target project, which holds a fork's head commit too. GitLab wants
/// every `/` of the file path encoded; a `.` is encoded as well, so no
/// route ever holds `..`. A path with an empty, `.` or `..` part is refused
/// before anything is sent.
pub fn file(
    transport: &dyn GithubTransport,
    pull: &PullIdentity,
    path: &str,
    max_bytes: usize,
) -> Result<String, ReaderError> {
    if !valid_oid(&pull.head_oid) {
        return Err(ReaderError::Invalid("no head commit".into()));
    }
    if path.is_empty() || path.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(ReaderError::Invalid(format!("not a file path: {path}")));
    }
    let route = format!(
        "projects/{}/repository/files/{}/raw",
        project(&pull.repo)?,
        encode_file_path(path)
    );
    let (text, _) = get(
        transport,
        &route,
        &[("ref", &pull.head_oid)],
        TEXT,
        max_bytes,
    )?;
    Ok(text)
}

/// Every byte but letters, digits, `-`, `_` and `~` percent-encoded.
fn encode_file_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() * 3);
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The merge request's description, for Details and the overview: one GET
/// of the merge request, sent only for the one someone is looking at.
/// GitLab takes about a million characters, far more than is kept, so a
/// long one is cut; an answer over the ceiling is an error, never an empty
/// description.
pub fn description(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
) -> Result<Description, GhError> {
    let read = || {
        let path = mr_path(repo, number)?;
        let (text, _) = get(transport, &path, &[], JSON, MAX_DESCRIPTION_RESPONSE_BYTES)?;
        json(&text, "the merge request")
    };
    let value = read().map_err(|error| match error {
        ReaderError::Gh(error) => error,
        ReaderError::TooLarge => GhError::Parse("description: the answer was too large".into()),
        _ => GhError::Parse("description: not a merge request".into()),
    })?;
    parse_description(number, &value)
}

/// Null is GitLab's word for no description; a reply without the field, or
/// about another merge request, is not one.
pub fn parse_description(number: u64, value: &Value) -> Result<Description, GhError> {
    if value.get("iid").and_then(Value::as_u64) != Some(number) {
        return Err(GhError::Parse(
            "description: a reply without the number asked for".into(),
        ));
    }
    let body = match value.get("description") {
        Some(Value::String(body)) => body.as_str(),
        Some(Value::Null) => "",
        _ => return Err(GhError::Parse("description: no body".into())),
    };
    let (body, truncated) = description::bounded(body);
    let updated_at = value
        .get("updated_at")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(match ProjectPlace::of(value) {
        Some(place) => Description::at(&place, body, truncated, updated_at),
        None => Description::new(body, truncated, updated_at),
    })
}

/// Files in a git diff, by its `diff --git` lines.
fn files_in(text: &str) -> usize {
    usize::from(text.starts_with("diff --git ")) + text.matches("\ndiff --git ").count()
}

/// Open a comparison: the whole raw diff when GitLab gives all of it, else
/// the paged list. `known` is an identity read moments ago for the same
/// merge request. `cancelled` is checked before every request.
pub fn comparison(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
    known: Option<PullIdentity>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Fetched, ReaderError> {
    let mut pull = match known {
        Some(pull) if pull.repo == repo && pull.number == number => pull,
        _ => identity(transport, repo, number)?.pull,
    };
    let raw = format!("{}/raw_diffs", mr_path(repo, number)?);
    // One automatic retry when the head moves under the read; a second move
    // is reported rather than chased.
    let mut moved = 0;
    loop {
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        let text = match get(transport, &raw, &[], TEXT, MAX_RESPONSE_BYTES) {
            Ok((text, _)) => text,
            Err(ReaderError::TooLarge | ReaderError::Gh(GhError::Http { status: 404, .. })) => {
                break
            }
            Err(error) => return Err(error),
        };
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        // Asked by number: the head before and after must be the same.
        let Read {
            pull: after, count, ..
        } = identity(transport, repo, number)?;
        if after.revision() != pull.revision() {
            moved += 1;
            if moved == 2 {
                return Err(ReaderError::Changed);
            }
            pull = after;
            continue;
        }
        if count.short_of(files_in(&text)) {
            // GitLab's own limits cut the diff: the paged list says so.
            break;
        }
        return Ok(Fetched::Whole { pull: after, text });
    }
    paged(transport, pull, cancelled)
}

fn paged(
    transport: &dyn GithubTransport,
    mut pull: PullIdentity,
    cancelled: &dyn Fn() -> bool,
) -> Result<Fetched, ReaderError> {
    for _ in 0..2 {
        let (files, stopped) = pages(transport, &pull, 1, cancelled)?;
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        match identity(transport, &pull.repo, pull.number) {
            Ok(Read {
                pull: after, count, ..
            }) if after.revision() == pull.revision() => {
                let stopped =
                    stopped.or_else(|| count.short_of(files.len()).then_some(Stopped::SourceCap));
                return Ok(Fetched::Manifest {
                    pull,
                    files,
                    evidence: Evidence::HeadUnchanged,
                    stopped,
                });
            }
            Ok(read) => pull = read.pull,
            Err(_) => {
                return Ok(Fetched::Manifest {
                    pull,
                    files,
                    evidence: Evidence::Unverified,
                    stopped,
                })
            }
        }
    }
    Err(ReaderError::Changed)
}

/// Try again after a failed page: the pages from `page` on, bracketed by
/// the identity like the first pass.
pub fn more(
    transport: &dyn GithubTransport,
    pull: &PullIdentity,
    page: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<ReaderPages, ReaderError> {
    let (files, stopped) = pages(transport, pull, page, cancelled)?;
    if cancelled() {
        return Err(ReaderError::Cancelled);
    }
    let evidence = match identity(transport, &pull.repo, pull.number) {
        Ok(read) if read.pull.revision() == pull.revision() => Evidence::HeadUnchanged,
        Ok(_) => return Err(ReaderError::Changed),
        Err(_) => Evidence::Unverified,
    };
    Ok((files, stopped, evidence))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim())
}

/// The next page GitLab names, if any: `X-Next-Page` is empty on the last.
fn next_page(headers: &[(String, String)]) -> Option<usize> {
    header(headers, "x-next-page").and_then(|v| v.parse().ok())
}

fn pages(
    transport: &dyn GithubTransport,
    pull: &PullIdentity,
    first: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<ManifestFile>, Option<Stopped>), ReaderError> {
    let path = format!("{}/diffs", mr_path(&pull.repo, pull.number)?);
    let per_page = PAGE_SIZE.to_string();
    let mut files = Vec::new();
    let mut held = 0;
    for page in first..=last_page() {
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        let page_text = page.to_string();
        let query = [
            ("per_page", per_page.as_str()),
            ("page", page_text.as_str()),
        ];
        let got = get(transport, &path, &query, JSON, MAX_RESPONSE_BYTES).and_then(|(text, h)| {
            let value = json(&text, "a page of changed files")?;
            let items = value.as_array().ok_or_else(|| {
                ReaderError::Gh(GhError::Parse("a page that is not a list".into()))
            })?;
            let list = items
                .iter()
                .map(manifest_file)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((list, next_page(&h)))
        });
        match got {
            Ok((list, next)) => {
                let from = files.len();
                append_sorted(&mut files, list, |f| f.path.as_str());
                hold_patches(&mut files[from..], &mut held, PAGED_PATCH_HOLD_BYTES);
                if next != Some(page + 1) {
                    return Ok((files, None));
                }
                if page == last_page() {
                    return Ok((files, Some(Stopped::SourceCap)));
                }
            }
            Err(error) if page == first => return Err(error),
            Err(error) => return Ok((files, Some(Stopped::PageFailed { page, error }))),
        }
    }
    Ok((files, None))
}

/// One file of the paged list. GitLab's `diff` is the hunks alone; a file
/// GitLab collapsed or found too large comes without them.
pub fn manifest_file(item: &Value) -> Result<ManifestFile, ReaderError> {
    let text = |key: &str| item.get(key).and_then(Value::as_str);
    let flag = |key: &str| item.get(key).and_then(Value::as_bool) == Some(true);
    let path = text("new_path")
        .or_else(|| text("old_path"))
        .filter(|p| !p.is_empty())
        .ok_or_else(|| ReaderError::Gh(GhError::Parse("a changed file without a name".into())))?
        .to_owned();
    let kind = if flag("new_file") {
        ChangeKind::Added
    } else if flag("deleted_file") {
        ChangeKind::Removed
    } else if flag("renamed_file") {
        ChangeKind::Renamed
    } else {
        ChangeKind::Modified
    };
    let withheld = flag("too_large") || flag("collapsed");
    let patch = text("diff")
        .filter(|d| !d.is_empty() && !withheld)
        .map(str::to_owned);
    let (additions, deletions) = patch.as_deref().map(counts).unwrap_or((0, 0));
    Ok(ManifestFile {
        former_path: (kind == ChangeKind::Renamed)
            .then(|| text("old_path").map(str::to_owned))
            .flatten(),
        kind,
        additions,
        deletions,
        blob: None,
        patch,
        held_back: withheld.then_some(Withheld::TooLarge),
        path,
    })
}

/// Added and removed lines of a hunks-only patch.
fn counts(patch: &str) -> (usize, usize) {
    patch
        .lines()
        .fold((0, 0), |(add, del), line| match line.as_bytes().first() {
            Some(b'+') => (add + 1, del),
            Some(b'-') => (add, del + 1),
            _ => (add, del),
        })
}

/// One read of review threads: up to [`DISCUSSION_PAGES_PER_READ`] pages of
/// discussions from `after` (a page number), keeping those on the diff.
/// The merge request's identity comes first: its head is the revision the
/// threads are read against, and the base of "outdated". Outdated threads
/// then get their quoted lines where GitLab answers for them
/// ([`add_excerpts`]).
pub fn threads(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
    web_url: &str,
    after: Option<&str>,
) -> Result<ThreadPage, ReaderError> {
    let mut page = discussion_pages(transport, repo, number, web_url, after)?;
    add_excerpts(transport, repo, number, &mut page.threads);
    Ok(page)
}

/// GraphQL pages of discussions read for excerpts in one threads read, at
/// most: the three REST pages the same read can take.
pub const MAX_EXCERPT_PAGES: usize = 3;

/// The discussions' quoted lines, 100 a page from the start, nothing else.
pub const EXCERPTS_QUERY: &str = "query($fullPath: ID!, $iid: String!, $after: String) { \
project(fullPath: $fullPath) { mergeRequest(iid: $iid) { \
discussions(first: 100, after: $after) { pageInfo { hasNextPage endCursor } \
nodes { id truncatedDiffLines { text } } } } } }";

/// The quoted lines of `threads` that are outdated, from GitLab's GraphQL
/// discussions (the REST answer has no diff text): pages are walked from
/// the start, each discussion matched by its exact ID, until every outdated
/// thread is found, the list ends or [`MAX_EXCERPT_PAGES`] were read.
/// Nothing is asked when no thread is outdated. A refused, timed-out or
/// over-ceiling page ends the walk quietly: the threads keep no excerpt.
pub fn add_excerpts(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
    threads: &mut [Thread],
) {
    let mut wanted: Vec<usize> = (0..threads.len())
        .filter(|&i| threads[i].outdated && threads[i].excerpt.is_none())
        .collect();
    if wanted.is_empty() || !valid_project_path(repo) {
        return;
    }
    let iid = number.to_string();
    let mut after: Option<String> = None;
    for _ in 0..MAX_EXCERPT_PAGES {
        let mut vars = vec![("fullPath", repo), ("iid", iid.as_str())];
        if let Some(cursor) = &after {
            vars.push(("after", cursor.as_str()));
        }
        let Ok(Some(value)) =
            transport.graphql_bounded(EXCERPTS_QUERY, &vars, MAX_REVIEW_RESPONSE_BYTES)
        else {
            return;
        };
        let Some(list) = value.pointer("/data/project/mergeRequest/discussions") else {
            return;
        };
        for node in list
            .get("nodes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(id) = node
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| id.strip_prefix("gid://gitlab/Discussion/"))
            else {
                continue;
            };
            if let Some(at) = wanted.iter().position(|&i| threads[i].id == id) {
                if let Some(excerpt) = excerpt(node.get("truncatedDiffLines")) {
                    threads[wanted[at]].excerpt = Some(excerpt);
                }
                wanted.swap_remove(at);
            }
        }
        let info = list.get("pageInfo");
        let more = info
            .and_then(|i| i.get("hasNextPage"))
            .and_then(Value::as_bool)
            == Some(true);
        after = info
            .and_then(|i| i.get("endCursor"))
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty() && c.len() <= 1024 && c.bytes().all(|b| b.is_ascii_graphic()))
            .map(str::to_owned);
        if wanted.is_empty() || !more || after.is_none() {
            return;
        }
    }
}

/// GitLab's lines above a note, up to and including its line, each with
/// its diff sign, as one bounded text; none when there are none.
fn excerpt(lines: Option<&Value>) -> Option<String> {
    let text: Vec<&str> = lines?
        .as_array()?
        .iter()
        .filter_map(|line| line.get("text").and_then(Value::as_str))
        .collect();
    if text.is_empty() {
        return None;
    }
    Some(bounded_body(&text.join("\n"), MAX_COMMENT_BYTES).0)
}

fn discussion_pages(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
    web_url: &str,
    after: Option<&str>,
) -> Result<ThreadPage, ReaderError> {
    let first = match after {
        None => 1,
        Some(cursor) => cursor
            .parse::<usize>()
            .ok()
            .filter(|p| (2..=MAX_DISCUSSION_PAGE).contains(p))
            .ok_or_else(|| ReaderError::Invalid("not a page of threads".into()))?,
    };
    let Read {
        pull,
        refs: current,
        place,
        ..
    } = identity(transport, repo, number)?;
    let place = place.map(Arc::new);
    let path = format!("{}/discussions", mr_path(repo, number)?);
    let per_page = DISCUSSION_PAGE_SIZE.to_string();
    let link = web_url.starts_with("https://").then_some(web_url);
    let mut page = ThreadPage {
        threads: Vec::new(),
        total: None,
        next: None,
        head_oid: Some(pull.head_oid.clone()),
        partial: false,
    };
    let mut at = first;
    for _ in 0..DISCUSSION_PAGES_PER_READ {
        let at_text = at.to_string();
        let query = [("per_page", per_page.as_str()), ("page", at_text.as_str())];
        let read = get(transport, &path, &query, JSON, MAX_REVIEW_RESPONSE_BYTES).and_then(
            |(text, headers)| {
                let value = json(&text, "a page of discussions")?;
                match value {
                    Value::Array(list) => Ok((list, headers)),
                    _ => Err(ReaderError::Gh(GhError::Parse(
                        "discussions that are not a list".into(),
                    ))),
                }
            },
        );
        let (list, headers) = match read {
            Ok(read) => read,
            Err(error) if at == first => return Err(error),
            // The threads read so far stay; More threads asks this page again.
            Err(_) => {
                page.next = Some(at.to_string());
                return Ok(page);
            }
        };
        for discussion in &list {
            match thread(discussion, &current, link, place.as_ref()) {
                Found::Thread(thread) => page.threads.push(*thread),
                Found::NotOnDiff => {}
                Found::Unreadable => page.partial = true,
            }
        }
        match next_page(&headers).filter(|n| *n == at + 1 && *n <= MAX_DISCUSSION_PAGE) {
            Some(next) if page.threads.len() < THREADS_PER_PAGE => at = next,
            Some(next) => {
                page.next = Some(next.to_string());
                return Ok(page);
            }
            None => return Ok(page),
        }
    }
    page.next = Some(at.to_string());
    Ok(page)
}

/// The three commits GitLab compares a note's position with: a thread is
/// current only when its position names the merge request's own diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRefs {
    pub base: String,
    pub head: String,
    pub start: Option<String>,
}

enum Found {
    Thread(Box<Thread>),
    NotOnDiff,
    Unreadable,
}

fn number_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn line_of(value: Option<&Value>) -> Option<u32> {
    value
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}

/// A side and line from a position's `old_line`/`new_line`, or a line
/// range end with its `type` (`old` removed, `new` added, none unchanged).
fn anchor(point: &Value) -> Option<(Side, u32)> {
    let old = line_of(point.get("old_line"));
    let new = line_of(point.get("new_line"));
    match point.get("type").and_then(Value::as_str) {
        Some("old") => old.map(|l| (Side::Old, l)),
        Some("new") => new.map(|l| (Side::New, l)),
        _ => new
            .map(|l| (Side::New, l))
            .or_else(|| old.map(|l| (Side::Old, l))),
    }
}

fn thread(
    discussion: &Value,
    current: &DiffRefs,
    link: Option<&str>,
    place: Option<&Arc<ProjectPlace>>,
) -> Found {
    let Some(notes) = discussion.get("notes").and_then(Value::as_array) else {
        return Found::Unreadable;
    };
    let notes: Vec<&Value> = notes
        .iter()
        .filter(|n| n.get("system").and_then(Value::as_bool) != Some(true))
        .collect();
    let Some(root) = notes.first() else {
        return Found::NotOnDiff;
    };
    let Some(position) = root.get("position").filter(|p| p.is_object()) else {
        return Found::NotOnDiff;
    };
    let Some(id) = discussion
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return Found::Unreadable;
    };
    let text = |key: &str| position.get(key).and_then(Value::as_str);
    let Some(path) = text("new_path")
        .or_else(|| text("old_path"))
        .filter(|p| !p.is_empty())
    else {
        return Found::Unreadable;
    };
    let subject = match text("position_type") {
        Some("file" | "image") => Subject::File,
        _ => Subject::Line,
    };
    let is_current = text("base_sha") == Some(current.base.as_str())
        && text("head_sha") == Some(current.head.as_str())
        && current
            .start
            .as_deref()
            .is_none_or(|start| text("start_sha") == Some(start));
    let range = position.get("line_range").filter(|r| r.is_object());
    let (end, start) = match (subject, range) {
        (Subject::File, _) => (None, None),
        (Subject::Line, Some(range)) => (
            range.get("end").and_then(anchor),
            range.get("start").and_then(anchor),
        ),
        (Subject::Line, None) => (anchor(position), None),
    };
    // A one-line range is a line.
    let start = start.filter(|s| Some(*s) != end);
    let resolved = discussion.get("resolved").and_then(Value::as_bool) == Some(true)
        || root.get("resolved").and_then(Value::as_bool) == Some(true);
    let comments: Vec<Comment> = notes
        .iter()
        .take(MAX_COMMENTS_PER_THREAD)
        .filter_map(|n| comment(n, text("head_sha"), link, place))
        .collect();
    let mut comments = comments.into_iter();
    let Some(root_comment) = comments.next() else {
        return Found::Unreadable;
    };
    let replies: Vec<Comment> = comments.collect();
    let last = notes.last().copied();
    Found::Thread(Box::new(Thread {
        id: id.to_owned(),
        path: path.to_owned(),
        subject,
        resolved,
        outdated: !is_current,
        side: end.map(|(side, _)| side),
        line: end.filter(|_| is_current).map(|(_, line)| line),
        start_side: start.map(|(side, _)| side),
        start_line: start.filter(|_| is_current).map(|(_, line)| line),
        original_line: end.map(|(_, line)| line),
        original_start_line: start.map(|(_, line)| line),
        excerpt: None,
        root: Some(root_comment),
        latest: last.map(|n| Edge {
            author: author(n),
            created_at: time(n.get("created_at")),
        }),
        total_comments: Some(notes.len()),
        replies_complete: notes.len() <= MAX_COMMENTS_PER_THREAD
            && replies.len() + 1 == notes.len(),
        replies,
        replies_cursor: None,
    }))
}

fn author(note: &Value) -> Option<String> {
    note.pointer("/author/username")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn time(value: Option<&Value>) -> Option<DateTime<Utc>> {
    value
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// A note as a comment, or `None` without an ID. The body is bounded; the
/// link is the merge request's page at the note.
fn comment(
    note: &Value,
    commit: Option<&str>,
    link: Option<&str>,
    place: Option<&Arc<ProjectPlace>>,
) -> Option<Comment> {
    let id = number_text(note.get("id"))?;
    let raw = note.get("body").and_then(Value::as_str).unwrap_or("");
    let (body, body_truncated) = bounded_body(raw, MAX_COMMENT_BYTES);
    Some(Comment {
        permalink: link.map(|url| format!("{url}#note_{id}")),
        id,
        author: author(note),
        created_at: time(note.get("created_at")),
        body,
        body_truncated,
        original_commit: commit.filter(|c| valid_oid(c)).map(str::to_owned),
        place: place.cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type Answer = Result<(TextBody, crate::github::Headers), GhError>;

    /// Hand-written answers in order; every request logged. GraphQL is
    /// never asked: the reader reads GitLab by REST GET alone.
    type GraphAnswer = Result<Option<Value>, GhError>;

    #[derive(Default)]
    struct Script {
        log: Mutex<Vec<String>>,
        answers: Mutex<VecDeque<Answer>>,
        graphs: Mutex<VecDeque<GraphAnswer>>,
    }

    impl Script {
        fn new(answers: Vec<Answer>) -> Self {
            Self {
                log: Mutex::default(),
                answers: Mutex::new(answers.into()),
                graphs: Mutex::default(),
            }
        }
        /// GraphQL answers for the excerpt follow-up, in order.
        fn graphql(self, graphs: Vec<GraphAnswer>) -> Self {
            *self.graphs.lock().unwrap() = graphs.into();
            self
        }
        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl GithubTransport for Script {
        fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
            panic!("the reader's GraphQL is bounded")
        }
        fn graphql_bounded(
            &self,
            query: &str,
            vars: &[(&str, &str)],
            max_bytes: usize,
        ) -> GraphAnswer {
            assert_eq!(query, EXCERPTS_QUERY);
            self.log
                .lock()
                .unwrap()
                .push(format!("GQL {vars:?} {max_bytes}"));
            let next = self.graphs.lock().unwrap().pop_front();
            next.unwrap_or_else(|| Err(GhError::Network("unscripted".into())))
        }
        fn rest_text(
            &self,
            path: &str,
            query: &[(&str, &str)],
            accept: &str,
            max_bytes: usize,
        ) -> Answer {
            self.log
                .lock()
                .unwrap()
                .push(format!("GET {path} {query:?} {accept} {max_bytes}"));
            let next = self.answers.lock().unwrap().pop_front();
            next.unwrap_or_else(|| Err(GhError::Network("unscripted".into())))
        }
    }

    const BASE: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";
    const NEWER: &str = "3333333333333333333333333333333333333333";
    const START: &str = "4444444444444444444444444444444444444444";
    const REPO: &str = "team/sub/app";
    const MR: &str = "projects/team%2Fsub%2Fapp/merge_requests/7";
    const URL: &str = "https://gitlab.example/team/sub/app/-/merge_requests/7";

    fn ok(text: impl Into<String>) -> Answer {
        Ok((TextBody::Complete(text.into()), Vec::new()))
    }

    fn paged(text: impl Into<String>, next: Option<usize>) -> Answer {
        let next = next.map(|n| n.to_string()).unwrap_or_default();
        Ok((
            TextBody::Complete(text.into()),
            vec![("x-next-page".into(), next)],
        ))
    }

    fn mr(head: &str, changes: Value) -> Answer {
        ok(serde_json::json!({
            "id": 900, "iid": 7, "title": "Teach the parser", "state": "opened",
            "web_url": URL, "source_branch": "topic", "target_branch": "main",
            "author": {"username": "ana"}, "changes_count": changes,
            "diff_refs": {"base_sha": BASE, "head_sha": head, "start_sha": START},
        })
        .to_string())
    }

    fn raw(files: usize) -> Answer {
        let one = |i: usize| {
            format!("diff --git a/f{i} b/f{i}\n--- a/f{i}\n+++ b/f{i}\n@@ -1 +1,2 @@\n a\n+b\n")
        };
        ok((0..files).map(one).collect::<String>())
    }

    fn not_found() -> Answer {
        Err(GhError::Http {
            status: 404,
            message: "GitLab refused the request (HTTP 404)".into(),
        })
    }

    fn never() -> bool {
        false
    }

    #[test]
    fn a_files_lines_are_one_get_of_the_raw_file_at_the_head_commit() {
        let pull = identity(&Script::new(vec![mr(HEAD, "1".into())]), REPO, 7)
            .unwrap()
            .pull;
        let script = Script::new(vec![ok("fn main() {}\n")]);
        let text = file(&script, &pull, "src/a dir/ünï.rs", 4096).unwrap();
        assert_eq!(text, "fn main() {}\n");
        assert_eq!(
            script.log(),
            [format!(
                "GET projects/team%2Fsub%2Fapp/repository/files/src%2Fa%20dir%2F%C3%BCn%C3%AF%2Ers/raw \
                 [(\"ref\", \"{HEAD}\")] text/plain 4096"
            )]
        );
    }

    #[test]
    fn a_file_path_that_could_leave_the_route_sends_nothing() {
        let pull = identity(&Script::new(vec![mr(HEAD, "1".into())]), REPO, 7)
            .unwrap()
            .pull;
        let script = Script::default();
        for path in ["", "a//b", "./a", "a/../b", "..", "a/"] {
            assert!(
                matches!(
                    file(&script, &pull, path, 4096),
                    Err(ReaderError::Invalid(_))
                ),
                "{path:?}"
            );
        }
        // A name with two dots in it is a file, encoded so the route holds none.
        let script = Script::new(vec![ok("x\n")]);
        file(&script, &pull, "a..b", 4096).unwrap();
        assert!(script.log()[0].contains("files/a%2E%2Eb/raw"));
        let mut headless = pull.clone();
        headless.head_oid = "main".into();
        assert!(matches!(
            file(&Script::default(), &headless, "a", 4096),
            Err(ReaderError::Invalid(_))
        ));
    }

    #[test]
    fn a_refused_or_oversized_file_read_says_so() {
        let pull = identity(&Script::new(vec![mr(HEAD, "1".into())]), REPO, 7)
            .unwrap()
            .pull;
        let missing = GhError::Http {
            status: 404,
            message: "404 File Not Found".into(),
        };
        let script = Script::new(vec![Err(missing), Ok((TextBody::TooLarge, Vec::new()))]);
        assert!(matches!(
            file(&script, &pull, "gone.rs", 4096),
            Err(ReaderError::Gh(GhError::Http { status: 404, .. }))
        ));
        assert!(matches!(
            file(&script, &pull, "big.rs", 4096),
            Err(ReaderError::TooLarge)
        ));
    }

    #[test]
    fn identity_reads_the_merge_request_and_its_file_count() {
        let script = Script::new(vec![mr(HEAD, "1000+".into())]);
        let read = identity(&script, REPO, 7).unwrap();
        assert_eq!(read.pull.repo, REPO);
        assert_eq!(read.pull.node_id, "gid://gitlab/MergeRequest/900");
        assert_eq!(read.pull.html_url, URL);
        assert_eq!(read.pull.state, PullState::Open);
        assert_eq!(
            (read.pull.base_ref.as_str(), read.pull.head_ref.as_str()),
            ("main", "topic")
        );
        assert_eq!(
            (read.pull.base_oid.as_str(), read.pull.head_oid.as_str()),
            (BASE, HEAD)
        );
        assert_eq!(read.pull.author.as_deref(), Some("ana"));
        assert_eq!(read.count, Count::AtLeast(1000));
        assert_eq!(read.pull.changed_files, 1000);
        assert_eq!(read.refs.start.as_deref(), Some(START));
        assert_eq!(
            script.log(),
            [format!("GET {MR} [] application/json 1048576")]
        );
        assert_eq!(Count::read(Some(&"411".into())), Count::Exact(411));
        assert_eq!(Count::read(None), Count::Unknown);
    }

    #[test]
    fn identity_refuses_an_unready_diff_another_number_or_a_plain_link() {
        let mut value: Value = serde_json::from_str(&match mr(HEAD, "1".into()) {
            Ok((TextBody::Complete(t), _)) => t,
            _ => unreachable!(),
        })
        .unwrap();
        assert!(parse_identity(REPO, 7, &value).is_ok());
        assert!(parse_identity(REPO, 8, &value).is_err(), "another number");
        value["web_url"] = "http://gitlab.example/x".into();
        assert!(parse_identity(REPO, 7, &value).is_err(), "plain http");
        value["web_url"] = URL.into();
        let refs = value["diff_refs"].clone();
        let not_ready = || ReaderError::Gh(GhError::Parse(NOT_READY.into()));
        value["diff_refs"] = Value::Null;
        assert_eq!(parse_identity(REPO, 7, &value).unwrap_err(), not_ready());
        value["diff_refs"] = refs.clone();
        value["diff_refs"]["head_sha"] = Value::Null;
        assert_eq!(parse_identity(REPO, 7, &value).unwrap_err(), not_ready());
        // Malformed, not a wait: no `diff_refs` at all, `diff_refs` that is
        // not an object, or a revision that is not a string.
        let generic = |value: &Value| {
            let error = parse_identity(REPO, 7, value).unwrap_err();
            assert!(
                matches!(&error, ReaderError::Gh(GhError::Parse(m)) if m != NOT_READY),
                "{error:?}"
            );
        };
        value.as_object_mut().unwrap().remove("diff_refs");
        generic(&value);
        value["diff_refs"] = "main".into();
        generic(&value);
        value["diff_refs"] = refs.clone();
        value["diff_refs"]["base_sha"] = 7.into();
        generic(&value);
        value["diff_refs"] = refs;
        assert!(parse_identity(REPO, 7, &value).is_ok());
        assert!(matches!(
            identity(&Script::default(), "app", 7),
            Err(ReaderError::Invalid(_))
        ));
    }

    fn described(description: Value) -> Value {
        serde_json::json!({
            "id": 900, "iid": 7, "title": "Teach the parser", "state": "opened",
            "description": description, "updated_at": "2026-12-15T08:41:25.900Z",
        })
    }

    #[test]
    fn a_description_is_one_bounded_get_of_the_merge_request() {
        let script = std::sync::Arc::new(Script::new(vec![ok(described(
            "## Why\n\nKeeps the **map**.".into(),
        )
        .to_string())]));
        let provider = crate::gitlab::GitlabProvider::new(script.clone());
        assert!(provider.reads_descriptions());
        let got = provider.description(REPO, 7).unwrap();
        assert_eq!(got.body, "## Why\n\nKeeps the **map**.");
        assert!(!got.truncated);
        assert_eq!(got.updated_at.as_deref(), Some("2026-12-15T08:41:25.900Z"));
        assert_eq!(got.blocks().len(), 2);
        assert_eq!(
            script.log(),
            [format!(
                "GET {MR} [] application/json {MAX_DESCRIPTION_RESPONSE_BYTES}"
            )]
        );
    }

    #[test]
    fn a_null_description_is_empty_and_a_reply_without_one_is_an_error() {
        let read = |value: Value| parse_description(7, &value);
        for none in [Value::Null, "".into()] {
            let got = read(described(none)).unwrap();
            assert_eq!((got.body.as_str(), got.blocks().len()), ("", 0));
        }
        let mut value = described("x".into());
        value.as_object_mut().unwrap().remove("description");
        assert!(read(value).is_err(), "no field");
        assert!(read(described(7.into())).is_err(), "not text");
        assert!(
            parse_description(8, &described("x".into())).is_err(),
            "another merge request"
        );
    }

    #[test]
    fn a_long_description_is_cut_and_an_answer_over_the_ceiling_is_an_error() {
        use crate::reader::description::MAX_DESCRIPTION_BYTES;
        let long = "é".repeat(MAX_DESCRIPTION_BYTES);
        let got = parse_description(7, &described(long.into())).unwrap();
        assert!(got.truncated && got.body.len() <= MAX_DESCRIPTION_BYTES);
        let script = Script::new(vec![Ok((TextBody::TooLarge, Vec::new()))]);
        assert!(matches!(
            description(&script, REPO, 7),
            Err(GhError::Parse(_))
        ));
    }

    /// Details words a pause, a time limit and a refusal apart, so each
    /// error arrives as the transport gave it. A project that is not a path
    /// is never asked for.
    #[test]
    fn a_refused_description_keeps_its_error_and_a_bad_project_asks_nothing() {
        let limited = GhError::ProviderRateLimited {
            provider: "GitLab",
            reset_epoch: Some(9),
            retry_after_secs: Some(60),
        };
        let busy = GhError::Http {
            status: 503,
            message: "GitLab refused the request (HTTP 503)".into(),
        };
        let script = std::sync::Arc::new(Script::new(vec![
            Err(limited.clone()),
            Err(busy.clone()),
            not_found(),
            ok("<html>"),
        ]));
        let provider = crate::gitlab::GitlabProvider::new(script.clone());
        assert_eq!(provider.description(REPO, 7).unwrap_err(), limited);
        let gave_up = provider.description(REPO, 7).unwrap_err();
        assert_eq!(gave_up, busy);
        assert!(provider.gave_up(&gave_up));
        let gone = provider.description(REPO, 7).unwrap_err();
        assert!(matches!(gone, GhError::Http { status: 404, .. }));
        assert!(!provider.gave_up(&gone));
        assert!(matches!(
            provider.description(REPO, 7),
            Err(GhError::Parse(_))
        ));
        assert_eq!(script.log().len(), 4);
        assert!(provider.description("app", 7).is_err());
        assert!(provider.description("team/../app", 7).is_err());
        assert!(provider.description(REPO, 0).is_err());
        assert_eq!(script.log().len(), 4, "nothing more was sent");
    }

    /// GitLab writes an upload as a path under the project: a picture, a
    /// link and an HTML image all get the project's own address, and a
    /// GitHub body with the same text gets none.
    #[test]
    fn an_upload_named_by_a_path_is_the_projects_own() {
        use crate::reader::comment::{Block, Inline};
        let file = "/uploads/0123456789abcdef0123456789abcdef";
        let body = format!(
            "![Trail map]({file}/map.png)\n\n[Notes]({file}/notes.pdf)\n\n<img src=\"{file}/b.png\" width=\"200\">"
        );
        let mut value = described(body.clone().into());
        value["project_id"] = 42.into();
        value["web_url"] = "https://gitlab.example/demo/atlas/-/merge_requests/7".into();
        value["references"] = serde_json::json!({"full": "demo/atlas!7"});
        let got = parse_description(7, &value).unwrap();
        let [Block::Media { media: map, .. }, Block::Paragraph(notes), Block::Media { media: b, .. }] =
            got.blocks()
        else {
            panic!("{:?}", got.blocks())
        };
        let at = format!("https://gitlab.example/-/project/42{file}");
        assert_eq!(map.url, format!("{at}/map.png"));
        assert_eq!((b.url.clone(), b.width), (format!("{at}/b.png"), Some(200)));
        assert!(map.upload.is_some() && b.upload.is_some());
        assert!(
            matches!(notes.as_slice(), [Inline::Link { url, .. }] if *url == format!("{at}/notes.pdf")),
            "{notes:?}"
        );
        let github = Description::new(body, false, None);
        assert!(!format!("{:?}", github.blocks()).contains("/uploads/"));
    }

    /// Without the project's number and address it is no address, so
    /// nothing is fetched for it and its words stand in.
    #[test]
    fn an_upload_with_no_known_project_is_never_an_address() {
        use crate::reader::comment::{Block, Inline};
        let got = parse_description(
            7,
            &described("![Trail map](/uploads/0a1b2c/map.png)".into()),
        )
        .unwrap();
        let [Block::Paragraph(inlines)] = got.blocks() else {
            panic!("{:?}", got.blocks())
        };
        assert!(
            matches!(inlines.as_slice(), [Inline::Image { alt, src: None }] if alt == "Trail map"),
            "{inlines:?}"
        );
    }

    /// Details, then the diff reader, then its threads, on one merge
    /// request: the merge request itself is read four times, each for its
    /// own purpose, beside its diff and its discussions.
    #[test]
    fn details_and_the_reader_read_the_merge_request_four_times() {
        let script = std::sync::Arc::new(Script::new(vec![
            ok(described("Why".into()).to_string()),
            mr(HEAD, "1".into()),
            raw(1),
            mr(HEAD, "1".into()),
            mr(HEAD, "1".into()),
            paged("[]", None),
        ]));
        let provider = crate::gitlab::GitlabProvider::new(script.clone());
        provider.description(REPO, 7).unwrap();
        provider.reader_comparison(REPO, 7, None, &never).unwrap();
        provider.reader_threads(REPO, 7, URL, None).unwrap();
        let log = script.log();
        let itself = format!("GET {MR} [] application/json {MAX_DESCRIPTION_RESPONSE_BYTES}");
        assert_eq!(log.iter().filter(|line| **line == itself).count(), 4);
        assert_eq!(log.len(), 6, "{log:?}");
    }

    #[test]
    fn a_whole_raw_diff_is_bracketed_by_two_identity_reads() {
        let script = Script::new(vec![mr(HEAD, "2".into()), raw(2), mr(HEAD, "2".into())]);
        let fetched = comparison(&script, REPO, 7, None, &never).unwrap();
        let Fetched::Whole { pull, text } = fetched else {
            panic!("a whole diff")
        };
        assert_eq!(pull.head_oid, HEAD);
        assert_eq!(files_in(&text), 2);
        assert_eq!(
            script.log(),
            [
                format!("GET {MR} [] application/json 1048576"),
                format!("GET {MR}/raw_diffs [] text/plain 33554432"),
                format!("GET {MR} [] application/json 1048576"),
            ]
        );
    }

    #[test]
    fn a_known_identity_saves_the_first_read() {
        let pull = parse_identity(
            REPO,
            7,
            &serde_json::from_str(&match mr(HEAD, "1".into()) {
                Ok((TextBody::Complete(t), _)) => t,
                _ => unreachable!(),
            })
            .unwrap(),
        )
        .unwrap()
        .pull;
        let script = Script::new(vec![raw(1), mr(HEAD, "1".into())]);
        let fetched = comparison(&script, REPO, 7, Some(pull), &never).unwrap();
        assert!(matches!(fetched, Fetched::Whole { .. }));
        assert_eq!(script.log().len(), 2);
    }

    #[test]
    fn a_head_that_moves_twice_is_reported_rather_than_chased() {
        let script = Script::new(vec![
            mr(HEAD, "1".into()),
            raw(1),
            mr(NEWER, "1".into()),
            raw(1),
            mr(BASE, "1".into()),
        ]);
        assert_eq!(
            comparison(&script, REPO, 7, None, &never),
            Err(ReaderError::Changed)
        );
        let script = Script::new(vec![
            mr(HEAD, "1".into()),
            raw(1),
            mr(NEWER, "1".into()),
            raw(1),
            mr(NEWER, "1".into()),
        ]);
        let Ok(Fetched::Whole { pull, .. }) = comparison(&script, REPO, 7, None, &never) else {
            panic!("one move is followed")
        };
        assert_eq!(pull.head_oid, NEWER);
    }

    fn files_page(range: std::ops::Range<usize>) -> String {
        let items: Vec<Value> = range
            .map(|i| {
                serde_json::json!({"new_path": format!("f{i:03}"), "old_path": format!("f{i:03}"),
                "diff": "@@ -1 +1,2 @@\n a\n+b\n", "new_file": false, "renamed_file": false,
                "deleted_file": false, "too_large": false, "collapsed": false})
            })
            .collect();
        Value::from(items).to_string()
    }

    #[test]
    fn without_raw_diffs_the_paged_list_is_read_and_bracketed() {
        let script = Script::new(vec![
            mr(HEAD, "150".into()),
            not_found(),
            paged(files_page(0..100), Some(2)),
            paged(files_page(100..150), None),
            mr(HEAD, "150".into()),
        ]);
        let Ok(Fetched::Manifest {
            files,
            evidence,
            stopped,
            ..
        }) = comparison(&script, REPO, 7, None, &never)
        else {
            panic!("the paged list")
        };
        assert_eq!(files.len(), 150);
        assert_eq!(evidence, Evidence::HeadUnchanged);
        assert_eq!(stopped, None);
        assert_eq!((files[0].additions, files[0].deletions), (1, 0));
        let log = script.log();
        assert_eq!(
            log[2],
            format!("GET {MR}/diffs [(\"per_page\", \"100\"), (\"page\", \"1\")] application/json 33554432")
        );
        assert_eq!(log.len(), 5);
    }

    #[test]
    fn a_raw_diff_short_of_gitlabs_count_is_read_in_pages_and_says_capped() {
        let script = Script::new(vec![
            mr(HEAD, "1000+".into()),
            raw(3),
            mr(HEAD, "1000+".into()),
            paged(files_page(0..3), None),
            mr(HEAD, "1000+".into()),
        ]);
        let Ok(Fetched::Manifest { files, stopped, .. }) =
            comparison(&script, REPO, 7, None, &never)
        else {
            panic!("the paged list")
        };
        assert_eq!(files.len(), 3);
        assert_eq!(stopped, Some(Stopped::SourceCap));
    }

    #[test]
    fn a_later_page_that_fails_keeps_the_pages_before_it() {
        let script = Script::new(vec![
            mr(HEAD, "150".into()),
            Ok((TextBody::TooLarge, Vec::new())),
            paged(files_page(0..100), Some(2)),
            Err(GhError::Network("down".into())),
            mr(HEAD, "150".into()),
        ]);
        let Ok(Fetched::Manifest { files, stopped, .. }) =
            comparison(&script, REPO, 7, None, &never)
        else {
            panic!("the paged list")
        };
        assert_eq!(files.len(), 100);
        assert!(matches!(stopped, Some(Stopped::PageFailed { page: 2, .. })));
        let pull = identity(&Script::new(vec![mr(HEAD, "150".into())]), REPO, 7)
            .unwrap()
            .pull;
        let script = Script::new(vec![
            paged(files_page(100..150), None),
            mr(HEAD, "150".into()),
        ]);
        let (more_files, stopped, evidence) = more(&script, &pull, 2, &never).unwrap();
        assert_eq!(
            (more_files.len(), stopped, evidence),
            (50, None, Evidence::HeadUnchanged)
        );
        assert!(script.log()[0].contains("(\"page\", \"2\")"));
    }

    #[test]
    fn a_paged_file_keeps_its_kind_and_a_withheld_one_says_why() {
        let file = manifest_file(&serde_json::json!({"new_path": "b.rs", "old_path": "a.rs",
            "diff": "@@ -1,2 +1 @@\n-x\n-y\n+z\n", "renamed_file": true}))
        .unwrap();
        assert_eq!(file.kind, ChangeKind::Renamed);
        assert_eq!(file.former_path.as_deref(), Some("a.rs"));
        assert_eq!((file.additions, file.deletions), (1, 2));
        assert!(file
            .to_git_diff()
            .unwrap()
            .starts_with("diff --git a/a.rs b/b.rs\nrename from a.rs"));
        let big = manifest_file(
            &serde_json::json!({"new_path": "big.md", "old_path": "big.md",
            "diff": "", "too_large": true}),
        )
        .unwrap();
        assert_eq!((big.patch, big.held_back), (None, Some(Withheld::TooLarge)));
        let gone = manifest_file(
            &serde_json::json!({"new_path": "old.rs", "old_path": "old.rs",
            "diff": "@@ -1 +0,0 @@\n-x\n", "deleted_file": true}),
        )
        .unwrap();
        assert_eq!((gone.kind, gone.former_path), (ChangeKind::Removed, None));
    }

    fn note(id: u64, author: &str, position: Value) -> Value {
        serde_json::json!({"id": id, "type": "DiffNote", "system": false, "body": format!("note {id}"),
            "author": {"username": author}, "created_at": "2026-12-01T10:00:00.000Z",
            "resolvable": true, "resolved": false, "position": position})
    }

    fn position(head: &str, old: Value, new: Value) -> Value {
        serde_json::json!({"base_sha": BASE, "start_sha": START, "head_sha": head,
            "old_path": "src/lib.rs", "new_path": "src/lib.rs", "position_type": "text",
            "old_line": old, "new_line": new, "line_range": null})
    }

    fn discussions() -> String {
        let mut range = position(HEAD, Value::Null, 12.into());
        range["line_range"] = serde_json::json!({
            "start": {"line_code": "x_8_9", "type": null, "old_line": 8, "new_line": 9},
            "end": {"line_code": "x_0_12", "type": "new", "old_line": null, "new_line": 12}});
        let mut file = position(HEAD, Value::Null, Value::Null);
        file["position_type"] = "file".into();
        let mut resolved = note(60, "ana", position(HEAD, 3.into(), 3.into()));
        resolved["resolved"] = true.into();
        serde_json::json!([
            {"id": "sys", "individual_note": true, "notes": [{"id": 1, "system": true, "body": "requested review"}]},
            {"id": "general", "individual_note": false, "notes": [note(2, "ana", Value::Null)]},
            {"id": "added", "notes": [note(10, "bo", position(HEAD, Value::Null, 5.into())),
                                      note(11, "ana", Value::Null),
                                      {"id": 12, "system": true, "body": "resolved"}]},
            {"id": "removed", "notes": [note(20, "bo", position(HEAD, 7.into(), Value::Null))]},
            {"id": "range", "notes": [note(30, "bo", range)]},
            {"id": "outdated", "notes": [note(40, "bo", position(NEWER, Value::Null, 4.into()))]},
            {"id": "file", "notes": [note(50, "bo", file)]},
            {"id": "resolved", "notes": [resolved]},
        ])
        .to_string()
    }

    /// One GraphQL page of discussions for the excerpt follow-up.
    fn excerpts(nodes: Value, next: Option<&str>) -> GraphAnswer {
        Ok(Some(
            serde_json::json!({"data": {"project": {"mergeRequest": {"discussions": {
                "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                "nodes": nodes,
            }}}}}),
        ))
    }

    fn lines(texts: &[&str]) -> Value {
        texts
            .iter()
            .map(|t| serde_json::json!({"text": t}))
            .collect()
    }

    const GQL_FIRST: &str = "GQL [(\"fullPath\", \"team/sub/app\"), (\"iid\", \"7\")] 4194304";

    /// The outdated thread gets GitLab's quoted lines, found by its exact
    /// ID on the second page; the walk stops there, and the current
    /// threads, whose lines are on screen, ask for and keep none.
    #[test]
    fn an_outdated_thread_gets_its_quoted_lines_matched_by_id() {
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)]).graphql(vec![
            excerpts(
                serde_json::json!([
                    {"id": "gid://gitlab/Discussion/added", "truncatedDiffLines": lines(&["+a"])},
                    {"id": "gid://gitlab/Discussion/outdatedX", "truncatedDiffLines": lines(&["+no"])},
                    {"id": "gid://gitlab/Note/outdated", "truncatedDiffLines": lines(&["+no"])},
                ]),
                Some("c1"),
            ),
            excerpts(
                serde_json::json!([
                    {"id": "gid://gitlab/Discussion/outdated",
                     "truncatedDiffLines": lines(&[" fn parse() {", "-    old()", "+    new()"])},
                ]),
                Some("c2"),
            ),
        ]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        let log = script.log();
        assert_eq!(
            log[2..],
            [
                GQL_FIRST.to_owned(),
                "GQL [(\"fullPath\", \"team/sub/app\"), (\"iid\", \"7\"), (\"after\", \"c1\")] 4194304".to_owned(),
            ]
        );
        let by = |id: &str| page.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(
            by("outdated").excerpt.as_deref(),
            Some(" fn parse() {\n-    old()\n+    new()")
        );
        assert!(page
            .threads
            .iter()
            .filter(|t| t.id != "outdated")
            .all(|t| t.excerpt.is_none()));
    }

    /// With no outdated thread on the diff, nothing more is asked.
    #[test]
    fn current_threads_ask_for_no_excerpt() {
        let all: Vec<Value> = serde_json::from_str(&discussions()).unwrap();
        let current: Vec<Value> = all.into_iter().filter(|d| d["id"] != "outdated").collect();
        let script = Script::new(vec![
            mr(HEAD, "1".into()),
            paged(Value::Array(current).to_string(), None),
        ]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        assert!(page.threads.iter().all(|t| !t.outdated));
        assert_eq!(script.log().len(), 2, "no GraphQL request");
    }

    /// A refused, timed-out or over-ceiling follow-up, or an answer without
    /// the list, leaves the threads as read, with no excerpt and no error.
    #[test]
    fn a_failed_follow_up_leaves_the_threads_as_read() {
        for failed in [
            Err(GhError::Http {
                status: 502,
                message: "bad gateway".into(),
            }),
            Err(GhError::Timeout("glab request exceeded 60s".into())),
            Ok(None),
            Ok(Some(serde_json::json!({"data": {"project": null}}))),
        ] {
            let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)])
                .graphql(vec![failed]);
            let page = threads(&script, REPO, 7, URL, None).unwrap();
            assert_eq!(page.threads.len(), 6);
            assert!(page.threads.iter().all(|t| t.excerpt.is_none()));
            assert_eq!(script.log().len(), 3, "one request, not retried");
        }
    }

    /// Never more than three GraphQL pages a read, however long the list.
    #[test]
    fn the_walk_stops_at_three_pages() {
        let page_of = |n: usize| excerpts(serde_json::json!([]), Some(["c1", "c2", "c3"][n]));
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)])
            .graphql(vec![page_of(0), page_of(1), page_of(2), page_of(0)]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        let asked = script.log().iter().filter(|l| l.starts_with("GQL")).count();
        assert_eq!(asked, 3);
        assert!(page.threads.iter().all(|t| t.excerpt.is_none()));
        // The list's end stops it sooner.
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)])
            .graphql(vec![excerpts(serde_json::json!([]), None)]);
        threads(&script, REPO, 7, URL, None).unwrap();
        assert_eq!(
            script.log().iter().filter(|l| l.starts_with("GQL")).count(),
            1
        );
    }

    #[test]
    fn threads_are_the_discussions_on_the_diff_placed_on_their_lines() {
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        assert_eq!(
            script.log(),
            [
                format!("GET {MR} [] application/json 1048576"),
                format!("GET {MR}/discussions [(\"per_page\", \"100\"), (\"page\", \"1\")] application/json 4194304"),
                // The outdated thread's quoted lines (refused here: none).
                GQL_FIRST.to_owned(),
            ]
        );
        let ids: Vec<&str> = page.threads.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["added", "removed", "range", "outdated", "file", "resolved"]
        );
        assert_eq!((page.next, page.partial), (None, false));
        assert_eq!(page.head_oid.as_deref(), Some(HEAD));
        let by = |id: &str| page.threads.iter().find(|t| t.id == id).unwrap();

        let added = by("added");
        assert_eq!(
            (added.side, added.line, added.outdated),
            (Some(Side::New), Some(5), false)
        );
        assert_eq!(added.path, "src/lib.rs");
        let root = added.root.as_ref().unwrap();
        assert_eq!(root.permalink.as_deref(), Some(&*format!("{URL}#note_10")));
        assert_eq!(root.original_commit.as_deref(), Some(HEAD));
        assert_eq!(added.replies.len(), 1, "the system note is not a reply");
        assert_eq!(
            (added.total_comments, added.replies_complete),
            (Some(2), true)
        );
        assert!(added.replies_cursor.is_none());
        assert_eq!(
            added.latest.as_ref().unwrap().author.as_deref(),
            Some("ana")
        );

        let removed = by("removed");
        assert_eq!((removed.side, removed.line), (Some(Side::Old), Some(7)));

        let range = by("range");
        assert_eq!(
            (range.start_side, range.start_line),
            (Some(Side::New), Some(9))
        );
        assert_eq!((range.side, range.line), (Some(Side::New), Some(12)));

        let outdated = by("outdated");
        assert!(outdated.outdated);
        assert_eq!((outdated.line, outdated.original_line), (None, Some(4)));

        let file = by("file");
        assert_eq!((file.subject, file.line), (Subject::File, None));
        assert!(by("resolved").resolved);
        assert!(!added.resolved);
    }

    /// A thread's comments, replies included, are read against the merge
    /// request's project, in the same requests as before; a reply that
    /// does not name the project leaves them as written.
    #[test]
    fn a_threads_comments_are_read_against_their_project() {
        use crate::reader::comment::{links, plain_text, Block};
        let file = "/uploads/0123456789abcdef0123456789abcdef/map.png";
        let mut list: Value = serde_json::from_str(&discussions()).unwrap();
        list[2]["notes"][0]["body"] =
            format!("As in #3 and !12, @ana.\n\n![Trail map]({file}){{width=200}}").into();
        list[2]["notes"][1]["body"] = "See [the guide](docs/guide.md).".into();
        let read = |named: bool| {
            let Ok((TextBody::Complete(text), _)) = mr(HEAD, "1".into()) else {
                panic!("the merge request")
            };
            let mut value: Value = serde_json::from_str(&text).unwrap();
            if named {
                value["project_id"] = 42.into();
                value["references"] = serde_json::json!({"full": "team/sub/app!7"});
            }
            let script = Script::new(vec![ok(value.to_string()), paged(list.to_string(), None)]);
            let page = threads(&script, REPO, 7, URL, None).unwrap();
            assert_eq!(script.log().len(), 3);
            let thread = page.threads.into_iter().find(|t| t.id == "added").unwrap();
            (thread.root.unwrap().blocks(), thread.replies[0].blocks())
        };
        let urls = |blocks: &[Block]| -> Vec<String> {
            links(std::iter::once(blocks))
                .into_iter()
                .map(|link| link.url)
                .collect()
        };
        let site = "https://gitlab.example";

        let (root, reply) = read(true);
        assert_eq!(
            urls(&root),
            [
                format!("{site}/team/sub/app/-/issues/3"),
                format!("{site}/team/sub/app/-/merge_requests/12"),
                format!("{site}/ana"),
            ]
        );
        let Some(Block::Media { media, .. }) = root.last() else {
            panic!("{root:?}")
        };
        assert_eq!(media.url, format!("{site}/-/project/42{file}"));
        assert_eq!(media.width, Some(200));
        assert!(media.upload.is_some());
        assert!(!plain_text(&root).contains("width"), "{root:?}");
        assert_eq!(
            urls(&reply),
            [format!("{site}/team/sub/app/-/blob/HEAD/docs/guide.md")]
        );

        let (root, reply) = read(false);
        assert!(urls(&root).is_empty() && urls(&reply).is_empty());
        assert!(plain_text(&root).contains("#3 and !12, @ana"));
    }

    /// The board's JSON prints `outdated_threads` for GitLab: this reader
    /// tells an outdated thread from a current one (and quotes its lines,
    /// [`add_excerpts`]), so the provider says it can.
    #[test]
    fn gitlab_says_it_tells_outdated_threads() {
        use crate::provider::Provider;
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        assert!(page.threads.iter().any(|t| t.outdated));
        assert!(page.threads.iter().any(|t| !t.outdated));
        let provider = crate::gitlab::GitlabProvider::new(std::sync::Arc::new(Script::new(vec![])));
        assert!(provider.capabilities().outdated_threads);
    }

    #[test]
    fn a_page_of_system_notes_reads_on_and_the_next_page_is_the_cursor() {
        let empty =
            serde_json::json!([{"id": "s", "notes": [{"id": 1, "system": true}]}]).to_string();
        let script = Script::new(vec![
            mr(HEAD, "1".into()),
            paged(empty.clone(), Some(2)),
            paged(empty.clone(), Some(3)),
            paged(empty, Some(4)),
        ]);
        let page = threads(&script, REPO, 7, URL, None).unwrap();
        assert!(page.threads.is_empty());
        assert_eq!(page.next.as_deref(), Some("4"));
        assert_eq!(script.log().len(), 4, "identity and three pages at most");
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)]);
        threads(&script, REPO, 7, URL, Some("4")).unwrap();
        assert!(script.log()[1].contains("(\"page\", \"4\")"));
        assert!(threads(&Script::default(), REPO, 7, URL, Some("x")).is_err());
        assert!(threads(&Script::default(), REPO, 7, URL, Some("31")).is_err());
    }

    #[test]
    fn a_plain_link_is_never_made_a_permalink() {
        let script = Script::new(vec![mr(HEAD, "1".into()), paged(discussions(), None)]);
        let page = threads(&script, REPO, 7, "javascript:alert(1)", None).unwrap();
        assert!(page
            .threads
            .iter()
            .all(|t| t.root.as_ref().unwrap().permalink.is_none()));
    }
}

/// Read-only live checks against gitlab.com through the signed-in `glab`,
/// one merge request a test so each can be timed from outside (core never
/// reads the clock): `cargo test -p prmarmot-core --features http --lib
/// gitlab::reader::live -- --ignored --nocapture --test-threads=1`.
/// Nothing is recorded or kept.
#[cfg(all(test, feature = "http"))]
mod live {
    use super::*;
    use crate::gitlab::http::GlabTransport;

    fn glab() -> GlabTransport {
        GlabTransport::new("gitlab.com").unwrap()
    }

    fn open(repo: &str, number: u64) {
        let fetched = comparison(&glab(), repo, number, None, &|| false).unwrap();
        let (kind, files, bytes) = match &fetched {
            Fetched::Whole { text, .. } => ("whole", files_in(text), text.len()),
            Fetched::Manifest { files, .. } => ("paged", files.len(), 0),
        };
        println!("{repo}!{number}: {kind}, {files} files, {bytes} bytes");
    }

    /// glab, counting the follow-up GraphQL reads.
    struct Counted(GlabTransport, std::sync::atomic::AtomicUsize);

    impl GithubTransport for Counted {
        fn graphql(&self, query: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
            self.0.graphql(query, vars)
        }
        fn graphql_bounded(
            &self,
            query: &str,
            vars: &[(&str, &str)],
            max_bytes: usize,
        ) -> Result<Option<Value>, GhError> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0.graphql_bounded(query, vars, max_bytes)
        }
        fn rest_text(
            &self,
            path: &str,
            query: &[(&str, &str)],
            accept: &str,
            max_bytes: usize,
        ) -> Result<(TextBody, crate::github::Headers), GhError> {
            self.0.rest_text(path, query, accept, max_bytes)
        }
    }

    fn read_threads(repo: &str, number: u64) {
        let counted = Counted(glab(), Default::default());
        let page = threads(&counted, repo, number, "https://gitlab.com/x", None).unwrap();
        println!(
            "{repo}!{number}: {} GraphQL follow-up requests",
            counted.1.load(std::sync::atomic::Ordering::Relaxed)
        );
        let outdated = page.threads.iter().filter(|t| t.outdated).count();
        let quoted = page.threads.iter().filter(|t| t.excerpt.is_some()).count();
        let lines = page
            .threads
            .iter()
            .filter_map(|t| t.excerpt.as_ref())
            .map(|e| e.lines().count())
            .max();
        println!(
            "{repo}!{number}: {} threads, {outdated} outdated, {quoted} with quoted lines (at most {lines:?} lines), next {:?}",
            page.threads.len(),
            page.next
        );
    }

    fn in_pages(number: u64) {
        let pull = identity(&glab(), "gitlab-org/gitlab", number).unwrap().pull;
        let Ok(Fetched::Manifest {
            files,
            evidence,
            stopped,
            ..
        }) = paged(&glab(), pull, &|| false)
        else {
            panic!("pages")
        };
        let withheld = files.iter().filter(|f| f.held_back.is_some()).count();
        println!(
            "gitlab-org/gitlab!{number} in pages: {} files, {withheld} held back, {evidence:?}, {stopped:?}",
            files.len()
        );
    }

    /// A small project of your own, as `group/project!N`, from
    /// `PRMARMOT_LIVE_GITLAB_MR`; none set skips the test.
    fn own_merge_request() -> Option<(String, u64)> {
        let value = std::env::var("PRMARMOT_LIVE_GITLAB_MR").ok()?;
        let (repo, number) = value.rsplit_once('!')?;
        Some((repo.to_owned(), number.parse().ok()?))
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn open_own_merge_request() {
        match own_merge_request() {
            Some((repo, number)) => open(&repo, number),
            None => println!("PRMARMOT_LIVE_GITLAB_MR is not set: skipped"),
        }
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn threads_own_merge_request() {
        match own_merge_request() {
            Some((repo, number)) => read_threads(&repo, number),
            None => println!("PRMARMOT_LIVE_GITLAB_MR is not set: skipped"),
        }
    }

    fn read_description(repo: &str, number: u64) {
        use crate::reader::comment::Block;
        let got = description(&glab(), repo, number).unwrap();
        let media = |b: &&Block| matches!(b, Block::Media { .. });
        println!(
            "{number}: {} bytes, cut {}, {} blocks, {} of them media, changed at {:?}",
            got.body.len(),
            got.truncated,
            got.blocks().len(),
            got.blocks().iter().filter(media).count(),
            got.updated_at
        );
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn description_own_merge_request() {
        match own_merge_request() {
            Some((repo, number)) => read_description(&repo, number),
            None => println!("PRMARMOT_LIVE_GITLAB_MR is not set: skipped"),
        }
    }

    /// Each file whose patch leaves lines out, read at the head commit and
    /// spliced: counts only, never a path.
    fn unchanged_lines(repo: &str, number: u64) {
        use crate::reader::more_lines;
        let fetched = comparison(&glab(), repo, number, None, &|| false).unwrap();
        let Fetched::Whole { pull, text } = fetched else {
            println!("{number}: paged, skipped");
            return;
        };
        for (i, f) in crate::reader::patch::scan(&text).iter().enumerate() {
            let patch = &text[f.range.clone()];
            if !more_lines::offered(patch) {
                println!("{number} file {i}: not offered ({:?})", f.kind);
                continue;
            }
            match file(&glab(), &pull, &f.path, 4 << 20) {
                Ok(read) => println!(
                    "{number} file {i}: {} lines, {} bytes; patch {} lines, spliced {:?}",
                    read.lines().count(),
                    read.len(),
                    patch.lines().count(),
                    more_lines::splice(patch, &read).map(|s| s.lines().count())
                ),
                Err(error) => println!("{number} file {i}: {error:?}"),
            }
        }
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn unchanged_lines_own_merge_request() {
        match own_merge_request() {
            Some((repo, number)) => unchanged_lines(&repo, number),
            None => println!("PRMARMOT_LIVE_GITLAB_MR is not set: skipped"),
        }
    }

    /// A merge request from a fork: its head commit read through the
    /// target project. A public merge request can be merged, closed or
    /// deleted, and its fork removed: if this one no longer answers, pick
    /// another open merge request from a fork on a public gitlab.com
    /// project (its `source_project_id` differs from `project_id`) and put
    /// its project and number here. Counts are printed, nothing is kept.
    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn unchanged_lines_gitlab_runner_8294() {
        unchanged_lines("gitlab-org/gitlab-runner", 8294);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn description_gitlab_272273() {
        read_description("gitlab-org/gitlab", 272273);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn open_gitlab_272273() {
        open("gitlab-org/gitlab", 272273);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn threads_gitlab_272273() {
        read_threads("gitlab-org/gitlab", 272273);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn open_gitlab_280293() {
        open("gitlab-org/gitlab", 280293);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn pages_gitlab_272273() {
        in_pages(272273);
    }

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn pages_gitlab_280293() {
        in_pages(280293);
    }
}
