//! More of a changed file around its changes (Oliver, 2026-12-23): the
//! unchanged lines a patch leaves out, read once from the file at the
//! comparison's head commit and put back into that file's patch, so a front
//! end that folds unchanged lines can open them a few at a time.
//!
//! FACT (live, 2026-12-23): unchanged lines are the same on both sides of
//! the comparison, so the head file alone fills every gap, above the first
//! change, between two changes and below the last. An added or removed file
//! is one hunk over the whole file and has no gap.
//!
//! The fetched text is trusted only as far as it agrees with the patch:
//! every unchanged and added line of every hunk must equal the file's line
//! at its new number, and the gaps on both sides must be equally long. A
//! submodule, a symlink's target or a file from another commit fails that
//! check and nothing changes.
//!
//! Pure: text in, text out. Nothing here fetches.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::reader::admission::{
    admit_on_request, Admission, Budget, Measure, Used, MAX_MANIFEST_FILES, MAX_TOTAL_BYTES,
};

/// Files of one reader whose whole text is in their patch at a time; the
/// oldest goes back to its own patch when another is loaded.
pub const MAX_SPLICED_FILES: usize = 16;

/// Patches a reader keeps to splice into, at most: one per listed file.
pub const MAX_HELD_PATCHES: usize = MAX_MANIFEST_FILES;

/// Bytes of kept patches, at most: what admission lets a reader show.
pub const MAX_HELD_PATCH_BYTES: usize = MAX_TOTAL_BYTES;

/// The changes of a file are drawn with this many unchanged lines around
/// them; a last hunk ending on fewer ends at the file's last line.
const CONTEXT: usize = 3;

const NO_NEWLINE: &str = "\\ No newline at end of file";

/// Why a file's unchanged lines were not put in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The fetched text is not the file the patch describes.
    Mismatch,
    /// A hunk was cut short, or the patch could not be read as hunks.
    Unreadable,
}

/// One hunk of a patch, as its header and body say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    /// The first line on each side the hunk covers: for an empty side, the
    /// line after the one it follows.
    old: usize,
    new: usize,
    old_count: usize,
    new_count: usize,
    /// The body's byte range in the patch: every line after the header,
    /// `\ No newline` markers included.
    body: std::ops::Range<usize>,
    /// The unchanged lines at the hunk's end.
    trailing_context: usize,
}

/// A patch read as hunks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunks {
    /// The file's headers, up to its first hunk.
    headers: std::ops::Range<usize>,
    hunks: Vec<Hunk>,
    /// A `\ No newline` marker closed the old side, or the new side.
    old_ended: bool,
    new_ended: bool,
}

/// `@@ -a[,b] +c[,d] @@`: starts and counts (a missing count is 1).
fn hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let side = |text: &str| -> Option<(usize, usize)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let (old_start, old_count) = side(old)?;
    let (new_start, new_count) = side(new)?;
    Some((old_start, old_count, new_start, new_count))
}

/// A line without its `\n`, or its `\r\n`.
fn bare(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// The hunks of `patch`, each unchanged and added line checked against
/// `line`, the file's text at a new-side number, when there is a file.
fn read<'a>(
    patch: &str,
    line: Option<&dyn Fn(usize) -> Option<&'a str>>,
) -> Result<Hunks, Refused> {
    let mut offset = 0;
    let mut headers_end = None;
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut old_ended, mut new_ended) = (false, false);
    // The open hunk and how many lines of each side it has used.
    let mut open: Option<(Hunk, usize, usize)> = None;
    // The tag of the last source line, for a `\ No newline` marker.
    let mut last_tag = None;
    let close = |open: Option<(Hunk, usize, usize)>, hunks: &mut Vec<Hunk>| {
        let Some((hunk, old_used, new_used)) = open else {
            return Ok(());
        };
        if old_used != hunk.old_count || new_used != hunk.new_count {
            // Cut short by GitHub, or the patch ends early.
            return Err(Refused::Unreadable);
        }
        hunks.push(hunk);
        Ok(())
    };
    for raw in patch.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let text = bare(raw);
        if text.starts_with("diff --git ") && start > 0 {
            break;
        }
        if text.starts_with("@@ ") {
            close(open.take(), &mut hunks)?;
            headers_end.get_or_insert(start);
            let (old_start, old_count, new_start, new_count) =
                hunk_header(text).ok_or(Refused::Unreadable)?;
            let old = old_start + usize::from(old_count == 0);
            let new = new_start + usize::from(new_count == 0);
            if let Some(last) = hunks.last() {
                if old < last.old + last.old_count || new < last.new + last.new_count {
                    return Err(Refused::Unreadable);
                }
            }
            let hunk = Hunk {
                old,
                new,
                old_count,
                new_count,
                body: offset..offset,
                trailing_context: 0,
            };
            open = Some((hunk, 0, 0));
            last_tag = None;
            continue;
        }
        let Some((hunk, old_used, new_used)) = open.as_mut() else {
            // The file's headers.
            continue;
        };
        if text == NO_NEWLINE {
            match last_tag.take() {
                Some(b'-') => old_ended = true,
                Some(b'+') => new_ended = true,
                Some(_) => {
                    old_ended = true;
                    new_ended = true;
                }
                None => return Err(Refused::Unreadable),
            }
            hunk.body.end = offset;
            continue;
        }
        let tag = match text.as_bytes().first() {
            // An unchanged line whose space was stripped.
            None => b' ',
            Some(&tag) => tag,
        };
        if *old_used == hunk.old_count && *new_used == hunk.new_count {
            // Past the counts only the next hunk or file may follow; a
            // blank or other line there is not the hunk's.
            if matches!(tag, b'+' | b'-') || (tag == b' ' && !text.is_empty()) {
                return Err(Refused::Unreadable);
            }
            continue;
        }
        if !matches!(tag, b' ' | b'+' | b'-') {
            // A hunk cut short by GitHub.
            return Err(Refused::Unreadable);
        }
        let body = text.get(1..).unwrap_or("");
        if (tag != b'+' && old_ended) || (tag != b'-' && new_ended) {
            return Err(Refused::Unreadable);
        }
        if tag != b'-' {
            if *new_used >= hunk.new_count {
                return Err(Refused::Unreadable);
            }
            if let Some(line) = line {
                if line(hunk.new + *new_used) != Some(body) {
                    return Err(Refused::Mismatch);
                }
            }
            *new_used += 1;
        }
        if tag != b'+' {
            if *old_used >= hunk.old_count {
                return Err(Refused::Unreadable);
            }
            *old_used += 1;
        }
        hunk.trailing_context = if tag == b' ' {
            hunk.trailing_context + 1
        } else {
            0
        };
        hunk.body.end = offset;
        last_tag = Some(tag);
    }
    close(open.take(), &mut hunks)?;
    Ok(Hunks {
        headers: 0..headers_end.unwrap_or(offset),
        hunks,
        old_ended,
        new_ended,
    })
}

/// Whether the file at the head commit could fill lines this patch leaves
/// out: it has whole hunks and a gap above the first, between two, or
/// possibly below the last (a last hunk ending on [`CONTEXT`] unchanged
/// lines may be followed by more). An added or removed file never has one.
pub fn offered(patch: &str) -> bool {
    let Ok(read) = read(patch, None) else {
        return false;
    };
    let (Some(first), Some(last)) = (read.hunks.first(), read.hunks.last()) else {
        return false;
    };
    if first.old_count == 0 || first.new_count == 0 {
        // All added or all removed: the whole file is already here.
        return read.hunks.len() > 1;
    }
    read.hunks.len() > 1
        || first.old > 1
        || first.new > 1
        || (last.trailing_context >= CONTEXT && !read.new_ended)
}

/// `patch` with every line of `file` it leaves out put back as unchanged
/// lines, in one hunk from the first line to the last: the same changes
/// with the same line numbers, and nothing else different.
pub fn splice(patch: &str, file: &str) -> Result<String, Refused> {
    let lines: Vec<&str> = file.split_inclusive('\n').collect();
    let at = |number: usize| -> Option<&str> {
        number
            .checked_sub(1)
            .and_then(|ix| lines.get(ix))
            .map(|line| bare(line))
    };
    let read = read(patch, Some(&at))?;
    if read.hunks.is_empty() {
        return Err(Refused::Unreadable);
    }
    let ends_with_newline = file.is_empty() || file.ends_with('\n');
    let mut body = String::with_capacity(file.len() + patch.len() + 64);
    let (mut old, mut new) = (1usize, 1usize);
    let unchanged = |body: &mut String, from: usize, to: usize| {
        for line in &lines[from - 1..to - 1] {
            body.push(' ');
            body.push_str(line);
        }
    };
    for hunk in &read.hunks {
        let (Some(old_gap), Some(new_gap)) = (hunk.old.checked_sub(old), hunk.new.checked_sub(new))
        else {
            return Err(Refused::Unreadable);
        };
        if old_gap != new_gap || hunk.new > lines.len() + 1 {
            return Err(Refused::Mismatch);
        }
        unchanged(&mut body, new, hunk.new);
        let text = &patch[hunk.body.clone()];
        body.push_str(text);
        if !text.ends_with('\n') {
            body.push('\n');
        }
        old = hunk.old + hunk.old_count;
        new = hunk.new + hunk.new_count;
    }
    let tail = (lines.len() + 1)
        .checked_sub(new)
        .ok_or(Refused::Mismatch)?;
    if tail > 0 && (read.old_ended || read.new_ended) {
        // A side ended inside the last hunk, yet the file goes on.
        return Err(Refused::Mismatch);
    }
    if tail == 0 && read.new_ended == ends_with_newline {
        // The patch and the file disagree on how the file ends.
        return Err(Refused::Mismatch);
    }
    unchanged(&mut body, new, lines.len() + 1);
    if tail > 0 && !ends_with_newline {
        body.push('\n');
        body.push_str(NO_NEWLINE);
        body.push('\n');
    }
    let old_total = old - 1 + tail;
    let new_total = lines.len();
    // An empty side starts at 0, as Git writes it.
    let first = |total: usize| usize::from(total > 0);
    let mut out = String::with_capacity(read.headers.len() + body.len() + 32);
    out.push_str(&patch[read.headers.clone()]);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!(
        "@@ -{},{old_total} +{},{new_total} @@\n",
        first(old_total),
        first(new_total)
    ));
    out.push_str(&body);
    Ok(out)
}

/// Each listed file's own patch, kept so its unchanged lines can be put in
/// and taken out again; the oldest goes first past either bound.
#[derive(Debug, Default)]
pub struct Held {
    order: VecDeque<String>,
    texts: HashMap<String, Arc<str>>,
    bytes: usize,
}

impl Held {
    /// Keep `text` as `path`'s patch, replacing an older one. The paths
    /// that gave way for it, oldest first (a text past the bound is not
    /// kept and is not among them).
    pub fn hold(&mut self, path: &str, text: Arc<str>) -> Vec<String> {
        let mut gone_paths = Vec::new();
        if text.len() > MAX_HELD_PATCH_BYTES {
            return gone_paths;
        }
        if let Some(old) = self.texts.remove(path) {
            self.bytes -= old.len();
            self.order.retain(|held| held != path);
        }
        self.bytes += text.len();
        self.order.push_back(path.to_owned());
        self.texts.insert(path.to_owned(), text);
        while self.order.len() > MAX_HELD_PATCHES || self.bytes > MAX_HELD_PATCH_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.texts.remove(&oldest) {
                self.bytes -= gone.len();
            }
            gone_paths.push(oldest);
        }
        gone_paths
    }

    /// Take `path`'s patch out: a file whose lines were put back keeps its
    /// own patch for as long as it holds them.
    pub fn take(&mut self, path: &str) -> Option<Arc<str>> {
        let text = self.texts.remove(path)?;
        self.bytes -= text.len();
        self.order.retain(|held| held != path);
        Some(text)
    }

    pub fn get(&self, path: &str) -> Option<&Arc<str>> {
        self.texts.get(path)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The files whose whole text is in their patch, oldest first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Spliced {
    order: VecDeque<String>,
}

impl Spliced {
    /// `path` now holds its whole text; the file that has to give its
    /// lines back for it, if any, past [`MAX_SPLICED_FILES`].
    pub fn push(&mut self, path: &str) -> Option<String> {
        self.order.retain(|held| held != path);
        self.order.push_back(path.to_owned());
        (self.order.len() > MAX_SPLICED_FILES)
            .then(|| self.order.pop_front())
            .flatten()
    }

    pub fn contains(&self, path: &str) -> bool {
        self.order.iter().any(|held| held == path)
    }

    pub fn remove(&mut self, path: &str) {
        self.order.retain(|held| held != path);
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// What a file's patch costs this reader: its bytes and lines.
pub fn cost(measure: &Measure<'_>) -> Used {
    Used {
        bytes: measure.bytes,
        lines: measure.lines,
    }
}

/// Charge a file's spliced patch in place of the patch it was admitted
/// with, on request like Load file: the hard ceilings and what this reader
/// has left still apply. On a refusal `used` is as it was.
pub fn charge(
    original: Used,
    spliced: &Measure<'_>,
    budget: &Budget,
    used: &mut Used,
) -> Admission {
    let mut without = Used {
        bytes: used.bytes.saturating_sub(original.bytes),
        lines: used.lines.saturating_sub(original.lines),
    };
    let decision = admit_on_request(spliced, budget, &mut without);
    if decision == Admission::Admit {
        *used = without;
    }
    decision
}

/// Whether a file could take even one more line than its patch has, asked
/// before the read: a reader with no room left sends no request.
pub fn has_room(original: &Measure<'_>, budget: &Budget, used: Used) -> bool {
    let bigger = Measure {
        bytes: original.bytes + 1,
        lines: original.lines + 1,
        ..original.clone()
    };
    charge(cost(original), &bigger, budget, &mut { used }) == Admission::Admit
}

/// A file that gives its lines back is charged its own patch again.
pub fn give_back(original: Used, spliced: Used, used: &mut Used) {
    used.bytes = used.bytes.saturating_sub(spliced.bytes) + original.bytes;
    used.lines = used.lines.saturating_sub(spliced.lines) + original.lines;
}

#[cfg(test)]
mod tests;
