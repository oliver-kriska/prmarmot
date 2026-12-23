//! The media a comment or a description holds: its images, videos and
//! GitHub attachments, as validated addresses and where they are served
//! from. Pure: nothing here fetches, and no credential is ever part of what
//! it hands on. The front ends fetch, under [`policy`].
//!
//! Addresses come from the body as typed (through the comment parser) and,
//! for what GitHub serves privately or through its image proxy, from the
//! body's rendered HTML ([`signed_urls`]): a private attachment loads only
//! through a signed address that lives a few minutes, and an external image
//! through GitHub's proxy, which keeps the reader's address from its host.

pub mod bodies;
pub mod elsewhere;
pub mod fetch;
pub mod header;
pub mod network;
pub mod rendered;
pub mod video;

use super::comment::{html_attribute_of, safe_link, MAX_INLINE_SCAN};

/// Media kept with their addresses per body; past it an image keeps only
/// its words (the most seen in one description was 36).
pub const MAX_MEDIA_PER_BODY: usize = 40;
/// Pictures and videos drawn on one overview page, its description and
/// every comment together; past it one keeps only its words. A proposed
/// maximum, not a measurement: twice one body's.
pub const MAX_MEDIA_PER_PAGE: usize = 2 * MAX_MEDIA_PER_BODY;
/// The largest width or height attribute kept; larger is no size at all.
pub const MAX_MEDIA_SIDE: u32 = 20_000;
/// The most of a body's rendered HTML read for signed and proxied
/// addresses. It runs 5 to 8 times the body's size.
pub const MAX_BODY_HTML_SCAN: usize = 4 * MAX_INLINE_SCAN;
/// The longest media tag read in rendered HTML (a signed address is long).
pub const MAX_MEDIA_TAG_BYTES: usize = 8 * 1024;

/// One image, video or attachment a body shows, by an address that passed
/// [`safe_link`]: `https`, or `http` that is never fetched directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRef {
    pub url: String,
    /// The author's description: an image's alt text, an attachment link's
    /// words. Empty when none was given.
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub origin: MediaOrigin,
    /// The file it is among the request's own project's uploads, on a forge
    /// that names them by project ([`elsewhere`]); never set for GitHub.
    pub upload: Option<elsewhere::Upload>,
}

/// Who serves an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaOrigin {
    /// An upload to GitHub (`github.com/user-attachments/assets/<uuid>`,
    /// the older `/<owner>/<repo>/assets/<id>/<uuid>`, or its signed
    /// `private-user-images` address), named by its uuid.
    GithubAttachment { uuid: String },
    /// An upload from before 2023 (`user-images.githubusercontent.com`).
    GithubLegacy,
    /// A repository file (`raw.githubusercontent.com`, `github.com/…/raw/…`).
    GithubRaw,
    /// GitHub's image proxy (`camo.githubusercontent.com`).
    Camo,
    /// Anything else GitHub serves: `github.com`, or a host ending in
    /// `.githubusercontent.com` or `.githubassets.com` (avatars, objects,
    /// emoji, a signed upload without a uuid).
    GithubOther,
    /// Anyone else: loading it shows the reader's address to `host`. A
    /// GitHub Enterprise host's own addresses are here too in this version,
    /// so the reader is asked before they load.
    External { host: String },
}

impl MediaOrigin {
    /// Served by GitHub itself, so loading it tells no one else.
    pub fn github_served(&self) -> bool {
        !matches!(self, MediaOrigin::External { .. })
    }
}

/// What a media item is, as far as the body says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    /// A GitHub attachment whose kind the body does not say: an image, a
    /// video or another file, until the rendered HTML or the fetch tells.
    Attachment,
}

/// What an address needs to load: nothing, or to be used before it
/// expires. Never a token. The same for an image and a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    None,
    /// A signed address, good until `expires_at` (seconds since the Unix
    /// epoch, read from the address's own signature claims).
    Signed {
        expires_at: u64,
    },
}

/// A media item from `raw` as typed: `None` when the address is not one a
/// link may have (see [`safe_link`]).
pub fn media_ref(
    raw: &str,
    alt: String,
    width: Option<u32>,
    height: Option<u32>,
) -> Option<MediaRef> {
    let url = safe_link(raw)?;
    let origin = classify(&url);
    Some(MediaRef {
        url,
        alt,
        width,
        height,
        origin,
        upload: None,
    })
}

/// A size attribute: whole pixels ("1600", "1600px"), at most
/// [`MAX_MEDIA_SIDE`]; anything else (a percentage, nothing) is no size.
pub fn side(attribute: &str) -> Option<u32> {
    let digits = attribute.trim().trim_end_matches("px");
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits
        .parse()
        .ok()
        .filter(|&n| n > 0 && n <= MAX_MEDIA_SIDE)
}

/// The host and the path of a validated address, the host in lowercase.
pub(crate) fn host_and_path(url: &str) -> (String, &str) {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let path_end = rest[end..]
        .find(['?', '#'])
        .map_or(rest.len(), |at| end + at);
    (rest[..end].to_ascii_lowercase(), &rest[end..path_end])
}

/// Who serves `url` (an address that passed [`safe_link`]).
pub fn classify(url: &str) -> MediaOrigin {
    let (host, path) = host_and_path(url);
    if let Some(uuid) = attachment_uuid(url) {
        if host != "user-images.githubusercontent.com" {
            return MediaOrigin::GithubAttachment { uuid };
        }
    }
    match host.as_str() {
        "user-images.githubusercontent.com" => MediaOrigin::GithubLegacy,
        "raw.githubusercontent.com" => MediaOrigin::GithubRaw,
        "camo.githubusercontent.com" => MediaOrigin::Camo,
        "github.com" if path.split('/').nth(3) == Some("raw") => MediaOrigin::GithubRaw,
        _ if github_host(&host) => MediaOrigin::GithubOther,
        _ => MediaOrigin::External { host },
    }
}

/// Whether `host` (lowercase, as [`host_and_path`] gives it) is GitHub's
/// own: exactly `github.com`, or a name ending in `.githubusercontent.com`
/// or `.githubassets.com`. A port, a trailing dot or anything around the
/// name makes it another host.
pub(crate) fn github_host(host: &str) -> bool {
    host == "github.com"
        || [".githubusercontent.com", ".githubassets.com"]
            .iter()
            .any(|suffix| {
                host.strip_suffix(suffix).is_some_and(|name| {
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                })
            })
}

fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(n, b)| match n {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The uuid naming a GitHub upload, from any of its addresses: the body's
/// `github.com/user-attachments/assets/<uuid>`, the older
/// `github.com/<owner>/<repo>/assets/<id>/<uuid>`, and the served
/// `…githubusercontent.com/<user>/<id>-<uuid>.<ext>`.
pub fn attachment_uuid(url: &str) -> Option<String> {
    let (host, path) = host_and_path(url);
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let uuid = match host.as_str() {
        "github.com" => match segments.as_slice() {
            ["user-attachments", "assets", uuid] => *uuid,
            [_, _, "assets", id, uuid] if id.bytes().all(|b| b.is_ascii_digit()) => *uuid,
            _ => return None,
        },
        "private-user-images.githubusercontent.com" | "user-images.githubusercontent.com" => {
            let file = segments.last()?;
            let stem = file.rsplit_once('.').map_or(*file, |(stem, _)| stem);
            stem.get(stem.len().checked_sub(36)?..)?
        }
        _ => return None,
    };
    is_uuid(uuid).then(|| uuid.to_ascii_lowercase())
}

/// What `url` needs to load: a signed `private-user-images` address is
/// good until its own `exp` claim; anything else needs nothing. A signed
/// address whose claims can't be read is treated as needing nothing: it
/// loads until GitHub refuses it.
pub fn access(url: &str) -> Access {
    let (host, _) = host_and_path(url);
    // Signed access is for an upload named by its uuid; a signed address
    // without one still loads (it is GitHub's), with no expiry kept.
    if host != "private-user-images.githubusercontent.com" || attachment_uuid(url).is_none() {
        return Access::None;
    }
    let query = url.split_once('?').map_or("", |(_, q)| q);
    let query = query.split('#').next().unwrap_or("");
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("jwt="))
        .and_then(jwt_exp)
        .map_or(Access::None, |expires_at| Access::Signed { expires_at })
}

/// The earliest and latest `exp` taken as a real expiry (2020-01-01 and
/// 2100-01-01, in seconds since the Unix epoch); outside them, none.
const EXP_RANGE: std::ops::RangeInclusive<u64> = 1_577_836_800..=4_102_444_800;

/// The `exp` claim of a JSON Web Token, read without checking its
/// signature. It is data about when to ask for the address again, never a
/// reason to trust the address: GitHub checks the signature. A token with
/// no `exp`, an `exp` that is not a whole number, or one outside
/// [`EXP_RANGE`] gives none rather than a guess.
fn jwt_exp(token: &str) -> Option<u64> {
    let payload = token.split('.').nth(1)?;
    if payload.len() > 4096 {
        return None;
    }
    let bytes = base64url(payload)?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims
        .get("exp")?
        .as_u64()
        .filter(|exp| EXP_RANGE.contains(exp))
}

/// Base64url without padding (as in a JWT), or `None` for anything else.
fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.trim_end_matches('=').bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// What a rendered body's media tag says about one item in its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedMedia {
    /// Which item in the body it is for.
    pub key: SignedKey,
    /// The address to load: signed, or GitHub's proxy.
    pub url: String,
    pub kind: MediaKind,
    pub access: Access,
}

/// How a signed or proxied address is matched to the body's own: a GitHub
/// upload by its uuid, an external image by its address as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedKey {
    Attachment(String),
    Canonical(String),
}

impl SignedKey {
    /// Whether this is the address for the body's `url`.
    pub fn names(&self, url: &str) -> bool {
        match self {
            SignedKey::Attachment(uuid) => attachment_uuid(url).as_deref() == Some(uuid.as_str()),
            SignedKey::Canonical(address) => address == url,
        }
    }
}

/// The signed and proxied addresses a body's rendered HTML gives for its
/// media: each `<img>` and `<video>` whose `src` is a GitHub upload (keyed
/// by uuid) or GitHub's proxy with the original in `data-canonical-src`
/// (keyed by that). Reads only those tags, at most
/// [`MAX_BODY_HTML_SCAN`] bytes and [`MAX_MEDIA_PER_BODY`] items.
pub fn signed_urls(body_html: &str) -> Vec<SignedMedia> {
    let html = &body_html[..floor_boundary(body_html, MAX_BODY_HTML_SCAN)];
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    // The next `>` at or after the tag being read, found once and kept
    // until the reading passes it: every byte is looked at a bounded
    // number of times, however many tags never close.
    let mut next_close: Option<usize> = None;
    while out.len() < MAX_MEDIA_PER_BODY {
        let Some(found) = bytes[at..].iter().position(|&b| b == b'<') else {
            looked(bytes.len() - at);
            break;
        };
        looked(found + 1);
        let open = at + found;
        at = open + 1;
        let rest = &bytes[open + 1..];
        let (kind, name_len) = if starts_tag(rest, b"img") {
            (MediaKind::Image, 3)
        } else if starts_tag(rest, b"video") {
            (MediaKind::Video, 5)
        } else {
            continue;
        };
        if next_close.is_none_or(|close| close < open) {
            let found = bytes[open..].iter().position(|&b| b == b'>');
            looked(found.map_or(bytes.len() - open, |f| f + 1));
            match found {
                Some(f) => next_close = Some(open + f),
                None => break,
            }
        }
        let close = next_close.expect("found above") - open;
        if close > MAX_MEDIA_TAG_BYTES {
            continue;
        }
        let attributes = &html[open + 1 + name_len..open + close];
        looked(3 * attributes.len());
        at = open + close + 1;
        let src = unescape(&html_attribute_of(attributes, "src"));
        let Some(url) = safe_link(&src).filter(|url| url.starts_with("https://")) else {
            continue;
        };
        let key = match classify(&url) {
            MediaOrigin::GithubAttachment { uuid } => SignedKey::Attachment(uuid),
            MediaOrigin::Camo => {
                let canonical = unescape(&html_attribute_of(attributes, "data-canonical-src"));
                match safe_link(&canonical) {
                    Some(canonical) => SignedKey::Canonical(canonical),
                    None => continue,
                }
            }
            _ => continue,
        };
        let access = access(&url);
        out.push(SignedMedia {
            key,
            url,
            kind,
            access,
        });
    }
    out
}

/// The signed or proxied address for the body's `url`, if the rendered
/// body gave one.
pub fn signed_for<'a>(url: &str, signed: &'a [SignedMedia]) -> Option<&'a SignedMedia> {
    signed.iter().find(|s| s.key.names(url))
}

/// [`policy`] for the body's `url`, with the signed or proxied address the
/// rendered body gave for it, if any.
///
/// `now` (seconds since the Unix epoch, from the front end: core reads no
/// clock) turns a signed address that has expired, or will within
/// [`RENEW_MARGIN`], into [`Decision::Renew`].
pub fn decide(url: &str, signed: &[SignedMedia], now: Option<u64>) -> Decision {
    match policy(url, signed_for(url, signed).map(|s| s.url.as_str())) {
        Decision::Load {
            expires_at: Some(expires_at),
            ..
        } if now.is_some_and(|now| now.saturating_add(RENEW_MARGIN) >= expires_at) => {
            Decision::Renew
        }
        decision => decision,
    }
}

/// How long before a signed address expires it is asked for again, in
/// seconds: a fetch started at the last moment would be refused.
pub const RENEW_MARGIN: u64 = 30;

#[cfg(test)]
thread_local! {
    /// Bytes [`signed_urls`] looked at, for the bounded-work test.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn looked(_bytes: usize) {
    #[cfg(test)]
    LOOKED.with(|n| n.set(n.get() + _bytes));
}

fn starts_tag(rest: &[u8], name: &[u8]) -> bool {
    rest.len() > name.len()
        && rest[..name.len()].eq_ignore_ascii_case(name)
        && (rest[name.len()].is_ascii_whitespace()
            || rest[name.len()] == b'/'
            || rest[name.len()] == b'>')
}

fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// An attribute value as HTML escapes it: `&amp;`, `&quot;`, `&#39;`,
/// `&lt;` and `&gt;` read back; anything else as written.
fn unescape(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Whether and from where to load a media item, given the address in the
/// body and, when the rendered body gave one, its signed or proxied
/// address. One rule for both front ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Load from `url`: GitHub-served, signed, or GitHub's proxy. A signed
    /// address is good until `expires_at` (seconds since the Unix epoch):
    /// keep what was loaded, but ask for the address again after it.
    Load {
        url: String,
        expires_at: Option<u64>,
    },
    /// An external host would see the reader: load `url` only when asked,
    /// per item ([`super::copy::load_image_from`]).
    Ask { host: String, url: String },
    /// Not loaded at all, for `reason`. Open on GitHub stays.
    Refuse { reason: Refusal },
    /// The signed address has expired (or is about to): read the rendered
    /// body again for a fresh one, then decide again. Never a token.
    Renew,
}

/// Why a media item is not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `http://` with no proxy ([`super::copy::MEDIA_INSECURE`]).
    Insecure,
    /// Not an address a link may have ([`super::copy::MEDIA_NOT_A_LINK`]).
    NotALink,
}

/// The rule: GitHub-served addresses and GitHub's proxy load; an external
/// `https` address with no proxy asks first; `http://` is never fetched
/// directly. A proxy is used only if it is itself GitHub-served `https`.
///
/// A decision carries no credential, and none may be added to the fetch.
/// A repository file ([`MediaOrigin::GithubRaw`]) loads only when the
/// repository is public: on a private one GitHub refuses it without a
/// token, and the item ends in the ordinary failed state, never a retry
/// with a token. Private uploads load through the signed address the
/// rendered body gives ([`signed_urls`]).
pub fn policy(url: &str, proxy: Option<&str>) -> Decision {
    if let Some(proxy) = proxy
        .and_then(safe_link)
        .filter(|p| p.starts_with("https://") && classify(p).github_served())
    {
        return load(proxy);
    }
    let Some(url) = safe_link(url) else {
        return Decision::Refuse {
            reason: Refusal::NotALink,
        };
    };
    if !url.starts_with("https://") {
        return Decision::Refuse {
            reason: Refusal::Insecure,
        };
    }
    match classify(&url) {
        MediaOrigin::External { host } => Decision::Ask { host, url },
        _ => load(url),
    }
}

fn load(url: String) -> Decision {
    let expires_at = match access(&url) {
        Access::Signed { expires_at } => Some(expires_at),
        Access::None => None,
    };
    Decision::Load { url, expires_at }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";

    fn jwt(claims: &str) -> String {
        fn encode(bytes: &[u8]) -> String {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |n, (k, b)| n | u32::from(*b) << (16 - 8 * k));
                for k in 0..=chunk.len() {
                    out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
                }
            }
            out
        }
        format!(
            "{}.{}.sig",
            encode(br#"{"alg":"HS256"}"#),
            encode(claims.as_bytes())
        )
    }

    /// Every address shape seen in real bodies is named for who serves it.
    #[test]
    fn addresses_are_named_for_who_serves_them() {
        let attachment = MediaOrigin::GithubAttachment { uuid: UUID.into() };
        for (url, origin) in [
            (
                format!("https://github.com/user-attachments/assets/{UUID}"),
                attachment.clone(),
            ),
            (
                format!(
                    "https://github.com/Owner/repo/assets/12345/{}",
                    UUID.to_uppercase()
                ),
                attachment.clone(),
            ),
            (
                format!(
                    "https://private-user-images.githubusercontent.com/1/9-{UUID}.mp4?jwt={}",
                    jwt(r#"{"exp":1765000300}"#)
                ),
                attachment.clone(),
            ),
            (
                format!("https://user-images.githubusercontent.com/1/9-{UUID}.png"),
                MediaOrigin::GithubLegacy,
            ),
            (
                "https://raw.githubusercontent.com/o/r/main/docs/a.png".into(),
                MediaOrigin::GithubRaw,
            ),
            (
                "https://github.com/o/r/raw/main/a.png".into(),
                MediaOrigin::GithubRaw,
            ),
            (
                "https://camo.githubusercontent.com/abc/68747470".into(),
                MediaOrigin::Camo,
            ),
            (
                "https://img.shields.io/badge/x-y-green".into(),
                MediaOrigin::External {
                    host: "img.shields.io".into(),
                },
            ),
            (
                "http://Tracker.Example:8080/p.gif".into(),
                MediaOrigin::External {
                    host: "tracker.example:8080".into(),
                },
            ),
            // Not an upload, still GitHub's: a page on github.com, a
            // malformed uuid, a file, an avatar, emoji, a signed address
            // without a uuid.
            (
                "https://github.com/o/r/blob/main/a.png".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://github.com/user-attachments/assets/not-a-uuid".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://github.com/user-attachments/files/1/report.pdf".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://avatars.githubusercontent.com/u/1?v=4".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://Objects.GitHubUserContent.com/github-production/x".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://github.githubassets.com/images/icons/emoji/unicode/1f680.png".into(),
                MediaOrigin::GithubOther,
            ),
            (
                "https://private-user-images.githubusercontent.com/1/9-shot.png?jwt=x".into(),
                MediaOrigin::GithubOther,
            ),
        ] {
            assert_eq!(classify(&url), origin, "{url}");
        }
        // Look-alikes are other hosts, whatever their case: around the
        // name, before it, after it, a trailing dot, a port, the bare
        // domain, an Enterprise host.
        for host in [
            "githubusercontent.com.example",
            "xgithubusercontent.com",
            "avatars.githubusercontent.com.",
            "GITHUBUSERCONTENT.COM.EXAMPLE",
            "XGITHUBASSETS.COM",
            "github.com.example",
            "notgithub.com",
            "github.com.",
            "github.com:8443",
            "githubusercontent.com",
            "githubassets.com",
            "ghe.example.com",
        ] {
            let origin = classify(&format!("https://{host}/a.png"));
            assert!(!origin.github_served(), "{host}: {origin:?}");
            assert!(
                !matches!(
                    policy(&format!("https://{host}/a.png"), None),
                    Decision::Load { .. }
                ),
                "{host}"
            );
        }
        assert!(MediaOrigin::Camo.github_served());
        assert!(MediaOrigin::GithubOther.github_served());
        assert!(!MediaOrigin::External { host: "a".into() }.github_served());
    }

    /// Only an address a link may have becomes media: `javascript:`,
    /// `data:`, userinfo, hosts outside ASCII and overlong addresses are
    /// refused; sizes are whole pixels within bounds.
    #[test]
    fn hostile_addresses_are_refused_and_sizes_bounded() {
        for raw in [
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "https://user@github.com/user-attachments/assets/x",
            "https://gíthub.com/a.png",
            "file:///etc/passwd",
            "//evil.example/a.png",
            "https://exa mple.com/a.png",
        ] {
            assert_eq!(media_ref(raw, String::new(), None, None), None, "{raw}");
        }
        let long = format!("https://a.example/{}", "x".repeat(2_048));
        assert_eq!(media_ref(&long, String::new(), None, None), None);
        assert_eq!(side("1600"), Some(1600));
        assert_eq!(side(" 556px "), Some(556));
        for refused in ["50%", "", "0", "-3", "1e3", "20001", "99999999999"] {
            assert_eq!(side(refused), None, "{refused}");
        }
    }

    /// A signed address is good until its own `exp`; nothing else needs
    /// anything, and a token is never part of an address's access.
    #[test]
    fn signed_addresses_expire_by_their_own_claim() {
        let signed = format!(
            "https://private-user-images.githubusercontent.com/1/9-{UUID}.png?jwt={}",
            jwt(r#"{"iss":"github.com","nbf":1765000000,"exp":1765000300}"#)
        );
        assert_eq!(
            access(&signed),
            Access::Signed {
                expires_at: 1_765_000_300
            }
        );
        assert_eq!(
            access("https://private-user-images.githubusercontent.com/1/x.png?jwt=not.a-jwt"),
            Access::None
        );
        assert_eq!(
            access(&format!(
                "https://github.com/user-attachments/assets/{UUID}"
            )),
            Access::None
        );
        // No exp, an exp that is not a whole number, or an absurd one:
        // none, never a guess.
        for claims in [
            r#"{"iss":"github.com"}"#,
            r#"{"exp":"1765000300"}"#,
            r#"{"exp":1765000300.5}"#,
            r#"{"exp":-1}"#,
            r#"{"exp":0}"#,
            r#"{"exp":99999999999999}"#,
            r#"{"exp":18446744073709551615}"#,
            "not json",
        ] {
            let url = format!(
                "https://private-user-images.githubusercontent.com/1/9-{UUID}.png?jwt={}",
                jwt(claims)
            );
            assert_eq!(access(&url), Access::None, "{claims}");
        }
        // The claim is read only from the jwt parameter, not from a look-alike.
        let elsewhere = format!(
            "https://private-user-images.githubusercontent.com/1/9-{UUID}.png?xjwt={}",
            jwt(r#"{"exp":1765000300}"#)
        );
        assert_eq!(access(&elsewhere), Access::None);
        assert_eq!(base64url("eyJhIjoxfQ"), Some(br#"{"a":1}"#.to_vec()));
        assert_eq!(base64url("bad*"), None);
    }

    /// The rendered body gives a signed address per upload (by uuid) and a
    /// proxy per external image (by its address as typed); nothing else.
    #[test]
    fn rendered_bodies_give_signed_and_proxied_addresses() {
        let token = jwt(r#"{"exp":1765000300}"#);
        let html = format!(
            "<p><a href=\"x\"><IMG src=\"https://private-user-images.githubusercontent.com/1/9-{UUID}.png?jwt={token}\" alt=\"shot\" style=\"max-width: 100%;\"></a></p>\
             <video src=\"https://private-user-images.githubusercontent.com/1/9-{}.mp4?jwt={token}\" data-canonical-src=\"https://github.com/user-attachments/assets/{}\" controls muted></video>\
             <img src=\"https://camo.githubusercontent.com/abc/def\" data-canonical-src=\"https://img.shields.io/badge/a-b?x=1&amp;y=2\">\
             <img src=\"https://evil.example/a.png\"> <img src=\"javascript:x\"> <imgx src=\"https://camo.githubusercontent.com/z\"> <code>&lt;img src=x&gt;</code>",
            UUID.replace('7', "8"),
            UUID.replace('7', "8"),
        );
        let got = signed_urls(&html);
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0].key, SignedKey::Attachment(UUID.into()));
        assert_eq!(got[0].kind, MediaKind::Image);
        assert_eq!(
            got[0].access,
            Access::Signed {
                expires_at: 1_765_000_300
            }
        );
        assert_eq!(got[1].key, SignedKey::Attachment(UUID.replace('7', "8")));
        assert_eq!(got[1].kind, MediaKind::Video);
        assert_eq!(
            got[2].key,
            SignedKey::Canonical("https://img.shields.io/badge/a-b?x=1&y=2".into())
        );
        assert_eq!(got[2].access, Access::None);
        let body_image = media_ref(
            &format!("https://github.com/user-attachments/assets/{UUID}"),
            "shot".into(),
            None,
            None,
        )
        .expect("valid");
        assert_eq!(
            signed_for(&body_image.url, &got).map(|s| s.kind),
            Some(MediaKind::Image)
        );
        let badge = media_ref(
            "https://img.shields.io/badge/a-b?x=1&y=2",
            String::new(),
            None,
            None,
        )
        .expect("valid");
        assert_eq!(
            signed_for(&badge.url, &got).map(|s| s.url.as_str()),
            Some("https://camo.githubusercontent.com/abc/def")
        );
    }

    /// Rendered HTML comes from the network: a hostile `src` or
    /// `data-canonical-src` gives no entry, and neither does an address
    /// past the link length bound.
    #[test]
    fn hostile_rendered_addresses_give_nothing() {
        let long = format!(
            "https://private-user-images.githubusercontent.com/1/9-{UUID}.png?jwt={}",
            "x".repeat(super::super::comment::MAX_LINK_BYTES)
        );
        for tag in [
            "<img src=\"javascript:alert(1)\">".to_owned(),
            "<img src=\"data:image/png;base64,AAAA\">".to_owned(),
            format!("<img src=\"https://u:p@github.com/user-attachments/assets/{UUID}\">"),
            format!("<img src=\"https://gíthub.com/user-attachments/assets/{UUID}\">"),
            format!("<img src=\"http://github.com/user-attachments/assets/{UUID}\">"),
            format!("<img src=\"{long}\">"),
            "<img src=\"https://camo.githubusercontent.com/a\" data-canonical-src=\"javascript:x\">"
                .to_owned(),
            "<img src=\"https://camo.githubusercontent.com/a\">".to_owned(),
            "<img src=\"https://evil.example/a.png\" data-canonical-src=\"https://img.example/b\">"
                .to_owned(),
        ] {
            assert!(signed_urls(&tag).is_empty(), "{tag}");
        }
    }

    /// Rendered HTML is read within its bounds: a huge body, unclosed tags
    /// and more media than kept.
    #[test]
    fn rendered_bodies_are_read_within_bounds() {
        let one = format!("<img src=\"https://github.com/user-attachments/assets/{UUID}\">");
        let many = one.repeat(MAX_MEDIA_PER_BODY + 10);
        assert_eq!(signed_urls(&many).len(), MAX_MEDIA_PER_BODY);
        // Tags that never close, or close past the tag bound: each byte is
        // looked at a bounded number of times.
        for hostile in [
            "<img src=\"https://camo.githubusercontent.com/a".repeat(200_000),
            format!(
                "{}>",
                "<img src=\"https://camo.githubusercontent.com/a".repeat(200_000)
            ),
            "<img src=x>".repeat(400_000),
        ] {
            LOOKED.with(|n| n.set(0));
            assert!(signed_urls(&hostile).is_empty());
            let looked = LOOKED.with(std::cell::Cell::get);
            assert!(looked <= 5 * MAX_BODY_HTML_SCAN, "{looked}");
        }
        let past = format!("{}{one}", " ".repeat(MAX_BODY_HTML_SCAN));
        assert!(signed_urls(&past).is_empty());
        // A multi-byte character at the cut is never split.
        let cut = format!("{}é{one}", " ".repeat(MAX_BODY_HTML_SCAN - 1));
        assert!(signed_urls(&cut).is_empty());
    }

    /// A decision names no credential: every case, destructured whole, so a
    /// field added to one fails here. A repository file loads as it is,
    /// with nothing added (public files only; a private one fails).
    #[test]
    fn a_decision_carries_no_credential() {
        let raw = "https://raw.githubusercontent.com/o/r/main/docs/a.png";
        for decision in [
            policy(raw, None),
            policy("https://img.example/a.png", None),
            policy("http://img.example/a.png", None),
        ] {
            match decision {
                Decision::Load { url, expires_at } => {
                    assert_eq!(url, raw);
                    assert_eq!(expires_at, None);
                }
                Decision::Ask { host, url } => {
                    assert_eq!(host, "img.example");
                    assert_eq!(url, "https://img.example/a.png");
                }
                Decision::Refuse { reason } => assert_eq!(reason, Refusal::Insecure),
                Decision::Renew => unreachable!("no signed address here"),
            }
        }
    }

    /// GitHub-served and proxied media load; an external host asks first;
    /// `http://` is never fetched directly; a proxy must itself be
    /// GitHub's.
    #[test]
    fn the_policy_loads_github_served_media_and_asks_for_others() {
        let load = |url: &str| Decision::Load {
            url: url.into(),
            expires_at: None,
        };
        let ask = Decision::Ask {
            host: "img.shields.io".into(),
            url: "https://img.shields.io/b".into(),
        };
        let upload = format!("https://github.com/user-attachments/assets/{UUID}");
        assert_eq!(policy(&upload, None), load(&upload));
        let camo = "https://camo.githubusercontent.com/abc/def";
        assert_eq!(policy("https://img.shields.io/b", Some(camo)), load(camo));
        assert_eq!(policy("https://img.shields.io/b", None), ask);
        assert_eq!(
            policy("http://t.example/p.gif", None),
            Decision::Refuse {
                reason: Refusal::Insecure
            }
        );
        assert_eq!(policy("http://t.example/p.gif", Some(camo)), load(camo));
        // A proxy that is not GitHub's, or not https, is ignored.
        assert_eq!(
            policy("https://img.shields.io/b", Some("https://evil.example/p")),
            ask
        );
        assert_eq!(
            policy(
                "https://img.shields.io/b",
                Some("http://camo.githubusercontent.com/a")
            ),
            ask
        );
        // Not a link at all, a userinfo trick among them.
        for refused in [
            "javascript:alert(1)",
            "https://github.com@evil.example/a.png",
            "https://avatars.githubusercontent.com:x@evil.example/a.png",
        ] {
            assert_eq!(
                policy(refused, None),
                Decision::Refuse {
                    reason: Refusal::NotALink
                },
                "{refused}"
            );
        }
    }

    /// A signed address loads with its expiry; past it (or within the
    /// margin) the front end is told to read the rendered body again, never
    /// to add a token. A signed address without a uuid loads with no
    /// expiry kept.
    #[test]
    fn signed_addresses_load_until_they_must_be_renewed() {
        let token = jwt(r#"{"exp":1765000300}"#);
        let signed_url =
            format!("https://private-user-images.githubusercontent.com/1/9-{UUID}.png?jwt={token}");
        let html = format!("<img src=\"{signed_url}\">");
        let signed = signed_urls(&html);
        let upload = format!("https://github.com/user-attachments/assets/{UUID}");
        let fresh = Decision::Load {
            url: signed_url.clone(),
            expires_at: Some(1_765_000_300),
        };
        assert_eq!(decide(&upload, &signed, None), fresh);
        assert_eq!(decide(&upload, &signed, Some(1_765_000_000)), fresh);
        assert_eq!(
            decide(&upload, &signed, Some(1_765_000_270)),
            Decision::Renew
        );
        assert_eq!(
            decide(&upload, &signed, Some(1_765_000_400)),
            Decision::Renew
        );
        assert_eq!(decide(&upload, &signed, Some(u64::MAX)), Decision::Renew);
        // No rendered body: the upload's own address, nothing to renew.
        assert_eq!(
            decide(&upload, &[], Some(u64::MAX)),
            Decision::Load {
                url: upload.clone(),
                expires_at: None
            }
        );
        // Without a uuid: GitHub's, so it loads, with no signed access.
        let no_uuid =
            format!("https://private-user-images.githubusercontent.com/1/9-shot.png?jwt={token}");
        assert_eq!(classify(&no_uuid), MediaOrigin::GithubOther);
        assert_eq!(access(&no_uuid), Access::None);
        assert_eq!(
            decide(&no_uuid, &[], Some(u64::MAX)),
            Decision::Load {
                url: no_uuid.clone(),
                expires_at: None
            }
        );
    }
}
