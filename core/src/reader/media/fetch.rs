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
//! its storage), an `Accept` naming the kinds below, the `Host`, and a
//! `Range` for a video probe. Never a
//! token, a cookie, a `Referer` or an `Accept-Encoding`.
//!
//! Known limits for this version: SVG stays words (badges from CI bots
//! will), and AVIF and BMP are not decoded; each ends as
//! [`Fetched::Unsupported`]. Video probes read only a prefix and, when
//! needed for duration, a suffix.
//!
//! The network half ([`client`]) is behind the `http` feature; the ticket,
//! the results and the hop rule here are pure.

#[cfg(feature = "http")]
pub mod client;
#[cfg(any(test, feature = "http"))]
mod hop;

use super::elsewhere::Upload;
use super::header::ImageKind;
#[cfg(test)]
use super::policy;
use super::{github_host, host_and_path, Decision, Refusal};
use crate::reader::comment::safe_link;
use crate::reader::copy;

/// The redirect rule for front ends that resolve Location themselves and
/// never accept an external host. Storage is not an initial destination.
pub fn redirect_allowed(url: &str) -> bool {
    checked(url).is_some_and(|target| served_by_github(&host_and_path(&target).0))
}

fn served_by_github(host: &str) -> bool {
    github_host(host) || github_storage(host)
}

/// GitHub's storage for uploads: a bucket named `github-…` on S3
/// (`github-production-user-asset-6210df.s3.amazonaws.com`).
fn github_storage(host: &str) -> bool {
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
    /// For a board that is not GitHub's, where GitHub is one more outside
    /// host ([`super::elsewhere`]).
    elsewhere: bool,
    upload: Option<Upload>,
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

    /// The request's own project's upload this is, if it is one.
    pub fn upload(&self) -> Option<&Upload> {
        self.upload.as_ref()
    }

    /// The same ticket on a board that is not GitHub's: a redirect to
    /// GitHub then asks, unless GitHub is the host that was accepted.
    pub fn elsewhere(self) -> Self {
        LoadTicket {
            elsewhere: true,
            ..self
        }
    }

    pub(super) fn for_upload(self, upload: Upload) -> Self {
        LoadTicket {
            upload: Some(upload),
            ..self
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(url: &str, expires_at: Option<u64>, accepted: Option<&str>) -> Self {
        LoadTicket {
            url: url.to_owned(),
            expires_at,
            accepted: accepted.map(str::to_owned),
            elsewhere: false,
            upload: None,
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
                elsewhere: false,
                upload: None,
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
                elsewhere: false,
                upload: None,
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
    /// Only the details, never the movie bytes.
    Video(super::video::Video),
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
                elsewhere: false,
                upload: None,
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

/// What an image slot offers beside its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotAction {
    /// Nothing to do.
    None,
    /// [`super::super::copy::TRY_AGAIN`]: a retry may help.
    TryAgain,
    /// The provider's "Open on …": the picture is there, not here.
    OpenOnProvider,
    /// "Load image from HOST": the reader decides, per item.
    Load { host: String },
}

/// An image slot that shows words instead of a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub words: String,
    pub action: SlotAction,
}

/// The slot for a decision made before any fetch: `None` for a load,
/// which goes on to be fetched (and shows [`copy::IMAGE_LOADING`] while it
/// is).
pub fn decided_slot(decision: &Decision) -> Option<Slot> {
    match decision {
        Decision::Load { .. } | Decision::Renew => None,
        Decision::Ask { host, .. } => Some(ask(host)),
        Decision::Refuse { reason } => Some(Slot {
            words: match reason {
                Refusal::Insecure => copy::MEDIA_INSECURE,
                Refusal::NotALink => copy::MEDIA_NOT_A_LINK,
            }
            .to_owned(),
            action: SlotAction::OpenOnProvider,
        }),
    }
}

/// The slot for a finished fetch: `None` when the picture is drawn. `alt`
/// is the image's own words, for what this version keeps as words (SVG).
pub fn fetched_slot(result: &Fetched, alt: &str) -> Option<Slot> {
    let failed = |action| {
        Some(Slot {
            words: copy::IMAGE_FAILED.to_owned(),
            action,
        })
    };
    match result {
        Fetched::Loaded { .. } | Fetched::Video(_) => None,
        Fetched::TooLarge(_) => Some(Slot {
            words: copy::IMAGE_TOO_LARGE.to_owned(),
            action: SlotAction::OpenOnProvider,
        }),
        Fetched::Unsupported(Unsupported::Svg) => Some(Slot {
            words: copy::svg_unavailable(alt),
            action: SlotAction::OpenOnProvider,
        }),
        // An image address whose bytes are a video: named as one, never
        // read further and never tried again.
        Fetched::Unsupported(Unsupported::Video) => Some(Slot {
            words: copy::video_unavailable(alt),
            action: SlotAction::OpenOnProvider,
        }),
        Fetched::Unsupported(_) => failed(SlotAction::OpenOnProvider),
        Fetched::Refused(Refused::NotHttps) => Some(Slot {
            words: copy::MEDIA_INSECURE.to_owned(),
            action: SlotAction::OpenOnProvider,
        }),
        Fetched::Refused(Refused::NotALink) => Some(Slot {
            words: copy::MEDIA_NOT_A_LINK.to_owned(),
            action: SlotAction::OpenOnProvider,
        }),
        Fetched::Refused(_) => failed(SlotAction::OpenOnProvider),
        Fetched::AskHost { host, .. } => Some(ask(host)),
        Fetched::Failed { retry: true, .. } => failed(SlotAction::TryAgain),
        // An expired address the second time round is an access problem.
        Fetched::Failed { retry: false, .. } | Fetched::Expired => {
            failed(SlotAction::OpenOnProvider)
        }
    }
}

fn ask(host: &str) -> Slot {
    Slot {
        words: copy::load_image_from(host),
        action: SlotAction::Load {
            host: host.to_owned(),
        },
    }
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

    /// Every result has words and an action the reader can act on, and a
    /// limit that will not change is never offered a retry.
    #[test]
    fn each_result_words_its_slot() {
        let slot = |words: &str, action| {
            Some(Slot {
                words: words.to_owned(),
                action,
            })
        };
        let loaded = Fetched::Loaded {
            bytes: vec![1],
            kind: ImageKind::Png,
            width: 1,
            height: 1,
        };
        let open = || SlotAction::OpenOnProvider;
        for (result, want) in [
            (loaded, None),
            (
                Fetched::TooLarge(TooLarge::Pixels),
                slot("Image too large to preview", open()),
            ),
            (
                Fetched::TooLarge(TooLarge::Bytes),
                slot("Image too large to preview", open()),
            ),
            (
                Fetched::Failed {
                    status: None,
                    retry: true,
                },
                slot("Couldn\u{2019}t load image", SlotAction::TryAgain),
            ),
            (
                Fetched::Failed {
                    status: Some(404),
                    retry: false,
                },
                slot("Couldn\u{2019}t load image", open()),
            ),
            (Fetched::Expired, slot("Couldn\u{2019}t load image", open())),
            (
                Fetched::Unsupported(Unsupported::Html),
                slot("Couldn\u{2019}t load image", open()),
            ),
            (
                Fetched::Unsupported(Unsupported::Svg),
                slot("build passing (SVG preview unavailable)", open()),
            ),
            (
                Fetched::Unsupported(Unsupported::Video),
                slot("build passing (video preview unavailable)", open()),
            ),
            (
                Fetched::Refused(Refused::PrivateAddress),
                slot("Couldn\u{2019}t load image", open()),
            ),
            (
                Fetched::Refused(Refused::NotHttps),
                slot("Not loaded: insecure address", open()),
            ),
            (
                Fetched::AskHost {
                    host: "b.example".into(),
                    url: "https://b.example/y.png".into(),
                },
                slot(
                    "Load image from b.example",
                    SlotAction::Load {
                        host: "b.example".into(),
                    },
                ),
            ),
        ] {
            assert_eq!(fetched_slot(&result, "build passing"), want, "{result:?}");
        }
        assert_eq!(
            decided_slot(&policy("https://img.example/a.png", None)),
            slot(
                "Load image from img.example",
                SlotAction::Load {
                    host: "img.example".into()
                }
            )
        );
        assert_eq!(
            decided_slot(&policy("http://img.example/a.png", None)),
            slot("Not loaded: insecure address", open())
        );
        assert_eq!(
            decided_slot(&policy(
                &format!("https://github.com/user-attachments/assets/{UUID}"),
                None
            )),
            None
        );
    }
}
