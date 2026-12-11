//! Saved filters on the board: the buttons after Approved, what a click
//! does, and the Save filter… dialog. The rules and every sentence are
//! core's (`prmarmot_core::saved_filter`); this file draws them and moves
//! the search box.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, Context, Entity, Focusable, IntoElement, SharedString, Subscription,
    Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, WindowExt};
use prmarmot_core::saved_filter::{self as saved, Refusal, SavedFilter, SearchKey};

use super::RootView;
use crate::design::type_size;

/// One saved filter's button as the board draws it now.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SavedButton {
    pub index: usize,
    /// The name as the button shows it, elided when long.
    pub label: String,
    /// The search box holds exactly this filter: pressed.
    pub applied: bool,
    /// Terms this provider cannot answer; any one makes it unavailable.
    pub unavailable: Vec<&'static str>,
    /// The accessible name ("Requested, saved filter").
    pub name: String,
    /// Tooltip and accessible description: name, query, effect or reason.
    pub description: String,
}

impl RootView {
    /// The saved filters' buttons, in saved order, labelled as the filter
    /// row last fitted them.
    pub(crate) fn saved_buttons(&self, cx: &App) -> Vec<SavedButton> {
        let fitted = self.saved_labels.borrow();
        let fitted = fitted
            .as_ref()
            .filter(|labels| labels.len() == self.saved_filters.len());
        let capabilities = self.capabilities(cx);
        let agent_patterns = !self.state.read(cx).config.agent_authors.is_empty();
        self.saved_filters
            .iter()
            .enumerate()
            .map(|(index, filter)| {
                let applied = filter.is_applied(&self.filter_chips, &self.filter_text);
                let unavailable = filter.unavailable_terms(capabilities, agent_patterns);
                SavedButton {
                    index,
                    label: fitted.map_or_else(
                        || button_label(&filter.name),
                        |labels| labels[index].clone(),
                    ),
                    applied,
                    name: saved::button_name(&filter.name),
                    description: saved::button_description(filter, applied, &unavailable),
                    unavailable,
                }
            })
            .collect()
    }

    /// A saved filter's button: its search in place of the box's, or, when
    /// the box holds exactly it, an empty search. One the provider cannot
    /// answer applies nothing and says why. The repository, the tab,
    /// Changed and Needs you, the order and the folds stay as they are; the
    /// keyboard goes to the board, nothing is selected or copied.
    pub(crate) fn apply_saved_filter(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(button) = self.saved_buttons(cx).into_iter().nth(index) else {
            return;
        };
        if let Some(why) = saved::unavailable_text(&button.unavailable) {
            self.show_feedback(why, cx);
            return;
        }
        if button.applied {
            self.close_search(window, cx);
            return;
        }
        let (chips, text) = self.saved_filters[index].search();
        self.search_open = true;
        self.filter_chips.clear();
        for chip in chips {
            self.add_filter_chip(chip, cx);
        }
        self.search
            .update(cx, |input, cx| input.set_value(text.clone(), window, cx));
        self.filter_text = text;
        self.sync_table(cx);
        self.table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Whether the search filters by anything: Save filter… is offered.
    pub(crate) fn search_can_be_saved(&self) -> bool {
        self.search_open && !SearchKey::of_search(&self.filter_chips, &self.filter_text).is_empty()
    }

    /// Save filter…: the dialog that names the search and keeps it.
    pub(crate) fn open_save_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) || !self.search_can_be_saved() {
            return;
        }
        let query = saved::query_text(&self.filter_chips, &self.filter_text);
        let view = cx.entity().downgrade();
        let keep: KeepFn = Rc::new(move |name, query, window, cx| {
            let kept = view
                .update(cx, |this, cx| this.keep_saved_filter(name, query, cx))
                .unwrap_or_else(|_| Err(String::new()));
            if kept.is_ok() {
                let view = view.clone();
                window.defer(cx, move |window, cx| {
                    window.close_dialog(cx);
                    let _ =
                        view.update(cx, |this, cx| this.table.focus_handle(cx).focus(window, cx));
                });
            }
            kept
        });
        let view = cx.entity().downgrade();
        let manage: ManageFn = Rc::new(move |window, cx| {
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                window.close_dialog(cx);
                let _ = view.update(cx, |this, cx| this.manage_saved_filters(window, cx));
            });
        });
        let saved = self.saved_filters.clone();
        let sheet = cx.new(|cx| SaveFilterSheet::new(query, saved, keep, manage, window, cx));
        #[cfg(all(test, feature = "shots"))]
        SHOTS_SAVE_FILTER.with(|slot| *slot.borrow_mut() = Some(sheet.downgrade()));
        let focus = self.return_focus(cx);
        let content = sheet.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let focus = focus.clone();
            dialog
                .title(saved::DIALOG_TITLE)
                .w(px(440.))
                .close_button(true)
                .child(content.clone())
                .on_close(move |_, window, cx| focus.focus(window, cx))
        });
        sheet.update(cx, |sheet, cx| sheet.focus(window, cx));
    }

    /// Append a saved filter and write the list; the file's error, or why
    /// the name or the search cannot be kept, stays in the dialog.
    fn keep_saved_filter(
        &mut self,
        name: &str,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let filter = saved::check_save(&self.saved_filters, name, query).map_err(|r| r.text())?;
        let mut list = self.saved_filters.clone();
        list.push(filter);
        crate::config::save_saved_filters(&list)?;
        self.saved_filters = list;
        cx.notify();
        Ok(())
    }

    /// Manage saved filters…: Settings, at its Saved filters list.
    pub(crate) fn manage_saved_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        self.show_config(window, cx);
        if let Some(session) = &self.settings {
            session
                .view
                .update(cx, |settings, cx| settings.show_saved_filters(window, cx));
        }
    }
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The open Save filter… dialog, for the scenes.
    pub(crate) static SHOTS_SAVE_FILTER: std::cell::RefCell<Option<gpui::WeakEntity<SaveFilterSheet>>> =
        const { std::cell::RefCell::new(None) };
}

/// Keep a filter under a name for a query; the error to show, if any.
type KeepFn = Rc<dyn Fn(&str, &str, &mut Window, &mut App) -> Result<(), String>>;
/// Manage saved filters…
type ManageFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// The Save filter… dialog: the exact query, read-only; a name, prefilled
/// and selected; Save and Cancel. When three are saved it says so and offers
/// Manage saved filters…; the board's search is left as it is.
pub(crate) struct SaveFilterSheet {
    query: String,
    saved: Vec<SavedFilter>,
    input: Entity<InputState>,
    /// The file could not be written.
    failure: Option<String>,
    keep: KeepFn,
    manage: ManageFn,
    _input: Subscription,
}

impl SaveFilterSheet {
    fn new(
        query: String,
        saved: Vec<SavedFilter>,
        keep: KeepFn,
        manage: ManageFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = saved::default_name(&query);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => {
                    this.failure = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        Self {
            query,
            saved,
            input,
            failure: None,
            keep,
            manage,
            _input: subscription,
        }
    }

    /// The name field, its text selected.
    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn refusal(&self, cx: &App) -> Option<Refusal> {
        saved::check_save(&self.saved, &self.name(cx), &self.query).err()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refusal(cx).is_some() {
            return;
        }
        let name = self.name(cx);
        if let Err(error) = (self.keep)(&name, &self.query, window, cx) {
            self.failure = Some(error);
            cx.notify();
        }
    }
}

impl Render for SaveFilterSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let refusal = self.refusal(cx);
        let caption = |text: &'static str| {
            div()
                .text_size(type_size::SMALL)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let status: Option<SharedString> = self
            .failure
            .clone()
            .or_else(|| refusal.as_ref().map(Refusal::text))
            .map(Into::into);
        let full = refusal == Some(Refusal::Full);
        let mut actions = h_flex().mt_2().gap_2().justify_end();
        if full {
            let manage = self.manage.clone();
            actions = actions.child(
                crate::skin::quiet(Button::new("save-filter-manage"), cx)
                    .label(saved::MANAGE)
                    .on_click(move |_, window, cx| manage(window, cx)),
            );
        }
        actions = actions
            .child(
                crate::skin::quiet(Button::new("save-filter-cancel"), cx)
                    .label(saved::CANCEL)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("save-filter-save")
                    .primary()
                    .label(saved::SAVE)
                    .disabled(refusal.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        v_flex()
            .w(px(392.))
            .gap_2()
            .child(caption(saved::SEARCH_FIELD))
            .child(
                div()
                    .id("save-filter-query")
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .text_size(type_size::SMALL)
                    .font_family(theme.mono_font_family.clone())
                    .child(self.query.clone()),
            )
            .child(caption(saved::NAME_FIELD))
            .child(Input::new(&self.input).aria_label(saved::NAME_FIELD))
            .when_some(status, |body, text| {
                body.child(
                    div()
                        .id("save-filter-status")
                        .text_size(type_size::SMALL)
                        .text_color(if full {
                            theme.muted_foreground
                        } else {
                            theme.danger
                        })
                        .child(text),
                )
            })
            .child(actions)
    }
}

#[cfg(all(test, feature = "shots"))]
impl SaveFilterSheet {
    /// The query shown, the name field, the sentence under it, and whether
    /// Save is offered.
    pub(crate) fn shots_state(&self, cx: &App) -> (String, String, Option<String>, bool) {
        let refusal = self.refusal(cx);
        let status = self
            .failure
            .clone()
            .or_else(|| refusal.as_ref().map(Refusal::text));
        (self.query.clone(), self.name(cx), status, refusal.is_none())
    }

    /// Type `name` over the field, as a person would.
    pub(crate) fn shots_name(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(name.to_owned(), window, cx));
        self.failure = None;
        cx.notify();
    }

    /// Save, as the button or Enter does.
    pub(crate) fn shots_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }
}

#[cfg(all(test, feature = "shots"))]
impl RootView {
    /// The saved filters' buttons as the board would draw them now.
    pub(crate) fn shots_saved_buttons(&self, cx: &App) -> Vec<SavedButton> {
        self.saved_buttons(cx)
    }

    /// The list as the board holds it.
    pub(crate) fn shots_saved_filters(&self) -> Vec<SavedFilter> {
        self.saved_filters.clone()
    }

    /// Click saved filter `index`, as its button or menu entry does.
    pub(crate) fn shots_apply_saved(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_saved_filter(index, window, cx);
    }

    /// Whether Save filter… is offered.
    pub(crate) fn shots_can_save_filter(&self) -> bool {
        self.search_can_be_saved()
    }

    /// Click Save filter…; the dialog it opened, if any.
    pub(crate) fn shots_open_save_filter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SaveFilterSheet>> {
        SHOTS_SAVE_FILTER.with(|slot| *slot.borrow_mut() = None);
        self.open_save_filter(window, cx);
        SHOTS_SAVE_FILTER.with(|slot| slot.borrow().as_ref().and_then(|weak| weak.upgrade()))
    }

    /// Manage saved filters…, as the dialog's button does.
    pub(crate) fn shots_manage_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manage_saved_filters(window, cx);
    }

    /// Settings' Cancel.
    pub(crate) fn shots_cancel_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_settings(window, cx);
    }

    /// The search as the box holds it: whether it is open, its chips as
    /// typed, and its text.
    pub(crate) fn shots_search_terms(&self) -> (bool, Vec<String>, String) {
        (
            self.search_open,
            self.filter_chips.iter().map(|chip| chip.term()).collect(),
            self.filter_text.clone(),
        )
    }

    /// The PRs drawn now: id, link and the section each sits in.
    pub(crate) fn shots_drawn_rows(
        &self,
        cx: &App,
    ) -> Vec<(String, String, Option<prmarmot_core::layout::SectionKind>)> {
        let table = self.table.read(cx);
        let delegate = table.delegate();
        (0..delegate.display_len())
            .filter_map(|ix| {
                let row = delegate.row(ix)?;
                Some((row.id.clone(), row.url.clone(), delegate.section_at(ix)))
            })
            .collect()
    }

    /// Fold or unfold a section, as its header's chevron does.
    pub(crate) fn shots_toggle_section(
        &mut self,
        kind: prmarmot_core::layout::SectionKind,
        cx: &mut Context<Self>,
    ) {
        self.toggle_section(kind, cx);
    }

    /// Select every PR drawn, as Select All does, and the list Copy would
    /// put on the clipboard for that selection (read here, so the scene
    /// never writes the machine's clipboard).
    pub(crate) fn shots_select_all_copy(&mut self, cx: &mut Context<Self>) -> Option<String> {
        self.select_all_rows(cx);
        self.table
            .read(cx)
            .delegate()
            .selection_copy(prmarmot_core::share::ShareFormat::List)
            .map(|copy| copy.payload.plain)
    }

    /// The message the footer shows now.
    pub(crate) fn shots_feedback(&self) -> Option<String> {
        self.feedback.as_ref().map(ToString::to_string)
    }
}

/// Characters (as a reader counts them) of a name a button shows before it
/// elides; the full name is in its tooltip and accessible name.
pub(crate) const MAX_BUTTON_CHARS: usize = 24;

/// The fewest characters a shortened name keeps on its button, before its
/// ellipsis: narrower than that, the row goes compact.
pub(crate) const SHORT_FLOOR: usize = 10;

/// `name` split into the characters a reader sees (grapheme clusters), so a
/// label is never cut inside one.
pub(crate) fn clusters(name: &str) -> Vec<&str> {
    unicode_segmentation::UnicodeSegmentation::graphemes(name, true).collect()
}

/// `parts` showing `keep` of its characters: whole when that is all of
/// them, otherwise those and an ellipsis.
fn label_keeping(parts: &[&str], keep: usize) -> String {
    if keep >= parts.len() {
        return parts.concat();
    }
    format!("{}\u{2026}", parts[..keep].concat().trim_end())
}

/// Characters a name keeps with room to spare.
fn start_keep(len: usize) -> usize {
    if len <= MAX_BUTTON_CHARS {
        len
    } else {
        MAX_BUTTON_CHARS - 1
    }
}

/// A name as its button shows it with room to spare: whole, or its first
/// characters and an ellipsis.
pub(crate) fn button_label(name: &str) -> String {
    let parts = clusters(name);
    label_keeping(&parts, start_keep(parts.len()))
}

/// The buttons' labels when together they may take `room` points, `width`
/// measuring a label as drawn: the widest is shortened first, a character at
/// a time, never below [`SHORT_FLOOR`] characters and the ellipsis; a name
/// that short stays whole. `None` when they still do not fit, or when two
/// would read the same: the row then goes compact, where the menu shows the
/// names in full.
pub(crate) fn fit_labels(
    names: &[&str],
    room: f32,
    width: impl Fn(&str) -> f32,
) -> Option<Vec<String>> {
    let parts: Vec<Vec<&str>> = names.iter().map(|name| clusters(name)).collect();
    let mut keep: Vec<usize> = parts.iter().map(|p| start_keep(p.len())).collect();
    let mut shown: Vec<String> = parts
        .iter()
        .zip(&keep)
        .map(|(p, &k)| label_keeping(p, k))
        .collect();
    let mut widths: Vec<f32> = shown.iter().map(|l| width(l)).collect();
    while widths.iter().sum::<f32>() > room {
        let widest = (0..keep.len())
            .filter(|&i| keep[i] > SHORT_FLOOR)
            .max_by(|&a, &b| widths[a].total_cmp(&widths[b]))?;
        keep[widest] -= 1;
        shown[widest] = label_keeping(&parts[widest], keep[widest]);
        widths[widest] = width(&shown[widest]);
    }
    (!reads_alike(&shown)).then_some(shown)
}

/// Whether two labels would read the same: a shortened one whose visible
/// characters begin another ("Review queue…" beside "Review queue f…").
fn reads_alike(labels: &[String]) -> bool {
    labels.iter().enumerate().any(|(i, label)| {
        label.strip_suffix('\u{2026}').is_some_and(|kept| {
            labels
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && other.trim_end_matches('\u{2026}').starts_with(kept))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for drawn width: every character 7 points, the ellipsis 7.
    fn seven(label: &str) -> f32 {
        clusters(label).len() as f32 * 7.
    }

    #[test]
    fn the_widest_name_is_shortened_first_and_short_names_stay_whole() {
        let names = [
            "Waiting on a requested reviewer this week",
            "Requested",
            "Help wanted anywhere",
        ];
        // Room to spare: the cap only.
        let roomy = fit_labels(&names, 1000., seven).expect("fits");
        assert_eq!(roomy[0], "Waiting on a requested\u{2026}");
        assert_eq!(roomy[1], "Requested");
        assert_eq!(roomy[2], "Help wanted anywhere");
        // Tighter: the longest gives way first, then the two long ones
        // together, a character apart at most.
        let tight = fit_labels(&names, 7. * 40., seven).expect("fits");
        assert_eq!(tight[1], "Requested", "a short name stays whole");
        let total: usize = tight.iter().map(|l| clusters(l).len()).sum();
        assert!(total <= 40, "{tight:?}");
        assert!(clusters(&tight[0]).len() > SHORT_FLOOR, "{tight:?}");
        assert!(
            clusters(&tight[0])
                .len()
                .abs_diff(clusters(&tight[2]).len())
                <= 1
        );
    }

    #[test]
    fn below_the_floor_or_with_twins_the_row_goes_compact() {
        let names = ["Waiting on a requested reviewer", "Help wanted anywhere"];
        // Each at its floor is 11 characters: 22 is the least that fits.
        assert!(fit_labels(&names, 7. * 22., seven).is_some());
        assert_eq!(fit_labels(&names, 7. * 21., seven), None);
        // Two names that share their first ten characters would read alike.
        let twins = ["Review queue for mobile", "Review queue for web app"];
        assert!(
            fit_labels(&twins, 1000., seven).is_some(),
            "whole, they differ"
        );
        assert_eq!(fit_labels(&twins, 7. * 22., seven), None);
        // One a character longer than the other reads alike too.
        assert_eq!(fit_labels(&twins, 7. * 27., seven), None);
        assert!(reads_alike(&[
            "Review queue\u{2026}".into(),
            "Review queue f\u{2026}".into()
        ]));
        // A whole name that a shortened one does not begin is fine.
        assert!(!reads_alike(&[
            "Requested".into(),
            "Requested by me\u{2026}".into()
        ]));
    }

    #[test]
    fn a_name_is_never_cut_inside_a_character() {
        // e + combining acute, a flag, a family joined by ZWJ, a skin tone,
        // and a Hangul syllable written as three jamo.
        let name = "Cafe\u{301} \u{1F1F8}\u{1F1F0} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} \u{1F44D}\u{1F3FD} \u{1100}\u{1161}\u{11A8} reviews";
        let parts = clusters(name);
        assert_eq!(parts[3], "e\u{301}");
        assert_eq!(parts[5], "\u{1F1F8}\u{1F1F0}");
        assert_eq!(parts[7], "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}");
        assert_eq!(parts[9], "\u{1F44D}\u{1F3FD}");
        assert_eq!(parts[11], "\u{1100}\u{1161}\u{11A8}");
        for keep in 1..parts.len() {
            let label = label_keeping(&parts, keep);
            assert!(
                name.starts_with(label.trim_end_matches('\u{2026}')),
                "{label}"
            );
        }
    }

    #[test]
    fn a_long_name_is_elided_on_its_button_only() {
        assert_eq!(button_label("Requested"), "Requested");
        let label = button_label("Waiting on design review from the platform team");
        assert_eq!(clusters(&label).len(), MAX_BUTTON_CHARS);
        assert_eq!(label, "Waiting on design revie\u{2026}");
    }
}
