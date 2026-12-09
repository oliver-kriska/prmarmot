//! Times `reader::words::changed_words` on the heaviest patches the
//! colouring bound admits (review 11fc2f9 S4). Run in release:
//! `cargo run --release --example words_bound`.

use std::time::Instant;

use prmarmot_core::reader::admission::{MAX_SYNTAX_FILE_BYTES, MAX_SYNTAX_FILE_LINES};
use prmarmot_core::reader::words::changed_words;

/// How the added line differs from the removed one.
#[derive(Clone, Copy)]
enum Change {
    /// Every n-th word.
    Every(usize),
    /// Only the first word: two spans a pair, so the span cap never ends it.
    First,
}

/// One hunk of `pairs` removed lines followed by as many added ones, each
/// line `width` bytes of one-letter words and spaces.
fn patch(pairs: usize, width: usize, change: Change) -> String {
    let line = |added: bool| {
        let mut text = String::new();
        let mut n = 0;
        while text.len() + 2 <= width {
            let changed = added
                && match change {
                    Change::Every(every) => n % every == 0,
                    Change::First => n == 0,
                };
            text.push(if changed { 'b' } else { 'a' });
            text.push(' ');
            n += 1;
        }
        text
    };
    let mut out = format!("@@ -1,{pairs} +1,{pairs} @@\n");
    for added in [false, true] {
        for _ in 0..pairs {
            out.push(if added { '+' } else { '-' });
            out.push_str(&line(added));
            out.push('\n');
        }
    }
    out
}

fn main() {
    // A line costs its text, its sign and its newline; the header a little.
    let room = MAX_SYNTAX_FILE_BYTES - 64;
    let many = MAX_SYNTAX_FILE_LINES / 2 - 1;
    let short = room / (2 * many) - 2;
    // 254 bytes of "a " is 254 tokens, just under MAX_WORD_TOKENS.
    let wide = room / (2 * 256);
    for (pairs, width, change) in [
        (many, short, Change::Every(3)),
        (many, short, Change::First),
        (wide, 254, Change::Every(3)),
        (wide, 254, Change::First),
    ] {
        let text = patch(pairs, width, change);
        assert!(text.len() <= MAX_SYNTAX_FILE_BYTES, "inside the bound");
        let started = Instant::now();
        let spans = changed_words(&text);
        let took = started.elapsed();
        let how = match change {
            Change::Every(n) => format!("every {n}th word"),
            Change::First => "first word".into(),
        };
        println!(
            "{pairs} pairs x {width} B, {how}: {} KB, {} spans, {:.1} ms",
            text.len() / 1024,
            spans.len(),
            took.as_secs_f64() * 1e3
        );
    }
}
