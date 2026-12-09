//! Viewed marks GitHub already holds for the viewer (hub 1166, Oliver: "if
//! it's possible why not"): `PullRequest.files { path viewerViewedState }`,
//! read beside the diff, never written back. Paged by 100, at most
//! [`MAX_VIEWED_PAGES`] pages (the manifest's file cap), each answer read
//! under [`MAX_VIEWED_RESPONSE_BYTES`]. Only `VIEWED` matters to the reader:
//! `DISMISSED` (changed since) and `UNVIEWED` seed nothing. Read-only.

use serde_json::Value;

use super::diff::{valid_repo, ReaderError};
use super::review_threads::Graphql;
use super::GhError;
use crate::reader::admission::MAX_MANIFEST_FILES;

/// Files per page: GitHub's largest `first` for this connection.
pub const FILES_PER_PAGE: usize = 100;
/// Pages at most: as many files as the manifest lists.
pub const MAX_VIEWED_PAGES: usize = MAX_MANIFEST_FILES / FILES_PER_PAGE;
/// One page's answer at most. A page of 100 paths is about 10 KB; this
/// leaves room for 100 very long paths and refuses anything else.
pub const MAX_VIEWED_RESPONSE_BYTES: usize = 1024 * 1024;

/// The query. The number is inlined, as in the threads query; `after` adds
/// the page cursor variable.
pub fn viewed_query(number: u64, after: bool) -> String {
    let (var, arg) = if after {
        (",$after:String!", ", after:$after")
    } else {
        ("", "")
    };
    format!(
        "query($owner:String!,$name:String!{var}){{\n  rateLimit {{ limit cost remaining resetAt }}\n  repository(owner:$owner, name:$name){{ pullRequest(number:{number}){{ headRefOid files(first:{FILES_PER_PAGE}{arg}){{ pageInfo{{ hasNextPage endCursor }} nodes{{ path viewerViewedState }} }} }} }}\n}}"
    )
}

/// One page of the viewer's marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewedPage {
    /// Paths GitHub says the viewer marked viewed (and that have not
    /// changed since).
    pub viewed: Vec<String>,
    /// Files this page listed in any state.
    pub listed: usize,
    pub next: Option<String>,
    /// The head GitHub answered for: marks belong to that head only.
    pub head_oid: Option<String>,
}

/// Fetch one page; `after` is the previous page's cursor.
pub fn fetch_viewed(
    graphql: Graphql,
    repo: &str,
    number: u64,
    after: Option<&str>,
) -> Result<ViewedPage, ReaderError> {
    let Some((owner, name)) = repo.split_once('/').filter(|_| valid_repo(repo)) else {
        return Err(ReaderError::Invalid(format!("not a repository: {repo}")));
    };
    let query = viewed_query(number, after.is_some());
    let mut vars = vec![("owner", owner), ("name", name)];
    if let Some(after) = after {
        vars.push(("after", after));
    }
    let Some(body) = graphql(&query, &vars)? else {
        return Err(ReaderError::TooLarge);
    };
    parse_viewed(&body)
}

/// Every page for one head, at most [`MAX_VIEWED_PAGES`], up to
/// [`MAX_MANIFEST_FILES`] paths. `cancelled` is asked before each request:
/// a reader that closed sends nothing more (Q2). Pages from two heads are
/// [`ReaderError::Changed`].
pub fn fetch_all_viewed(
    graphql: Graphql,
    repo: &str,
    number: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<(String, Vec<String>), ReaderError> {
    let (mut head, mut paths, mut after) = (None, Vec::new(), None::<String>);
    for _ in 0..MAX_VIEWED_PAGES {
        if cancelled() {
            return Err(ReaderError::Cancelled);
        }
        let page = fetch_viewed(graphql, repo, number, after.as_deref())?;
        if head.is_some() && page.head_oid != head {
            return Err(ReaderError::Changed);
        }
        head = page.head_oid;
        paths.extend(page.viewed);
        paths.truncate(MAX_MANIFEST_FILES);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok((head.unwrap_or_default(), paths))
}

fn invalid(what: &str) -> ReaderError {
    ReaderError::Gh(GhError::Parse(format!("viewed files: {what}")))
}

pub fn parse_viewed(body: &Value) -> Result<ViewedPage, ReaderError> {
    let pull = body
        .pointer("/data/repository/pullRequest")
        .filter(|v| !v.is_null())
        // A denial or a missing object reads as GitHub said it.
        .ok_or_else(|| super::review_threads::missing(body, "no pull request in the response"))?;
    let files = pull.get("files").ok_or_else(|| invalid("no files"))?;
    let nodes = files
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("no file nodes"))?;
    let state = |node: &Value| {
        let path = node.get("path").and_then(Value::as_str)?;
        let state = node.get("viewerViewedState").and_then(Value::as_str)?;
        Some((path.to_owned(), state == "VIEWED"))
    };
    let known: Vec<(String, bool)> = nodes.iter().filter_map(state).collect();
    let more = files
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(ViewedPage {
        listed: known.len(),
        viewed: known
            .into_iter()
            .filter_map(|(path, viewed)| viewed.then_some(path))
            .collect(),
        next: more
            .then(|| files.pointer("/pageInfo/endCursor").and_then(Value::as_str))
            .flatten()
            .map(str::to_owned),
        head_oid: pull
            .get("headRefOid")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(head: &str, path: &str, more: bool) -> Value {
        json!({"data": {"repository": {"pullRequest": {
            "headRefOid": head,
            "files": {
                "pageInfo": {"hasNextPage": more, "endCursor": "c"},
                "nodes": [{"path": path, "viewerViewedState": "VIEWED"}]
            }
        }}}})
    }

    /// Q2: leaving the reader stops the read before its next request, not
    /// after thirty.
    #[test]
    fn a_cancelled_read_sends_no_further_page() {
        let sent = std::cell::Cell::new(0);
        let graphql = |_: &str, _: &[(&str, &str)]| {
            sent.set(sent.get() + 1);
            Ok(Some(page("abc", "a.rs", true)))
        };
        let cancelled = || sent.get() >= 1;
        let read = fetch_all_viewed(&graphql, "o/r", 1, &cancelled);
        assert!(matches!(read, Err(ReaderError::Cancelled)));
        assert_eq!(sent.get(), 1);
    }

    #[test]
    fn every_page_of_one_head_is_read_up_to_the_cap() {
        let sent = std::cell::Cell::new(0);
        let graphql = |_: &str, _: &[(&str, &str)]| {
            sent.set(sent.get() + 1);
            Ok(Some(page("abc", &format!("f{}.rs", sent.get()), true)))
        };
        let (head, paths) = fetch_all_viewed(&graphql, "o/r", 1, &|| false).unwrap();
        assert_eq!(head, "abc");
        assert_eq!(sent.get(), MAX_VIEWED_PAGES);
        assert_eq!(paths.len(), MAX_VIEWED_PAGES);
        // Pages from two heads are not one answer.
        let flip = std::cell::Cell::new(false);
        let two_heads = |_: &str, _: &[(&str, &str)]| {
            flip.set(!flip.get());
            Ok(Some(page(
                if flip.get() { "abc" } else { "def" },
                "a.rs",
                true,
            )))
        };
        assert!(matches!(
            fetch_all_viewed(&two_heads, "o/r", 1, &|| false),
            Err(ReaderError::Changed)
        ));
    }

    #[test]
    fn only_viewed_files_seed_and_the_page_says_where_it_goes_on() {
        let body = json!({"data": {"repository": {"pullRequest": {
            "headRefOid": "abc1234",
            "files": {
                "pageInfo": {"hasNextPage": true, "endCursor": "Y3Vy"},
                "nodes": [
                    {"path": "src/a.rs", "viewerViewedState": "VIEWED"},
                    {"path": "src/b.rs", "viewerViewedState": "DISMISSED"},
                    {"path": "src/c.rs", "viewerViewedState": "UNVIEWED"},
                    null
                ]
            }
        }}}});
        let page = parse_viewed(&body).unwrap();
        assert_eq!(page.viewed, ["src/a.rs"]);
        assert_eq!(page.listed, 3);
        assert_eq!(page.next.as_deref(), Some("Y3Vy"));
        assert_eq!(page.head_oid.as_deref(), Some("abc1234"));
        // The last page has no cursor even if GitHub sends one.
        let last = json!({"data": {"repository": {"pullRequest": {
            "headRefOid": "abc1234",
            "files": {"pageInfo": {"hasNextPage": false, "endCursor": "Zg"}, "nodes": []}
        }}}});
        assert_eq!(parse_viewed(&last).unwrap().next, None);
    }

    #[test]
    fn a_missing_pull_request_or_shape_is_an_error_not_an_empty_seed() {
        let gone = json!({"data": {"repository": {"pullRequest": null}},
            "errors": [{"type": "NOT_FOUND", "message": "nope"}]});
        assert!(parse_viewed(&gone).is_err());
        let odd = json!({"data": {"repository": {"pullRequest": {"files": 3}}}});
        assert!(parse_viewed(&odd).is_err());
    }

    #[test]
    fn the_query_pages_by_one_hundred_within_the_manifest_cap() {
        assert_eq!(MAX_VIEWED_PAGES * FILES_PER_PAGE, MAX_MANIFEST_FILES);
        let first = viewed_query(42, false);
        assert!(first.contains("pullRequest(number:42)"));
        assert!(first.contains("files(first:100)"));
        assert!(!first.contains("$after"));
        assert!(viewed_query(42, true).contains("files(first:100, after:$after)"));
        // A read: nothing in it changes anything.
        assert!(!first.contains("mutation"));
    }
}
