//! Find styling is scoped to the overview, like picture drawing. The same
//! paragraph IDs in another reader or a sheet get no highlights.

use super::*;
use gpui::{canvas, outline, point, size, BorderStyle, Bounds};
use prmarmot_core::reader::overview_find::Match;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct Marks {
    pub hits: Vec<Match>,
    pub current: Cell<usize>,
    // Contiguous runs in reading order, bounded by MAX_FIND_HITS.
    paragraphs: HashMap<String, Range<usize>>,
}

impl Marks {
    pub fn new(hits: Vec<Match>) -> Self {
        let mut paragraphs = HashMap::new();
        for (i, hit) in hits.iter().enumerate() {
            paragraphs.entry(hit.id.clone()).or_insert(i..i).end = i + 1;
        }
        Self {
            hits,
            paragraphs,
            ..Default::default()
        }
    }

    pub fn active(&self) -> Option<&Match> {
        self.hits.get(self.current.get())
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
    let _restore = Restore(DRAWING.replace(marks));
    draw()
}

pub(super) fn drawing() -> bool {
    DRAWING.with_borrow(Option::is_some)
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
    let inks = crate::design::find_inks_on(
        theme.background,
        theme.foreground,
        &[theme.background, theme.popover, theme.muted].map(crate::design::hex),
        theme.warning,
    );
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
                    if run.is_empty() {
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
        canvas(
            move |_, _, _| {
                let from = layout.position_for_index(span.start)?;
                let to = layout.position_for_index(span.end)?;
                Some((from, to, layout.bounds(), layout.line_height()))
            },
            move |_, rect, window, _| {
                let Some((from, to, bounds, height)) = rect else {
                    return;
                };
                let mut y = from.y;
                while y <= to.y && height > px(0.) {
                    let left = if y == from.y { from.x } else { bounds.left() };
                    let right = if y == to.y { to.x } else { bounds.right() };
                    if right > left {
                        let area = Bounds::new(
                            point(left - px(1.), y),
                            size(right - left + px(2.), height),
                        );
                        window.paint_quad(outline(area, stroke, BorderStyle::Solid));
                    }
                    y += height;
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    });
    (styled, border)
}
