//! Find styling is scoped to the overview, like picture drawing. The same
//! paragraph IDs in another reader or a sheet get no highlights.

use super::*;
use gpui::{canvas, outline, point, size, BorderStyle, Bounds, Pixels, ScrollHandle};
use prmarmot_core::reader::overview_find::Match;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct Marks {
    pub hits: Vec<Match>,
    pub current: Cell<usize>,
    scroll: ScrollHandle,
    pub y: Cell<Option<Pixels>>,
    reveal: Cell<bool>,
    // A click may close even an ancestor temporarily opened by Find.
    closed: RefCell<Vec<String>>,
    inks: Cell<Option<crate::design::FindInks>>,
    // Contiguous runs in reading order, bounded by MAX_FIND_HITS.
    paragraphs: HashMap<String, Range<usize>>,
}

impl Marks {
    pub fn new(hits: Vec<Match>, scroll: ScrollHandle) -> Self {
        let mut paragraphs = HashMap::new();
        for (i, hit) in hits.iter().enumerate() {
            paragraphs.entry(hit.id.clone()).or_insert(i..i).end = i + 1;
        }
        Self {
            hits,
            paragraphs,
            scroll,
            ..Default::default()
        }
    }

    pub fn active(&self) -> Option<&Match> {
        self.hits.get(self.current.get())
    }

    pub fn select(&self, at: usize, keep: Option<&Self>) {
        self.current.set(at);
        self.y.set(keep.and_then(|old| old.y.get()));
        self.closed.replace(
            keep.map(|old| old.closed.borrow().clone())
                .unwrap_or_default(),
        );
        self.reveal.set(true);
    }

    fn opens(&self, id: &str) -> bool {
        self.active()
            .is_some_and(|hit| hit.details.iter().any(|d| d == id))
            && !self.closed.borrow().iter().any(|d| d == id)
    }

    pub fn keep_details(&self, window: &mut gpui::Window, cx: &mut App) {
        if let Some(hit) = self.active() {
            for id in &hit.details {
                if self.opens(id) && !is_open(id, cx) {
                    toggle_details(id, window, cx);
                }
            }
        }
    }

    // TextLayout knows the wrapped line, even in a very tall comment. Move
    // once, after prepaint, so subsequent wheel scrolling is left alone.
    fn measured(&self, y: Pixels, height: Pixels, window: &mut gpui::Window, cx: &mut App) {
        let previous = self.y.replace(Some(y));
        if !self.reveal.take() {
            return;
        }
        let scroll = self.scroll.clone();
        window.defer(cx, move |window, _| {
            let viewport = scroll.bounds();
            let top = viewport.top() + px(8.);
            let bottom = viewport.bottom() - height - px(8.);
            let target = match previous {
                Some(anchor) => anchor,
                None if y >= top && y <= bottom => return,
                None => top + (bottom - top) * 0.35,
            };
            let offset = scroll.offset();
            let next = (offset.y + target - y).clamp(-scroll.max_offset().y, px(0.));
            if next != offset.y {
                scroll.set_offset(point(offset.x, next));
                window.refresh();
            }
        });
    }
}

thread_local! {
    static DRAWING: RefCell<Option<Rc<Marks>>> = const { RefCell::new(None) };
}

pub(crate) fn during<T>(marks: Option<Rc<Marks>>, draw: impl FnOnce() -> T) -> T {
    struct Restore(Option<Rc<Marks>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DRAWING.replace(self.0.take());
        }
    }
    if let Some(marks) = &marks {
        marks.inks.set(None);
    }
    let _restore = Restore(DRAWING.replace(marks));
    draw()
}

pub(super) fn drawing() -> bool {
    DRAWING.with_borrow(Option::is_some)
}

fn is_open(id: &str, cx: &App) -> bool {
    cx.try_global::<OpenDetails>()
        .is_some_and(|open| open.is_open(id))
}

pub(super) fn disclosure(
    id: &str,
    cx: &App,
) -> (bool, impl Fn(&mut gpui::Window, &mut App) + Clone + 'static) {
    let marks = DRAWING.with_borrow(Clone::clone).filter(|m| m.opens(id));
    let open = marks.is_some() || is_open(id, cx);
    let id = id.to_owned();
    (open, move |window, cx| {
        if let Some(marks) = &marks {
            marks.closed.borrow_mut().push(id.clone());
            if !is_open(&id, cx) {
                window.refresh();
                return;
            }
        }
        toggle_details(&id, window, cx);
    })
}

// Beyond the last glyph GPUI returns the nearest byte index in Err.
fn line_end(layout: &gpui::TextLayout, y: Pixels) -> usize {
    layout
        .index_for_position(point(Pixels::MAX, y + layout.line_height() * 0.5))
        .unwrap_or_else(std::convert::identity)
}

pub(super) fn styled(
    id: &str,
    text: String,
    mut styles: Vec<(Range<usize>, HighlightStyle)>,
    cx: &App,
) -> (StyledText, Option<AnyElement>) {
    let marks = DRAWING.with_borrow(Clone::clone);
    let Some((marks, range)) = marks
        .as_ref()
        .and_then(|m| Some((m, m.paragraphs.get(id)?)))
    else {
        return (StyledText::new(text).with_highlights(styles), None);
    };
    let theme = cx.theme();
    let inks = marks.inks.get().unwrap_or_else(|| {
        crate::design::find_inks_on(
            theme.background,
            theme.foreground,
            &[theme.background, theme.popover, theme.muted].map(crate::design::hex),
            theme.warning,
        )
    });
    marks.inks.set(Some(inks));
    let current = marks.current.get();
    // Merge disjoint runs in order. Find owns the colours but not the
    // weight, italic or link underline of the text under it.
    let mut out = Vec::new();
    let mut original = styles.drain(..).peekable();
    for i in range.clone() {
        let span = &marks.hits[i].span;
        let mut start = span.start;
        while start < span.end {
            let mut end = span.end;
            let mut style = HighlightStyle::default();
            if let Some((run, base)) = original.peek_mut() {
                if run.end <= start {
                    out.push(original.next().unwrap());
                    continue;
                }
                if run.start > start {
                    end = end.min(run.start);
                } else {
                    if run.start < start {
                        out.push((run.start..start, *base));
                    }
                    style = *base;
                    end = end.min(run.end);
                    run.start = end;
                    if run.start == run.end {
                        original.next();
                    }
                }
            }
            let (ink, fill) = if i == current {
                (inks.current_ink, inks.current_fill)
            } else {
                (inks.match_ink, inks.match_fill)
            };
            style.color = Some(ink);
            style.background_color = Some(fill);
            if let Some(line) = &mut style.underline {
                line.color = Some(ink);
            }
            out.push((start..end, style));
            start = end;
        }
    }
    out.extend(original);
    let styled = StyledText::new(text).with_highlights(out);
    let border = range.contains(&current).then(|| {
        let span = marks.hits[current].span.clone();
        let layout = styled.layout().clone();
        let stroke = theme.foreground;
        let marks = marks.clone();
        canvas(
            move |_, window, cx| {
                let mut from = layout.position_for_index(span.start)?;
                let to = layout.position_for_index(span.end)?;
                let height = layout.line_height();
                // GPUI puts a wrap boundary at the end of the preceding
                // line. A hit starting there begins on the following one.
                if from.y < to.y && line_end(&layout, from.y) == span.start {
                    from = point(layout.bounds().left(), from.y + height);
                }
                marks.measured(from.y, height, window, cx);
                Some((from, to, layout, height))
            },
            move |_, rect, window, _| {
                let Some((from, to, layout, height)) = rect else {
                    return;
                };
                if height <= px(0.) {
                    return;
                }
                let last = ((to.y - from.y) / height).round() as usize;
                for line in 0..=last {
                    let y = from.y + height * line as f32;
                    let left = if line == 0 {
                        from.x
                    } else {
                        layout.bounds().left()
                    };
                    let right = if line == last {
                        to.x
                    } else {
                        let end = line_end(&layout, y);
                        layout
                            .position_for_index(end)
                            .map_or(layout.bounds().right(), |p| p.x)
                    };
                    if right > left {
                        let area = Bounds::new(
                            point(left - px(1.), y),
                            size(right - left + px(2.), height),
                        );
                        window.paint_quad(outline(area, stroke, BorderStyle::Solid));
                    }
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    });
    (styled, border)
}
