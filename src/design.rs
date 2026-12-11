//! PR Marmot's visual language — Guise/Mantine-inspired token overrides on top
//! of gpui-component's shadcn defaults, plus the layout constants the views
//! share. Spec: `.claude/research/2026-07-24-visual-design.md`.
//!
//! The colours come in three built-in sets ([`CLASSIC`], [`STUDIO`],
//! [`MINERAL`]), each a light and a dark [`Palette`], or from a theme file
//! the person dropped into the themes folder. [`apply_palette`] must run
//! after every mode change (`ThemePref::apply` does), because
//! `Theme::change` / `sync_system_appearance` reset `theme.colors` to the
//! built-in palette; [`apply_geometry`] then re-asserts the type size and
//! radii, which no colour theme may change.

use std::time::Duration;

use gpui::{px, App, Hsla};
use gpui_component::theme::Theme;
use prmarmot_local::config::{Colors, Skin};

/// Table row height in px — matches gpui-component `Size::Small`
/// (`Table::small()`), the Finder-like density the spec targets.
/// Documentation of what `.small()` provides, not consumed directly.
#[allow(dead_code)]
pub const ROW_HEIGHT: f32 = 30.0;
/// Horizontal cell padding in px at `Size::Small`, each side (vertical is
/// 3 px): what `.small()` provides, which the table subtracts when eliding.
pub const CELL_PAD_X: f32 = 6.0;
/// Header bar horizontal padding in px (`.px_4()`). Vertical is owned by
/// `TitleBar` (fixed 34 px row) since the header moved into the titlebar.
pub const HEADER_PAD_X: f32 = 16.0;
/// Keyboard-hint footer vertical padding in px (horizontal = HEADER_PAD_X).
pub const FOOTER_PAD_Y: f32 = 6.0;
/// Label-chip height in px (11 px medium text inside).
pub const CHIP_HEIGHT: f32 = 18.0;
/// Label-chip horizontal padding in px.
pub const CHIP_PAD_X: f32 = 6.0;
/// Label-chip corner radius in px (Guise `radius.sm`).
pub const CHIP_RADIUS: f32 = 4.0;
/// Diameter in px of the status dot that replaces emoji glyphs.
pub const STATUS_DOT: f32 = 7.0;
/// Table cell text size in px (native macOS table size; base UI text is 14).
pub const TABLE_TEXT_PX: f32 = 13.0;

/// The type scale: every text size a view sets is one of these, so the
/// scale changes in one place.
pub mod type_size {
    use gpui::{px, Pixels};

    /// Chips, keycaps and other small labels.
    pub const CAPTION: Pixels = px(11.);
    /// Secondary lines: the footer, column heads, hints, field labels.
    pub const SMALL: Pixels = px(12.);
    /// Body text, the table's own size ([`super::TABLE_TEXT_PX`]).
    pub const BODY: Pixels = px(super::TABLE_TEXT_PX);
    /// A screen's title.
    pub const TITLE: Pixels = px(18.);
    /// The app's name at the top of Settings.
    pub const DISPLAY: Pixels = px(20.);
    /// The sign-in code, read off the screen and typed on GitHub.
    pub const CODE: Pixels = px(24.);
}

/// `0xRRGGBB` -> opaque theme color.
fn c(hex: u32) -> Hsla {
    gpui::rgb(hex).into()
}

/// Tabular figures (`tnum`): every digit the same width, so a count or a
/// "synced 3m ago" that changes doesn't nudge the text beside it.
pub fn tabular_numbers() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".to_owned(), 1)]))
}

/// `0xRRGGBB` + alpha (0.0–1.0) -> translucent theme color.
fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut color = c(hex);
    color.a = alpha;
    color
}

/// A translucent token: `0xRRGGBB` drawn at `alpha` over whatever is under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tint {
    pub hex: u32,
    pub alpha: f32,
}

const fn t(hex: u32, alpha: f32) -> Tint {
    Tint { hex, alpha }
}

impl Tint {
    fn hsla(self) -> Hsla {
        ca(self.hex, self.alpha)
    }

    /// The opaque colour it is drawn as over `surface` — what a contrast
    /// check measures against.
    #[cfg(test)]
    fn over(self, surface: u32) -> u32 {
        prmarmot_local::themes::blend(self.hex, surface, f64::from(self.alpha))
    }
}

/// Every token of one appearance mode that a colour theme varies, as
/// `0xRRGGBB` (or a [`Tint`]), so a test can hold every text colour against
/// every surface it is drawn on (`contrast` below). The text and surface
/// tokens come first; the state tokens after them were hard-coded per mode
/// before the Studio and Mineral sets existed.
pub(crate) struct Palette {
    pub background: u32,
    pub foreground: u32,
    pub muted: u32,
    pub muted_foreground: u32,
    pub secondary: u32,
    pub secondary_foreground: u32,
    pub accent: u32,
    pub accent_foreground: u32,
    pub title_bar: u32,
    pub tab_bar_segmented: u32,
    pub tab_foreground: u32,
    pub tab_active: u32,
    pub tab_active_foreground: u32,
    pub primary: u32,
    pub primary_hover: u32,
    pub primary_active: u32,
    pub primary_foreground: u32,
    pub link: u32,
    pub danger: u32,
    pub warning: u32,
    pub success: u32,
    pub table_even: u32,
    pub table_head: u32,
    pub table_head_foreground: u32,
    pub table_hover: u32,
    pub popover: u32,
    pub popover_foreground: u32,
    // State tokens.
    pub border: u32,
    pub input: u32,
    pub secondary_hover: u32,
    pub secondary_active: u32,
    pub link_hover: u32,
    pub link_active: u32,
    pub ring: u32,
    pub caret: u32,
    pub selection: Tint,
    pub table_active: Tint,
    pub table_active_border: Tint,
    pub table_row_border: Tint,
    pub list_active: Tint,
    pub danger_hover: u32,
    pub danger_active: u32,
    pub danger_foreground: u32,
    pub warning_hover: u32,
    pub warning_active: u32,
    pub warning_foreground: u32,
    pub success_hover: u32,
    pub success_active: u32,
    pub success_foreground: u32,
    pub scrollbar: Tint,
    pub scrollbar_thumb: Tint,
    pub scrollbar_thumb_hover: u32,
}

/// A light and a dark palette under one name.
pub(crate) struct ColorSet {
    pub light: &'static Palette,
    pub dark: &'static Palette,
}

impl ColorSet {
    pub fn palette(&self, dark: bool) -> &'static Palette {
        if dark {
            self.dark
        } else {
            self.light
        }
    }
}

/// Classic: Mantine dark ramp, open-color blue, open-color status hues.
pub(crate) const DARK: Palette = Palette {
    background: 0x1A1B1E,
    foreground: 0xC1C2C5,
    muted: 0x25262B,
    muted_foreground: 0x909296,
    secondary: 0x25262B,
    secondary_foreground: 0xC1C2C5,
    accent: 0x25262B,
    accent_foreground: 0x74C0FC,
    title_bar: 0x141517,
    tab_bar_segmented: 0x25262B,
    tab_foreground: 0x909296,
    tab_active: 0x1A1B1E,
    tab_active_foreground: 0xC1C2C5,
    primary: 0x1971C2,
    primary_hover: 0x1864AB,
    primary_active: 0x1864AB,
    primary_foreground: 0xFFFFFF,
    link: 0x4DABF7,
    danger: 0xFF6B6B,
    warning: 0xFAB005,
    success: 0x40C057,
    table_even: 0x1E1F23,
    table_head: 0x141517,
    table_head_foreground: 0x909296,
    table_hover: 0x25262B,
    popover: 0x25262B,
    popover_foreground: 0xC1C2C5,
    border: 0x2C2E33,
    input: 0x2C2E33,
    secondary_hover: 0x2C2E33,
    secondary_active: 0x373A40,
    link_hover: 0x74C0FC,
    link_active: 0x339AF0,
    ring: 0x4DABF7,
    caret: 0xC1C2C5,
    selection: t(0x228BE6, 0.35),
    table_active: t(0x228BE6, 0.26),
    table_active_border: t(0x228BE6, 0.60),
    table_row_border: t(0xFFFFFF, 0.04),
    list_active: t(0x228BE6, 0.18),
    // Status hues — open-color red.5 / yellow.6 / green.6.
    danger_hover: 0xFF8787,
    danger_active: 0xFA5252,
    danger_foreground: 0x1A1B1E,
    warning_hover: 0xFCC419,
    warning_active: 0xF59F00,
    warning_foreground: 0x1A1B1E,
    success_hover: 0x51CF66,
    success_active: 0x37B24D,
    success_foreground: 0x1A1B1E,
    // Translucent mac scrollbars.
    scrollbar: t(0x000000, 0.0),
    scrollbar_thumb: t(0x5C5F66, 0.7),
    scrollbar_thumb_hover: 0x5C5F66,
};

/// Classic: open-color gray ramp on white; status hues from Primer where open-color has no AA step. Grays and the blue fill sit one step darker than the ramp's text defaults so they also pass on the zebra, hover, chip and header surfaces (2026-10-02 contrast test).
pub(crate) const LIGHT: Palette = Palette {
    background: 0xFFFFFF,
    foreground: 0x212529,
    muted: 0xF1F3F5,
    // gray.6 #868e96 fails AA on white (3.3:1); this midpoint passes.
    muted_foreground: 0x626A72,
    secondary: 0xF1F3F5,
    secondary_foreground: 0x495057,
    accent: 0xF1F3F5,
    accent_foreground: 0x1971C2,
    title_bar: 0xF8F9FA,
    tab_bar_segmented: 0xE9ECEF,
    tab_foreground: 0x626A72,
    tab_active: 0xFFFFFF,
    tab_active_foreground: 0x212529,
    // Accent: blue.7 for fills, blue.8 for text (blue.7 is 4.2:1 — fails).
    primary: 0x1971C2,
    primary_hover: 0x1864AB,
    primary_active: 0x1864AB,
    primary_foreground: 0xFFFFFF,
    link: 0x1971C2,
    // Status: red.9; warning/success borrow Primer's AA-on-white values
    // because open-color's yellow/green ramps have no AA step on white.
    danger: 0xC92A2A,
    warning: 0x8F5F00,
    success: 0x1A7F37,
    table_even: 0xF8F9FA,
    table_head: 0xF8F9FA,
    table_head_foreground: 0x626A72,
    table_hover: 0xF1F3F5,
    popover: 0xFFFFFF,
    popover_foreground: 0x212529,
    border: 0xDEE2E6,
    input: 0xCED4DA,
    secondary_hover: 0xE9ECEF,
    secondary_active: 0xDEE2E6,
    link_hover: 0x1864AB,
    link_active: 0x1864AB,
    ring: 0x228BE6,
    caret: 0x212529,
    selection: t(0x228BE6, 0.25),
    table_active: t(0x228BE6, 0.16),
    table_active_border: t(0x228BE6, 0.50),
    table_row_border: t(0x000000, 0.05),
    list_active: t(0x228BE6, 0.10),
    danger_hover: 0xE03131,
    danger_active: 0xB02525,
    danger_foreground: 0xFFFFFF,
    warning_hover: 0xB08000,
    warning_active: 0x7D5400,
    warning_foreground: 0xFFFFFF,
    success_hover: 0x2F9E44,
    success_active: 0x166B2E,
    success_foreground: 0xFFFFFF,
    scrollbar: t(0xFFFFFF, 0.0),
    scrollbar_thumb: t(0xADB5BD, 0.9),
    scrollbar_thumb_hover: 0x868E96,
};

/// Studio: cool, layered native utility (`.claude/research/skins/2026-10-20-amp-skin-directions.md`).
pub(crate) const STUDIO_LIGHT: Palette = Palette {
    background: 0xFFFFFF,
    foreground: 0x202733,
    muted: 0xF0F3F7,
    muted_foreground: 0x566170,
    secondary: 0xEDF1F6,
    secondary_foreground: 0x384455,
    accent: 0xEAF1FA,
    accent_foreground: 0x175FC0,
    title_bar: 0xEDF0F4,
    tab_bar_segmented: 0xE2E7EE,
    tab_foreground: 0x4E5B6C,
    tab_active: 0xFFFFFF,
    tab_active_foreground: 0x202733,
    primary: 0x175FC0,
    primary_hover: 0x124F9F,
    primary_active: 0x103F80,
    primary_foreground: 0xFFFFFF,
    link: 0x175FC0,
    danger: 0xB42332,
    warning: 0x825500,
    success: 0x14683D,
    table_even: 0xF9FAFC,
    table_head: 0xF0F3F7,
    table_head_foreground: 0x566170,
    table_hover: 0xEEF3FA,
    popover: 0xFFFFFF,
    popover_foreground: 0x202733,
    border: 0xD5DBE3,
    input: 0x768393,
    secondary_hover: 0xE5EBF3,
    secondary_active: 0xDCE4EF,
    link_hover: 0x124F9F,
    link_active: 0x124F9F,
    ring: 0x175FC0,
    caret: 0x202733,
    selection: t(0x175FC0, 0.25),
    table_active: t(0xE5EEFA, 1.0),
    table_active_border: t(0x175FC0, 1.0),
    table_row_border: t(0x202733, 0.06),
    list_active: t(0xE5EEFA, 1.0),
    danger_hover: 0xB42332,
    danger_active: 0xB42332,
    danger_foreground: 0xFFFFFF,
    warning_hover: 0x825500,
    warning_active: 0x825500,
    warning_foreground: 0xFFFFFF,
    success_hover: 0x14683D,
    success_active: 0x14683D,
    success_foreground: 0xFFFFFF,
    scrollbar: t(0xFFFFFF, 0.0),
    scrollbar_thumb: t(0x566170, 0.6),
    scrollbar_thumb_hover: 0x566170,
};

pub(crate) const STUDIO_DARK: Palette = Palette {
    background: 0x1E242D,
    foreground: 0xE5EBF3,
    muted: 0x293441,
    muted_foreground: 0xAFBAC8,
    secondary: 0x2A3441,
    secondary_foreground: 0xD4DEE9,
    accent: 0x283C53,
    accent_foreground: 0x99C5FF,
    title_bar: 0x171B22,
    tab_bar_segmented: 0x242D38,
    tab_foreground: 0xB2BDCA,
    tab_active: 0x364454,
    tab_active_foreground: 0xEDF1F7,
    primary: 0x1F62AF,
    primary_hover: 0x195497,
    primary_active: 0x15467F,
    primary_foreground: 0xFFFFFF,
    link: 0x83B7FF,
    danger: 0xFF929B,
    warning: 0xE9BF70,
    success: 0x75C99A,
    table_even: 0x202731,
    table_head: 0x252D38,
    table_head_foreground: 0xAFBAC8,
    table_hover: 0x293441,
    popover: 0x2B3542,
    popover_foreground: 0xE5EBF3,
    border: 0x46515F,
    input: 0x8593A4,
    secondary_hover: 0x323E4D,
    secondary_active: 0x394758,
    link_hover: 0xA6CDFF,
    link_active: 0xA6CDFF,
    ring: 0x83B7FF,
    caret: 0xE5EBF3,
    selection: t(0x83B7FF, 0.35),
    table_active: t(0x2D4055, 1.0),
    table_active_border: t(0x83B7FF, 1.0),
    table_row_border: t(0xE5EBF3, 0.06),
    list_active: t(0x2D4055, 1.0),
    danger_hover: 0xFF929B,
    danger_active: 0xFF929B,
    danger_foreground: 0x1E242D,
    warning_hover: 0xE9BF70,
    warning_active: 0xE9BF70,
    warning_foreground: 0x1E242D,
    success_hover: 0x75C99A,
    success_active: 0x75C99A,
    success_foreground: 0x1E242D,
    scrollbar: t(0x000000, 0.0),
    scrollbar_thumb: t(0xAFBAC8, 0.6),
    scrollbar_thumb_hover: 0xAFBAC8,
};

/// Mineral: warm stone and paper, petrol-blue accents (same study).
pub(crate) const MINERAL_LIGHT: Palette = Palette {
    background: 0xFFFDF8,
    foreground: 0x292720,
    muted: 0xF2EEE5,
    muted_foreground: 0x5B564C,
    secondary: 0xECE7DD,
    secondary_foreground: 0x474238,
    accent: 0xE8EFF0,
    accent_foreground: 0x245C73,
    title_bar: 0xEAE6DE,
    tab_bar_segmented: 0xDDD8CD,
    tab_foreground: 0x544E43,
    tab_active: 0xFFFDF8,
    tab_active_foreground: 0x292720,
    primary: 0x245C73,
    primary_hover: 0x1E4D61,
    primary_active: 0x183D4D,
    primary_foreground: 0xFFFFFF,
    link: 0x245C73,
    danger: 0xAC2934,
    warning: 0x7C5200,
    success: 0x256542,
    table_even: 0xFAF7F0,
    table_head: 0xF2EEE5,
    table_head_foreground: 0x5B564C,
    table_hover: 0xF1ECE2,
    popover: 0xFFFDF8,
    popover_foreground: 0x292720,
    border: 0xD2CBBE,
    input: 0x81796B,
    secondary_hover: 0xE5DFD4,
    secondary_active: 0xDCD5C8,
    link_hover: 0x1E4D61,
    link_active: 0x1E4D61,
    ring: 0x245C73,
    caret: 0x292720,
    selection: t(0x245C73, 0.25),
    table_active: t(0xE4ECEC, 1.0),
    table_active_border: t(0x245C73, 1.0),
    table_row_border: t(0x292720, 0.06),
    list_active: t(0xE4ECEC, 1.0),
    danger_hover: 0xAC2934,
    danger_active: 0xAC2934,
    danger_foreground: 0xFFFFFF,
    warning_hover: 0x7C5200,
    warning_active: 0x7C5200,
    warning_foreground: 0xFFFFFF,
    success_hover: 0x256542,
    success_active: 0x256542,
    success_foreground: 0xFFFFFF,
    scrollbar: t(0xFFFFFF, 0.0),
    scrollbar_thumb: t(0x5B564C, 0.6),
    scrollbar_thumb_hover: 0x5B564C,
};

pub(crate) const MINERAL_DARK: Palette = Palette {
    background: 0x25241F,
    foreground: 0xEEEAE1,
    muted: 0x34322C,
    muted_foreground: 0xC0BAAD,
    secondary: 0x34322C,
    secondary_foreground: 0xE0D9CD,
    accent: 0x2B3A3E,
    accent_foreground: 0xA7D5E4,
    title_bar: 0x1B1C19,
    tab_bar_segmented: 0x302E28,
    tab_foreground: 0xC0BAAD,
    tab_active: 0x444137,
    tab_active_foreground: 0xFFF9ED,
    primary: 0x2D6377,
    primary_hover: 0x255467,
    primary_active: 0x1D4555,
    primary_foreground: 0xFFFFFF,
    link: 0xA7D5E4,
    danger: 0xF5A09F,
    warning: 0xE2C07C,
    success: 0xA2CCA9,
    table_even: 0x292821,
    table_head: 0x302E27,
    table_head_foreground: 0xC0BAAD,
    table_hover: 0x37352D,
    popover: 0x39362E,
    popover_foreground: 0xEEEAE1,
    border: 0x575247,
    input: 0x9C9483,
    secondary_hover: 0x3D3A32,
    secondary_active: 0x454137,
    link_hover: 0xC0E3EE,
    link_active: 0xC0E3EE,
    ring: 0xA7D5E4,
    caret: 0xEEEAE1,
    selection: t(0xA7D5E4, 0.35),
    table_active: t(0x344346, 1.0),
    table_active_border: t(0xA7D5E4, 1.0),
    table_row_border: t(0xEEEAE1, 0.06),
    list_active: t(0x344346, 1.0),
    danger_hover: 0xF5A09F,
    danger_active: 0xF5A09F,
    danger_foreground: 0x25241F,
    warning_hover: 0xE2C07C,
    warning_active: 0xE2C07C,
    warning_foreground: 0x25241F,
    success_hover: 0xA2CCA9,
    success_active: 0xA2CCA9,
    success_foreground: 0x25241F,
    scrollbar: t(0x000000, 0.0),
    scrollbar_thumb: t(0xC0BAAD, 0.6),
    scrollbar_thumb_hover: 0xC0BAAD,
};

pub(crate) const CLASSIC: ColorSet = ColorSet {
    light: &LIGHT,
    dark: &DARK,
};
pub(crate) const STUDIO: ColorSet = ColorSet {
    light: &STUDIO_LIGHT,
    dark: &STUDIO_DARK,
};
pub(crate) const MINERAL: ColorSet = ColorSet {
    light: &MINERAL_LIGHT,
    dark: &MINERAL_DARK,
};

/// The built-in colour set a `colors` choice names; `None` for a user theme.
pub(crate) fn built_in(colors: &Colors) -> Option<&'static ColorSet> {
    match colors {
        Colors::Classic => Some(&CLASSIC),
        Colors::Studio => Some(&STUDIO),
        Colors::Mineral => Some(&MINERAL),
        Colors::Custom(_) => None,
    }
}

/// Every built-in palette with its name, for the contrast tests.
#[cfg(test)]
pub(crate) const BUILT_IN: [(&str, &ColorSet); 3] = [
    ("classic", &CLASSIC),
    ("studio", &STUDIO),
    ("mineral", &MINERAL),
];

/// The border of the reader's way out (Back to board), as a palette token.
/// The kit's default button border is `input`, which on Classic is 1.27:1
/// (dark) and 1.49:1 (light) against the toolbar: too faint to read as a
/// control. This one reaches 3:1 (WCAG 1.4.11) in every built-in palette;
/// the toolbar is the reader's own background, which Glacier leaves opaque;
/// the reader draws it from here, so the contrast test reads the same
/// colour (N8).
pub(crate) fn way_out_border(t: &gpui_component::theme::ThemeColor) -> Hsla {
    t.muted_foreground
}

/// Overwrite the active colours with one palette's tokens. Status hues are
/// tuned as *text* colors (they render as dots + short text, never filled
/// slabs); every text token meets WCAG AA (4.5:1) on the surfaces the test
/// below pairs it with. Two exceptions are kept and stated, not hidden:
/// Classic's selection tint (the test lists its ratios), and the reader's
/// selected diff lines, where the kit draws the sign and the code over the
/// global selection fill with no local ink (hub 1246 #7).
pub(crate) fn apply_palette(cx: &mut App, p: &Palette) {
    paint(&mut Theme::global_mut(cx).colors, p);
}

/// One palette's tokens into theme colours: what [`apply_palette`] does,
/// without the global, so tests read the colours the app draws.
pub(crate) fn paint(t: &mut gpui_component::theme::ThemeColor, p: &Palette) {
    // Surfaces & text.
    t.background = c(p.background);
    t.foreground = c(p.foreground);
    t.border = c(p.border);
    t.input = c(p.input);
    t.muted = c(p.muted);
    t.muted_foreground = c(p.muted_foreground);
    t.secondary = c(p.secondary);
    t.secondary_hover = c(p.secondary_hover);
    t.secondary_active = c(p.secondary_active);
    t.secondary_foreground = c(p.secondary_foreground);
    t.accent = c(p.accent);
    t.accent_foreground = c(p.accent_foreground); // issue-id tag: link-adjacent

    // Chrome sits one step away from content (Zed/macOS idiom).
    t.title_bar = c(p.title_bar);
    t.title_bar_border = c(p.border);
    // Primary board-scope control: muted track, body-colored selected
    // segment, and a clear text hierarchy in both appearance modes.
    t.tab_bar_segmented = c(p.tab_bar_segmented);
    t.tab_foreground = c(p.tab_foreground);
    t.tab_active = c(p.tab_active);
    t.tab_active_foreground = c(p.tab_active_foreground);

    // The one accent.
    t.primary = c(p.primary);
    t.primary_hover = c(p.primary_hover);
    t.primary_active = c(p.primary_active);
    t.primary_foreground = c(p.primary_foreground);
    t.link = c(p.link);
    t.link_hover = c(p.link_hover);
    t.link_active = c(p.link_active);
    t.ring = c(p.ring);
    t.caret = c(p.caret);
    t.selection = p.selection.hsla();

    // Status hues.
    t.danger = c(p.danger);
    t.danger_hover = c(p.danger_hover);
    t.danger_active = c(p.danger_active);
    t.danger_foreground = c(p.danger_foreground);
    t.warning = c(p.warning);
    t.warning_hover = c(p.warning_hover);
    t.warning_active = c(p.warning_active);
    t.warning_foreground = c(p.warning_foreground);
    t.success = c(p.success);
    t.success_hover = c(p.success_hover);
    t.success_active = c(p.success_active);
    t.success_foreground = c(p.success_foreground);

    // Table: subtle zebra carries row tracking; hairlines near-invisible.
    t.table = c(p.background);
    t.table_even = c(p.table_even);
    t.table_head = c(p.table_head);
    t.table_head_foreground = c(p.table_head_foreground);
    t.table_hover = c(p.table_hover);
    t.table_active = p.table_active.hsla();
    t.table_active_border = p.table_active_border.hsla();
    t.table_row_border = p.table_row_border.hsla();
    t.list = c(p.background);
    t.list_even = c(p.table_even);
    t.list_head = c(p.table_head);
    t.list_hover = c(p.table_hover);
    t.list_active = p.list_active.hsla();
    t.list_active_border = p.table_active_border.hsla();

    // Tooltips on the raised-surface layer; translucent mac scrollbars.
    t.popover = c(p.popover);
    t.popover_foreground = c(p.popover_foreground);
    t.scrollbar = p.scrollbar.hsla();
    t.scrollbar_thumb = p.scrollbar_thumb.hsla();
    t.scrollbar_thumb_hover = c(p.scrollbar_thumb_hover);
    // A dialog's backdrop: the framework's is a faint 5 % in the light,
    // so a dialog read as a floating panel rather than a modal (critique
    // 2026-10-21). Black over the window, a step deeper in the dark where
    // the surfaces are already close to it.
    t.overlay = gpui::hsla(0., 0., 0., if t.background.l < 0.5 { 0.42 } else { 0.22 });
}

/// The primary buttons (Save, Sign in, …) in the palette's own accent.
/// gpui-component draws them from `button_primary*` tokens that fall back
/// to its neutral-900/50 unless a theme sets them (critique C6). Classic
/// kept the framework's near-black until the 2026-10-21 critique named
/// that the anti-reference; every built-in set takes its blue now.
pub(crate) fn apply_primary_buttons(cx: &mut App, p: &Palette) {
    let t = &mut Theme::global_mut(cx).colors;
    t.button_primary = c(p.primary);
    t.button_primary_hover = c(p.primary_hover);
    t.button_primary_active = c(p.primary_active);
    t.button_primary_foreground = c(p.primary_foreground);
}

/// The geometry every colour theme keeps: 14 px base UI text, small
/// native-feeling radii. Glacier's controls are a little rounder.
pub(crate) fn apply_geometry(cx: &mut App, skin: Skin) {
    let theme = Theme::global_mut(cx);
    theme.font_size = px(14.);
    match skin {
        Skin::Classic => {
            theme.radius = px(4.);
            theme.radius_lg = px(8.);
        }
        Skin::Glacier => {
            theme.radius = px(7.);
            theme.radius_lg = px(12.);
        }
    }
}

/// What the skin changes in the theme itself, after the colours: Glacier's
/// rows are parted by a quiet rule of the text colour rather than the
/// palette's hairline.
pub(crate) fn apply_skin(cx: &mut App, skin: Skin) {
    skin_colors(&mut Theme::global_mut(cx).colors, skin);
}

/// A skin's colour changes, without the global, so tests read the colours
/// the app draws.
pub(crate) fn skin_colors(t: &mut gpui_component::theme::ThemeColor, skin: Skin) {
    if skin == Skin::Glacier {
        let (fg, bg, primary, link) = (t.foreground, t.background, t.primary, t.link);
        let texts = [fg, t.muted_foreground, link, t.danger, t.warning, t.success];
        t.table_row_border = tint(fg, bg, RULE_TINT);
        // The caret row's fill, painted by the table itself, and the edge
        // the rail and outline take. The hover is a breath of the text's
        // own ink, so a coloured hover (Studio's blue) can't pass for the
        // selection, and the selection is the stronger of the two.
        t.table_active = tint(primary, bg, selection_tint(primary, bg, &texts));
        t.table_active_border = link;
        t.table_hover = tint(fg, bg, HOVER_TINT);
        t.list_active = t.table_active;
        t.list_active_border = link;
        t.list_hover = t.table_hover;
        // No zebra, and no band behind the column labels: the sheet's
        // rounded corners clip nothing but the sheet's own colour.
        t.table_even = bg;
        t.table_head = bg;
        t.list_even = bg;
        t.list_head = bg;
    }
}

// Glacier's material recipes: tints of an ink over the sheet, precomposited
// to an opaque colour so a capsule reads the same on a hovered or selected
// row (`.claude/research/skins/2026-10-20-amp-elements-skin.md`, "Colors
// are inputs").
/// A status or count capsule's fill: this much of its tone over the sheet.
pub(crate) const CAPSULE_TINT: f32 = 0.06;
/// A section header's band.
pub(crate) const BAND_TINT: f32 = 0.025;
/// The rule between rows.
pub(crate) const RULE_TINT: f32 = 0.07;
/// The selected row's fill: this much of the primary over the sheet, so it
/// out-ranks the hover (2026-10-21 critique C3: at 0.06 the hover was the
/// stronger of the two) — or as much of that as keeps every text colour at
/// AA on it ([`selection_tint`]): Classic's light link ink is 4.19:1 on the
/// full tint and reads AA only up to 0.07.
pub(crate) const SELECTION_TINT: f32 = 0.13;
/// The least the selection fill may fall back to.
pub(crate) const SELECTION_TINT_MIN: f32 = 0.06;
/// A hovered row: a breath of the text's ink over the sheet, never a colour.
pub(crate) const HOVER_TINT: f32 = 0.04;
/// A label chip's fill and its edge, of the text's ink over the sheet: opaque,
/// so the chip stays visible on a hovered or selected row (critique C5).
pub(crate) const CHIP_TINT: f32 = 0.08;
pub(crate) const CHIP_EDGE_TINT: f32 = 0.20;
/// A control that is on — a quick filter, the current repository, a Settings
/// segment: its fill is the link colour at this over its surface.
pub(crate) const ACTIVE_TINT: f32 = 0.14;
/// The selected view tab in the dark: this much of the text's ink over the
/// track, so the segment reads raised rather than sunk (critique C2); in the
/// light the sheet's white does that on its own.
pub(crate) const TAB_RAISE_TINT: f32 = 0.10;

/// The selection tint for one set of colours: [`SELECTION_TINT`], or the
/// largest hundredth below it on which every one of `texts` keeps WCAG AA
/// (4.5:1), never under [`SELECTION_TINT_MIN`].
pub(crate) fn selection_tint(primary: Hsla, surface: Hsla, texts: &[Hsla]) -> f32 {
    let mut tint_at = SELECTION_TINT;
    while tint_at > SELECTION_TINT_MIN + 1e-6 {
        let fill = hex(tint(primary, surface, tint_at));
        if texts
            .iter()
            .all(|text| prmarmot_local::themes::contrast_ratio(hex(*text), fill) >= 4.5)
        {
            break;
        }
        tint_at = ((tint_at - 0.01) * 100.).round() / 100.;
    }
    tint_at.max(SELECTION_TINT_MIN)
}

/// `ink` at `alpha` over the opaque `surface`, as one opaque colour.
pub(crate) fn tint(ink: Hsla, surface: Hsla, alpha: f32) -> Hsla {
    c(prmarmot_local::themes::blend(
        hex(ink),
        hex(surface),
        f64::from(alpha),
    ))
}

/// The reader's Find fills and the ink drawn on them (hub 1165 B1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FindInks {
    pub match_fill: Hsla,
    pub match_ink: Hsla,
    pub current_fill: Hsla,
    pub current_ink: Hsla,
}

/// Every match: warning at the first of these alphas that keeps its ink at
/// 4.5:1. The current one is stronger.
const FIND_MATCH_ALPHAS: [f32; 4] = [0.28, 0.24, 0.2, 0.16];
const FIND_CURRENT_ALPHAS: [f32; 6] = [0.7, 0.6, 0.5, 0.45, 0.4, 0.35];
/// The diff's changed-row wash (gpui-component 0.13.0 `diff/mod.rs`).
pub(crate) const DIFF_ROW_WASH: f64 = 0.12;

/// Annotations and attributes in light code (hub 1198 #2): a subdued
/// ochre, upright, in place of the kit's #957931.
pub(crate) const ATTRIBUTE_OCHRE: u32 = 0x765A24;

/// The kit's dark comment ink (gpui-component 0.13.0 `default-theme.json`).
pub(crate) const KIT_DARK_COMMENT: u32 = 0x9D9D9D;

/// The rows code is drawn on: the page, an added row, a removed row.
pub(crate) fn code_rows(background: u32, success: u32, danger: u32) -> [u32; 3] {
    use prmarmot_local::themes::blend;
    [
        background,
        blend(success, background, DIFF_ROW_WASH),
        blend(danger, background, DIFF_ROW_WASH),
    ]
}

/// `ink`, moved toward `toward` in steps until it keeps 4.5:1 on every
/// row; `toward` itself if nothing short of it does.
pub(crate) fn readable_ink(ink: u32, toward: u32, rows: &[u32]) -> u32 {
    use prmarmot_local::themes::{blend, contrast_ratio};
    (0..=20)
        .map(|step| blend(toward, ink, f64::from(step) / 20.0))
        .find(|candidate| {
            rows.iter()
                .all(|row| contrast_ratio(*candidate, *row) >= 4.5)
        })
        .unwrap_or(toward)
}

/// Code's comment ink, and the attribute ink where the app sets one, from
/// the look's colours (`[background, foreground, muted, success, danger]`).
pub(crate) fn code_inks(dark: bool, look: [u32; 5]) -> (u32, Option<u32>) {
    let [background, foreground, muted, success, danger] = look;
    let rows = code_rows(background, success, danger);
    if dark {
        (readable_ink(KIT_DARK_COMMENT, foreground, &rows), None)
    } else {
        (
            readable_ink(muted, foreground, &rows),
            Some(readable_ink(ATTRIBUTE_OCHRE, foreground, &rows)),
        )
    }
}

#[cfg(test)]
fn light_syntax_inks(p: &Palette) -> (u32, u32) {
    let look = [
        p.background,
        p.foreground,
        p.muted_foreground,
        p.success,
        p.danger,
    ];
    let (comment, attribute) = code_inks(false, look);
    (comment, attribute.unwrap_or_default())
}

/// An upright syntax style in one ink. The kit's style keeps its fields to
/// itself; its serialised form is public. `None` if a kit no longer reads
/// that form: the kit's own ink stays, and the app still starts (S6);
/// `a_syntax_style_is_upright_in_the_ink_given` fails at the bump instead.
pub(crate) fn syntax_style(ink: u32) -> Option<gpui_component::highlighter::ThemeStyle> {
    style_from(serde_json::json!({
        "color": format!("#{ink:06x}"),
        "font_style": "normal",
    }))
}

fn style_from(value: serde_json::Value) -> Option<gpui_component::highlighter::ThemeStyle> {
    serde_json::from_value(value).ok()
}

/// Whether `ink` at `alpha` reads 4.5:1 on every row, judged as drawn.
pub(crate) fn reads_on_rows(ink: u32, alpha: f64, rows: &[u32; 3]) -> bool {
    use prmarmot_local::themes::{blend, contrast_ratio};
    rows.iter()
        .all(|row| contrast_ratio(blend(ink, *row, alpha), *row) >= 4.5)
}

/// The nearest opaque ink to `ink` on the way to `toward` that reads on
/// every row, in 1 % steps. When even `toward` does not, black or white,
/// whichever reads best (hub 1209 #1: the fallback is checked too).
pub(crate) fn passing_ink(ink: u32, toward: u32, rows: &[u32; 3]) -> u32 {
    use prmarmot_local::themes::{blend, contrast_ratio};
    (0..=100)
        .map(|step| blend(toward, ink, f64::from(step) / 100.0))
        .find(|candidate| reads_on_rows(*candidate, 1.0, rows))
        .unwrap_or_else(|| {
            let worst = |ink: u32| {
                rows.iter()
                    .map(|row| contrast_ratio(ink, *row))
                    .fold(f64::INFINITY, f64::min)
            };
            if worst(0x000000) >= worst(0xFFFFFF) {
                0x000000
            } else {
                0xFFFFFF
            }
        })
}

/// `style` (or none) in a new ink: its font style and weight kept, upright
/// where it names no font style.
fn restyled(
    style: Option<gpui_component::highlighter::ThemeStyle>,
    ink: u32,
) -> Option<gpui_component::highlighter::ThemeStyle> {
    let mut value = style
        .and_then(|style| serde_json::to_value(style).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    value["color"] = serde_json::json!(format!("#{ink:06x}"));
    if value
        .get("font_style")
        .is_none_or(serde_json::Value::is_null)
    {
        value["font_style"] = serde_json::json!("normal");
    }
    style_from(value)
}

/// The comment, doc-comment and attribute styles for a user colour set
/// (hub 1209 #1, Amp 1207); `None` leaves the theme's style for that role
/// as it is.
pub(crate) fn user_syntax(
    file: Option<&gpui_component::highlighter::SyntaxColors>,
    dark: bool,
    look: [u32; 5],
) -> [Option<gpui_component::highlighter::ThemeStyle>; 3] {
    let (comment, attribute) = code_inks(dark, look);
    let [background, foreground, _, success, danger] = look;
    let rows = code_rows(background, success, danger);
    // Each role alone: the file's ink kept when it reads on every row,
    // moved toward the text ink just far enough when it does not, the
    // reader's default where the file names none. Style and weight stay.
    let role = |given: Option<gpui_component::highlighter::ThemeStyle>, default: Option<u32>| {
        let explicit = given
            .map(gpui::HighlightStyle::from)
            .and_then(|style| style.color)
            .map(|ink| (hex(ink), f64::from(ink.a)));
        match explicit {
            Some((ink, alpha)) if reads_on_rows(ink, alpha, &rows) => given,
            Some((ink, _)) => restyled(given, passing_ink(ink, foreground, &rows)),
            None => default.and_then(|ink| restyled(given, passing_ink(ink, foreground, &rows))),
        }
    };
    match file {
        Some(file) => [
            role(file.comment, Some(comment)),
            role(file.comment_doc, Some(comment)),
            role(file.attribute, attribute),
        ],
        None => [
            syntax_style(comment),
            syntax_style(comment),
            attribute.and_then(syntax_style),
        ],
    }
}

/// Code's comment and attribute inks for the look (hub 1198 #2). Light:
/// comments in the look's muted ink and attributes in ochre, both upright.
/// Dark: the kit's comment ink, attributes untouched. Each moves toward
/// the text ink where a colour set needs it to keep 4.5:1 on every row.
/// A user colour set's own inks follow [`user_syntax`]; the file is never
/// rewritten.
pub(crate) fn apply_syntax_inks(
    cx: &mut App,
    file: Option<&gpui_component::highlighter::SyntaxColors>,
) {
    let theme = Theme::global_mut(cx);
    let t = &theme.colors;
    let look = [
        t.background,
        t.foreground,
        t.muted_foreground,
        t.success,
        t.danger,
    ]
    .map(hex);
    let [comment, comment_doc, attribute] = user_syntax(file, theme.mode.is_dark(), look);
    let mut highlight = (*theme.highlight_theme).clone();
    let syntax = &mut highlight.style.syntax;
    for (role, style) in [
        (&mut syntax.comment, comment),
        (&mut syntax.comment_doc, comment_doc),
        (&mut syntax.attribute, attribute),
    ] {
        if style.is_some() {
            *role = style;
        }
    }
    theme.highlight_theme = std::sync::Arc::new(highlight);
}

/// The reader's code colours over the look (hub 1219 B). App colours
/// change nothing; Review replaces every syntax role with its palette,
/// each ink checked on this colour set's rows. Only the reader draws
/// highlighted code, so the board is untouched.
pub(crate) fn apply_code_colors(cx: &mut App) {
    let dark = Theme::global(cx).mode.is_dark();
    let scheme = crate::skin::look(cx).diff_scheme(dark);
    let theme = Theme::global_mut(cx);
    let look = code_look(theme);
    let Some(syntax) = crate::code_colors::code_syntax(scheme.as_ref(), look) else {
        return;
    };
    let mut highlight = (*theme.highlight_theme).clone();
    highlight.style.syntax = syntax;
    theme.highlight_theme = std::sync::Arc::new(highlight);
}

/// The colour set as the reader's code sees it: `[background, foreground,
/// muted, success, danger]`.
pub(crate) fn code_look(theme: &Theme) -> crate::code_colors::Look {
    let t = &theme.colors;
    [
        t.background,
        t.foreground,
        t.muted_foreground,
        t.success,
        t.danger,
    ]
    .map(hex)
}

/// An opaque `0xRRGGBB` as a colour.
pub(crate) fn opaque(hex: u32) -> Hsla {
    c(hex)
}

/// An outline that reads 3:1 against `surface` (WCAG non-text contrast):
/// `ink` at the lowest alpha, in 5 % steps, that gets there; `ink` itself
/// when none does (hub 1209 #3: a control's hit area visible at rest).
pub(crate) fn control_edge(surface: Hsla, ink: Hsla) -> Hsla {
    use prmarmot_local::themes::{blend, contrast_ratio};
    let (surface_hex, ink_hex) = (hex(surface), hex(ink));
    (1..=20)
        .map(|step| step as f32 / 20.0)
        .find(|alpha| {
            contrast_ratio(blend(ink_hex, surface_hex, f64::from(*alpha)), surface_hex) >= 3.0
        })
        .map_or(ink, |alpha| ink.opacity(alpha))
}

/// Fills a changed word may take over its row, strongest first (hub 1203
/// A): the familiar 0.30, backing off no further than 0.18 so the cue
/// never fades away.
pub(crate) const WORD_ALPHAS: [f32; 5] = [0.30, 0.27, 0.24, 0.21, 0.18];

/// A changed word's fill strength and its one text ink.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WordInk {
    pub alpha: f32,
    pub ink: u32,
}

/// The strongest fill whose surface keeps the text ink at 4.5:1; failing
/// all, black or white (whichever reads better) on the full 0.30 fill.
pub(crate) fn word_ink(background: u32, foreground: u32, status: u32) -> WordInk {
    use prmarmot_local::themes::{blend, contrast_ratio};
    let row = blend(status, background, DIFF_ROW_WASH);
    let surface = |alpha: f32| blend(status, row, f64::from(alpha));
    if let Some(&alpha) = WORD_ALPHAS
        .iter()
        .find(|&&alpha| contrast_ratio(foreground, surface(alpha)) >= 4.5)
    {
        return WordInk {
            alpha,
            ink: foreground,
        };
    }
    let alpha = WORD_ALPHAS[0];
    let ink = [0x000000, 0xFFFFFF]
        .into_iter()
        .max_by(|a, b| {
            contrast_ratio(*a, surface(alpha)).total_cmp(&contrast_ratio(*b, surface(alpha)))
        })
        .unwrap_or(foreground);
    WordInk { alpha, ink }
}

/// A changed word's fill (status colour at `word_ink`'s strength, laid over
/// the row) and its ink, as the reader draws them.
pub(crate) fn word_fill(background: Hsla, foreground: Hsla, status: Hsla) -> (Hsla, Hsla) {
    let word = word_ink(hex(background), hex(foreground), hex(status));
    (status.opacity(word.alpha), c(word.ink))
}

/// Find's fills with an ink that keeps 4.5:1 on a plain, added or removed
/// row. Any fill strong enough to see takes some syntax colour below AA, so
/// a match is drawn in the text or page colour, whichever reads better; the
/// current match is the strongest fill that still keeps that ink at 4.5:1.
pub(crate) fn find_inks(
    background: Hsla,
    foreground: Hsla,
    success: Hsla,
    danger: Hsla,
    warning: Hsla,
) -> FindInks {
    let rows = code_rows(hex(background), hex(success), hex(danger));
    find_inks_on(background, foreground, &rows, warning)
}

/// [`find_inks`] on the rows a diff colour scheme draws (hub 1223 #6),
/// its word fills included: Find is drawn above a changed word.
pub(crate) fn find_inks_on(
    background: Hsla,
    foreground: Hsla,
    rows: &[u32],
    warning: Hsla,
) -> FindInks {
    use prmarmot_local::themes::{blend, contrast_ratio};
    // The ink that reads best on this fill over every row, and its worst.
    let best = |alpha: f32| {
        [foreground, background]
            .into_iter()
            .map(|ink| {
                let worst = rows
                    .iter()
                    .map(|row| {
                        contrast_ratio(hex(ink), blend(hex(warning), *row, f64::from(alpha)))
                    })
                    .fold(f64::INFINITY, f64::min);
                (ink, worst)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((foreground, 0.0))
    };
    let strongest = |alphas: &[f32]| {
        alphas
            .iter()
            .copied()
            .find(|alpha| best(*alpha).1 >= 4.5)
            .unwrap_or(alphas[alphas.len() - 1])
    };
    let match_alpha = strongest(&FIND_MATCH_ALPHAS);
    let current_alpha = strongest(&FIND_CURRENT_ALPHAS);
    FindInks {
        match_fill: warning.opacity(match_alpha),
        match_ink: best(match_alpha).0,
        current_fill: warning.opacity(current_alpha),
        current_ink: best(current_alpha).0,
    }
}

/// `fill` as it shows over the opaque `surface`, its alpha honoured: a
/// translucent hover is checked as drawn, never as if opaque.
pub(crate) fn over_surface(fill: Hsla, surface: Hsla) -> u32 {
    prmarmot_local::themes::blend(hex(fill), hex(surface), f64::from(fill.a))
}

/// WCAG 1.4.11's floor for the shortcuts sheet's standing thumb against
/// the sheet (design, hub 2004: "at least 3:1 in both").
pub(crate) const SHEET_THUMB_CONTRAST: f64 = 3.0;

/// The shortcuts sheet's thumb at rest: the colour set's own thumb as it
/// shows on the sheet (`thumb`, already over `background`), moved toward
/// the text ink in twentieths, only as far as it needs to stand at
/// [`SHEET_THUMB_CONTRAST`] against the sheet. The app's other scrollbars
/// keep the set's thumb; this one is the cue that the list goes on.
pub(crate) fn sheet_thumb_rest(thumb: u32, foreground: u32, background: u32) -> u32 {
    use prmarmot_local::themes::{blend, contrast_ratio};
    (0..=20)
        .map(|step| blend(foreground, thumb, f64::from(step) / 20.))
        .find(|ink| contrast_ratio(*ink, background) >= SHEET_THUMB_CONTRAST)
        .unwrap_or(foreground)
}

/// The same thumb under the pointer or dragged: the set's own hover ink
/// (`hover`, opaque), as every other thumb, where that is stronger than
/// the rest; otherwise a step past the rest toward the text ink, so it
/// still answers the pointer.
pub(crate) fn sheet_thumb_hover(rest: u32, hover: u32, foreground: u32, background: u32) -> u32 {
    use prmarmot_local::themes::{blend, contrast_ratio};
    if contrast_ratio(hover, background) > contrast_ratio(rest, background) {
        hover
    } else {
        blend(foreground, rest, 0.3)
    }
}

/// [`sheet_thumb_rest`] and [`sheet_thumb_hover`] for the colours in force.
pub(crate) fn sheet_thumb(t: &gpui_component::theme::ThemeColor) -> (Hsla, Hsla) {
    let rest = sheet_thumb_rest(
        over_surface(t.scrollbar_thumb, t.background),
        hex(t.foreground),
        hex(t.background),
    );
    let hover = sheet_thumb_hover(
        rest,
        hex(t.scrollbar_thumb_hover),
        hex(t.foreground),
        hex(t.background),
    );
    (c(rest), c(hover))
}

/// A colour as `0xRRGGBB`, its own alpha dropped.
pub(crate) fn hex(color: Hsla) -> u32 {
    let rgb = color.to_rgb();
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    channel(rgb.r) << 16 | channel(rgb.g) << 8 | channel(rgb.b)
}

/// Scrollbars still show while you scroll and hide when idle, as macOS
/// does, but snap rather than fade: gpui-component animates the fade at the
/// display's rate, ~80 frames after every scroll or arrow key, which an
/// otherwise idle board does not need (the calm rule; 2026-10-01 audit C9).
/// Writes the Base layer directly, so it runs after `Theme::sync_base`.
pub(crate) fn still_scrollbars(cx: &mut App) {
    let base = gpui_base::Theme::global_mut(cx);
    let motion = base
        .scrollbar
        .motion()
        .with_enter(Duration::ZERO)
        .with_exit(Duration::ZERO)
        .with_expand(Duration::ZERO);
    base.scrollbar = base.scrollbar.clone().with_motion(motion);
}

#[cfg(test)]
mod contrast {
    use super::*;
    use prmarmot_local::themes::{blend, contrast_ratio as ratio};

    /// The largest difference between two colours in any one channel, 0–255.
    fn channel_gap(a: u32, b: u32) -> u32 {
        (0..3)
            .map(|shift| {
                let x = (a >> (shift * 8)) & 0xFF;
                let y = (b >> (shift * 8)) & 0xFF;
                x.abs_diff(y)
            })
            .max()
            .unwrap_or(0)
    }

    /// Every (text, surface) pair the app draws, by token name. Body text,
    /// muted text and the status hues sit on the page, on zebra, hovered and
    /// (`selection`) selected rows; muted text also on chips, the title bar,
    /// the table header and popovers; the rest are each widget's own text on
    /// its own fill.
    fn pairs(p: &Palette, selection: bool) -> Vec<(&'static str, u32, &'static str, u32)> {
        let mut pairs = Vec::new();
        let active = p.table_active.over(p.background);
        for (text_name, text) in [
            ("foreground", p.foreground),
            ("muted_foreground", p.muted_foreground),
            ("link", p.link),
            ("danger", p.danger),
            ("warning", p.warning),
            ("success", p.success),
        ] {
            for (surface_name, surface) in [
                ("background", p.background),
                ("table_even", p.table_even),
                ("table_hover", p.table_hover),
            ] {
                pairs.push((text_name, text, surface_name, surface));
            }
            if selection {
                pairs.push((text_name, text, "table_active", active));
            }
        }
        for (surface_name, surface) in [
            ("muted", p.muted),
            ("secondary", p.secondary),
            ("title_bar", p.title_bar),
            ("table_head", p.table_head),
            ("popover", p.popover),
        ] {
            pairs.push((
                "muted_foreground",
                p.muted_foreground,
                surface_name,
                surface,
            ));
        }
        for (surface_name, surface) in [
            ("secondary", p.secondary),
            ("secondary_hover", p.secondary_hover),
            ("secondary_active", p.secondary_active),
        ] {
            pairs.push((
                "secondary_foreground",
                p.secondary_foreground,
                surface_name,
                surface,
            ));
        }
        pairs.extend([
            ("link_hover", p.link_hover, "background", p.background),
            ("link_hover", p.link_hover, "table_hover", p.table_hover),
            ("accent_foreground", p.accent_foreground, "accent", p.accent),
            (
                "tab_foreground",
                p.tab_foreground,
                "tab_bar_segmented",
                p.tab_bar_segmented,
            ),
            (
                "tab_active_foreground",
                p.tab_active_foreground,
                "tab_active",
                p.tab_active,
            ),
            (
                "table_head_foreground",
                p.table_head_foreground,
                "table_head",
                p.table_head,
            ),
            (
                "popover_foreground",
                p.popover_foreground,
                "popover",
                p.popover,
            ),
            (
                "primary_foreground",
                p.primary_foreground,
                "primary",
                p.primary,
            ),
            (
                "primary_foreground",
                p.primary_foreground,
                "primary_hover",
                p.primary_hover,
            ),
            (
                "primary_foreground",
                p.primary_foreground,
                "primary_active",
                p.primary_active,
            ),
        ]);
        pairs
    }

    /// Glacier's recipe surfaces: each tone's ink on its own capsule, the
    /// text colours on a section band of every tone and on the selected
    /// row's fill.
    fn glacier_pairs(p: &Palette) -> Vec<(&'static str, u32, &'static str, u32)> {
        let mut pairs = Vec::new();
        let tones = [
            ("danger", p.danger),
            ("warning", p.warning),
            ("success", p.success),
            ("secondary_foreground", p.secondary_foreground),
            ("muted_foreground", p.muted_foreground),
        ];
        for (tone_name, tone) in tones {
            let capsule = blend(tone, p.background, f64::from(CAPSULE_TINT));
            pairs.push((tone_name, tone, "its capsule", capsule));
            pairs.push(("muted_foreground", p.muted_foreground, "capsule", capsule));
            let band = blend(tone, p.background, f64::from(BAND_TINT));
            for (text_name, text) in [
                ("foreground", p.foreground),
                ("secondary_foreground", p.secondary_foreground),
                ("muted_foreground", p.muted_foreground),
            ] {
                pairs.push((text_name, text, "band", band));
            }
        }
        let active = blend(p.link, p.title_bar, f64::from(ACTIVE_TINT));
        pairs.push(("foreground", p.foreground, "active filter", active));
        let segment = blend(p.link, p.background, f64::from(ACTIVE_TINT));
        pairs.push(("foreground", p.foreground, "active segment", segment));
        let texts = [
            ("foreground", p.foreground),
            ("muted_foreground", p.muted_foreground),
            ("link", p.link),
            ("danger", p.danger),
            ("warning", p.warning),
            ("success", p.success),
        ];
        let fill = blend(p.primary, p.background, f64::from(p.selection_tint()));
        let hover = blend(p.foreground, p.background, f64::from(HOVER_TINT));
        for (text_name, text) in texts {
            pairs.push((text_name, text, "selection fill", fill));
            pairs.push((text_name, text, "hover", hover));
        }
        let chip = blend(p.foreground, p.background, f64::from(CHIP_TINT));
        pairs.push(("secondary_foreground", p.secondary_foreground, "chip", chip));
        pairs.push(("muted_foreground", p.muted_foreground, "chip", chip));
        pairs
    }

    impl Palette {
        /// What [`selection_tint`] picks for this palette.
        fn selection_tint(&self) -> f32 {
            selection_tint(
                c(self.primary),
                c(self.background),
                &[
                    c(self.foreground),
                    c(self.muted_foreground),
                    c(self.link),
                    c(self.danger),
                    c(self.warning),
                    c(self.success),
                ],
            )
        }
    }

    #[test]
    fn text_tokens_meet_wcag_aa_on_the_surfaces_checked() {
        let mut failures = Vec::new();
        for (name, set) in BUILT_IN {
            // Classic's selection tint predates this check and is kept as it
            // is, so the default look stays what it was: on it, dark muted
            // text is 3.88:1 and danger 4.36:1, light link 4.17:1 and
            // success 4.22:1. Studio and Mineral chose opaque selection
            // fills that pass.
            let selection = name != "classic";
            for (mode, palette) in [("dark", set.dark), ("light", set.light)] {
                for (text_name, text, surface_name, surface) in pairs(palette, selection) {
                    let r = ratio(text, surface);
                    if r < 4.5 {
                        failures.push(format!(
                            "{name} {mode}: {text_name} #{text:06X} on {surface_name} #{surface:06X} is {r:.2}:1"
                        ));
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "below WCAG AA (4.5:1):\n{}",
            failures.join("\n")
        );
    }

    #[test]
    fn glacier_s_capsules_bands_and_selection_keep_aa_with_every_built_in() {
        let mut failures = Vec::new();
        for (name, set) in BUILT_IN {
            for (mode, palette) in [("dark", set.dark), ("light", set.light)] {
                for (text_name, text, surface_name, surface) in glacier_pairs(palette) {
                    let r = ratio(text, surface);
                    if r < 4.5 {
                        failures.push(format!(
                            "{name} {mode}: {text_name} #{text:06X} on {surface_name} #{surface:06X} is {r:.2}:1"
                        ));
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "below WCAG AA (4.5:1):\n{}",
            failures.join("\n")
        );
    }

    /// Design (hub 2004): the shortcuts sheet's standing thumb at rest
    /// reaches 3:1 against the sheet in every built-in set, light and dark,
    /// under both skins, read from the colours the app draws; under the
    /// pointer it is stronger still.
    #[test]
    fn the_sheet_thumb_stands_at_three_to_one() {
        let mut failures = Vec::new();
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                for skin in [Skin::Classic, Skin::Glacier] {
                    let mut t = gpui_component::theme::ThemeColor::default();
                    paint(&mut t, p);
                    skin_colors(&mut t, skin);
                    let sheet = hex(t.background);
                    let before = over_surface(t.scrollbar_thumb, t.background);
                    let (rest, hover) = sheet_thumb(&t);
                    let (rest, hover) = (ratio(hex(rest), sheet), ratio(hex(hover), sheet));
                    println!(
                        "{name} {mode} {skin:?}: thumb at rest {rest:.2}:1 (was {:.2}:1), under the pointer {hover:.2}:1",
                        ratio(before, sheet)
                    );
                    if rest < SHEET_THUMB_CONTRAST {
                        failures.push(format!("{name} {mode} {skin:?}: {rest:.2}:1"));
                    }
                    assert!(
                        hover > rest,
                        "{name} {mode} {skin:?}: the pointer strengthens it"
                    );
                }
            }
        }
        assert!(failures.is_empty(), "under 3:1:\n{}", failures.join("\n"));
    }

    /// A state has to be told by more than a hue: the selected segment's
    /// link edge against the dialog's surface and against its own fill, the
    /// chip's edge against a hovered and a selected row, and the raised tab
    /// against its track, in every set and mode.
    #[test]
    fn glacier_s_state_edges_are_visible_with_every_built_in() {
        let mut failures = Vec::new();
        let mut gaps = Vec::new();
        let mut check = |name: &str, mode: &str, what: &str, a: u32, b: u32, floor: f64| {
            let r = ratio(a, b);
            if r < floor {
                failures.push(format!(
                    "{name} {mode}: {what} #{a:06X} against #{b:06X} is {r:.2}:1, under {floor}"
                ));
            }
        };
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                // WCAG 1.4.11: a state indicator at 3:1.
                let segment = blend(p.link, p.background, f64::from(ACTIVE_TINT));
                check(
                    name,
                    mode,
                    "segment edge on the surface",
                    p.link,
                    p.background,
                    3.0,
                );
                check(name, mode, "segment edge on its fill", p.link, segment, 3.0);
                // The chip's edge stays visible on both row fills (a quiet
                // floor of our own: the chip is a word, not a control).
                let edge = blend(p.foreground, p.background, f64::from(CHIP_EDGE_TINT));
                let hover = blend(p.foreground, p.background, f64::from(HOVER_TINT));
                let fill = blend(p.primary, p.background, f64::from(p.selection_tint()));
                check(name, mode, "chip edge on a hovered row", edge, hover, 1.2);
                check(name, mode, "chip edge on a selected row", edge, fill, 1.2);
                // The selection out-ranks the hover: in a dark set the two
                // fills are equally bright and differ by hue, so the test
                // asks for a channel gap, not a luminance ratio.
                let gap = channel_gap(hover, fill);
                if gap < 6 {
                    gaps.push(format!(
                        "{name} {mode}: selection fill #{fill:06X} over hover #{hover:06X} differs by {gap}/255 at most, under 6"
                    ));
                }
                // The selected tab is lighter than its track.
                let tab = if mode == "dark" {
                    blend(p.foreground, p.tab_bar_segmented, f64::from(TAB_RAISE_TINT))
                } else {
                    p.background
                };
                check(
                    name,
                    mode,
                    "raised tab on its track",
                    tab,
                    p.tab_bar_segmented,
                    1.15,
                );
                assert!(
                    prmarmot_local::themes::luminance(tab)
                        > prmarmot_local::themes::luminance(p.tab_bar_segmented),
                    "{name} {mode}: the selected tab is darker than its track"
                );
            }
        }
        failures.extend(gaps);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Hub 1203 A: a changed word's fill starts at the familiar 0.30 over
    /// the 0.12 row and backs off no further than 0.18 while the text ink
    /// keeps 4.5:1; else black or white at full strength. Every look, both
    /// modes, added and removed, colouring on or off (one ink either way).
    #[test]
    fn a_changed_word_reads_at_four_and_a_half_to_one_in_every_look() {
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                for (side, status) in [("added", p.success), ("removed", p.danger)] {
                    let word = word_ink(p.background, p.foreground, status);
                    let row = blend(status, p.background, DIFF_ROW_WASH);
                    let surface = blend(status, row, f64::from(word.alpha));
                    let r = ratio(word.ink, surface);
                    assert!(r >= 4.5, "{name} {mode} {side}: {r:.2}:1 at {}", word.alpha);
                    assert!(word.alpha >= WORD_ALPHAS[WORD_ALPHAS.len() - 1]);
                }
            }
        }
        // Where the text ink passes at 0.30, that is the fill.
        let classic = BUILT_IN[0].1.light;
        let w = word_ink(classic.background, classic.foreground, classic.success);
        assert_eq!((w.alpha, w.ink), (0.30, classic.foreground));
    }

    /// Hub 1198 #2: in every light look comments take the look's muted ink
    /// and attributes a subdued ochre, both upright and both at 4.5:1 on a
    /// plain, an added and a removed row; Classic light's comment is
    /// #626A72 as designed. A dark look's own comment ink still passes.
    #[test]
    fn light_comments_and_attributes_read_on_every_row() {
        for (name, set) in BUILT_IN {
            let p = set.light;
            let rows = code_rows(p.background, p.success, p.danger);
            let (comment, attribute) = light_syntax_inks(p);
            for (what, ink) in [("comment", comment), ("attribute", attribute)] {
                let worst = rows
                    .iter()
                    .map(|row| ratio(ink, *row))
                    .fold(f64::INFINITY, f64::min);
                assert!(worst >= 4.5, "{name} light {what} #{ink:06X}: {worst:.2}:1");
            }
            assert_eq!(attribute, ATTRIBUTE_OCHRE, "{name}");
            if name == "classic" {
                assert_eq!(comment, 0x626A72);
            }
            // Dark: the kit's comment ink stays where it passes (Classic,
            // Studio) and moves toward the text where it does not (Mineral
            // dark, 4.41:1).
            let d = set.dark;
            let dark_rows = code_rows(d.background, d.success, d.danger);
            let look = [
                d.background,
                d.foreground,
                d.muted_foreground,
                d.success,
                d.danger,
            ];
            let (ink, none) = code_inks(true, look);
            assert_eq!(none, None, "dark attributes stay the kit's");
            let worst = dark_rows
                .iter()
                .map(|row| ratio(ink, *row))
                .fold(f64::INFINITY, f64::min);
            assert!(worst >= 4.5, "{name} dark comment: {worst:.2}:1");
            if name != "mineral" {
                assert_eq!(ink, KIT_DARK_COMMENT, "{name}");
            }
        }
        // A colour set whose muted ink misses moves toward its text ink.
        let faint = readable_ink(0xBBBBBB, 0x000000, &[0xFFFFFF]);
        assert!(ratio(faint, 0xFFFFFF) >= 4.5 && faint != 0x000000);
    }

    /// Hub 1209 #1: a user colour set's own comment and doc-comment inks.
    /// An ink that reads 4.5:1 on every row stays exactly, italic and all;
    /// one that fails on the removed rows only moves toward the text ink,
    /// just far enough, and keeps its weight; an attribute the file leaves
    /// out takes the reader's default.
    #[test]
    fn a_user_sets_own_syntax_inks_stay_unless_a_row_cannot_read_them() {
        use gpui_component::highlighter::SyntaxColors;
        use prmarmot_local::themes::{blend, contrast_ratio};
        let style = |json| style_from(json).expect("a style");
        let mut file = SyntaxColors::default();
        file.comment = Some(style(
            serde_json::json!({"color": "#57606a", "font_style": "italic"}),
        ));
        file.comment_doc = Some(style(
            serde_json::json!({"color": "#8c4cc0", "font_weight": 700}),
        ));
        let look = [0xFFFFFF, 0x1F2328, 0x57606A, 0x2DA44E, 0x6E0000];
        let rows = code_rows(look[0], look[3], look[4]);
        let [comment, doc, attribute] = user_syntax(Some(&file), false, look);
        assert_eq!(comment, file.comment, "a passing ink is kept exactly");
        let doc: gpui::HighlightStyle = doc.expect("the doc comment is corrected").into();
        let ink = hex(doc.color.expect("an ink"));
        assert_ne!(ink, 0x8C4CC0);
        assert!(rows.iter().all(|row| contrast_ratio(ink, *row) >= 4.5));
        // Just far enough: one step less toward the text ink fails a row.
        let closer = (0..=100)
            .map(|step| blend(look[1], 0x8C4CC0, f64::from(step) / 100.0))
            .position(|c| c == ink)
            .expect("on the way to the text ink");
        let before = blend(look[1], 0x8C4CC0, (closer as f64 - 1.0) / 100.0);
        assert!(rows.iter().any(|row| contrast_ratio(before, *row) < 4.5));
        assert_eq!(doc.font_weight, Some(gpui::FontWeight::BOLD), "bold kept");
        let attribute: gpui::HighlightStyle = attribute.expect("the default").into();
        assert_eq!(
            hex(attribute.color.unwrap()),
            code_inks(false, look).1.unwrap()
        );
        // A translucent ink is judged as it is drawn.
        let mut faint = SyntaxColors::default();
        faint.comment = Some(style(serde_json::json!({"color": "#57606a40"})));
        assert_ne!(user_syntax(Some(&faint), false, look)[0], faint.comment);
    }

    /// Hub 1209 #1: the fallback is checked too; where the text ink itself
    /// cannot read on every row, a neutral that does is used.
    #[test]
    fn a_fallback_that_cannot_read_gives_way_to_a_neutral_that_can() {
        let rows = [0x777777, 0x777777, 0x777777];
        let ink = passing_ink(0x808080, 0x7A7A7A, &rows);
        assert!(rows
            .iter()
            .all(|row| prmarmot_local::themes::contrast_ratio(ink, *row) >= 4.5));
    }

    /// Hub 1209 #3: the thread menu's outline reads 3:1 on the card in
    /// every look, and is no stronger than it needs to be.
    #[test]
    fn a_control_edge_reads_three_to_one_and_no_more_than_needed() {
        use prmarmot_local::themes::{blend, contrast_ratio};
        for (surface, ink) in [
            (0x1E2126, 0x9AA3AD),
            (0xF6F8FA, 0x59636E),
            (0x23272E, 0x8B949E),
        ] {
            let edge = control_edge(c(surface), c(ink));
            let drawn = blend(ink, surface, f64::from(edge.a));
            assert!(contrast_ratio(drawn, surface) >= 3.0, "{surface:06x}");
            let less = blend(ink, surface, f64::from(edge.a) - 0.05);
            assert!(
                edge.a >= 1.0 || contrast_ratio(less, surface) < 3.0,
                "{surface:06x}"
            );
        }
    }

    /// S6 (review 11fc2f9): a kit whose style no longer reads this shape
    /// must not stop the app at launch; the kit's own ink stays.
    #[test]
    fn a_style_the_kit_cannot_read_is_skipped_not_a_crash() {
        assert!(
            std::panic::catch_unwind(|| style_from(serde_json::json!({"color": 5})))
                .is_ok_and(|style| style.is_none())
        );
    }

    #[test]
    fn a_syntax_style_is_upright_in_the_ink_given() {
        let style: gpui::HighlightStyle = syntax_style(0x765A24)
            .expect("this kit reads a colour and a font style")
            .into();
        assert_eq!(style.font_style, Some(gpui::FontStyle::Normal));
        assert_eq!(style.color.map(hex), Some(0x765A24));
    }

    /// Every built-in keeps the full selection tint but Classic light, whose
    /// link ink caps it at 0.08; none falls to the floor.
    #[test]
    fn the_selection_tint_backs_off_only_where_a_text_colour_needs_it() {
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                let tint_at = p.selection_tint();
                if name == "classic" && mode == "light" {
                    assert!((tint_at - 0.08).abs() < 1e-6, "classic light: {tint_at}");
                } else {
                    assert!(
                        (tint_at - SELECTION_TINT).abs() < 1e-6,
                        "{name} {mode}: {tint_at}"
                    );
                }
            }
        }
    }

    /// The kit's default syntax inks (gpui-component 0.13.0
    /// `default-theme.json`). The app sets comments (and light attributes)
    /// itself: `code_inks`, which the measurement below substitutes.
    pub(crate) const SYNTAX_LIGHT: [(&str, u32); 14] = [
        ("attribute", 0x957931),
        ("boolean/constant", 0xC5060B),
        ("comment", 0x007FFF),
        ("constructor/keyword/number/tag", 0x0433FF),
        ("embedded/property/variable", 0x333333),
        ("function/link", 0x0000A2),
        ("link_uri", 0x6A7293),
        ("string", 0x036A07),
        ("string.special", 0xD21F07),
        ("type/literal", 0x6F42C1),
        ("plain", 0x000000),
        ("variable.special", 0xC5060B),
        ("title", 0x0433FF),
        ("string.escape", 0x036A07),
    ];
    pub(crate) const SYNTAX_DARK: [(&str, u32); 14] = [
        ("attribute/link_uri", 0x7FAEF9),
        ("boolean/constant/number/title", 0xCC9E00),
        ("comment", 0x9D9D9D),
        ("constructor/type", 0xCBA6F7),
        ("embedded/plain", 0xCACCCA),
        ("function", 0xB3C5F3),
        ("keyword", 0x87B1F6),
        ("link_text/tag/variable.special", 0x419CFF),
        ("string", 0xA3E09F),
        ("string.escape", 0x68DC7C),
        ("property", 0xBCC4E0),
        ("text.literal", 0xA3E09F),
        ("constructor", 0xCBA6F7),
        ("string.special", 0xA3E09F),
    ];

    /// The surfaces the diff draws code on, by the kit's rules (0.13.0
    /// `diff/mod.rs`): a changed row is its status at 0.12 over the page,
    /// a changed word that at 0.3 over the row, Find's matches warning at
    /// 0.28 (current 0.7, ours), selection the palette's tint; Find and
    /// selection replace the word's fill.
    pub(crate) fn diff_surfaces(p: &Palette, wash: f64) -> Vec<(String, u32)> {
        let added = blend(p.success, p.background, wash);
        let removed = blend(p.danger, p.background, wash);
        let base = [
            ("neutral".to_owned(), p.background),
            ("added row".to_owned(), added),
            ("removed row".to_owned(), removed),
            ("added word".to_owned(), blend(p.success, added, 0.3)),
            ("removed word".to_owned(), blend(p.danger, removed, 0.3)),
        ];
        let mut out = base.to_vec();
        // A text run's later fill replaces an earlier one (gpui
        // `HighlightStyle::highlight`), so selection and Find replace the
        // word's fill and lie on the row.
        for (name, surface) in base.into_iter().take(3) {
            out.push((format!("{name} + find"), blend(p.warning, surface, 0.28)));
            out.push((
                format!("{name} + current find"),
                blend(p.warning, surface, 0.7),
            ));
            out.push((format!("{name} + selection"), p.selection.over(surface)));
        }
        out
    }

    /// The measurement behind hub 1165 B1, printed rather than asserted:
    /// `cargo test --bin prmarmot diff_contrast_table -- --ignored
    /// --nocapture` (WASH=, ACTIVE=, SWEEP=1 vary it).
    #[test]
    #[ignore = "a measurement: prints the diff contrast table"]
    fn diff_contrast_table() {
        let wash: f64 = std::env::var("WASH")
            .ok()
            .and_then(|w| w.parse().ok())
            .unwrap_or(0.12);
        let active: f64 = std::env::var("ACTIVE")
            .ok()
            .and_then(|w| w.parse().ok())
            .unwrap_or(0.7);
        for (name, set) in BUILT_IN {
            for (mode, p, syntax) in [
                ("dark", set.dark, SYNTAX_DARK),
                ("light", set.light, SYNTAX_LIGHT),
            ] {
                println!("== {name} {mode}");
                let look = [
                    p.background,
                    p.foreground,
                    p.muted_foreground,
                    p.success,
                    p.danger,
                ];
                let (comment, attribute) = code_inks(mode == "dark", look);
                let inks: Vec<(&str, u32)> = syntax
                    .iter()
                    .map(|&(ink, colour)| match ink {
                        "comment" => (ink, comment),
                        "attribute" => (ink, attribute.unwrap_or(colour)),
                        _ => (ink, colour),
                    })
                    .chain([("foreground", p.foreground)])
                    .collect();
                let mut surfaces = diff_surfaces(p, wash);
                for row in ["neutral", "added row", "removed row"] {
                    let s = surfaces.iter().find(|(n, _)| n == row).unwrap().1;
                    let base = if row == "neutral" { p.background } else { s };
                    surfaces.retain(|(n, _)| *n != format!("{row} + current find"));
                    surfaces.push((
                        format!("{row} + current find"),
                        blend(p.warning, base, active),
                    ));
                }
                for (surface_name, surface) in &surfaces {
                    let (mut worst, mut worst_ink, mut fails) = (99.0, "", 0);
                    for (ink, colour) in &inks {
                        let r = ratio(*colour, *surface);
                        if r < worst {
                            worst = r;
                            worst_ink = ink;
                        }
                        if r < 4.5 && ratio(*colour, p.background) >= 4.5 {
                            fails += 1;
                        }
                    }
                    println!("  {surface_name:28} worst {worst:5.2}:1 {worst_ink:32} newly failing {fails}/{}", inks.len());
                }
                if std::env::var("SWEEP").is_ok() {
                    for s in [
                        "added word",
                        "removed word",
                        "added row + selection",
                        "neutral + selection",
                    ] {
                        let surface = surfaces.iter().find(|(n, _)| n == s).unwrap().1;
                        println!(
                            "  foreground on {s}: {:5.2}:1",
                            ratio(p.foreground, surface)
                        );
                    }
                    for alpha in [0.08, 0.12, 0.16, 0.2] {
                        let fails: usize = ["neutral", "added row", "removed row"]
                            .iter()
                            .map(|row| {
                                let base = surfaces.iter().find(|(n, _)| n == row).unwrap().1;
                                let fill = blend(p.warning, base, alpha);
                                inks.iter()
                                    .filter(|(_, c)| {
                                        ratio(*c, fill) < 4.5 && ratio(*c, p.background) >= 4.5
                                    })
                                    .count()
                            })
                            .sum();
                        println!("  find match at {alpha}: newly failing {fails}");
                    }
                    let inks = find_inks(
                        c(p.background),
                        c(p.foreground),
                        c(p.success),
                        c(p.danger),
                        c(p.warning),
                    );
                    println!(
                        "  chosen: match {:.2} in {}, current {:.2} in {}",
                        inks.match_fill.a,
                        if hex(inks.match_ink) == p.foreground {
                            "text"
                        } else {
                            "page"
                        },
                        inks.current_fill.a,
                        if hex(inks.current_ink) == p.foreground {
                            "text"
                        } else {
                            "page"
                        }
                    );
                    let fill = blend(p.warning, p.background, active);
                    println!(
                        "  current find fill: foreground {:5.2}:1, background ink {:5.2}:1",
                        ratio(p.foreground, fill),
                        ratio(p.background, fill)
                    );
                    for row in ["added row", "removed row"] {
                        let base = surfaces.iter().find(|(n, _)| n == row).unwrap().1;
                        let fill = blend(p.warning, base, active);
                        println!(
                            "  current find on {row}: foreground {:5.2}:1, background ink {:5.2}:1",
                            ratio(p.foreground, fill),
                            ratio(p.background, fill)
                        );
                    }
                }
                for (row, sign, base) in [
                    ("added", p.success, blend(p.success, p.background, wash)),
                    ("removed", p.danger, blend(p.danger, p.background, wash)),
                ] {
                    println!(
                        "  sign on {row} row {:5.2}:1 (3:1 floor for a non-text cue)",
                        ratio(sign, base)
                    );
                }
            }
        }
    }

    /// Hub 1165 B1: a Find match keeps its text at 4.5:1 on a plain, added
    /// or removed row in every built-in look, and the current match is
    /// drawn stronger than the rest.
    #[test]
    fn find_matches_keep_their_text_readable_on_every_row() {
        let mut failures = Vec::new();
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                let inks = find_inks(
                    c(p.background),
                    c(p.foreground),
                    c(p.success),
                    c(p.danger),
                    c(p.warning),
                );
                assert!(inks.current_fill.a > inks.match_fill.a, "{name} {mode}");
                let rows = [
                    ("plain", p.background),
                    ("added", blend(p.success, p.background, DIFF_ROW_WASH)),
                    ("removed", blend(p.danger, p.background, DIFF_ROW_WASH)),
                ];
                for (which, fill, ink) in [
                    ("match", inks.match_fill, inks.match_ink),
                    ("current", inks.current_fill, inks.current_ink),
                ] {
                    for (row, surface) in rows {
                        let drawn = blend(hex(fill), surface, f64::from(fill.a));
                        let r = ratio(hex(ink), drawn);
                        if r < 4.5 {
                            failures.push(format!("{name} {mode} {which} on {row}: {r:.2}:1"));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn the_way_out_border_reaches_three_to_one_on_the_toolbar() {
        let hex = |c: Hsla| {
            let rgb = c.to_rgb();
            let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
            (byte(rgb.r) << 16) | (byte(rgb.g) << 8) | byte(rgb.b)
        };
        for (name, set) in BUILT_IN {
            for (mode, p) in [("dark", set.dark), ("light", set.light)] {
                // The colours the app draws, and the reader's toolbar is its
                // background (it paints none of its own).
                let mut t = gpui_component::theme::ThemeColor::default();
                paint(&mut t, p);
                let r = ratio(hex(way_out_border(&t)), hex(t.background));
                assert!(r >= 3.0, "{name} {mode}: {r:.2}:1");
            }
        }
    }

    #[test]
    fn the_luminance_formula_is_wcag_s() {
        assert!((ratio(0xFFFFFF, 0x000000) - 21.0).abs() < 1e-9);
        assert!((ratio(0x6C757D, 0xFFFFFF) - 4.69).abs() < 0.01);
        assert_eq!(hex(c(0x1A2B3C)), 0x1A2B3C);
        assert_eq!(hex(tint(c(0x000000), c(0xFFFFFF), 0.5)), 0x808080);
    }
}
