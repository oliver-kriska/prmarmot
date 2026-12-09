//! Diff colour schemes for the reader (hub 1223, Oliver approved Amp's
//! design on 2026-12-09): eight syntax inks and the line and word fills of
//! added and removed rows, for light and for dark. The board, the app's
//! colour set and theme files never change; only the reader's diff does.
//!
//! The built-in fills are Primer's diff colours (github.com/primer/primitives,
//! MIT, Copyright (c) 2018 GitHub Inc.); the inks are PR Marmot's own.

use crate::themes::{blend, contrast_ratio, MIN_TEXT_CONTRAST};

/// The roles a scheme colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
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

/// The line and word fills of added and removed rows, as `0xRRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fills {
    pub added: u32,
    pub added_word: u32,
    pub removed: u32,
    pub removed_word: u32,
}

/// A scheme that ships with the app.
#[derive(Debug, PartialEq, Eq)]
pub struct BuiltIn {
    /// Its `reader_colors` value.
    pub key: &'static str,
    /// What Settings calls it.
    pub name: &'static str,
    /// Each role's ink, light then dark.
    pub inks: [(Role, u32, u32); 8],
    pub light: Fills,
    pub dark: Fills,
}

impl BuiltIn {
    /// The fills for one appearance.
    pub fn fills(&self, dark: bool) -> Fills {
        if dark {
            self.dark
        } else {
            self.light
        }
    }

    /// Each role's ink for one appearance.
    pub fn inks(&self, dark: bool) -> [(Role, u32); 8] {
        self.inks
            .map(|(role, light, night)| (role, if dark { night } else { light }))
    }
}

/// "Review": an adapted reading palette, not a copy of any site's.
const REVIEW_INKS: [(Role, u32, u32); 8] = [
    (Role::Plain, 0x22272E, 0xE1E5EB),
    (Role::Keyword, 0xA32935, 0xFFA1A9),
    (Role::Function, 0x6538A1, 0xD9B9FF),
    (Role::Type, 0x824910, 0xF2BB80),
    (Role::Constant, 0x075A96, 0x92C8FC),
    (Role::String, 0x12466B, 0xA4D9D0),
    (Role::Comment, 0x505861, 0xB3BCC6),
    (Role::Attribute, 0x694B1C, 0xDCC69B),
];

pub const REVIEW: BuiltIn = BuiltIn {
    key: "review",
    name: "Review",
    inks: REVIEW_INKS,
    // Primer (MIT): diffBlob addition/deletion line and word fills.
    light: Fills {
        added: 0xDAFBE1FF,
        added_word: 0xACEEBBFF,
        removed: 0xFFEBE9FF,
        removed_word: 0xFFCECBFF,
    },
    dark: Fills {
        added: 0x2EA04326,
        added_word: 0x2EA04366,
        removed: 0xF851491A,
        removed_word: 0xF8514966,
    },
};

pub const BLUE_ORANGE: BuiltIn = BuiltIn {
    key: "blue-orange",
    name: "Blue/orange",
    inks: REVIEW_INKS,
    // Primer (MIT): the colour-blind diff fills.
    light: Fills {
        added: 0xDDF4FFFF,
        added_word: 0xB6E3FFFF,
        removed: 0xFFF1E5FF,
        removed_word: 0xFFD8B5FF,
    },
    dark: Fills {
        added: 0x388BFD26,
        added_word: 0x388BFD66,
        removed: 0xDB6D2826,
        removed_word: 0xDB6D2866,
    },
};

/// Every built-in scheme, in the order Settings lists them.
pub const BUILT_INS: [&BuiltIn; 2] = [&REVIEW, &BLUE_ORANGE];

/// The built-in scheme with this key, ignoring case.
pub fn built_in(key: &str) -> Option<&'static BuiltIn> {
    BUILT_INS
        .into_iter()
        .find(|scheme| scheme.key.eq_ignore_ascii_case(key.trim()))
}

/// Every syntax role gpui-component 0.13 themes (`SyntaxColors`, by its
/// serialised name: `comment_doc` has no dot there), and the role that
/// draws it.
pub const KIT_ROLES: [(&str, Role); 41] = [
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
    ("text.literal", Role::String),
    ("title", Role::Function),
    ("type", Role::Type),
    ("variable", Role::Plain),
    ("variable.special", Role::Keyword),
    ("variant", Role::Constant),
    ("text.code.span", Role::String),
];

/// `fill` (`0xRRGGBBAA`) as drawn over the opaque `surface` (`0xRRGGBB`).
pub fn over(fill: u32, surface: u32) -> u32 {
    blend(fill >> 8, surface, f64::from(fill & 0xFF) / 255.0)
}

/// The row a line fill draws on `background`, moved toward the background
/// just far enough, in 1 % steps, that the row's `sign` ink keeps 4.5:1 on
/// it (hub 1229 #3: the fill gives way, never the sign or a board ink).
pub fn row_under_sign(fill: u32, background: u32, sign: u32) -> u32 {
    let row = over(fill, background);
    (0..=100)
        .map(|step| blend(background, row, f64::from(step) / 100.0))
        .find(|row| contrast_ratio(sign, *row) >= MIN_TEXT_CONTRAST)
        .unwrap_or(background)
}

/// What one appearance of a scheme draws on one colour set, every fill
/// opaque: the rows, and the word fills over them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub added: u32,
    pub added_word: u32,
    pub removed: u32,
    pub removed_word: u32,
}

/// `fills` on a colour set's `background`, with its `success` and `danger`
/// sign inks.
pub fn drawn(fills: Fills, background: u32, success: u32, danger: u32) -> Drawn {
    let added = row_under_sign(fills.added, background, success);
    let removed = row_under_sign(fills.removed, background, danger);
    Drawn {
        added,
        added_word: over(fills.added_word, added),
        removed,
        removed_word: over(fills.removed_word, removed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fill_is_drawn_over_its_surface() {
        assert_eq!(over(0xDDF4FFFF, 0xFFFFFF), 0xDDF4FF);
        assert_eq!(over(0x00000000, 0x123456), 0x123456);
        // Primer's dark added line: 15 % green over a near-black page.
        assert_eq!(over(0x2EA04326, 0x0D1117), 0x12261E);
    }

    /// Amp's arithmetic: Classic light's + ink on Blue/orange's row is
    /// 4.464:1, so the row gives way just enough (#DFF6FF is 4.538:1).
    #[test]
    fn a_row_gives_way_to_its_sign() {
        assert!(contrast_ratio(0x1A7F37, 0xDDF4FF) < 4.5);
        let row = row_under_sign(0xDDF4FFFF, 0xFFFFFF, 0x1A7F37);
        assert!(contrast_ratio(0x1A7F37, row) >= 4.5);
        assert_ne!(row, 0xFFFFFF, "still a blue row");
        // A row the sign already reads on is kept as it is.
        assert_eq!(row_under_sign(0xDAFBE1FF, 0xFFFFFF, 0x116329), 0xDAFBE1);
    }

    #[test]
    fn built_ins_are_found_by_key_and_share_the_review_inks() {
        assert_eq!(built_in("Review"), Some(&REVIEW));
        assert_eq!(built_in(" blue-orange "), Some(&BLUE_ORANGE));
        assert_eq!(built_in("app"), None);
        assert_eq!(REVIEW.inks, BLUE_ORANGE.inks);
        for scheme in BUILT_INS {
            for dark in [false, true] {
                let fills = scheme.fills(dark);
                assert_ne!(fills.added, fills.removed, "{}", scheme.name);
            }
        }
    }
}
