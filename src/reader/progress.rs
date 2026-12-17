//! One review progress indicator beside Files and Threads, whether in the
//! rail, the picker, or the row that opens it.

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, rems, App, Div, FontWeight, Hsla, InteractiveElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
};
use gpui_component::{h_flex, ActiveTheme, Icon, Sizable};
use prmarmot_core::reader::{copy, progress::Progress};

use super::{tree_rail::VIEWED_ICON, RAIL_WIDTH};
use crate::design::{hex, over_surface, passing_ink};

const TRACK: f32 = 44.;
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

/// The track may be empty or nearly full, but only a check means done.
fn fill_width(fraction: f32) -> f32 {
    if fraction == 0. {
        0.
    } else {
        (TRACK * fraction).clamp(2., TRACK - 2.)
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

pub(super) enum Row {
    Rail,
    Picker,
    Launcher { files: bool },
}

fn room(row: Row, window: &Window) -> f32 {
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
    width - left - files - button(copy::THREADS) - 8. - 8.
}

pub(super) fn top(progress: Progress, row: Row, window: &Window, cx: &App) -> Option<Div> {
    if progress.total == 0 {
        return None;
    }
    let theme = cx.theme();
    let done = progress.all_viewed();
    // A long partial count can wrap. Never drop its loaded qualifier or
    // the completion sentence just because the rail is short of room.
    let (text, weight) = if done {
        (progress.viewed_text(), FontWeight::SEMIBOLD)
    } else if progress.complete() {
        (progress.short_text(), FontWeight::MEDIUM)
    } else {
        (progress.viewed_text(), FontWeight::NORMAL)
    };
    let track = progress.fraction().filter(|_| {
        !done && measure(window, &text, 0.75, weight) + TRACK + GAP <= room(row, window)
    });
    let fg = theme.foreground;
    let bg = hex(theme.background);
    let label = if done || !progress.complete() {
        theme.muted_foreground
    } else {
        fg
    };
    let mut row = h_flex()
        .id("reader-progress-bar")
        .role(gpui::Role::ProgressIndicator)
        .aria_label(copy::REVIEW_PROGRESS)
        .aria_value(progress.viewed_text())
        .when(progress.complete(), |group| {
            group
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(progress.total as f64)
                .aria_numeric_value(progress.viewed.min(progress.total) as f64)
        })
        .relative()
        .min_w_0()
        .text_xs()
        .font_weight(weight)
        .whitespace_normal()
        .text_right()
        .text_color(ink(label, fg, bg, 4.5))
        .gap(px(GAP));
    if done {
        crate::app::shots_drawn("progress-top-check");
        row = row.child(
            Icon::empty()
                .path(VIEWED_ICON)
                .with_size(px(CHECK))
                .text_color(ink(theme.success, fg, bg, 3.)),
        );
    } else if let Some(fraction) = track {
        crate::app::shots_drawn("progress-top-track");
        let surface = over_surface(theme.border, theme.background);
        row = row.child(
            div()
                .flex_none()
                .w(px(TRACK))
                .h(px(5.))
                .rounded(px(2.5))
                .bg(theme.border)
                .child(
                    div()
                        .h_full()
                        .w(px(fill_width(fraction)))
                        .rounded(px(2.5))
                        .bg(ink(theme.primary, fg, surface, 3.)),
                ),
        );
    }
    Some(
        div().flex_1().min_w_0().flex().justify_end().child(
            row.child(gpui::Text::new_inaccessible(text.into()))
                .children(crate::app::shots_probe("reader-top-count")),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_track_never_rounds_up_to_full_or_down_to_empty() {
        assert_eq!(fill_width(0.), 0.);
        assert_eq!(fill_width(1. / 1000.), 2.);
        assert_eq!(fill_width(0.5), TRACK / 2.);
        assert_eq!(fill_width(999. / 1000.), TRACK - 2.);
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
