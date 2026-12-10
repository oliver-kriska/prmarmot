//! Which language a reader file is coloured as, where the renderer's own
//! detection from the file name leaves it plain, and what the file header
//! says about it (Oliver's design ruling, 2026-12-10: silent, no control
//! beyond the Settings switch; plain text is a successful fallback).
//!
//! Names are the renderer's grammar names (`"bash"`, `"toml"`, …). Whether
//! a grammar for a name is built in is the front end's to say: this module
//! decides only from what it is told.

/// The grammar name for a file the renderer's own detection leaves plain,
/// by its last path component (case-insensitive); `None` leaves detection
/// to the renderer. A name here whose grammar is not built in still reads
/// as plain text.
pub fn reader_language(path: &str) -> Option<&'static str> {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let by_name = match name.as_str() {
        "cargo.lock" => Some("toml"),
        "mix.lock" => Some("elixir"),
        "gemfile" | "rakefile" | "brewfile" => Some("ruby"),
        ".zshrc" | ".bashrc" => Some("bash"),
        // Stand-in: no Dockerfile grammar; its RUN lines are shell.
        "dockerfile" => Some("bash"),
        _ => None,
    };
    by_name.or_else(
        || match name.rsplit_once('.').map(|(_, extension)| extension) {
            Some("mk") => Some("make"),
            // `.env` itself and `production.env`: shell-style assignments.
            Some("zsh" | "env") => Some("bash"),
            Some("rake") => Some("ruby"),
            Some("jsonl" | "json5") => Some("json"),
            // Stand-ins: no grammar of their own, drawn with the HTML one
            // for their tags, attributes and quoted values. Not HEEx, EEx or
            // LEEx: the HTML grammar reads `for pull <- @pulls do` inside
            // `<%= %>` as a tag with attributes.
            Some("vue" | "xml" | "plist") => Some("html"),
            _ => None,
        },
    )
}

/// What a file's code is drawn as, for its header's description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colouring<'a> {
    /// Coloured with this grammar.
    Coloured(&'a str),
    /// Plain: no grammar for the file's name.
    NoLanguage,
    /// Plain: it has a grammar, but the file is past the colouring bound
    /// ([`super::admission::coloured`]).
    OverBound,
    /// Plain: this build colours nothing.
    Unavailable,
    /// The reader's syntax colouring is switched off.
    Off,
}

/// What a file is drawn as: `on`, the reader's switch; `built`, whether
/// this build colours at all; `over_bound`, plain past the colouring
/// bound; `language`, the grammar name it is (or would be) coloured as,
/// `"text"` for none; `has_grammar`, whether that grammar is built in.
pub fn colouring(
    on: bool,
    built: bool,
    over_bound: bool,
    language: &str,
    has_grammar: bool,
) -> Colouring<'_> {
    if !on {
        Colouring::Off
    } else if !built {
        Colouring::Unavailable
    } else if language == "text" || !has_grammar {
        Colouring::NoLanguage
    } else if over_bound {
        Colouring::OverBound
    } else {
        Colouring::Coloured(language)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_renderer_leaves_plain_get_a_language() {
        for (path, language) in [
            ("build/rules.mk", Some("make")),
            ("scripts/setup.zsh", Some("bash")),
            ("home/.zshrc", Some("bash")),
            (".bashrc", Some("bash")),
            (".env", Some("bash")),
            ("deploy/production.env", Some("bash")),
            ("Cargo.lock", Some("toml")),
            ("crates/x/Cargo.lock", Some("toml")),
            ("mix.lock", Some("elixir")),
            ("Gemfile", Some("ruby")),
            ("Rakefile", Some("ruby")),
            ("lib/tasks/db.rake", Some("ruby")),
            ("Brewfile", Some("ruby")),
            ("logs/events.jsonl", Some("json")),
            ("config/app.json5", Some("json")),
            ("C:\\work\\GEMFILE", Some("ruby")),
            // Stand-ins.
            ("web/src/Board.vue", Some("html")),
            ("pom.xml", Some("html")),
            ("ios/Atlas/Info.plist", Some("html")),
            ("Dockerfile", Some("bash")),
            ("docker/Dockerfile", Some("bash")),
            ("Dockerfile.dev", None),
            ("lib/atlas_web/board.html.heex", None),
            ("lib/atlas_web/layout.html.eex", None),
            ("lib/atlas_web/live/row.html.leex", None),
            // Left to the renderer's own detection.
            ("src/main.rs", None),
            ("yarn.lock", None),
            ("Gemfile.lock", None),
            (".env.local", None),
            ("src/Main.kt", None),
            ("src/main.cpp", None),
            ("rules.mk/README", None),
            ("", None),
        ] {
            assert_eq!(reader_language(path), language, "{path}");
        }
    }

    #[test]
    fn the_switch_comes_first_then_the_build_then_the_language_then_the_bound() {
        assert_eq!(colouring(false, true, false, "rust", true), Colouring::Off);
        assert_eq!(colouring(false, false, true, "text", false), Colouring::Off);
        assert_eq!(
            colouring(true, false, false, "rust", true),
            Colouring::Unavailable
        );
        assert_eq!(
            colouring(true, true, false, "text", false),
            Colouring::NoLanguage
        );
        // A name the renderer detects but has no grammar for (Kotlin, C++).
        assert_eq!(
            colouring(true, true, false, "kotlin", false),
            Colouring::NoLanguage
        );
        // Past the bound without a grammar: lifting the bound would not
        // colour it, so the language is what it says.
        assert_eq!(
            colouring(true, true, true, "cpp", false),
            Colouring::NoLanguage
        );
        assert_eq!(
            colouring(true, true, true, "rust", true),
            Colouring::OverBound
        );
        assert_eq!(
            colouring(true, true, false, "rust", true),
            Colouring::Coloured("rust")
        );
    }
}
