//! Read one pull request's Viewed marks the way the diff reader seeds them,
//! through `gh` or a token: every page up to the reader's bound. A read-only
//! GraphQL query; there is no mutation anywhere here. Prints counts, points,
//! time and bytes, and a digest of the paths, never the paths.
//!
//! cargo run -p prmarmot-core --features http --example viewed_probe -- gh|token owner/name 123

// A probe, not core: it times its own requests.
#![allow(clippy::disallowed_methods)]

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use prmarmot_core::github::gh_cli;
use prmarmot_core::github::http::HttpTransport;
use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::github::viewed_files::{self, MAX_VIEWED_PAGES, MAX_VIEWED_RESPONSE_BYTES};
use prmarmot_core::github::{GithubTransport, RestTransport, StaticToken};
use prmarmot_core::provider::Provider;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (mode, repo, number) = (&args[1], &args[2], args[3].parse::<u64>().unwrap());
    let cap = args
        .get(4)
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(MAX_VIEWED_RESPONSE_BYTES);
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
    let graphql = |q: &str, v: &[(&str, &str)]| {
        let t = Instant::now();
        let answer = provider.reader_graphql(q, v, cap);
        let ms = t.elapsed().as_millis();
        if let Ok(Some(value)) = &answer {
            let cost = value
                .pointer("/data/rateLimit/cost")
                .and_then(|c| c.as_u64());
            let bytes = serde_json::to_string(value).map_or(0, |t| t.len());
            println!("  request: {cost:?} points, {ms} ms, {bytes} bytes");
        } else {
            println!("  request: {ms} ms, {:?}", answer.as_ref().err());
        }
        answer
    };
    let mut digest = std::collections::hash_map::DefaultHasher::new();
    let (mut listed, mut viewed, mut after) = (0, 0, None::<String>);
    for page_no in 1..=MAX_VIEWED_PAGES {
        let page = match viewed_files::fetch_viewed(&graphql, repo, number, after.as_deref()) {
            Ok(page) => page,
            Err(error) => {
                println!("page {page_no}: refused: {error:?}");
                return;
            }
        };
        listed += page.listed;
        viewed += page.viewed.len();
        page.viewed.hash(&mut digest);
        println!(
            "page {page_no}: {} listed, {} viewed, head {}, more {}",
            page.listed,
            page.viewed.len(),
            page.head_oid.as_deref().map_or("?", |h| &h[..10]),
            page.next.is_some()
        );
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    println!(
        "total: {listed} listed, {viewed} viewed, digest {:016x}",
        digest.finish()
    );
}
