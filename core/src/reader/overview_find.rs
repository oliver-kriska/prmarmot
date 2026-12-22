//! Find in the loaded overview. Build once from the already parsed bodies;
//! a keystroke visits just the text, never the Markdown or the fold state.

use super::admission::MAX_FIND_HITS;
use super::comment::{self, Block, Inline};
use super::comment_view::{self, flatten, Marks};
use super::conversation::{Entry, Kind};
use super::{find, media};
use std::ops::Range;
use std::sync::Arc;

/// A match in the renderer's byte coordinates. IDs follow the same paths
/// as the Markdown tree, independent of pages prepended to the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub id: String,
    pub span: Range<usize>,
    pub details: Vec<String>,
    pub entry: Option<String>,
    pub source: String,
}

/// The overview's Find field, as both front ends label it.
pub const PLACEHOLDER: &str = "Find in overview";
/// The overview searches the words already loaded, not the changes.
pub const NO_MATCHES: &str = "No matches in loaded text.";

/// The words under the overview's Find field: nothing for an empty query,
/// the refusal, "No matches in loaded text.", or "Match 2 of 3" (the count
/// alone before a match is chosen), with " · First 1000 matches shown" when
/// the search stopped at [`MAX_FIND_HITS`].
pub fn status_text(
    count: usize,
    truncated: bool,
    refused: Option<find::Refused>,
    current: Option<usize>,
) -> Option<String> {
    use super::copy;
    match refused {
        Some(find::Refused::Empty) => return None,
        Some(find::Refused::TooLong) => return Some(copy::QUERY_TOO_LONG.into()),
        None => {}
    }
    if count == 0 {
        return Some(NO_MATCHES.into());
    }
    let mut text = current.map_or_else(
        || copy::match_count(count),
        |at| copy::match_of(at + 1, count),
    );
    if truncated {
        text.push_str(&format!(" \u{b7} First {MAX_FIND_HITS} matches shown"));
    }
    Some(text)
}

/// What a screen reader says: "Match 2 of 3, comment by alex" while a match
/// is chosen, else the status words.
pub fn spoken(count: usize, current: Option<(usize, &str)>, status: Option<&str>) -> String {
    match current {
        Some((at, source)) => format!("{}, {source}", super::copy::match_of(at + 1, count)),
        None => status.unwrap_or_default().to_owned(),
    }
}

#[derive(Default)]
pub struct Index {
    lines: Vec<Line>,
}

struct Line {
    id: String,
    offset: usize,
    text: String,
    details: Arc<[String]>,
    post: Option<Arc<Post>>,
}

struct Post {
    id: String,
    source: String,
}

impl Index {
    /// `opened` means a person opened this post, never an automatic reveal.
    pub fn new<'a>(
        row: &str,
        description: &[Block],
        entries: impl IntoIterator<Item = &'a Entry>,
        opened: impl Fn(&str) -> bool,
    ) -> Self {
        let mut index = Self::default();
        index.blocks(
            &format!("overview-md-{row}"),
            description,
            &Arc::default(),
            &None,
        );
        for entry in entries {
            if !entry.shown() {
                continue;
            }
            let kind = match &entry.kind {
                Kind::Comment { hidden: Some(_) } if !opened(&entry.id) => continue,
                Kind::Comment { .. } => "comment",
                Kind::Review { .. } => "review",
            };
            let post = Post {
                id: entry.id.clone(),
                source: format!("{kind} by {}", entry.author.name()),
            };
            index.blocks(
                &format!("conversation-md-{}", entry.id),
                entry.blocks(),
                &Arc::default(),
                &Some(Arc::new(post)),
            );
        }
        index
    }

    pub fn search(&self, query: &str) -> Result<(Vec<Match>, bool), find::Refused> {
        let found = find::find(
            self.lines.iter().map(|line| line.text.as_str()),
            query,
            MAX_FIND_HITS,
        )?;
        let hits = found
            .hits
            .into_iter()
            .map(|hit| {
                let line = &self.lines[hit.line];
                Match {
                    id: line.id.clone(),
                    span: line.offset + hit.span.start..line.offset + hit.span.end,
                    details: line.details.to_vec(),
                    entry: line.post.as_ref().map(|post| post.id.clone()),
                    source: line
                        .post
                        .as_ref()
                        .map_or_else(|| "description".into(), |post| post.source.clone()),
                }
            })
            .collect();
        Ok((hits, found.truncated))
    }

    fn blocks(
        &mut self,
        root: &str,
        blocks: &[Block],
        details: &Arc<[String]>,
        post: &Option<Arc<Post>>,
    ) {
        for (n, block) in blocks.iter().enumerate() {
            let id = format!("{root}-{n}");
            let mut add = |id: &str, offset: usize, text: String| {
                if !text.is_empty() {
                    self.lines.push(Line {
                        id: id.into(),
                        offset,
                        text,
                        details: details.clone(),
                        post: post.clone(),
                    });
                }
            };
            match block {
                Block::Paragraph(words) | Block::Heading(words) => paragraph(&id, words, add),
                Block::Quote(inner) => self.blocks(&id, inner, details, post),
                Block::List { start, items } => {
                    for (i, item) in items.iter().enumerate() {
                        let (_, body) = comment_view::list_item(*start, i, item);
                        self.blocks(&format!("{id}-{i}"), &body, details, post);
                    }
                }
                Block::Details { summary, blocks } => {
                    paragraph(&format!("{id}-s"), summary, add);
                    let mut parents = details.to_vec();
                    parents.push(id.clone());
                    self.blocks(&format!("{id}-d"), blocks, &parents.into(), post);
                }
                Block::Code(text) | Block::Suggestion { text, .. } => {
                    for (i, line) in text.split('\n').enumerate() {
                        if !line.is_empty() {
                            add(&format!("{id}-c{i}"), 0, line.replace('\t', "    "));
                        }
                    }
                }
                Block::Table { header, rows, .. } => {
                    for (r, row) in std::iter::once(header).chain(rows).enumerate() {
                        for (c, cell) in row.iter().enumerate() {
                            if !matches!(cell.as_slice(), [Inline::Link {url, ..}] if media::attachment_uuid(url).is_some())
                            {
                                paragraph(&format!("{id}-{r}-{c}"), cell, &mut add);
                            }
                        }
                    }
                }
                Block::Rule | Block::Media { .. } => {}
            }
        }
    }
}

/// Split around placeholders and the renderer's added destination warnings.
/// Neither is authored prose, and a match must not bridge a missing picture.
fn paragraph(id: &str, words: &[Inline], mut add: impl FnMut(&str, usize, String)) {
    let flat = flatten(words, Marks::default());
    let mut excluded: Vec<_> = flat
        .spans
        .into_iter()
        .filter_map(|(span, marks)| marks.image.then_some(span))
        .collect();
    for (span, url) in flat.links {
        if let Some(host) = comment::disguised_host(&flat.text[span.clone()], &url) {
            excluded.push(span.end..span.end + host.len() + 3);
        }
    }
    if excluded.is_empty() {
        add(id, 0, flat.text);
        return;
    }
    excluded.sort_unstable_by_key(|span| span.start);
    let mut start = 0;
    for span in excluded {
        add(id, start, flat.text[start..span.start].into());
        start = span.end;
    }
    add(id, start, flat.text[start..].into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::conversation::parse_answer;
    use serde_json::json;

    #[test]
    fn searches_visible_words_in_reading_order_even_under_folds() {
        let description = comment::parse(
            "Čaj **Žl**tý [žltý](https://target.test) ![private](pic.png)\n\n```\n\tžltý\n```",
            false,
        );
        let page = parse_answer(&json!({"data":{"repository":{"pullRequest":{"timelineItems":{"nodes":[
            {"__typename":"IssueComment","id":"bot","author":{"login":"robot","__typename":"Bot"},"body":"<details><summary>ŽLTÝ</summary>\n<details><summary>inner</summary>\n`žltý`\n</details>\n</details>"},
            {"__typename":"IssueComment","id":"hidden","isMinimized":true,"body":"secret žltý"},
            {"__typename":"PullRequestReview","id":"review","author":{"login":"alex"},"state":"APPROVED","body":"- [x] žltý"},
            {"__typename":"PullRequestReview","id":"pending","state":"PENDING","body":"žltý"}
        ]}}}}})).unwrap();
        let index = Index::new("pr", &description, &page.entries, |_| false);
        for absent in ["secret", "private", "target", "**", "details", "robot"] {
            assert!(index.search(absent).unwrap().0.is_empty(), "{absent}");
        }
        let (hits, truncated) = index.search("žltý").unwrap();
        assert!(!truncated);
        assert_eq!(hits.len(), 6);
        assert_eq!(hits[0].span, 5..11);
        assert_eq!(hits[1].span, 12..18);
        assert_eq!(hits[2].span, 4..10);
        assert_eq!(hits[2].source, "description");
        assert!(hits[3].details.is_empty());
        assert_eq!(
            hits[4].details,
            ["conversation-md-bot-0", "conversation-md-bot-0-d-0"]
        );
        assert_eq!(hits[4].source, "comment by robot");
        assert_eq!(hits[5].source, "review by alex");
        assert_eq!(hits[5].span, 0..6);
        let index = Index::new("pr", &description, &page.entries, |id| id == "hidden");
        assert_eq!(
            index.search("žltý").unwrap().0[5].entry.as_deref(),
            Some("hidden")
        );
    }

    #[test]
    fn status_and_spoken_words_are_the_desktop_s() {
        use find::Refused;
        assert_eq!(PLACEHOLDER, "Find in overview");
        assert_eq!(status_text(0, false, Some(Refused::Empty), None), None);
        assert_eq!(
            status_text(0, false, Some(Refused::TooLong), None).as_deref(),
            Some(super::super::copy::QUERY_TOO_LONG)
        );
        assert_eq!(
            status_text(0, false, None, None).as_deref(),
            Some("No matches in loaded text.")
        );
        assert_eq!(
            status_text(3, false, None, Some(1)).as_deref(),
            Some("Match 2 of 3")
        );
        assert_eq!(
            status_text(1000, true, None, Some(0)).as_deref(),
            Some("Match 1 of 1000 \u{b7} First 1000 matches shown")
        );
        assert_eq!(
            spoken(3, Some((1, "comment by x")), Some("Match 2 of 3")),
            "Match 2 of 3, comment by x"
        );
        assert_eq!(
            spoken(0, None, Some("No matches in loaded text.")),
            "No matches in loaded text."
        );
    }

    #[test]
    fn overflow_requires_an_actual_extra_hit() {
        for count in [1000, 1001] {
            let blocks = comment::parse(&"a".repeat(count), false);
            let index = Index::new("pr", &blocks, [], |_| false);
            let (hits, overflow) = index.search("A").unwrap();
            assert_eq!(hits.len(), 1000);
            assert_eq!(overflow, count > 1000);
        }
    }
}
