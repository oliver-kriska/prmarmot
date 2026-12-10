//! What each file's code is coloured as (Oliver, 2026-12-10): the kit's
//! detection from the file name, the reader's own names where the kit's
//! leaves a file plain (`prmarmot_core::reader::syntax::reader_language`),
//! plain text past the colouring bound, and the one sentence a file
//! header's description gives about it. Silent by design: no badge, no
//! menu, no warning; the Settings switch is the only control.

use std::collections::HashMap;

use gpui::SharedString;
use gpui_component::diff::DiffFile;
use gpui_component::highlighter::LanguageRegistry;
use prmarmot_core::reader::admission::{self, Measure};
use prmarmot_core::reader::{copy, syntax};

/// Whether this build colours code at all.
const BUILT: bool = cfg!(feature = "reader-syntax");

/// The file with the language it is drawn as: "text" past the colouring
/// bound (the kit skips "text" when it prepares syntax), else the reader's
/// own name for it where it has one, else the kit's detection. Past the
/// bound, also the language it would have had, for its header.
pub(super) fn coloured_as(file: DiffFile, measure: &Measure) -> (DiffFile, Option<SharedString>) {
    let own = syntax::reader_language(file.path()).map(SharedString::from);
    if !admission::coloured(measure) {
        let would = own.unwrap_or_else(|| file.language());
        (file.with_language("text"), Some(would))
    } else {
        match own {
            Some(language) => (file.with_language(language), None),
            None => (file, None),
        }
    }
}

/// Whether the kit has a grammar built in for `language` and a highlight
/// query to colour with. GraphQL has the grammar but, in the kit 0.13.0,
/// an empty query: it is parsed and drawn plain, and said so.
fn has_grammar(language: &str) -> bool {
    LanguageRegistry::singleton()
        .language(language)
        .is_some_and(|config| config.has_grammar() && !config.highlights.trim().is_empty())
}

/// What `file` is drawn as: `on`, the reader's switch; `bound`, the files
/// past the colouring bound and the language each would have had.
pub(super) fn colouring_of<'a>(
    file: &DiffFile,
    on: bool,
    bound: &HashMap<String, SharedString>,
    language: &'a mut SharedString,
) -> syntax::Colouring<'a> {
    let over = match bound.get(file.path().as_str()) {
        Some(would) => {
            *language = would.clone();
            true
        }
        None => {
            *language = file.language();
            false
        }
    };
    // The registry is not consulted while colouring is off.
    let grammar = on && BUILT && language.as_str() != "text" && has_grammar(language);
    syntax::colouring(on, BUILT, over, language, grammar)
}

/// A file header's description: its full path, then what its code is
/// drawn as ([`copy::header_description`]).
pub(super) fn description(
    file: &DiffFile,
    on: bool,
    bound: &HashMap<String, SharedString>,
) -> SharedString {
    let mut language = SharedString::default();
    let colouring = colouring_of(file, on, bound, &mut language);
    copy::header_description(file.path(), colouring).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
    use gpui_component::Rope;
    use prmarmot_core::reader::syntax::Colouring;
    use std::collections::BTreeSet;

    /// One short fixture per grammar the build carries: the kit's name,
    /// a file name it is detected from (JSDoc has none: the kit reaches it
    /// only inside JavaScript comments), and a line or two of code.
    const FIXTURES: &[(&str, Option<&str>, &str)] = &[
        ("astro", Some("Page.astro"), "---\nconst title = \"Hi\";\n---\n<h1 class=\"t\">{title}</h1>\n"),
        ("bash", Some("run.sh"), "if [ -n \"$1\" ]; then echo \"hi\" # note\nfi\n"),
        ("c", Some("main.c"), "#include <stdio.h>\nint main(void) { return 0; /* ok */ }\n"),
        ("cmake", Some("CMakeLists.txt"), "cmake_minimum_required(VERSION 3.20)\nset(NAME \"app\")\n"),
        ("css", Some("site.css"), ".card > a:hover { color: #fff; margin: 0 4px; }\n"),
        ("diff", Some("fix.diff"), "@@ -1 +1 @@\n-old line\n+new line\n"),
        ("ejs", Some("page.ejs"), "<% if (user) { %><p><%= user.name %></p><% } %>\n"),
        ("elixir", Some("lib/app.ex"), "defmodule App do\n  def run(x), do: {:ok, \"#{x}\"} # go\nend\n"),
        ("erb", Some("show.erb"), "<% if @user %><p><%= @user.name %></p><% end %>\n"),
        ("go", Some("main.go"), "package main\nfunc main() { x := \"hi\"; _ = x // ok\n}\n"),
        ("html", Some("index.html"), "<!doctype html>\n<a href=\"/x\" class=\"y\">Home</a><!-- c -->\n"),
        ("java", Some("Main.java"), "public class Main { int n = 42; String s = \"hi\"; }\n"),
        ("javascript", Some("app.js"), "const n = 42; function f(a) { return `x${a}`; } // c\n"),
        ("jsdoc", None, "/**\n * @param {string} name The name.\n */\n"),
        ("json", Some("data.json"), "{\"name\": \"x\", \"n\": 42, \"ok\": true}\n"),
        ("lua", Some("init.lua"), "local n = 42 -- note\nfunction f(a) return \"x\" .. a end\n"),
        ("make", Some("Makefile"), "# note\n.PHONY: all\nCC := cc\nall: deps\n\t$(CC) -o app\n"),
        ("markdown", Some("README.md"), "# Title\n\nSome `code` and a [link](https://x.y).\n"),
        ("php", Some("index.php"), "<?php\nfunction f($a) { return \"x\" . $a; } // c\n"),
        ("proto", Some("api.proto"), "syntax = \"proto3\";\nmessage User { string name = 1; }\n"),
        ("python", Some("app.py"), "def f(a: int) -> str:\n    return \"x\"  # note\n"),
        ("ruby", Some("app.rb"), "class App\n  def run(x) = \"#{x}\" # go\nend\n"),
        ("rust", Some("src/lib.rs"), "pub fn f(a: u32) -> String { format!(\"{a}\") } // c\n"),
        ("sql", Some("q.sql"), "SELECT id, name FROM users WHERE id = 42; -- note\n"),
        ("svelte", Some("App.svelte"), "<script>let n = 42;</script>\n<p class=\"x\">{n}</p>\n"),
        ("swift", Some("App.swift"), "struct App { let n: Int = 42; func f() -> String { \"x\" } }\n"),
        ("toml", Some("Cargo.toml"), "[package]\nname = \"app\"\nversion = 1\n"),
        // The kit colours TSX with tree-sitter-typescript's own query only:
        // TypeScript's additions (types, `interface`), not JavaScript's
        // strings, comments or `const`.
        ("tsx", Some("App.tsx"), "interface Props { n: number }\nconst App = (p: Props) => <div className=\"x\">{p.n}</div>;\n"),
        ("typescript", Some("app.ts"), "const n: number = 42; function f(a: string): void {} // c\n"),
        ("yaml", Some("ci.yml"), "name: ci\non: [push]\njobs:\n  test: { runs-on: ubuntu }\n"),
        ("zig", Some("main.zig"), "const std = @import(\"std\");\npub fn main() void { const n: u8 = 42; _ = n; }\n"),
    ];

    /// The inks a fixture is drawn in under `theme`.
    fn inks(
        language: &str,
        code: &str,
        theme: &dyn gpui_base::input::HighlightStyleResolver,
    ) -> BTreeSet<String> {
        let rope = Rope::from_str(code);
        let mut highlighter = SyntaxHighlighter::new(language);
        highlighter.update(None, &rope, None);
        highlighter
            .styles(&(0..code.len()), theme)
            .into_iter()
            .filter_map(|(_, style)| style.color)
            .map(|color| format!("{:06X}", crate::design::hex(color)))
            .collect()
    }

    fn file(path: &str) -> DiffFile {
        let patch = format!(
            "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n"
        );
        DiffFile::parse(&patch).unwrap().remove(0)
    }

    fn small(path: &str) -> Measure<'_> {
        Measure {
            path,
            bytes: 64,
            lines: 2,
            longest_line: 8,
            binary: false,
            patch_present: true,
        }
    }

    /// Every grammar the build carries is detected from its file name and
    /// draws its fixture in more than one colour, with the kit's own
    /// theme and with the Review scheme on Classic light and dark.
    #[test]
    fn every_enabled_language_colours_its_fixture() {
        let classic = crate::design::CLASSIC;
        let review = |dark: bool| {
            let p = classic.palette(dark);
            let look = [
                p.background,
                p.foreground,
                p.muted_foreground,
                p.success,
                p.danger,
            ];
            let scheme = prmarmot_local::diff_schemes::resolve_built_in(
                &prmarmot_local::diff_schemes::REVIEW,
                dark,
            );
            let mut theme = (*HighlightTheme::default_light()).clone();
            theme.style.syntax =
                crate::code_colors::code_syntax(Some(&scheme), look).expect("review syntax");
            (theme, crate::code_colors::readable(&scheme, look))
        };
        for &(language, name, code) in FIXTURES {
            if let Some(name) = name {
                let detected = file(name).language();
                assert_eq!(
                    detected.as_str(),
                    language,
                    "{name} is detected as {language}"
                );
            }
            assert!(has_grammar(language), "{language} is built in");
            let kit = inks(language, code, &*HighlightTheme::default_light());
            assert!(kit.len() > 1, "{language}: {kit:?}");
            for dark in [false, true] {
                let (theme, readable) = review(dark);
                let drawn = inks(language, code, &theme);
                assert!(drawn.len() > 1, "{language} review dark={dark}: {drawn:?}");
                // Every ink is one of the scheme's role inks, each of which
                // `schemes_read_on_every_built_in_set` holds to 4.5:1.
                let allowed: BTreeSet<String> = readable
                    .iter()
                    .map(|(_, ink)| format!("{ink:06X}"))
                    .collect();
                assert!(
                    drawn.is_subset(&allowed),
                    "{language} dark={dark}: {drawn:?} not within {allowed:?}"
                );
            }
        }
    }

    /// Kotlin, C#, Scala and C++ stay out of the build (Oliver,
    /// 2026-12-10): the kit still detects them, finds no grammar and
    /// draws them plain. `.h` stays C, by the kit's own mapping.
    #[test]
    fn kotlin_csharp_scala_and_cpp_read_as_plain_text() {
        for (path, detected, code) in [
            (
                "src/Main.kt",
                "kotlin",
                "fun main() { val n = 42; println(\"hi\") }\n",
            ),
            ("build.gradle.kts", "kotlin", "plugins { id(\"app\") }\n"),
            (
                "src/App.cs",
                "csharp",
                "class App { int n = 42; string s = \"hi\"; }\n",
            ),
            (
                "src/App.scala",
                "scala",
                "object App { val n = 42; def f = \"hi\" }\n",
            ),
            (
                "src/main.cpp",
                "cpp",
                "int main() { auto s = \"hi\"; return 0; }\n",
            ),
            ("src/main.cc", "cpp", "int main() { return 0; }\n"),
            ("src/main.cxx", "cpp", "int main() { return 0; }\n"),
            (
                "src/main.hpp",
                "cpp",
                "template <typename T> T f(T x) { return x; }\n",
            ),
            ("src/main.hxx", "cpp", "int f();\n"),
        ] {
            let (diff, bound) = coloured_as(file(path), &small(path));
            assert_eq!(bound, None);
            assert_eq!(diff.language().as_str(), detected, "{path}");
            assert!(!has_grammar(detected), "{detected} is not built in");
            let drawn = inks(detected, code, &*HighlightTheme::default_light());
            assert!(drawn.is_empty(), "{path} is plain: {drawn:?}");
            let mut language = SharedString::default();
            assert_eq!(
                colouring_of(&diff, true, &HashMap::new(), &mut language),
                Colouring::NoLanguage,
                "{path}"
            );
        }
        let (header, _) = coloured_as(file("include/app.h"), &small("include/app.h"));
        assert_eq!(header.language().as_str(), "c");
        assert!(has_grammar("c"));
    }

    /// GraphQL's grammar is built in, but the kit 0.13.0 gives it no
    /// highlight query: drawn plain, and its header says no supported
    /// language rather than "Syntax: GraphQL".
    #[test]
    fn graphql_is_detected_but_has_nothing_to_colour_with() {
        let graphql = file("schema/q.graphql");
        assert_eq!(graphql.language().as_str(), "graphql");
        let config = LanguageRegistry::singleton().language("graphql").unwrap();
        assert!(config.has_grammar());
        assert!(!has_grammar("graphql"));
        let code = "query Viewer($n: Int!) { viewer { login } }\n";
        assert!(inks("graphql", code, &*HighlightTheme::default_light()).is_empty());
        assert_eq!(
            description(&graphql, true, &HashMap::new()).as_str(),
            "schema/q.graphql\nPlain text: no supported language detected"
        );
    }

    /// TSX is coloured with tree-sitter-typescript's own query alone (kit
    /// 0.13.0): a JavaScript-only line in a .tsx file reads plain.
    #[test]
    fn tsx_colours_typescript_additions_only() {
        let theme = HighlightTheme::default_light();
        assert!(inks("tsx", "const s = \"x\"; // c\n", &*theme).is_empty());
        assert!(inks("typescript", "const s = \"x\"; // c\n", &*theme).len() > 1);
    }

    /// The reader's own names reach the kit, inside the bound.
    #[test]
    fn the_readers_names_reach_the_kit() {
        for (path, language) in [
            ("Cargo.lock", "toml"),
            ("mix.lock", "elixir"),
            ("Gemfile", "ruby"),
            ("rules.mk", "make"),
            (".env", "bash"),
            ("events.jsonl", "json"),
            // Stand-ins.
            ("Board.vue", "html"),
            ("pom.xml", "html"),
            ("Info.plist", "html"),
            ("Dockerfile", "bash"),
        ] {
            assert_eq!(file(path).language().as_str(), "text", "{path}: kit alone");
            let (diff, bound) = coloured_as(file(path), &small(path));
            assert_eq!(diff.language().as_str(), language, "{path}");
            assert_eq!(bound, None);
            assert!(has_grammar(language), "{language}");
        }
    }

    /// Exactly one sentence per file in its description, from the switch,
    /// the bound and the language.
    #[test]
    fn a_header_says_what_its_file_is_drawn_as() {
        let none = HashMap::new();
        let rust = file("src/lib.rs");
        assert_eq!(
            description(&rust, true, &none).as_str(),
            "src/lib.rs\nSyntax: Rust"
        );
        assert_eq!(
            description(&rust, false, &none).as_str(),
            "src/lib.rs\nSyntax colouring is off"
        );
        let notes = file("notes.unknown");
        assert_eq!(
            description(&notes, true, &none).as_str(),
            "notes.unknown\nPlain text: no supported language detected"
        );
        // Past the bound: plain, and why.
        let mut over = small("src/lib.rs");
        over.lines = admission::MAX_SYNTAX_FILE_LINES + 1;
        let (large, would) = coloured_as(file("src/lib.rs"), &over);
        assert_eq!(large.language().as_str(), "text");
        let bound = HashMap::from([("src/lib.rs".to_owned(), would.unwrap())]);
        assert_eq!(
            description(&large, true, &bound).as_str(),
            "src/lib.rs\nPlain text: file exceeds the syntax colouring limit"
        );
        // Past the bound without a grammar, its language is the reason.
        let mut over = small("src/Main.kt");
        over.bytes = admission::MAX_SYNTAX_FILE_BYTES + 1;
        let (kotlin, would) = coloured_as(file("src/Main.kt"), &over);
        let bound = HashMap::from([("src/Main.kt".to_owned(), would.unwrap())]);
        assert_eq!(
            description(&kotlin, true, &bound).as_str(),
            "src/Main.kt\nPlain text: no supported language detected"
        );
    }
}
