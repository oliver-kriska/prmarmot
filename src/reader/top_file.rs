//! Which file the reader is on (hub 1318, Amp's ruling of 2026-12-09).
//!
//! The current file (the tree's mark, what `v` marks, where `,` and `.` step
//! from) is the file named by the top readable file header as the frame
//! painted it: the pinned header while it holds the top, else the header row
//! that pushed it out. The kit's `top_visible_line` cannot say this: it names
//! a row hidden under the last few points of a pinned bar that is almost
//! entirely pushed out, which left the tree (and `v`) a file behind while the
//! next file's header was all the top showed (#167106, probe steps 048-049).
//!
//! The kit keeps its pin geometry crate-private, so the record is made where
//! the headers are painted: the reader's own header content, which the kit
//! draws in every header row and in the pinned copy, measures itself and the
//! clip it is painted in.
//!
//! An explicit move (a file, thread or match jump) holds the chosen file
//! until the reader's next scroll that actually moves the code; a wheel at
//! the end stop or a redraw does not release it.

use std::collections::VecDeque;

use gpui::{Bounds, Pixels};

/// Header instances recorded per frame: the visible rows plus the pinned
/// copy are far fewer; past this the oldest give way (FIFO).
pub(crate) const MAX_PAINTED_HEADERS: usize = 64;

/// One file header as painted: its bounds and the part its clip shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintedHeader {
    pub file: usize,
    pub bounds: Bounds<Pixels>,
    pub visible: Bounds<Pixels>,
}

/// What the code pane painted in its last frame, and what the reader last
/// made of it.
#[derive(Debug, Default)]
pub(crate) struct Painted {
    /// The code pane's top edge, where the pinned bar sits.
    pub top: Option<Pixels>,
    /// Every header instance, in paint order (the pinned copy last).
    pub headers: VecDeque<PaintedHeader>,
    /// The top file the reader last looked at.
    pub seen: Option<usize>,
    /// Reader input waits on the next paint to say whether it moved.
    pub look: bool,
}

impl Painted {
    /// A new frame of the code pane starts at `top`.
    pub fn begin(&mut self, top: Pixels) {
        self.top = Some(top);
        self.headers.clear();
    }

    pub fn record(&mut self, header: PaintedHeader) {
        if self.headers.len() >= MAX_PAINTED_HEADERS {
            self.headers.pop_front();
        }
        self.headers.push_back(header);
    }

    /// The file whose header the top shows, as painted; none before the
    /// pane's first frame.
    pub fn top_file(&self) -> Option<usize> {
        self.top?;
        top_header(&self.headers)
    }

    /// Whether the reader should look again after this frame.
    pub fn wants_look(&self) -> bool {
        self.look || self.top_file() != self.seen
    }

    /// Where the painted headers sit: changes with any scroll that moves
    /// the code by at least a point while a header is in view.
    pub fn layout(&self) -> Vec<(usize, i32)> {
        self.headers
            .iter()
            .map(|h| (h.file, f32::from(h.bounds.origin.y).round() as i32))
            .collect()
    }
}

/// The file of the top readable header: the highest painted header that
/// shows at least half its height (its name can be read), the pinned copy
/// first on a tie, as it is painted over the rows. The next file's header
/// pushes the pinned bar up and out; once less than half the bar's name is
/// left it no longer names its file, and the header below it does.
pub(crate) fn top_header<'a>(
    headers: impl IntoIterator<Item = &'a PaintedHeader>,
) -> Option<usize> {
    let mut best: Option<(Pixels, usize)> = None;
    for header in headers {
        let shown = header.visible.size.height;
        let readable = header.visible.size.width > gpui::px(0.)
            && shown > gpui::px(0.)
            && shown * 2. >= header.bounds.size.height;
        if !readable {
            continue;
        }
        // Later painted wins a tie: `<=`.
        if best.is_none_or(|(highest, _)| header.visible.top() <= highest) {
            best = Some((header.visible.top(), header.file));
        }
    }
    best.map(|(_, file)| file)
}

/// What an explicit move holds (Amp's ruling b): the chosen file stays
/// current for the tree, `v` and the file keys until the reader's own
/// scroll moves the code.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hold {
    pub file: usize,
    /// Reader input (a wheel packet, a code key, a scrollbar drag) not yet
    /// resolved: the painted layout when it came.
    pub input: Option<Vec<(usize, i32)>>,
}

/// What a frame does to a hold: release it when the reader's input moved
/// the painted code; keep it otherwise (a wheel at the end stop, a redraw),
/// the input then resolved. Our own scrolls clear the input before they
/// move anything, so a fold or a jump never releases it.
pub(crate) fn release(hold: &mut Hold, now: &[(usize, i32)]) -> bool {
    match hold.input.take() {
        Some(before) => before.as_slice() != now,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn header(file: usize, y: f32, h: f32, clip: (f32, f32)) -> PaintedHeader {
        let bounds = Bounds::new(point(px(0.), px(y)), size(px(900.), px(h)));
        let top = y.max(clip.0);
        let bottom = (y + h).min(clip.1);
        PaintedHeader {
            file,
            bounds,
            visible: Bounds::new(
                point(px(0.), px(top)),
                size(px(900.), px((bottom - top).max(0.))),
            ),
        }
    }

    /// The pane's top at 100 pt, 50 pt headers. The pinned copy of file 0
    /// slides up as file 1's header row arrives `gap` under the top.
    fn frame(gap: f32) -> Vec<PaintedHeader> {
        let slide = (gap - 50.).min(0.);
        vec![
            header(1, 100. + gap, 50., (100., 700.)),
            // The pinned copy: painted last, clipped to the pane's top.
            header(0, 100. + slide, 50., (100., 100. + gap.min(50.))),
        ]
    }

    #[test]
    fn the_top_file_changes_with_the_header_that_pushes_the_bar_out() {
        // The bar alone at the top.
        assert_eq!(top_header(&frame(400.)), Some(0));
        // Pushed half out: the bar still holds the slot (a tie goes to it).
        assert_eq!(top_header(&frame(25.)), Some(0));
        // Past half: the incoming header names the file.
        assert_eq!(top_header(&frame(24.)), Some(1));
        // #167106 step 047: under half the bar's name left.
        assert_eq!(top_header(&frame(20.)), Some(1));
        // #167106 step 049: a few points of the bar left.
        assert_eq!(top_header(&frame(4.)), Some(1));
        // The row at the very top, no bar left.
        assert_eq!(top_header(&frame(0.)), Some(1));
        // Nothing painted: nothing to say.
        assert_eq!(top_header(&[]), None);
    }

    #[test]
    fn a_wheel_releases_a_hold_only_when_it_moved_the_code() {
        let mut hold = Hold {
            file: 7,
            input: None,
        };
        let at = vec![(6, 120), (7, 300)];
        // A redraw without input keeps it.
        assert!(!release(&mut hold, &at));
        // A wheel at the end stop: the paint after it is where it was.
        hold.input = Some(at.clone());
        assert!(!release(&mut hold, &at));
        assert_eq!(
            hold.input, None,
            "resolved: the next wheel is looked at again"
        );
        assert!(
            !release(&mut hold, &[(6, 0), (7, 180)]),
            "no input, no release"
        );
        // A wheel that moved the code.
        hold.input = Some(at.clone());
        assert!(release(&mut hold, &[(6, 114), (7, 294)]));
    }

    #[test]
    fn the_record_is_bounded() {
        let mut painted = Painted::default();
        painted.begin(px(0.));
        for file in 0..MAX_PAINTED_HEADERS + 5 {
            painted.record(header(file, 0., 10., (0., 10.)));
        }
        assert_eq!(painted.headers.len(), MAX_PAINTED_HEADERS);
        assert_eq!(painted.headers.front().map(|h| h.file), Some(5));
    }
}
