//! The same file coverage beside the navigation tabs and in the footer.
//! Only the footer owns an accessibility value, even when a notice takes
//! the space normally occupied by its count.

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, rems, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
};
use gpui_component::{h_flex, ActiveTheme, Icon, Sizable};
use prmarmot_core::reader::{copy, progress::Progress};

use super::{more::FooterFit, tree_rail::VIEWED_ICON, RAIL_WIDTH};
use crate::design::{hex, over_surface, passing_ink};

const TOP_TRACK: f32 = 44.;
const FOOTER_TRACK: f32 = 84.;
const CHECK: f32 = 16.;
const GAP: f32 = 6.;

pub(super) fn measure(window: &Window, text: &str, size: f32, weight: FontWeight) -> f32 {
    let mut style = window.text_style();
    style.font_weight = weight;
    let size = rems(size).to_pixels(window.rem_size());
    window
        .text_system()
        .layout_line(text, size, &[style.to_run(text.len())], None)
        .width
        .into()
}

#[derive(Clone, Copy)]
pub(super) enum Position {
    Top,
    Footer,
}

impl Position {
    pub(super) fn weight(self, progress: Progress) -> FontWeight {
        if progress.all_viewed() {
            FontWeight::SEMIBOLD
        } else if matches!(self, Self::Top) && progress.complete() {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        }
    }
}

pub(super) fn footer_mark_width(progress: Progress) -> f32 {
    if progress.all_viewed() {
        CHECK + GAP
    } else if progress.fraction().is_some() {
        FOOTER_TRACK + 8.
    } else {
        0.
    }
}

/// The track may be empty or nearly full, but only a check means done.
fn fill_width(width: f32, fraction: f32) -> f32 {
    if fraction == 0. {
        0.
    } else {
        (width * fraction).clamp(2., width - 2.)
    }
}

fn ink(color: Hsla, foreground: Hsla, surface: u32, minimum: f64) -> Hsla {
    let given = hex(color);
    let shown = prmarmot_local::themes::blend(given, surface, f64::from(color.a));
    if prmarmot_local::themes::contrast_ratio(shown, surface) >= minimum {
        color
    } else {
        gpui::rgb(passing_ink(shown, hex(foreground), &[surface; 3])).into()
    }
}

fn signal(progress: Progress, text: String, position: Position, mark: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let done = progress.all_viewed();
    let top = matches!(position, Position::Top);
    let track = if top { TOP_TRACK } else { FOOTER_TRACK };
    let fg = theme.foreground;
    let bg = hex(theme.background);
    let label = if done || !progress.complete() {
        theme.muted_foreground
    } else {
        fg
    };
    let mut row = h_flex()
        .flex_none()
        .text_xs()
        .font_weight(position.weight(progress))
        .whitespace_nowrap()
        .text_color(ink(label, fg, bg, 4.5))
        .gap(px(if top || done { GAP } else { 8. }));
    if mark && done {
        crate::app::shots_drawn(if top {
            "progress-top-check"
        } else {
            "progress-footer-check"
        });
        row = row.child(
            Icon::empty()
                .path(VIEWED_ICON)
                .with_size(px(CHECK))
                .text_color(ink(theme.success, fg, bg, 3.)),
        );
    } else if let Some(fraction) = progress.fraction().filter(|_| mark) {
        crate::app::shots_drawn(if top {
            "progress-top-track"
        } else {
            "progress-footer-track"
        });
        let surface = over_surface(theme.border, theme.background);
        row = row.child(
            div()
                .flex_none()
                .w(px(track))
                .h(px(5.))
                .rounded(px(2.5))
                .bg(theme.border)
                .child(
                    div()
                        .h_full()
                        .w(px(fill_width(track, fraction)))
                        .rounded(px(2.5))
                        .bg(ink(theme.primary, fg, surface, 3.)),
                ),
        );
    }
    row.child(gpui::Text::new_inaccessible(text.into()))
}

pub(super) enum Row {
    Rail,
    Picker,
    Launcher { files: bool },
}

pub(super) fn top(progress: Progress, row: Row, window: &Window, cx: &App) -> Option<Div> {
    if progress.total == 0 {
        return None;
    }
    // The rail has a one-point right border. The launcher uses small
    // buttons instead of xsmall, and omits Files on a one-file comparison.
    let width = match row {
        Row::Rail => RAIL_WIDTH - 1.,
        _ => window.viewport_size().width.into(),
    };
    let (size, pad, left) = match row {
        Row::Launcher { .. } => (0.875, 18., 12.),
        _ => (0.75, 10., 8.),
    };
    let button = |label| measure(window, label, size, FontWeight::NORMAL) + pad;
    let files = if matches!(row, Row::Launcher { files: false }) {
        0.
    } else {
        button(copy::FILES) + 4.
    };
    let room = width - left - files - button(copy::THREADS) - 8. - 8.;
    let done = progress.all_viewed();
    let weight = Position::Top.weight(progress);
    let measure = |text: &str| measure(window, text, 0.75, weight);
    let mut text = progress.short_text();
    if done {
        let full = progress.viewed_text();
        if measure(&full) + CHECK + GAP <= room {
            text = full;
        }
    }
    let spare = room - measure(&text);
    if spare < if done { CHECK + GAP } else { 0. } {
        return None;
    }
    Some(
        div().flex_1().flex().justify_end().child(
            signal(
                progress,
                text,
                Position::Top,
                done || spare >= TOP_TRACK + GAP,
                cx,
            )
            .relative()
            .children(crate::app::shots_probe("reader-top-count")),
        ),
    )
}

pub(super) fn footer(progress: Progress, fit: FooterFit, cx: &App) -> Option<impl IntoElement> {
    if progress.total == 0 {
        return None;
    }
    let full = progress.viewed_text();
    let mut group = div()
        .id("reader-progress-bar")
        .role(gpui::Role::ProgressIndicator)
        .aria_label(copy::REVIEW_PROGRESS)
        .aria_value(full)
        .when(progress.complete(), |group| {
            group
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(progress.total as f64)
                .aria_numeric_value(progress.viewed.min(progress.total) as f64)
        });
    if let Some(text) = super::more::footer_progress(&progress, fit) {
        group = group
            .relative()
            .flex_none()
            .ml_2()
            .child(signal(progress, text, Position::Footer, fit.bar, cx))
            .children(crate::app::shots_probe("reader-footer-count"));
    } else {
        group = group.absolute().size(px(1.));
    }
    Some(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_file_replaces_the_track_even_when_a_fraction_would_round_up() {
        let mut p = Progress {
            total: 1000,
            listed: 1000,
            ..Default::default()
        };
        for width in [TOP_TRACK, FOOTER_TRACK] {
            assert_eq!(fill_width(width, 0.), 0.);
            assert_eq!(fill_width(width, 1. / 1000.), 2.);
            assert_eq!(fill_width(width, 999. / 1000.), width - 2.);
        }
        assert_eq!(fill_width(FOOTER_TRACK, 2. / 6.), 28.);
        assert_eq!(footer_mark_width(p), 92.);
        p.viewed = 1000;
        assert_eq!(footer_mark_width(p), 22.);
        p.total += 1;
        assert_eq!(footer_mark_width(p), 0.);
        assert_eq!(footer_mark_width(Progress::default()), 0.);
    }

    #[test]
    fn a_faint_custom_accent_is_legible_on_its_track_or_surface() {
        for (surface, fg) in [(0xffffff, 0x222222), (0x222222, 0xffffff)] {
            for minimum in [3., 4.5] {
                let corrected = ink(
                    gpui::rgb(surface).into(),
                    gpui::rgb(fg).into(),
                    surface,
                    minimum,
                );
                assert!(prmarmot_local::themes::contrast_ratio(hex(corrected), surface) >= minimum);
            }
        }
    }
}
