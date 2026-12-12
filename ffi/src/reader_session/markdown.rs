//! A comment's Markdown as the iPad draws it (hub 1560 point 1): core's
//! parsed blocks (`core::reader::comment`) put in the desktop's terms
//! (`core::reader::comment_view`), flat, so Swift draws the same blocks
//! the desktop draws without parsing Markdown itself.

use prmarmot_core::reader::comment::{self, Block};
use prmarmot_core::reader::comment_view::{self, Flat, Marks, HEADING};
use prmarmot_core::reader::copy;
use prmarmot_core::reader::media::fetch;
use prmarmot_core::reader::media::header::{self, ImageKind, Sniffed};
use prmarmot_core::reader::media::{
    self, Access, Decision, MediaKind, MediaOrigin, Refusal, SignedKey,
};

use super::ReaderTextRange;

pub(crate) mod rich;

/// One styled stretch of a paragraph. Stretches never overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSpan {
    pub range: ReaderTextRange,
    pub strong: bool,
    pub emphasis: bool,
    /// Inline code: a quiet background.
    pub code: bool,
    pub link: bool,
    /// "Image not loaded: alt": quiet and italic.
    pub image: bool,
}

/// A clickable range and the `http(s)` address it opens; show the address
/// before it opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLink {
    pub range: ReaderTextRange,
    pub url: String,
}

/// A paragraph's text, its stretches and links, in UTF-8 bytes of `text`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderText {
    pub text: String,
    pub spans: Vec<ReaderSpan>,
    pub links: Vec<ReaderLink>,
    /// For accessibility: where the paragraph's links go.
    pub description: Option<String>,
    /// The images, videos and attachments among `text`, each over the
    /// words drawn in its place. Empty until media are drawn; an older
    /// front end ignores it and draws the words.
    #[uniffi(default = [])]
    pub media: Vec<ReaderMedia>,
}

/// An image, a video or a GitHub attachment, by an address core checked
/// (`https`, or `http` that is never fetched directly). Load it only as
/// [`reader_media_policy`] says; never send a token with it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderMedia {
    /// The words drawn in its place, in UTF-8 bytes of the text.
    pub range: ReaderTextRange,
    /// The address as the body has it.
    pub url: String,
    /// The author's description; empty when none was given.
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub origin: ReaderMediaOrigin,
    pub kind: ReaderMediaKind,
    /// It stands on its own (a paragraph of its own in the body), not
    /// inside running text: a future media block, drawn today as its
    /// paragraph.
    pub block: bool,
    pub access: ReaderMediaAccess,
    /// A block that continues the paragraph of the media block just
    /// before it: both stood in one paragraph, so they may sit side by
    /// side. Always `false` inside running text.
    #[uniffi(default = false)]
    pub joined: bool,
}

/// Who serves an address.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaOrigin {
    /// An upload to GitHub, by its uuid (the key a signed address is
    /// matched by).
    GithubAttachment { uuid: String },
    /// An upload from before 2023.
    GithubLegacy,
    /// A repository file.
    GithubRaw,
    /// GitHub's image proxy.
    Camo,
    /// Anything else GitHub serves (github.com, *.githubusercontent.com,
    /// *.githubassets.com).
    GithubOther,
    /// Anyone else: loading it shows the reader's address to `host`.
    External { host: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaKind {
    Image,
    Video,
    /// A GitHub attachment the body does not say the kind of.
    Attachment,
}

/// What an address needs to load: nothing, or to be used before
/// `expires_at` (seconds since the Unix epoch). Never a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaAccess {
    None,
    Signed { expires_at: u64 },
}

/// A signed or proxied address the rendered body (`bodyHTML`) gives for one
/// of the body's media, matched by [`reader_media_policy`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSignedMedia {
    /// The upload it is for, when it is a GitHub upload.
    pub uuid: Option<String>,
    /// The address as typed, when it is GitHub's proxy for another host.
    pub canonical: Option<String>,
    pub url: String,
    pub kind: ReaderMediaKind,
    pub access: ReaderMediaAccess,
}

/// Whether and from where to load one media item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaDecision {
    /// Load from `url`: GitHub-served, signed, or GitHub's proxy. A signed
    /// address is good until `expires_at` (seconds since the Unix epoch).
    Load {
        url: String,
        expires_at: Option<u64>,
    },
    /// Load `url` only when asked; `label` is the button's words.
    Ask {
        host: String,
        url: String,
        label: String,
    },
    /// Not loaded, for `reason`; `label` says why. Open on GitHub stays.
    Refuse {
        reason: ReaderMediaRefusal,
        label: String,
    },
    /// The signed address has expired or is about to: read the rendered
    /// body again ([`reader_signed_media`]) and decide again. Never a token.
    Renew,
}

/// Why a media item is not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaRefusal {
    /// `http://` with no proxy from GitHub.
    Insecure,
    /// Not an address a link may have.
    NotALink,
}

/// An image kind the readers decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderImageKind {
    Png,
    Jpeg,
    Gif,
    WebP,
}

/// What a fetched body's first bytes say it is ([`reader_media_header`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderMediaHeader {
    /// A picture of a kind the readers decode, `width` × `height` pixels;
    /// `too_large` when past the pixel bounds ([`ReaderMediaLimits`]): do
    /// not decode it.
    Image {
        kind: ReaderImageKind,
        width: u32,
        height: u32,
        too_large: bool,
    },
    /// An HTML page (an error page), never a picture.
    Html,
    /// An SVG drawing, kept as words in this version.
    Svg,
    /// A video.
    Video,
    /// Anything else, or a header that does not read.
    Other,
    /// Read more bytes (up to `max_header_bytes`) and ask again.
    NeedMore,
}

/// The bounds every reader applies to a fetched picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderMediaLimits {
    /// The most of a body's start read to find its kind and size.
    pub max_header_bytes: u64,
    /// The most pixels a picture may have to be decoded.
    pub max_source_pixels: u64,
    /// The widest or tallest picture decoded.
    pub max_source_side: u32,
    /// The most bytes read for one picture, counted as they arrive.
    pub max_image_wire_bytes: u64,
    /// Redirects followed for one picture.
    pub max_redirects: u32,
    /// Pictures fetched at once.
    pub max_concurrent_fetches: u32,
    pub max_media_per_body: u32,
    pub max_rendered_requests: u32,
}

/// Only for an already resolved redirect from a permitted image request.
#[uniffi::export]
pub fn reader_media_redirect_allowed(url: String) -> bool {
    fetch::redirect_allowed(&url)
}

/// What `prefix`, the first bytes of a fetched body, is: the same rule the
/// desktop applies before decoding anything.
#[uniffi::export]
pub fn reader_media_header(prefix: Vec<u8>) -> ReaderMediaHeader {
    let found = header::sniff(&prefix);
    match found {
        Sniffed::Image {
            kind,
            width,
            height,
        } => ReaderMediaHeader::Image {
            kind: match kind {
                ImageKind::Png => ReaderImageKind::Png,
                ImageKind::Jpeg => ReaderImageKind::Jpeg,
                ImageKind::Gif => ReaderImageKind::Gif,
                ImageKind::WebP => ReaderImageKind::WebP,
            },
            width,
            height,
            too_large: found.too_large(),
        },
        Sniffed::Html => ReaderMediaHeader::Html,
        Sniffed::Svg => ReaderMediaHeader::Svg,
        Sniffed::Video => ReaderMediaHeader::Video,
        Sniffed::Other => ReaderMediaHeader::Other,
        Sniffed::NeedMore => ReaderMediaHeader::NeedMore,
    }
}

/// The words an image slot shows instead of its picture, as the desktop
/// shows them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderMediaWords {
    /// "Loading image…", while it is fetched and decoded.
    pub loading: String,
    /// "Couldn’t load image": with Try again when a retry may help, with
    /// Open on GitHub when it will not.
    pub failed: String,
    /// "Image too large to preview", with Open on GitHub.
    pub too_large: String,
    /// "Try again".
    pub try_again: String,
    /// Said under "Load image from HOST" (`reader_media_policy`'s ask).
    pub disclosure: String,
}

/// The image slot's words.
#[uniffi::export]
pub fn reader_media_words() -> ReaderMediaWords {
    ReaderMediaWords {
        loading: copy::IMAGE_LOADING.into(),
        failed: copy::IMAGE_FAILED.into(),
        too_large: copy::IMAGE_TOO_LARGE.into(),
        try_again: copy::TRY_AGAIN.into(),
        disclosure: copy::LOAD_IMAGE_DISCLOSURE.into(),
    }
}

/// An SVG image's words: "ALT (SVG preview unavailable)".
#[uniffi::export]
pub fn reader_svg_unavailable(alt: String) -> String {
    copy::svg_unavailable(&alt)
}

/// A video's words: "ALT (video preview unavailable)". A video is never
/// fetched or played; it opens on GitHub.
#[uniffi::export]
pub fn reader_video_unavailable(alt: String) -> String {
    copy::video_unavailable(&alt)
}

/// A drawn picture's accessible name: "Open on GitHub: ALT".
#[uniffi::export]
pub fn reader_open_image_on(provider: String, alt: String) -> String {
    copy::open_image_on(&provider, &alt)
}

/// The bounds for a fetched picture, as the desktop applies them.
#[uniffi::export]
pub fn reader_media_limits() -> ReaderMediaLimits {
    ReaderMediaLimits {
        max_header_bytes: header::MAX_HEADER_BYTES as u64,
        max_source_pixels: header::MAX_SOURCE_PIXELS,
        max_source_side: header::MAX_SOURCE_SIDE,
        max_image_wire_bytes: fetch::MAX_IMAGE_WIRE_BYTES,
        max_redirects: fetch::MAX_REDIRECTS as u32,
        max_concurrent_fetches: fetch::MAX_CONCURRENT_FETCHES as u32,
        max_media_per_body: media::MAX_MEDIA_PER_BODY as u32,
        max_rendered_requests: media::rendered::MAX_ASKS,
    }
}

fn origin(origin: &MediaOrigin) -> ReaderMediaOrigin {
    match origin {
        MediaOrigin::GithubAttachment { uuid } => {
            ReaderMediaOrigin::GithubAttachment { uuid: uuid.clone() }
        }
        MediaOrigin::GithubLegacy => ReaderMediaOrigin::GithubLegacy,
        MediaOrigin::GithubRaw => ReaderMediaOrigin::GithubRaw,
        MediaOrigin::Camo => ReaderMediaOrigin::Camo,
        MediaOrigin::GithubOther => ReaderMediaOrigin::GithubOther,
        MediaOrigin::External { host } => ReaderMediaOrigin::External { host: host.clone() },
    }
}

fn kind(kind: MediaKind) -> ReaderMediaKind {
    match kind {
        MediaKind::Image => ReaderMediaKind::Image,
        MediaKind::Video => ReaderMediaKind::Video,
        MediaKind::Attachment => ReaderMediaKind::Attachment,
    }
}

fn access(access: Access) -> ReaderMediaAccess {
    match access {
        Access::None => ReaderMediaAccess::None,
        Access::Signed { expires_at } => ReaderMediaAccess::Signed { expires_at },
    }
}

/// A comment's blocks in reading order. Containers open and close around
/// what they hold: a quote (`QuoteStart` … `QuoteEnd`) and a list
/// (`ListStart`, then each item `ItemStart` … `ItemEnd`, then `ListEnd`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderBlock {
    Paragraph {
        text: ReaderText,
    },
    /// Bold throughout.
    Heading {
        text: ReaderText,
    },
    /// Monospaced, one row per line, whitespace kept.
    Code {
        lines: Vec<String>,
    },
    /// A suggested change, read-only: never an Apply. `lines` is empty for
    /// a removal, which the label says in words. `note` when the body was
    /// cut inside it.
    Suggestion {
        label: String,
        lines: Vec<String>,
        note: Option<String>,
    },
    Rule,
    QuoteStart,
    QuoteEnd,
    ListStart,
    /// `marker`: "3.", a bullet, or an unordered task's box ("\u{2610}"
    /// open, "\u{2611}" done) in the bullet's place.
    ItemStart {
        marker: String,
    },
    ItemEnd,
    ListEnd,
}

fn range(r: &std::ops::Range<usize>) -> ReaderTextRange {
    ReaderTextRange {
        start: r.start as u32,
        end: r.end as u32,
    }
}

fn text(flat: Flat) -> ReaderText {
    text_of(flat, false)
}

fn text_of(flat: Flat, block: bool) -> ReaderText {
    let urls: Vec<&str> = flat.links.iter().map(|(_, url)| url.as_str()).collect();
    let description = (!urls.is_empty()).then(|| copy::links_description(&urls));
    ReaderText {
        spans: flat
            .spans
            .iter()
            .map(|(r, m)| ReaderSpan {
                range: range(r),
                strong: m.strong,
                emphasis: m.emphasis,
                code: m.code,
                link: m.link,
                image: m.image,
            })
            .collect(),
        links: flat
            .links
            .iter()
            .map(|(r, url)| ReaderLink {
                range: range(r),
                url: url.clone(),
            })
            .collect(),
        description,
        media: flat
            .media
            .iter()
            .map(|m| ReaderMedia {
                range: range(&m.range),
                url: m.media.url.clone(),
                alt: m.media.alt.clone(),
                width: m.media.width,
                height: m.media.height,
                origin: origin(&m.media.origin),
                kind: kind(m.kind),
                block,
                access: access(media::access(&m.media.url)),
                joined: false,
            })
            .collect(),
        text: flat.text,
    }
}

pub(super) fn blocks(blocks: &[Block], out: &mut Vec<ReaderBlock>) {
    for block in blocks {
        match block {
            Block::Paragraph(inlines) => out.push(ReaderBlock::Paragraph {
                text: text(comment_view::flatten(inlines, Marks::default())),
            }),
            Block::Heading(inlines) => out.push(ReaderBlock::Heading {
                text: text(comment_view::flatten(inlines, HEADING)),
            }),
            Block::Quote(inner) => {
                out.push(ReaderBlock::QuoteStart);
                self::blocks(inner, out);
                out.push(ReaderBlock::QuoteEnd);
            }
            Block::List { start, items } => {
                out.push(ReaderBlock::ListStart);
                for (n, item) in items.iter().enumerate() {
                    // An unordered task's box is its marker (core's rule).
                    let (marker, item) = comment_view::list_item(*start, n, item);
                    out.push(ReaderBlock::ItemStart { marker });
                    self::blocks(&item, out);
                    out.push(ReaderBlock::ItemEnd);
                }
                out.push(ReaderBlock::ListEnd);
            }
            Block::Code(code) => out.push(ReaderBlock::Code {
                lines: comment_view::code_lines(code),
            }),
            Block::Suggestion { text, complete } => out.push(ReaderBlock::Suggestion {
                label: comment_view::suggestion_label(text),
                lines: if text.is_empty() {
                    Vec::new()
                } else {
                    comment_view::code_lines(text)
                },
                note: (!complete).then(|| copy::PART_OF_COMMENT.to_owned()),
            }),
            Block::Rule => out.push(ReaderBlock::Rule),
            // No case of its own yet: the paragraph it reads as, with its
            // one media entry marked as a block.
            Block::Media {
                media,
                kind,
                joined,
            } => {
                let mut text = text_of(comment_view::flatten_media(media, *kind), true);
                for entry in &mut text.media {
                    entry.joined = *joined;
                }
                out.push(ReaderBlock::Paragraph { text });
            }
            // No record of its own: the summary, then what it holds, always
            // open.
            Block::Details { summary, blocks } => {
                out.push(ReaderBlock::Paragraph {
                    text: text(comment_view::flatten(summary, HEADING)),
                });
                self::blocks(blocks, out);
            }
            // No record of its own: monospace lines, cells as plain text,
            // then how much more it has.
            Block::Table {
                align,
                header,
                rows,
                more_rows,
                more_columns,
            } => {
                out.push(ReaderBlock::Code {
                    lines: comment_view::table_lines(align, header, rows),
                });
                if let Some(more) = copy::table_more(*more_rows, *more_columns) {
                    out.push(ReaderBlock::Paragraph {
                        text: text(comment_view::flatten(
                            &[comment::Inline::Text(more)],
                            Marks::default(),
                        )),
                    });
                }
            }
        }
    }
}

/// A comment body's blocks, as the desktop draws them. `truncated`: the
/// body was cut at the reader's bound (`bodyTruncated`), so an open fence
/// at its end is incomplete.
#[uniffi::export]
pub fn reader_comment_blocks(body: String, truncated: bool) -> Vec<ReaderBlock> {
    let mut out = Vec::new();
    blocks(&comment::parse(&body, truncated), &mut out);
    out
}

/// The signed and proxied addresses a rendered body (`bodyHTML`) gives
/// for its media, for [`reader_media_policy`]. Reads only `<img>` and
/// `<video>` tags, within core's bounds; never fetches.
#[uniffi::export]
pub fn reader_signed_media(body_html: String) -> Vec<ReaderSignedMedia> {
    signed_media(media::signed_urls(&body_html))
}

pub(super) fn signed_media(entries: Vec<media::SignedMedia>) -> Vec<ReaderSignedMedia> {
    entries
        .into_iter()
        .map(|s| {
            let (uuid, canonical) = match s.key {
                SignedKey::Attachment(uuid) => (Some(uuid), None),
                SignedKey::Canonical(address) => (None, Some(address)),
            };
            ReaderSignedMedia {
                uuid,
                canonical,
                url: s.url,
                kind: kind(s.kind),
                access: access(s.access),
            }
        })
        .collect()
}

/// Whether and from where to load the body's `url`, given what
/// [`reader_signed_media`] read from the rendered body (empty when there
/// is none): GitHub-served media and GitHub's proxy load, another host
/// asks first, `http://` is never fetched directly. `now` (seconds since
/// the Unix epoch, `None` when unknown) turns an expired signed address
/// into `Renew`.
#[uniffi::export]
pub fn reader_media_policy(
    url: String,
    signed_media: Vec<ReaderSignedMedia>,
    now: Option<u64>,
) -> ReaderMediaDecision {
    let signed: Vec<media::SignedMedia> = signed_media
        .into_iter()
        .filter_map(|s| {
            let key = match (s.uuid, s.canonical) {
                (Some(uuid), _) => SignedKey::Attachment(uuid),
                (None, Some(address)) => SignedKey::Canonical(address),
                (None, None) => return None,
            };
            Some(media::SignedMedia {
                key,
                url: s.url,
                kind: match s.kind {
                    ReaderMediaKind::Image => MediaKind::Image,
                    ReaderMediaKind::Video => MediaKind::Video,
                    ReaderMediaKind::Attachment => MediaKind::Attachment,
                },
                access: match s.access {
                    ReaderMediaAccess::None => Access::None,
                    ReaderMediaAccess::Signed { expires_at } => Access::Signed { expires_at },
                },
            })
        })
        .collect();
    match media::decide(&url, &signed, now) {
        Decision::Load { url, expires_at } => ReaderMediaDecision::Load { url, expires_at },
        Decision::Ask { host, url } => ReaderMediaDecision::Ask {
            label: copy::load_image_from(&host),
            host,
            url,
        },
        Decision::Refuse { reason } => ReaderMediaDecision::Refuse {
            label: match reason {
                Refusal::Insecure => copy::MEDIA_INSECURE,
                Refusal::NotALink => copy::MEDIA_NOT_A_LINK,
            }
            .to_owned(),
            reason: match reason {
                Refusal::Insecure => ReaderMediaRefusal::Insecure,
                Refusal::NotALink => ReaderMediaRefusal::NotALink,
            },
        },
        Decision::Renew => ReaderMediaDecision::Renew,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: u32, end: u32) -> ReaderTextRange {
        ReaderTextRange { start, end }
    }

    #[test]
    fn only_github_and_its_storage_receive_redirects() {
        assert!(reader_media_redirect_allowed(
            "https://github-uploads.s3.amazonaws.com/a".into()
        ));
        assert!(reader_media_redirect_allowed(
            "https://user-images.githubusercontent.com/a".into()
        ));
        for address in [
            "https://example.org/x",
            "http://github.com/a",
            "https://github.com:8080/a",
            "https://other.s3.amazonaws.com/a",
        ] {
            assert!(!reader_media_redirect_allowed(address.into()));
        }
    }

    #[test]
    fn blocks_cross_flat_with_containers_opened_and_closed() {
        let got = reader_comment_blocks(
            "# Title\n\n> quoted *word*\n\n3. one\n4. two\n\n```\na\tb\n\n```\n\n---".into(),
            false,
        );
        let heading = ReaderText {
            text: "Title".into(),
            spans: vec![ReaderSpan {
                range: r(0, 5),
                strong: true,
                emphasis: false,
                code: false,
                link: false,
                image: false,
            }],
            links: vec![],
            description: None,
            media: vec![],
        };
        assert_eq!(got[0], ReaderBlock::Heading { text: heading });
        assert_eq!(got[1], ReaderBlock::QuoteStart);
        assert!(matches!(&got[2], ReaderBlock::Paragraph { text } if text.text == "quoted word"));
        assert_eq!(got[3], ReaderBlock::QuoteEnd);
        assert_eq!(got[4], ReaderBlock::ListStart);
        assert_eq!(
            got[5],
            ReaderBlock::ItemStart {
                marker: "3.".into()
            }
        );
        assert_eq!(
            got[8],
            ReaderBlock::ItemStart {
                marker: "4.".into()
            }
        );
        assert_eq!(got[10], ReaderBlock::ItemEnd);
        assert_eq!(got[11], ReaderBlock::ListEnd);
        assert_eq!(
            got[12],
            ReaderBlock::Code {
                lines: vec!["a    b".into(), " ".into()]
            }
        );
        assert_eq!(got[13], ReaderBlock::Rule);
        assert_eq!(got.len(), 14);
    }

    /// A details block reaches the iPad through the records it has: its
    /// summary in bold as a paragraph, then what it holds, always open.
    #[test]
    fn details_arrive_as_their_summary_then_their_blocks() {
        let got = reader_comment_blocks(
            "<details><summary>Build log</summary>\n\n- one\n</details>\nafter".into(),
            false,
        );
        let ReaderBlock::Paragraph { text } = &got[0] else {
            panic!("{got:?}");
        };
        assert_eq!(text.text, "Build log");
        assert!(text.spans.iter().all(|s| s.strong));
        assert_eq!(got[1], ReaderBlock::ListStart);
        assert!(matches!(&got[3], ReaderBlock::Paragraph { text } if text.text == "one"));
        assert_eq!(got[5], ReaderBlock::ListEnd);
        assert!(matches!(&got[6], ReaderBlock::Paragraph { text } if text.text == "after"));
        assert_eq!(got.len(), 7);
    }

    /// An unordered task reaches the iPad with its box as the marker and
    /// its words after it; an ordered one keeps its number, the box before
    /// its words. Sub- and superscripts read as `_x` and `^x`.
    #[test]
    fn task_boxes_arrive_as_markers_and_exponents_keep_their_place() {
        let got = reader_comment_blocks("- [ ] tests\n- [x] docs\n\n3. [ ] Docs".into(), false);
        let items: Vec<(String, String)> = got
            .windows(2)
            .filter_map(|pair| match pair {
                [ReaderBlock::ItemStart { marker }, ReaderBlock::Paragraph { text }] => {
                    Some((marker.clone(), text.text.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                ("\u{2610}".into(), "tests".into()),
                ("\u{2611}".into(), "docs".into()),
                ("3.".into(), "\u{2610} Docs".into()),
            ]
        );
        let got = reader_comment_blocks("2<sup>n+1</sup> and H<sub>2</sub>O".into(), false);
        assert!(
            matches!(&got[..], [ReaderBlock::Paragraph { text }] if text.text == "2^(n+1) and H_2O"),
            "{got:?}"
        );
    }

    /// A nested list reaches the iPad inside its item, between the item's
    /// words and its end; a task nested under a plain item keeps its box.
    #[test]
    fn nested_lists_arrive_inside_their_item() {
        let got = reader_comment_blocks("- a\n  - [ ] b\n- c".into(), false);
        let shape: Vec<String> = got
            .iter()
            .map(|block| match block {
                ReaderBlock::ListStart => "[".to_owned(),
                ReaderBlock::ListEnd => "]".to_owned(),
                ReaderBlock::ItemStart { marker } => marker.clone(),
                ReaderBlock::ItemEnd => ";".to_owned(),
                ReaderBlock::Paragraph { text } => text.text.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shape.join(" "),
            "[ \u{2022} a [ \u{2610} b ; ] ; \u{2022} c ; ]"
        );
    }

    /// A table reaches the iPad as code lines, padded and aligned, cells
    /// as plain text, then how much more it has.
    #[test]
    fn tables_arrive_as_padded_code_lines() {
        let got = reader_comment_blocks(
            "| Name | Count | Mid |\n|:--|--:|:-:|\n| **alpha** | 3 | x |\n| b | 12345 | yy |"
                .into(),
            false,
        );
        assert_eq!(
            got,
            vec![ReaderBlock::Code {
                lines: vec![
                    "Name  | Count | Mid".into(),
                    "------|-------|----".into(),
                    "alpha |     3 |  x".into(),
                    "b     | 12345 | yy".into(),
                ]
            }]
        );
        let mut many = "| a |\n| - |".to_owned();
        for n in 0..=comment::MAX_TABLE_ROWS {
            many.push_str(&format!("\n| {n} |"));
        }
        let got = reader_comment_blocks(many, false);
        assert!(
            matches!(&got[1], ReaderBlock::Paragraph { text } if text.text == "1 more row not shown"),
            "{got:?}"
        );
    }

    #[test]
    fn links_name_their_target_and_suggestions_their_kind() {
        let got = reader_comment_blocks(
            "[https://github.com/a](https://evil.example/x)\n\n```suggestion\n```".into(),
            false,
        );
        let ReaderBlock::Paragraph { text } = &got[0] else {
            panic!("{got:?}");
        };
        assert_eq!(text.text, "https://github.com/a (evil.example)");
        assert_eq!(
            text.links,
            vec![ReaderLink {
                range: r(0, 20),
                url: "https://evil.example/x".into()
            }]
        );
        assert!(text.description.is_some());
        assert_eq!(
            got[1],
            ReaderBlock::Suggestion {
                label: "Suggested change: Remove these lines".into(),
                lines: vec![],
                note: None
            }
        );
        let cut = reader_comment_blocks("```suggestion\nlet x = 1;".into(), true);
        assert_eq!(
            cut,
            vec![ReaderBlock::Suggestion {
                label: "Suggested change".into(),
                lines: vec!["let x = 1;".into()],
                note: Some("Only part of this comment is shown.".into())
            }]
        );
    }

    const UPLOAD: &str =
        "https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";

    /// An image in running text keeps its words, spans and links as before,
    /// and adds one media entry over exactly those words.
    #[test]
    fn inline_images_add_a_media_entry_over_their_words() {
        let got = reader_comment_blocks(
            "See ![chart](https://img.example/p.png) and [docs](https://d.example).".into(),
            false,
        );
        let [ReaderBlock::Paragraph { text }] = got.as_slice() else {
            panic!("{got:?}");
        };
        // The old fields, unchanged.
        assert_eq!(text.text, "See Image not loaded: chart and docs.");
        assert_eq!(text.spans.len(), 2);
        assert!(text.spans[0].image);
        assert_eq!(text.links.len(), 1);
        assert_eq!(text.links[0].url, "https://d.example");
        let [media] = text.media.as_slice() else {
            panic!("{:?}", text.media);
        };
        assert_eq!(media.range, text.spans[0].range);
        let words = &text.text[media.range.start as usize..media.range.end as usize];
        assert_eq!(words, "Image not loaded: chart");
        assert_eq!(media.url, "https://img.example/p.png");
        assert_eq!(media.alt, "chart");
        assert_eq!(
            media.origin,
            ReaderMediaOrigin::External {
                host: "img.example".into()
            }
        );
        assert_eq!(media.kind, ReaderMediaKind::Image);
        assert!(!media.block);
        assert_eq!(media.access, ReaderMediaAccess::None);
        // A refused address has no entry: only its words.
        let got = reader_comment_blocks("x ![bad](javascript:alert(1))".into(), false);
        assert!(matches!(&got[..], [ReaderBlock::Paragraph { text }] if text.media.is_empty()));
    }

    /// A media block arrives as today's paragraph (its words, or its link)
    /// with one entry over all of it marked `block`; no new block case.
    #[test]
    fn media_blocks_arrive_as_paragraphs_with_one_block_entry() {
        let signed = format!(
            "https://private-user-images.githubusercontent.com/1/9-786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b.png?jwt=e30.{}.sig",
            "eyJleHAiOjE3NjUwMDAzMDB9"
        );
        let got = reader_comment_blocks(
            format!(
                "![shot]({UPLOAD})\n\n[demo.mov]({UPLOAD})\n\n<video src=\"{UPLOAD}\" width=640></video>\n\n![signed]({signed})"
            ),
            false,
        );
        let texts: Vec<&ReaderText> = got
            .iter()
            .map(|b| match b {
                ReaderBlock::Paragraph { text } => text,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts.len(), 4);
        let words: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            words,
            [
                "Image not loaded: shot",
                // Words that read as another host name where it goes (P9),
                // as a link in a paragraph always has.
                "demo.mov (github.com)",
                UPLOAD,
                "Image not loaded: signed"
            ]
        );
        let kinds: Vec<ReaderMediaKind> = texts.iter().map(|t| t.media[0].kind).collect();
        assert_eq!(
            kinds,
            [
                ReaderMediaKind::Image,
                ReaderMediaKind::Attachment,
                ReaderMediaKind::Video,
                ReaderMediaKind::Image
            ]
        );
        for text in &texts {
            assert_eq!(text.media.len(), 1);
            assert!(text.media[0].block);
            // Each its own paragraph: none continues the one before.
            assert!(!text.media[0].joined);
            assert_eq!(text.media[0].range, r(0, text.text.len() as u32));
        }
        // The attachment and the video stay links to open, as before.
        assert_eq!(texts[1].links[0].url, UPLOAD);
        assert_eq!(texts[2].media[0].width, Some(640));
        assert_eq!(
            texts[0].media[0].origin,
            ReaderMediaOrigin::GithubAttachment {
                uuid: "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b".into()
            }
        );
        assert_eq!(
            texts[3].media[0].access,
            ReaderMediaAccess::Signed {
                expires_at: 1_765_000_300
            }
        );
    }

    /// Two pictures of one paragraph: the second says it continues the
    /// paragraph of the first, as the desktop sets them side by side.
    #[test]
    fn a_paragraphs_second_picture_is_joined() {
        let other = UPLOAD.replace('7', "8");
        let joined: Vec<bool> = reader_comment_blocks(
            format!("![a]({UPLOAD}) ![b]({other})\n\n![c]({UPLOAD})"),
            false,
        )
        .iter()
        .map(|b| match b {
            ReaderBlock::Paragraph { text } => text.media[0].joined,
            other => panic!("{other:?}"),
        })
        .collect();
        assert_eq!(joined, [false, true, false]);
    }

    /// A fetched body's first bytes and the bounds cross as the desktop
    /// applies them, so the iPad refuses the same pictures.
    #[test]
    fn the_header_rule_crosses_as_the_desktop_applies_it() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(1600u32.to_be_bytes());
        png.extend(556u32.to_be_bytes());
        assert_eq!(
            reader_media_header(png.clone()),
            ReaderMediaHeader::Image {
                kind: ReaderImageKind::Png,
                width: 1600,
                height: 556,
                too_large: false
            }
        );
        png[16..24].copy_from_slice(&[0, 0, 0x17, 0x70, 0, 0, 0x0f, 0xa1]);
        assert_eq!(
            reader_media_header(png.clone()),
            ReaderMediaHeader::Image {
                kind: ReaderImageKind::Png,
                width: 6000,
                height: 4001,
                too_large: true
            }
        );
        assert_eq!(
            reader_media_header(png[..20].to_vec()),
            ReaderMediaHeader::NeedMore
        );
        assert_eq!(
            reader_media_header(b"<!DOCTYPE html><title>404</title>".to_vec()),
            ReaderMediaHeader::Html
        );
        assert_eq!(
            reader_media_header(b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec()),
            ReaderMediaHeader::Svg
        );
        assert_eq!(
            reader_media_header(b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2".to_vec()),
            ReaderMediaHeader::Video
        );
        assert_eq!(
            reader_media_words(),
            ReaderMediaWords {
                loading: "Loading image\u{2026}".into(),
                failed: "Couldn\u{2019}t load image".into(),
                too_large: "Image too large to preview".into(),
                try_again: "Try again".into(),
                disclosure: "Loading this image shares your IP address with that site.".into(),
            }
        );
        assert_eq!(
            reader_media_limits(),
            ReaderMediaLimits {
                max_header_bytes: 256 * 1024,
                max_source_pixels: 24_000_000,
                max_source_side: 12_000,
                max_image_wire_bytes: 10 * 1024 * 1024,
                max_redirects: 3,
                max_concurrent_fetches: 4,
                max_media_per_body: 40,
                max_rendered_requests: 12,
            }
        );
        assert_eq!(
            reader_svg_unavailable("Flow diagram".into()),
            "Flow diagram (SVG preview unavailable)"
        );
        assert_eq!(
            reader_svg_unavailable(" ".into()),
            "SVG preview unavailable"
        );
        assert_eq!(
            reader_video_unavailable("Offline run".into()),
            "Offline run (video preview unavailable)"
        );
        assert_eq!(
            reader_video_unavailable(String::new()),
            "Video preview unavailable"
        );
        assert_eq!(
            reader_open_image_on("GitHub".into(), "Trace".into()),
            "Open on GitHub: Trace"
        );
        assert_eq!(
            reader_open_image_on("GitHub".into(), String::new()),
            "Open image on GitHub"
        );
    }

    /// The rendered body's signed and proxied addresses, and the one rule
    /// for loading: GitHub-served and proxied load, another host asks,
    /// `http://` is refused, all worded in core.
    #[test]
    fn signed_addresses_and_the_policy_cross_with_their_words() {
        let html = "<img src=\"https://private-user-images.githubusercontent.com/1/9-786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b.png?jwt=e30.eyJleHAiOjE3NjUwMDAzMDB9.sig\" alt=shot>\
             <img src=\"https://camo.githubusercontent.com/abc/def\" data-canonical-src=\"http://img.example/p.gif\">"
            .to_owned();
        let signed = reader_signed_media(html);
        assert_eq!(signed.len(), 2);
        assert_eq!(
            signed[0].uuid.as_deref(),
            Some("786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b")
        );
        assert_eq!(
            signed[0].access,
            ReaderMediaAccess::Signed {
                expires_at: 1_765_000_300
            }
        );
        assert_eq!(
            signed[1].canonical.as_deref(),
            Some("http://img.example/p.gif")
        );
        assert_eq!(
            reader_media_policy(UPLOAD.into(), signed.clone(), None),
            ReaderMediaDecision::Load {
                url: signed[0].url.clone(),
                expires_at: Some(1_765_000_300)
            }
        );
        assert_eq!(
            reader_media_policy("http://img.example/p.gif".into(), signed.clone(), None),
            ReaderMediaDecision::Load {
                url: "https://camo.githubusercontent.com/abc/def".into(),
                expires_at: None
            }
        );
        assert_eq!(
            reader_media_policy("http://img.example/p.gif".into(), Vec::new(), None),
            ReaderMediaDecision::Refuse {
                reason: ReaderMediaRefusal::Insecure,
                label: "Not loaded: insecure address".into()
            }
        );
        assert_eq!(
            reader_media_policy("https://img.example/q.png".into(), Vec::new(), None),
            ReaderMediaDecision::Ask {
                host: "img.example".into(),
                url: "https://img.example/q.png".into(),
                label: "Load image from img.example".into()
            }
        );
        assert_eq!(
            reader_media_policy(UPLOAD.into(), Vec::new(), None),
            ReaderMediaDecision::Load {
                url: UPLOAD.into(),
                expires_at: None
            }
        );
        // Past its expiry the signed address is renewed, never sent with a
        // token; a non-link is refused with its own reason.
        assert_eq!(
            reader_media_policy(UPLOAD.into(), signed.clone(), Some(1_765_000_400)),
            ReaderMediaDecision::Renew
        );
        assert_eq!(
            reader_media_policy("javascript:alert(1)".into(), Vec::new(), None),
            ReaderMediaDecision::Refuse {
                reason: ReaderMediaRefusal::NotALink,
                label: "Not loaded: not a web address".into()
            }
        );
    }
}
