//! Settings > Saved filters: one list, in button order, where each filter
//! is renamed, moved up or down (Section order's pattern) or removed. Every
//! change is a draft until Save; Cancel drops it. Removing a filter never
//! touches a search the board holds. Rules and wording are core's.

use super::*;
use prmarmot_core::saved_filter::{self as saved, SavedFilter};

/// The section's name, also where Manage saved filters… lands.
pub(super) const SAVED_FILTERS_SECTION: &str = saved::SETTINGS_HEADING;
/// Where the saved filters' rows sit among the focus-follow slots: the last
/// ones, after Section order's.
pub(super) const FOLLOW_SAVED_ROWS: usize = MAX_FOLLOW_ROWS - saved::MAX_SAVED_FILTERS;
const _: () = assert!(
    FOLLOW_SECTION_ROWS + prmarmot_core::layout::ORDERABLE_SECTIONS.len() <= FOLLOW_SAVED_ROWS
);

/// One saved filter in the draft: as the file holds it, and its name field.
pub(super) struct SavedFilterRow {
    pub filter: SavedFilter,
    pub input: Entity<InputState>,
}

/// The rows for `list`, each name field clearing a name error when typed in.
pub(super) fn saved_filter_rows(
    list: Vec<SavedFilter>,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<SavedFilterRow> {
    list.into_iter()
        .map(|filter| {
            let name = filter.name.clone();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && this.error_field == Some(SAVED_FILTERS_SECTION)
                {
                    this.error = None;
                    this.error_field = None;
                    cx.notify();
                }
            })
            .detach();
            SavedFilterRow { filter, input }
        })
        .collect()
}

impl SettingsView {
    /// The list Save would write: the draft's order, each name as typed and
    /// cleaned; or the first row whose name cannot be kept, and why.
    pub(super) fn saved_filters_draft(
        &self,
        cx: &App,
    ) -> Result<Vec<SavedFilter>, (usize, String)> {
        let mut list: Vec<SavedFilter> = self
            .saved_filters
            .iter()
            .map(|row| SavedFilter {
                name: row.input.read(cx).value().to_string(),
                query: row.filter.query.clone(),
            })
            .collect();
        for ix in 0..list.len() {
            let name = list[ix].name.clone();
            list[ix].name =
                saved::check_rename(&list, ix, &name).map_err(|refusal| (ix, refusal.text()))?;
        }
        Ok(list)
    }

    /// A name that cannot be kept: said under the list, its field focused.
    pub(super) fn show_saved_filter_invalid(
        &mut self,
        ix: usize,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.previewing {
            self.previewing = false;
            cx.emit(SettingsEvent::Back);
        }
        self.error_field = Some(SAVED_FILTERS_SECTION);
        if let Some(row) = self.saved_filters.get(ix) {
            row.input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.jump.set(Some(SAVED_FILTERS_SECTION));
        self.show_error(error, cx);
    }

    /// Manage saved filters…: the list in view, its first name focused (or
    /// the section, when nothing is saved).
    pub fn show_saved_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jump.set(Some(SAVED_FILTERS_SECTION));
        match self.saved_filters.first() {
            Some(row) => row.input.update(cx, |input, cx| input.focus(window, cx)),
            None => {
                if let Some(handle) = self.follow.get(FOLLOW_SAVED_ROWS) {
                    handle.focus(window, cx);
                }
            }
        }
        cx.notify();
    }

    fn move_saved_filter(&mut self, ix: usize, up: bool, cx: &mut Context<Self>) {
        let to = if up { ix.checked_sub(1) } else { Some(ix + 1) };
        if let Some(to) = to.filter(|to| *to < self.saved_filters.len()) {
            self.saved_filters.swap(ix, to);
            cx.notify();
        }
    }

    fn remove_saved_filter(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.saved_filters.len() {
            self.saved_filters.remove(ix);
            if self.error_field == Some(SAVED_FILTERS_SECTION) {
                self.error = None;
                self.error_field = None;
            }
            cx.notify();
        }
    }

    pub(super) fn render_saved_filters(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let last = self.saved_filters.len().saturating_sub(1);
        let mut section = v_flex()
            .gap_1()
            .child(heading(saved::SETTINGS_HEADING))
            .child(
                div()
                    .text_size(type_size::SMALL)
                    .text_color(muted)
                    .child(saved::SETTINGS_CAPTION),
            );
        if self.saved_filters.is_empty() {
            section = section.child(
                self.follow_slot(
                    FOLLOW_SAVED_ROWS,
                    div()
                        .id("settings-saved-filters-empty")
                        .track_focus(&self.follow[FOLLOW_SAVED_ROWS])
                        .text_size(type_size::SMALL)
                        .text_color(muted)
                        .child(saved::SETTINGS_EMPTY),
                ),
            );
        }
        for (ix, row) in self.saved_filters.iter().enumerate() {
            let name = row.filter.name.clone();
            crate::app::shots_drawn("saved-filter-row");
            section = section.child(
                self.follow_slot(
                    FOLLOW_SAVED_ROWS + ix,
                    v_flex()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .w(px(14.))
                                        .text_color(muted)
                                        .child((ix + 1).to_string()),
                                )
                                .child(
                                    div().flex_1().child(
                                        Input::new(&row.input)
                                            .small()
                                            .aria_label(saved::rename_field_name(&name)),
                                    ),
                                )
                                .child(
                                    Button::new(("settings-saved-up", ix))
                                        .small()
                                        .ghost()
                                        .icon(IconName::ArrowUp)
                                        .accessibility_label(saved::move_up_name(&name))
                                        .tooltip(saved::move_up_name(&name))
                                        .disabled(ix == 0)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_saved_filter(ix, true, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("settings-saved-down", ix))
                                        .small()
                                        .ghost()
                                        .icon(IconName::ArrowDown)
                                        .accessibility_label(saved::move_down_name(&name))
                                        .tooltip(saved::move_down_name(&name))
                                        .disabled(ix == last)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_saved_filter(ix, false, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("settings-saved-remove", ix))
                                        .small()
                                        .ghost()
                                        .label(saved::REMOVE)
                                        .accessibility_label(saved::remove_name(&name))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_saved_filter(ix, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .pl(px(22.))
                                .text_size(type_size::CAPTION)
                                .text_color(muted)
                                .font_family(theme.mono_font_family.clone())
                                .child(row.filter.query.clone()),
                        ),
                ),
            );
        }
        if self.error_field == Some(SAVED_FILTERS_SECTION) {
            if let Some(error) = self.error.clone() {
                section = section.child(
                    div()
                        .id("settings-saved-filters-error")
                        .text_size(type_size::SMALL)
                        .text_color(theme.danger)
                        .child(error),
                );
            }
        }
        self.anchored(SAVED_FILTERS_SECTION, section)
    }
}

#[cfg(all(test, feature = "shots"))]
impl SettingsView {
    /// The draft's rows: name as typed and query.
    pub(crate) fn shots_saved_filters(&self, cx: &App) -> Vec<(String, String)> {
        self.saved_filters
            .iter()
            .map(|row| {
                (
                    row.input.read(cx).value().to_string(),
                    row.filter.query.clone(),
                )
            })
            .collect()
    }

    /// Type a name into row `ix`.
    pub(crate) fn shots_rename_saved(
        &mut self,
        ix: usize,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.saved_filters.get(ix) {
            row.input
                .update(cx, |input, cx| input.set_value(name.to_owned(), window, cx));
        }
        cx.notify();
    }

    /// Move or remove row `ix`, as its buttons do.
    pub(crate) fn shots_move_saved(&mut self, ix: usize, up: bool, cx: &mut Context<Self>) {
        self.move_saved_filter(ix, up, cx);
    }

    pub(crate) fn shots_remove_saved(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.remove_saved_filter(ix, cx);
    }

    /// Save, as the dialog's button does.
    pub(crate) fn shots_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    /// The error under the list, if any.
    pub(crate) fn shots_saved_filters_error(&self) -> Option<String> {
        (self.error_field == Some(SAVED_FILTERS_SECTION))
            .then(|| self.error.clone())
            .flatten()
    }
}
