//! What colouring one extreme file costs (hub 1193 #2): the kit's tree-sitter
//! highlighter on synthetic text at the reader's admission limits, measured
//! the way the diff widget prepares a file (a full parse of the hunk's text,
//! then one capture query over all of it; the widget runs both on a
//! background thread, one file at a time, never inside a frame).
//!
//!   cargo run --release --example syntax_bound
//!
//! Prints, per case: bytes, lines, highlighter build (query compile), parse,
//! capture query and spans. Footprint is not measured here (the reader settle
//! runs do that). A file past `MAX_SYNTAX_FILE_LINES` or `_BYTES` is drawn
//! plain, and no line past `MAX_LINE_BYTES` is admitted, so the second block
//! shows what the bound keeps away, not what a reader ever colours.

use std::time::Instant;

use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_component::Rope;
use prmarmot_core::reader::admission::{
    MAX_FILE_BYTES, MAX_FILE_LINES, MAX_LINE_BYTES, MAX_SYNTAX_FILE_BYTES, MAX_SYNTAX_FILE_LINES,
};

fn rust_lines(lines: usize, max_bytes: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    while n < lines {
        let line = match n % 8 {
            0 => format!("pub fn item_{n}(value: &mut Vec<u64>, flag: bool) -> Option<u64> {{"),
            1 => format!("    // keep {n}: \"quoted\" text and 'c' chars in a comment"),
            2 => format!("    let total: u64 = value.iter().map(|v| v * {n}).sum();"),
            3 => "    if flag && total > 0x7f_ff { return None; }".to_string(),
            4 => format!("    value.push(total.wrapping_add({n}u64));"),
            5 => "    #[allow(clippy::all)] let _s = \"string with \\\"escapes\\\"\";".to_string(),
            6 => "    Some(total)".to_string(),
            _ => "}".to_string(),
        };
        if out.len() + line.len() + 1 > max_bytes {
            break;
        }
        out.push_str(&line);
        out.push('\n');
        n += 1;
    }
    out
}

fn one_line(prefix: &str, unit: &str, suffix: &str, bytes: usize) -> String {
    let mut out = String::from(prefix);
    while out.len() + unit.len() + suffix.len() < bytes {
        out.push_str(unit);
    }
    out.push_str(suffix);
    out
}

fn measure(name: &str, language: &str, text: &str) {
    let lines = text.lines().count();
    let rope = Rope::from_str(text);
    let theme = HighlightTheme::default_light();
    let t0 = Instant::now();
    let mut highlighter = SyntaxHighlighter::new(language);
    let build = t0.elapsed();
    let t1 = Instant::now();
    highlighter.update(None, &rope, None);
    let parse = t1.elapsed();
    let t2 = Instant::now();
    let styles = highlighter.styles(&(0..text.len()), &*theme);
    let query = t2.elapsed();
    println!(
        "{name:<28} {:>9} B {:>7} lines | build {:>7.1} ms | parse {:>8.1} ms | query {:>8.1} ms | {:>9} spans",
        text.len(),
        lines,
        build.as_secs_f64() * 1e3,
        parse.as_secs_f64() * 1e3,
        query.as_secs_f64() * 1e3,
        styles.len(),
    );
}

fn lines_of(line: &str, bytes: usize) -> String {
    let mut out = String::new();
    while out.len() + line.len() <= bytes {
        out.push_str(line);
    }
    out
}

fn main() {
    // The worst a coloured file can be: at the colouring bound, with lines
    // up to the longest the reader admits.
    let cap = MAX_SYNTAX_FILE_BYTES;
    let long = MAX_LINE_BYTES - 1;
    println!("-- within the colouring bound ({MAX_SYNTAX_FILE_LINES} lines, {cap} B)");
    measure(
        "rust bound lines",
        "rust",
        &rust_lines(MAX_SYNTAX_FILE_LINES, cap),
    );
    let rust_long = one_line("const T: &[u32] = &[", "12345, ", "0];\n", long);
    measure(
        "rust 64 KiB lines to bound",
        "rust",
        &lines_of(&rust_long, cap),
    );
    let json_long = one_line("[", "{\"k\":\"value\",\"n\":12345},", "{}]\n", long);
    measure(
        "json 64 KiB lines to bound",
        "json",
        &lines_of(&json_long, cap),
    );
    measure(
        "markdown to bound",
        "markdown",
        &one_line(
            "",
            "## Heading\n\nSome *emphasis* and `code` and a [link](x).\n\n",
            "\n",
            cap,
        ),
    );
    measure(
        "toml to bound",
        "toml",
        &one_line(
            "",
            "[[package]]\nname = \"crate\"\nversion = \"1.0.0\"\n",
            "\n",
            cap,
        ),
    );
    println!("-- beyond it (never coloured; the bound's reason)");
    let max = MAX_FILE_BYTES;
    // Large files, then one file at the admission limits.
    measure("rust 10,000 lines", "rust", &rust_lines(10_000, max));
    measure(
        "rust at line limit",
        "rust",
        &rust_lines(MAX_FILE_LINES, max),
    );
    // One very long line: the kit drops spans on lines over 1,000 bytes but
    // still parses and queries them.
    measure(
        "rust one 1 MiB line",
        "rust",
        &one_line("const T: &[u32] = &[", "12345, ", "0];\n", 1 << 20),
    );
    measure(
        "rust one 4 MiB line",
        "rust",
        &one_line("const T: &[u32] = &[", "12345, ", "0];\n", max),
    );
    measure(
        "json one 4 MiB line",
        "json",
        &one_line("[", "{\"k\":\"value\",\"n\":12345},", "{}]\n", max),
    );
    measure(
        "toml at byte limit",
        "toml",
        &one_line(
            "",
            "[[package]]\nname = \"crate\"\nversion = \"1.0.0\"\n",
            "\n",
            max,
        ),
    );
    measure(
        "markdown at byte limit",
        "markdown",
        &one_line(
            "",
            "## Heading\n\nSome *emphasis* and `code` and a [link](x).\n\n",
            "\n",
            max,
        ),
    );
}
