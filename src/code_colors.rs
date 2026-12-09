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
use prmarmot_local::diff_schemes::{self, Drawn, Resolved, Role, KIT_ROLES};

/// A colour set as the reader sees it: `[background, foreground, muted,
/// success, danger]`.
pub(crate) type Look = [u32; 5];

/// What a scheme draws on one colour set: its rows and word fills, opaque.
pub(crate) fn drawn(scheme: &Resolved, look: Look) -> Drawn {
    let [background, _, _, success, danger] = look;
    diff_schemes::drawn(scheme.fills, background, success, danger)
}

/// The rows syntax inks are drawn on: the page and each changed row.
fn rows(scheme: &Resolved, look: Look) -> [u32; 3] {
    let drawn = drawn(scheme, look);
    [look[0], drawn.added, drawn.removed]
}

/// An ink kept where it reads 4.5:1 on every row, moved toward the text
/// ink just far enough where it does not. For display only: a user file
/// is never rewritten (hub 1223).
fn on_rows(ink: u32, look: Look, rows: &[u32; 3]) -> u32 {
    if crate::design::reads_on_rows(ink, 1.0, rows) {
        ink
    } else {
        crate::design::passing_ink(ink, look[1], rows)
    }
}

/// Each role's ink: kept where it reads 4.5:1 on the page and on both
/// changed rows, moved toward the text ink just far enough where it does
/// not (the rule user colour sets follow, hub 1209 #1).
pub(crate) fn readable(scheme: &Resolved, look: Look) -> [(Role, u32); 8] {
    let rows = rows(scheme, look);
    scheme
        .inks
        .map(|(role, ink)| (role, on_rows(ink, look, &rows)))
}

/// The kit's syntax colours with every role it themes set from
/// [`readable`], upright; then a user file's per-role styles over them,
/// each colour held to the same rule. `None` if the kit no longer reads
/// its own serialised form; a test fails at a bump instead.
fn syntax(scheme: &Resolved, look: Look) -> Option<SyntaxColors> {
    let rows = rows(scheme, look);
    let inks = readable(scheme, look);
    let mut roles: serde_json::Map<String, serde_json::Value> = KIT_ROLES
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
    for (name, style) in &scheme.syntax {
        let Some(serde_json::Value::Object(entry)) = roles.get_mut(name) else {
            continue;
        };
        if let Some(color) = style.color {
            let ink = on_rows(color, look, &rows);
            entry.insert("color".into(), format!("#{ink:06x}").into());
        }
        if let Some(font_style) = &style.font_style {
            entry.insert("font_style".into(), font_style.as_str().into());
        }
        if let Some(weight) = style.font_weight {
            entry.insert("font_weight".into(), weight.into());
        }
    }
    serde_json::from_value(serde_json::Value::Object(roles)).ok()
}

/// The syntax colours a diff scheme lays over the look, or `None` to leave
/// the colour set's own exactly as they are (app colours).
pub(crate) fn code_syntax(scheme: Option<&Resolved>, look: Look) -> Option<SyntaxColors> {
    syntax(scheme?, look)
}

/// The ink of a changed word: the scheme's own (`diff.word.foreground`)
/// or else the text ink, kept where it reads 4.5:1 on the word's fill,
/// else black or white, whichever reads better (hub 1223 #6).
pub(crate) fn word_ink(foreground: u32, chosen: Option<u32>, word: u32) -> u32 {
    let ink = chosen.unwrap_or(foreground);
    crate::design::passing_ink(ink, ink, &[word; 3])
}

/// The fills the reader draws itself, `None` for the app's own (the kit's
/// change wash and the adaptive word fill, exactly as before).
pub(crate) fn line_fills(scheme: Option<&Resolved>, look: Look) -> Option<Drawn> {
    Some(drawn(scheme?, look))
}

/// The Files tree's change-kind letters (hub 1238, ruling 1234): text
/// inks, never a row wash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KindInks {
    pub added: u32,
    pub removed: u32,
    /// M: the app's warning ink.
    pub modified: u32,
    /// R and C: the app's link ink, told apart by letter.
    pub moved: u32,
}

/// The tree's letters: A and D from the chosen diff colours (`base`: a
/// built-in's key, a user scheme's parent's, `None` for the app's own), M
/// warning, R and C link; each held to 4.5:1 on the rail's idle, hover and
/// current rows (`rows`), stepping toward the text ink.
pub(crate) fn kind_inks(
    base: Option<&str>,
    dark: bool,
    app: [u32; 4],
    text: u32,
    rows: &[u32; 3],
) -> KindInks {
    let [success, danger, warning, link] = app;
    let (added, removed) = match (base, dark) {
        (Some("review"), false) => (0x1A7F37, 0xD1242F),
        (Some("review"), true) => (0x3FB950, 0xF85149),
        (Some("blue-orange"), false) => (0x0969DA, 0xBC4C00),
        (Some("blue-orange"), true) => (0x58A6FF, 0xF0883E),
        _ => (success, danger),
    };
    let held = |ink| crate::design::passing_ink(ink, text, rows);
    KindInks {
        added: held(added),
        removed: held(removed),
        modified: held(warning),
        moved: held(link),
    }
}

/// The Files list's three row surfaces as drawn (hub 1245 #3): the rail's
/// background, the hover over it, and the current row's tint over it, each
/// composited with its own alpha.
pub(crate) fn rail_rows(colors: &gpui_component::theme::ThemeColor) -> [u32; 3] {
    let over = |fill| crate::design::over_surface(fill, colors.background);
    [
        crate::design::hex(colors.background),
        over(colors.list_hover),
        over(colors.accent),
    ]
}

/// The current file's stroke in the Files list and on its code header (hub
/// 1318): the theme's primary, stepped toward the text ink until it reads
/// 4.5:1 on the rail's idle, hover and current rows as drawn, past the
/// 3:1 a non-text cue needs.
pub(crate) fn current_stroke(colors: &gpui_component::theme::ThemeColor) -> u32 {
    crate::design::passing_ink(
        crate::design::hex(colors.primary),
        crate::design::hex(colors.foreground),
        &rail_rows(colors),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::BUILT_IN;
    use prmarmot_local::config::ReaderColors;
    use prmarmot_local::diff_schemes::{resolve_built_in, BLUE_ORANGE, BUILT_INS, REVIEW};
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
        let syntax = syntax(
            &resolve_built_in(&REVIEW, false),
            look(crate::design::CLASSIC.light),
        )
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
                    let resolved = resolve_built_in(scheme, dark);
                    let drawn = drawn(&resolved, look);
                    let rows = [look[0], drawn.added, drawn.removed];
                    let syntax = readable(&resolved, look)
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
                        .map(|word| contrast_ratio(word_ink(look[1], None, word), word));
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
        assert_eq!(word_ink(0x1F2328, None, 0xACEEBB), 0x1F2328);
        assert_eq!(word_ink(0x777777, None, 0x777777), 0x000000);
        assert_eq!(word_ink(0x888888, None, 0x202020), 0x888888);
        assert_eq!(word_ink(0x505050, None, 0x303030), 0xFFFFFF);
        // A scheme's own word ink wins where it reads, and gives way where
        // it does not, for display only.
        assert_eq!(word_ink(0x1F2328, Some(0x263A40), 0xA8E2CF), 0x263A40);
        assert_eq!(word_ink(0x1F2328, Some(0xA8E2CF), 0xA8E2CF), 0x000000);
    }

    /// "Use app colours" brings no syntax or fills of its own; Review and
    /// Blue/orange do. That App draws exactly as before holds for the
    /// built-in colour sets only: a user theme's inks are now kept where
    /// they read (review b8ef629 claim 5), so this is no pixel claim.
    #[test]
    fn app_colours_bring_no_syntax_or_fills_of_their_own() {
        let scheme = |colors: &ReaderColors, dark| {
            colors
                .built_in()
                .map(|scheme| resolve_built_in(scheme, dark))
        };
        for (_, set) in BUILT_IN {
            for dark in [false, true] {
                let look = look(set.palette(dark));
                assert!(code_syntax(scheme(&ReaderColors::App, dark).as_ref(), look).is_none());
                assert!(line_fills(scheme(&ReaderColors::App, dark).as_ref(), look).is_none());
                for colors in [ReaderColors::Review, ReaderColors::BlueOrange] {
                    assert!(code_syntax(scheme(&colors, dark).as_ref(), look).is_some());
                    assert!(line_fills(scheme(&colors, dark).as_ref(), look).is_some());
                }
            }
        }
        let classic = look(crate::design::CLASSIC.light);
        assert_ne!(
            line_fills(scheme(&ReaderColors::Review, false).as_ref(), classic),
            line_fills(scheme(&ReaderColors::BlueOrange, false).as_ref(), classic)
        );
    }

    /// Hub 1223: a user file's fills, word ink and per-role styles reach
    /// what the reader draws; a colour that cannot read is moved for
    /// display only, and a style the kit reads (italic, a weight) is kept.
    #[test]
    fn a_user_scheme_draws_what_it_supplies() {
        let text = r##"{ "name": "Sea glass",
            "light": { "palette": {"foam":"#E2F5EF","sea":"#A8E2CF","ink":"#263A40"},
                       "highlight": { "diff.added.background":"$foam",
                                      "diff.added.word.background":"$sea",
                                      "diff.word.foreground":"$ink",
                                      "syntax": {"comment":{"color":"#FFFFFF","font_style":"italic","font_weight":700},
                                                 "keyword":{"color":"$ink"}} } } }"##;
        let scheme = diff_schemes::parse_scheme("sea-glass", "sea-glass.json", text)
            .expect("parses")
            .0;
        let classic = look(crate::design::CLASSIC.light);
        let resolved = scheme.resolve(false);
        let drawn = line_fills(Some(&resolved), classic).unwrap();
        // The file's row, given way just enough for Classic's + to keep
        // 4.5:1 (hub 1229 #3 applies to user files too).
        assert_eq!(
            drawn.added,
            diff_schemes::row_under_sign(0xE2F5EFFF, classic[0], classic[3])
        );
        assert!(contrast_ratio(classic[3], drawn.added) >= 4.5);
        assert_eq!(drawn.added_word, 0xA8E2CF);
        assert_eq!(
            word_ink(classic[1], resolved.word_ink, drawn.added_word),
            0x263A40
        );
        let value = serde_json::to_value(code_syntax(Some(&resolved), classic).unwrap()).unwrap();
        assert_eq!(value["keyword"]["color"], "#263a40ff");
        assert_eq!(value["comment"]["font_style"], "italic");
        assert_eq!(value["comment"]["font_weight"], 700);
        let comment = value["comment"]["color"].as_str().unwrap().to_owned();
        assert_ne!(
            comment, "#ffffffff",
            "white on a light page is moved for display"
        );
        // The dark side has no variant: Review dark, as it ships.
        assert_eq!(
            line_fills(
                Some(&scheme.resolve(true)),
                look(crate::design::CLASSIC.dark)
            ),
            line_fills(
                Some(&resolve_built_in(&REVIEW, true)),
                look(crate::design::CLASSIC.dark)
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

    /// Hub 1238: Review's letters keep their own inks where they read, the
    /// app's warning steps toward the text until it reads, and every ink
    /// reads 4.5:1 on all three rows.
    #[test]
    fn kind_letters_read_on_every_rail_row() {
        use prmarmot_local::themes::contrast_ratio;
        let rows = [0xFFFFFF, 0xF3F4F6, 0xDDF4FF];
        let app = [0x22C55E, 0xEF4444, 0xEAB308, 0x2563EB];
        let review = kind_inks(Some("review"), false, app, 0x1F2328, &rows);
        // D reads as given; A misses 4.5:1 on the blue current row by a
        // hair and steps one notch toward the text.
        assert_eq!(review.removed, 0xD1242F);
        assert_eq!(review.added, 0x1A7E37);
        let own = kind_inks(None, false, app, 0x1F2328, &rows);
        assert_ne!(own.modified, 0xEAB308, "a light yellow is stepped");
        for inks in [review, own] {
            for ink in [inks.added, inks.removed, inks.modified, inks.moved] {
                for row in rows {
                    assert!(contrast_ratio(ink, row) >= 4.5, "{ink:06X} on {row:06X}");
                }
            }
        }
    }

    /// The rows a colour set and skin paint in the Files list.
    fn painted(
        set: &crate::design::ColorSet,
        dark: bool,
        skin: prmarmot_local::config::Skin,
    ) -> gpui_component::theme::ThemeColor {
        let mut t = gpui_component::theme::ThemeColor::default();
        crate::design::paint(&mut t, set.palette(dark));
        crate::design::skin_colors(&mut t, skin);
        t
    }

    /// Hub 1245 #3: on every built-in colour set, skin and appearance, with
    /// the app's colours and each built-in scheme, every change letter reads
    /// 4.5:1 on the rail's idle, hover and current rows as they are drawn.
    #[test]
    fn kind_letters_read_on_the_rows_the_rail_draws() {
        use crate::design::hex;
        use prmarmot_local::config::Skin;
        for (name, set) in BUILT_IN {
            for dark in [false, true] {
                for skin in [Skin::Classic, Skin::Glacier] {
                    let t = painted(set, dark, skin);
                    let rows = rail_rows(&t);
                    let app = [hex(t.success), hex(t.danger), hex(t.warning), hex(t.link)];
                    for base in [None, Some("review"), Some("blue-orange")] {
                        let inks = kind_inks(base, dark, app, hex(t.foreground), &rows);
                        for ink in [inks.added, inks.removed, inks.modified, inks.moved] {
                            for row in rows {
                                assert!(
                                    contrast_ratio(ink, row) >= 4.5,
                                    "{name} {dark} {skin:?} {base:?}: {ink:06X} on {row:06X}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// Hub 1318: the current file's stroke reads at least 3:1 (non-text) on
    /// every row surface the rail draws, in every built-in colour set, skin
    /// and appearance; printed for the report.
    #[test]
    fn the_current_stroke_reads_on_every_rail_row() {
        use prmarmot_local::config::Skin;
        for (name, set) in BUILT_IN {
            for dark in [false, true] {
                for skin in [Skin::Classic, Skin::Glacier] {
                    let t = painted(set, dark, skin);
                    let stroke = current_stroke(&t);
                    let rows = rail_rows(&t);
                    let ratios: Vec<f64> = rows
                        .iter()
                        .map(|row| contrast_ratio(stroke, *row))
                        .collect();
                    println!(
                        "stroke {name} {} {skin:?}: {stroke:06X} idle {:.2} hover {:.2} tint {:.2}",
                        if dark { "dark" } else { "light" },
                        ratios[0],
                        ratios[1],
                        ratios[2]
                    );
                    for ratio in ratios {
                        assert!(
                            ratio >= 3.0,
                            "{name} {dark} {skin:?}: {stroke:06X} {ratio:.2}"
                        );
                    }
                }
            }
        }
    }

    /// Hub 1332 (Amp): the current row's tint is back under its stroke.
    /// On that tinted row, as drawn, the stroke, the file's name and its
    /// change letter read in every built-in colour set, skin and
    /// appearance; printed for the report.
    #[test]
    fn the_current_row_reads_on_its_tint() {
        use crate::design::hex;
        use prmarmot_local::config::Skin;
        for (name, set) in BUILT_IN {
            for dark in [false, true] {
                for skin in [Skin::Classic, Skin::Glacier] {
                    let t = painted(set, dark, skin);
                    let rows = rail_rows(&t);
                    let tint = rows[2];
                    let stroke = contrast_ratio(current_stroke(&t), tint);
                    let file = contrast_ratio(hex(t.foreground), tint);
                    let folder = contrast_ratio(hex(t.muted_foreground), tint);
                    let app = [hex(t.success), hex(t.danger), hex(t.warning), hex(t.link)];
                    let inks = kind_inks(None, dark, app, hex(t.foreground), &rows);
                    let letter =
                        worst(tint, &[inks.added, inks.removed, inks.modified, inks.moved]);
                    println!(
                        "tint {name} {} {skin:?}: row {tint:06X} stroke {stroke:.2} name {file:.2} letter {letter:.2} muted {folder:.2}",
                        if dark { "dark" } else { "light" },
                    );
                    assert!(stroke >= 3.0, "{name} {dark} {skin:?}: stroke {stroke:.2}");
                    assert!(file >= 4.5, "{name} {dark} {skin:?}: name {file:.2}");
                    assert!(letter >= 4.5, "{name} {dark} {skin:?}: letter {letter:.2}");
                }
            }
        }
    }

    /// A translucent hover (a user colour set may give one) is checked over
    /// the rail's surface, not as if it were opaque.
    #[test]
    fn a_translucent_row_fill_is_checked_as_drawn() {
        let mut t = painted(
            &crate::design::CLASSIC,
            false,
            prmarmot_local::config::Skin::Classic,
        );
        t.list_hover = gpui::hsla(0., 0., 0., 0.5);
        t.accent = gpui::hsla(0.6, 1., 0.5, 0.25);
        let rows = rail_rows(&t);
        let surface = crate::design::hex(t.background);
        assert_eq!(
            rows[1],
            prmarmot_local::themes::blend(0x000000, surface, 0.5)
        );
        assert_ne!(rows[1], crate::design::hex(t.list_hover));
        assert_ne!(rows[2], crate::design::hex(t.accent));
    }
}
