//! Fetching a picture a body names, under the rules [`super::policy`] set.
//!
//! The input is a [`LoadTicket`], which only a [`Decision`] gives: a
//! `Load` from the policy, or an `Ask` the reader accepted with a click
//! ("Load image from HOST"). There is no way to fetch a bare address.
//!
//! The privacy promise: the reader's device makes no direct request to an
//! external host before the reader accepts it. A redirect keeps it. Every
//! hop after the first must be GitHub-served, GitHub's storage
//! (`github-*.s3.amazonaws.com`), or the host the reader accepted for this
//! ticket; any other host ends the fetch before connecting, with
//! [`Fetched::AskHost`], which becomes a ticket only through the same
//! accept ([`Fetched::accept`]).
//!
//! What is sent: a `User-Agent` (with the app's version only to GitHub and
//! its storage), an `Accept` naming the kinds below, and the `Host`. Never a
//! token, a cookie, a `Referer` or an `Accept-Encoding`.
//!
//! Known limits for this version: SVG stays words (badges from CI bots
//! will), and AVIF and BMP are not decoded; each ends as
//! [`Fetched::Unsupported`]. A video's first bytes are recognised and the
//! download stops there.
//!
//! The network half ([`client`]) is behind the `http` feature; the ticket,
//! the results and the hop rule here are pure.

#[cfg(feature = "http")]
pub mod client;
#[cfg(any(test, feature = "http"))]
mod hop;

use super::header::ImageKind;
#[cfg(test)]
use super::policy;
use super::Decision;

/// Redirects followed for one picture (GitHub's attachments need one).
pub const MAX_REDIRECTS: usize = 3;
/// The most bytes read for one picture, counted as they arrive (and after
/// any decompression), never taken from a `Content-Length`.
pub const MAX_IMAGE_WIRE_BYTES: u64 = 10 * 1024 * 1024;
/// Pictures fetched at once; a further fetch waits its turn within its
/// own time limit.
pub const MAX_CONCURRENT_FETCHES: usize = 4;

/// Permission to fetch one address: made only from a [`Decision`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadTicket {
    url: String,
    expires_at: Option<u64>,
    accepted: Option<String>,
}

impl LoadTicket {
    /// The address the fetch starts from.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// When a signed address stops working (seconds since the Unix epoch).
    pub fn expires_at(&self) -> Option<u64> {
        self.expires_at
    }

    /// The host the reader accepted, if this ticket came from a click.
    pub fn accepted_host(&self) -> Option<&str> {
        self.accepted.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn for_test(url: &str, expires_at: Option<u64>, accepted: Option<&str>) -> Self {
        LoadTicket {
            url: url.to_owned(),
            expires_at,
            accepted: accepted.map(str::to_owned),
        }
    }
}

impl Decision {
    /// The ticket a `Load` gives; nothing for the other decisions.
    pub fn ticket(&self) -> Option<LoadTicket> {
        match self {
            Decision::Load { url, expires_at } => Some(LoadTicket {
                url: url.clone(),
                expires_at: *expires_at,
                accepted: None,
            }),
            _ => None,
        }
    }

    /// The ticket an `Ask` gives once the reader accepts its host, with
    /// that host recorded; nothing for the other decisions.
    pub fn accept(&self) -> Option<LoadTicket> {
        match self {
            Decision::Ask { host, url } => Some(LoadTicket {
                url: url.clone(),
                expires_at: None,
                accepted: Some(host.clone()),
            }),
            _ => None,
        }
    }
}

/// How a fetch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// A picture of a kind the app decodes, its size read from its header
    /// and within [`super::header::MAX_SOURCE_PIXELS`]. Not decoded.
    Loaded {
        bytes: Vec<u8>,
        kind: ImageKind,
        width: u32,
        height: u32,
    },
    /// Too large to show here.
    TooLarge(TooLarge),
    /// Not a picture this reader shows.
    Unsupported(Unsupported),
    /// Not fetched at all, for a reason that does not change on a retry.
    Refused(Refused),
    /// A redirect leads to a host the reader has not accepted: ask, as for
    /// an external image, before any request goes there.
    AskHost { host: String, url: String },
    /// The host did not give the picture; `retry` when trying again later
    /// may help (a time-out, a lost connection, 429 or a 5xx).
    Failed { status: Option<u16>, retry: bool },
    /// A signed address was refused (400, 403 or 404): read the rendered
    /// body again for a fresh one and decide again, once.
    Expired,
}

impl Fetched {
    /// The ticket an [`Fetched::AskHost`] gives once the reader accepts
    /// its host; nothing for the other results.
    pub fn accept(&self) -> Option<LoadTicket> {
        match self {
            Fetched::AskHost { host, url } => Some(LoadTicket {
                url: url.clone(),
                expires_at: None,
                accepted: Some(host.clone()),
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooLarge {
    /// More than [`MAX_IMAGE_WIRE_BYTES`].
    Bytes,
    /// More pixels than the app decodes, read from the header.
    Pixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// An HTML page (an error page from a proxy or a store).
    Html,
    /// An SVG drawing, kept as words in this version.
    Svg,
    /// A video.
    Video,
    /// Anything else (AVIF, BMP, a broken header).
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not `https`, or a redirect to plain `http`.
    NotHttps,
    /// Not an address a link may have (userinfo, a non-ASCII host, a port).
    NotALink,
    /// The host resolved to the reader's own network (loopback, private,
    /// link-local and the like, [`super::network::is_public`]).
    PrivateAddress,
    /// More than [`MAX_REDIRECTS`] redirects.
    TooManyRedirects,
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";

    #[test]
    fn only_a_decision_makes_a_ticket() {
        let load = policy(
            &format!("https://github.com/user-attachments/assets/{UUID}"),
            None,
        );
        let ticket = load.ticket().unwrap();
        assert_eq!(ticket.accepted_host(), None);
        assert_eq!(load.accept(), None);
        let ask = policy("https://img.example/a.png", None);
        assert_eq!(ask.ticket(), None);
        let accepted = ask.accept().unwrap();
        assert_eq!(accepted.url(), "https://img.example/a.png");
        assert_eq!(accepted.accepted_host(), Some("img.example"));
        let refuse = policy("http://img.example/a.png", None);
        assert_eq!((refuse.ticket(), refuse.accept()), (None, None));
        assert_eq!(Decision::Renew.ticket(), None);
    }
}
