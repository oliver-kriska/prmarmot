//! Diff colour schemes for the reader (hub 1223, Oliver approved Amp's
//! design on 2026-12-09): eight syntax inks and the line and word fills of
//! added and removed rows, for light and for dark. The board, the app's
//! colour set and theme files never change; only the reader's diff does.
//!
//! The built-in fills are Primer's diff colours (github.com/primer/primitives,
//! MIT, Copyright (c) 2018 GitHub Inc.); the inks are PR Marmot's own.

use std::path::{Path, PathBuf};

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

// ---------------------------------------------------------------------
// User schemes: standalone files in `themes/diffs/*.json` (hub 1223 #3).
// ---------------------------------------------------------------------

/// Scheme files read from the folder at most; the rest are named.
pub const MAX_SCHEME_FILES: usize = 32;
/// A scheme file larger than this is ignored (a full one is ~3 KiB).
pub const MAX_SCHEME_BYTES: u64 = 64 * 1024;
/// Palette entries one variant keeps; the rest are named.
pub const MAX_PALETTE_ENTRIES: usize = 64;
/// A scheme's name, a palette name or a `user:` file name, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Problem lines one file gives at most, the last saying how many more.
pub const MAX_PROBLEMS_PER_FILE: usize = 16;
/// A problem line's length at most, in characters; a key it echoes is cut
/// first (review 0c5ed7a M4).
pub const MAX_PROBLEM_CHARS: usize = 160;
/// An echoed key's length at most, in characters.
const MAX_KEY_CHARS: usize = 40;

/// Why a file stem can't be a `user:` choice, or `None` when it can. One
/// rule for the folder's listing and the config (review 0c5ed7a M2): a
/// stem the config would refuse is never offered, so a choice that saves
/// always reads back after a restart.
pub fn stem_problem(stem: &str) -> Option<String> {
    let why = if stem.is_empty() {
        "the name is empty".to_owned()
    } else if stem.starts_with('.') {
        "the name is hidden".to_owned()
    } else if stem != stem.trim() {
        "the name starts or ends with a space".to_owned()
    } else if stem.chars().count() > MAX_NAME_CHARS {
        format!("the name is longer than {MAX_NAME_CHARS} characters")
    } else if stem.contains(['/', '\\']) || stem.chars().any(char::is_control) {
        "the name has a slash or a control character".to_owned()
    } else {
        return None;
    };
    Some(why)
}

/// The folder user schemes live in: `themes/diffs` beside `config.toml`.
pub fn schemes_dir() -> PathBuf {
    crate::themes::themes_dir().join("diffs")
}

/// A syntax style a file sets for one kit role, as the kit reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    /// `0xRRGGBB`.
    pub color: Option<u32>,
    pub font_style: Option<String>,
    pub font_weight: Option<u16>,
}

/// What one variant of a file sets; everything it leaves out is its
/// parent's. Fills are `0xRRGGBBAA`, the word ink `0xRRGGBB`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    pub added: Option<u32>,
    pub added_word: Option<u32>,
    pub removed: Option<u32>,
    pub removed_word: Option<u32>,
    pub word_ink: Option<u32>,
    /// Kit role name and style, in file order.
    pub syntax: Vec<(String, Style)>,
}

/// One scheme file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserScheme {
    /// The file name without `.json`: what `reader_colors = "user:…"` names.
    pub stem: String,
    /// The file name, for problem lines.
    pub file: String,
    pub name: String,
    pub parent: &'static BuiltIn,
    pub light: Option<Overrides>,
    pub dark: Option<Overrides>,
}

/// What the reader draws with in one appearance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub inks: [(Role, u32); 8],
    pub fills: Fills,
    /// The ink inside a changed word, when the scheme sets one; else the
    /// text ink.
    pub word_ink: Option<u32>,
    /// Per-role styles laid over the eight inks.
    pub syntax: Vec<(String, Style)>,
}

/// A built-in scheme for one appearance.
pub fn resolve_built_in(scheme: &BuiltIn, dark: bool) -> Resolved {
    Resolved {
        inks: scheme.inks(dark),
        fills: scheme.fills(dark),
        word_ink: None,
        syntax: Vec::new(),
    }
}

impl UserScheme {
    /// The parent for this appearance, then only what the file supplies.
    pub fn resolve(&self, dark: bool) -> Resolved {
        let mut resolved = resolve_built_in(self.parent, dark);
        let Some(own) = (if dark { &self.dark } else { &self.light }) else {
            return resolved;
        };
        let fills = &mut resolved.fills;
        for (value, slot) in [
            (own.added, &mut fills.added),
            (own.added_word, &mut fills.added_word),
            (own.removed, &mut fills.removed),
            (own.removed_word, &mut fills.removed_word),
        ] {
            if let Some(value) = value {
                *slot = value;
            }
        }
        resolved.word_ink = own.word_ink;
        resolved.syntax = own.syntax.clone();
        resolved
    }

    /// How Settings lists it: `Sea glass · light only` when one-sided.
    pub fn label(&self) -> String {
        match (&self.light, &self.dark) {
            (Some(_), None) => format!("{} · light only", self.name),
            (None, Some(_)) => format!("{} · dark only", self.name),
            _ => self.name.clone(),
        }
    }

    /// Said in Settings when the appearance on screen has no variant.
    pub fn missing_variant(&self, dark: bool) -> Option<String> {
        let own = if dark { &self.dark } else { &self.light };
        own.is_none().then(|| {
            let mode = if dark { "dark" } else { "light" };
            format!("No {mode} variant. Using {} {mode}.", self.parent.name)
        })
    }
}

/// Every scheme in the folder, and one line per problem (said where theme
/// file problems are).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SchemeListing {
    pub schemes: Vec<UserScheme>,
    pub problems: Vec<String>,
}

impl SchemeListing {
    /// The scheme a `user:<stem>` value names.
    pub fn find(&self, stem: &str) -> Option<&UserScheme> {
        self.schemes.iter().find(|scheme| scheme.stem == stem)
    }

    /// Drop the schemes whose name is one the caller already shows (a
    /// front end's own choice, "Use app colours" say), each with a problem
    /// line naming its file: two choices must never read the same.
    pub fn reserve(&mut self, names: &[&str]) {
        let problems = &mut self.problems;
        self.schemes.retain(|scheme| {
            let taken = names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&scheme.name));
            if taken {
                problems.push(name_taken(&scheme.file, &scheme.name));
            }
            !taken
        });
    }
}

/// A scheme named like a choice Settings already lists.
fn name_taken(file: &str, name: &str) -> String {
    format!("ignoring diff colours {file}: {name:?} is the name of a built-in choice")
}

/// The schemes in [`schemes_dir`]; a missing folder is an empty listing.
pub fn list_schemes() -> SchemeListing {
    list_schemes_in(&schemes_dir())
}

/// The schemes in `dir`: every `.json` file in name order, at most
/// [`MAX_SCHEME_FILES`].
pub fn list_schemes_in(dir: &Path) -> SchemeListing {
    let mut listing = SchemeListing::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return listing;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        // Hidden files (a dot first, macOS `._x.json` copies) are skipped.
        .filter(|path| {
            !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort();
    if files.len() > MAX_SCHEME_FILES {
        listing.problems.push(format!(
            "ignoring {} diff colour files past the first {MAX_SCHEME_FILES} in {}",
            files.len() - MAX_SCHEME_FILES,
            dir.display()
        ));
        files.truncate(MAX_SCHEME_FILES);
    }
    for path in files {
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(why) = stem_problem(&stem) {
            listing
                .problems
                .push(format!("ignoring diff colours {file}: {why}"));
            continue;
        }
        match read_scheme(&path).and_then(|text| parse_scheme(&stem, &file, &text)) {
            Ok((scheme, problems)) => {
                listing.problems.extend(problems);
                if BUILT_INS
                    .iter()
                    .any(|built_in| built_in.name.eq_ignore_ascii_case(&scheme.name))
                {
                    listing.problems.push(name_taken(&file, &scheme.name));
                } else if listing
                    .schemes
                    .iter()
                    .any(|known| known.name.eq_ignore_ascii_case(&scheme.name))
                {
                    listing.problems.push(format!(
                        "ignoring diff colours {file}: {:?} is already loaded",
                        scheme.name
                    ));
                } else {
                    listing.schemes.push(scheme);
                }
            }
            Err(problem) => listing
                .problems
                .push(format!("ignoring diff colours {file}: {problem}")),
        }
    }
    listing
}

fn read_scheme(path: &Path) -> Result<String, String> {
    let bytes = crate::bounded_read::read_regular(path, MAX_SCHEME_BYTES)?;
    String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_owned())
}

/// One file's text: the scheme and its problems, or why it is refused.
/// A problem names the file, the key and why; that value is the parent's.
pub fn parse_scheme(
    stem: &str,
    file: &str,
    text: &str,
) -> Result<(UserScheme, Vec<String>), String> {
    use serde_json::Value;
    // serde_json stops at 128 levels of nesting: an error, never a panic.
    // A byte-order mark some editors write is not part of the JSON.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let object = value.as_object().ok_or("not a JSON object")?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("no \"name\"")?;
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("a name longer than {MAX_NAME_CHARS} characters"));
    }
    let mut problems = Vec::new();
    let parent = match object.get("inherits") {
        None => &REVIEW,
        Some(value) => match value.as_str().and_then(built_in) {
            Some(parent) => parent,
            None => {
                problems.push(format!(
                    "{file}: inherits {}: use review or blue-orange; using review",
                    one_line(value)
                ));
                &REVIEW
            }
        },
    };
    let mut variant = |mode: &str| {
        object
            .get(mode)
            .map(|value| overrides(file, mode, value, &mut problems))
    };
    let (light, dark) = (variant("light"), variant("dark"));
    if light.is_none() && dark.is_none() {
        return Err("neither \"light\" nor \"dark\"".into());
    }
    if problems.len() > MAX_PROBLEMS_PER_FILE {
        let more = problems.len() - (MAX_PROBLEMS_PER_FILE - 1);
        problems.truncate(MAX_PROBLEMS_PER_FILE - 1);
        problems.push(format!("{file}: …and {more} more"));
    }
    let scheme = UserScheme {
        stem: stem.to_owned(),
        file: file.to_owned(),
        name: name.to_owned(),
        parent,
        light,
        dark,
    };
    Ok((scheme, problems))
}

const WORD_INK_KEY: &str = "diff.word.foreground";

/// One variant's palette and highlight.
fn overrides(
    file: &str,
    mode: &str,
    value: &serde_json::Value,
    problems: &mut Vec<String>,
) -> Overrides {
    use serde_json::Value;
    let mut out = Overrides::default();
    let Some(variant) = value.as_object() else {
        problems.push(format!("{file}: {mode}: not a JSON object"));
        return out;
    };
    let mut say = |key: &str, why: String| {
        problems.push(cut(
            &format!("{file}: {mode} {}: {why}", cut(key, MAX_KEY_CHARS)),
            MAX_PROBLEM_CHARS,
        ))
    };
    // The palette: literal colours only, local to this variant.
    let mut palette: Vec<(&str, u32)> = Vec::new();
    if let Some(entries) = variant.get("palette").and_then(Value::as_object) {
        for (count, (name, value)) in entries.iter().enumerate() {
            if count == MAX_PALETTE_ENTRIES {
                say(
                    "palette",
                    format!(
                        "ignoring {} entries past the first {MAX_PALETTE_ENTRIES}",
                        entries.len() - count
                    ),
                );
                break;
            }
            let key = format!("palette {name}");
            match value.as_str() {
                Some(text) if text.trim_start().starts_with('$') => {
                    say(&key, "a palette entry is a colour, not a reference".into())
                }
                Some(text) => match parse_rgba(text) {
                    Some(colour) if name.chars().count() <= MAX_NAME_CHARS => {
                        palette.push((name.as_str(), colour))
                    }
                    Some(_) => say(
                        &key,
                        format!("a name longer than {MAX_NAME_CHARS} characters"),
                    ),
                    None => say(
                        &key,
                        format!("{} is not #RRGGBB or #RRGGBBAA", one_line(value)),
                    ),
                },
                None => say(
                    &key,
                    format!("{} is not #RRGGBB or #RRGGBBAA", one_line(value)),
                ),
            }
        }
    }
    // A value: a literal colour, or one hop into the palette.
    let colour = |value: &Value| -> Result<u32, String> {
        let text = value
            .as_str()
            .ok_or_else(|| format!("{} is not #RRGGBB or #RRGGBBAA", one_line(value)))?;
        match text.trim().strip_prefix('$') {
            Some(name) => palette
                .iter()
                .find(|(each, _)| *each == name)
                .map(|(_, colour)| *colour)
                .ok_or_else(|| format!("${name} is not in the {mode} palette")),
            None => parse_rgba(text)
                .ok_or_else(|| format!("{} is not #RRGGBB or #RRGGBBAA", one_line(value))),
        }
    };
    let Some(highlight) = variant.get("highlight") else {
        return out;
    };
    let Some(highlight) = highlight.as_object() else {
        say("highlight", "not a JSON object".into());
        return out;
    };
    for (key, value) in highlight {
        let slot = match key.as_str() {
            "diff.added.background" => Some(&mut out.added),
            "diff.added.word.background" => Some(&mut out.added_word),
            "diff.removed.background" => Some(&mut out.removed),
            "diff.removed.word.background" => Some(&mut out.removed_word),
            _ => None,
        };
        if let Some(slot) = slot {
            match colour(value) {
                Ok(colour) => *slot = Some(colour),
                Err(why) => say(key, why),
            }
        } else if key == WORD_INK_KEY {
            match colour(value) {
                // An ink is drawn opaque: any alpha is dropped.
                Ok(colour) => out.word_ink = Some(colour >> 8),
                Err(why) => say(key, why),
            }
        } else if key == "syntax" {
            let Some(roles) = value.as_object() else {
                say("syntax", "not a JSON object".into());
                continue;
            };
            for (role, style) in roles {
                let key = format!("syntax {role}");
                if !KIT_ROLES.iter().any(|(name, _)| name == role) {
                    say(&key, "not a syntax role".into());
                    continue;
                }
                let Some(style) = style.as_object() else {
                    say(&key, "not a JSON object".into());
                    continue;
                };
                let mut parsed = Style::default();
                if let Some(value) = style.get("color") {
                    match colour(value) {
                        Ok(colour) => parsed.color = Some(colour >> 8),
                        Err(why) => say(&format!("syntax {role}.color"), why),
                    }
                }
                if let Some(value) = style.get("font_style") {
                    match value.as_str() {
                        // The kit's own words; anything else would make it
                        // refuse the whole syntax table.
                        Some(word @ ("normal" | "italic" | "underline")) => {
                            parsed.font_style = Some(word.to_owned())
                        }
                        _ => say(
                            &format!("syntax {role}.font_style"),
                            format!("{}: use normal, italic or underline", one_line(value)),
                        ),
                    }
                }
                if let Some(value) = style.get("font_weight") {
                    match value
                        .as_u64()
                        .filter(|w| (100..=900).contains(w) && w % 100 == 0)
                    {
                        Some(weight) => parsed.font_weight = Some(weight as u16),
                        None => say(
                            &format!("syntax {role}.font_weight"),
                            format!("{}: use 100, 200 … 900", one_line(value)),
                        ),
                    }
                }
                if parsed != Style::default() {
                    out.syntax.push((role.clone(), parsed));
                }
            }
        } else {
            // Hunk band, line numbers, signs and anything else: deferred
            // or unknown; named, never fatal (hub 1223 #4).
            say(key, "not supported in this version".into());
        }
    }
    out
}

/// `#RRGGBB` (opaque) or `#RRGGBBAA` as `0xRRGGBBAA`.
pub fn parse_rgba(text: &str) -> Option<u32> {
    let digits = text.trim().strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16)
            .ok()
            .map(|rgb| (rgb << 8) | 0xFF),
        8 => u32::from_str_radix(digits, 16).ok(),
        _ => None,
    }
}

/// `text` cut to `max` characters, the cut shown by "…".
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max.saturating_sub(1)) {
        Some((at, _)) if text.chars().count() > max => format!("{}…", &text[..at]),
        _ => text.to_owned(),
    }
}

/// A JSON value as a short quoted line for a problem.
fn one_line(value: &serde_json::Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEA: &str = r##"{
      "name": "Sea glass", "inherits": "review",
      "light": {
        "palette": {"foam": "#E2F5EF", "sea": "#A8E2CF", "sand": "#FFF1E5", "clay": "#FFD8B5", "ink": "#263A40"},
        "highlight": {
          "diff.added.background": "$foam", "diff.added.word.background": "$sea",
          "diff.removed.background": "$sand", "diff.removed.word.background": "$clay",
          "diff.word.foreground": "$ink",
          "syntax": {"comment": {"color": "$ink"}, "comment_doc": {"color": "$ink", "font_style": "italic"}}
        }
      }
    }"##;

    fn parsed(text: &str) -> (UserScheme, Vec<String>) {
        parse_scheme("sea-glass", "sea-glass.json", text).expect("read")
    }

    #[test]
    fn built_ins_resolve_per_appearance() {
        let light = resolve_built_in(&BLUE_ORANGE, false);
        let dark = resolve_built_in(&BLUE_ORANGE, true);
        assert_eq!(light.fills, BLUE_ORANGE.light);
        assert_eq!(dark.fills, BLUE_ORANGE.dark);
        assert_eq!(dark.inks, BLUE_ORANGE.inks(true));
        assert_eq!(light.word_ink, None);
        assert!(light.syntax.is_empty());
    }

    /// Hub 1223 #3: the parent for the active appearance, then only the
    /// fields the file supplies; no cascade from one fill to another.
    #[test]
    fn a_file_overlays_only_what_it_supplies() {
        let (scheme, problems) = parsed(SEA);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(scheme.name, "Sea glass");
        let light = scheme.resolve(false);
        assert_eq!(light.fills.added, 0xE2F5EFFF);
        assert_eq!(light.fills.removed_word, 0xFFD8B5FF);
        assert_eq!(light.word_ink, Some(0x263A40));
        assert_eq!(
            light.inks,
            REVIEW.inks(false),
            "inks it leaves out are Review's"
        );
        assert_eq!(
            light.syntax,
            [
                (
                    "comment".to_owned(),
                    Style {
                        color: Some(0x263A40),
                        ..Style::default()
                    }
                ),
                (
                    "comment_doc".to_owned(),
                    Style {
                        color: Some(0x263A40),
                        font_style: Some("italic".into()),
                        font_weight: None
                    }
                ),
            ]
        );
        // One fill set: the others stay the parent's, nothing derived.
        let (one, _) = parsed(
            r##"{"name": "One", "inherits": "blue-orange",
            "dark": {"highlight": {"diff.added.background": "#11223344"}}}"##,
        );
        let dark = one.resolve(true);
        assert_eq!(dark.fills.added, 0x11223344);
        assert_eq!(dark.fills.added_word, BLUE_ORANGE.dark.added_word);
        assert_eq!(dark.fills.removed, BLUE_ORANGE.dark.removed);
    }

    /// A one-sided file: listed as such; the other appearance is the
    /// inherited built-in for that appearance, never an inversion.
    #[test]
    fn a_one_sided_file_says_so_and_uses_its_parent_for_the_other() {
        let (scheme, _) = parsed(SEA);
        assert_eq!(scheme.label(), "Sea glass · light only");
        assert_eq!(scheme.missing_variant(false), None);
        assert_eq!(
            scheme.missing_variant(true).as_deref(),
            Some("No dark variant. Using Review dark.")
        );
        assert_eq!(scheme.resolve(true), resolve_built_in(&REVIEW, true));
        let (both, _) = parsed(r##"{"name": "Both", "light": {}, "dark": {}}"##);
        assert_eq!(both.label(), "Both");
        assert_eq!(both.missing_variant(true), None);
    }

    /// `$name` is one hop into the variant's own palette. A palette entry
    /// naming another, an unknown name or a bad colour is named with its
    /// key and falls back to the parent's value; the file is still used.
    #[test]
    fn references_are_one_hop_and_failures_fall_back() {
        let (scheme, problems) = parse_scheme("odd", "odd.json", r##"{"name": "Odd", "light": {
            "palette": {"a": "#102030", "b": "$a", "c": "red"},
            "highlight": {
              "diff.added.background": "$b",
              "diff.removed.background": "$nope",
              "diff.added.word.background": "#12345",
              "diff.removed.word.background": "$a",
              "diff.hunk.background": "#FFFFFF",
              "editor.background": "#FFFFFF",
              "syntax": {"keyword": {"color": "$a"}, "nonsense": {"color": "#000000"}, "string": {"color": 3}}
            }}}"##).expect("read");
        let light = scheme.resolve(false);
        assert_eq!(light.fills.removed_word, 0x102030FF, "one hop works");
        assert_eq!(light.fills.added, REVIEW.light.added);
        assert_eq!(light.fills.removed, REVIEW.light.removed);
        assert_eq!(light.fills.added_word, REVIEW.light.added_word);
        assert_eq!(
            light.syntax,
            [(
                "keyword".to_owned(),
                Style {
                    color: Some(0x102030),
                    ..Style::default()
                }
            )]
        );
        let said = problems.join("\n");
        for part in [
            "odd.json: light palette b: a palette entry is a colour, not a reference",
            "odd.json: light palette c: \"red\" is not #RRGGBB or #RRGGBBAA",
            "odd.json: light diff.added.background: $b is not in the light palette",
            "odd.json: light diff.removed.background: $nope is not in the light palette",
            "odd.json: light diff.added.word.background: \"#12345\" is not #RRGGBB or #RRGGBBAA",
            "odd.json: light diff.hunk.background: not supported in this version",
            "odd.json: light editor.background: not supported in this version",
            "odd.json: light syntax nonsense: not a syntax role",
            "odd.json: light syntax string.color: 3 is not #RRGGBB or #RRGGBBAA",
        ] {
            assert!(said.contains(part), "missing {part:?} in\n{said}");
        }
    }

    #[test]
    fn a_file_without_a_name_or_variant_is_refused_and_inherits_names_built_ins() {
        let refuse = |text: &str| parse_scheme("x", "x.json", text).unwrap_err();
        assert_eq!(refuse("[]"), "not a JSON object");
        assert_eq!(refuse(r#"{"light": {}}"#), "no \"name\"");
        assert_eq!(refuse(r#"{"name": "  ", "light": {}}"#), "no \"name\"");
        assert_eq!(refuse(r#"{"name": "N"}"#), "neither \"light\" nor \"dark\"");
        assert!(refuse("{").starts_with("not JSON"));
        let long = format!(
            r#"{{"name": "{}", "light": {{}}}}"#,
            "n".repeat(MAX_NAME_CHARS + 1)
        );
        assert_eq!(
            refuse(&long),
            format!("a name longer than {MAX_NAME_CHARS} characters")
        );
        let (scheme, problems) = parse_scheme(
            "x",
            "x.json",
            r#"{"name": "N", "inherits": "user:other", "light": {}}"#,
        )
        .unwrap();
        assert_eq!(scheme.parent, &REVIEW);
        assert_eq!(
            problems,
            ["x.json: inherits \"user:other\": use review or blue-orange; using review"]
        );
    }

    #[test]
    fn a_palette_past_its_bound_keeps_the_first_entries() {
        let entries: Vec<String> = (0..MAX_PALETTE_ENTRIES + 3)
            .map(|i| format!(r##""c{i:03}": "#000000""##))
            .collect();
        let text = format!(
            r##"{{"name": "Big", "light": {{"palette": {{{}}}, "highlight": {{"diff.added.background": "$c{:03}"}}}}}}"##,
            entries.join(","),
            MAX_PALETTE_ENTRIES + 1
        );
        let (scheme, problems) = parse_scheme("big", "big.json", &text).unwrap();
        assert_eq!(scheme.resolve(false).fills.added, REVIEW.light.added);
        assert!(
            problems
                .iter()
                .any(|p| p.contains(&format!("past the first {MAX_PALETTE_ENTRIES}"))),
            "{problems:?}"
        );
    }

    /// Hub 1260 (review 0c5ed7a nit): a scheme named like a built-in, or
    /// like a choice the front end shows itself, is named and left out,
    /// rather than silently missing from the picker.
    #[test]
    fn a_scheme_named_like_a_built_in_choice_is_named() {
        let dir =
            std::env::temp_dir().join(format!("prmarmot-schemes-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a-review.json"),
            SEA.replace("Sea glass", "review"),
        )
        .unwrap();
        std::fs::write(
            dir.join("b-app.json"),
            SEA.replace("Sea glass", "Use App Colours"),
        )
        .unwrap();
        std::fs::write(dir.join("c-sea.json"), SEA).unwrap();
        let mut listing = list_schemes_in(&dir);
        assert!(listing.find("a-review").is_none());
        assert!(listing.problems.contains(
            &"ignoring diff colours a-review.json: \"review\" is the name of a built-in choice"
                .to_owned()
        ));
        assert!(
            listing.find("b-app").is_some(),
            "local does not know the app's own label"
        );
        listing.reserve(&["Use app colours"]);
        assert!(listing.find("b-app").is_none());
        assert!(listing.problems.contains(
            &"ignoring diff colours b-app.json: \"Use App Colours\" is the name of a built-in choice"
                .to_owned()
        ));
        assert!(listing.find("c-sea").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hub 1223 #9: user data never panics the app. Non-UTF-8, a huge
    /// file, deep nesting, a duplicate name and too many files are each
    /// named; the rest of the folder still loads.
    #[test]
    fn a_folder_of_bad_files_is_named_and_the_good_ones_load() {
        let dir = std::env::temp_dir().join(format!("prmarmot-schemes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a-sea.json"), SEA).unwrap();
        std::fs::write(dir.join("b-bytes.json"), [0xFF, 0xFE, b'{']).unwrap();
        std::fs::write(
            dir.join("c-huge.json"),
            vec![b' '; MAX_SCHEME_BYTES as usize + 1],
        )
        .unwrap();
        std::fs::write(dir.join("d-deep.json"), "[".repeat(60_000)).unwrap();
        std::fs::write(dir.join("e-twin.json"), SEA.replace("light", "dark")).unwrap();
        std::fs::write(dir.join("notes.txt"), "not a scheme").unwrap();
        std::fs::create_dir_all(dir.join("f-folder.json")).unwrap();
        #[cfg(unix)]
        {
            let made = std::process::Command::new("mkfifo")
                .arg(dir.join("g-pipe.json"))
                .status()
                .expect("mkfifo");
            assert!(made.success());
            std::os::unix::fs::symlink("/dev/zero", dir.join("h-zero.json")).unwrap();
        }
        let listing = list_schemes_in(&dir);
        assert_eq!(listing.schemes.len(), 1, "{:?}", listing.problems);
        assert_eq!(
            listing.find("a-sea").map(|s| s.name.as_str()),
            Some("Sea glass")
        );
        assert!(listing.find("e-twin").is_none());
        let said = listing.problems.join("\n");
        for part in [
            "b-bytes.json",
            "c-huge.json",
            "d-deep.json",
            "e-twin.json: \"Sea glass\" is already loaded",
            "f-folder.json: not a regular file",
            #[cfg(unix)]
            "g-pipe.json: not a regular file",
            #[cfg(unix)]
            "h-zero.json: not a regular file",
        ] {
            assert!(said.contains(part), "missing {part:?} in\n{said}");
        }
        for i in 0..MAX_SCHEME_FILES {
            std::fs::write(
                dir.join(format!("z{i:02}.json")),
                r#"{"name": "Z", "light": {}}"#.replace('Z', &format!("Z{i}")),
            )
            .unwrap();
        }
        // Review 0c5ed7a, weak tests: exactly the first 32 files by name are
        // read; the good ones among them load, the rest are counted.
        let listing = list_schemes_in(&dir);
        let before_z = if cfg!(unix) { 8 } else { 6 };
        let read_z = MAX_SCHEME_FILES - before_z;
        assert_eq!(listing.schemes.len(), 1 + read_z, "{:?}", listing.problems);
        assert!(listing.find(&format!("z{:02}", read_z - 1)).is_some());
        assert!(listing.find(&format!("z{read_z:02}")).is_none());
        assert!(listing.problems.iter().any(|p| p.contains(&format!(
            "ignoring {} diff colour files past the first {MAX_SCHEME_FILES}",
            MAX_SCHEME_FILES - read_z
        ))));
        assert_eq!(
            list_schemes_in(&dir.join("missing")),
            SchemeListing::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review 0c5ed7a M2: one rule for the folder and the config. Every
    /// file the folder lists can be saved as `user:<stem>` and read back;
    /// a name the config would refuse is named, a hidden file skipped.
    #[test]
    fn every_listed_file_is_one_the_config_reads_back() {
        let dir = std::env::temp_dir().join(format!("prmarmot-stems-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let long = "s".repeat(MAX_NAME_CHARS + 1);
        for (stem, name) in [
            ("sea-glass", "Sea glass"),
            (".mine", "Mine"),
            ("._sea-glass", "Apple double"),
            ("Sea ", "Trailing"),
            (" Sea", "Leading"),
            (long.as_str(), "Long"),
            ("a\\b", "Backslash"),
            ("tab\tbed", "Tab"),
        ] {
            std::fs::write(
                dir.join(format!("{stem}.json")),
                format!(r#"{{"name": "{name}", "light": {{}}}}"#),
            )
            .unwrap();
        }
        let listing = list_schemes_in(&dir);
        let stems: Vec<&str> = listing.schemes.iter().map(|s| s.stem.as_str()).collect();
        assert_eq!(stems, ["sea-glass"], "{:?}", listing.problems);
        for stem in &stems {
            let file: crate::config::FileConfig =
                toml::from_str(&format!("reader_colors = \"user:{stem}\"")).unwrap();
            assert_eq!(
                crate::config::reader_colors(&file),
                crate::config::ReaderColors::User((*stem).to_owned())
            );
        }
        let said = listing.problems.join("\n");
        assert!(
            !said.contains("._sea-glass") && !said.contains(".mine"),
            "{said}"
        );
        for file in [
            "Sea .json",
            " Sea.json",
            "a\\b.json",
            "tab\tbed.json",
            &format!("{long}.json"),
        ] {
            assert!(said.contains(file), "{file:?} not named in\n{said}");
        }
        assert_eq!(listing.problems.len(), 5, "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review 0c5ed7a M4: a file full of unsupported keys, one of them
    /// huge, gives a bounded number of short lines.
    #[test]
    fn a_file_of_bad_keys_gives_few_short_lines() {
        let mut keys: Vec<String> = (0..300)
            .map(|n| format!("\"band.{n}\": \"#000000\""))
            .collect();
        keys.push(format!("\"{}\": \"#000000\"", "k".repeat(30_000)));
        let text = format!(
            r#"{{"name": "Noisy", "light": {{"highlight": {{{}}}}}}}"#,
            keys.join(",")
        );
        assert!(text.len() as u64 <= MAX_SCHEME_BYTES);
        let (_, problems) = parse_scheme("noisy", "noisy.json", &text).unwrap();
        assert_eq!(problems.len(), MAX_PROBLEMS_PER_FILE, "{problems:?}");
        assert!(
            problems
                .last()
                .unwrap()
                .ends_with(&format!("…and {} more", 301 - (MAX_PROBLEMS_PER_FILE - 1))),
            "{:?}",
            problems.last()
        );
        for line in &problems {
            assert!(line.chars().count() <= MAX_PROBLEM_CHARS, "{line}");
        }
    }

    /// Review 0c5ed7a, untested parsing: a byte-order mark is read past,
    /// short `#RGB` is refused and named, an ink's alpha is dropped, a fill
    /// may be fully transparent.
    #[test]
    fn a_bom_short_hex_and_alpha_are_handled_as_stated() {
        let text = "\u{feff}{\"name\": \"Marked\", \"light\": {\"highlight\": {
            \"diff.added.background\": \"#fff\",
            \"diff.removed.background\": \"#FFFFFF00\",
            \"diff.word.foreground\": \"#11223380\"}}}";
        let (scheme, problems) = parse_scheme("marked", "marked.json", text).expect("read");
        assert_eq!(scheme.name, "Marked");
        assert_eq!(
            problems,
            ["marked.json: light diff.added.background: \"#fff\" is not #RRGGBB or #RRGGBBAA"]
        );
        let light = scheme.resolve(false);
        assert_eq!(
            light.fills.added, REVIEW.light.added,
            "refused: the parent's"
        );
        assert_eq!(light.fills.removed, 0xFFFFFF00, "transparent is allowed");
        assert_eq!(light.word_ink, Some(0x112233), "an ink is opaque");
    }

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
