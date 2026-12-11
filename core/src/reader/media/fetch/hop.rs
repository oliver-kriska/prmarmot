//! The hop rule: where a fetch may go, first and after each redirect.

use super::super::{github_host, host_and_path, policy, Decision, Refusal};
use super::{Fetched, LoadTicket, Refused};
use crate::reader::comment::safe_link;

/// Where a fetch may go next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hop {
    /// Request this address; `github` when it is GitHub's or its storage
    /// (the app's version goes in the `User-Agent` only then).
    Go { url: String, github: bool },
    /// End the fetch with this result before any request.
    Stop(Fetched),
}

/// The first hop: the ticket's address, checked again as if new.
pub(crate) fn first_hop(ticket: &LoadTicket) -> Hop {
    let Some(url) = checked(&ticket.url) else {
        return Hop::Stop(refusal(&ticket.url));
    };
    let host = host_and_path(&url).0;
    if ticket.accepted.as_deref() == Some(host.as_str()) {
        let github = served_by_github(&host);
        return Hop::Go { url, github };
    }
    match policy(&url, None) {
        Decision::Load { url, .. } => {
            let github = served_by_github(&host_and_path(&url).0);
            Hop::Go { url, github }
        }
        Decision::Ask { host, url } => Hop::Stop(Fetched::AskHost { host, url }),
        Decision::Refuse {
            reason: Refusal::Insecure,
        } => Hop::Stop(Fetched::Refused(Refused::NotHttps)),
        Decision::Refuse { .. } | Decision::Renew => Hop::Stop(Fetched::Refused(Refused::NotALink)),
    }
}

/// The hop a redirect from `current` to `location` leads to.
pub(crate) fn next_hop(ticket: &LoadTicket, current: &str, location: &str) -> Hop {
    let Some(target) = resolve_location(current, location) else {
        return Hop::Stop(Fetched::Refused(Refused::NotALink));
    };
    let Some(url) = checked(&target) else {
        return Hop::Stop(refusal(&target));
    };
    let host = host_and_path(&url).0;
    if served_by_github(&host) || ticket.accepted.as_deref() == Some(host.as_str()) {
        let github = served_by_github(&host);
        return Hop::Go { url, github };
    }
    Hop::Stop(Fetched::AskHost { host, url })
}

/// GitHub's own hosts and its storage.
fn served_by_github(host: &str) -> bool {
    github_host(host) || github_storage(host)
}

/// GitHub's storage for uploads: a bucket named `github-…` on S3
/// (`github-production-user-asset-6210df.s3.amazonaws.com`).
pub(crate) fn github_storage(host: &str) -> bool {
    host.strip_suffix(".s3.amazonaws.com")
        .filter(|bucket| !bucket.contains('.'))
        .is_some_and(|bucket| {
            bucket.len() > "github-".len()
                && bucket.starts_with("github-")
                && bucket
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// A link-shaped `https` address with no port, or nothing.
fn checked(url: &str) -> Option<String> {
    let url = safe_link(url)?;
    if !url.starts_with("https://") {
        return None;
    }
    let host = host_and_path(&url).0;
    (!host.contains(':')).then_some(url)
}

/// Why [`checked`] said no.
fn refusal(url: &str) -> Fetched {
    match safe_link(url) {
        Some(link) if !link.starts_with("https://") => Fetched::Refused(Refused::NotHttps),
        _ => Fetched::Refused(Refused::NotALink),
    }
}

/// A redirect's `Location` as a whole address, against `current`.
fn resolve_location(current: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.len() > crate::reader::comment::MAX_LINK_BYTES {
        return None;
    }
    let lower = location.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(location.to_owned());
    }
    if location.contains("://") || lower.starts_with("javascript:") || lower.starts_with("data:") {
        return None;
    }
    let (scheme, rest) = current.split_once("://")?;
    if let Some(net) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{net}"));
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let origin = format!("{scheme}://{}", &rest[..host_end]);
    if location.starts_with('/') {
        return Some(format!("{origin}{location}"));
    }
    let path = &rest[host_end..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let dir = &path[..path.rfind('/').map_or(0, |at| at + 1)];
    let dir = if dir.is_empty() { "/" } else { dir };
    Some(format!("{origin}{dir}{location}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";

    fn go(url: &str, github: bool) -> Hop {
        Hop::Go {
            url: url.to_owned(),
            github,
        }
    }

    #[test]
    fn the_first_hop_is_checked_again() {
        let attachment = format!("https://github.com/user-attachments/assets/{UUID}");
        let ticket = policy(&attachment, None).ticket().unwrap();
        assert_eq!(first_hop(&ticket), go(&attachment, true));
        // A Load made by hand for an external host still asks.
        let forged = Decision::Load {
            url: "https://tracker.example/p.gif".into(),
            expires_at: None,
        }
        .ticket()
        .unwrap();
        assert_eq!(
            first_hop(&forged),
            Hop::Stop(Fetched::AskHost {
                host: "tracker.example".into(),
                url: "https://tracker.example/p.gif".into()
            })
        );
        let accepted = policy("https://img.example/a.png", None).accept().unwrap();
        assert_eq!(first_hop(&accepted), go("https://img.example/a.png", false));
        for (url, why) in [
            ("http://github.com/a.png", Refused::NotHttps),
            ("https://user@github.com/a.png", Refused::NotALink),
            ("https://github.com:8443/a.png", Refused::NotALink),
            ("javascript:alert(1)", Refused::NotALink),
        ] {
            let forged = LoadTicket::for_test(url, None, None);
            assert_eq!(
                first_hop(&forged),
                Hop::Stop(Fetched::Refused(why)),
                "{url}"
            );
        }
    }

    #[test]
    fn redirects_stay_with_github_its_storage_or_the_accepted_host() {
        let attachment = format!("https://github.com/user-attachments/assets/{UUID}");
        let ticket = policy(&attachment, None).ticket().unwrap();
        let storage = "https://github-production-user-asset-6210df.s3.amazonaws.com/1/2.png?X-Amz-Signature=x";
        assert_eq!(next_hop(&ticket, &attachment, storage), go(storage, true));
        assert_eq!(
            next_hop(
                &ticket,
                &attachment,
                "https://avatars.githubusercontent.com/u/1"
            ),
            go("https://avatars.githubusercontent.com/u/1", true)
        );
        // Any other host is asked before a request goes there.
        for (location, host) in [
            ("https://tracker.example/p.gif", "tracker.example"),
            (
                "https://evil.s3.amazonaws.com/p.gif",
                "evil.s3.amazonaws.com",
            ),
            (
                "https://github-x.evil.s3.amazonaws.com/p.gif",
                "github-x.evil.s3.amazonaws.com",
            ),
            (
                "https://githubusercontent.com.example/p",
                "githubusercontent.com.example",
            ),
        ] {
            assert_eq!(
                next_hop(&ticket, &attachment, location),
                Hop::Stop(Fetched::AskHost {
                    host: host.into(),
                    url: location.into()
                }),
                "{location}"
            );
        }
        // An accepted host may move within itself, not to another.
        let accepted = policy("https://a.example/x.png", None).accept().unwrap();
        assert_eq!(
            next_hop(&accepted, "https://a.example/x.png", "/other/y.png"),
            go("https://a.example/other/y.png", false)
        );
        assert_eq!(
            next_hop(
                &accepted,
                "https://a.example/x.png",
                "https://b.example/y.png"
            ),
            Hop::Stop(Fetched::AskHost {
                host: "b.example".into(),
                url: "https://b.example/y.png".into()
            })
        );
        // Accepting the new host gives a ticket for it, and only for it.
        let asked = Fetched::AskHost {
            host: "b.example".into(),
            url: "https://b.example/y.png".into(),
        };
        let again = asked.accept().unwrap();
        assert_eq!(first_hop(&again), go("https://b.example/y.png", false));
        assert_eq!(Fetched::Expired.accept(), None);
    }

    #[test]
    fn redirect_addresses_are_checked_like_links() {
        let ticket = LoadTicket::for_test("https://github.com/a", None, None);
        for (location, why) in [
            ("http://github.com/b", Refused::NotHttps),
            ("https://user@github.com/b", Refused::NotALink),
            ("https://github.com:444/b", Refused::NotALink),
            ("javascript:alert(1)", Refused::NotALink),
            ("data:image/png;base64,AAAA", Refused::NotALink),
            ("ftp://github.com/b", Refused::NotALink),
            ("", Refused::NotALink),
        ] {
            assert_eq!(
                next_hop(&ticket, "https://github.com/a", location),
                Hop::Stop(Fetched::Refused(why)),
                "{location:?}"
            );
        }
        let long = format!("https://github.com/{}", "a".repeat(4096));
        assert_eq!(
            next_hop(&ticket, "https://github.com/a", &long),
            Hop::Stop(Fetched::Refused(Refused::NotALink))
        );
    }

    #[test]
    fn locations_resolve_against_the_current_address() {
        let from = "https://github.com/o/r/raw/main/docs/a.png?x=1";
        for (location, whole) in [
            ("https://x.example/y", "https://x.example/y"),
            ("//x.example/y", "https://x.example/y"),
            ("/y.png", "https://github.com/y.png"),
            ("b.png", "https://github.com/o/r/raw/main/docs/b.png"),
            ("../c.png", "https://github.com/o/r/raw/main/docs/../c.png"),
        ] {
            assert_eq!(resolve_location(from, location).as_deref(), Some(whole));
        }
        assert_eq!(
            resolve_location("https://github.com", "y").as_deref(),
            Some("https://github.com/y")
        );
    }

    #[test]
    fn storage_hosts_are_githubs_buckets_only() {
        for host in [
            "github-production-user-asset-6210df.s3.amazonaws.com",
            "github-cloud.s3.amazonaws.com",
        ] {
            assert!(github_storage(host), "{host}");
        }
        for host in [
            "github-.s3.amazonaws.com",
            "githubx.s3.amazonaws.com",
            "evil.s3.amazonaws.com",
            "github-a.b.s3.amazonaws.com",
            "github-a.s3.amazonaws.com.evil",
            "GITHUB-A.s3.amazonaws.com",
            "s3.amazonaws.com",
        ] {
            assert!(!github_storage(host), "{host}");
        }
    }
}
