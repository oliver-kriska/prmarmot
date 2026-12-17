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
    /// Presentation dimensions after the track's rotation, when known.
    pub dimensions: Option<(u32, u32)>,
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

    // Visit only children whose headers are in the probe. The last child's
    // payload can extend beyond it, as a large sample table often does.
    fn children(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
        std::iter::from_fn(move || {
            let (length, header) = match u32_at(data, 0)? {
                0 => (data.len(), 8),
                1 => (usize::try_from(u64_at(data, 8)?).ok()?, 16),
                n => (n as usize, 8),
            };
            let kind = data.get(4..8)?;
            let (child, rest) = data.split_at(length.min(data.len()));
            data = rest;
            Some((kind, child.get(header..)?))
        })
        .take(1024)
    }

    fn dimensions(movie: &[u8]) -> Option<(u32, u32)> {
        children(movie)
            .filter(|(kind, _)| *kind == b"trak")
            .find_map(|(_, track)| {
                let (_, header) = children(track).find(|(kind, _)| *kind == b"tkhd")?;
                let matrix = match header.first()? {
                    0 => 40,
                    1 => 52,
                    _ => return None,
                };
                // Track width and height are 16.16 fixed point. Audio tracks
                // normally have zero extent. Only fit axis-aligned transforms.
                let w = u32_at(header, matrix + 36)? >> 16;
                let h = u32_at(header, matrix + 40)? >> 16;
                if w == 0 || h == 0 {
                    return None;
                }
                let unit = |offset| Some((u32_at(header, matrix + offset)? as i32).unsigned_abs());
                match (unit(0)?, unit(4)?, unit(12)?, unit(16)?) {
                    (65536, 0, 0, 65536) => Some((w, h)),
                    (0, 65536, 65536, 0) => Some((h, w)),
                    _ => None,
                }
            })
    }

    /// Walk only the top level and the immediate children of `moov` for duration.
    /// `at` and `end` are file offsets, not indices in either buffer.
    fn duration(
        head: &[u8],
        total: u64,
        tail: &mut dyn FnMut() -> Option<Vec<u8>>,
        video: &mut Video,
    ) -> Option<u64> {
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
                    let limit = size.min(part.len() as u64) as usize;
                    video.dimensions = dimensions(part.get(header as usize..limit)?);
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
        let mut video = Video {
            format,
            bytes,
            seconds: None,
            dimensions: None,
        };
        if format != Format::WebM {
            video.seconds = duration(
                head,
                bytes.unwrap_or(head.len() as u64),
                &mut tail,
                &mut video,
            );
        }
        Some(video)
    }

    #[test]
    fn a_rotated_track_after_audio_fits_without_reading_the_sample_table() {
        fn track(version: u8, width: u32, height: u32, rotated: bool) -> Vec<u8> {
            let mut bytes = b"\0\0\0\x64trak\0\0\0\x5ctkhd".to_vec();
            let extra = 12 * version as usize;
            bytes[3] += extra as u8;
            bytes[11] += extra as u8;
            bytes.push(version);
            bytes.resize(56 + extra, 0);
            let matrix = if rotated {
                [0i32, -1, 0, 1, 0]
            } else {
                [1, 0, 0, 0, 1]
            };
            for n in matrix {
                bytes.extend((n << 16).to_be_bytes());
            }
            bytes.resize(92 + extra, 0);
            bytes.extend((width << 16).to_be_bytes());
            bytes.extend((height << 16).to_be_bytes());
            bytes
        }
        let mut movie = track(0, 0, 0, false);
        movie.extend(track(1, 1920, 1080, true));
        let mut head = b"\0\0\0\x10ftypisom\0\0\0\0".to_vec();
        head.extend((movie.len() as u32 + 8).to_be_bytes());
        head.extend(b"moov");
        head.extend(&movie);
        let clip = inspect(&head, Some(4_000_000), || panic!("no extra request")).unwrap();
        assert_eq!(clip.dimensions, Some((1080, 1920)));
        assert_eq!(dimensions(&movie[..movie.len() - 1]), None);
        assert_eq!(dimensions(&track(0, 1420, 1000, false)), Some((1420, 1000)));
    }
}

#[cfg(feature = "http")]
pub(crate) use boxes::{inspect, HEAD, TAIL};
