//! The diff reader's code colours (hub 1219 B, Amp's proposal in
//! `.claude/research/2026-12-09-reader-hidden-threads-and-code-colours.md`).
//!
//! A palette is data: one ink per role for light and one for dark, and a
//! table that sends every syntax role the kit themes to one of those
//! roles, so no capture falls back to a kit default. A palette that a user
//! defines later is one more value of [`CodePalette`], not another code
//! path. "Use app colours" never reaches this module: the colour set's own
//! inks stay exactly as they were.

use gpui_component::highlighter::SyntaxColors;

/// The roles a reader palette colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// Identifiers and other captured plain text. Uncaptured text keeps
    /// the colour set's text ink, which the board shares.
    Plain,
    Keyword,
    Function,
    /// Types and constructors.
    Type,
    /// Numbers and constants.
    Constant,
    String,
    /// Comments and doc comments.
    Comment,
    Attribute,
}

/// One ink per role, light then dark.
pub(crate) struct CodePalette {
    pub inks: [(Role, u32, u32); 8],
}

/// "Review": an adapted reading palette, not a copy of any site's.
pub(crate) const REVIEW: CodePalette = CodePalette {
    inks: [
        (Role::Plain, 0x22272E, 0xE1E5EB),
        (Role::Keyword, 0xA32935, 0xFFA1A9),
        (Role::Function, 0x6538A1, 0xD9B9FF),
        (Role::Type, 0x824910, 0xF2BB80),
        (Role::Constant, 0x075A96, 0x92C8FC),
        (Role::String, 0x12466B, 0xA4D9D0),
        (Role::Comment, 0x505861, 0xB3BCC6),
        (Role::Attribute, 0x694B1C, 0xDCC69B),
    ],
};

/// Every syntax role gpui-component 0.13 themes (`SyntaxColors`, by its
/// serialised name: `comment_doc` has no dot there), and the palette role
/// that draws it.
pub(crate) const KIT_ROLES: [(&str, Role); 41] = [
    ("attribute", Role::Attribute),
    ("boolean", Role::Constant),
    ("comment", Role::Comment),
    ("comment_doc", Role::Comment),
    ("constant", Role::Constant),
    ("constructor", Role::Type),
    ("embedded", Role::Plain),
    ("emphasis", Role::Plain),
    ("emphasis.strong", Role::Plain),
    ("enum", Role::Type),
    ("function", Role::Function),
    ("hint", Role::Comment),
    ("keyword", Role::Keyword),
    // Rust lifetimes and loop labels.
    ("label", Role::Type),
    ("link_text", Role::String),
    ("link_uri", Role::String),
    ("number", Role::Constant),
    ("operator", Role::Keyword),
    ("predictive", Role::Comment),
    ("preproc", Role::Keyword),
    ("primary", Role::Plain),
    ("property", Role::Plain),
    ("punctuation", Role::Plain),
    ("punctuation.bracket", Role::Plain),
    ("punctuation.delimiter", Role::Plain),
    ("punctuation.list_marker", Role::Plain),
    ("punctuation.special", Role::Plain),
    ("string", Role::String),
    ("string.escape", Role::String),
    ("string.regex", Role::String),
    ("string.special", Role::String),
    ("string.special.symbol", Role::String),
    ("tag", Role::Keyword),
    ("tag.doctype", Role::Keyword),
    ("text.code.span", Role::String),
    ("text.literal", Role::String),
    ("title", Role::Function),
    ("type", Role::Type),
    ("variable", Role::Plain),
    // `self`, `this`.
    ("variable.special", Role::Keyword),
    ("variant", Role::Constant),
];

impl CodePalette {
    /// The palette's own ink for `role`.
    #[cfg(test)]
    pub fn ink(&self, role: Role, dark: bool) -> u32 {
        self.inks
            .iter()
            .find(|(each, _, _)| *each == role)
            .map(|&(_, light, night)| if dark { night } else { light })
            .unwrap_or_default()
    }

    /// Each role's ink on one colour set (`[background, foreground, muted,
    /// success, danger]`): kept where it reads 4.5:1 on the neutral, added
    /// and removed rows, moved toward the text ink just far enough where
    /// it does not (the rule user colour sets follow, hub 1209 #1).
    pub fn readable(&self, dark: bool, look: [u32; 5]) -> [(Role, u32); 8] {
        let [background, foreground, _, success, danger] = look;
        let rows = crate::design::code_rows(background, success, danger);
        self.inks.map(|(role, light, night)| {
            let ink = if dark { night } else { light };
            let ink = if crate::design::reads_on_rows(ink, 1.0, &rows) {
                ink
            } else {
                crate::design::passing_ink(ink, foreground, &rows)
            };
            (role, ink)
        })
    }

    /// The kit's syntax colours with every role it themes set from
    /// [`Self::readable`], upright. `None` if the kit no longer reads its
    /// own serialised form; the test below fails at a bump instead.
    pub fn syntax(&self, dark: bool, look: [u32; 5]) -> Option<SyntaxColors> {
        let inks = self.readable(dark, look);
        let roles: serde_json::Map<String, serde_json::Value> = KIT_ROLES
            .iter()
            .map(|(name, role)| {
                let ink = inks
                    .iter()
                    .find(|(each, _)| each == role)
                    .map_or(0, |(_, ink)| *ink);
                (
                    (*name).to_owned(),
                    serde_json::json!({ "color": format!("#{ink:06x}"), "font_style": "normal" }),
                )
            })
            .collect();
        serde_json::from_value(serde_json::Value::Object(roles)).ok()
    }
}

/// The syntax colours a code colours choice lays over the look, or
/// `None` to leave the colour set's own exactly as they are (App).
pub(crate) fn code_syntax(
    colors: prmarmot_local::config::ReaderColors,
    dark: bool,
    look: [u32; 5],
) -> Option<SyntaxColors> {
    match colors {
        prmarmot_local::config::ReaderColors::App => None,
        prmarmot_local::config::ReaderColors::Review => REVIEW.syntax(dark, look),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::{code_rows, BUILT_IN};
    use prmarmot_local::themes::contrast_ratio;

    fn look(p: &crate::design::Palette) -> [u32; 5] {
        [
            p.background,
            p.foreground,
            p.muted_foreground,
            p.success,
            p.danger,
        ]
    }

    /// Every role the kit themes is set, so none falls back to a kit
    /// default (Amp: the kit's light link_uri is 3.91:1 on Classic's
    /// removed row); a misspelt name would be dropped silently.
    #[test]
    fn review_sets_every_role_the_kit_themes() {
        let syntax = REVIEW
            .syntax(false, look(crate::design::CLASSIC.light))
            .expect("the kit reads its own form");
        let value = serde_json::to_value(&syntax).unwrap();
        let set = value
            .as_object()
            .unwrap()
            .values()
            .filter(|style| !style.is_null())
            .count();
        assert_eq!(set, KIT_ROLES.len());
        assert_eq!(value.as_object().unwrap().len(), KIT_ROLES.len());
    }

    /// Hub 1219: on every built-in colour set in both modes, every Review
    /// ink reads 4.5:1 on the neutral, added and removed rows; on Classic
    /// Amp's inks pass as given. Run with --nocapture for the table.
    #[test]
    fn review_inks_read_on_every_built_in_set() {
        for (name, set) in BUILT_IN {
            for dark in [false, true] {
                let look = look(set.palette(dark));
                let rows = code_rows(look[0], look[3], look[4]);
                for (role, ink) in REVIEW.readable(dark, look) {
                    let given = REVIEW.ink(role, dark);
                    let worst = rows
                        .iter()
                        .map(|row| contrast_ratio(ink, *row))
                        .fold(f64::INFINITY, f64::min);
                    let given_worst = rows
                        .iter()
                        .map(|row| contrast_ratio(given, *row))
                        .fold(f64::INFINITY, f64::min);
                    println!(
                        "{name:8} {:5} {role:?}: #{given:06X} {given_worst:.2} -> #{ink:06X} {worst:.2}",
                        if dark { "dark" } else { "light" }
                    );
                    assert!(worst >= 4.5, "{name} {dark} {role:?}");
                    if name == "classic" {
                        assert_eq!(ink, given, "Classic keeps Amp's {role:?}");
                    }
                }
            }
        }
    }

    /// "Use app colours" is today's rendering: nothing is laid over the
    /// colour set's own inks, user files included.
    #[test]
    fn app_colours_lay_nothing_over_the_look() {
        use prmarmot_local::config::ReaderColors;
        for (_, set) in BUILT_IN {
            for dark in [false, true] {
                let look = look(set.palette(dark));
                assert!(code_syntax(ReaderColors::App, dark, look).is_none());
                assert!(code_syntax(ReaderColors::Review, dark, look).is_some());
            }
        }
    }

    #[test]
    fn every_role_has_an_ink_in_both_modes() {
        for (role, light, dark) in REVIEW.inks {
            assert_ne!(light, dark, "{role:?}");
        }
        let roles: Vec<Role> = REVIEW.inks.iter().map(|(role, _, _)| *role).collect();
        for (_, role) in KIT_ROLES {
            assert!(roles.contains(&role));
        }
    }
}
