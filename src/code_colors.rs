//! The diff reader's code colours (hub 1219 B, Amp's proposal in
//! `.claude/research/2026-12-09-reader-hidden-threads-and-code-colours.md`).
//!
//! The schemes are data (`prmarmot_local::diff_schemes`): eight inks and
//! four fills per appearance, and a table that sends every syntax role the
//! kit themes to one of the eight, so no capture falls back to a kit
//! default. This module judges them on the colour set on screen. "Use app
//! colours" never reaches it: the colour set's own inks, the kit's wash
//! and the adaptive word fill stay exactly as they were.

use gpui_component::highlighter::SyntaxColors;
use prmarmot_local::config::ReaderColors;
use prmarmot_local::diff_schemes::{self, BuiltIn, Drawn, Role, KIT_ROLES};

/// A colour set as the reader sees it: `[background, foreground, muted,
/// success, danger]`.
pub(crate) type Look = [u32; 5];

/// What a scheme draws on one colour set: its rows and word fills, opaque.
pub(crate) fn drawn(scheme: &BuiltIn, dark: bool, look: Look) -> Drawn {
    let [background, _, _, success, danger] = look;
    diff_schemes::drawn(scheme.fills(dark), background, success, danger)
}

/// The rows syntax inks are drawn on: the page and each changed row.
fn rows(scheme: &BuiltIn, dark: bool, look: Look) -> [u32; 3] {
    let drawn = drawn(scheme, dark, look);
    [look[0], drawn.added, drawn.removed]
}

/// Each role's ink: kept where it reads 4.5:1 on the page and on both
/// changed rows, moved toward the text ink just far enough where it does
/// not (the rule user colour sets follow, hub 1209 #1).
pub(crate) fn readable(scheme: &BuiltIn, dark: bool, look: Look) -> [(Role, u32); 8] {
    let rows = rows(scheme, dark, look);
    scheme.inks(dark).map(|(role, ink)| {
        let ink = if crate::design::reads_on_rows(ink, 1.0, &rows) {
            ink
        } else {
            crate::design::passing_ink(ink, look[1], &rows)
        };
        (role, ink)
    })
}

/// The kit's syntax colours with every role it themes set from
/// [`readable`], upright. `None` if the kit no longer reads its own
/// serialised form; a test fails at a bump instead.
fn syntax(scheme: &BuiltIn, dark: bool, look: Look) -> Option<SyntaxColors> {
    let inks = readable(scheme, dark, look);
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

/// The syntax colours a diff colours choice lays over the look, or `None`
/// to leave the colour set's own exactly as they are (App).
pub(crate) fn code_syntax(colors: &ReaderColors, dark: bool, look: Look) -> Option<SyntaxColors> {
    syntax(colors.built_in()?, dark, look)
}

/// The ink of a changed word: the text ink where it reads 4.5:1 on the
/// word's fill, else black or white, whichever reads better (hub 1223 #6).
pub(crate) fn word_ink(foreground: u32, word: u32) -> u32 {
    crate::design::passing_ink(foreground, foreground, &[word; 3])
}

/// The fills the reader draws itself, `None` for the app's own (the kit's
/// change wash and the adaptive word fill, exactly as before).
pub(crate) fn line_fills(colors: &ReaderColors, dark: bool, look: Look) -> Option<Drawn> {
    Some(drawn(colors.built_in()?, dark, look))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::BUILT_IN;
    use prmarmot_local::diff_schemes::{BLUE_ORANGE, BUILT_INS, REVIEW};
    use prmarmot_local::themes::contrast_ratio;

    fn look(p: &crate::design::Palette) -> Look {
        [
            p.background,
            p.foreground,
            p.muted_foreground,
            p.success,
            p.danger,
        ]
    }

    fn worst(ink: u32, rows: &[u32]) -> f64 {
        rows.iter()
            .map(|row| contrast_ratio(ink, *row))
            .fold(f64::INFINITY, f64::min)
    }

    /// Every role the kit themes is set, so none falls back to a kit
    /// default (Amp: the kit's light link_uri is 3.91:1 on Classic's
    /// removed row); a misspelt name would be dropped silently.
    #[test]
    fn review_sets_every_role_the_kit_themes() {
        let syntax = syntax(&REVIEW, false, look(crate::design::CLASSIC.light))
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

    /// Hubs 1219, 1223 #10 and 1229 #3, on every built-in colour set in
    /// both modes, for both built-in schemes:
    /// - every syntax ink reads 4.5:1 on the page and on both changed rows
    ///   (Classic keeps Amp's inks as given);
    /// - the + and − inks read 4.5:1 on their rows, the row giving way
    ///   where the scheme's own fill would not;
    /// - a changed word's ink reads 4.5:1 on the word fill over its row.
    ///
    /// Line numbers are measured and printed, not held (they are the
    /// colour set's muted ink, which stays native). `--nocapture` prints
    /// the table.
    #[test]
    fn schemes_read_on_every_built_in_set() {
        for scheme in BUILT_INS {
            for (name, set) in BUILT_IN {
                for dark in [false, true] {
                    let look = look(set.palette(dark));
                    let mode = if dark { "dark" } else { "light" };
                    let given = scheme.fills(dark);
                    let drawn = drawn(scheme, dark, look);
                    let rows = [look[0], drawn.added, drawn.removed];
                    let syntax = readable(scheme, dark, look)
                        .iter()
                        .map(|(role, ink)| {
                            if name == "classic" {
                                let amp =
                                    scheme.inks(dark).iter().find(|(r, _)| r == role).unwrap().1;
                                assert_eq!(*ink, amp, "Classic keeps Amp's {role:?}");
                            }
                            worst(*ink, &rows)
                        })
                        .fold(f64::INFINITY, f64::min);
                    let plus = contrast_ratio(look[3], drawn.added);
                    let minus = contrast_ratio(look[4], drawn.removed);
                    let numbers = worst(look[2], &rows[1..]);
                    let words = [drawn.added_word, drawn.removed_word]
                        .map(|word| contrast_ratio(word_ink(look[1], word), word));
                    println!(
                        "{:12} {name:8} {mode:5} rows +#{:06X}{} -#{:06X}{} words #{:06X} #{:06X} | syntax {syntax:.2} + {plus:.2} - {minus:.2} words {:.2}/{:.2} numbers {numbers:.2}",
                        scheme.name,
                        drawn.added,
                        if drawn.added == diff_schemes::over(given.added, look[0]) { "" } else { "*" },
                        drawn.removed,
                        if drawn.removed == diff_schemes::over(given.removed, look[0]) { "" } else { "*" },
                        drawn.added_word,
                        drawn.removed_word,
                        words[0],
                        words[1],
                    );
                    assert!(syntax >= 4.5, "{} {name} {mode} syntax", scheme.name);
                    assert!(
                        plus >= 4.5 && minus >= 4.5,
                        "{} {name} {mode} signs",
                        scheme.name
                    );
                    assert!(
                        words.iter().all(|w| *w >= 4.5),
                        "{} {name} {mode} words",
                        scheme.name
                    );
                }
            }
        }
    }

    /// The word ink is the text ink where it reads on the fill, and black
    /// or white where it does not.
    #[test]
    fn a_changed_word_keeps_the_text_ink_unless_it_cannot_read() {
        assert_eq!(word_ink(0x1F2328, 0xACEEBB), 0x1F2328);
        assert_eq!(word_ink(0x777777, 0x777777), 0x000000);
        assert_eq!(word_ink(0x888888, 0x202020), 0x888888);
        assert_eq!(word_ink(0x505050, 0x303030), 0xFFFFFF);
    }

    /// "Use app colours" is today's rendering: nothing is laid over the
    /// colour set's own inks and the reader draws no fills of its own.
    #[test]
    fn app_colours_lay_nothing_over_the_look() {
        for (_, set) in BUILT_IN {
            for dark in [false, true] {
                let look = look(set.palette(dark));
                assert!(code_syntax(&ReaderColors::App, dark, look).is_none());
                assert!(line_fills(&ReaderColors::App, dark, look).is_none());
                for colors in [ReaderColors::Review, ReaderColors::BlueOrange] {
                    assert!(code_syntax(&colors, dark, look).is_some());
                    assert!(line_fills(&colors, dark, look).is_some());
                }
            }
        }
        assert_ne!(
            line_fills(
                &ReaderColors::Review,
                false,
                look(crate::design::CLASSIC.light)
            ),
            line_fills(
                &ReaderColors::BlueOrange,
                false,
                look(crate::design::CLASSIC.light)
            )
        );
    }

    #[test]
    fn every_role_has_an_ink_in_both_modes() {
        for scheme in [&REVIEW, &BLUE_ORANGE] {
            for (role, light, dark) in scheme.inks {
                assert_ne!(light, dark, "{role:?}");
            }
            let roles: Vec<Role> = scheme.inks.iter().map(|(role, _, _)| *role).collect();
            for (_, role) in KIT_ROLES {
                assert!(roles.contains(&role));
            }
        }
    }
}
