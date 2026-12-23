//! The reader's review request (spec R24, R34, §6): one page of a pull
//! request's review threads, each with its root comment and who spoke last,
//! and, only when asked, the next replies of one thread. Separate from the
//! board: nothing here is part of a refresh, and the reader never waits on
//! it to draw code. Read-only.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::diff::{valid_repo, ReaderError};
use super::GhError;
use crate::reader::admission::MAX_COMMENT_BYTES;
use crate::reader::place::Side;
use crate::reader::review::{
    bounded_body, Comment, Edge, Subject, Thread, REPLIES_PER_PAGE, THREADS_PER_PAGE,
};

/// One GraphQL call with string variables (the transport's only kind), read
/// under the reader's review ceiling: `Ok(None)` when the answer was longer.
pub type Graphql<'a> = &'a dyn Fn(&str, &[(&str, &str)]) -> Result<Option<Value>, GhError>;

const COMMENT_FIELDS: &str = "id author{ login } createdAt body url originalCommit{ oid }";

/// The threads query. The number is inlined, as in the board's own
/// pull-request lookup; `after` adds the page cursor variable.
pub fn threads_query(number: u64, after: bool) -> String {
    let (var, arg) = if after {
        (",$after:String!", ", after:$after")
    } else {
        ("", "")
    };
    format!(
        "query($owner:String!,$name:String!{var}){{\n  rateLimit {{ limit cost remaining resetAt }}\n  repository(owner:$owner, name:$name){{ pullRequest(number:{number}){{ headRefOid reviewThreads(first:{THREADS_PER_PAGE}{arg}){{ totalCount pageInfo{{ hasNextPage endCursor }} nodes{{ id isResolved isOutdated path subjectType diffSide line startDiffSide startLine originalLine originalStartLine root: comments(first:1){{ totalCount pageInfo{{ endCursor }} nodes{{ {COMMENT_FIELDS} diffHunk }} }} latest: comments(last:1){{ nodes{{ author{{ login }} createdAt }} }} }} }} }} }}\n}}"
    )
}

/// The next replies of one thread, after `$after` (the root's cursor first).
pub fn replies_query() -> String {
    format!(
        "query($id:ID!,$after:String!){{\n  rateLimit {{ limit cost remaining resetAt }}\n  node(id:$id){{ ... on PullRequestReviewThread {{ comments(first:{REPLIES_PER_PAGE}, after:$after){{ pageInfo{{ hasNextPage endCursor }} nodes{{ {COMMENT_FIELDS} }} }} }} }}\n}}"
    )
}

/// One page of threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPage {
    pub threads: Vec<Thread>,
    /// GitHub's count of threads on the pull request.
    pub total: Option<usize>,
    /// Cursor for the next page; `None` on the last one.
    pub next: Option<String>,
    /// The head GitHub answered for, to set against the reader's revision.
    pub head_oid: Option<String>,
    /// GitHub left something out of this page (errors beside data, or a
    /// node it could not give): the list must not count itself complete.
    pub partial: bool,
}

/// One page of a thread's replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyPage {
    pub replies: Vec<Comment>,
    pub next: Option<String>,
    /// GitHub left a reply out (errors beside data, or a null node): the
    /// conversation must not read as whole (P6).
    pub partial: bool,
}

/// Fetch one page of threads; `after` is the previous page's cursor.
pub fn fetch_threads(
    graphql: Graphql,
    repo: &str,
    number: u64,
    after: Option<&str>,
) -> Result<ThreadPage, ReaderError> {
    let Some((owner, name)) = repo.split_once('/').filter(|_| valid_repo(repo)) else {
        return Err(ReaderError::Invalid(format!("not a repository: {repo}")));
    };
    let query = threads_query(number, after.is_some());
    let mut vars = vec![("owner", owner), ("name", name)];
    if let Some(after) = after {
        vars.push(("after", after));
    }
    let Some(body) = graphql(&query, &vars)? else {
        return Err(ReaderError::TooLarge);
    };
    parse_threads(&body)
}

/// Fetch the next replies of `thread_id` after `after`.
pub fn fetch_replies(
    graphql: Graphql,
    thread_id: &str,
    after: &str,
) -> Result<ReplyPage, ReaderError> {
    if thread_id.is_empty() || after.is_empty() {
        return Err(ReaderError::Invalid("no thread or cursor".into()));
    }
    let Some(body) = graphql(&replies_query(), &[("id", thread_id), ("after", after)])? else {
        return Err(ReaderError::TooLarge);
    };
    parse_replies(&body)
}

fn invalid(what: &str) -> ReaderError {
    ReaderError::Gh(GhError::Parse(format!("review threads: {what}")))
}

/// With no data where it should be, GitHub's own `errors` say why (a
/// denial, a missing object); only an answer without them is a bad shape.
pub(crate) fn missing(body: &Value, what: &str) -> ReaderError {
    // GitHub's FORBIDDEN is a denial whatever its words (an organization's
    // OAuth App restrictions, SAML): read like an HTTP 403 (P14).
    let forbidden = body
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| {
            errors
                .iter()
                .find(|e| e.get("type").and_then(Value::as_str) == Some("FORBIDDEN"))
        });
    if let Some(error) = forbidden {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Forbidden")
            .to_owned();
        return ReaderError::Gh(GhError::Http {
            status: 403,
            message,
        });
    }
    match super::query::check_graphql_errors(body) {
        Err(error) => ReaderError::Gh(error),
        Ok(()) => invalid(what),
    }
}

fn has_errors(body: &Value) -> bool {
    body.get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| !errors.is_empty())
}

pub fn parse_threads(body: &Value) -> Result<ThreadPage, ReaderError> {
    let pull = body
        .pointer("/data/repository/pullRequest")
        .filter(|v| !v.is_null())
        .ok_or_else(|| missing(body, "no pull request in the response"))?;
    let threads = pull
        .get("reviewThreads")
        .ok_or_else(|| invalid("no reviewThreads"))?;
    let nodes = threads
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("no thread nodes"))?;
    Ok(ThreadPage {
        // A node GitHub could not give (null) is skipped, not invented.
        threads: nodes.iter().filter_map(thread).collect(),
        total: count(threads.get("totalCount")),
        next: next_cursor(threads),
        head_oid: text(pull.get("headRefOid")),
        partial: has_errors(body) || nodes.iter().any(Value::is_null),
    })
}

pub fn parse_replies(body: &Value) -> Result<ReplyPage, ReaderError> {
    let comments = body
        .pointer("/data/node/comments")
        .filter(|v| !v.is_null())
        .ok_or_else(|| missing(body, "no thread in the response"))?;
    let nodes = comments
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("no reply nodes"))?;
    Ok(ReplyPage {
        replies: nodes.iter().filter_map(comment).collect(),
        next: next_cursor(comments),
        partial: has_errors(body) || nodes.iter().any(Value::is_null),
    })
}

fn thread(node: &Value) -> Option<Thread> {
    let id = text(node.get("id"))?;
    let path = text(node.get("path"))?;
    let subject = match node.get("subjectType").and_then(Value::as_str) {
        Some("FILE") => Subject::File,
        _ => Subject::Line,
    };
    let root_conn = node.get("root");
    let root = root_conn
        .and_then(|r| r.get("nodes"))
        .and_then(Value::as_array)
        .and_then(|n| n.first())
        .and_then(comment);
    let excerpt = root_conn
        .and_then(|r| r.pointer("/nodes/0/diffHunk"))
        .and_then(Value::as_str)
        .map(|h| bounded_body(h, MAX_COMMENT_BYTES).0);
    let total_comments = count(root_conn.and_then(|r| r.get("totalCount")));
    let root_cursor = root_conn
        .and_then(|r| r.pointer("/pageInfo/endCursor"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let latest = node
        .pointer("/latest/nodes/0")
        .filter(|v| !v.is_null())
        .map(|n| Edge {
            author: login(n),
            created_at: time(n.get("createdAt")),
        });
    // Only the root is loaded; a thread of one comment has no replies to page.
    let replies_complete = total_comments == Some(1);
    Some(Thread {
        id,
        path,
        subject,
        resolved: node.get("isResolved").and_then(Value::as_bool) == Some(true),
        outdated: node.get("isOutdated").and_then(Value::as_bool) == Some(true),
        side: side(node.get("diffSide")),
        line: line(node.get("line")),
        start_side: side(node.get("startDiffSide")),
        start_line: line(node.get("startLine")),
        original_line: line(node.get("originalLine")),
        original_start_line: line(node.get("originalStartLine")),
        excerpt,
        root,
        latest,
        total_comments,
        replies: Vec::new(),
        replies_complete,
        replies_cursor: if replies_complete { None } else { root_cursor },
    })
}

/// A comment, or `None` when GitHub gave no ID. The body is bounded.
fn comment(node: &Value) -> Option<Comment> {
    let id = text(node.get("id"))?;
    let raw = node.get("body").and_then(Value::as_str).unwrap_or("");
    let (body, body_truncated) = bounded_body(raw, MAX_COMMENT_BYTES);
    Some(Comment {
        id,
        author: login(node),
        created_at: time(node.get("createdAt")),
        body,
        body_truncated,
        original_commit: text(node.pointer("/originalCommit/oid")),
        permalink: text(node.get("url")).filter(|u| u.starts_with("https://")),
        place: None,
    })
}

fn next_cursor(conn: &Value) -> Option<String> {
    if conn
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return None;
    }
    text(conn.pointer("/pageInfo/endCursor"))
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn login(node: &Value) -> Option<String> {
    text(node.pointer("/author/login"))
}

fn time(v: Option<&Value>) -> Option<DateTime<Utc>> {
    v.and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn line(v: Option<&Value>) -> Option<u32> {
    v.and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
}

fn side(v: Option<&Value>) -> Option<Side> {
    match v.and_then(Value::as_str) {
        Some("LEFT") => Some(Side::Old),
        Some("RIGHT") => Some(Side::New),
        _ => None,
    }
}

fn count(v: Option<&Value>) -> Option<usize> {
    v.and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    /// P14: GitHub's FORBIDDEN is a denial whatever its words, so the
    /// reader says the sign-in can't read threads, not Try again.
    #[test]
    fn a_forbidden_error_is_a_denial_whatever_its_words() {
        let body = json!({
            "data": {"repository": null, "node": null},
            "errors": [{
                "type": "FORBIDDEN",
                "message": "Although you appear to have the correct authorization credentials, the `acme` organization has enabled OAuth App access restrictions."
            }]
        });
        let denied = |error: ReaderError| crate::reader::copy::review_failure(&error).1;
        assert!(denied(parse_threads(&body).unwrap_err()));
        assert!(denied(parse_replies(&body).unwrap_err()));
    }

    type Call = (String, Vec<(String, String)>);

    fn page() -> Value {
        json!({"data": {"repository": {"pullRequest": {
            "headRefOid": "abc123",
            "reviewThreads": {
                "totalCount": 30,
                "pageInfo": {"hasNextPage": true, "endCursor": "T25"},
                "nodes": [
                    {
                        "id": "PRRT_1", "isResolved": false, "isOutdated": false,
                        "path": "src/net.rs", "subjectType": "LINE",
                        "diffSide": "RIGHT", "line": 42,
                        "startDiffSide": "RIGHT", "startLine": 40,
                        "originalLine": 41, "originalStartLine": 39,
                        "root": {
                            "totalCount": 3,
                            "pageInfo": {"endCursor": "C1"},
                            "nodes": [{
                                "id": "PRRC_1", "author": {"login": "mae"},
                                "createdAt": "2026-12-08T10:00:00Z",
                                "body": "Does this time out?",
                                "url": "https://github.com/o/r/pull/7#discussion_r1",
                                "originalCommit": {"oid": "def456"},
                                "diffHunk": "@@ -1,2 +1,3 @@"
                            }]
                        },
                        "latest": {"nodes": [{"author": {"login": "kai"}, "createdAt": "2026-12-08T12:00:00Z"}]}
                    },
                    {
                        "id": "PRRT_2", "isResolved": true, "isOutdated": true,
                        "path": "README.md", "subjectType": "FILE",
                        "diffSide": "LEFT", "line": null,
                        "startDiffSide": null, "startLine": null,
                        "originalLine": null, "originalStartLine": null,
                        "root": {
                            "totalCount": 1,
                            "pageInfo": {"endCursor": "C9"},
                            "nodes": [{
                                "id": "PRRC_9", "author": null,
                                "createdAt": "2026-12-07T09:00:00Z",
                                "body": "old", "url": "javascript:alert(1)",
                                "originalCommit": null
                            }]
                        },
                        "latest": {"nodes": [{"author": null, "createdAt": "2026-12-07T09:00:00Z"}]}
                    },
                    null,
                    {"id": "PRRT_3"}
                ]
            }
        }}}})
    }

    /// N8: an answer that carries GraphQL `errors` instead of the pull
    /// request is read as those errors, so a denial reads as one.
    #[test]
    fn graphql_errors_are_read_not_taken_for_a_bad_shape() {
        use crate::reader::copy::{review_failure, THREADS_DENIED, THREADS_FAILED};
        // Live shape (gh api graphql, 2026-12-09, a pull number that does not
        // exist in rust-lang/rust): data with a null pull request, plus errors.
        let missing = json!({"data":{"repository":{"pullRequest":null}},"errors":[{
            "type":"NOT_FOUND","path":["repository","pullRequest"],
            "locations":[{"line":1,"column":56}],
            "message":"Could not resolve to a PullRequest with the number of 999999999."}]});
        let error = parse_threads(&missing).unwrap_err();
        assert!(
            matches!(&error, ReaderError::Gh(GhError::GraphqlErrors(m)) if m[0].contains("Could not resolve")),
            "{error:?}"
        );
        assert_eq!(review_failure(&error), (THREADS_FAILED, false));
        // Hand-written after GitHub's documented error form (not captured
        // live: producing it needs a token made for the purpose).
        for message in [
            "Resource not accessible by personal access token",
            "Resource protected by organization SAML enforcement. You must grant your \
             Personal Access token access to this organization.",
        ] {
            let denied = json!({"data":{"repository":null},"errors":[{
                "type":"FORBIDDEN","path":["repository"],"message": message}]});
            let error = parse_threads(&denied).unwrap_err();
            assert_eq!(review_failure(&error), (THREADS_DENIED, true), "{message}");
        }
        // Replies read the same way: a denial (P14).
        let gone = json!({"data":{"node":null},"errors":[{"type":"FORBIDDEN",
            "message":"Resource not accessible by personal access token"}]});
        let error = parse_replies(&gone).unwrap_err();
        assert_eq!(review_failure(&error), (THREADS_DENIED, true));
    }

    /// N8: errors beside data, or a node GitHub could not give, make the page
    /// partial, so the list never counts itself complete over the gap.
    #[test]
    fn a_page_with_errors_or_missing_nodes_is_partial() {
        let whole = json!({"data":{"repository":{"pullRequest":{"headRefOid":"h",
            "reviewThreads":{"totalCount":0,"pageInfo":{"hasNextPage":false,"endCursor":null},
            "nodes":[]}}}}});
        assert!(!parse_threads(&whole).unwrap().partial);
        // The fixture page holds a null node.
        assert!(parse_threads(&page()).unwrap().partial);
        let mut with_errors = whole.clone();
        with_errors["errors"] = json!([{"type":"FORBIDDEN","path":["repository","pullRequest",
            "reviewThreads","nodes",3],"message":"Resource not accessible"}]);
        assert!(parse_threads(&with_errors).unwrap().partial);
    }

    /// GitHub's comments have no project beside them: another forge's
    /// shorthand stays the words it is, and each body parses exactly as
    /// `comment::parse` reads it, root and reply alike.
    #[test]
    fn a_comment_is_parsed_as_written_with_no_project_beside_it() {
        use crate::reader::comment::{links, parse, plain_text};
        let written = "See #3, !12, @sam and [guide](docs/guide.md).\n\n\
            ![map](/uploads/0123456789abcdef0123456789abcdef/map.png){width=200}\n\n\
            [whole](https://github.com/o/r/pull/8) ![shot](https://github.com/user-attachments/assets/1)";
        let mut body = page();
        body["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["root"]["nodes"]
            [0]["body"] = json!(written);
        let threads = parse_threads(&body).unwrap().threads;
        let replies = parse_replies(&json!({"data": {"node": {"comments": {
            "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": [{"id": "PRRC_9", "author": {"login": "sam"}, "body": written}]}}}}))
        .unwrap()
        .replies;
        for comment in [threads[0].root.as_ref().unwrap(), &replies[0]] {
            assert_eq!(comment.place, None);
            assert_eq!(comment.body, written);
            let blocks = comment.blocks();
            assert_eq!(blocks, parse(written, false));
            let urls: Vec<String> = links([blocks.as_slice()])
                .into_iter()
                .map(|link| link.url)
                .collect();
            assert_eq!(urls, ["https://github.com/o/r/pull/8"]);
            let words = plain_text(&blocks);
            assert!(words.contains("See #3, !12, @sam and"), "{words}");
            assert!(words.contains("{width=200}"), "{words}");
        }
    }

    /// Image privacy, counted (R32): a page whose comments carry images in
    /// every form GitHub accepts costs exactly the one threads request, and
    /// drawn text never contains an address: the parsed image carries it,
    /// checked, and a refused one is not kept at all.
    #[test]
    fn images_in_comments_cost_no_request_and_keep_only_checked_addresses() {
        let mut body = page();
        let images = "![chart](https://img.tracker.example/p.png) \
            <img src=\"https://img.tracker.example/q.gif\"> \
            ![logo][ref]\n\n[ref]: https://img.tracker.example/r.svg \
            [![badge](https://img.tracker.example/s.svg)](https://ci.example/run)\n\n\
            Refused: ![js](javascript:alert(1)) ![data](data:image/png;base64,AAAA) \
            <img alt=user src=\"https://u:p@img.tracker.example/t.png\"> \
            ![idn](https://ímg.tracker.example/u.png)";
        body["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["root"]["nodes"]
            [0]["body"] = json!(images);
        let calls = RefCell::new(0usize);
        let graphql = |_: &str, _: &[(&str, &str)]| {
            *calls.borrow_mut() += 1;
            Ok(Some(body.clone()))
        };
        let page = fetch_threads(&graphql, "o/r", 7, None).unwrap();
        assert_eq!(*calls.borrow(), 1);
        let root = page.threads[0].root.as_ref().unwrap();
        use crate::reader::comment::{Block, Inline};
        use crate::reader::media::MediaOrigin;
        let blocks = crate::reader::comment::parse(&root.body, root.body_truncated);
        fn image_refs(inlines: &[Inline], out: &mut Vec<(String, Option<String>)>) {
            for inline in inlines {
                match inline {
                    Inline::Image { alt, src } => {
                        if let Some(src) = src {
                            // Checked: https, and named for the host it is
                            // served from, so a front end can ask first.
                            assert!(src.url.starts_with("https://"), "{src:?}");
                            assert_eq!(
                                src.origin,
                                MediaOrigin::External {
                                    host: "img.tracker.example".into()
                                }
                            );
                        }
                        out.push((alt.clone(), src.as_ref().map(|s| s.url.clone())));
                    }
                    Inline::Link { label, .. } => image_refs(label, out),
                    Inline::Strong(inner) | Inline::Emphasis(inner) => image_refs(inner, out),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        for block in &blocks {
            if let Block::Paragraph(inlines) = block {
                image_refs(inlines, &mut found);
            }
        }
        let kept = |url: &str| Some(format!("https://img.tracker.example/{url}"));
        // Inline, linked and HTML images keep their words and a checked
        // address; `javascript:`, `data:`, userinfo and a host outside
        // ASCII keep only their words.
        assert_eq!(
            found,
            [
                ("chart".to_owned(), kept("p.png")),
                (String::new(), kept("q.gif")),
                ("badge".to_owned(), kept("s.svg")),
                ("js".to_owned(), None),
                ("data".to_owned(), None),
                ("user".to_owned(), None),
                ("idn".to_owned(), None),
            ]
        );
        // What is drawn and read aloud names no image address.
        let mut texts = vec![crate::reader::comment::plain_text(&blocks)];
        for block in &blocks {
            if let Block::Paragraph(inlines) = block {
                texts.push(
                    crate::reader::comment_view::flatten(
                        inlines,
                        crate::reader::comment_view::Marks::default(),
                    )
                    .text,
                );
            }
        }
        for text in &texts {
            // The one exception is words the author typed: the reference
            // definition, which is text, not an image.
            let text = text.replace("[ref]: https://img.tracker.example/r.svg", "");
            for address in [
                "img.tracker.example",
                "p.png",
                "q.gif",
                "s.svg",
                "t.png",
                "u.png",
            ] {
                assert!(!text.contains(address), "{text}");
            }
        }
        let drawn = format!("{blocks:?}");
        for refused in ["javascript", "data:image", "u:p@", "ímg"] {
            assert!(!drawn.contains(refused), "{drawn}");
        }
        // The reference definition is literal text, drawn, never followed,
        // and the only link left is the explicit one around the badge.
        assert!(drawn.contains("r.svg"));
        let links = crate::reader::comment::links([blocks.as_slice()]);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].url, "https://ci.example/run");
    }

    #[test]
    fn a_page_of_threads_is_read_without_guessing() {
        let page = parse_threads(&page()).unwrap();
        assert_eq!(page.total, Some(30));
        assert_eq!(page.next.as_deref(), Some("T25"));
        assert_eq!(page.head_oid.as_deref(), Some("abc123"));
        // The null node and the node without a path are skipped.
        assert_eq!(page.threads.len(), 2);

        let a = &page.threads[0];
        assert_eq!((a.side, a.line), (Some(Side::New), Some(42)));
        assert_eq!((a.start_side, a.start_line), (Some(Side::New), Some(40)));
        assert_eq!(
            (a.original_line, a.original_start_line),
            (Some(41), Some(39))
        );
        assert_eq!(a.excerpt.as_deref(), Some("@@ -1,2 +1,3 @@"));
        let root = a.root.as_ref().unwrap();
        assert_eq!(root.author.as_deref(), Some("mae"));
        assert_eq!(root.original_commit.as_deref(), Some("def456"));
        assert!(root.permalink.is_some());
        assert_eq!(a.latest.as_ref().unwrap().author.as_deref(), Some("kai"));
        assert_eq!(a.total_comments, Some(3));
        assert!(!a.replies_complete);
        assert_eq!(a.replies_cursor.as_deref(), Some("C1"));

        let b = &page.threads[1];
        assert_eq!(b.subject, Subject::File);
        assert!(b.resolved && b.outdated);
        assert_eq!((b.side, b.line), (Some(Side::Old), None));
        let root = b.root.as_ref().unwrap();
        // A deleted account stays unknown; a non-HTTPS link is dropped.
        assert_eq!(root.author, None);
        assert_eq!(root.permalink, None);
        assert!(b.replies_complete);
        assert_eq!(b.replies_cursor, None);
    }

    #[test]
    fn the_last_page_has_no_cursor_and_a_missing_pull_request_is_an_error() {
        let mut body = page();
        body["data"]["repository"]["pullRequest"]["reviewThreads"]["pageInfo"]["hasNextPage"] =
            json!(false);
        assert_eq!(parse_threads(&body).unwrap().next, None);
        let missing = json!({"data": {"repository": {"pullRequest": null}}});
        assert!(parse_threads(&missing).is_err());
    }

    #[test]
    fn a_long_body_is_cut_and_marked() {
        let mut body = page();
        let long = "é".repeat(MAX_COMMENT_BYTES);
        body["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["root"]["nodes"]
            [0]["body"] = json!(long);
        let page = parse_threads(&body).unwrap();
        let root = page.threads[0].root.as_ref().unwrap();
        assert!(root.body_truncated);
        assert!(root.body.len() <= MAX_COMMENT_BYTES);
    }

    #[test]
    fn requests_send_the_cursor_only_when_there_is_one() {
        let calls: RefCell<Vec<Call>> = RefCell::default();
        let graphql = |q: &str, vars: &[(&str, &str)]| {
            calls.borrow_mut().push((
                q.to_owned(),
                vars.iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            ));
            Ok(Some(page()))
        };
        fetch_threads(&graphql, "o/r", 7, None).unwrap();
        fetch_threads(&graphql, "o/r", 7, Some("T25")).unwrap();
        let calls = calls.borrow();
        assert!(!calls[0].0.contains("$after"));
        assert!(calls[0].0.contains("pullRequest(number:7)"));
        assert_eq!(calls[0].1.len(), 2);
        assert!(calls[1].0.contains("after:$after"));
        assert_eq!(calls[1].1[2], ("after".into(), "T25".into()));
        assert!(fetch_threads(&graphql, "../r", 7, None).is_err());
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn replies_are_read_in_order_with_their_cursor() {
        let body = json!({"data": {"node": {"comments": {
            "pageInfo": {"hasNextPage": false, "endCursor": "C3"},
            "nodes": [
                {"id": "PRRC_2", "author": {"login": "kai"}, "createdAt": "2026-12-08T11:00:00Z", "body": "No."},
                {"id": "PRRC_3", "author": {"login": "mae"}, "createdAt": "2026-12-08T12:00:00Z", "body": "OK"}
            ]
        }}}});
        let page = parse_replies(&body).unwrap();
        assert_eq!(page.next, None);
        assert!(!page.partial);
        // A null node or errors beside data: GitHub left a reply out (P6).
        let gap = json!({"data": {"node": {"comments": {
            "pageInfo": {"hasNextPage": false, "endCursor": "C3"},
            "nodes": [null, {"id": "PRRC_3", "author": {"login": "mae"}, "createdAt": "2026-12-08T12:00:00Z", "body": "OK"}]
        }}}});
        assert!(parse_replies(&gap).unwrap().partial);
        let ids: Vec<_> = page.replies.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["PRRC_2", "PRRC_3"]);
        let empty = |_: &str, _: &[(&str, &str)]| Ok(Some(json!({})));
        assert!(fetch_replies(&empty, "PRRT_1", "").is_err());
        assert!(fetch_replies(&empty, "PRRT_1", "C1").is_err());
    }

    #[test]
    fn an_answer_past_the_review_ceiling_is_too_large_not_empty() {
        let over = |_: &str, _: &[(&str, &str)]| Ok(None);
        assert!(matches!(
            fetch_threads(&over, "o/r", 7, None),
            Err(ReaderError::TooLarge)
        ));
        assert!(matches!(
            fetch_replies(&over, "PRRT_1", "C1"),
            Err(ReaderError::TooLarge)
        ));
    }
}
