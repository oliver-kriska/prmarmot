//! Find in the overview for a front end that draws the flat rich blocks
//! (`reader_rich_blocks`, `rich_description`, a conversation entry's
//! `blocks`). Core's index finds the words; each hit is placed here in the
//! list that front end already holds: which entry, which block, which part
//! of the block, and where in that part's text.

use std::collections::HashMap;
use std::sync::MutexGuard;

use prmarmot_core::reader::comment::Block;
use prmarmot_core::reader::conversation;
use prmarmot_core::reader::description::Shown;
use prmarmot_core::reader::find::{self, Refused};
use prmarmot_core::reader::overview_find::{self, Index, Match};

use super::super::ReaderTextRange;
use super::{Key, ReaderOverview, ReaderOverviewKey};

/// Which text of a rich block a hit is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ReaderOverviewFindPart {
    /// A paragraph's or a heading's `text`.
    Text,
    /// A `DetailsStart`'s `summary`.
    Summary,
    /// One of a `Code` or `Suggestion` block's `lines`.
    Line { line: u32 },
    /// A table cell; row 0 is the header, row 1 the first of `rows`.
    Cell { row: u32, column: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderOverviewFindHit {
    /// `None` for the description, else the `ReaderConversationEntry.id`.
    pub entry: Option<String>,
    /// Index into that description's or entry's rich blocks.
    pub block: u32,
    pub part: ReaderOverviewFindPart,
    /// UTF-8 bytes of the part's text, as `ReaderText.links` are.
    pub range: ReaderTextRange,
    /// The enclosing `DetailsStart` blocks, outermost first: open them to
    /// show the hit.
    pub details: Vec<u32>,
    /// "description", "comment by alex", "review by alex".
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderOverviewFind {
    /// In reading order: the description, then each entry.
    pub hits: Vec<ReaderOverviewFindHit>,
    /// The search stopped at its bound; the status says so.
    pub truncated: bool,
    /// The chosen hit; kept across a new page when it is still found.
    pub current: Option<u32>,
    /// Under the field: "Match 2 of 3", "No matches in loaded text.", …
    pub status: Option<String>,
    /// For VoiceOver: "Match 2 of 3, comment by alex".
    pub spoken: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderOverviewFindStep {
    pub current: Option<u32>,
    pub hit: Option<ReaderOverviewFindHit>,
    pub status: Option<String>,
    pub spoken: String,
}

/// One overview's search, bounded by the core index's hit cap.
#[derive(Default)]
pub(super) struct Finding {
    key: Option<Key>,
    query: String,
    hits: Vec<ReaderOverviewFindHit>,
    truncated: bool,
    refused: Option<Refused>,
    current: Option<usize>,
}

impl Finding {
    /// The hit to choose in a new answer: the one chosen before when the
    /// query is the same and it is still found, else the first.
    fn chosen(&self, key: &Key, query: &str, hits: &[ReaderOverviewFindHit]) -> Option<usize> {
        let same = self.key.as_ref() == Some(key) && self.query == query;
        let kept = self
            .current
            .and_then(|at| self.hits.get(at))
            .filter(|_| same)
            .and_then(|old| {
                hits.iter().position(|hit| {
                    hit.entry == old.entry
                        && hit.block == old.block
                        && hit.part == old.part
                        && hit.range == old.range
                })
            });
        kept.or((!hits.is_empty()).then_some(0))
    }

    fn status(&self) -> Option<String> {
        overview_find::status_text(self.hits.len(), self.truncated, self.refused, self.current)
    }

    fn spoken(&self, status: Option<&str>) -> String {
        let current = self
            .current
            .and_then(|at| self.hits.get(at).map(|hit| (at, hit.source.as_str())));
        overview_find::spoken(self.hits.len(), current, status)
    }

    fn found(&self) -> ReaderOverviewFind {
        let status = self.status();
        ReaderOverviewFind {
            hits: self.hits.clone(),
            truncated: self.truncated,
            current: self.current.map(|at| at as u32),
            spoken: self.spoken(status.as_deref()),
            status,
        }
    }

    fn step(&self) -> ReaderOverviewFindStep {
        let status = self.status();
        ReaderOverviewFindStep {
            current: self.current.map(|at| at as u32),
            hit: self.current.and_then(|at| self.hits.get(at).cloned()),
            spoken: self.spoken(status.as_deref()),
            status,
        }
    }
}

/// What a block id of the index stands for in the rich list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Summary,
    Details,
    Code,
    Table,
}

/// The index's block ids (the Markdown tree's paths) and their rich
/// blocks. It walks the blocks in exactly the order `rich::append` pushes
/// them, and with the ids `Index` gives them.
#[derive(Default)]
struct Places(HashMap<String, (u32, Kind)>);

impl Places {
    fn of(root: &str, blocks: &[Block]) -> Self {
        let mut places = Self::default();
        let mut next = 0;
        places.walk(root, blocks, &mut next);
        places
    }

    fn walk(&mut self, root: &str, blocks: &[Block], next: &mut u32) {
        use prmarmot_core::reader::comment_view;
        for (n, block) in blocks.iter().enumerate() {
            let id = format!("{root}-{n}");
            let at = *next;
            *next += 1;
            match block {
                Block::Paragraph(_) | Block::Heading(_) => {
                    self.0.insert(id, (at, Kind::Text));
                }
                Block::Code(_) | Block::Suggestion { .. } => {
                    self.0.insert(id, (at, Kind::Code));
                }
                Block::Table { .. } => {
                    self.0.insert(id, (at, Kind::Table));
                }
                Block::Media { .. } | Block::Rule => {}
                Block::Quote(inner) => {
                    self.walk(&id, inner, next);
                    *next += 1; // QuoteEnd
                }
                Block::List { start, items } => {
                    for (i, item) in items.iter().enumerate() {
                        *next += 1; // ItemStart
                        let (_, body) = comment_view::list_item(*start, i, item);
                        self.walk(&format!("{id}-{i}"), &body, next);
                        *next += 1; // ItemEnd
                    }
                    *next += 1; // ListEnd
                }
                Block::Details { blocks, .. } => {
                    self.0.insert(format!("{id}-s"), (at, Kind::Summary));
                    self.walk(&format!("{id}-d"), blocks, next);
                    self.0.insert(id, (at, Kind::Details));
                    *next += 1; // DetailsEnd
                }
            }
        }
    }

    fn get(&self, id: &str, kind: Kind) -> Option<u32> {
        self.0
            .get(id)
            .filter(|(_, found)| *found == kind)
            .map(|(at, _)| *at)
    }

    /// Where a hit's id lands: a paragraph or summary as it is, a code line
    /// as `<block>-c<line>`, a cell as `<block>-<row>-<column>`.
    fn part(&self, id: &str) -> Option<(u32, ReaderOverviewFindPart)> {
        use ReaderOverviewFindPart as Part;
        if let Some(&(at, kind)) = self.0.get(id) {
            match kind {
                Kind::Text => return Some((at, Part::Text)),
                Kind::Summary => return Some((at, Part::Summary)),
                _ => {}
            }
        }
        if let Some((block, line)) = id.rsplit_once("-c") {
            if let (Some(at), Ok(line)) = (self.get(block, Kind::Code), line.parse()) {
                return Some((at, Part::Line { line }));
            }
        }
        let (rest, column) = id.rsplit_once('-')?;
        let (block, row) = rest.rsplit_once('-')?;
        let at = self.get(block, Kind::Table)?;
        Some((
            at,
            Part::Cell {
                row: row.parse().ok()?,
                column: column.parse().ok()?,
            },
        ))
    }
}

/// The description's root in the index; any fixed word will do.
const ROW: &str = "find";

/// Core's hits placed in the rich lists. A hit that cannot be placed is
/// left out (a test holds that none is).
fn place(
    hits: Vec<Match>,
    description: &[Block],
    entries: &[&conversation::Entry],
) -> Vec<ReaderOverviewFindHit> {
    let mut places: HashMap<Option<&str>, Places> = HashMap::new();
    places.insert(None, Places::of(&format!("overview-md-{ROW}"), description));
    for entry in entries {
        places.insert(
            Some(entry.id.as_str()),
            Places::of(&format!("conversation-md-{}", entry.id), entry.blocks()),
        );
    }
    hits.into_iter()
        .filter_map(|hit| {
            let list = places.get(&hit.entry.as_deref())?;
            let (block, part) = list.part(&hit.id)?;
            let details = hit
                .details
                .iter()
                .map(|id| list.get(id, Kind::Details))
                .collect::<Option<Vec<_>>>()?;
            Some(ReaderOverviewFindHit {
                entry: hit.entry,
                block,
                part,
                range: ReaderTextRange {
                    start: hit.span.start as u32,
                    end: hit.span.end as u32,
                },
                details,
                source: hit.source,
            })
        })
        .collect()
}

/// Search `query` in the description and the shown entries; `opened` names
/// the hidden comments a person opened by hand.
fn search(
    query: &str,
    description: &[Block],
    entries: &[&conversation::Entry],
    opened: &[String],
) -> (Vec<ReaderOverviewFindHit>, bool, Option<Refused>) {
    let index = Index::new(ROW, description, entries.iter().copied(), |id| {
        opened.iter().any(|open| open == id)
    });
    match index.search(query) {
        Ok((hits, truncated)) => (place(hits, description, entries), truncated, None),
        Err(refused) => (Vec::new(), false, Some(refused)),
    }
}

impl ReaderOverview {
    fn finding(&self) -> MutexGuard<'_, Finding> {
        self.finding.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl ReaderOverview {
    /// Search the overview's loaded words: call on each change of the query,
    /// and again with the same query when a page, the description or an
    /// opened hidden comment arrives. The same query keeps the chosen hit
    /// when it is still found (same entry, block, part and range); a new one
    /// chooses the first.
    pub fn find(
        &self,
        key: ReaderOverviewKey,
        query: String,
        opened_entries: Vec<String>,
        now_ms: u64,
    ) -> ReaderOverviewFind {
        let key = Key::from(key);
        let (description, conversation) = {
            let descriptions = self.loads();
            let description = match descriptions.shown_for(&key) {
                Shown::Ready(found)
                | Shown::Outdated { found, .. }
                | Shown::Updating { found, .. } => Some(found),
                _ => None,
            };
            let conversations = self.conversations.lock().unwrap_or_else(|e| e.into_inner());
            let conversation = match conversations.shown_for_at(&key, &descriptions.pause, now_ms) {
                conversation::Shown::Ready { conversation, .. } => Some(conversation),
                _ => None,
            };
            (description, conversation)
        };
        let entries: Vec<&conversation::Entry> =
            conversation.iter().flat_map(|c| c.shown()).collect();
        let blocks = description.as_ref().map_or(&[][..], |d| d.blocks());
        let (hits, truncated, refused) = search(&query, blocks, &entries, &opened_entries);

        let mut finding = self.finding();
        let current = finding.chosen(&key, &query, &hits);
        *finding = Finding {
            current,
            key: Some(key),
            query,
            hits,
            truncated,
            refused,
        };
        finding.found()
    }

    /// The next or previous hit, wrapping at the ends.
    pub fn find_step(&self, forward: bool) -> ReaderOverviewFindStep {
        let mut finding = self.finding();
        if let Some(at) = find::step(finding.hits.len(), finding.current, forward) {
            finding.current = Some(at);
        }
        finding.step()
    }

    /// Find closed: forget the hits.
    pub fn find_clear(&self) {
        *self.finding() = Finding::default();
    }
}

/// The Find field's placeholder, the same as the desktop's.
#[uniffi::export]
pub fn reader_overview_find_placeholder() -> String {
    overview_find::PLACEHOLDER.to_owned()
}

#[cfg(test)]
mod tests;
