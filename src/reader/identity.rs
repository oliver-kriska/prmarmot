//! Copy the identity of the comparison on screen. The toolbar's width budget
//! affects only the labels; even an open menu keeps its original full values.

use std::time::Duration;

use gpui::{
    anchored, deferred, div, prelude::FluentBuilder, px, svg, AnyElement, App, ClipboardItem,
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Task, Window,
};
use gpui_base::Button;
use gpui_component::{
    h_flex,
    menu::{ContextMenuExt, PopupMenuItem, ShowContextMenu},
    tooltip::Tooltip,
    ActiveTheme,
};
use prmarmot_core::provider::RequestNoun;

use super::{Body, PullIdentity, ReaderView};

const REFERENCE: &str = "reader-copy-reference";
const HEAD: &str = "reader-copy-head";
const BASE: &str = "reader-copy-base";
const ICON: f32 = 13.;
const PAD: f32 = 4.;
/// The copy glyph overlays the label without changing the button's width.
pub(super) const BUTTON_EXTRA: f32 = 2. + 2. * PAD;
pub(super) const ARROW_WIDTH: f32 = 18.;
const MIN_BRANCH: f32 = BUTTON_EXTRA + 24.;
pub(super) const MIN_BRANCH_PAIR: f32 = 2. * MIN_BRANCH + ARROW_WIDTH;

// Two overlapping sheets. Inline so the mark needs no asset registration.
const COPY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.4" stroke-linejoin="round"><rect x="5.5" y="5.5" width="9" height="9" rx="1.5"/><path d="M3.5 10.5h-.6A1.4 1.4 0 0 1 1.5 9V3a1.5 1.5 0 0 1 1.5-1.5h6A1.5 1.5 0 0 1 10.5 3v.5"/></svg>"#;

pub(super) struct CopyState {
    reference: FocusHandle,
    head: FocusHandle,
    base: FocusHandle,
    feedback: Option<(&'static str, &'static str)>,
    turn: bool,
    clear: Option<Task<()>>,
}

impl CopyState {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            reference: cx.focus_handle(),
            head: cx.focus_handle(),
            base: cx.focus_handle(),
            feedback: None,
            turn: false,
            clear: None,
        }
    }

    fn feedback_at(&self, id: &str, cx: &App) -> Option<AnyElement> {
        let (at, text) = self.feedback?;
        if at != id {
            return None;
        }
        let theme = cx.theme();
        // AccessKit announces a live node's value on insertion. Alternate
        // the id on a second copy of the same value, not on every repaint.
        let message = div()
            .id(("reader-copy-feedback", usize::from(self.turn)))
            .role(gpui::Role::Status)
            .aria_value(text)
            .a11y_synthetic_children(|tree| {
                tree.parent_node().set_live(gpui::accesskit::Live::Polite)
            })
            .flex_none()
            .whitespace_nowrap()
            .px_2()
            .py_1()
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.foreground)
            .text_size(crate::design::type_size::SMALL)
            .shadow_sm()
            .child(text);
        Some(
            div()
                .absolute()
                .left_0()
                .top(px(28.))
                .child(deferred(
                    anchored().snap_to_window_with_margin(px(8.)).child(message),
                ))
                .into_any_element(),
        )
    }
}

#[derive(Clone)]
struct Item {
    action: &'static str,
    value: SharedString,
    copied: &'static str,
}

impl Item {
    fn spoken(&self, reference: &str) -> String {
        format!("{} for {reference}: {}", self.action, self.value)
    }
}

struct Copies {
    url: Item,
    number: Item,
    reference: Item,
    head: Option<Item>,
    base: Option<Item>,
}

impl Copies {
    fn new(
        noun: RequestNoun,
        repo: &str,
        number: u64,
        url: &str,
        pull: Option<&PullIdentity>,
    ) -> Self {
        let number = format!("{}{}", noun.prefix(), pull.map_or(number, |p| p.number));
        let reference = pull.map_or_else(|| format!("{repo}{number}"), |p| p.reference_for(noun));
        let url = pull
            .filter(|p| !p.html_url.is_empty())
            .map_or(url, |p| p.html_url.as_str());
        let branch = |action, name: &str| {
            (!name.is_empty()).then(|| Item {
                action,
                value: name.to_owned().into(),
                copied: "Branch name copied",
            })
        };
        Self {
            url: Item {
                action: noun.choose("Copy PR URL", "Copy MR URL"),
                value: url.to_owned().into(),
                copied: noun.choose("PR URL copied", "MR URL copied"),
            },
            number: Item {
                action: noun.choose("Copy PR number", "Copy MR number"),
                value: number.into(),
                copied: noun.choose("PR number copied", "MR number copied"),
            },
            reference: Item {
                action: noun.choose("Copy PR reference", "Copy MR reference"),
                value: reference.into(),
                copied: noun.choose("PR reference copied", "MR reference copied"),
            },
            head: pull.and_then(|p| branch("Copy source branch name", &p.head_ref)),
            base: pull.and_then(|p| branch("Copy target branch name", &p.base_ref)),
        }
    }

    fn branches(&self, width: f32) -> Option<(&Item, &Item)> {
        self.head
            .as_ref()
            .zip(self.base.as_ref())
            .filter(|_| width >= MIN_BRANCH_PAIR)
    }

    fn label(&self, compact: bool) -> SharedString {
        if compact {
            self.number.value.clone()
        } else {
            self.reference.value.clone()
        }
    }

    fn tooltip(&self, folded: bool) -> String {
        let mut tip = format!(
            "{} · Right-click for number or reference\n{}\n{}",
            self.url.action, self.reference.value, self.url.value
        );
        if folded {
            for branch in self.head.iter().chain(&self.base) {
                tip.push_str(&format!("\n{}: {}", branch.action, branch.value));
            }
        }
        tip
    }
}

impl ReaderView {
    pub(crate) fn pull(&self) -> Option<&PullIdentity> {
        match &self.body {
            Body::Ready(ready) => Some(&ready.pull),
            Body::Empty(pull) => Some(pull.as_ref()),
            _ => None,
        }
    }

    /// The two toolbar slots, separated by the request state and title.
    pub(super) fn render_identity(
        &self,
        fit: super::toolbar::Fit,
        window: &Window,
        cx: &Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let pull = self.pull();
        let copies = Copies::new(
            self.provider.noun(),
            &self.target.repo,
            self.target.number,
            &self.target.url,
            pull,
        );
        let branches = copies.branches(fit.branches).map(|(head, base)| {
            let branch = |id, focus: &FocusHandle, item: &Item| {
                div()
                    .relative()
                    .min_w(px(MIN_BRANCH))
                    .flex_shrink(1.)
                    .child(
                        self.copy_button(
                            (id, focus),
                            item,
                            item.value.clone(),
                            (
                                &copies.reference.value,
                                format!("Copy branch name\n{}", item.value),
                            ),
                            window,
                            cx,
                        )
                        .font_family(cx.theme().mono_font_family.clone()),
                    )
                    .children(self.identity_copy.feedback_at(id, cx))
                    .children(crate::app::shots_probe(id))
            };
            // Let layout use any room the buttons didn't need, without
            // pushing the title below its reserved width.
            h_flex()
                .min_w(px(MIN_BRANCH_PAIR))
                .max_w(px(280.))
                .child(branch(HEAD, &self.identity_copy.head, head))
                .child(
                    div()
                        .flex_none()
                        .w(px(ARROW_WIDTH))
                        .text_center()
                        .text_color(cx.theme().muted_foreground)
                        .child("→"),
                )
                .child(branch(BASE, &self.identity_copy.base, base))
                .into_any_element()
        });
        let folded = branches.is_none() && (copies.head.is_some() || copies.base.is_some());
        let hint = if folded {
            "Right-click or Shift+F10 to copy the number, reference or branch names"
        } else {
            "Right-click or Shift+F10 to copy the number or reference"
        };
        let focus = self.identity_copy.reference.clone();
        let view = cx.weak_entity();
        let reference = self
            .copy_button(
                (REFERENCE, &focus),
                &copies.url,
                copies.label(fit.short),
                (&copies.reference.value, copies.tooltip(folded)),
                window,
                cx,
            )
            .aria_description(hint)
            .on_a11y_action(
                gpui::AccessibleAction::ShowContextMenu,
                move |_, window, cx| {
                    focus.dispatch_action(&ShowContextMenu, window, cx);
                },
            )
            .context_menu(move |menu, _, _| {
                let row = |item: &Item| {
                    let view = view.clone();
                    let item = item.clone();
                    let action = item.action;
                    // Only element rows can have a spoken name distinct
                    // from their visible label in the kit's popup menu.
                    PopupMenuItem::element(move |_, _| div().child(action))
                        .accessibility_label(item.spoken(&copies.reference.value))
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.copy_at(REFERENCE, &item, cx));
                        })
                };
                let mut menu = menu
                    .item(row(&copies.url))
                    .item(row(&copies.number))
                    .item(row(&copies.reference));
                if folded {
                    menu = menu.separator();
                    for item in copies.head.iter().chain(&copies.base) {
                        menu = menu.item(row(item));
                    }
                }
                menu
            });
        let slot = div()
            .relative()
            .flex_none()
            .w(px(fit.reference))
            .child(reference)
            .children(self.identity_copy.feedback_at(REFERENCE, cx))
            .children(crate::app::shots_probe(REFERENCE));
        (slot.into_any_element(), branches)
    }

    fn copy_button(
        &self,
        (id, focus): (&'static str, &FocusHandle),
        item: &Item,
        label: SharedString,
        description: (&str, String),
        window: &Window,
        cx: &Context<Self>,
    ) -> Button {
        let (reference, tip) = description;
        let theme = cx.theme();
        let item = item.clone();
        let showing = self.identity_copy.feedback.is_some_and(|(at, _)| at == id);
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let hover = crate::design::opaque(crate::design::over_surface(
            theme.list_hover,
            theme.background,
        ));
        Button::new(id)
            .track_focus(focus)
            .relative()
            .group(id)
            .h(px(24.))
            .line_height(px(22.))
            .min_w_0()
            .px(px(PAD))
            .rounded(px(4.))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|s| s.border_color(theme.ring).bg(hover))
            .text_color(theme.muted_foreground)
            .hover(|s| s.bg(hover).text_color(theme.foreground))
            .cursor_pointer()
            .accessibility_label(item.spoken(reference))
            .when(!showing, |button| {
                button.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(div().min_w_0().truncate().child(label))
            .child(
                h_flex()
                    .absolute()
                    .right(px(PAD))
                    .top_0()
                    .bottom_0()
                    .pl(px(3.))
                    .bg(hover)
                    .when(!focused, |icon| {
                        icon.invisible().group_hover(id, |s| s.visible())
                    })
                    .child(svg().data(COPY).size(px(ICON)).text_color(theme.foreground)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.copy_at(id, &item, cx)))
    }

    fn copy_at(&mut self, id: &'static str, item: &Item, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(item.value.to_string()));
        // Replacing the task cancels the previous timeout. This never takes
        // the reader notice/footer slot away from Undo.
        self.identity_copy.feedback = Some((id, item.copied));
        self.identity_copy.turn = !self.identity_copy.turn;
        self.identity_copy.clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.identity_copy.feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prmarmot_core::reader::comparison::PullState;

    #[test]
    fn compact_reference_does_not_shorten_the_clipboard_or_tooltip() {
        let url = "https://forge.example/demo/desk/pull/123";
        let copies = Copies::new(RequestNoun::Pull, "demo/desk", 123, url, None);
        assert_eq!(copies.label(true).as_ref(), "#123");
        assert_eq!(copies.label(false).as_ref(), "demo/desk#123");
        assert_eq!(copies.url.value.as_ref(), url);
        assert_eq!(copies.url.copied, "PR URL copied");
        assert_eq!(copies.number.copied, "PR number copied");
        assert_eq!(copies.reference.copied, "PR reference copied");
        assert_eq!(
            copies.tooltip(false),
            format!("Copy PR URL · Right-click for number or reference\ndemo/desk#123\n{url}")
        );
        assert!(copies.branches(500.).is_none());
    }

    #[test]
    fn loaded_merge_request_keeps_the_forge_address_and_two_distinct_names() {
        let pull = PullIdentity {
            repo: "demo/group/desk".into(),
            number: 42,
            node_id: "demo42".into(),
            title: "Handwritten example".into(),
            html_url: "https://forge.example/demo/group/desk/-/merge_requests/42".into(),
            state: PullState::Open,
            base_ref: "release/next".into(),
            head_ref: "feature/long-branch-name/über-東京".into(),
            base_oid: "aaaa".into(),
            head_oid: "bbbb".into(),
            changed_files: 0,
            author: None,
        };
        let copies = Copies::new(
            RequestNoun::Merge,
            "demo/old",
            42,
            "https://forge.example/old",
            Some(&pull),
        );
        assert_eq!(copies.url.value.as_ref(), pull.html_url);
        assert_eq!(copies.url.action, "Copy MR URL");
        assert_eq!(copies.number.action, "Copy MR number");
        assert_eq!(copies.reference.action, "Copy MR reference");
        assert_eq!(copies.number.value.as_ref(), "!42");
        assert_eq!(copies.reference.value.as_ref(), "demo/group/desk!42");
        assert!(copies.branches(MIN_BRANCH_PAIR - 1.).is_none());
        let (source, target) = copies.branches(MIN_BRANCH_PAIR).unwrap();
        assert_eq!(source.value.as_ref(), pull.head_ref);
        assert_eq!(target.value.as_ref(), pull.base_ref);
        assert_eq!(
            source.spoken(&copies.reference.value),
            "Copy source branch name for demo/group/desk!42: feature/long-branch-name/über-東京"
        );
        assert_eq!(
            target.spoken(&copies.reference.value),
            "Copy target branch name for demo/group/desk!42: release/next"
        );
        let narrow = copies.tooltip(true);
        assert!(narrow.contains(&pull.head_ref));
        assert!(narrow.contains(&pull.base_ref));
        assert_eq!(target.copied, "Branch name copied");
    }
}
