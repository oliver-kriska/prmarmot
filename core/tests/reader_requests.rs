//! Spec R24-R34 acceptance, "remote image with a controlled request
//! counter": opening a reader and a thread card whose comments carry a
//! Markdown image, an HTML image and a link sends the comparison and review
//! requests and nothing else: parsing never fetches, and an image keeps its
//! address only as a checked media address for a front end to load.

use std::cell::RefCell;

use prmarmot_core::github::diff::{fetch_comparison, Fetched};
use prmarmot_core::github::review_threads::{fetch_replies, fetch_threads};
use prmarmot_core::github::{GhError, TextBody};
use prmarmot_core::reader::comment::{parse, plain_text, Block, Inline};
use prmarmot_core::reader::media::MediaOrigin;
use serde_json::{json, Value};

const PULL: &str = r#"{"number":42,"node_id":"PR_x","title":"Limit retries",
    "html_url":"https://github.com/tools/demo/pull/42","state":"open","merged_at":null,
    "changed_files":1,
    "base":{"ref":"main","sha":"1111111111111111111111111111111111111111"},
    "head":{"ref":"retry","sha":"2222222222222222222222222222222222222222"}}"#;

const DIFF: &str = "diff --git a/src/net.rs b/src/net.rs\n--- a/src/net.rs\n+++ b/src/net.rs\n@@ -1 +1 @@\n-a\n+b\n";

const ROOT: &str = "See ![trace](https://img.example/root.png) and <img src=\"https://img.example/html.png\">, notes at [the doc](https://link.example/doc).";
const REPLY: &str = "Same here: ![second](https://img.example/reply.png)\n\n<img src='https://img.example/reply-html.png' alt='x'>";

fn threads_page() -> Value {
    json!({"data": {"repository": {"pullRequest": {
        "headRefOid": "2222222222222222222222222222222222222222",
        "reviewThreads": {
            "totalCount": 1,
            "pageInfo": {"hasNextPage": false, "endCursor": "T1"},
            "nodes": [{
                "id": "PRRT_1", "isResolved": false, "isOutdated": false,
                "path": "src/net.rs", "subjectType": "LINE",
                "diffSide": "RIGHT", "line": 1,
                "startDiffSide": null, "startLine": null,
                "originalLine": 1, "originalStartLine": null,
                "root": {
                    "totalCount": 2,
                    "pageInfo": {"endCursor": "C1"},
                    "nodes": [{
                        "id": "PRRC_1", "author": {"login": "mae"},
                        "createdAt": "2026-12-08T10:00:00Z", "body": ROOT,
                        "url": "https://github.com/tools/demo/pull/42#discussion_r1",
                        "originalCommit": {"oid": "2222222222222222222222222222222222222222"}
                    }]
                },
                "latest": {"nodes": [{"author": {"login": "kai"}, "createdAt": "2026-12-08T11:00:00Z"}]}
            }]
        }
    }}}})
}

fn replies_page() -> Value {
    json!({"data": {"node": {"comments": {
        "pageInfo": {"hasNextPage": false, "endCursor": "C2"},
        "nodes": [{
            "id": "PRRC_2", "author": {"login": "kai"},
            "createdAt": "2026-12-08T11:00:00Z", "body": REPLY
        }]
    }}}})
}

/// Every image's alt text, every image address (checked: `https`, served
/// by the host it names), and every link address, in a body.
fn walk(blocks: &[Block], images: &mut Vec<String>, links: &mut Vec<String>) {
    fn image(alt: &str, url: &str, origin: &MediaOrigin, images: &mut Vec<String>) {
        assert!(url.starts_with("https://img.example/"), "{url}");
        assert_eq!(
            *origin,
            MediaOrigin::External {
                host: "img.example".into()
            }
        );
        images.push(alt.to_owned());
    }
    fn inlines(items: &[Inline], images: &mut Vec<String>, links: &mut Vec<String>) {
        for item in items {
            match item {
                Inline::Image { alt, src } => {
                    let src = src.as_ref().expect("a checked address");
                    image(alt, &src.url, &src.origin, images);
                }
                Inline::Link { label, url } => {
                    links.push(url.clone());
                    inlines(label, images, links);
                }
                Inline::Emphasis(inner) | Inline::Strong(inner) => inlines(inner, images, links),
                _ => {}
            }
        }
    }
    for block in blocks {
        match block {
            Block::Paragraph(items) | Block::Heading(items) => inlines(items, images, links),
            Block::Quote(inner) => walk(inner, images, links),
            Block::List { items, .. } => {
                for item in items {
                    walk(item, images, links);
                }
            }
            Block::Media { media, .. } => image(&media.alt, &media.url, &media.origin, images),
            _ => {}
        }
    }
}

#[test]
fn comments_with_images_send_no_request_beyond_the_diff_and_the_review() {
    let asked = RefCell::new(Vec::<String>::new());
    let get = |path: &str, _: &[(&str, &str)], _: &str, _: usize| -> Result<TextBody, GhError> {
        asked.borrow_mut().push(format!("GET {path}"));
        if path == "repos/tools/demo/pulls/42" {
            Ok(TextBody::Complete(PULL.into()))
        } else if path.starts_with("repos/tools/demo/compare/") {
            Ok(TextBody::Complete(DIFF.into()))
        } else {
            panic!("unexpected request: {path}")
        }
    };
    let graphql = |query: &str, vars: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
        let thread_vars = vars.iter().any(|(key, _)| *key == "id");
        asked.borrow_mut().push(if thread_vars {
            "GRAPHQL replies".into()
        } else {
            "GRAPHQL threads".into()
        });
        assert!(!query.contains("img.example"));
        Ok(Some(if thread_vars {
            replies_page()
        } else {
            threads_page()
        }))
    };

    // Open: the comparison, then the first page of threads.
    let fetched = fetch_comparison(&get, "tools/demo", 42, &|| false).unwrap();
    assert!(matches!(fetched, Fetched::Whole { .. }));
    let page = fetch_threads(&graphql, "tools/demo", 42, None).unwrap();
    let thread = &page.threads[0];
    let root = thread.root.as_ref().expect("a root comment");
    // Drawing the closed card reads the root body.
    let mut images = Vec::new();
    let mut links = Vec::new();
    walk(&parse(&root.body, false), &mut images, &mut links);
    assert_eq!(asked.borrow().len(), 3, "{:?}", asked.borrow());

    // Opening the card asks for its first replies: one request, and
    // drawing them asks for nothing.
    let cursor = thread.replies_cursor.as_deref().expect("a reply cursor");
    let replies = fetch_replies(&graphql, &thread.id, cursor).unwrap();
    for reply in &replies.replies {
        let blocks = parse(&reply.body, false);
        walk(&blocks, &mut images, &mut links);
        // Drawn text never contains an address; the parsed image carries it.
        assert!(!plain_text(&blocks).contains("img.example"));
    }
    assert!(!plain_text(&parse(&root.body, false)).contains("img.example"));

    assert_eq!(
        *asked.borrow(),
        [
            "GET repos/tools/demo/pulls/42",
            "GET repos/tools/demo/compare/1111111111111111111111111111111111111111...2222222222222222222222222222222222222222",
            "GRAPHQL threads",
            "GRAPHQL replies",
        ]
    );
    // Markdown and HTML images kept their words and a checked address,
    // and parsing them asked for nothing; a link stays a link the reader
    // only opens on a click.
    assert_eq!(images, ["trace", "", "second", "x"]);
    assert_eq!(links, ["https://link.example/doc"]);
}
