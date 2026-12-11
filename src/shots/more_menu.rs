//! The reader's More menu, headless: whole at an everyday height, scrolling
//! only at the window's least height, and its group names never chosen by
//! the arrow keys. State read back, not pixels, but for Done reading's
//! description under it, drawn in light and dark.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    div, px, size, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    Styled, Window,
};
use gpui_component::menu::PopupMenu;
use gpui_component::ActiveTheme;

use super::{headless, settle};
use crate::reader::more::{
    fill_menu, more_entries, MoreEntry, MoreItem, MORE_MARGIN, MORE_MIN_WIDTH,
};

/// The menu alone in a window, its laid-out box probed.
struct Host {
    menu: Entity<PopupMenu>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .relative()
                .w(px(320.))
                .children(crate::app::shots_probe("more-menu"))
                .child(self.menu.clone()),
        )
    }
}

/// Opens More, wide, in a window `height` tall, presses `keys` (true for
/// Down, false for Up) and then Enter; returns the menu's drawn height and
/// what was chosen.
fn press(height: f32, keys: &[bool]) -> (f32, Vec<MoreItem>) {
    let mut cx = headless();
    cx.update(gpui_component::init);
    let chosen: Rc<RefCell<Vec<MoreItem>>> = Rc::default();
    let record = chosen.clone();
    let mut menu = None;
    let window = cx
        .open_window(size(px(1200.), px(height)), |window, cx| {
            let entity = PopupMenu::build(window, cx, |popup, window, cx| {
                let record = record.clone();
                fill_menu(
                    popup,
                    (false, prmarmot_core::provider::RequestNoun::Pull),
                    |_| (true, false),
                    move |item, _, _| record.borrow_mut().push(item),
                    None,
                    window,
                    cx,
                )
            });
            menu = Some(entity.clone());
            cx.new(|_| Host { menu: entity })
        })
        .expect("window");
    let any: gpui::AnyWindowHandle = window.into();
    let menu = menu.expect("the menu");
    let draw = |cx: &mut gpui::HeadlessAppContext| {
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .expect("draw");
    };
    settle(&mut cx, std::time::Duration::from_secs(2), |_| true);
    draw(&mut cx);
    let drawn = crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get("more-menu").copied())
        .expect("the menu was drawn");
    cx.update_window(any, |_, window, cx| {
        let focus = menu.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        for down in keys {
            if *down {
                window.dispatch_action(Box::new(gpui_base::actions::SelectDown), cx);
            } else {
                window.dispatch_action(Box::new(gpui_base::actions::SelectUp), cx);
            }
            window.refresh();
            window.draw(cx).clear(cx);
        }
        window.dispatch_action(
            Box::new(gpui_base::actions::Confirm { secondary: false }),
            cx,
        );
    })
    .expect("keys");
    cx.run_until_parked();
    let chosen = chosen.borrow().clone();
    (f32::from(drawn.size.height), chosen)
}

/// Hub 1562 5a/5b, with the conditions on the scrolling menu: at 900 pt
/// More is whole and unscrolled; at the 560 pt minimum it fits the window
/// and its last item is reached and chosen from the keyboard; the first
/// Down lands on the first entry; Down passes over the group names.
#[test]
fn more_is_whole_when_tall_and_reachable_when_short() {
    let entries = more_entries(false);
    let items: Vec<MoreItem> = entries
        .iter()
        .filter_map(|entry| match entry {
            MoreEntry::Item(item) => Some(*item),
            _ => None,
        })
        .collect();
    // The first entry after the first group name.
    let named = entries
        .iter()
        .position(|entry| matches!(entry, MoreEntry::Heading(_)))
        .expect("a group name");
    let after_name = entries[named..]
        .iter()
        .find_map(|entry| match entry {
            MoreEntry::Item(item) => Some(*item),
            _ => None,
        })
        .expect("an entry after the name");
    let before_name = items
        .iter()
        .position(|item| *item == after_name)
        .expect("listed");

    // Tall: the menu is shorter than its limit, so nothing is clipped or
    // scrolled; the first Down lands on Find file.
    let (tall, chosen) = press(900., &[true]);
    println!("shots: More at 900 pt is {tall} pt tall, chose {chosen:?}");
    assert!(tall + 1. < 900. - MORE_MARGIN, "{tall}");
    assert_eq!(chosen, [items[0]]);

    // Down from the first entry walks the entries in order and passes over
    // the group name: one press per entry, none for the name.
    let downs = vec![true; before_name + 1];
    let (_, chosen) = press(900., &downs);
    assert_eq!(chosen, [after_name], "{downs:?}");

    // Short: the menu is held to the window, so it scrolls; Up from the
    // button reaches the last entry, Keyboard shortcuts, and Enter runs it.
    let (short, chosen) = press(560., &[false]);
    println!("shots: More at 560 pt is {short} pt tall, chose {chosen:?}");
    assert!(short <= 560. - MORE_MARGIN + 2., "{short}");
    assert!(short < tall, "{short} {tall}");
    assert_eq!(chosen, [MoreItem::Shortcuts]);
    assert_eq!(items.last(), Some(&MoreItem::Shortcuts));

    // And walking down to it, past every name, reaches it too.
    let downs = vec![true; items.len()];
    let (_, chosen) = press(560., &downs);
    assert_eq!(chosen, [MoreItem::Shortcuts]);
}

/// More drawn wide in a `theme` window with a backdrop: its box, Done
/// reading's box, and the picture.
fn more_with_done(theme: &str) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    struct Backdrop {
        menu: Entity<PopupMenu>,
    }
    impl Render for Backdrop {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // Sized by its commands, as the anchored menu is in the app.
            div().size_full().p_4().bg(cx.theme().background).child(
                gpui_component::h_flex().items_start().child(
                    div()
                        .relative()
                        .children(crate::app::shots_probe("more-menu"))
                        .child(self.menu.clone()),
                ),
            )
        }
    }
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(crate::skin::Look::default());
    });
    let window = cx
        .open_window(size(px(720.), px(820.)), |window, cx| {
            crate::theme::ThemePref::resolve(Some(theme)).apply(window, cx);
            let menu = PopupMenu::build(window, cx, |popup, window, cx| {
                fill_menu(
                    popup,
                    (false, prmarmot_core::provider::RequestNoun::Pull),
                    |item| (true, item == MoreItem::ExpandComments),
                    |_, _, _| {},
                    None,
                    window,
                    cx,
                )
            });
            cx.new(|_| Backdrop { menu })
        })
        .expect("window");
    let any: gpui::AnyWindowHandle = window.into();
    settle(&mut cx, std::time::Duration::from_secs(2), |_| true);
    super::shoot(&mut cx, any, &format!("more-done-reading-{theme}"));
    let bounds = |key| {
        crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get(key).copied())
            .expect(key)
    };
    (bounds("more-menu"), bounds("more-done-reading"))
}

/// Design: Done reading in More carries one line under it, "Removes this
/// PR from Continue and Recent reads. Keeps your viewed marks.", inside
/// the menu's width; its row is the only one that grows.
#[test]
fn more_shows_what_done_reading_keeps() {
    for theme in ["light", "dark"] {
        let (menu, done) = more_with_done(theme);
        println!(
            "shots: More {theme} is {} x {} pt; Done reading's row {} x {} pt",
            f32::from(menu.size.width),
            f32::from(menu.size.height),
            f32::from(done.size.width),
            f32::from(done.size.height)
        );
        assert!(done.right() <= menu.right(), "{done:?} in {menu:?}");
        // The command and its description, which takes two lines at
        // More's least width rather than widen it.
        assert!(f32::from(done.size.height) > 30., "{done:?}");
        assert!(f32::from(done.size.height) < 80., "{done:?}");
        assert_eq!(f32::from(menu.size.width), MORE_MIN_WIDTH, "{menu:?}");
    }
}
