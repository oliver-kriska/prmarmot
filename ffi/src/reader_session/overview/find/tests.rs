use prmarmot_core::reader::comment::{self, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS};
use prmarmot_core::reader::conversation::{parse_answer, Entry};
use serde_json::json;

use super::super::super::markdown::rich::{rich_blocks, ReaderRichBlock};
use super::*;

/// A description with every kind of block the rich list draws.
const DESCRIPTION: &str = "\
# Mango plan

Ripe **mango** and [mango docs](https://docs.example) ![mango](pic.png) [mango](https://evil.example/x)

> quoted mango
> - listed mango
>   1. nested mango

---

<details><summary>Mango details</summary>

<details><summary>inner</summary>

deep mango

```
\tmango tab

mango after an empty line
```

</details>
</details>

| Fruit | Mango |
|---|---|
| mango | plain |
| ![m](https://github.com/user-attachments/assets/12345678-1234-1234-1234-123456789abc) | mango |

```suggestion
mango\tsuggested
```
";

fn conversation() -> Vec<Entry> {
    parse_answer(&json!({"data":{"repository":{"pullRequest":{"timelineItems":{"nodes":[
        {"__typename":"IssueComment","id":"c1","author":{"login":"alex"},"body":"First mango"},
        {"__typename":"IssueComment","id":"hidden","isMinimized":true,"author":{"login":"sam"},"body":"hidden mango"},
        {"__typename":"PullRequestReview","id":"r1","author":{"login":"kim"},"state":"COMMENTED",
         "body":"<details><summary>bot mango</summary>\n\n- [x] mango task\n</details>"}
    ]}}}}}))
    .unwrap()
    .entries
}

/// The words a hit's part holds, as the front end draws them.
fn part_text(blocks: &[ReaderRichBlock], hit: &ReaderOverviewFindHit) -> String {
    use ReaderOverviewFindPart as Part;
    use ReaderRichBlock as Rich;
    match (&blocks[hit.block as usize], hit.part) {
        (Rich::Paragraph { text } | Rich::Heading { text }, Part::Text) => text.text.clone(),
        (Rich::DetailsStart { summary }, Part::Summary) => summary.text.clone(),
        (Rich::Code { lines } | Rich::Suggestion { lines, .. }, Part::Line { line }) => {
            lines[line as usize].clone()
        }
        (Rich::Table { header, rows, .. }, Part::Cell { row, column }) => {
            let row = match row {
                0 => header,
                n => &rows[n as usize - 1],
            };
            row.cells[column as usize].text.clone()
        }
        (block, part) => panic!("{part:?} in {block:?}"),
    }
}

fn lists<'a>(
    description: &'a [ReaderRichBlock],
    entries: &'a [(String, Vec<ReaderRichBlock>)],
    hit: &ReaderOverviewFindHit,
) -> &'a [ReaderRichBlock] {
    match &hit.entry {
        None => description,
        Some(id) => &entries.iter().find(|(entry, _)| entry == id).unwrap().1,
    }
}

/// Every hit core finds is placed, and the placed words are the query again.
fn assert_round_trip(query: &str, body: &str, entries: &[Entry], opened: &[String]) -> usize {
    let description = comment::parse(body, false);
    let shown: Vec<&Entry> = entries.iter().filter(|e| e.shown()).collect();
    let core = Index::new(ROW, &description, shown.iter().copied(), |id| {
        opened.iter().any(|open| open == id)
    })
    .search(query)
    .unwrap()
    .0;
    let (hits, _, refused) = search(query, &description, &shown, opened);
    assert_eq!(refused, None);
    assert_eq!(hits.len(), core.len(), "every hit placed");

    let rich = rich_blocks(&description);
    let entry_lists: Vec<(String, Vec<ReaderRichBlock>)> = shown
        .iter()
        .map(|e| (e.id.clone(), rich_blocks(e.blocks())))
        .collect();
    for hit in &hits {
        let list = lists(&rich, &entry_lists, hit);
        let text = part_text(list, hit);
        let words = &text[hit.range.start as usize..hit.range.end as usize];
        let again = find::find([words], query, 10).unwrap();
        assert_eq!(
            again.hits.first().map(|h| h.span.clone()),
            Some(0..words.len()),
            "{hit:?} reads {words:?}"
        );
        for &at in &hit.details {
            assert!(
                matches!(list[at as usize], ReaderRichBlock::DetailsStart { .. }),
                "{hit:?}"
            );
        }
    }
    hits.len()
}

#[test]
fn every_hit_lands_on_its_words_in_the_rich_blocks() {
    let entries = conversation();
    let count = assert_round_trip("mango", DESCRIPTION, &entries, &[]);
    // Heading, paragraph (link words; not the picture, nor the warning after
    // a disguised link), quote, two list levels, two summaries… every kind.
    assert!(count >= 16, "{count}");
    let opened = assert_round_trip("mango", DESCRIPTION, &entries, &["hidden".into()]);
    assert_eq!(opened, count + 1, "an opened hidden comment is searched");
    assert_round_trip("MANGO", DESCRIPTION, &entries, &[]);
    assert_round_trip("o a", DESCRIPTION, &entries, &[]);
}

#[test]
fn each_kind_of_part_and_its_folds() {
    use ReaderOverviewFindPart as Part;
    let entries = conversation();
    let shown: Vec<&Entry> = entries.iter().filter(|e| e.shown()).collect();
    let description = comment::parse(DESCRIPTION, false);
    let (hits, truncated, _) = search("mango", &description, &shown, &[]);
    assert!(!truncated);
    let mine: Vec<_> = hits.iter().filter(|h| h.entry.is_none()).collect();
    assert_eq!(mine[0].part, Part::Text);
    assert_eq!(mine[0].source, "description");
    assert!(mine
        .iter()
        .any(|h| h.part == Part::Summary && h.details.is_empty()));
    let deep: Vec<_> = mine.iter().filter(|h| h.details.len() == 2).collect();
    // "deep mango", the code's two lines, under both folds, outermost first.
    assert_eq!(deep.len(), 3, "{deep:?}");
    assert!(deep[0].details[0] < deep[0].details[1]);
    assert_eq!(deep[1].part, Part::Line { line: 0 });
    assert_eq!(deep[2].part, Part::Line { line: 2 });
    let cells: Vec<_> = mine
        .iter()
        .filter_map(|h| match h.part {
            Part::Cell { row, column } => Some((row, column)),
            _ => None,
        })
        .collect();
    // The header's second cell, the first row's first; the attachment's
    // cell is never searched, its neighbour is.
    assert_eq!(cells, [(0, 1), (1, 0), (2, 1)]);
    assert!(mine
        .iter()
        .any(|h| h.part == Part::Line { line: 0 } && h.details.is_empty()));

    let review: Vec<_> = hits
        .iter()
        .filter(|h| h.entry.as_deref() == Some("r1"))
        .collect();
    assert_eq!(review.len(), 2);
    assert_eq!(review[0].source, "review by kim");
    assert_eq!(review[1].details.len(), 1, "the task under the bot's fold");
    assert!(hits.iter().all(|h| h.entry.as_deref() != Some("hidden")));
}

#[test]
fn a_cut_table_finds_only_the_cells_it_keeps() {
    let columns = MAX_TABLE_COLUMNS + 2;
    let header = "| mango |".to_owned() + &" h |".repeat(columns - 1);
    let rule = "|".to_owned() + &" - |".repeat(columns);
    let row = |word: &str| {
        let mut cells = vec![" x "; columns];
        cells[columns - 1] = word; // a column the grid leaves out
        format!("| mango |{}|", cells[1..].join("|"))
    };
    let rows: Vec<String> = (0..MAX_TABLE_ROWS + 3).map(|_| row(" mango ")).collect();
    let body = format!("{header}\n{rule}\n{}", rows.join("\n"));
    let count = assert_round_trip("mango", &body, &[], &[]);
    assert_eq!(
        count,
        1 + MAX_TABLE_ROWS,
        "header and kept rows, first column only"
    );
}

#[test]
fn code_lines_count_as_the_drawn_lines_do() {
    use ReaderOverviewFindPart as Part;
    let body = "```\n\n\tmango\n\n\n  mango\tmango\n```";
    assert_round_trip("mango", body, &[], &[]);
    let (hits, _, _) = search("mango", &comment::parse(body, false), &[], &[]);
    let lines: Vec<_> = hits.iter().map(|h| (h.part, h.range.start)).collect();
    assert_eq!(
        lines,
        [
            (Part::Line { line: 1 }, 4),
            (Part::Line { line: 4 }, 2),
            (Part::Line { line: 4 }, 11)
        ]
    );
}

#[test]
fn the_chosen_hit_stays_across_an_earlier_page_and_a_new_query_starts_over() {
    let key = Key {
        account: "me".into(),
        host: "github.com".into(),
        repo: "o/r".into(),
        number: 1,
        updated_at: None,
    };
    let page = |ids: &[&str]| -> Vec<ReaderOverviewFindHit> {
        let nodes: Vec<_> = ids
            .iter()
            .map(|id| json!({"__typename":"IssueComment","id":id,"author":{"login":"a"},"body":"mango mango"}))
            .collect();
        let entries = parse_answer(
            &json!({"data":{"repository":{"pullRequest":{"timelineItems":{"nodes":nodes}}}}}),
        )
        .unwrap()
        .entries;
        let shown: Vec<&Entry> = entries.iter().collect();
        search("mango", &[], &shown, &[]).0
    };
    let hits = page(&["b", "c"]);
    let mut finding = Finding {
        key: Some(key.clone()),
        query: "mango".into(),
        current: Some(3),
        hits,
        ..Finding::default()
    };
    // An earlier page arrives in front: the same match is still chosen.
    let longer = page(&["a", "b", "c"]);
    let at = finding.chosen(&key, "mango", &longer).unwrap();
    assert_eq!(at, 5);
    assert_eq!(longer[at].entry.as_deref(), Some("c"));
    assert_eq!(longer[at].range.start, 6);
    // Another query, or the match gone: the first.
    assert_eq!(finding.chosen(&key, "mang", &longer), Some(0));
    assert_eq!(finding.chosen(&key, "mango", &page(&["a"])), Some(0));
    assert_eq!(finding.chosen(&key, "mango", &[]), None);

    finding.current = Some(5);
    finding.hits = longer;
    let step = finding.step();
    assert_eq!(step.status.as_deref(), Some("Match 6 of 6"));
    assert_eq!(step.spoken, "Match 6 of 6, comment by a");
    finding.current = find::step(6, finding.current, true);
    assert_eq!(finding.current, Some(0), "wraps");
}

#[test]
fn refusals_and_no_matches_say_so() {
    let finding = |query: &str| {
        let (hits, truncated, refused) =
            search(query, &comment::parse("plain words", false), &[], &[]);
        let finding = Finding {
            current: (!hits.is_empty()).then_some(0),
            hits,
            truncated,
            refused,
            ..Finding::default()
        };
        finding.found()
    };
    let empty = finding("");
    assert_eq!((empty.status, empty.spoken.as_str()), (None, ""));
    let none = finding("mango");
    assert_eq!(none.status.as_deref(), Some(overview_find::NO_MATCHES));
    assert_eq!(none.spoken, overview_find::NO_MATCHES);
    assert_eq!(none.current, None);
    let long = finding(&"x".repeat(10_000));
    assert_eq!(
        long.status.as_deref(),
        Some(prmarmot_core::reader::copy::QUERY_TOO_LONG)
    );
    assert_eq!(reader_overview_find_placeholder(), "Find in overview");
}
