//! Settings → Reading changes for the iPad (hub 1517 (c); Amp's ruling in
//! hub 1534/1535): the five reader keys of the shared `config.toml`, read by
//! the desktop's own rules, and the colours a built-in diff scheme paints.
//!
//! The iPad offers the three built-in Diff colours only. A desktop
//! `user:<file>` scheme reads as app colours here and stays in the file as
//! written until someone picks Diff colours on the iPad.

use prmarmot_core::reader::copy;
use prmarmot_local::config::{self as local_config, FileConfig, ReaderColors, ReaderComments};
use prmarmot_local::diff_schemes::{self, BuiltIn, Role};

use crate::settings::AppConfig;

/// How review comments start each reader visit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderCommentsMode {
    Expanded,
    /// One line each.
    Collapsed,
    /// In the Threads list only.
    Hidden,
}

/// The diff's colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderColorScheme {
    /// The colour set's own: the iPad's existing diff colours.
    App,
    Review,
    BlueOrange,
}

/// The reader settings as they take effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSettings {
    /// A reader starts in Split (else Unified).
    pub split: bool,
    pub syntax: bool,
    /// A reader opens listing resolved threads.
    pub resolved: bool,
    pub comments: ReaderCommentsMode,
    pub colors: ReaderColorScheme,
}

impl From<ReaderComments> for ReaderCommentsMode {
    fn from(mode: ReaderComments) -> Self {
        match mode {
            ReaderComments::Expanded => Self::Expanded,
            ReaderComments::Collapsed => Self::Collapsed,
            ReaderComments::Hidden => Self::Hidden,
        }
    }
}

impl ReaderCommentsMode {
    fn local(self) -> ReaderComments {
        match self {
            Self::Expanded => ReaderComments::Expanded,
            Self::Collapsed => ReaderComments::Collapsed,
            Self::Hidden => ReaderComments::Hidden,
        }
    }
}

impl ReaderColorScheme {
    fn of(colors: &ReaderColors) -> Self {
        match colors {
            ReaderColors::Review => Self::Review,
            ReaderColors::BlueOrange => Self::BlueOrange,
            // A desktop scheme file has no place on the iPad.
            ReaderColors::App | ReaderColors::User(_) => Self::App,
        }
    }

    fn local(self) -> ReaderColors {
        match self {
            Self::App => ReaderColors::App,
            Self::Review => ReaderColors::Review,
            Self::BlueOrange => ReaderColors::BlueOrange,
        }
    }

    fn built_in(self) -> Option<&'static BuiltIn> {
        self.local().built_in()
    }
}

/// What `config`'s reader keys mean, by the desktop's rules: an unknown
/// value is the default.
#[uniffi::export]
pub fn reader_settings(config: AppConfig) -> ReaderSettings {
    let file = FileConfig::from(config);
    ReaderSettings {
        split: local_config::reader_split(&file),
        syntax: local_config::reader_syntax(&file),
        resolved: local_config::reader_resolved(&file),
        comments: local_config::reader_comments(&file).into(),
        colors: ReaderColorScheme::of(&local_config::reader_colors(&file)),
    }
}

/// `config` with `settings` written as the desktop writes them (a default
/// removes its key). Only a setting that changes is written, so a value the
/// iPad cannot show (a desktop `user:<file>` scheme) survives saving the
/// others.
#[uniffi::export]
pub fn with_reader_settings(config: AppConfig, settings: ReaderSettings) -> AppConfig {
    let now = reader_settings(config.clone());
    let mut config = config;
    if now.split != settings.split {
        config.reader_layout = settings.split.then(|| "split".to_owned());
    }
    if now.syntax != settings.syntax {
        config.reader_syntax = (!settings.syntax).then_some(false);
    }
    if now.resolved != settings.resolved {
        config.reader_resolved = settings.resolved.then_some(true);
    }
    if now.comments != settings.comments {
        let mode = settings.comments.local();
        config.reader_comments = (mode != ReaderComments::default()).then(|| mode.key().to_owned());
    }
    if now.colors != settings.colors {
        let colors = settings.colors.local();
        config.reader_colors = (colors != ReaderColors::default()).then(|| colors.key());
    }
    config
}

/// One Diff colours choice as Settings names it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderColorChoice {
    pub scheme: ReaderColorScheme,
    pub name: String,
}

/// One Comments choice as Settings names it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderCommentsChoice {
    pub mode: ReaderCommentsMode,
    pub name: String,
}

/// Settings → Reading changes, the desktop's words. The desktop's scheme
/// folder controls are not offered on the iPad.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSettingsWords {
    pub section: String,
    pub layout: String,
    pub unified: String,
    pub split: String,
    pub layout_help: String,
    pub syntax: String,
    pub resolved: String,
    pub comments: String,
    pub comments_choices: Vec<ReaderCommentsChoice>,
    pub comments_help: String,
    pub diff_colours: String,
    /// In Settings order: Use app colours, Review, Blue/orange.
    pub color_choices: Vec<ReaderColorChoice>,
}

#[uniffi::export]
pub fn reader_settings_words() -> ReaderSettingsWords {
    let comments_name = |mode: ReaderCommentsMode| match mode {
        ReaderCommentsMode::Expanded => copy::COMMENTS_MODE_EXPANDED,
        ReaderCommentsMode::Collapsed => copy::COMMENTS_MODE_COLLAPSED,
        ReaderCommentsMode::Hidden => copy::COMMENTS_MODE_HIDDEN,
    };
    ReaderSettingsWords {
        section: copy::SETTINGS_READING.into(),
        layout: copy::SETTINGS_LAYOUT.into(),
        unified: copy::LAYOUT_UNIFIED.into(),
        split: copy::LAYOUT_SPLIT.into(),
        layout_help: copy::SETTINGS_LAYOUT_HELP.into(),
        syntax: copy::SETTINGS_SYNTAX.into(),
        resolved: copy::SETTINGS_RESOLVED.into(),
        comments: copy::SETTINGS_COMMENTS.into(),
        comments_choices: ReaderComments::ALL
            .into_iter()
            .map(|mode| {
                let mode = ReaderCommentsMode::from(mode);
                ReaderCommentsChoice {
                    mode,
                    name: comments_name(mode).into(),
                }
            })
            .collect(),
        comments_help: copy::SETTINGS_COMMENTS_HELP.into(),
        diff_colours: copy::SETTINGS_DIFF_COLOURS.into(),
        color_choices: ReaderColors::BUILT_IN
            .iter()
            .map(|colors| {
                let scheme = ReaderColorScheme::of(colors);
                ReaderColorChoice {
                    scheme,
                    name: scheme
                        .built_in()
                        .map_or(copy::APP_COLOURS, |built_in| built_in.name)
                        .into(),
                }
            })
            .collect(),
    }
}

/// A syntax role a scheme gives an ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderInkRole {
    Plain,
    Keyword,
    Function,
    Type,
    Constant,
    String,
    Comment,
    Attribute,
}

impl From<Role> for ReaderInkRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Plain => Self::Plain,
            Role::Keyword => Self::Keyword,
            Role::Function => Self::Function,
            Role::Type => Self::Type,
            Role::Constant => Self::Constant,
            Role::String => Self::String,
            Role::Comment => Self::Comment,
            Role::Attribute => Self::Attribute,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderInk {
    pub role: ReaderInkRole,
    /// `0xRRGGBB`, as the scheme gives it.
    pub color: u32,
}

/// What a built-in scheme paints on one colour set, every colour opaque
/// `0xRRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSchemeColors {
    /// An added line's row: the scheme's fill over `background`, moved
    /// toward it just far enough that the `+` in `success` keeps 4.5:1.
    pub added_row: u32,
    /// Changed words in an added line, over `added_row`.
    pub added_word: u32,
    /// A removed line's row; the `−` in `danger` keeps 4.5:1 on it.
    pub removed_row: u32,
    pub removed_word: u32,
    /// The `+` and `−` keep the colour set's own `success` and `danger`.
    pub added_sign: u32,
    pub removed_sign: u32,
    /// The scheme's syntax inks as given. The desktop moves an ink toward
    /// the text ink where it would read under 4.5:1 on a row; that rule is
    /// app code today, needed only if the iPad colours syntax.
    pub inks: Vec<ReaderInk>,
}

/// The colours `scheme` paints in `dark` or light on a colour set whose
/// page is `background` and whose sign inks are `success` and `danger`
/// (all `0xRRGGBB`). `None` for app colours: the colour set's own diff
/// colours stay.
#[uniffi::export]
pub fn reader_scheme_colors(
    scheme: ReaderColorScheme,
    dark: bool,
    background: u32,
    success: u32,
    danger: u32,
) -> Option<ReaderSchemeColors> {
    let built_in = scheme.built_in()?;
    let drawn = diff_schemes::drawn(built_in.fills(dark), background, success, danger);
    Some(ReaderSchemeColors {
        added_row: drawn.added,
        added_word: drawn.added_word,
        removed_row: drawn.removed,
        removed_word: drawn.removed_word,
        added_sign: success,
        removed_sign: danger,
        inks: built_in
            .inks(dark)
            .into_iter()
            .map(|(role, color)| ReaderInk {
                role: role.into(),
                color,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{config_from_toml, config_to_toml};
    use prmarmot_local::themes::{contrast_ratio, MIN_TEXT_CONTRAST};

    const DESKTOP: &str = "repo = \"demo-labs/atlas\"\nreader_layout = \"Split\"\nreader_syntax = false\nreader_resolved = true\nreader_comments = \"hidden\"\nreader_colors = \"user:sea-glass\"\n";

    #[test]
    fn a_desktop_files_reader_keys_survive_the_ipad() {
        let config = config_from_toml(DESKTOP.into()).unwrap();
        let back = FileConfig::from_toml_str(&config_to_toml(config).unwrap()).unwrap();
        assert!(local_config::reader_split(&back));
        assert!(!local_config::reader_syntax(&back));
        assert!(local_config::reader_resolved(&back));
        assert_eq!(local_config::reader_comments(&back), ReaderComments::Hidden);
        assert_eq!(
            local_config::reader_colors(&back),
            ReaderColors::User("sea-glass".into())
        );
    }

    #[test]
    fn the_ipad_reads_them_by_the_desktops_rules_and_a_scheme_file_as_app_colours() {
        let config = config_from_toml(DESKTOP.into()).unwrap();
        assert_eq!(
            reader_settings(config),
            ReaderSettings {
                split: true,
                syntax: false,
                resolved: true,
                comments: ReaderCommentsMode::Hidden,
                colors: ReaderColorScheme::App,
            }
        );
        let odd =
            config_from_toml("reader_colors = \"Review\"\nreader_comments = \"sideways\"\n".into())
                .unwrap();
        let odd = reader_settings(odd);
        assert_eq!(odd.colors, ReaderColorScheme::Review);
        assert_eq!(odd.comments, ReaderCommentsMode::Expanded);
        assert_eq!(
            reader_settings(config_from_toml(String::new()).unwrap()),
            ReaderSettings {
                split: false,
                syntax: true,
                resolved: false,
                comments: ReaderCommentsMode::Expanded,
                colors: ReaderColorScheme::App,
            }
        );
    }

    #[test]
    fn saving_writes_what_changed_as_the_desktop_writes_it() {
        let config = config_from_toml(DESKTOP.into()).unwrap();
        let mut settings = reader_settings(config.clone());
        settings.syntax = true;
        let saved = with_reader_settings(config.clone(), settings);
        assert_eq!(saved.reader_syntax, None, "a default removes its key");
        assert_eq!(
            saved.reader_colors.as_deref(),
            Some("user:sea-glass"),
            "the desktop's scheme file survives saving another setting"
        );
        assert_eq!(
            saved.reader_layout.as_deref(),
            Some("Split"),
            "unchanged as written"
        );

        settings.colors = ReaderColorScheme::BlueOrange;
        settings.comments = ReaderCommentsMode::Expanded;
        settings.split = false;
        let saved = with_reader_settings(config.clone(), settings);
        assert_eq!(saved.reader_colors.as_deref(), Some("blue-orange"));
        assert_eq!(saved.reader_comments, None);
        assert_eq!(saved.reader_layout, None);
        assert_eq!(reader_settings(saved.clone()), settings);

        settings.colors = ReaderColorScheme::App;
        let saved = with_reader_settings(saved, settings);
        assert_eq!(saved.reader_colors, None);
    }

    #[test]
    fn settings_say_the_desktops_words_without_the_folder() {
        let words = reader_settings_words();
        assert_eq!(words.section, "Reading changes");
        let names: Vec<_> = words
            .color_choices
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["Use app colours", "Review", "Blue/orange"]);
        let modes: Vec<_> = words
            .comments_choices
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(modes, ["Expanded", "Collapsed", "Hidden"]);
        assert_eq!(words.diff_colours, "Diff colours");
    }

    #[test]
    fn a_scheme_paints_rows_its_signs_still_read_on() {
        let (page, success, danger) = (0xFFFFFF, 0x1A7F37, 0xCF222E);
        assert_eq!(
            reader_scheme_colors(ReaderColorScheme::App, false, page, success, danger),
            None
        );
        for scheme in [ReaderColorScheme::Review, ReaderColorScheme::BlueOrange] {
            for (dark, page) in [(false, page), (true, 0x0D1117)] {
                let (success, danger) = if dark {
                    (0x3FB950, 0xF85149)
                } else {
                    (success, danger)
                };
                let colors = reader_scheme_colors(scheme, dark, page, success, danger).unwrap();
                let drawn = diff_schemes::drawn(
                    scheme.built_in().unwrap().fills(dark),
                    page,
                    success,
                    danger,
                );
                assert_eq!(
                    (colors.added_row, colors.removed_row),
                    (drawn.added, drawn.removed)
                );
                assert_eq!(
                    (colors.added_word, colors.removed_word),
                    (drawn.added_word, drawn.removed_word)
                );
                assert!(contrast_ratio(success, colors.added_row) >= MIN_TEXT_CONTRAST);
                assert!(contrast_ratio(danger, colors.removed_row) >= MIN_TEXT_CONTRAST);
                assert_eq!((colors.added_sign, colors.removed_sign), (success, danger));
                assert_eq!(colors.inks.len(), 8);
                assert_ne!(colors.added_row, page, "a fill is drawn");
            }
        }
    }
}
