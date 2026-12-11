//! Fetch one picture the way the reader does and print only the verdict:
//! the kind and pixel size read from its header and the byte count, or why
//! it did not load. No token: the fetcher holds none. Read-only GETs.
//!
//! cargo run -p prmarmot-core --features http --example media_probe -- <url>

use prmarmot_core::reader::media::fetch::client::{MediaFetch, UreqFetch};
use prmarmot_core::reader::media::fetch::Fetched;
use prmarmot_core::reader::media::{policy, Decision};

fn main() {
    let url = std::env::args().nth(1).expect("an address");
    let decision = policy(&url, None);
    let Some(ticket) = decision.ticket() else {
        match decision {
            Decision::Ask { host, .. } => println!("asks first: {host}"),
            other => println!("not loaded: {other:?}"),
        }
        return;
    };
    match UreqFetch::new("probe").fetch(&ticket, &|| std::time::Duration::from_secs(30)) {
        Fetched::Loaded {
            bytes,
            kind,
            width,
            height,
        } => println!("loaded {kind:?} {width}x{height}, {} bytes", bytes.len()),
        Fetched::AskHost { host, .. } => println!("a redirect asks first: {host}"),
        other => println!("{other:?}"),
    }
}
