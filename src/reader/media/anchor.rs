//! A video can wrap, and two videos can share one table row. Measure the
//! row after layout, before the scroll container prepaints its children:
//! correcting on the next frame would show one frame at the wrong offset.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    canvas, div, px, AnyElement, App, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, ScrollHandle, SharedString,
    Styled, Window,
};
use gpui_component::ActiveTheme;

use super::Pictures;

#[derive(Default)]
pub struct Rows {
    layouts: RefCell<Vec<(GlobalElementId, LayoutId, usize)>>,
    pub(super) playable: Cell<bool>,
}

struct Previous {
    bounds: Bounds<Pixels>,
    stage: usize,
}

impl Pictures {
    pub fn notice(&self, cx: &App) -> Option<impl IntoElement> {
        self.rows.playable.get().then(|| {
            div()
                .flex_none()
                .px(px(if self.sheet_scroll.is_some() { 0. } else { 24. }))
                .py(px(6.))
                .border_b_1()
                .border_color(cx.theme().border)
                .text_color(cx.theme().muted_foreground)
                .text_size(px(12.))
                .line_height(px(17.))
                .whitespace_normal()
                .child(super::draw::DISCLOSURE)
        })
    }

    pub fn anchor(&self, scroll: &ScrollHandle) -> impl IntoElement {
        let rows = self.rows.clone();
        let cache = self.cache.clone();
        let scroll = scroll.clone();
        canvas(
            move |edge, window, cx| {
                let offset = scroll.offset();
                let top = scroll.bounds().top() - offset.y;
                // The pinned notice changes the viewport's top. At the
                // beginning of the page keep the entire heading visible.
                let mut growth = if offset.y < px(0.) {
                    edge.top() - scroll.bounds().top()
                } else {
                    px(0.)
                };
                for (id, layout, stage) in rows.layouts.take() {
                    let bounds = window.layout_bounds(layout);
                    window.with_element_state(&id, |old: Option<Previous>, _| {
                        if let Some(old) = old {
                            if old.stage < stage && old.bounds.bottom() <= top {
                                growth += bounds.size.height - old.bounds.size.height;
                            }
                        }
                        ((), Previous { bounds, stage })
                    });
                }
                if let Some(dy) = cache.update(cx, |c, _| c.take_anchor(growth.into())) {
                    scroll.set_offset(gpui::point(offset.x, offset.y - px(dy)));
                }
            },
            |_, _, _, _| {},
        )
        .h(px(0.))
    }
}

/// Pass the child's own layout through unchanged and register it for this
/// frame only. GPUI keeps the previous measurement by position, not URL.
pub(super) struct Row {
    pub id: SharedString,
    pub child: AnyElement,
    pub rows: Rc<Rows>,
    pub stage: usize,
}

impl Element for Row {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone().into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.child.request_layout(window, cx);
        self.rows
            .layouts
            .borrow_mut()
            .push((id.unwrap().clone(), layout, self.stage));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
