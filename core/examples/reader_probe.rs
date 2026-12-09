//! Fetch one pull request the way the diff reader does, through `gh` or a
//! token, and print what admission decided. Read-only GETs.
//!
//! cargo run -p prmarmot-core --features http --example reader_probe -- gh|token owner/name 123

// A probe, not core: it times its own requests.
#![allow(clippy::disallowed_methods)]

use std::sync::Arc;
use std::time::Instant;

use prmarmot_core::github::diff::{self, ReaderError};
use prmarmot_core::github::gh_cli;
use prmarmot_core::github::http::HttpTransport;
use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::github::{GithubTransport, RestTransport, StaticToken};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::{self, Admission, Budget, Measure, Used};
use prmarmot_core::reader::comparison::append_sorted;
use prmarmot_core::reader::patch;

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
    let get = |p: &str, q: &[(&str, &str)], a: &str, m: usize| provider.get_text(p, q, a, m);
    let start = Instant::now();
    let pull = diff::fetch_identity(&get, repo, number).expect("identity");
    println!(
        "{} {:?} {} files, {}..{} ({} ms)",
        pull.reference(),
        pull.state,
        pull.changed_files,
        &pull.base_oid[..10],
        &pull.head_oid[..10],
        start.elapsed().as_millis()
    );
    let t = Instant::now();
    match diff::fetch_whole(&get, &pull, admission::MAX_RESPONSE_BYTES) {
        Ok(text) => {
            let files = patch::scan(&text);
            let measures: Vec<_> = files.iter().map(Measure::of).collect();
            let mut used = Used::default();
            let decided = admission::admit_all(&measures, &Budget::DEFAULT, &mut used);
            report(
                &decided,
                used,
                files.len(),
                text.len(),
                t.elapsed().as_millis(),
            );
            for (file, d) in files
                .iter()
                .zip(&decided)
                .filter(|(_, d)| **d != Admission::Admit)
                .take(8)
            {
                println!(
                    "  {:?}  {} ({} lines, {} bytes)",
                    d,
                    file.path,
                    file.hunk_lines,
                    file.bytes()
                );
            }
        }
        Err(ReaderError::TooManyFiles) | Err(ReaderError::TooLarge) => {
            println!(
                "whole diff refused after {} ms; paging",
                t.elapsed().as_millis()
            );
            let mut list = Vec::new();
            let mut page = 1;
            loop {
                let p = diff::fetch_manifest_page(&get, &pull, page, admission::MAX_RESPONSE_BYTES)
                    .expect("page");
                let more = p.more;
                append_sorted(&mut list, p.files, |f| f.path.as_str());
                if !more {
                    break;
                }
                page += 1;
            }
            let after = diff::fetch_identity(&get, repo, number).expect("identity after");
            let texts: Vec<Option<String>> = list.iter().map(|f| f.to_git_diff()).collect();
            let scanned: Vec<_> = texts
                .iter()
                .map(|t| t.as_deref().map(patch::scan))
                .collect();
            let measures: Vec<Measure> = list
                .iter()
                .zip(&scanned)
                .map(|(f, s)| match s.as_ref().and_then(|s| s.first()) {
                    Some(p) => Measure::of(p),
                    None => Measure {
                        path: &f.path,
                        bytes: 0,
                        lines: 0,
                        longest_line: 0,
                        binary: false,
                        patch_present: false,
                    },
                })
                .collect();
            let mut used = Used::default();
            let decided = admission::admit_all(&measures, &Budget::DEFAULT, &mut used);
            let bytes: usize = texts.iter().flatten().map(String::len).sum();
            report(&decided, used, list.len(), bytes, t.elapsed().as_millis());
            println!(
                "  {page} pages; head unchanged: {}",
                after.head_oid == pull.head_oid
            );
        }
        Err(e) => println!("error: {e:?}"),
    }
}

fn report(decided: &[Admission], used: Used, files: usize, bytes: usize, ms: u128) {
    let admit = decided.iter().filter(|d| **d == Admission::Admit).count();
    let defer = decided
        .iter()
        .filter(|d| matches!(d, Admission::Defer(_)))
        .count();
    let hold = decided
        .iter()
        .filter(|d| matches!(d, Admission::Withhold(_)))
        .count();
    println!("{files} files, {bytes} bytes in {ms} ms: admit {admit} ({} bytes, {} lines), defer {defer}, withhold {hold}", used.bytes, used.lines);
}
