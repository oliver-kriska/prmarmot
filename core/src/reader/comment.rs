//! A review comment's Markdown as inert blocks (spec R32, R33).
//!
//! The subset GitHub review comments use most: paragraphs with their line
//! breaks, emphasis, lists (task boxes read-only, in the bullet's place),
//! sub- and superscripts as `_x` and `^x`, quotes (an alert's kind in
//! words), headings,
//! inline and fenced code,
//! HTTP(S) links, typed or bare, and suggested changes. HTML comments are not
//! shown, as GitHub shows none. Raw HTML GitHub allows is read for what it
//! means where this subset has it (`<br>`, `<b>`, `<i>`, `<code>`, `<kbd>`,
//! `<a href>`, `<sup>`, `<sub>`), and otherwise its tags are not shown and
//! its text is; a tag's attributes never become anything but an `<a>`'s link and an
//! `<img>`'s alt. Everything else stays the literal text it was typed as.
//! Images become their alt text: nothing here, and nothing drawn from it,
//! ever fetches a URL.
//!
//! Bounded: blocks and inline spans are capped, nesting is capped, and the
//! search for a closing delimiter draws on one scan budget per comment, so
//! a hostile body costs linear work and then reads as plain text.
//!
//! No front-end types: the desktop draws these, and the iPad can too.

use super::media::{self, MediaKind, MediaRef};

/// Blocks kept per comment; the rest of the body is one literal paragraph.
pub const MAX_BLOCKS: usize = 400;
/// Inline spans kept per block; the rest is literal text.
pub const MAX_INLINES: usize = 2_000;
/// Quote and list nesting kept; deeper markers stay literal.
pub const MAX_DEPTH: usize = 6;
/// Bytes the inline parser may scan looking for closing delimiters, per
/// comment. Past it, the remaining text is literal.
pub const MAX_INLINE_SCAN: usize = 1 << 20;
/// Longest link kept as a link.
pub const MAX_LINK_BYTES: usize = 2_048;
/// A task list item that is open, and one that is done: drawn before its
/// words, never a control (nothing here changes a comment).
pub const TASK_OPEN: char = '\u{2610}';
pub const TASK_DONE: char = '\u{2611}';

/// A table's rows and columns past these are counted, not kept: the front
/// ends say how many more there are.
pub const MAX_TABLE_ROWS: usize = 50;
pub const MAX_TABLE_COLUMNS: usize = 12;

/// The longest HTML tag looked for (an image's, or any other).
pub const MAX_HTML_TAG_BYTES: usize = 2_048;

/// The HTML elements GitHub keeps in a comment: their tags are not shown.
/// A name outside it (`<T>`, `<String>`) is text as typed.
const HTML_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "center",
    "cite",
    "code",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "picture",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "section",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// One HTML tag at the start of a text: its element (from
/// [`HTML_ELEMENTS`]), whether it closes one, an `<a>`'s `href` as typed,
/// and the tag's length.
struct HtmlTag {
    name: &'static str,
    closing: bool,
    href: Option<String>,
    len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Emphasis(Vec<Inline>),
    Strong(Vec<Inline>),
    Code(String),
    /// Only ever an `http` or `https` URL with a host (see [`safe_link`]).
    Link {
        label: Vec<Inline>,
        url: String,
    },
    /// An image: its alt text, and its address when it passed
    /// [`safe_link`] (`None` past [`media::MAX_MEDIA_PER_BODY`] or the
    /// depth cap). Drawn as "Image not loaded: {alt}" until a front end
    /// loads it under [`media::policy`]; the parser never fetches it.
    Image {
        alt: String,
        src: Option<MediaRef>,
    },
    Break,
    /// A task list item's read-only box, open or done: only ever first in
    /// its item's first paragraph. Its text is the box's glyph and a space
    /// ([`TASK_OPEN`], [`TASK_DONE`]); an unordered list draws it where
    /// the bullet would be ([`task`], [`without_task`]).
    Task {
        done: bool,
    },
}

/// How a table column's cells sit, from its delimiter row's colons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Default,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(Vec<Inline>),
    Quote(Vec<Block>),
    List {
        /// The first number of an ordered list.
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Code(String),
    /// A suggested change: the replacement text exactly, whitespace kept.
    /// Empty means "remove these lines". `complete` is false when the body
    /// was cut inside the block, which must not read as the whole change.
    Suggestion {
        text: String,
        complete: bool,
    },
    Rule,
    /// A `<details>` block: its summary, and what it holds. Closed until
    /// opened by a click; the block carries no state of its own, so each
    /// front end keeps which ones are open (desktop: a bounded set keyed
    /// by where it is drawn). The summary is "Details" when none is given,
    /// as a browser shows it.
    Details {
        summary: Vec<Inline>,
        blocks: Vec<Block>,
    },
    /// A table: one alignment and one header cell per column kept, and its
    /// rows, each with exactly that many cells. Rows past
    /// [`MAX_TABLE_ROWS`] and columns past [`MAX_TABLE_COLUMNS`] are only
    /// counted (`more_rows`, `more_columns`).
    Table {
        align: Vec<Align>,
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        more_rows: usize,
        more_columns: usize,
    },
    /// One image, video or GitHub attachment standing on its own: from a
    /// paragraph that holds only images (one block each, in order), a
    /// paragraph that is only attachment addresses (bare or linked), or a
    /// `<video src>` on its own line. An image inside running text stays an
    /// [`Inline::Image`]. Drawn as [`Block::Media`]'s [`media_inlines`]
    /// until a front end draws media.
    Media {
        media: MediaRef,
        kind: MediaKind,
        /// It continues the paragraph of the media block just before it:
        /// both stood in one paragraph of the body, so a front end that
        /// draws media may set them side by side. `false` for the first of
        /// a paragraph and for a video on its own line.
        joined: bool,
    },
}

/// What a media block reads as where media is not drawn: an image's
/// words, or a link to an attachment or a video (its words, else its
/// address), as the paragraph it came from read.
pub fn media_inlines(media: &MediaRef, kind: MediaKind) -> Vec<Inline> {
    match kind {
        MediaKind::Image => vec![Inline::Image {
            alt: media.alt.clone(),
            src: Some(media.clone()),
        }],
        MediaKind::Video | MediaKind::Attachment => {
            let words = if media.alt.trim().is_empty() {
                media.url.clone()
            } else {
                media.alt.clone()
            };
            vec![Inline::Link {
                label: vec![Inline::Text(words)],
                url: media.url.clone(),
            }]
        }
    }
}

#[cfg(test)]
thread_local! {
    // Bytes the bounded delimiter scans looked at, for the work tests.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // The deepest inline nesting parsed, for the depth tests.
    static DEEPEST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Parse a comment body. `truncated` says the body was cut at the byte
/// ceiling, so an open fence at its end is incomplete rather than closed by
/// the end of the comment.
pub fn parse(body: &str, truncated: bool) -> Vec<Block> {
    parse_with(body, truncated, None)
}

/// [`parse`] for a body whose forge leaves some addresses relative: they
/// are read against `place`. GitHub's are whole, so its bodies have none.
pub fn parse_at(body: &str, truncated: bool, place: &dyn Place) -> Vec<Block> {
    parse_with(body, truncated, Some(place))
}

/// Where a body was written.
pub trait Place {
    /// The whole address `raw` stands for, when it names an upload.
    fn upload(&self, raw: &str) -> Option<Placed>;

    /// The address a relative link stands for, still to pass [`safe_link`].
    fn link(&self, _raw: &str) -> Option<String> {
        None
    }

    /// The forge's own shorthand at the start of `text` (a `#`, `!` or `@`),
    /// with the words just before it.
    fn reference(&self, _before: &str, _text: &str) -> Option<Reference> {
        None
    }

    /// The size written at the start of `text`, right after an image.
    fn image_size(&self, _text: &str) -> Option<ImageSize> {
        None
    }
}

/// Another request, an issue or an account named in running text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// Bytes of the words before the mark that belong to it.
    pub before: usize,
    /// Bytes from the mark on that are drawn, and that are read: a suffix
    /// that only asks the forge for more words is not drawn.
    pub shown: usize,
    pub len: usize,
    /// Still to pass [`safe_link`].
    pub url: String,
}

/// An image's size as its forge writes it, and how many bytes that took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSize {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub len: usize,
}

/// An address read against a [`Place`]: whole, and still to pass
/// [`safe_link`] like one that was typed whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub url: String,
    /// The file it is, when it is the request's own project's.
    pub upload: Option<media::elsewhere::Upload>,
}

fn parse_with(body: &str, truncated: bool, place: Option<&dyn Place>) -> Vec<Block> {
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = body.split('\n').collect();
    let mut budget = MAX_INLINE_SCAN;
    let mut parser = Parser {
        budget: &mut budget,
        blocks: 0,
        truncated,
        in_link: 0,
        media: 0,
        place,
    };
    parser.blocks(&lines, 0)
}

/// The text a reader sees, without markup: for a collapsed card's first
/// line and for accessible names.
pub fn plain_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        if !out.is_empty() {
            out.push('\n');
        }
        block_text(block, &mut out);
    }
    out
}

/// A URL that may become a link action: `http` or `https`, a host, no
/// whitespace or control characters, not too long. Anything else (local
/// files, custom schemes, `javascript:`, protocol-relative) is refused.
pub fn safe_link(raw: &str) -> Option<String> {
    let url = raw.trim();
    let url = url
        .strip_prefix('<')
        .and_then(|u| u.strip_suffix('>'))
        .unwrap_or(url);
    if url.is_empty() || url.len() > MAX_LINK_BYTES {
        return None;
    }
    // A backslash is a slash to a browser and not to this check, and a
    // format character can reorder or hide what the address reads as (P9).
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\' || is_format(c))
    {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Userinfo (`text@host`) makes the address read as one host and go to
    // another; a host outside ASCII can pass for one it is not (P9).
    if host.is_empty()
        || host.starts_with(':')
        || host.starts_with('.')
        || host.contains('@')
        || !host.is_ascii()
    {
        return None;
    }
    Some(url.to_owned())
}

/// Unicode format characters that change how an address reads: bidi
/// controls, zero-width characters, the soft hyphen and the BOM.
fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

struct Parser<'b> {
    budget: &'b mut usize,
    blocks: usize,
    truncated: bool,
    /// How many link labels are being read: an address typed inside one
    /// is its words, not a second link.
    in_link: usize,
    /// Media kept with their addresses so far ([`media::MAX_MEDIA_PER_BODY`]).
    media: usize,
    place: Option<&'b dyn Place>,
}

/// A fence opener: its character, its length and its info word.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    if len < 3 {
        return None;
    }
    let info = trimmed[len..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, len, info.split_whitespace().next().unwrap_or("")))
}

fn closes(line: &str, ch: char, len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let run = trimmed.chars().take_while(|&c| c == ch).count();
    run >= len && trimmed[run * ch.len_utf8()..].trim().is_empty()
}

fn heading(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    Some(rest.trim().trim_end_matches('#').trim_end())
}

/// A paragraph line without what marks its hard break: trailing spaces,
/// and one unescaped backslash, except on the last line, where a backslash
/// is the text's own (review nit: `C:\dir\` kept its backslashes).
fn hard_break_trimmed(line: &str, last: bool) -> &str {
    let line = line.trim_end_matches(' ');
    let run = line.len() - line.trim_end_matches('\\').len();
    if !last && run % 2 == 1 {
        &line[..line.len() - 1]
    } else {
        line
    }
}

fn rule(line: &str) -> bool {
    // Four spaces of indent is code, not a rule (review nit).
    if line.len() - line.trim_start_matches(' ').len() > 3 {
        return false;
    }
    let trimmed = line.trim();
    let Some(ch) = trimmed.chars().next() else {
        return false;
    };
    if !matches!(ch, '-' | '*' | '_') {
        return false;
    }
    let marks = trimmed.chars().filter(|&c| c == ch).count();
    marks >= 3 && trimmed.chars().all(|c| c == ch || c == ' ')
}

fn quote(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let rest = trimmed.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// A list marker: the ordered start (if any), and the content's column.
fn list_marker(line: &str) -> Option<(Option<u64>, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    let (start, marker_len) = if matches!(first, '-' | '*' | '+') {
        (None, 1)
    } else {
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after = rest[digits..].chars().next()?;
        if after != '.' && after != ')' {
            return None;
        }
        (rest[..digits].parse().ok(), digits + 1)
    };
    let after = &rest[marker_len..];
    if after.is_empty() {
        return Some((start, indent + marker_len));
    }
    if !after.starts_with(' ') {
        return None;
    }
    let spaces = after.len() - after.trim_start_matches(' ').len();
    // Four or more spaces after the marker would be code; keep one.
    let gap = if spaces > 4 { 1 } else { spaces };
    Some((start, indent + marker_len + gap))
}

fn dedent(line: &str, columns: usize) -> &str {
    let (mut column, mut at) = (0, 0);
    for byte in line.bytes() {
        if column >= columns {
            break;
        }
        match byte {
            b' ' => column += 1,
            // A tab is one indentation level: to the next multiple of four,
            // and never split.
            b'\t' => column = (column / 4 + 1) * 4,
            _ => break,
        }
        at += 1;
    }
    &line[at..]
}

/// A line's leading whitespace in columns, a tab to the next multiple of
/// four.
fn indent_of(line: &str) -> usize {
    let mut column = 0;
    for byte in line.bytes() {
        match byte {
            b' ' => column += 1,
            b'\t' => column = (column / 4 + 1) * 4,
            _ => break,
        }
    }
    column
}

impl Parser<'_> {
    fn blocks(&mut self, lines: &[&str], depth: usize) -> Vec<Block> {
        // Owned, so the text after an HTML comment's `-->` can take its
        // line's place and be read as the start of a line.
        let mut lines = lines.to_vec();
        let mut out = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            if self.blocks >= MAX_BLOCKS {
                // The rest reads as typed.
                let rest = lines[i..].join("\n");
                if !rest.trim().is_empty() {
                    out.push(Block::Paragraph(vec![Inline::Text(rest)]));
                }
                break;
            }
            let line = lines[i];
            if line.trim().is_empty() {
                i += 1;
                continue;
            }
            self.blocks += 1;
            if let Some((ch, len, info)) = fence(line) {
                let suggestion = info.eq_ignore_ascii_case("suggestion");
                let mut body = Vec::new();
                let mut j = i + 1;
                let mut closed = false;
                while j < lines.len() {
                    if closes(lines[j], ch, len) {
                        closed = true;
                        break;
                    }
                    body.push(lines[j]);
                    j += 1;
                }
                let text = body.join("\n");
                out.push(if suggestion {
                    Block::Suggestion {
                        text,
                        complete: closed || !self.truncated,
                    }
                } else {
                    Block::Code(text)
                });
                i = if closed { j + 1 } else { j };
                continue;
            }
            if let Some(after) = comment_opener(line) {
                // An HTML comment opening a line: none of it is shown, up
                // to the first `-->` however many lines on, or to the end
                // of the body (CommonMark's HTML block, kind 2). What
                // follows the `-->` on its line is read as a line.
                let mut j = i;
                let mut hay = after;
                let rest = loop {
                    if let Some(at) = hay.find("-->") {
                        break Some(&hay[at + 3..]);
                    }
                    j += 1;
                    match lines.get(j) {
                        Some(next) => hay = *next,
                        None => break None,
                    }
                };
                match rest {
                    Some(rest) if !rest.trim().is_empty() => {
                        lines[j] = rest;
                        i = j;
                    }
                    Some(_) => i = j + 1,
                    None => break,
                }
                continue;
            }
            if let Some(after) = details_opener(line).filter(|_| depth < MAX_DEPTH) {
                let (end, rest) = self.details_end(&lines, i, after);
                let mut held: Vec<&str> = Vec::new();
                match end {
                    Some((j, before)) if j == i => held.push(before),
                    Some((j, before)) => {
                        held.push(after);
                        held.extend_from_slice(&lines[i + 1..j]);
                        held.push(before);
                    }
                    None => {
                        held.push(after);
                        held.extend_from_slice(&lines[i + 1..]);
                    }
                }
                let (summary, held) = self.summary(held);
                let blocks = self.blocks(&held, depth + 1);
                out.push(Block::Details { summary, blocks });
                match (end, rest) {
                    (Some((j, _)), Some(rest)) if !rest.trim().is_empty() => {
                        lines[j] = rest;
                        i = j;
                    }
                    (Some((j, _)), _) => i = j + 1,
                    (None, _) => break,
                }
                continue;
            }
            if let Some(text) = heading(line) {
                let text = self.uncommented(&[text]);
                let text = text.first().map_or("", |text| text.trim_end());
                out.push(Block::Heading(self.inlines(text, 0)));
                i += 1;
                continue;
            }
            if rule(line) {
                out.push(Block::Rule);
                i += 1;
                continue;
            }
            if depth < MAX_DEPTH && quote(line).is_some() {
                let mut inner = Vec::new();
                while i < lines.len() {
                    match quote(lines[i]) {
                        Some(rest) => inner.push(rest),
                        None => break,
                    }
                    i += 1;
                }
                // An alert (`> [!NOTE]` on a line of its own): its kind in
                // words over the rest, read as a quote.
                let alert = inner.first().and_then(|first| alert_label(first));
                let body = if alert.is_some() {
                    &inner[1..]
                } else {
                    &inner[..]
                };
                let mut blocks = self.blocks(body, depth + 1);
                if let Some(label) = alert {
                    let label = Inline::Strong(vec![Inline::Text(label.to_owned())]);
                    blocks.insert(0, Block::Paragraph(vec![label]));
                }
                out.push(Block::Quote(blocks));
                continue;
            }
            if depth < MAX_DEPTH {
                if let Some((start, _)) = list_marker(line) {
                    let ordered = start.is_some();
                    let mut items: Vec<Vec<&str>> = Vec::new();
                    // Where the last item's words start: a marker indented
                    // that far or more opens a list inside that item
                    // (CommonMark's content column), one less a sibling.
                    let mut content = 0;
                    while i < lines.len() {
                        let current = lines[i];
                        let indent = indent_of(current);
                        match list_marker(current) {
                            Some((s, column))
                                if s.is_some() == ordered
                                    && (items.is_empty() || indent < content) =>
                            {
                                content = column;
                                items.push(vec![dedent(&current[column.min(current.len())..], 0)]);
                                i += 1;
                            }
                            _ => {
                                if current.trim().is_empty() {
                                    // A blank line continues the list only if
                                    // an item or its body follows.
                                    let next = lines.get(i + 1).copied().unwrap_or("");
                                    let continues = list_marker(next)
                                        .is_some_and(|(s, _)| s.is_some() == ordered)
                                        || (!next.trim().is_empty() && indent_of(next) >= 2);
                                    if !continues || items.is_empty() {
                                        break;
                                    }
                                    if let Some(item) = items.last_mut() {
                                        item.push("");
                                    }
                                    i += 1;
                                } else if indent >= 2 || !items.is_empty() && !starts_block(current)
                                {
                                    // Dedented to the item's words, so what
                                    // is nested deeper keeps its indent.
                                    if let Some(item) = items.last_mut() {
                                        item.push(dedent(current, content.max(2)));
                                    }
                                    i += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                    let items = items
                        .into_iter()
                        .map(|mut item| {
                            // A task's box is drawn as a glyph, read-only.
                            let task = item.first().and_then(|first| task_box(first));
                            if let Some((_, rest)) = task {
                                item[0] = rest;
                            }
                            let mut blocks = self.blocks(&item, depth + 1);
                            if let Some((glyph, _)) = task {
                                let mark = Inline::Task {
                                    done: glyph == TASK_DONE,
                                };
                                match blocks.first_mut() {
                                    Some(Block::Paragraph(inlines)) => inlines.insert(0, mark),
                                    _ => blocks.insert(0, Block::Paragraph(vec![mark])),
                                }
                            }
                            blocks
                        })
                        .collect();
                    out.push(Block::List { start, items });
                    continue;
                }
            }
            if let Some(align) = table_at(&lines, i) {
                let columns = align.len().min(MAX_TABLE_COLUMNS);
                let more_columns = align.len() - columns;
                let header = self.cells(lines[i], columns);
                let mut rows = Vec::new();
                let mut more_rows = 0;
                i += 2;
                // Rows run to a blank line or another block.
                while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(lines[i]) {
                    if rows.len() < MAX_TABLE_ROWS {
                        rows.push(self.cells(lines[i], columns));
                    } else {
                        more_rows += 1;
                    }
                    i += 1;
                }
                out.push(Block::Table {
                    align: align.into_iter().take(columns).collect(),
                    header,
                    rows,
                    more_rows,
                    more_columns,
                });
                continue;
            }
            if let Some((media, used)) = self.video_line(&lines, i) {
                out.push(Block::Media {
                    media,
                    kind: MediaKind::Video,
                    joined: false,
                });
                i += used;
                continue;
            }
            // A paragraph: lines up to a blank line or another block.
            let mut text = vec![line.trim_start()];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() || starts_block(next) || table_at(&lines, i).is_some() {
                    break;
                }
                text.push(next.trim_start());
                i += 1;
            }
            let owned;
            let text: Vec<&str> = if text.iter().any(|line| line.contains("<!--")) {
                owned = self.uncommented(&text);
                owned.iter().map(String::as_str).collect()
            } else {
                text
            };
            let inlines = self.paragraph(&text);
            if !inlines.is_empty() {
                out.extend(self.media_blocks(inlines));
            }
        }
        out
    }

    /// A paragraph's lines without the HTML comments inside them, which
    /// may run on across its lines: the text before and after one then
    /// joins on one line. A `<!--` with no `-->` later in the paragraph is
    /// text, as is one inside a code span on its line. Linear: once no
    /// `-->` is left, no `<!--` after it looks again.
    fn uncommented(&mut self, lines: &[&str]) -> Vec<String> {
        let mut out = vec![String::new()];
        let mut open = false;
        let mut unclosed = false;
        for (n, line) in lines.iter().enumerate() {
            if n > 0 && !open {
                out.push(String::new());
            }
            let bytes = line.as_bytes();
            let mut k = 0;
            while k < line.len() {
                if open {
                    match line[k..].find("-->") {
                        Some(at) => {
                            k += at + 3;
                            open = false;
                            // Spaces on both sides read as one, as GitHub
                            // shows them.
                            let spaced = out.last().is_some_and(|l| l.ends_with(' '));
                            if spaced && line[k..].starts_with(' ') {
                                k += 1;
                            }
                            continue;
                        }
                        None => break,
                    }
                }
                let current = out.last_mut().expect("a line");
                if bytes[k] == b'`' {
                    let run = bytes[k..].iter().take_while(|&&b| b == b'`').count();
                    let end = self
                        .find_run(line, k + run, b'`', run)
                        .map_or(k + run, |e| e + run);
                    current.push_str(&line[k..end]);
                    k = end;
                    continue;
                }
                if !unclosed && line[k..].starts_with("<!--") {
                    if line[k + 4..].contains("-->")
                        || lines[n + 1..].iter().any(|l| l.contains("-->"))
                    {
                        open = true;
                        k += 4;
                        continue;
                    }
                    unclosed = true;
                }
                let ch = line[k..].chars().next().unwrap_or(' ');
                current.push(ch);
                k += ch.len_utf8();
            }
        }
        out
    }

    /// Where the `<details>` opened on line `at` (its text after the tag
    /// being `after`) closes: the line of its matching `</details>`, the
    /// text before that tag on the line, and the text after it. Nested
    /// details count; fenced code does not. `None` when it never closes:
    /// it holds the rest of the body, as a browser reads it. The lines
    /// looked at are charged to the scan budget.
    fn details_end<'l>(
        &mut self,
        lines: &[&'l str],
        at: usize,
        after: &'l str,
    ) -> (Option<(usize, &'l str)>, Option<&'l str>) {
        let mut open = 1usize;
        let mut fenced: Option<(char, usize)> = None;
        for (j, whole) in lines.iter().enumerate().skip(at) {
            let line: &str = if j == at { after } else { whole };
            if !self.spend(line.len()) {
                return (None, None);
            }
            if let Some((ch, len)) = fenced {
                if closes(line, ch, len) {
                    fenced = None;
                }
                continue;
            }
            if j > at {
                if let Some((ch, len, _)) = fence(line) {
                    fenced = Some((ch, len));
                    continue;
                }
            }
            let lower = line.to_ascii_lowercase();
            let find = |from: usize, what: &str| lower[from..].find(what).map(|f| from + f);
            // Each search resumes where the last of its kind ended: linear.
            let mut next_open = find(0, "<details");
            let mut next_close = find(0, "</details");
            loop {
                let (found, closing) = match (next_open, next_close) {
                    (Some(o), Some(c)) if c < o => (c, true),
                    (Some(o), _) => (o, false),
                    (None, Some(c)) => (c, true),
                    (None, None) => break,
                };
                if closing {
                    let close = lower[found..]
                        .find('>')
                        .map_or(lower.len(), |c| found + c + 1);
                    open -= 1;
                    if open == 0 {
                        return (Some((j, &line[..found])), Some(&line[close..]));
                    }
                    next_close = find(close, "</details");
                    if next_open.is_some_and(|o| o < close) {
                        next_open = find(close, "<details");
                    }
                } else {
                    let tail = lower.as_bytes().get(found + 8).copied();
                    if tail.is_none_or(|b| b == b'>' || b.is_ascii_whitespace()) {
                        open += 1;
                    }
                    next_open = find(found + 8, "<details");
                }
            }
        }
        (None, None)
    }

    /// A details block's summary, from a `<summary>` opening what it holds
    /// (after blank lines), and the lines left after it. Without one, the
    /// summary is the word a browser shows.
    fn summary<'l>(&mut self, mut held: Vec<&'l str>) -> (Vec<Inline>, Vec<&'l str>) {
        let fallback = || vec![Inline::Text(crate::reader::copy::DETAILS.to_owned())];
        let Some(first) = held.iter().position(|line| !line.trim().is_empty()) else {
            return (fallback(), held);
        };
        let line = held[first].trim_start();
        let opens = line.len() >= 8
            && line[..8].eq_ignore_ascii_case("<summary")
            && line
                .as_bytes()
                .get(8)
                .is_some_and(|b| *b == b'>' || b.is_ascii_whitespace());
        let Some(tag_end) = opens.then(|| line.find('>')).flatten() else {
            return (fallback(), held);
        };
        // The summary runs to its `</summary>`, on this line or a later one.
        let mut words: Vec<&str> = Vec::new();
        let mut j = first;
        let mut text = &line[tag_end + 1..];
        let rest = loop {
            let lower = text.to_ascii_lowercase();
            if let Some(at) = lower.find("</summary") {
                words.push(&text[..at]);
                let close = lower[at..].find('>').map_or(text.len(), |c| at + c + 1);
                break Some(&text[close..]);
            }
            words.push(text);
            j += 1;
            match held.get(j) {
                Some(next) => text = next,
                None => break None,
            }
        };
        let Some(rest) = rest else {
            // Never closed: the opener was text after all.
            return (fallback(), held);
        };
        let joined = words
            .iter()
            .map(|w| w.trim())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let summary = self.inlines(&joined, 0);
        held.drain(..j);
        held[0] = rest;
        let summary = if summary.is_empty() {
            fallback()
        } else {
            summary
        };
        (summary, held)
    }

    /// A table row's first `columns` cells as inlines, empty ones added
    /// where the row has fewer (as GitHub draws it).
    fn cells(&mut self, line: &str, columns: usize) -> Vec<Vec<Inline>> {
        let mut cells: Vec<Vec<Inline>> = row_cells(line)
            .take(columns)
            .map(|cell| self.inlines(&cell.replace("\\|", "|"), 0))
            .collect();
        cells.resize(columns, Vec::new());
        cells
    }

    fn paragraph(&mut self, lines: &[&str]) -> Vec<Inline> {
        let mut out = Vec::new();
        // Whether a line before this one is shown: a line holding only
        // what GitHub does not show (an HTML comment, tags) is no line at
        // all.
        let mut shown = false;
        for (n, line) in lines.iter().enumerate() {
            if out.len() >= MAX_INLINES {
                // Past the cap the rest reads as typed, never cut off.
                out.push(Inline::Break);
                out.push(Inline::Text(lines[n..].join("\n")));
                break;
            }
            if line.trim().is_empty() {
                // Only possible where an HTML comment was the whole line.
                continue;
            }
            let line = hard_break_trimmed(line, n + 1 == lines.len());
            // A line shaped like a reference definition names an address
            // something (often an image) pointed at: it is never a link.
            let reference = reference_shaped(line);
            self.in_link += usize::from(reference);
            let inlines = self.inlines(line, 0);
            self.in_link -= usize::from(reference);
            if inlines.is_empty() && !line.is_empty() {
                continue;
            }
            if n > 0 && shown {
                // A comment's line breaks are kept, as GitHub shows them.
                out.push(Inline::Break);
            }
            shown = true;
            out.extend(inlines);
        }
        out
    }

    fn inlines(&mut self, text: &str, depth: usize) -> Vec<Inline> {
        #[cfg(test)]
        DEEPEST.with(|d| d.set(d.get().max(depth)));
        let mut out: Vec<Inline> = Vec::new();
        let mut plain = String::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < text.len() {
            if out.len() >= MAX_INLINES {
                plain.push_str(&text[i..]);
                break;
            }
            let c = bytes[i];
            // Backslash escapes an ASCII punctuation mark.
            if c == b'\\' {
                if let Some(&next) = bytes.get(i + 1) {
                    if next.is_ascii_punctuation() {
                        plain.push(next as char);
                        i += 2;
                        continue;
                    }
                }
            }
            if c == b'`' {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                if let Some(end) = self.find_run(text, i + run, b'`', run) {
                    flush(&mut plain, &mut out);
                    let inner = &text[i + run..end];
                    let inner = if inner.len() >= 2
                        && inner.starts_with(' ')
                        && inner.ends_with(' ')
                        && !inner.trim().is_empty()
                    {
                        &inner[1..inner.len() - 1]
                    } else {
                        inner
                    };
                    out.push(Inline::Code(inner.to_owned()));
                    i = end + run;
                    continue;
                }
                plain.push_str(&text[i..i + run]);
                i += run;
                continue;
            }
            if c == b'!' && bytes.get(i + 1) == Some(&b'[') {
                if let Some((label, url, end)) = self.link_parts(text, i + 1) {
                    flush(&mut plain, &mut out);
                    let size = self.place.and_then(|place| place.image_size(&text[end..]));
                    let (width, height) = size.map_or((None, None), |s| (s.width, s.height));
                    // Past the depth cap the alt is the label as typed,
                    // and no address is kept (P8).
                    let (alt, src) = if depth < MAX_DEPTH {
                        let alt = plain_inlines(&self.inlines(label, depth + 1));
                        let src = self.media_ref(url, &alt, width, height);
                        (alt, src)
                    } else {
                        (label.to_owned(), None)
                    };
                    out.push(Inline::Image { alt, src });
                    i = end + size.map_or(0, |size| size.len);
                    continue;
                }
            }
            if c == b'[' && depth < MAX_DEPTH {
                if let Some((label, url, end)) = self.link_parts(text, i) {
                    self.in_link += 1;
                    let label = self.inlines(label, depth + 1);
                    self.in_link -= 1;
                    if holds_link(&label) {
                        // A link never holds a link: the inner one wins and
                        // this bracket is text (CommonMark; review nit).
                        plain.push('[');
                        i += 1;
                        continue;
                    }
                    flush(&mut plain, &mut out);
                    match self.link(url) {
                        Some(url) => out.push(Inline::Link { label, url }),
                        // A refused link keeps its words, not its target.
                        None => out.extend(label),
                    }
                    i = end;
                    continue;
                }
            }
            if c == b'<' {
                // An HTML image reads like a Markdown one: its alt text,
                // its address only as a checked media address (R27).
                if let Some((alt, src, len)) = self.html_image(&text[i..]) {
                    flush(&mut plain, &mut out);
                    let src = src
                        .and_then(|(url, width, height)| self.media_ref(&url, &alt, width, height));
                    out.push(Inline::Image { alt, src });
                    i += len;
                    continue;
                }
                if let Some(tag) = self.html_tag(&text[i..]) {
                    i += tag.len;
                    if tag.name == "br" {
                        flush(&mut plain, &mut out);
                        out.push(Inline::Break);
                    } else if !tag.closing && depth < MAX_DEPTH {
                        if let Some((read, after)) = self.html_element(text, i, &tag, depth) {
                            i = after;
                            for inline in read {
                                match inline {
                                    Inline::Text(words) => plain.push_str(&words),
                                    other => {
                                        flush(&mut plain, &mut out);
                                        out.push(other);
                                    }
                                }
                            }
                        }
                    }
                    // Any other tag, and a closing one met alone, is not
                    // shown; the text around it is.
                    continue;
                }
                // An autolink is short: look no further than a link can be.
                let window = (i + 2 + MAX_LINK_BYTES).min(bytes.len());
                let found = self.scan_for(&bytes[i + 1..window], b'>');
                if let Some(close) = found {
                    let inner = &text[i + 1..i + 1 + close];
                    if !inner.contains(' ') {
                        if let Some(url) = safe_link(inner) {
                            flush(&mut plain, &mut out);
                            out.push(Inline::Link {
                                label: vec![Inline::Text(url.clone())],
                                url,
                            });
                            i += close + 2;
                            continue;
                        }
                    }
                }
            }
            if (c == b'h' || c == b'H') && self.in_link == 0 && bare_link_starts(text, i) {
                // A bare address is a link, as GitHub makes it one, through
                // the same rule as a typed link; its words are the address.
                let (typed, len) = self.bare_link(&text[i..]);
                match typed.and_then(|typed| Some((typed, safe_link(typed)?))) {
                    Some((typed, url)) => {
                        flush(&mut plain, &mut out);
                        out.push(Inline::Link {
                            label: vec![Inline::Text(typed.to_owned())],
                            url,
                        });
                    }
                    None => plain.push_str(&text[i..i + len]),
                }
                i += len;
                continue;
            }
            if (c == b'*' || c == b'_') && depth < MAX_DEPTH {
                let run = bytes[i..].iter().take_while(|&&b| b == c).count();
                let left_ok = i == 0 || c == b'*' || !bytes[i - 1].is_ascii_alphanumeric();
                let next_ok = bytes.get(i + run).is_some_and(|b| !b.is_ascii_whitespace());
                if left_ok && next_ok && run <= 3 {
                    let want = if run >= 2 { 2 } else { 1 };
                    if let Some(end) = self.find_closer(text, i + want, c, want) {
                        flush(&mut plain, &mut out);
                        let inner = self.inlines(&text[i + want..end], depth + 1);
                        out.push(if want == 2 {
                            Inline::Strong(inner)
                        } else {
                            Inline::Emphasis(inner)
                        });
                        i = end + want;
                        continue;
                    }
                }
                plain.push_str(&text[i..i + run]);
                i += run;
                continue;
            }
            if matches!(c, b'#' | b'!' | b'@') && self.in_link == 0 {
                let found = self
                    .place
                    .and_then(|place| place.reference(&plain, &text[i..]))
                    .and_then(|found| Some((safe_link(&found.url)?, found)));
                if let Some((url, found)) = found {
                    let mut words = plain.split_off(plain.len() - found.before);
                    words.push_str(&text[i..i + found.shown]);
                    flush(&mut plain, &mut out);
                    out.push(Inline::Link {
                        label: vec![Inline::Text(words)],
                        url,
                    });
                    i += found.len;
                    continue;
                }
            }
            let ch = text[i..].chars().next().unwrap_or(' ');
            plain.push(ch);
            i += ch.len_utf8();
        }
        flush(&mut plain, &mut out);
        out
    }

    /// A bare address at the start of `text` (it starts with `http://` or
    /// `https://`): up to whitespace or `<`, without the punctuation that
    /// ends a sentence or closes a bracket it did not open, as GitHub
    /// reads it. `None` past `MAX_LINK_BYTES`; either way, how many bytes
    /// were read. The bytes looked at are charged to the scan budget.
    fn bare_link<'t>(&mut self, text: &'t str) -> (Option<&'t str>, usize) {
        let window = text.len().min(MAX_LINK_BYTES + 1);
        let run = text.as_bytes()[..window]
            .iter()
            .position(|b| b.is_ascii_whitespace() || *b == b'<')
            .unwrap_or(window);
        // Never cut a character in half.
        let run = (0..=run)
            .rev()
            .find(|&n| text.is_char_boundary(n))
            .unwrap_or(0);
        if !self.spend(run) || run > MAX_LINK_BYTES {
            return (None, run);
        }
        let mut typed = &text[..run];
        while let Some(last) = typed.chars().last() {
            let opened = |open: char| typed.matches(open).count();
            let trim = match last {
                '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' | '"' => true,
                ')' => opened('(') < opened(')'),
                ']' => opened('[') < opened(']'),
                _ => false,
            };
            if !trim {
                break;
            }
            typed = &typed[..typed.len() - last.len_utf8()];
        }
        (Some(typed), typed.len())
    }

    /// `<img ...>` at the start of `text`: its alt text, its `src` with
    /// its `width` and `height` when it has one, and the tag's length. The
    /// tag is looked for no further than `MAX_HTML_TAG_BYTES`.
    #[allow(clippy::type_complexity)]
    fn html_image(
        &mut self,
        text: &str,
    ) -> Option<(String, Option<(String, Option<u32>, Option<u32>)>, usize)> {
        let head = text.get(..4)?;
        let after = text.as_bytes().get(4).copied()?;
        if !head.eq_ignore_ascii_case("<img") || !(after.is_ascii_whitespace() || after == b'/') {
            return None;
        }
        let window = text.len().min(MAX_HTML_TAG_BYTES);
        let close = self.scan_for(&text.as_bytes()[..window], b'>')?;
        let attributes = &text[4..close];
        let src = html_address(attributes, "src");
        let src = (!src.is_empty()).then(|| {
            (
                src,
                media::side(&html_attribute(attributes, "width")),
                media::side(&html_attribute(attributes, "height")),
            )
        });
        Some((html_attribute(attributes, "alt"), src, close + 1))
    }

    /// A typed link's address: whole as typed, or read against the place.
    fn link(&self, raw: &str) -> Option<String> {
        safe_link(raw).or_else(|| {
            let place = self.place?;
            let upload = place.upload(raw).map(|placed| placed.url);
            safe_link(&upload.or_else(|| place.link(raw))?)
        })
    }

    /// A checked media address for `raw`, while fewer than
    /// [`media::MAX_MEDIA_PER_BODY`] are kept.
    fn media_ref(
        &mut self,
        raw: &str,
        alt: &str,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Option<MediaRef> {
        if self.media >= media::MAX_MEDIA_PER_BODY {
            return None;
        }
        let placed = self.place.and_then(|place| place.upload(raw));
        let url = placed.as_ref().map_or(raw, |placed| &placed.url);
        let mut found = media::media_ref(url, alt.to_owned(), width, height)?;
        found.upload = placed.and_then(|placed| placed.upload);
        self.media += 1;
        Some(found)
    }

    /// A paragraph, or the media blocks it is: when it holds only images
    /// (and the spaces and breaks between them), or only links to GitHub
    /// attachments, each becomes a block of its own in order. An image
    /// whose address was refused stays a paragraph of its words.
    fn media_blocks(&mut self, inlines: Vec<Inline>) -> Vec<Block> {
        let items: Vec<&Inline> = inlines
            .iter()
            .filter(|inline| match inline {
                Inline::Break => false,
                Inline::Text(text) => !text.trim().is_empty(),
                _ => true,
            })
            .collect();
        let attachment = |inline: &Inline| match inline {
            Inline::Link { label, url } => {
                matches!(
                    media::classify(url),
                    media::MediaOrigin::GithubAttachment { .. }
                ) && label.iter().all(|l| !matches!(l, Inline::Image { .. }))
            }
            _ => false,
        };
        let media_only = !items.is_empty()
            && items
                .iter()
                .all(|inline| matches!(inline, Inline::Image { .. }) || attachment(inline));
        if !media_only {
            return vec![Block::Paragraph(inlines)];
        }
        // What is not media stays together, in order, as one paragraph
        // between the media blocks: at most one more block per media item.
        let mut out: Vec<Block> = Vec::new();
        let mut rest: Vec<Inline> = Vec::new();
        let flush = |rest: &mut Vec<Inline>, out: &mut Vec<Block>| {
            while matches!(rest.last(), Some(Inline::Break | Inline::Text(_))) {
                rest.pop();
            }
            if !rest.is_empty() {
                out.push(Block::Paragraph(std::mem::take(rest)));
            }
        };
        for inline in inlines {
            let media = match inline {
                Inline::Image {
                    src: Some(media), ..
                } => Some((media, MediaKind::Image)),
                Inline::Link { label, url } => {
                    let words = plain_inlines(&label);
                    let alt = if words == url { String::new() } else { words };
                    match self.media_ref(&url, &alt, None, None) {
                        Some(media) => Some((media, MediaKind::Attachment)),
                        None => {
                            rest.push(Inline::Link { label, url });
                            None
                        }
                    }
                }
                Inline::Break | Inline::Text(_) if rest.is_empty() => None,
                other => {
                    rest.push(other);
                    None
                }
            };
            if let Some((media, kind)) = media {
                flush(&mut rest, &mut out);
                // Joined to a media block of this same paragraph, not to
                // words between them or to the body's paragraph before.
                let joined = matches!(out.last(), Some(Block::Media { .. }));
                out.push(Block::Media {
                    media,
                    kind,
                    joined,
                });
            }
        }
        flush(&mut rest, &mut out);
        out
    }

    /// A `<video>` on a line of its own (its `</video>` on the same line or
    /// the next): the address it plays, and how many lines it took.
    fn video_line(&mut self, lines: &[&str], at: usize) -> Option<(MediaRef, usize)> {
        let line = lines[at].trim();
        let head = line.get(..6)?;
        let after = line.as_bytes().get(6).copied()?;
        if !head.eq_ignore_ascii_case("<video") || !(after.is_ascii_whitespace() || after == b'/') {
            return None;
        }
        let window = line.len().min(MAX_HTML_TAG_BYTES);
        let close = self.scan_for(&line.as_bytes()[..window], b'>')?;
        let rest = line[close + 1..].trim();
        let closes = |text: &str| text.len() == 8 && text.eq_ignore_ascii_case("</video>");
        let used = if rest.is_empty() {
            match lines.get(at + 1).map(|next| next.trim()) {
                Some(next) if closes(next) => 2,
                _ => 1,
            }
        } else if closes(rest) {
            1
        } else {
            return None;
        };
        let attributes = &line[6..close];
        let media = self.media_ref(
            &html_address(attributes, "src"),
            &html_attribute(attributes, "title"),
            media::side(&html_attribute(attributes, "width")),
            media::side(&html_attribute(attributes, "height")),
        )?;
        Some((media, used))
    }

    /// A tag of one of [`HTML_ELEMENTS`] at the start of `text`: `<name`,
    /// `</name`, then whitespace, `/` or `>`, the `>` looked for no further
    /// than `MAX_HTML_TAG_BYTES`.
    fn html_tag(&mut self, text: &str) -> Option<HtmlTag> {
        let bytes = text.as_bytes();
        let closing = bytes.get(1) == Some(&b'/');
        let from = if closing { 2 } else { 1 };
        let len = bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        if len == 0 || !bytes[from].is_ascii_alphabetic() {
            return None;
        }
        let after = *bytes.get(from + len)?;
        if !(after.is_ascii_whitespace() || after == b'/' || after == b'>') {
            return None;
        }
        let typed = text[from..from + len].to_ascii_lowercase();
        let name = *HTML_ELEMENTS.iter().find(|name| **name == typed)?;
        let window = text.len().min(MAX_HTML_TAG_BYTES);
        let close = self.scan_for(&bytes[..window], b'>')?;
        let attributes = &text[from + len..close];
        Some(HtmlTag {
            name,
            closing,
            href: (name == "a" && !closing)
                .then(|| html_attribute(attributes, "href"))
                .filter(|href| !href.is_empty()),
            len: close + 1,
        })
    }

    /// An opened element whose meaning this subset has, read up to its
    /// closing tag later in `text` (from `from`): bold, emphasis, code (a
    /// `<kbd>` too), a link through [`safe_link`], or a super- or subscript
    /// ([`marked`]). `None` for any other
    /// element, or when it is never closed: then only its tags go.
    fn html_element(
        &mut self,
        text: &str,
        from: usize,
        tag: &HtmlTag,
        depth: usize,
    ) -> Option<(Vec<Inline>, usize)> {
        if !matches!(
            tag.name,
            "b" | "strong" | "i" | "em" | "code" | "kbd" | "tt" | "samp" | "a" | "sup" | "sub"
        ) {
            return None;
        }
        let (end, after) = self.closing_tag(text, from, tag.name)?;
        let label = tag.name == "a";
        self.in_link += usize::from(label);
        let inner = self.inlines(&text[from..end], depth + 1);
        self.in_link -= usize::from(label);
        let read = match tag.name {
            "b" | "strong" => vec![Inline::Strong(inner)],
            "i" | "em" => vec![Inline::Emphasis(inner)],
            "sup" => marked('^', inner, attached(text, from - tag.len)),
            "sub" => marked('_', inner, attached(text, from - tag.len)),
            "a" => match tag.href.as_deref().and_then(|href| self.link(href)) {
                // A link never holds a link: the inner one wins.
                Some(url) if !holds_link(&inner) && !inner.is_empty() => {
                    vec![Inline::Link { label: inner, url }]
                }
                _ => inner,
            },
            _ => {
                let code = plain_inlines(&inner);
                if code.is_empty() {
                    Vec::new()
                } else {
                    vec![Inline::Code(code)]
                }
            }
        };
        Some((read, after))
    }

    /// The first `</name>` in `text` after `from`, any case, spaces allowed
    /// before its `>`: where it starts and where it ends. The bytes looked
    /// at are charged to the scan budget.
    fn closing_tag(&mut self, text: &str, from: usize, name: &str) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        let mut j = from;
        while j < bytes.len() {
            let at = j + self.scan_for(&bytes[j..], b'<')?;
            let rest = &text[at..];
            let named = rest.len() >= 2 + name.len()
                && rest.as_bytes()[1] == b'/'
                && rest[2..2 + name.len()].eq_ignore_ascii_case(name);
            if named {
                let tail = &rest[2 + name.len()..];
                let spaces = tail.len() - tail.trim_start_matches([' ', '\t']).len();
                if tail.as_bytes().get(spaces) == Some(&b'>') {
                    return Some((at, at + 2 + name.len() + spaces + 1));
                }
            }
            j = at + 1;
        }
        None
    }

    /// Look for `byte` in `hay`: the bytes looked at are charged to the
    /// scan budget whether or not it is there, and no further than the
    /// budget reaches (P7).
    fn scan_for(&mut self, hay: &[u8], byte: u8) -> Option<usize> {
        let hay = &hay[..hay.len().min(*self.budget)];
        let found = hay.iter().position(|&b| b == byte);
        let looked = found.map_or(hay.len(), |at| at + 1);
        #[cfg(test)]
        SCANNED.with(|n| n.set(n.get() + looked));
        *self.budget -= looked;
        found
    }

    /// Take from the scan budget; false when it is spent.
    fn spend(&mut self, bytes: usize) -> bool {
        if *self.budget < bytes {
            *self.budget = 0;
            return false;
        }
        *self.budget -= bytes;
        true
    }

    /// The start of a run of exactly `len` `byte`s after `from`.
    fn find_run(&mut self, text: &str, from: usize, byte: u8, len: usize) -> Option<usize> {
        let bytes = text.as_bytes();
        let mut j = from;
        while j < bytes.len() {
            if !self.spend(1) {
                return None;
            }
            if bytes[j] == byte {
                let run = bytes[j..].iter().take_while(|&&b| b == byte).count();
                if run == len {
                    return Some(j);
                }
                j += run;
            } else {
                j += 1;
            }
        }
        None
    }

    /// A closing `*`/`_` run of `len` that follows a non-space.
    fn find_closer(&mut self, text: &str, from: usize, byte: u8, len: usize) -> Option<usize> {
        let bytes = text.as_bytes();
        let mut j = from;
        while j < bytes.len() {
            if !self.spend(1) {
                return None;
            }
            if bytes[j] == b'`' {
                // Code spans hide delimiters.
                let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                match self.find_run(text, j + run, b'`', run) {
                    Some(end) => j = end + run,
                    None => j += run,
                }
                continue;
            }
            if bytes[j] == byte {
                let run = bytes[j..].iter().take_while(|&&b| b == byte).count();
                let before_ok = j > from && !bytes[j - 1].is_ascii_whitespace();
                let after_ok = byte == b'*'
                    || bytes
                        .get(j + run)
                        .is_none_or(|b| !b.is_ascii_alphanumeric());
                if run >= len && before_ok && after_ok {
                    return Some(j + run - len);
                }
                j += run;
            } else {
                j += 1;
            }
        }
        None
    }

    /// `[label](url "title")` starting at `open`: label, url and the end.
    fn link_parts<'t>(&mut self, text: &'t str, open: usize) -> Option<(&'t str, &'t str, usize)> {
        let bytes = text.as_bytes();
        let mut depth = 0usize;
        let mut j = open;
        let mut close = None;
        while j < bytes.len() {
            if !self.spend(1) {
                return None;
            }
            match bytes[j] {
                b'\\' => j += 1,
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(j);
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let close = close?;
        if bytes.get(close + 1) != Some(&b'(') {
            return None;
        }
        let rest = &text[close + 2..];
        // A link target is short: look no further than a link can be.
        let window = rest.len().min(MAX_LINK_BYTES + 256);
        let end = self.scan_for(&rest.as_bytes()[..window], b')')?;
        let target = rest[..end].trim();
        let url = target.split_whitespace().next().unwrap_or("");
        Some((&text[open + 1..close], url, close + 2 + end + 1))
    }
}

/// Whether any of these inlines is, or holds, a link.
fn holds_link(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Link { .. } => true,
        Inline::Emphasis(inner) | Inline::Strong(inner) => holds_link(inner),
        _ => false,
    })
}

/// The words for an alert's marker line (`[!NOTE]`, `[!TIP]`,
/// `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`, any case, alone on it).
fn alert_label(line: &str) -> Option<&'static str> {
    let kind = line.trim().strip_prefix("[!")?.strip_suffix(']')?;
    use crate::reader::copy;
    Some(match kind.to_ascii_uppercase().as_str() {
        "NOTE" => copy::ALERT_NOTE,
        "TIP" => copy::ALERT_TIP,
        "IMPORTANT" => copy::ALERT_IMPORTANT,
        "WARNING" => copy::ALERT_WARNING,
        "CAUTION" => copy::ALERT_CAUTION,
        _ => return None,
    })
}

/// Whether a tag at `at` in `text` is attached to a base: right after a
/// letter, a digit, a closing bracket or a closing mark (`)`, `]`, `}`,
/// `*`, `_`, a backtick). At the start of the text, after whitespace,
/// opening or other punctuation, or another tag's `>`, it is not.
fn attached(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || matches!(c, ')' | ']' | '}' | '*' | '_' | '`'))
}

/// Small print: two or more words of at least two letters ("Generated by
/// a bot"), as `<sub>` and `<sup>` are used for footers and captions.
fn small_print(words: &str) -> bool {
    words
        .split_whitespace()
        .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        .nth(1)
        .is_some()
}

/// Whether a superscript's words are one footnote mark, or the same one
/// repeated (`*`, `††`).
fn footnote_mark(words: &str) -> bool {
    let mut chars = words.chars();
    chars.next().is_some_and(|first| {
        matches!(first, '*' | '\u{2020}' | '\u{2021}' | '\u{a7}' | '\u{b6}')
            && chars.all(|c| c == first)
    })
}

/// A superscript as `^x` and a subscript as `_x`, so an exponent never
/// reads as another digit of its base (`2^10`, `H_2O`); anything more than
/// one run of letters or digits or one character is grouped (`2^(n+1)`,
/// `x_(total cost)`). A footnote mark (`*`, `†`, `‡`, `§`, `¶`, or one of
/// them repeated) is raised already and reads attached with no caret
/// (`rows*`). Small print not attached to a base reads as its words, its
/// own marks kept ("Measured on 2^10 rows"). Nothing for an empty one.
fn marked(mark: char, mut inner: Vec<Inline>, attached: bool) -> Vec<Inline> {
    if let Some(Inline::Text(first)) = inner.first_mut() {
        *first = first.trim_start().to_owned();
    }
    if let Some(Inline::Text(last)) = inner.last_mut() {
        *last = last.trim_end().to_owned();
    }
    inner.retain(|inline| !matches!(inline, Inline::Text(words) if words.is_empty()));
    let words = plain_inlines(&inner);
    if words.is_empty() {
        return Vec::new();
    }
    if !attached && small_print(&words) {
        return inner;
    }
    if mark == '^' && footnote_mark(&words) {
        return inner;
    }
    if words.chars().count() == 1 || words.chars().all(char::is_alphanumeric) {
        inner.insert(0, Inline::Text(mark.to_string()));
    } else {
        inner.insert(0, Inline::Text(format!("{mark}(")));
        inner.push(Inline::Text(")".to_owned()));
    }
    inner
}

/// A task box as text: its glyph and a space.
pub fn task_mark(done: bool) -> String {
    format!("{} ", if done { TASK_DONE } else { TASK_OPEN })
}

/// Whether a list item is a task, and if so whether it is done: its first
/// paragraph opens with [`Inline::Task`].
pub fn task(item: &[Block]) -> Option<bool> {
    match item.first() {
        Some(Block::Paragraph(inlines)) => match inlines.first() {
            Some(Inline::Task { done }) => Some(*done),
            _ => None,
        },
        _ => None,
    }
}

/// A task item without its box, for a list that draws the box in the
/// bullet's place; any other item as it is. A paragraph that held only the
/// box is left out.
pub fn without_task(item: &[Block]) -> std::borrow::Cow<'_, [Block]> {
    if task(item).is_none() {
        return std::borrow::Cow::Borrowed(item);
    }
    let mut owned = item.to_vec();
    if let Some(Block::Paragraph(inlines)) = owned.first_mut() {
        inlines.remove(0);
        if inlines.is_empty() {
            owned.remove(0);
        }
    }
    std::borrow::Cow::Owned(owned)
}

/// A task list item's box opening an item's first line (`[ ]`, `[x]` or
/// `[X]`, then a space or nothing): its glyph and the rest of the line.
fn task_box(line: &str) -> Option<(char, &str)> {
    let glyph = match line.get(..3)? {
        "[ ]" => TASK_OPEN,
        "[x]" | "[X]" => TASK_DONE,
        _ => return None,
    };
    let rest = &line[3..];
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    Some((glyph, rest.trim_start_matches([' ', '\t'])))
}

/// A line shaped like a reference definition, valid or not: up to three
/// spaces, then `[label]:`.
fn reference_shaped(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let Some(label) = trimmed.strip_prefix('[') else {
        return false;
    };
    label
        .find(']')
        .is_some_and(|end| end > 0 && label[end + 1..].starts_with(':'))
}

/// Whether a bare address starts at `at`: `http://` or `https://`, any
/// case, at the start of the text or after a space or one of `(*_~"'[`.
fn bare_link_starts(text: &str, at: usize) -> bool {
    let rest = &text.as_bytes()[at..];
    let scheme = |s: &[u8]| rest.len() >= s.len() && rest[..s.len()].eq_ignore_ascii_case(s);
    let after = at
        .checked_sub(1)
        .map(|before| text.as_bytes()[before])
        .is_none_or(|b| b.is_ascii_whitespace() || b"(*_~\"'[".contains(&b));
    after && (scheme(b"https://") || scheme(b"http://"))
}

/// An HTML comment opening a line (up to three spaces in): what follows
/// its `<!--`.
fn comment_opener(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    trimmed.strip_prefix("<!--")
}

/// A table row's cells as typed: without the outer pipes, split at each
/// pipe not escaped with a backslash, trimmed. Lazy, so a row of a million
/// pipes costs only the cells taken.
fn row_cells(line: &str) -> impl Iterator<Item = &str> {
    let mut row = line.trim();
    row = row.strip_prefix('|').unwrap_or(row);
    if row.ends_with('|') && !row.ends_with("\\|") {
        row = &row[..row.len() - 1];
    }
    let bytes = row.as_bytes();
    let mut start = 0;
    let mut at = 0;
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 2,
                b'|' => {
                    let cell = &row[start..at];
                    at += 1;
                    start = at;
                    return Some(cell.trim());
                }
                _ => at += 1,
            }
        }
        done = true;
        Some(row[start.min(row.len())..].trim())
    })
}

/// A table starting at line `at`: a row holding a pipe, then a delimiter
/// row (`---`, `:--`, `--:`, `:-:` cells, with a pipe) with as many cells.
/// Its columns' alignments.
fn table_at(lines: &[&str], at: usize) -> Option<Vec<Align>> {
    let head = lines.get(at)?;
    let delimiter = lines.get(at + 1)?;
    let indented = |line: &str| line.len() - line.trim_start_matches(' ').len() > 3;
    if !head.contains('|') || !delimiter.contains('|') || indented(head) || indented(delimiter) {
        return None;
    }
    let mut align = Vec::new();
    for cell in row_cells(delimiter) {
        let left = cell.starts_with(':');
        let right = cell.ends_with(':') && cell.len() > 1;
        let dashes = cell.trim_start_matches(':').trim_end_matches(':');
        if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
            return None;
        }
        align.push(match (left, right) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::Default,
        });
    }
    // The header has as many cells, counted no further than one more.
    let head_cells = row_cells(head).take(align.len() + 1).count();
    (head_cells == align.len()).then_some(align)
}

/// A `<details>` tag opening a line (up to three spaces in): what follows
/// its `>` on the line.
fn details_opener(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 || trimmed.len() < 8 {
        return None;
    }
    if !trimmed.is_char_boundary(8) || !trimmed[..8].eq_ignore_ascii_case("<details") {
        return None;
    }
    let after = trimmed.as_bytes().get(8).copied()?;
    if !(after == b'>' || after.is_ascii_whitespace()) {
        return None;
    }
    let window = trimmed.len().min(MAX_HTML_TAG_BYTES);
    let close = trimmed.as_bytes()[..window]
        .iter()
        .position(|b| *b == b'>')?;
    Some(&trimmed[close + 1..])
}

/// A line that starts a block of its own, ending a paragraph.
fn starts_block(line: &str) -> bool {
    fence(line).is_some()
        || details_opener(line).is_some()
        || comment_opener(line).is_some()
        || heading(line).is_some()
        || quote(line).is_some()
        || rule(line)
        // Only a bullet or `1.` interrupts a paragraph, so "in 2024\n7. July"
        // stays one paragraph (CommonMark; review nit).
        || list_marker(line)
            .is_some_and(|(start, column)| column < line.len() && matches!(start, None | Some(1)))
}

/// [`html_attribute`], for the media module's reading of rendered HTML.
pub(crate) fn html_attribute_of(attributes: &str, name: &str) -> String {
    html_attribute(attributes, name)
}

/// The attribute `name` (lowercase) of an HTML tag's attribute text,
/// quoted or bare; empty when there is none.
fn html_attribute(attributes: &str, name: &str) -> String {
    attribute(attributes, name, false)
}

/// An address attribute: as [`html_attribute`], but an unquoted value runs
/// to whitespace, a `/` included, as HTML reads it.
fn html_address(attributes: &str, name: &str) -> String {
    attribute(attributes, name, true)
}

fn attribute(attributes: &str, name: &str, address: bool) -> String {
    let lower = attributes.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        from = at + name.len();
        let starts_word = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = attributes[at + name.len()..].trim_start();
        let Some(value) = rest.strip_prefix('=').filter(|_| starts_word) else {
            continue;
        };
        let value = value.trim_start();
        return match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..]
                .split(quote)
                .next()
                .unwrap_or_default()
                .to_owned(),
            _ => value
                .split(|c: char| c.is_whitespace() || (c == '/' && !address))
                .next()
                .unwrap_or_default()
                .to_owned(),
        };
    }
    String::new()
}

fn flush(plain: &mut String, out: &mut Vec<Inline>) {
    if !plain.is_empty() {
        out.push(Inline::Text(std::mem::take(plain)));
    }
}

fn plain_inlines(inlines: &[Inline]) -> String {
    let mut out = String::new();
    inline_text(inlines, &mut out);
    out
}

fn inline_text(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text) | Inline::Code(text) => out.push_str(text),
            Inline::Emphasis(inner) | Inline::Strong(inner) => inline_text(inner, out),
            Inline::Link { label, .. } => inline_text(label, out),
            Inline::Image { alt, .. } => out.push_str(&crate::reader::copy::image_not_loaded(alt)),
            Inline::Break => out.push('\n'),
            Inline::Task { done } => out.push_str(&task_mark(*done)),
        }
    }
}

fn block_text(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph(inlines) | Block::Heading(inlines) => inline_text(inlines, out),
        Block::Quote(blocks) => out.push_str(&plain_text(blocks)),
        Block::List { items, .. } => {
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push('\n');
                }
                out.push_str(&plain_text(item));
            }
        }
        Block::Code(text) => out.push_str(text),
        Block::Suggestion { text, .. } => {
            out.push_str(crate::reader::copy::SUGGESTED_CHANGE);
            if text.is_empty() {
                out.push_str(": ");
                out.push_str(crate::reader::copy::REMOVE_THESE_LINES);
            }
        }
        Block::Rule => {}
        Block::Media { media, kind, .. } => inline_text(&media_inlines(media, *kind), out),
        Block::Details { summary, blocks } => {
            inline_text(summary, out);
            if !blocks.is_empty() {
                out.push('\n');
                out.push_str(&plain_text(blocks));
            }
        }
        Block::Table {
            header,
            rows,
            more_rows,
            more_columns,
            ..
        } => {
            for (n, row) in std::iter::once(header).chain(rows).enumerate() {
                if n > 0 {
                    out.push('\n');
                }
                let cells: Vec<String> = row.iter().map(|cell| plain_inlines(cell)).collect();
                out.push_str(&cells.join(" | "));
            }
            if let Some(more) = crate::reader::copy::table_more(*more_rows, *more_columns) {
                out.push('\n');
                out.push_str(&more);
            }
        }
    }
}

/// A card's links, for the keyboard: at most this many are listed.
pub const MAX_CARD_LINKS: usize = 20;

/// One link a comment holds: its words and its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRef {
    pub label: String,
    pub url: String,
}

/// The links in these comments, in reading order, each address once, at
/// most `MAX_CARD_LINKS` (R56-R58: links reachable without a mouse).
pub fn links<'a>(comments: impl IntoIterator<Item = &'a [Block]>) -> Vec<LinkRef> {
    fn inlines(items: &[Inline], out: &mut Vec<LinkRef>) {
        for item in items {
            if out.len() >= MAX_CARD_LINKS {
                return;
            }
            match item {
                Inline::Link { label, url } => {
                    if !out.iter().any(|link| &link.url == url) {
                        let mut words = String::new();
                        inline_text(label, &mut words);
                        out.push(LinkRef {
                            label: words,
                            url: url.clone(),
                        });
                    }
                }
                Inline::Emphasis(inner) | Inline::Strong(inner) => inlines(inner, out),
                _ => {}
            }
        }
    }
    fn blocks(items: &[Block], out: &mut Vec<LinkRef>) {
        for block in items {
            match block {
                Block::Paragraph(items) | Block::Heading(items) => inlines(items, out),
                Block::Quote(inner) => blocks(inner, out),
                Block::List { items, .. } => {
                    for item in items {
                        blocks(item, out);
                    }
                }
                Block::Details {
                    summary,
                    blocks: held,
                } => {
                    inlines(summary, out);
                    blocks(held, out);
                }
                Block::Table { header, rows, .. } => {
                    for cell in std::iter::once(header).chain(rows).flatten() {
                        inlines(cell, out);
                    }
                }
                Block::Media { media, kind, .. } => inlines(&media_inlines(media, *kind), out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for comment in comments {
        blocks(comment, &mut out);
    }
    out
}

/// The host a link really goes to, when its words read as an address on
/// another host (`[https://github.com/x](https://evil.example)`): drawn
/// after the words so the target is seen before it opens (P9, R32).
pub fn disguised_host(label: &str, url: &str) -> Option<String> {
    let target = host_part(url.split_once("://")?.1);
    let label = label.trim();
    let named = match label.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            host_part(rest)
        }
        Some(_) => return None,
        None => {
            if label.contains(char::is_whitespace) || !label.is_ascii() {
                return None;
            }
            let host = host_part(label);
            let tld = host.rsplit('.').next().unwrap_or("");
            if !host.contains('.') || tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic())
            {
                return None;
            }
            host
        }
    };
    (named != target).then_some(target)
}

/// An authority's host, lowercased, without port or a leading `www.`.
fn host_part(rest: &str) -> String {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    host.strip_prefix("www.").map(str::to_owned).unwrap_or(host)
}

/// A link as the card's Links menu names it: its words and its host, or
/// the address alone when the words are the address.
pub fn link_label(link: &LinkRef) -> String {
    let host = link
        .url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest))
        .unwrap_or(&link.url);
    if link.label.trim().is_empty() || link.label == link.url {
        link.url.clone()
    } else {
        format!("{} \u{b7} {host}", link.label.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P9: words that read as one address over a link to another show
    /// where it really goes; ordinary words and honest addresses do not.
    #[test]
    fn a_link_whose_words_name_another_host_shows_its_host() {
        assert_eq!(
            disguised_host("https://github.com/org/repo", "https://evil.example/x"),
            Some("evil.example".into())
        );
        assert_eq!(
            disguised_host("github.com/org/repo", "https://evil.example"),
            Some("evil.example".into())
        );
        assert_eq!(
            disguised_host("www.GitHub.com/a", "https://github.com/b"),
            None
        );
        assert_eq!(
            disguised_host("https://github.com/a", "https://github.com/b"),
            None
        );
        assert_eq!(disguised_host("the design note", "https://x.example"), None);
        assert_eq!(disguised_host("v1.2 notes", "https://x.example"), None);
    }

    #[test]
    fn a_cards_links_are_listed_once_in_order_and_bounded() {
        let root = parse(
            "See [the doc](https://docs.example/a) and <https://x.example/b>, **[again](https://docs.example/a)**.",
            false,
        );
        let reply = parse(
            "> [quoted](https://q.example/c?x=1)\n\n- [item](https://l.example/d)",
            false,
        );
        let found = links([root.as_slice(), reply.as_slice()]);
        let urls: Vec<&str> = found.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://docs.example/a",
                "https://x.example/b",
                "https://q.example/c?x=1",
                "https://l.example/d"
            ]
        );
        assert_eq!(link_label(&found[0]), "the doc \u{b7} docs.example");
        assert_eq!(link_label(&found[1]), "https://x.example/b");
        assert_eq!(link_label(&found[2]), "quoted \u{b7} q.example");
        let many: String = (0..40)
            .map(|n| format!("[l{n}](https://m.example/{n}) "))
            .collect();
        let many = parse(&many, false);
        assert_eq!(links([many.as_slice()]).len(), MAX_CARD_LINKS);
    }

    fn text(s: &str) -> Inline {
        Inline::Text(s.into())
    }

    #[test]
    fn paragraphs_keep_their_line_breaks_and_split_on_blank_lines() {
        assert_eq!(
            parse("one\ntwo\n\nthree", false),
            vec![
                Block::Paragraph(vec![text("one"), Inline::Break, text("two")]),
                Block::Paragraph(vec![text("three")]),
            ]
        );
    }

    /// Review nits: only an unescaped backslash before a line break is a
    /// hard break; the last line keeps its backslash; a rule takes at most
    /// three spaces of indent; only `1.` starts an ordered list inside a
    /// paragraph.
    #[test]
    fn line_end_backslashes_rules_and_interrupting_numbers() {
        // `C:\dir\\` (an escaped backslash), then a path on the last line.
        let paths = plain_text(&parse("C:\\dir\\\\\nnext\nC:\\dir\\", false));
        assert_eq!(paths, "C:\\dir\\\nnext\nC:\\dir\\");
        // One unescaped backslash before a break is the break itself.
        let hard = plain_text(&parse("hard\\\nbreak", false));
        assert_eq!(hard, "hard\nbreak");
        assert!(!matches!(parse("    ---", false)[0], Block::Rule));
        assert_eq!(
            parse("in 2024\n7. July", false).len(),
            1,
            "7. does not interrupt"
        );
        assert_eq!(parse("steps:\n1. one", false).len(), 2, "1. does");
    }

    /// Review nit: a link never holds a link. The inner one wins and the
    /// outer brackets read as text, so no two click ranges overlap; the
    /// outer address is then a bare one, a link of its own beside it, as
    /// on GitHub.
    #[test]
    fn a_link_inside_a_link_leaves_the_outer_as_text() {
        assert_eq!(
            parse("[a [b](https://one.example)](https://two.example)", false),
            vec![Block::Paragraph(vec![
                text("[a "),
                Inline::Link {
                    label: vec![text("b")],
                    url: "https://one.example".into(),
                },
                text("]("),
                Inline::Link {
                    label: vec![text("https://two.example")],
                    url: "https://two.example".into(),
                },
                text(")"),
            ])]
        );
    }

    #[test]
    fn emphasis_strong_and_code_spans() {
        assert_eq!(
            parse("a **b** _c_ `d *e*` f", false),
            vec![Block::Paragraph(vec![
                text("a "),
                Inline::Strong(vec![text("b")]),
                text(" "),
                Inline::Emphasis(vec![text("c")]),
                text(" "),
                Inline::Code("d *e*".into()),
                text(" f"),
            ])]
        );
        // Intraword underscores and unmatched stars stay literal.
        assert_eq!(
            parse("snake_case_name and 2 * 3", false),
            vec![Block::Paragraph(vec![text("snake_case_name and 2 * 3")])]
        );
    }

    #[test]
    fn only_explicit_http_links_become_links() {
        let blocks = parse(
            "[docs](https://example.com/a?b#c) [x](javascript:alert(1)) [f](file:///etc/passwd) \
             <https://e.org> [rel](/local) https://bare.example",
            false,
        );
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("{blocks:?}")
        };
        let links: Vec<&str> = inlines
            .iter()
            .filter_map(|i| match i {
                Inline::Link { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            links,
            [
                "https://example.com/a?b#c",
                "https://e.org",
                "https://bare.example"
            ]
        );
        // Refused links keep their words.
        let plain = plain_text(&blocks);
        assert!(
            plain.contains("x") && plain.contains("rel") && plain.contains("https://bare.example")
        );
        assert!(!plain.contains("javascript"));
    }

    /// `<details>`: its summary and what it holds, parsed as Markdown;
    /// closed by default is the front ends' (the block has no state).
    #[test]
    fn details_hold_their_blocks_under_a_summary() {
        let para = |s: &str| Block::Paragraph(vec![text(s)]);
        let details = |summary: Vec<Inline>, blocks: Vec<Block>| Block::Details { summary, blocks };
        // The common shape: tags on lines of their own, Markdown inside.
        assert_eq!(
            parse(
                "Before\n<details>\n<summary>Build log</summary>\n\n- one\n- two\n\n```\nerror: x\n```\n</details>\nAfter",
                false
            ),
            vec![
                para("Before"),
                details(
                    vec![text("Build log")],
                    vec![
                        Block::List {
                            start: None,
                            items: vec![vec![para("one")], vec![para("two")]]
                        },
                        Block::Code("error: x".into())
                    ]
                ),
                para("After")
            ]
        );
        // On one line, `open`, a bold summary over two lines.
        assert_eq!(
            parse(
                "<details open><summary><b>Why</b>\nit fails</summary>Because.</details> tail",
                false
            ),
            vec![
                details(
                    vec![Inline::Strong(vec![text("Why")]), text(" it fails")],
                    vec![para("Because.")]
                ),
                para("tail")
            ]
        );
        // No summary: the word a browser shows. Nested: inside, whole.
        assert_eq!(
            parse(
                "<details>\nouter\n<details><summary>in</summary>\ninner\n</details>\nlast\n</details>",
                false
            ),
            vec![details(
                vec![text("Details")],
                vec![
                    para("outer"),
                    details(vec![text("in")], vec![para("inner")]),
                    para("last")
                ]
            )]
        );
        // A `</details>` inside fenced code does not close it; never
        // closed, it holds the rest of the body.
        assert_eq!(
            parse(
                "<details><summary>S</summary>\n```\n</details>\n```\nmore",
                false
            ),
            vec![details(
                vec![text("S")],
                vec![Block::Code("</details>".into()), para("more")]
            )]
        );
        // Not at the start of a line, or another name: not a block.
        assert_eq!(
            parse("say <details> here\n<detailsx>", false),
            vec![Block::Paragraph(vec![
                text("say  here"),
                Inline::Break,
                text("<detailsx>")
            ])]
        );
        // Plain text and links reach inside: the card's first line and
        // its Links menu.
        let blocks = parse(
            "<details><summary>See [x](https://a.example)</summary>\nhttps://b.example\n</details>",
            false,
        );
        assert_eq!(plain_text(&blocks), "See x\nhttps://b.example");
        let found: Vec<String> = links([blocks.as_slice()])
            .into_iter()
            .map(|l| l.url)
            .collect();
        assert_eq!(found, ["https://a.example", "https://b.example"]);
    }

    /// P7: details openers by the hundred thousand, closed or not, keep
    /// their nesting at the cap and their text.
    #[test]
    fn many_details_cost_bounded_work() {
        for hostile in [
            format!("{}tail", "<details>\n".repeat(100_000)),
            format!("{}tail", "<details>\n</details>\n".repeat(50_000)),
            format!(
                "<details>{}\ntail",
                "<details><details></details>".repeat(30_000)
            ),
        ] {
            let plain = plain_text(&parse(&hostile, false));
            assert!(plain.ends_with("tail"), "{}", &hostile[..12]);
        }
    }

    /// Tables: header, alignment from the delimiter row, cells through the
    /// inline reader; short rows filled, long ones cut to the header.
    #[test]
    fn tables_keep_their_header_alignment_and_cells() {
        let cell = |s: &str| vec![text(s)];
        assert_eq!(
            parse(
                "Before\n| Name | Count | Note |\n|:-----|------:|:----:|\n| `a\\|b` | 3 | **ok** |\n| c | 4 |\nd | 5 | x | extra\n\nAfter",
                false
            ),
            vec![
                Block::Paragraph(vec![text("Before")]),
                Block::Table {
                    align: vec![Align::Left, Align::Right, Align::Center],
                    header: vec![cell("Name"), cell("Count"), cell("Note")],
                    rows: vec![
                        vec![
                            vec![Inline::Code("a|b".into())],
                            cell("3"),
                            vec![Inline::Strong(vec![text("ok")])]
                        ],
                        vec![cell("c"), cell("4"), vec![]],
                        vec![cell("d"), cell("5"), cell("x")],
                    ],
                    more_rows: 0,
                    more_columns: 0,
                },
                Block::Paragraph(vec![text("After")]),
            ]
        );
        // Not a table: no delimiter row, a count that differs, no pipe.
        for typed in [
            "| a | b |\n| c | d |",
            "| a | b |\n|---|",
            "a\n---",
            "| a |\n| -x- |",
        ] {
            assert!(
                !parse(typed, false)
                    .iter()
                    .any(|b| matches!(b, Block::Table { .. })),
                "{typed:?}"
            );
        }
        // Plain text and links reach the cells.
        let blocks = parse(
            "| a | b |\n|---|---|\n| [x](https://a.example) | y |",
            false,
        );
        assert_eq!(plain_text(&blocks), "a | b\nx | y");
        let found: Vec<String> = links([blocks.as_slice()])
            .into_iter()
            .map(|l| l.url)
            .collect();
        assert_eq!(found, ["https://a.example"]);
    }

    /// Past MAX_TABLE_ROWS and MAX_TABLE_COLUMNS a table is counted, not
    /// kept, and says how much more it has; a row of a million pipes
    /// costs only the cells kept.
    #[test]
    fn tables_past_their_bounds_say_how_much_more() {
        let columns = MAX_TABLE_COLUMNS + 3;
        let row = |n: usize| {
            format!(
                "|{}",
                (0..columns)
                    .map(|c| format!(" r{n}c{c} |"))
                    .collect::<String>()
            )
        };
        let mut body = format!("{}\n|{}", row(0), " --- |".repeat(columns));
        for n in 1..=MAX_TABLE_ROWS + 7 {
            body.push('\n');
            body.push_str(&row(n));
        }
        let blocks = parse(&body, false);
        let [Block::Table {
            align,
            header,
            rows,
            more_rows,
            more_columns,
        }] = blocks.as_slice()
        else {
            panic!("{blocks:?}");
        };
        assert_eq!(
            (align.len(), header.len()),
            (MAX_TABLE_COLUMNS, MAX_TABLE_COLUMNS)
        );
        assert_eq!(rows.len(), MAX_TABLE_ROWS);
        assert!(rows.iter().all(|r| r.len() == MAX_TABLE_COLUMNS));
        assert_eq!((*more_rows, *more_columns), (7, 3));
        assert!(plain_text(&blocks).ends_with("7 more rows and 3 more columns not shown"));
        assert_eq!(
            crate::reader::copy::table_more(1, 0).as_deref(),
            Some("1 more row not shown")
        );
        assert_eq!(
            crate::reader::copy::table_more(0, 1).as_deref(),
            Some("1 more column not shown")
        );
        assert_eq!(crate::reader::copy::table_more(0, 0), None);
        let wide = format!("| a |\n| - |\n| x {}", "|".repeat(1_000_000));
        let blocks = parse(&wide, false);
        assert!(
            matches!(&blocks[0], Block::Table { rows, .. } if rows[0] == vec![vec![text("x")]])
        );
    }

    /// Alerts: the kind in words, bold, over the body as a quote; a marker
    /// not alone on its line, or of another kind, stays as typed.
    #[test]
    fn alerts_name_their_kind_over_a_quote() {
        let label = |s: &str| Block::Paragraph(vec![Inline::Strong(vec![text(s)])]);
        let para = |s: &str| Block::Paragraph(vec![text(s)]);
        assert_eq!(
            parse("> [!NOTE]\n> Running checks stay here.", false),
            vec![Block::Quote(vec![
                label("Note"),
                para("Running checks stay here.")
            ])]
        );
        assert_eq!(
            parse("> [!warning]  \n> Careful.\n>\n> - one", false),
            vec![Block::Quote(vec![
                label("Warning"),
                para("Careful."),
                Block::List {
                    start: None,
                    items: vec![vec![para("one")]]
                }
            ])]
        );
        for (kind, words) in [
            ("TIP", "Tip"),
            ("IMPORTANT", "Important"),
            ("CAUTION", "Caution"),
        ] {
            assert_eq!(
                parse(&format!("> [!{kind}]\n> x"), false),
                vec![Block::Quote(vec![label(words), para("x")])]
            );
        }
        assert_eq!(
            parse("> [!NOTE] inline\n\n> [!OTHER]\n> y", false),
            vec![
                Block::Quote(vec![para("[!NOTE] inline")]),
                Block::Quote(vec![Block::Paragraph(vec![
                    text("[!OTHER]"),
                    Inline::Break,
                    text("y")
                ])])
            ]
        );
    }

    /// Task list items say whether they are done with a read-only box
    /// before their words, open or done; nothing else that looks like one
    /// does. Their plain text keeps the box, with no bullet.
    #[test]
    fn task_list_items_show_whether_they_are_done() {
        let para = |s: &str| vec![Block::Paragraph(vec![text(s)])];
        let task = |done: bool, rest: Vec<Inline>| {
            let mut inlines = vec![Inline::Task { done }];
            inlines.extend(rest);
            vec![Block::Paragraph(inlines)]
        };
        let body = "- [ ] write tests\n- [x] ship it\n* [X] **done**\n- plain";
        assert_eq!(
            parse(body, false),
            vec![Block::List {
                start: None,
                items: vec![
                    task(false, vec![text("write tests")]),
                    task(true, vec![text("ship it")]),
                    task(true, vec![Inline::Strong(vec![text("done")])]),
                    para("plain"),
                ]
            }]
        );
        assert_eq!(
            plain_text(&parse(body, false)),
            "\u{2610} write tests\n\u{2611} ship it\n\u{2611} done\nplain"
        );
        assert_eq!(
            parse("1. [ ]\n2. [x] two", false),
            vec![Block::List {
                start: Some(1),
                items: vec![task(false, vec![]), task(true, vec![text("two")])]
            }]
        );
        // Not a box: no space after it, another letter, or not in a list.
        assert_eq!(
            parse("- [x](https://a.example) - [y] no\n\n[ ] not a list", false),
            vec![
                Block::List {
                    start: None,
                    items: vec![vec![Block::Paragraph(vec![
                        Inline::Link {
                            label: vec![text("x")],
                            url: "https://a.example".into()
                        },
                        text(" - [y] no")
                    ])]]
                },
                Block::Paragraph(vec![text("[ ] not a list")])
            ]
        );
    }

    /// Bare addresses are links, as on GitHub, through the same safe-link
    /// rule: their words are the address as typed, so the host is the one
    /// shown. Punctuation ending a sentence and a bracket the address did
    /// not open stay outside; an address inside a link's words, in code,
    /// mid-word or refused by the rule stays text.
    #[test]
    fn bare_addresses_become_links_to_the_host_they_show() {
        let bare = |url: &str| Inline::Link {
            label: vec![text(url)],
            url: url.into(),
        };
        let para = |inlines: Vec<Inline>| vec![Block::Paragraph(inlines)];
        assert_eq!(
            parse("See https://docs.example/a?b=1#c.", false),
            para(vec![
                text("See "),
                bare("https://docs.example/a?b=1#c"),
                text(".")
            ])
        );
        assert_eq!(
            parse(
                "(see http://x.example/wiki/A_(b)), and https://y.example/z!",
                false
            ),
            para(vec![
                text("(see "),
                bare("http://x.example/wiki/A_(b)"),
                text("), and "),
                bare("https://y.example/z"),
                text("!")
            ])
        );
        assert_eq!(
            parse("**https://bold.example** [https://in.example/]", false),
            para(vec![
                Inline::Strong(vec![bare("https://bold.example")]),
                text(" ["),
                bare("https://in.example/"),
                text("]")
            ])
        );
        // Inside a link's words, the link wins.
        assert_eq!(
            parse("[https://a.example](https://a.example)", false),
            para(vec![bare("https://a.example")])
        );
        assert_eq!(
            parse("<a href=\"https://b.example\">https://b.example</a>", false),
            para(vec![bare("https://b.example")])
        );
        // Code, mid-word, other schemes and refused hosts stay text.
        assert_eq!(
            parse(
                "`https://code.example` xhttps://no.example ftp://f.example",
                false
            ),
            para(vec![
                Inline::Code("https://code.example".into()),
                text(" xhttps://no.example ftp://f.example")
            ])
        );
        assert_eq!(
            parse("https://user@evil.example https:// http://", false),
            para(vec![text("https://user@evil.example https:// http://")])
        );
        // A line shaped like a reference definition, valid or not, keeps
        // its address as text: what an image pointed at is never a link.
        assert_eq!(
            parse(
                "[logo]: https://img.example/r.svg\n  [x]: https://img.example/s.svg \"t\"",
                false
            ),
            para(vec![
                text("[logo]: https://img.example/r.svg"),
                Inline::Break,
                text("[x]: https://img.example/s.svg \"t\"")
            ])
        );
        assert_eq!(
            parse(
                "> - [ref]: https://img.example/r.svg [after](https://ok.example)",
                false
            ),
            vec![Block::Quote(vec![Block::List {
                start: None,
                items: vec![para(vec![
                    text("[ref]: https://img.example/r.svg "),
                    Inline::Link {
                        label: vec![text("after")],
                        url: "https://ok.example".into()
                    }
                ])]
            }])]
        );
        // Longer than a link can be: text, as typed.
        let long = format!("https://x.example/{}", "a".repeat(MAX_LINK_BYTES));
        assert_eq!(parse(&long, false), para(vec![text(&long)]));
        // P7: addresses by the hundred thousand, run together or not.
        for hostile in [
            "(https://x.example".repeat(100_000),
            "https://x.example ".repeat(100_000),
        ] {
            let plain = plain_text(&parse(&hostile, false));
            assert!(plain.ends_with("https://x.example"), "{}", &hostile[..10]);
        }
    }

    #[test]
    fn safe_link_refuses_every_other_scheme_and_shape() {
        for bad in [
            "javascript:alert(1)",
            "JAVASCRIPT:x",
            "file:///etc/passwd",
            "vscode://open",
            "//evil.example",
            "/relative",
            "https://",
            "https:///path",
            "https://user@",
            "https://exa mple.com",
            "https://example.com/\u{0}",
            "data:text/html,hi",
            // P9: targets that are not where they read as going.
            "https://github.com@evil.example/",
            "https://evil.example\\@github.com/",
            "https://evil.example\\github.com",
            "https://github.com/a\u{202e}gpj.exe",
            "https://git\u{200b}hub.com/",
            "https://g\u{ef}thub.com/",
        ] {
            assert_eq!(safe_link(bad), None, "{bad}");
        }
        // A path may still carry an @ or other letters.
        assert!(safe_link("https://github.com/@octocat").is_some());
        assert!(safe_link("https://example.com/caf\u{e9}").is_some());
        assert_eq!(
            safe_link(" HTTPS://Example.com/x "),
            Some("HTTPS://Example.com/x".into())
        );
        assert_eq!(
            safe_link(&format!("https://e.com/{}", "a".repeat(MAX_LINK_BYTES))),
            None
        );
    }

    /// An image with its address, when the address passed [`safe_link`].
    fn image(alt: &str, url: Option<&str>) -> Inline {
        Inline::Image {
            alt: alt.into(),
            src: url.map(|url| media::media_ref(url, alt.into(), None, None).expect("valid")),
        }
    }

    fn media_block(url: &str, alt: &str, kind: MediaKind) -> Block {
        Block::Media {
            media: media::media_ref(url, alt.into(), None, None).expect("valid"),
            kind,
            joined: false,
        }
    }

    /// A media block continuing the paragraph of the one before it.
    fn joined_block(url: &str, alt: &str, kind: MediaKind) -> Block {
        match media_block(url, alt, kind) {
            Block::Media { media, kind, .. } => Block::Media {
                media,
                kind,
                joined: true,
            },
            other => other,
        }
    }

    fn para(inlines: Vec<Inline>) -> Block {
        Block::Paragraph(inlines)
    }

    const UPLOAD: &str =
        "https://github.com/user-attachments/assets/786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";

    #[test]
    fn images_are_alt_text_and_keep_only_a_checked_address() {
        let blocks = parse(
            "see ![a chart](https://tracker.example/p.png) and ![](x.png)",
            false,
        );
        // Drawn text never contains an address; the parsed image carries it.
        assert_eq!(
            plain_text(&blocks),
            "see Image not loaded: a chart and Image not loaded"
        );
        assert_eq!(
            blocks,
            vec![Block::Paragraph(vec![
                text("see "),
                image("a chart", Some("https://tracker.example/p.png")),
                text(" and "),
                image("", None),
            ])]
        );
        // HTML images read like Markdown ones: alt text, a checked address
        // with its size; alone, an image is a block of its own.
        assert_eq!(
            parse(
                "<img src=\"https://t.example/x.gif\" width=\"1600\" height=50%>",
                false
            ),
            vec![Block::Media {
                media: media::media_ref("https://t.example/x.gif", String::new(), Some(1600), None)
                    .expect("valid"),
                kind: MediaKind::Image,
                joined: false,
            }]
        );
        assert_eq!(
            parse(
                "a <IMG alt='build log' src=https://t.example/y.png/> b <img\talt=plain src=z>",
                false
            ),
            vec![Block::Paragraph(vec![
                text("a "),
                image("build log", Some("https://t.example/y.png/")),
                text(" b "),
                image("plain", None),
            ])]
        );
        // Not an image tag, or one with no end in reach: literal text.
        assert_eq!(
            parse("<imgx> and <img src=x", false),
            vec![Block::Paragraph(vec![text("<imgx> and <img src=x")])]
        );
        let long = format!("<img alt=x {}>", "a".repeat(MAX_HTML_TAG_BYTES));
        assert!(!matches!(
            parse(&long, false).as_slice(),
            [Block::Paragraph(inlines)] if matches!(inlines.as_slice(), [Inline::Image { .. }])
        ));
    }

    /// Only an address a link may have is kept: `javascript:`, `data:`,
    /// userinfo, hosts outside ASCII and overlong addresses leave the
    /// image its words alone.
    #[test]
    fn hostile_image_addresses_leave_only_words() {
        let long = format!("https://a.example/{}", "x".repeat(MAX_LINK_BYTES));
        for url in [
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "https://user:pw@github.com/a.png",
            "https://gíthub.com/a.png",
            long.as_str(),
        ] {
            for body in [
                format!("![shot]({url})"),
                format!("<img alt=shot src=\"{url}\">"),
                format!("x ![shot]({url})"),
            ] {
                let blocks = parse(&body, false);
                assert!(
                    !format!("{blocks:?}").contains("src: Some"),
                    "{body}: {blocks:?}"
                );
                // An `<img>` tag past its length bound is text as typed.
                if body.len() < MAX_HTML_TAG_BYTES {
                    assert!(
                        plain_text(&blocks).contains("Image not loaded: shot"),
                        "{body}"
                    );
                }
            }
        }
    }

    /// Media blocks remember the paragraph they stood in: the second of a
    /// paragraph and on are `joined`, the first of the next paragraph is
    /// not, so a front end sets one paragraph's pictures side by side and
    /// stacks paragraphs as GitHub draws them.
    #[test]
    fn media_blocks_know_their_paragraph() {
        let joined = |blocks: Vec<Block>| -> Vec<bool> {
            blocks
                .iter()
                .map(|block| match block {
                    Block::Media { joined, .. } => *joined,
                    other => panic!("not media: {other:?}"),
                })
                .collect()
        };
        let upload = |n: char| UPLOAD.replace('7', &n.to_string());
        // One paragraph of two.
        assert_eq!(
            joined(parse(
                &format!("![a]({}) ![b]({})", upload('1'), upload('2')),
                false
            )),
            [false, true]
        );
        // Two paragraphs of one.
        assert_eq!(
            joined(parse(
                &format!("![a]({})\n\n![b]({})", upload('1'), upload('2')),
                false
            )),
            [false, false]
        );
        // One paragraph of three, whatever fits on a line where drawn.
        assert_eq!(
            joined(parse(
                &format!(
                    "![a]({}) ![b]({})\n![c]({})",
                    upload('1'),
                    upload('2'),
                    upload('3')
                ),
                false
            )),
            [false, true, true]
        );
        // An image-only paragraph, then a bare attachment line after a
        // blank line: two paragraphs; on the very next line, one.
        assert_eq!(
            joined(parse(
                &format!("![a]({})\n\n{}", upload('1'), upload('2')),
                false
            )),
            [false, false]
        );
        assert_eq!(
            joined(parse(
                &format!("![a]({})\n{}", upload('1'), upload('2')),
                false
            )),
            [false, true]
        );
        // A refused image's words between two pictures part them.
        let parted = parse(
            &format!(
                "![a]({}) ![bad](javascript:x) ![b]({})",
                upload('1'),
                upload('2')
            ),
            false,
        );
        assert!(matches!(
            parted.as_slice(),
            [
                Block::Media { joined: false, .. },
                Block::Paragraph(_),
                Block::Media { joined: false, .. }
            ]
        ));
    }

    /// A paragraph of images only, or of attachment addresses only, is one
    /// media block per item in reading order; an image in running text, a
    /// linked image and a refused address stay in their paragraph.
    #[test]
    fn standalone_media_are_blocks_in_reading_order() {
        let upload_b = UPLOAD.replace('7', "8");
        assert_eq!(
            parse(
                &format!("![one]({UPLOAD}) ![two](https://img.shields.io/b)\n<img alt=three src=\"{upload_b}\">"),
                false
            ),
            vec![
                media_block(UPLOAD, "one", MediaKind::Image),
                joined_block("https://img.shields.io/b", "two", MediaKind::Image),
                joined_block(&upload_b, "three", MediaKind::Image),
            ]
        );
        // A bare attachment line, or a link to one: kind unknown until
        // the rendered body or the fetch tells; the link's words are its
        // description.
        assert_eq!(
            parse(&format!("{UPLOAD}\n\n[demo.mov]({upload_b})"), false),
            vec![
                media_block(UPLOAD, "", MediaKind::Attachment),
                media_block(&upload_b, "demo.mov", MediaKind::Attachment),
            ]
        );
        // A refused image among them keeps its words where it stood.
        assert_eq!(
            parse(&format!("![one]({UPLOAD}) ![bad](javascript:x)"), false),
            vec![
                media_block(UPLOAD, "one", MediaKind::Image),
                para(vec![image("bad", None)]),
            ]
        );
        // In running text, linked, or not an upload: a paragraph as before.
        for body in [
            format!("Before: ![one]({UPLOAD})"),
            format!("See {UPLOAD} for the run"),
            "[![build](https://img.shields.io/b)](https://ci.example/run)".to_owned(),
            "https://github.com/o/r/pull/1".to_owned(),
            "[report](https://github.com/user-attachments/files/1/report.pdf)".to_owned(),
        ] {
            let blocks = parse(&body, false);
            assert!(
                matches!(blocks.as_slice(), [Block::Paragraph(_)]),
                "{body}: {blocks:?}"
            );
        }
        // Inside a list item or a quote, the same.
        assert_eq!(
            parse(&format!("- ![one]({UPLOAD})\n\n> {UPLOAD}"), false),
            vec![
                Block::List {
                    start: None,
                    items: vec![vec![media_block(UPLOAD, "one", MediaKind::Image)]],
                },
                Block::Quote(vec![media_block(UPLOAD, "", MediaKind::Attachment)]),
            ]
        );
        // They read as before wherever media is not drawn.
        assert_eq!(
            plain_text(&parse(
                &format!("![one]({UPLOAD})\n\n[demo.mov]({UPLOAD})"),
                false
            )),
            "Image not loaded: one\ndemo.mov"
        );
    }

    /// A `<video>` on a line of its own plays its checked address; with
    /// text beside it, it is no video.
    #[test]
    fn a_video_on_its_own_line_is_a_video_block() {
        let video = |alt: &str, width| Block::Media {
            media: media::media_ref(UPLOAD, alt.into(), width, None).expect("valid"),
            kind: MediaKind::Video,
            joined: false,
        };
        assert_eq!(
            parse(
                &format!("<video src=\"{UPLOAD}\" title=demo width=640></video>"),
                false
            ),
            vec![video("demo", Some(640))]
        );
        assert_eq!(
            parse(
                &format!("Before\n\n<VIDEO src='{UPLOAD}' controls>\n</video>\nAfter"),
                false
            ),
            vec![
                para(vec![text("Before")]),
                video("", None),
                para(vec![text("After")])
            ]
        );
        for body in [
            format!("<video src=\"{UPLOAD}\"></video> and words"),
            "<video src=\"javascript:x\"></video>".to_owned(),
            "<video controls></video>".to_owned(),
        ] {
            let blocks = parse(&body, false);
            assert!(
                !blocks.iter().any(|b| matches!(b, Block::Media { .. })),
                "{body}: {blocks:?}"
            );
        }
    }

    /// At most [`media::MAX_MEDIA_PER_BODY`] addresses are kept per body;
    /// past it, and past the depth cap, an image is its words.
    #[test]
    fn media_addresses_are_capped_per_body_and_by_depth() {
        let n = media::MAX_MEDIA_PER_BODY + 5;
        let body = (0..n)
            .map(|k| format!("![a{k}](https://a.example/{k}.png)"))
            .collect::<Vec<_>>()
            .join(" ");
        let blocks = parse(&body, false);
        // The images past the cap stay together, one paragraph of words.
        assert_eq!(blocks.len(), media::MAX_MEDIA_PER_BODY + 1);
        let kept = blocks
            .iter()
            .filter(|b| matches!(b, Block::Media { .. }))
            .count();
        assert_eq!(kept, media::MAX_MEDIA_PER_BODY);
        let Some(Block::Paragraph(rest)) = blocks.last() else {
            panic!("{blocks:?}");
        };
        assert_eq!(rest.first(), Some(&image("a40", None)));
        assert_eq!(rest.last(), Some(&image(&format!("a{}", n - 1), None)));
        // However many images one paragraph holds, the blocks stay bounded.
        let crowd = "![a](https://a.example/p.png) ".repeat(1_500);
        assert!(parse(&crowd, false).len() <= media::MAX_MEDIA_PER_BODY + 1);
        // Distinct tags, as one tag closes at its first closing tag.
        let nested = |levels: usize| {
            let tags = ["b", "i", "em", "strong", "sup", "sub"];
            let open: String = tags[..levels].iter().map(|t| format!("<{t}>")).collect();
            let close: String = tags[..levels]
                .iter()
                .rev()
                .map(|t| format!("</{t}>"))
                .collect();
            format!("x {open}![deep](https://a.example/p.png){close}")
        };
        assert!(format!("{:?}", parse(&nested(MAX_DEPTH - 1), false)).contains("src: Some"));
        assert!(!format!("{:?}", parse(&nested(MAX_DEPTH), false)).contains("src: Some"));
        // Many images cost bounded work.
        let many = "![a](https://a.example/p.png) ".repeat(20_000);
        SCANNED.with(|n| n.set(0));
        let blocks = parse(&many, false);
        assert!(SCANNED.with(std::cell::Cell::get) <= MAX_INLINE_SCAN);
        assert!(blocks.len() <= MAX_BLOCKS + 1);
    }

    #[test]
    fn lists_quotes_headings_rules_and_code() {
        let blocks = parse(
            "## Title\n- one\n- two\n  more\n\n3. three\n4. four\n\n> quoted\n> *still*\n\n---\n```rust\nlet a = 1;\n```",
            false,
        );
        assert_eq!(
            blocks,
            vec![
                Block::Heading(vec![text("Title")]),
                Block::List {
                    start: None,
                    items: vec![
                        vec![Block::Paragraph(vec![text("one")])],
                        vec![Block::Paragraph(vec![
                            text("two"),
                            Inline::Break,
                            text("more")
                        ])],
                    ],
                },
                Block::List {
                    start: Some(3),
                    items: vec![
                        vec![Block::Paragraph(vec![text("three")])],
                        vec![Block::Paragraph(vec![text("four")])],
                    ],
                },
                Block::Quote(vec![Block::Paragraph(vec![
                    text("quoted"),
                    Inline::Break,
                    Inline::Emphasis(vec![text("still")]),
                ])]),
                Block::Rule,
                Block::Code("let a = 1;".into()),
            ]
        );
    }

    #[test]
    fn suggestions_keep_whitespace_and_say_when_they_remove_or_are_cut() {
        assert_eq!(
            parse("Try:\n```suggestion\n    let x = 1;\n\tlet y;\n```", false),
            vec![
                Block::Paragraph(vec![text("Try:")]),
                Block::Suggestion {
                    text: "    let x = 1;\n\tlet y;".into(),
                    complete: true,
                },
            ]
        );
        // An empty suggestion removes the lines.
        let empty = parse("```suggestion\n```", false);
        assert_eq!(
            empty,
            vec![Block::Suggestion {
                text: String::new(),
                complete: true
            }]
        );
        assert!(plain_text(&empty).contains("Remove these lines"));
        // Cut at the byte ceiling inside the fence: not the whole change.
        assert_eq!(
            parse("```suggestion\nlet x =", true),
            vec![Block::Suggestion {
                text: "let x =".into(),
                complete: false
            }]
        );
        // An unclosed fence in a whole body runs to the end, as GitHub reads it.
        assert_eq!(
            parse("```suggestion\nlet x = 1;", false),
            vec![Block::Suggestion {
                text: "let x = 1;".into(),
                complete: true
            }]
        );
    }

    #[test]
    fn escapes_and_unsupported_markup_stay_literal() {
        assert_eq!(
            parse("\\*not\\* ~~struck~~ <T> | a | table |", false),
            vec![Block::Paragraph(vec![text(
                "*not* ~~struck~~ <T> | a | table |"
            )])]
        );
    }

    /// Raw HTML GitHub allows: `<br>` is a break, `<b>`/`<strong>` bold,
    /// `<i>`/`<em>` emphasis, `<code>`/`<kbd>` code, `<a href>` a link
    /// through the safe-link rule, `<img>` its alt; every other allowed
    /// tag goes and its text stays. No other attribute becomes anything;
    /// a name GitHub does not allow, and a tag never closed, is handled
    /// as typed or loses only its tags.
    #[test]
    fn raw_html_is_read_for_what_it_means_and_its_tags_are_not_shown() {
        let para = |inlines: Vec<Inline>| vec![Block::Paragraph(inlines)];
        assert_eq!(
            parse("one<br>two<BR/>three<br />four", false),
            para(vec![
                text("one"),
                Inline::Break,
                text("two"),
                Inline::Break,
                text("three"),
                Inline::Break,
                text("four")
            ])
        );
        assert_eq!(
            parse(
                "<b>bold</b> <strong>strong</strong> <i>it</i> <EM>em</EM>",
                false
            ),
            para(vec![
                Inline::Strong(vec![text("bold")]),
                text(" "),
                Inline::Strong(vec![text("strong")]),
                text(" "),
                Inline::Emphasis(vec![text("it")]),
                text(" "),
                Inline::Emphasis(vec![text("em")]),
            ])
        );
        assert_eq!(
            parse(
                "Press <kbd>Ctrl</kbd>+<kbd>K</kbd> or <code>run *it*</code>",
                false
            ),
            para(vec![
                text("Press "),
                Inline::Code("Ctrl".into()),
                text("+"),
                Inline::Code("K".into()),
                text(" or "),
                Inline::Code("run it".into()),
            ])
        );
        assert_eq!(
            parse(
                "<a href=\"https://docs.example/x\">the docs</a>, \
                 <a href='javascript:alert(1)'>refused</a>, <a name=top></a>.",
                false
            ),
            para(vec![
                Inline::Link {
                    label: vec![text("the docs")],
                    url: "https://docs.example/x".into()
                },
                text(", refused, .")
            ])
        );
        assert_eq!(
            parse(
                "H<sub>2</sub>O and x<sup>2</sup> <span title=\"t\">plain</span>",
                false
            ),
            para(vec![text("H_2O and x^2 plain")])
        );
        // Block-like tags on lines of their own are no lines at all.
        assert_eq!(
            parse(
                "<p align=\"center\">\n<img width=\"200\" alt=\"Logo\" src=\"x.png\">\n</p>",
                false
            ),
            para(vec![Inline::Image {
                alt: "Logo".into(),
                src: None
            }])
        );
        assert!(parse("<div>\n</div>", false).is_empty());
        // Not an allowed element, or no tag at all: as typed.
        assert_eq!(
            parse("Vec<String> and a < b > c and <T>", false),
            para(vec![text("Vec<String> and a < b > c and <T>")])
        );
        // Never closed: only the tag goes; a closing tag alone goes too.
        assert_eq!(
            parse("<b>not bold and</b no> stray</i>", false),
            para(vec![text("not bold and stray")])
        );
        // An attribute never becomes a link except an `<a>`'s href.
        assert_eq!(
            parse("<span data-url=\"https://x.example\">t</span>", false),
            para(vec![text("t")])
        );
        // A link inside a link: the inner one wins.
        assert_eq!(
            parse(
                "<a href=\"https://a.example\">[in](https://b.example)</a>",
                false
            ),
            para(vec![Inline::Link {
                label: vec![text("in")],
                url: "https://b.example".into()
            }])
        );
        // Code keeps tags as typed.
        assert_eq!(
            parse("`<b>x</b>`", false),
            para(vec![Inline::Code("<b>x</b>".into())])
        );
    }

    /// P7: unclosed tags by the hundred thousand charge their search for a
    /// closing tag to the scan budget and keep the text after them.
    #[test]
    fn unclosed_html_tags_spend_the_scan_budget() {
        for hostile in [
            format!("{}tail", "<b>x ".repeat(100_000)),
            format!("{}tail", "<a href=y>x ".repeat(50_000)),
            format!("{}tail", "<span ".repeat(100_000)),
        ] {
            SCANNED.with(|n| n.set(0));
            let plain = plain_text(&parse(&hostile, false));
            let scanned = SCANNED.with(std::cell::Cell::get);
            assert!(
                scanned <= MAX_INLINE_SCAN,
                "{} scanned {scanned}",
                &hostile[..6]
            );
            assert!(plain.ends_with("tail"), "{}", &hostile[..6]);
        }
    }

    /// An item indented to the words of the item above (two to four
    /// spaces, or a tab, per level) is a list inside that item, ordered and
    /// unordered mixed; one indented less is the next item.
    #[test]
    fn indented_items_nest_under_the_item_above() {
        let para = |s: &str| Block::Paragraph(vec![text(s)]);
        let list = |start: Option<u64>, items: Vec<Vec<Block>>| Block::List { start, items };
        assert_eq!(
            parse(
                "- parent\n  - child\n  - [ ] task\n    1. deep\n    2. deeper\n- next",
                false
            ),
            vec![list(
                None,
                vec![
                    vec![
                        para("parent"),
                        list(
                            None,
                            vec![
                                vec![para("child")],
                                vec![
                                    Block::Paragraph(vec![
                                        Inline::Task { done: false },
                                        text("task")
                                    ]),
                                    list(Some(1), vec![vec![para("deep")], vec![para("deeper")]]),
                                ],
                            ]
                        ),
                    ],
                    vec![para("next")],
                ]
            )]
        );
        // A tab is a level; an ordered item's words start after "1. ".
        assert_eq!(
            parse("- a\n\t- b\n\t\t- c", false),
            vec![list(
                None,
                vec![vec![
                    para("a"),
                    list(
                        None,
                        vec![vec![para("b"), list(None, vec![vec![para("c")]])]]
                    )
                ]]
            )]
        );
        assert_eq!(
            parse("1. a\n   1. b\n   - c\n2. d", false),
            vec![list(
                Some(1),
                vec![
                    vec![
                        para("a"),
                        list(Some(1), vec![vec![para("b")]]),
                        list(None, vec![vec![para("c")]]),
                    ],
                    vec![para("d")],
                ]
            )]
        );
        // Short of the words above: the next item, as CommonMark has it.
        assert_eq!(
            parse("1. a\n  2. b\n- x\n - y", false),
            vec![
                list(Some(1), vec![vec![para("a")], vec![para("b")]]),
                list(None, vec![vec![para("x")], vec![para("y")]]),
            ]
        );
        // A nested item's own lines stay with it; plain text reads in order.
        let blocks = parse("- a\n  - b\n    more\n\n  after b", false);
        assert_eq!(
            blocks,
            vec![list(
                None,
                vec![vec![
                    para("a"),
                    list(
                        None,
                        vec![vec![Block::Paragraph(vec![
                            text("b"),
                            Inline::Break,
                            text("more")
                        ])]]
                    ),
                    para("after b"),
                ]]
            )]
        );
        assert_eq!(plain_text(&blocks), "a\nb\nmore\nafter b");
    }

    /// Nesting stops at the depth cap, deeper markers reading as text, and
    /// costs linear work however the lines are indented.
    #[test]
    fn nested_lists_stop_at_the_depth_cap() {
        fn deepest(blocks: &[Block]) -> usize {
            blocks
                .iter()
                .map(|block| match block {
                    Block::List { items, .. } => {
                        1 + items.iter().map(|item| deepest(item)).max().unwrap_or(0)
                    }
                    Block::Quote(inner) | Block::Details { blocks: inner, .. } => deepest(inner),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        let staircase: String = (0..40)
            .map(|level| format!("{}- level {level}\n", "  ".repeat(level)))
            .collect();
        let blocks = parse(&staircase, false);
        assert!(deepest(&blocks) <= MAX_DEPTH, "{}", deepest(&blocks));
        assert!(plain_text(&blocks).contains("level 39"));
        let tabs: String = (0..40)
            .map(|level| format!("{}- t{level}\n", "\t".repeat(level)))
            .collect();
        let blocks = parse(&tabs, false);
        assert!(deepest(&blocks) <= MAX_DEPTH);
        assert!(plain_text(&blocks).contains("t39"));
        // Many items at many depths: all there, within the block cap.
        let wide: String = (0..20_000)
            .map(|n| format!("{}- {n}\n", "  ".repeat(n % 8)))
            .collect();
        let blocks = parse(&wide, false);
        assert!(deepest(&blocks) <= MAX_DEPTH);
        assert!(plain_text(&blocks).contains("19999"));
    }

    /// An unordered task's box stands where the bullet would, and its words
    /// follow without it, so wrapped lines sit under the words; an ordered
    /// task keeps its number and shows the box before its words.
    #[test]
    fn an_unordered_task_box_replaces_the_bullet_and_an_ordered_one_keeps_its_number() {
        use crate::reader::comment_view::{flatten, list_item, Marks};
        let shown = |body: &str| -> Vec<(String, String)> {
            let Some(Block::List { start, items }) = parse(body, false).into_iter().next() else {
                panic!("{body:?} is not a list");
            };
            items
                .iter()
                .enumerate()
                .map(|(n, item)| {
                    let (marker, rest) = list_item(start, n, item);
                    let words = match rest.first() {
                        Some(Block::Paragraph(inlines)) => flatten(inlines, Marks::default()).text,
                        _ => String::new(),
                    };
                    (marker, words)
                })
                .collect()
        };
        let pair = |m: &str, w: &str| (m.to_owned(), w.to_owned());
        assert_eq!(
            shown("- [ ] tests\n- [x] docs\n- plain\n- [ ]"),
            vec![
                pair("\u{2610}", "tests"),
                pair("\u{2611}", "docs"),
                pair("\u{2022}", "plain"),
                pair("\u{2610}", ""),
            ]
        );
        assert_eq!(
            shown("3. [ ] Docs\n4. [x] Ship\n5. plain"),
            vec![
                pair("3.", "\u{2610} Docs"),
                pair("4.", "\u{2611} Ship"),
                pair("5.", "plain"),
            ]
        );
        // A box-only item keeps nothing after its box; a task's later
        // paragraphs stay.
        let Some(Block::List { items, .. }) = parse("- [x]\n\n  more", false).into_iter().next()
        else {
            panic!("not a list");
        };
        assert_eq!(task(&items[0]), Some(true));
        assert_eq!(
            without_task(&items[0]).as_ref(),
            &[Block::Paragraph(vec![text("more")])][..]
        );
    }

    /// Superscripts read as `^x` and subscripts as `_x`, grouped when they
    /// hold more than one run of letters or digits, so an exponent never
    /// reads as another digit of its base; plain text and previews keep it.
    #[test]
    fn superscripts_and_subscripts_keep_their_place_in_words() {
        let reads = |body: &str| plain_text(&parse(body, false));
        assert_eq!(reads("2<sup>10</sup> rows"), "2^10 rows");
        assert_eq!(reads("H<sub>2</sub>O"), "H_2O");
        assert_eq!(reads("2<sup>n+1</sup>"), "2^(n+1)");
        assert_eq!(reads("x<SUB>i, j</SUB>"), "x_(i, j)");
        assert_eq!(reads("e<sup> 2 </sup>"), "e^2");
        // A footnote mark is raised already: it reads attached, no caret,
        // one of them or the same one repeated. Digits and letters keep it,
        // a mix is grouped, and a subscript is never a footnote.
        assert_eq!(reads("rows<sup>*</sup>"), "rows*");
        assert_eq!(reads("rows<sup> \u{2020} </sup> and"), "rows\u{2020} and");
        assert_eq!(reads("a<sup>\u{2021}\u{2021}</sup>"), "a\u{2021}\u{2021}");
        assert_eq!(
            reads("a<sup>\u{a7}</sup> b<sup>\u{b6}</sup>"),
            "a\u{a7} b\u{b6}"
        );
        assert_eq!(reads("a<sup>*\u{2020}</sup>"), "a^(*\u{2020})");
        assert_eq!(reads("a<sup>*1</sup>"), "a^(*1)");
        assert_eq!(reads("a<sup>#</sup>"), "a^#");
        assert_eq!(reads("x<sub>*</sub>"), "x_*");
        assert_eq!(reads("x<sub>\u{2020}</sub>"), "x_\u{2020}");
        // One character alone needs no grouping.
        assert_eq!(reads("10<sup>-3</sup>"), "10^(-3)");
        // One word is always marked, attached or not.
        assert_eq!(
            reads("x<sup>max</sup> and CO<sub>2</sub>"),
            "x^max and CO_2"
        );
        assert_eq!(reads("<sup>1</sup> See below"), "^1 See below");
        assert_eq!(reads("see (<sup>note</sup>)"), "see (^note)");
        // Small print not attached to a base reads as its words, its own
        // marks kept; attached to one, it is grouped however long.
        assert_eq!(
            reads(
                "<p align=\"center\">\n<sub>Measured on 2<sup>10</sup> rows<sup>*</sup>, \
                 <a href=\"https://bench.example/run/7\">run 7</a>.</sub>\n</p>"
            ),
            "Measured on 2^10 rows*, run 7."
        );
        assert_eq!(reads("<sub>Generated by a bot</sub>"), "Generated by a bot");
        assert_eq!(reads("Done. <sup>Edited twice</sup>"), "Done. Edited twice");
        assert_eq!(reads("x<sub>total cost</sub>"), "x_(total cost)");
        assert_eq!(reads("f(x)<sup>two words</sup>"), "f(x)^(two words)");
        assert_eq!(reads("**x**<sub>total cost</sub>"), "x_(total cost)");
        // Empty adds nothing.
        assert_eq!(reads("a<sup></sup>b<sub> </sub>c"), "abc");
        // Marks inside are kept, inside the grouping.
        assert_eq!(
            parse("2<sup>**n**</sup> and x<sup>*a* b</sup>", false),
            vec![Block::Paragraph(vec![
                text("2^"),
                Inline::Strong(vec![text("n")]),
                text(" and x^("),
                Inline::Emphasis(vec![text("a")]),
                text(" b)"),
            ])]
        );
        // Inside code nothing changes.
        assert_eq!(
            parse("`2<sup>10</sup>`\n\n```\nH<sub>2</sub>O\n```", false),
            vec![
                Block::Paragraph(vec![Inline::Code("2<sup>10</sup>".into())]),
                Block::Code("H<sub>2</sub>O".into()),
            ]
        );
        // Nested ones end at the first closing tag, and never loop.
        assert_eq!(reads("2<sup>a<sup>b</sup></sup>"), "2^ab");
        // Unclosed, only the tag goes.
        assert_eq!(reads("2<sup>10 rows"), "210 rows");
    }

    #[test]
    fn many_superscripts_cost_bounded_work() {
        for hostile in [
            format!("{}tail", "<sup>x ".repeat(100_000)),
            format!("{}tail", "<sub><sup>".repeat(50_000)),
            format!("{}x{}tail", "<sup>".repeat(5_000), "</sup>".repeat(5_000)),
        ] {
            SCANNED.with(|n| n.set(0));
            DEEPEST.with(|d| d.set(0));
            let plain = plain_text(&parse(&hostile, false));
            let scanned = SCANNED.with(std::cell::Cell::get);
            assert!(
                scanned <= MAX_INLINE_SCAN,
                "{} scanned {scanned}",
                &hostile[..10]
            );
            assert!(DEEPEST.with(std::cell::Cell::get) <= MAX_DEPTH);
            assert!(plain.ends_with("tail"), "{}", &hostile[..10]);
        }
    }

    /// P8: image alt text nests no deeper than links and emphasis do.
    #[test]
    fn nested_images_stop_at_the_depth_cap() {
        let body = format!("{}x{}", "![".repeat(200), "]()".repeat(200));
        DEEPEST.with(|d| d.set(0));
        let blocks = parse(&body, false);
        assert!(DEEPEST.with(std::cell::Cell::get) <= MAX_DEPTH);
        assert!(plain_text(&blocks).contains('x'));
    }

    /// P7: a delimiter scan that finds nothing still costs what it looked
    /// at, so one comment's scans stay within its budget.
    #[test]
    fn unclosed_autolinks_and_link_targets_spend_the_scan_budget() {
        let size = 256 * 1024;
        for hostile in [
            "<a".repeat(size / 2),
            "[x](".repeat(size / 4),
            "<img ".repeat(size / 5),
        ] {
            SCANNED.with(|n| n.set(0));
            let blocks = parse(&hostile, false);
            let scanned = SCANNED.with(std::cell::Cell::get);
            assert!(
                scanned <= MAX_INLINE_SCAN,
                "{} scanned {scanned} bytes",
                &hostile[..4]
            );
            let tail = &hostile.trim_end()[hostile.trim_end().len() - 64..];
            assert!(plain_text(&blocks).ends_with(tail));
        }
    }

    #[test]
    fn hostile_bodies_cost_bounded_work_and_read_as_text() {
        // Thousands of unmatched openers: linear, then literal.
        let body = "*a ".repeat(200_000);
        let blocks = parse(&body, false);
        assert_eq!(plain_text(&blocks), body.trim_end());
        // Unclosed links, autolinks and code spans, by the hundred thousand.
        for hostile in [
            "[x](".repeat(100_000),
            "<a".repeat(150_000),
            "`` `".repeat(100_000),
            "![[".repeat(100_000),
            "**_".repeat(100_000),
        ] {
            // Every scan for a closer draws on MAX_INLINE_SCAN, so this is
            // linear; past the caps the rest survives as typed, to its end.
            let blocks = parse(&hostile, false);
            let plain = plain_text(&blocks);
            let tail = &hostile.trim_end()[hostile.trim_end().len() - 64..];
            assert!(plain.ends_with(tail), "{} lost its tail", &hostile[..4]);
        }
        // Deep quotes stop nesting at the cap and keep their text.
        let deep = format!("{}deep", "> ".repeat(50));
        let blocks = parse(&deep, false);
        let mut depth = 0;
        let mut level = &blocks;
        while let Some(Block::Quote(inner)) = level.first() {
            depth += 1;
            level = inner;
        }
        assert_eq!(depth, MAX_DEPTH);
        assert!(plain_text(&blocks).ends_with("deep"));
        // Block count is capped; the rest is one literal paragraph.
        let many = "x\n\n".repeat(MAX_BLOCKS + 50);
        assert_eq!(parse(&many, false).len(), MAX_BLOCKS + 1);
    }

    /// HTML comments are not shown, as GitHub shows none: a template's
    /// comment on its own lines, one running across lines, one inside a
    /// paragraph, a quote, a list item or a heading. Code keeps them. A
    /// `<!--` with no `-->` later in its paragraph is text; one opening a
    /// line with no `-->` anywhere hides the rest, as on GitHub.
    #[test]
    fn html_comments_are_not_shown() {
        let para = |s: &str| vec![Block::Paragraph(vec![text(s)])];
        assert_eq!(
            parse("<!-- Describe your change -->\nReal text", false),
            para("Real text")
        );
        assert_eq!(
            parse(
                "<!--\nTemplate line one\n\nTemplate line two\n-->\n\nReal text",
                false
            ),
            para("Real text")
        );
        assert_eq!(
            parse("<!-- note --> shown after", false),
            para("shown after")
        );
        assert_eq!(
            parse("before <!-- hidden --> after", false),
            para("before after")
        );
        assert_eq!(
            parse("one <!-- runs\nacross --> two\nthree", false),
            vec![Block::Paragraph(vec![
                text("one two"),
                Inline::Break,
                text("three")
            ])]
        );
        assert_eq!(
            parse(
                "first line\n    <!-- indented, inside the paragraph -->\nlast",
                false
            ),
            vec![Block::Paragraph(vec![
                text("first line"),
                Inline::Break,
                text("last")
            ])]
        );
        assert_eq!(
            parse("> <!-- quoted template -->\n> quoted", false),
            vec![Block::Quote(para("quoted"))]
        );
        assert_eq!(
            parse("- item <!-- why -->\n- next", false),
            vec![Block::List {
                start: None,
                items: vec![para("item"), para("next")]
            }]
        );
        assert_eq!(
            parse("## Title <!-- keep short -->", false),
            vec![Block::Heading(vec![text("Title")])]
        );
        // Code shows what was typed.
        assert_eq!(
            parse("```\n<!-- kept -->\n```", false),
            vec![Block::Code("<!-- kept -->".into())]
        );
        assert_eq!(
            parse("`<!-- kept -->` and <!-- gone -->text", false),
            vec![Block::Paragraph(vec![
                Inline::Code("<!-- kept -->".into()),
                text(" and text")
            ])]
        );
        // Never closed inside its paragraph: text.
        assert_eq!(
            parse("a <!-- never closed\nstill text", false),
            vec![Block::Paragraph(vec![
                text("a <!-- never closed"),
                Inline::Break,
                text("still text")
            ])]
        );
        // Never closed at the start of a line: the rest is the comment.
        assert_eq!(parse("shown\n\n<!-- open\n\nhidden", false), para("shown"));
        // A body that is only a comment shows nothing.
        assert!(parse("<!-- only a template -->", false).is_empty());
    }

    /// P7: comment openers by the hundred thousand, closed or not, keep
    /// the text around them (each `-->` is looked for once per paragraph).
    #[test]
    fn many_html_comment_openers_cost_bounded_work() {
        for hostile in [
            format!("x {}tail", "<!-- ".repeat(200_000)),
            format!("x {}tail", "<!-- a --> ".repeat(100_000)),
            format!("x {}tail", "`` <!-- ".repeat(100_000)),
            format!("x\n{}tail", "a <!--\n".repeat(50_000)),
        ] {
            let plain = plain_text(&parse(&hostile, false));
            assert!(plain.ends_with("tail"), "{}", &hostile[..12]);
        }
    }

    #[test]
    fn plain_text_drops_markup_for_first_lines() {
        assert_eq!(
            plain_text(&parse("**Nit**: use `foo` ([why](https://x.org))", false)),
            "Nit: use foo (why)"
        );
    }
}
