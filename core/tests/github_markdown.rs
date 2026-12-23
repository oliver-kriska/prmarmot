//! GitHub's Markdown is drawn as it was before GitLab's own shorthand was
//! read: every body of the GitHub fixtures parses to the blocks it had, byte
//! for byte, and nothing GitLab writes short means anything in one.

use prmarmot_core::reader::comment::{parse, plain_text, Block, Inline};
use serde_json::Value;

/// Every `body` in `value`, in order.
fn bodies(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                match value {
                    Value::String(body) if name == "body" => out.push(body.clone()),
                    _ => bodies(value, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| bodies(item, out)),
        _ => {}
    }
}

/// FNV-1a: the same on every machine and every Rust.
fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn github_fixtures_parse_to_the_blocks_they_had() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/demo/reader/");
    let mut all = Vec::new();
    for name in ["atlas-128", "atlas-128-kept", "atlas-128-markdown"] {
        for file in ["pull.json", "threads.json"] {
            let text = std::fs::read_to_string(format!("{root}{name}/{file}")).expect("a fixture");
            bodies(&serde_json::from_str(&text).expect("JSON"), &mut all);
        }
    }
    all.push(SHORTHAND.to_owned());
    let drawn: String = all
        .iter()
        .map(|body| format!("{:?}\n", parse(body, false)))
        .collect();
    // Taken from the parser before the change. A fixture that is edited, or
    // GitHub's own rendering changed on purpose, moves both.
    assert_eq!(
        (all.len(), fingerprint(&drawn)),
        (11, 6_703_323_517_364_146_943)
    );
}

const SHORTHAND: &str = "Closes #3 and !12, see demo/atlas#4+ or demo/atlas!5+s, \
    thanks @ana and @demo/crew. [Guide](docs/guide.md#start)\n\n\
    ![Map](https://example.com/map.png){width=60%}";

#[test]
fn gitlabs_shorthand_means_nothing_on_github() {
    let blocks = parse(SHORTHAND, false);
    let [Block::Paragraph(words), Block::Paragraph(picture)] = blocks.as_slice() else {
        panic!("{blocks:?}");
    };
    assert!(
        words.iter().all(|inline| matches!(inline, Inline::Text(_))),
        "{words:?}"
    );
    assert!(matches!(picture.last(), Some(Inline::Text(size)) if size == "{width=60%}"));
    assert!(plain_text(&blocks).starts_with(
        "Closes #3 and !12, see demo/atlas#4+ or demo/atlas!5+s, thanks @ana and @demo/crew. Guide"
    ));
}
