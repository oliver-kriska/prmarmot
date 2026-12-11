//! What a fetched body is, from its first bytes: an image of a kind the
//! app decodes, with its pixel size read from the header, or something
//! else (an error page, an SVG, a video). Pure and bounded: it reads only
//! the prefix it is given and never decodes pixels, so an image too large
//! to decode is refused before any decoding starts.

/// The most of a body's start read to find its kind and size. A JPEG's
/// size can sit after its metadata; past this, the body is not one we show.
pub const MAX_HEADER_BYTES: usize = 256 * 1024;
/// The most pixels a picture may have to be decoded (a 5K screenshot at
/// 2x is 14.7 million).
pub const MAX_SOURCE_PIXELS: u64 = 24_000_000;
/// The widest or tallest picture decoded.
pub const MAX_SOURCE_SIDE: u32 = 12_000;

/// An image kind the app decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    WebP,
}

/// What a body's start says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniffed {
    /// An image we decode, `width` × `height` pixels.
    Image {
        kind: ImageKind,
        width: u32,
        height: u32,
    },
    /// An HTML page: an error page from a proxy or a store, never a picture.
    Html,
    /// An SVG drawing, kept as words in this version.
    Svg,
    /// A video (MP4/MOV `ftyp`, WebM/Matroska).
    Video,
    /// Anything else, or an image whose header does not read.
    Other,
    /// Too few bytes yet to say; read more (up to [`MAX_HEADER_BYTES`]).
    NeedMore,
}

impl Sniffed {
    /// Whether an image's size is past [`MAX_SOURCE_PIXELS`] or
    /// [`MAX_SOURCE_SIDE`].
    pub fn too_large(&self) -> bool {
        match *self {
            Sniffed::Image { width, height, .. } => {
                width > MAX_SOURCE_SIDE
                    || height > MAX_SOURCE_SIDE
                    || u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS
            }
            _ => false,
        }
    }
}

/// What `prefix`, the first bytes of a body, is. `NeedMore` only while
/// `prefix` is shorter than [`MAX_HEADER_BYTES`]; at or past it, a body
/// still unread is [`Sniffed::Other`].
pub fn sniff(prefix: &[u8]) -> Sniffed {
    let prefix = &prefix[..prefix.len().min(MAX_HEADER_BYTES)];
    let more = || {
        if prefix.len() < MAX_HEADER_BYTES {
            Sniffed::NeedMore
        } else {
            Sniffed::Other
        }
    };
    let image = |kind, size: Option<(u32, u32)>| match size {
        Some((width, height)) if width > 0 && height > 0 => Sniffed::Image {
            kind,
            width,
            height,
        },
        Some(_) => Sniffed::Other,
        None => more(),
    };
    if prefix.len() < 12 {
        // Too short for any signature, unless it is plainly text already.
        return match text_kind(prefix) {
            Some(kind) => kind,
            None if prefix.len() < MAX_HEADER_BYTES => Sniffed::NeedMore,
            None => Sniffed::Other,
        };
    }
    if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        return image(ImageKind::Png, png_size(prefix));
    }
    if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
        return image(ImageKind::Gif, Some((le16(prefix, 6), le16(prefix, 8))));
    }
    if prefix.starts_with(b"\xff\xd8\xff") {
        return match jpeg_size(prefix) {
            JpegSize::Found(w, h) => image(ImageKind::Jpeg, Some((w, h))),
            JpegSize::Bad => Sniffed::Other,
            JpegSize::More => more(),
        };
    }
    if &prefix[..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        return match webp_size(prefix) {
            Some(Some(size)) => image(ImageKind::WebP, Some(size)),
            Some(None) => Sniffed::Other,
            None => more(),
        };
    }
    if &prefix[4..8] == b"ftyp" {
        // An ISO media file: a video, unless its brand says still image.
        let brand = &prefix[8..12];
        let still = [b"avif", b"avis", b"heic", b"heix", b"mif1", b"msf1"];
        return if still.iter().any(|s| brand == *s) {
            Sniffed::Other
        } else {
            Sniffed::Video
        };
    }
    if prefix.starts_with(b"\x1a\x45\xdf\xa3") {
        return Sniffed::Video;
    }
    text_kind(prefix).unwrap_or(Sniffed::Other)
}

/// An HTML page or an SVG drawing, from text at the start (after a byte
/// order mark and white space); `None` for anything else.
fn text_kind(prefix: &[u8]) -> Option<Sniffed> {
    let text = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix);
    let start = text.iter().position(|b| !b.is_ascii_whitespace())?;
    let text = &text[start..];
    let head = &text[..text.len().min(1024)];
    let lower: Vec<u8> = head.iter().map(u8::to_ascii_lowercase).collect();
    let starts = |s: &[u8]| lower.starts_with(s);
    if starts(b"<svg") {
        return Some(Sniffed::Svg);
    }
    if starts(b"<?xml") {
        let svg = lower.windows(4).any(|w| w == b"<svg");
        return Some(if svg { Sniffed::Svg } else { Sniffed::Other });
    }
    if starts(b"<!doctype html")
        || starts(b"<html")
        || starts(b"<head")
        || starts(b"<body")
        || starts(b"<!--")
        || starts(b"<p")
        || starts(b"<h1")
        || starts(b"<div")
    {
        return Some(Sniffed::Html);
    }
    None
}

fn le16(bytes: &[u8], at: usize) -> u32 {
    u32::from(bytes[at]) | u32::from(bytes[at + 1]) << 8
}

fn be16(bytes: &[u8], at: usize) -> u32 {
    u32::from(bytes[at]) << 8 | u32::from(bytes[at + 1])
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// PNG: the IHDR chunk comes first, its width and height at 16 and 20.
fn png_size(prefix: &[u8]) -> Option<(u32, u32)> {
    if prefix.len() < 24 {
        return None;
    }
    if &prefix[12..16] != b"IHDR" {
        return Some((0, 0));
    }
    Some((be32(prefix, 16), be32(prefix, 20)))
}

enum JpegSize {
    Found(u32, u32),
    More,
    Bad,
}

/// JPEG: walk the segments to the first start-of-frame marker (SOF0 to
/// SOF15 but DHT, JPG and DAC), within the prefix.
fn jpeg_size(prefix: &[u8]) -> JpegSize {
    let mut at = 2;
    loop {
        // A marker: one or more 0xFF, then its code.
        if at >= prefix.len() {
            return JpegSize::More;
        }
        if prefix[at] != 0xff {
            return JpegSize::Bad;
        }
        while at < prefix.len() && prefix[at] == 0xff {
            at += 1;
        }
        if at >= prefix.len() {
            return JpegSize::More;
        }
        let code = prefix[at];
        at += 1;
        match code {
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => continue,
            // End of image or start of scan before any frame: no size.
            0xd8..=0xda => return JpegSize::Bad,
            _ => {}
        }
        if at + 2 > prefix.len() {
            return JpegSize::More;
        }
        let len = be16(prefix, at) as usize;
        if len < 2 {
            return JpegSize::Bad;
        }
        let sof = matches!(code, 0xc0..=0xcf) && !matches!(code, 0xc4 | 0xc8 | 0xcc);
        if sof {
            // Length (2), precision (1), height (2), width (2).
            if at + 7 > prefix.len() {
                return JpegSize::More;
            }
            return JpegSize::Found(be16(prefix, at + 5), be16(prefix, at + 3));
        }
        at += len;
    }
}

/// WebP: the first chunk is VP8 (lossy), VP8L (lossless) or VP8X
/// (extended, with the canvas size). `None` for more bytes needed,
/// `Some(None)` for a header that does not read.
fn webp_size(prefix: &[u8]) -> Option<Option<(u32, u32)>> {
    if prefix.len() < 30 {
        return None;
    }
    let chunk = &prefix[12..16];
    let data = &prefix[20..];
    Some(match chunk {
        b"VP8 " => {
            // Frame tag (3), start code 9d 01 2a, then 14-bit sizes.
            if data[3..6] != [0x9d, 0x01, 0x2a] {
                None
            } else {
                Some((le16(data, 6) & 0x3fff, le16(data, 8) & 0x3fff))
            }
        }
        b"VP8L" => {
            if data[0] != 0x2f {
                None
            } else {
                let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
        }
        b"VP8X" => {
            let w = u32::from_le_bytes([data[4], data[5], data[6], 0]) + 1;
            let h = u32::from_le_bytes([data[7], data[8], data[9], 0]) + 1;
            Some((w, h))
        }
        _ => None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PNG's first bytes for a picture of `w` × `h`.
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        out.extend(w.to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    /// A JPEG's first bytes: an APP1 segment of `skip` bytes, then SOF0.
    pub(crate) fn jpeg(w: u16, h: u16, skip: usize) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
        out.extend(((skip + 2) as u16).to_be_bytes());
        out.extend(std::iter::repeat_n(0u8, skip));
        out.extend([0xff, 0xff, 0xc0, 0, 17, 8]);
        out.extend(h.to_be_bytes());
        out.extend(w.to_be_bytes());
        out.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        out
    }

    pub(crate) fn gif(w: u16, h: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend(w.to_le_bytes());
        out.extend(h.to_le_bytes());
        out.extend([0xf7, 0, 0]);
        out
    }

    fn webp(chunk: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
        out.extend(chunk);
        out.extend([0, 0, 0, 0]);
        out.extend(data);
        out.resize(out.len().max(40), 0);
        out
    }

    #[test]
    fn each_kind_reads_its_size_from_the_header() {
        let image = |kind, width, height| Sniffed::Image {
            kind,
            width,
            height,
        };
        assert_eq!(sniff(&png(1600, 556)), image(ImageKind::Png, 1600, 556));
        assert_eq!(sniff(&gif(320, 200)), image(ImageKind::Gif, 320, 200));
        assert_eq!(
            sniff(&jpeg(1320, 459, 40)),
            image(ImageKind::Jpeg, 1320, 459)
        );
        // Metadata before the frame, still within the prefix.
        assert_eq!(
            sniff(&jpeg(4000, 3000, 60_000)),
            image(ImageKind::Jpeg, 4000, 3000)
        );
        // VP8: start code, then 14-bit width and height.
        let mut vp8 = vec![0, 0, 0, 0x9d, 0x01, 0x2a];
        vp8.extend(640u16.to_le_bytes());
        vp8.extend(480u16.to_le_bytes());
        assert_eq!(
            sniff(&webp(b"VP8 ", &vp8)),
            image(ImageKind::WebP, 640, 480)
        );
        // VP8L: (w-1) in 14 bits, (h-1) in the next 14.
        let bits: u32 = 799 | 599 << 14;
        let mut vp8l = vec![0x2f];
        vp8l.extend(bits.to_le_bytes());
        assert_eq!(
            sniff(&webp(b"VP8L", &vp8l)),
            image(ImageKind::WebP, 800, 600)
        );
        // VP8X: 24-bit (w-1) and (h-1) after four flag bytes.
        let vp8x = [0, 0, 0, 0, 0x3f, 0x1f, 0, 0x37, 0x04, 0];
        assert_eq!(
            sniff(&webp(b"VP8X", &vp8x)),
            image(ImageKind::WebP, 8000, 1080)
        );
    }

    #[test]
    fn short_prefixes_ask_for_more_and_never_guess() {
        let full = jpeg(1320, 459, 5_000);
        for cut in [0, 3, 11, 12, 100, 4_000, 5_015] {
            assert_eq!(sniff(&full[..cut]), Sniffed::NeedMore, "{cut}");
        }
        assert_eq!(sniff(&png(10, 10)[..20]), Sniffed::NeedMore);
        // A JPEG whose frame is past the header bound is not shown.
        let late = jpeg(10, 10, 60_000);
        let mut far = late[..6 + 60_000].to_vec();
        far[4..6].copy_from_slice(&65_535u16.to_be_bytes());
        far.resize(MAX_HEADER_BYTES, 0xff);
        assert_ne!(sniff(&far), Sniffed::NeedMore);
        // Unknown bytes at the bound are other.
        assert_eq!(sniff(&vec![7u8; MAX_HEADER_BYTES]), Sniffed::Other);
    }

    #[test]
    fn pages_drawings_and_videos_are_named_not_shown() {
        for page in [
            &b"<!DOCTYPE html><html><body>Not Found</body></html>"[..],
            b"\xef\xbb\xbf  <html lang=en>",
            b"<?xml version=\"1.0\"?><Error><Code>AccessDenied</Code></Error>",
        ] {
            assert!(
                matches!(sniff(page), Sniffed::Html | Sniffed::Other),
                "{page:?}"
            );
        }
        assert_eq!(sniff(b"<!DOCTYPE html><title>404</title>"), Sniffed::Html);
        assert_eq!(
            sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"90\">"),
            Sniffed::Svg
        );
        assert_eq!(
            sniff(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\">"),
            Sniffed::Svg
        );
        assert_eq!(
            sniff(b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2"),
            Sniffed::Video
        );
        assert_eq!(sniff(b"\0\0\0\x14ftypqt  \0\0\0\0qt  "), Sniffed::Video);
        assert_eq!(
            sniff(b"\x1a\x45\xdf\xa3\x9f\x42\x86\x81\x01\x42\xf7\x81"),
            Sniffed::Video
        );
        // AVIF and HEIC are stills we do not decode, not videos.
        assert_eq!(sniff(b"\0\0\0\x1cftypavif\0\0\0\0avifmif1"), Sniffed::Other);
        assert_eq!(sniff(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"), Sniffed::Other);
        assert_eq!(sniff(b"BM6\0\0\0\0\0\0\0\x36\0\0\0(\0"), Sniffed::Other);
    }

    #[test]
    fn sizes_past_the_bounds_are_too_large() {
        assert!(!sniff(&png(5120, 2880)).too_large()); // 14.7 MP
        assert!(sniff(&png(6000, 4001)).too_large()); // just past 24 MP
        assert!(sniff(&png(12_001, 10)).too_large());
        assert!(sniff(&png(10, 12_001)).too_large());
        assert!(sniff(&png(u32::MAX, u32::MAX)).too_large());
        assert!(sniff(&gif(65_535, 1)).too_large());
        // A zero side is a broken header, not a picture.
        assert_eq!(sniff(&png(0, 10)), Sniffed::Other);
        assert_eq!(sniff(&jpeg(0, 10, 4)), Sniffed::Other);
    }

    #[test]
    fn hostile_jpegs_end_within_the_prefix() {
        // Zero lengths, lengths past the end, endless fill bytes.
        let mut zero = vec![0xff, 0xd8, 0xff, 0xe0, 0, 0];
        zero.resize(64, 0);
        assert_eq!(sniff(&zero), Sniffed::Other);
        let mut fill = vec![0xff, 0xd8];
        fill.resize(MAX_HEADER_BYTES + 10, 0xff);
        assert_eq!(sniff(&fill), Sniffed::Other);
        let mut long = vec![0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff];
        long.resize(100, 0);
        assert_eq!(sniff(&long), Sniffed::NeedMore);
        // Start of scan before any frame: no size to trust.
        let mut sos = vec![0xff, 0xd8, 0xff, 0xda, 0, 4, 0, 0];
        sos.resize(64, 0);
        assert_eq!(sniff(&sos), Sniffed::Other);
    }
}
