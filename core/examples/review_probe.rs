//! Fetch one pull request's review threads the way the diff reader does,
//! through `gh` or a token: the first page, every further page up to the
//! reader's bound, and one page of replies of the first thread that has any.
//! Read-only GraphQL queries. Prints counts and shapes, never comment bodies.
//!
//! cargo run -p prmarmot-core --features http --example review_probe -- gh|token owner/name 123

// A probe, not core: it times its own requests.
#![allow(clippy::disallowed_methods)]

use std::sync::Arc;
use std::time::Instant;

use prmarmot_core::github::gh_cli;
use prmarmot_core::github::http::HttpTransport;
use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::github::review_threads;
use prmarmot_core::github::{GithubTransport, RestTransport, StaticToken};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::review::ReviewIndex;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (mode, repo, number) = (&args[1], &args[2], args[3].parse::<u64>().unwrap());
    let provider: Box<dyn Provider> = match mode.as_str() {
        "gh" => Box::new(GithubProvider::for_cli("github.com")),
        _ => {
            // The token never leaves this process and is never printed.
            let out = std::process::Command::new(gh_cli::resolve_gh_path())
                .args(["auth", "token", "--hostname", "github.com"])
                .output()
                .expect("a gh login to borrow a token from");
            let token = String::from_utf8(out.stdout).unwrap().trim().to_owned();
            let http = Arc::new(HttpTransport::new(
                "github.com",
                Arc::new(StaticToken(token)),
            ));
            Box::new(GithubProvider::new(
                http.clone() as Arc<dyn GithubTransport>,
                Some(http as Arc<dyn RestTransport>),
            ))
        }
    };
    // Each request's points, wall time and answer size (the parsed answer
    // serialized again: within a few bytes of what GitHub sent).
    let graphql = |q: &str, v: &[(&str, &str)]| {
        let t = Instant::now();
        let answer = provider.reader_graphql(
            q,
            v,
            prmarmot_core::reader::admission::MAX_REVIEW_RESPONSE_BYTES,
        );
        let ms = t.elapsed().as_millis();
        if let Ok(Some(value)) = &answer {
            let cost = value
                .pointer("/data/rateLimit/cost")
                .or_else(|| value.pointer("/rateLimit/cost"))
                .and_then(|c| c.as_u64());
            let bytes = serde_json::to_string(value).map_or(0, |t| t.len());
            println!("  request: {cost:?} points, {ms} ms, {bytes} bytes");
        } else {
            println!("  request: {ms} ms, {:?}", answer.as_ref().err());
        }
        answer
    };
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    let mut index = ReviewIndex::default();
    let mut after: Option<String> = None;
    let mut pages = 0;
    loop {
        let t = Instant::now();
        let page = review_threads::fetch_threads(&graphql, repo, number, after.as_deref())
            .expect("threads page");
        pages += 1;
        println!(
            "page {pages}: {} threads of {:?}, head {}, more {} ({} ms)",
            page.threads.len(),
            page.total,
            page.head_oid.as_deref().map_or("?", |h| &h[..10]),
            page.next.is_some(),
            t.elapsed().as_millis()
        );
        let last = page.next.is_none();
        for thread in &page.threads {
            std::hash::Hash::hash(
                &(&thread.id, thread.total_comments, thread.resolved),
                &mut digest,
            );
        }
        index.add_page(page.threads, last);
        after = page.next;
        if last || !index.may_load_more() {
            break;
        }
    }
    let threads = index.threads();
    let unresolved = threads.iter().filter(|t| !t.resolved).count();
    let outdated = threads.iter().filter(|t| t.outdated).count();
    let files = threads
        .iter()
        .filter(|t| t.subject == prmarmot_core::reader::review::Subject::File)
        .count();
    let placed = threads.iter().filter(|t| t.line.is_some()).count();
    println!(
        "held {} threads: {unresolved} unresolved, {outdated} outdated, {files} on a file, {placed} with a current line; complete {} capped {}",
        threads.len(),
        index.complete,
        index.capped
    );
    // The longest thread held: first replies (on open), then Load more
    // replies until none is left.
    let Some(thread) = threads
        .iter()
        .filter(|t| t.replies_cursor.is_some())
        .max_by_key(|t| t.total_comments)
        .cloned()
    else {
        println!("no thread has replies to page");
        return;
    };
    let mut cursor = thread.replies_cursor.clone();
    let mut loaded = Vec::new();
    let mut page = 0;
    while let Some(after) = cursor.take() {
        page += 1;
        let replies =
            review_threads::fetch_replies(&graphql, &thread.id, &after).expect("replies page");
        println!(
            "replies page {page}: {} loaded, more {}",
            replies.replies.len(),
            replies.next.is_some()
        );
        loaded.extend(replies.replies);
        cursor = replies.next;
    }
    for reply in &loaded {
        std::hash::Hash::hash(&reply.id, &mut digest);
    }
    let ordered = loaded
        .windows(2)
        .all(|w| w[0].created_at <= w[1].created_at);
    let root_repeated = loaded
        .iter()
        .any(|r| Some(&r.id) == thread.root.as_ref().map(|c| &c.id));
    println!(
        "replies of a {}-comment thread: {} in {page} pages, oldest first {ordered}, root repeated {root_repeated}",
        thread.total_comments.unwrap_or(0),
        loaded.len()
    );
    // The byte ceiling: the same first page under a 4 KiB cap is refused
    // whole, never cut.
    let tight = |q: &str, v: &[(&str, &str)]| provider.reader_graphql(q, v, 4 * 1024);
    let refused = review_threads::fetch_threads(&tight, repo, number, None);
    println!(
        "first page under a 4 KiB cap: {:?}",
        refused.map(|p| p.threads.len())
    );
    println!("digest {:016x}", std::hash::Hasher::finish(&digest));
}
