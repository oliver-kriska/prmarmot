//! The stack bar (spec §2 wireframe, R47-R49): previous/next layer or
//! parent/child, and a menu of every layer by name. Built from
//! `prmarmot_core::reader::layers`; this file only draws it and routes the
//! choice to the window.

use gpui::{
    div, prelude::FluentBuilder, px, Context, FontWeight, IntoElement, ParentElement, Styled,
    Window,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    v_flex, ActiveTheme, Disableable, Sizable, WindowExt,
};
use prmarmot_core::reader::layers::{Layer, Step};

use super::{ReaderEvent, ReaderView};

impl ReaderView {
    /// `p` / `n` and the bar's buttons: open the verified neighbour, or the
    /// chooser at a fork. A disabled direction does nothing.
    pub(super) fn step_layer(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layers) = self.target.layers.as_ref() else {
            return;
        };
        let step = if next {
            layers.next()
        } else {
            layers.previous()
        };
        match step {
            Step::To(layer) => cx.emit(ReaderEvent::OpenLayer(layer.number)),
            Step::Choose(children) => self.choose_child(children, layers.sign(), window, cx),
            Step::Unavailable => {}
        }
    }

    /// The fork's chooser: one button per loaded child, focus back to the
    /// code when it closes without a choice (R51).
    fn choose_child(
        &mut self,
        children: Vec<Layer>,
        sign: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let view = cx.entity().downgrade();
        let back = cx.entity().downgrade();
        let heading = format!("Choose child ({})", children.len());
        window.open_dialog(cx, move |dialog, _, _| {
            let mut list = v_flex().mt_2().gap_1();
            for (ix, child) in children.iter().enumerate() {
                let view = view.clone();
                let number = child.number;
                list = list.child(
                    Button::new(("layer-child", ix))
                        .label(format!("{sign}{}  {}", child.number, child.title))
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ =
                                view.update(cx, |_, cx| cx.emit(ReaderEvent::OpenLayer(number)));
                        }),
                );
            }
            let back = back.clone();
            dialog
                .w(px(440.))
                .close_button(false)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(heading.clone()),
                )
                .child(list)
                .child(
                    h_flex().mt_3().justify_end().child(
                        Button::new("layer-child-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
                .on_close(move |_, window, cx| {
                    let _ = back.update(cx, |this, cx| this.focus_code(window, cx));
                })
        });
    }

    /// The bar under the toolbar, only for a PR in a stack or tree.
    pub(super) fn render_layers(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let layers = self.target.layers.clone()?;
        let theme = cx.theme();
        let previous = layers.previous();
        let next = layers.next();
        let current = self.target.number;
        let label = if narrow {
            layers.short_label()
        } else {
            layers.label()
        };
        let menu_layers = layers.clone();
        let view = cx.entity().downgrade();
        let menu = Button::new("reader-layers")
            .small()
            .ghost()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.label(menu_layers.heading());
                for entry in menu_layers.menu(current) {
                    let view = view.clone();
                    let item = PopupMenuItem::new(entry.label.clone())
                        .checked(entry.current)
                        .disabled(entry.target.is_none() || entry.current);
                    let item = match entry.target {
                        Some(layer) => item.on_click(move |_, _, cx| {
                            let _ = view
                                .update(cx, |_, cx| cx.emit(ReaderEvent::OpenLayer(layer.number)));
                        }),
                        None => item,
                    };
                    menu = menu.item(item);
                }
                menu
            });
        let previous_button = Button::new("reader-layer-previous")
            .small()
            .ghost()
            .label(layers.previous_label())
            .disabled(previous == Step::Unavailable)
            .on_click(cx.listener(|this, _, window, cx| this.step_layer(false, window, cx)));
        let next_button = Button::new("reader-layer-next")
            .small()
            .ghost()
            .label(layers.next_label())
            .disabled(next == Step::Unavailable)
            .on_click(cx.listener(|this, _, window, cx| this.step_layer(true, window, cx)));
        Some(
            h_flex()
                .w_full()
                .gap_1()
                .px_3()
                .py_0p5()
                .border_b_1()
                .border_color(theme.border)
                .child(previous_button)
                .child(menu)
                .child(next_button)
                .when(!narrow, |bar| bar.child(div().flex_1())),
        )
    }
}
