//! Video details from a bounded prefix and, for a movie header after the
//! media data, one suffix. Never search compressed samples for box names.

/// The most bytes a video may declare or deliver for playback.
pub const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp4,
    Mov,
    WebM,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Video {
    pub format: Format,
    pub bytes: Option<u64>,
    pub seconds: Option<u64>,
}

#[cfg(feature = "http")]
mod boxes {
    use super::{Format, Video};

    pub(crate) const HEAD: u64 = 64 * 1024;
    pub(crate) const TAIL: u64 = 128 * 1024;

    fn format(head: &[u8]) -> Option<Format> {
        if head.starts_with(b"\x1a\x45\xdf\xa3") {
            // EBML alone can also be Matroska. Require the WebM DocType.
            return head[..head.len().min(4096)]
                .windows(7)
                .any(|w| w == b"\x42\x82\x84webm")
                .then_some(Format::WebM);
        }
        if head.get(4..8)? != b"ftyp" || !(16..=head.len()).contains(&(u32_at(head, 0)? as usize)) {
            return None;
        }
        match head.get(8..12)? {
            b"qt  " => Some(Format::Mov),
            b"isom"
            | b"mp41"
            | b"mp42"
            | b"avc1"
            | b"M4V "
            | b"dash"
            | [b'i', b's', b'o', b'2'..=b'9'] => Some(Format::Mp4),
            _ => None,
        }
    }

    fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }

    fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
    }

    fn seconds(mvhd: &[u8]) -> Option<u64> {
        let (scale, ticks) = match mvhd.first()? {
            0 => {
                let ticks = u32_at(mvhd, 16)?;
                if ticks == u32::MAX {
                    return None;
                }
                (u32_at(mvhd, 12)?, u64::from(ticks))
            }
            1 => (u32_at(mvhd, 20)?, u64_at(mvhd, 24)?),
            _ => return None,
        };
        if ticks == u64::MAX || ticks == 0 {
            return None;
        }
        ticks.checked_div(u64::from(scale))
    }

    /// Walk only the top level and the immediate children of `moov`.
    /// `at` and `end` are file offsets, not indices in either buffer.
    fn duration(head: &[u8], total: u64, tail: &mut dyn FnMut() -> Option<Vec<u8>>) -> Option<u64> {
        let mut at = 0u64;
        let mut end = total;
        let mut in_movie = false;
        let mut suffix = None;
        let start = total.saturating_sub(TAIL);
        for _ in 0..1024 {
            if end.checked_sub(at)? < 8 {
                return None;
            }
            // Up to a 16-byte header and 32 bytes of mvhd. Allow a box
            // straddling the prefix boundary when the suffix covers it.
            let prefix = head.get(usize::try_from(at).ok()?..).unwrap_or_default();
            let header_len = if u32_at(prefix, 0) == Some(1) { 16 } else { 8 };
            let needed = if prefix.get(4..8) == Some(b"mvhd") {
                header_len
                    + if prefix.get(header_len) == Some(&0) {
                        20
                    } else {
                        32
                    }
            } else {
                header_len
            };
            let part = if prefix.len() < needed && (head.len() as u64) < total {
                let offset = usize::try_from(at.checked_sub(start)?).ok()?;
                if suffix.is_none() {
                    suffix = Some(tail()?);
                }
                suffix.as_deref()?.get(offset..)?
            } else {
                prefix
            };
            let (size, header) = match u32_at(part, 0)? {
                0 => (end - at, 8),
                1 => (u64_at(part, 8)?, 16),
                n => (u64::from(n), 8),
            };
            let next = at.checked_add(size)?;
            if size < header || next > end {
                return None;
            }
            match (in_movie, part.get(4..8)?) {
                (false, b"moov") => {
                    in_movie = true;
                    end = next;
                    at += header;
                }
                (true, b"mvhd") => {
                    let limit = size.min(part.len() as u64) as usize;
                    return seconds(part.get(header as usize..limit)?);
                }
                _ => at = next,
            }
        }
        None
    }

    pub(crate) fn inspect(
        head: &[u8],
        bytes: Option<u64>,
        mut tail: impl FnMut() -> Option<Vec<u8>>,
    ) -> Option<Video> {
        let format = format(head)?;
        let seconds = match format {
            Format::WebM => None,
            _ => duration(head, bytes.unwrap_or(head.len() as u64), &mut tail),
        };
        Some(Video {
            format,
            bytes,
            seconds,
        })
    }
}

#[cfg(feature = "http")]
pub(crate) use boxes::{inspect, HEAD, TAIL};
