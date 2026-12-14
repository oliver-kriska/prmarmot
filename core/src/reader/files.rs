//! The reader's file list: one entry per changed file, in the order the list
//! and the stream share (spec R10), with what the header says about it and
//! how the list is filtered and stepped through. Presentation-neutral; the
//! wording here is shared by both front ends (spec §5, owner C).

use super::admission::{Admission, Deferred, Withheld};
use super::patch::ChangeKind;
use std::collections::{HashMap, HashSet};

/// Whether a file's code is in the reader, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    /// Admitted and handed to the renderer.
    Shown,
    /// A header with Load file (soft limit or name pattern).
    Deferred(Deferred),
    /// A header with a reason and the browser route.
    Withheld(Withheld),
    /// Admitted, but the renderer could not read its patch.
    Unsupported,
}

impl From<Admission> for FileState {
    fn from(admission: Admission) -> Self {
        match admission {
            Admission::Admit => FileState::Shown,
            Admission::Defer(reason) => FileState::Deferred(reason),
            Admission::Withhold(reason) => FileState::Withheld(reason),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    /// The path before a rename or copy.
    pub former_path: Option<String>,
    pub kind: ChangeKind,
    pub additions: usize,
    pub deletions: usize,
    pub state: FileState,
    /// No hunks and not binary: a rename, copy, mode or empty-file change.
    pub metadata_only: bool,
    /// Only the file's mode changed.
    pub mode_changed: bool,
    /// Its blob, for Viewed marks ([`super::viewed`]); `None` when unknown.
    pub version: Option<String>,
}

impl FileEntry {
    /// The sentence a header shows in place of code, if any.
    pub fn note(&self) -> Option<String> {
        match self.state {
            FileState::Deferred(reason) => Some(reason.text().to_owned()),
            FileState::Withheld(reason) => Some(reason.text().to_owned()),
            FileState::Unsupported => Some(super::copy::UNSUPPORTED_PATCH.to_owned()),
            FileState::Shown if self.metadata_only => Some(metadata_note(self)),
            FileState::Shown => None,
        }
    }

    /// Load file is offered only where loading could succeed.
    pub fn loadable(&self) -> bool {
        matches!(self.state, FileState::Deferred(_))
    }
}

fn metadata_note(entry: &FileEntry) -> String {
    match (&entry.former_path, entry.kind) {
        (Some(former), ChangeKind::Renamed) => {
            format!("Renamed from {former}. No content changes.")
        }
        (Some(former), ChangeKind::Copied) => format!("Copied from {former}. No content changes."),
        _ if entry.mode_changed => FILE_MODE_CHANGED.to_owned(),
        _ => NO_CONTENT_CHANGES.to_owned(),
    }
}

pub const FILE_MODE_CHANGED: &str = "File permissions changed.";
pub const NO_CONTENT_CHANGES: &str = "No content changes.";

/// Added; Modified; Removed; Renamed; Copied.
pub fn kind_label(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "Added",
        ChangeKind::Modified => "Modified",
        ChangeKind::Removed => "Removed",
        ChangeKind::Renamed => "Renamed",
        ChangeKind::Copied => "Copied",
    }
}

/// "Renamed from {path}." for a header that also shows code.
pub fn former_path_text(entry: &FileEntry) -> Option<String> {
    let former = entry.former_path.as_ref()?;
    Some(match entry.kind {
        ChangeKind::Copied => format!("Copied from {former}."),
        _ => format!("Renamed from {former}."),
    })
}

/// "+12 −3", with a true minus sign; known counts only.
pub fn counts_text(additions: usize, deletions: usize) -> String {
    format!("+{additions} \u{2212}{deletions}")
}

/// Entries whose current or former full path contains `query`, ignoring
/// case (spec R12). An empty query keeps every entry. Indices are in list
/// order.
pub fn filter(entries: &[FileEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            query.is_empty()
                || entry.path.to_lowercase().contains(&query)
                || entry
                    .former_path
                    .as_ref()
                    .is_some_and(|former| former.to_lowercase().contains(&query))
        })
        .map(|(index, _)| index)
        .collect()
}

/// "No loaded files match “{query}”."
pub fn no_match_text(query: &str) -> String {
    format!("No loaded files match \u{201c}{}\u{201d}.", query.trim())
}

/// Previous/Next file in manifest order, without wrapping (spec R15).
/// `kept` limits destinations, never the starting position: marking the
/// current file Viewed can hide it under Unviewed only.
pub fn step(
    len: usize,
    current: Option<usize>,
    kept: Option<&[bool]>,
    forward: bool,
) -> Option<usize> {
    let matches = |&at: &usize| kept.is_none_or(|mask| mask.get(at) == Some(&true));
    if forward {
        (current.map_or(0, |at| at + 1)..len).find(matches)
    } else {
        (0..current.unwrap_or(len)).rfind(matches)
    }
}

/// A header-only diff for a file whose code is not in the reader, so the
/// renderer still lists it once, in order, under its own header (spec R10).
/// It carries no hunks and no counts of its own; the header shows the
/// entry's.
pub fn placeholder_diff(entry: &FileEntry) -> String {
    use super::comparison::git_path;
    let old = entry.former_path.as_deref().unwrap_or(&entry.path);
    let mut text = format!(
        "diff --git {} {}\n",
        git_path("a/", old),
        git_path("b/", &entry.path)
    );
    match entry.kind {
        ChangeKind::Added => {
            text.push_str("new file mode 100644\n--- /dev/null\n");
            text.push_str(&format!("+++ {}\n", git_path("b/", &entry.path)));
        }
        ChangeKind::Removed => {
            text.push_str("deleted file mode 100644\n");
            text.push_str(&format!("--- {}\n+++ /dev/null\n", git_path("a/", old)));
        }
        kind => {
            if old != entry.path {
                let verb = if kind == ChangeKind::Copied {
                    "copy"
                } else {
                    "rename"
                };
                text.push_str(&format!(
                    "{verb} from {}\n{verb} to {}\n",
                    git_path("", old),
                    git_path("", &entry.path)
                ));
            }
            text.push_str(&format!(
                "--- {}\n+++ {}\n",
                git_path("a/", old),
                git_path("b/", &entry.path)
            ));
        }
    }
    text
}

/// The file name at the end of a path, for a narrow list.
pub fn short_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Stem characters kept before the extension when a name is cut in the
/// middle (hub 1302): enough to tell `packed.rs` from `packed.stderr`, and
/// `ice.rs` from `ice.stderr`, with the name's end in view.
pub const NAME_TAIL_STEM_CHARS: usize = 4;
/// The longest tail a cut keeps: a long extension keeps only its end.
pub const MAX_NAME_TAIL_CHARS: usize = 16;

/// A file name split where a narrow list may cut it (hub 1302, Amp): the
/// front is cut at its end by drawn width; the tail (the extension and the
/// last few characters of the stem) is always drawn whole, so two names
/// that differ only at their end stay apart. A name too short to need a
/// cut, or with no extension, is all front. A leading dot is not an
/// extension (`.gitignore`).
pub fn name_cut(name: &str) -> (&str, &str) {
    let chars = name.chars().count();
    let ext_start = name
        .char_indices()
        .rev()
        .find(|(_, c)| *c == '.')
        .map(|(ix, _)| ix)
        .filter(|ix| *ix > 0);
    let Some(ext_start) = ext_start else {
        return (name, "");
    };
    let ext_chars = name[ext_start..].chars().count();
    let tail_chars = (ext_chars + NAME_TAIL_STEM_CHARS).min(MAX_NAME_TAIL_CHARS);
    // The front keeps at least one character, or nothing is cut.
    if chars <= tail_chars + 1 {
        return (name, "");
    }
    let split = name
        .char_indices()
        .nth(chars - tail_chars)
        .map_or(name.len(), |(ix, _)| ix);
    (&name[..split], &name[split..])
}

/// The ellipsis a cut name shows where its middle was.
pub const NAME_ELLIPSIS: &str = "\u{2026}";

/// A file name as drawn in `budget` (hub 1302): whole when it fits;
/// otherwise the front of `name_cut` cut short, an ellipsis, and the tail
/// whole. `width` measures drawn text, so the cut follows the font, not a
/// character count. A name with no tail is cut at its end. When not even
/// the ellipsis and the tail fit, they are drawn anyway (the cell clips).
pub fn fit_name(name: &str, budget: f32, width: impl Fn(&str) -> f32) -> String {
    if width(name) <= budget {
        return name.to_owned();
    }
    let (front, tail) = name_cut(name);
    let with = |n: usize| -> String {
        let end = front
            .char_indices()
            .nth(n)
            .map_or(front.len(), |(ix, _)| ix);
        format!("{}{NAME_ELLIPSIS}{tail}", &front[..end])
    };
    // The longest prefix of the front that fits: widths grow with it.
    let (mut lo, mut hi) = (0usize, front.chars().count());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&with(mid)) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    with(lo)
}

/// The folders the rail and the header both show beside a file's name
/// (hub 1215, Amp's rule): for a name listed more than once, the folder
/// where this path parts from the rival it shares most with, extended to
/// the left only while two labels of that name would still read the same
/// (review b8ef629 #6: `lib/f.rs` and `lib/lib/f.rs` read `lib` and
/// `lib/lib`, and a rival that parts early never widens the label to the
/// whole directory). A name listed once shows its own folder; a file at
/// the root shows nothing. The full path stays in the tooltip, the
/// accessible name and path search.
pub fn distinguishing_parent<'a>(path: &'a str, listed: &[&'a str]) -> &'a str {
    let name = short_name(path);
    let mut group: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|other| *other != path && short_name(other) == name)
        .collect();
    group.insert(0, path);
    let mut unique: Vec<&str> = Vec::with_capacity(group.len());
    for each in group {
        if !unique.contains(&each) {
            unique.push(each);
        }
    }
    group_labels(&unique)[0]
}

/// Labels for paths that share one file name, in order. The paths are
/// distinct (both callers drop repeats), so their folder lists are too.
/// Near-linear in the group (review 0c5ed7a L3: 3,000 `package.json`
/// took a second in a debug build): a path's closest rival is beside it
/// in sorted order, and a label collides when the paths giving it differ.
fn group_labels<'a>(group: &[&'a str]) -> Vec<&'a str> {
    let dirs: Vec<Option<&str>> = group
        .iter()
        .map(|path| path.rsplit_once('/').map(|(dir, _)| dir))
        .collect();
    let split: Vec<Vec<&str>> = dirs
        .iter()
        .map(|dir| dir.map_or_else(Vec::new, |dir| dir.split('/').collect()))
        .collect();
    // Each label is folders `from..=to`: `to` is where the path parts
    // from the rival it shares most with (its own last folder at most).
    let shared = closest_rivals(&split);
    let mut spans: Vec<(usize, usize)> = split
        .iter()
        .zip(shared)
        .map(|(mine, shared)| {
            let last = mine.len().saturating_sub(1);
            let parts_at = shared.unwrap_or(last).min(last);
            (parts_at, parts_at)
        })
        .collect();
    let label = |i: usize, spans: &[(usize, usize)]| -> &'a str {
        dirs[i].map_or("", |dir| folders(dir, spans[i].0, spans[i].1))
    };
    // Widen colliding labels leftwards, one folder a round; bounded by the
    // deepest path, so it always ends.
    let depth = split.iter().map(Vec::len).max().unwrap_or(0);
    for _ in 0..depth {
        let labels: Vec<&str> = (0..group.len()).map(|i| label(i, &spans)).collect();
        // A label collides when two paths with different folders give it.
        let mut first: HashMap<&str, usize> = HashMap::with_capacity(labels.len());
        let mut collides: HashSet<&str> = HashSet::new();
        for (i, text) in labels.iter().enumerate() {
            match first.get(text) {
                Some(&j) if split[j] != split[i] => {
                    collides.insert(text);
                }
                Some(_) => {}
                None => {
                    first.insert(text, i);
                }
            }
        }
        let mut widened = false;
        for i in 0..group.len() {
            if collides.contains(labels[i]) && spans[i].0 > 0 {
                spans[i].0 -= 1;
                widened = true;
            }
        }
        if !widened {
            break;
        }
    }
    (0..group.len()).map(|i| label(i, &spans)).collect()
}

/// For each folder list, the most leading folders it shares with any
/// other, different list (`None` when there is none). Sorted, a list's
/// longest shared start is with its nearest different neighbour.
fn closest_rivals(split: &[Vec<&str>]) -> Vec<Option<usize>> {
    let common = |a: &[&str], b: &[&str]| a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let mut order: Vec<usize> = (0..split.len()).collect();
    order.sort_by(|&a, &b| split[a].cmp(&split[b]));
    let mut out = vec![None; split.len()];
    for (at, &i) in order.iter().enumerate() {
        let mine = &split[i];
        let before = order[..at].iter().rev().find(|&&j| split[j] != *mine);
        let after = order[at + 1..].iter().find(|&&j| split[j] != *mine);
        out[i] = before
            .into_iter()
            .chain(after)
            .map(|&j| common(mine, &split[j]))
            .max();
    }
    out
}

/// Folders `from..=to` of `dir`, as a slice of it.
fn folders(dir: &str, from: usize, to: usize) -> &str {
    let starts = std::iter::once(0).chain(dir.match_indices('/').map(|(ix, _)| ix + 1));
    let ends = dir
        .match_indices('/')
        .map(|(ix, _)| ix)
        .chain(std::iter::once(dir.len()));
    match (starts.clone().nth(from), ends.clone().nth(to)) {
        (Some(begin), Some(end)) if begin <= end => &dir[begin..end],
        _ => dir,
    }
}

/// [`distinguishing_parent`] for every listed path at once, in order:
/// each path is compared only with the paths sharing its name, so a
/// listing costs one pass, not one pass per header.
pub fn distinguishing_parents<'a>(paths: &[&'a str]) -> Vec<&'a str> {
    // Each name's distinct paths, in first-listed order.
    let mut seen: HashSet<&str> = HashSet::with_capacity(paths.len());
    let mut by_name: HashMap<&str, Vec<&'a str>> = HashMap::new();
    for path in paths {
        if seen.insert(path) {
            by_name.entry(short_name(path)).or_default().push(path);
        }
    }
    let mut label_of: HashMap<&str, &'a str> = HashMap::with_capacity(seen.len());
    for group in by_name.values() {
        label_of.extend(group.iter().copied().zip(group_labels(group)));
    }
    paths.iter().map(|path| label_of[path]).collect()
}

#[cfg(test)]
mod tests {

    /// Hub 1302: a name is cut to its drawn width, keeping its tail whole;
    /// wide glyphs leave room for fewer; a fitting name is left alone.
    #[test]
    fn a_name_is_cut_by_drawn_width() {
        let mono = |s: &str| s.chars().count() as f32 * 7.;
        let rs = "proc_macro_generated_packed.rs";
        let stderr = "proc_macro_generated_packed.stderr";
        assert_eq!(fit_name(rs, 300., mono), rs);
        // 20 glyphs of room: the tail (7) and the ellipsis (1) leave 12.
        assert_eq!(fit_name(rs, 140., mono), "proc_macro_g\u{2026}cked.rs");
        assert_eq!(fit_name(stderr, 140., mono), "proc_mac\u{2026}cked.stderr");
        assert_ne!(fit_name(rs, 140., mono), fit_name(stderr, 140., mono));
        // A wider font fits fewer front glyphs, never fewer tail ones.
        let wide_m = |s: &str| {
            s.chars()
                .map(|c| if c == 'm' { 14. } else { 7. })
                .sum::<f32>()
        };
        let cut = fit_name(rs, 140., wide_m);
        assert!(cut.ends_with("\u{2026}cked.rs"), "{cut}");
        assert!(wide_m(&cut) <= 140.);
        assert!(cut.len() < fit_name(rs, 140., mono).len());
        // No tail: cut at the end.
        assert_eq!(
            fit_name("Makefile_of_some_length", 70., mono),
            "Makefile_\u{2026}"
        );
        // Too narrow even for the tail: ellipsis and tail, clipped by the cell.
        assert_eq!(fit_name(rs, 21., mono), "\u{2026}cked.rs");
    }

    /// Hub 1302: the two names Amp saw cut alike keep their different ends;
    /// the cut is by characters, never inside one; short names, dotfiles and
    /// names without an extension are not split; a long extension keeps its
    /// end only.
    #[test]
    fn a_cut_name_keeps_its_end() {
        assert_eq!(
            name_cut("proc_macro_generated_packed.rs"),
            ("proc_macro_generated_pa", "cked.rs")
        );
        assert_eq!(
            name_cut("proc_macro_generated_packed.stderr"),
            ("proc_macro_generated_pa", "cked.stderr")
        );
        assert_eq!(name_cut("lib.rs"), ("lib.rs", ""));
        assert_eq!(name_cut("main.rs"), ("main.rs", ""));
        assert_eq!(name_cut("driver.rs"), ("dr", "iver.rs"));
        assert_eq!(name_cut(".gitignore"), (".gitignore", ""));
        assert_eq!(name_cut("Makefile"), ("Makefile", ""));
        assert_eq!(
            name_cut("naïve_ünïcode_näme.rs"),
            ("naïve_ünïcode_", "näme.rs")
        );
        assert_eq!(
            name_cut("x.averyveryverylongextension"),
            ("x.averyveryv", "erylongextension")
        );
        for name in [
            "proc_macro_generated_packed.rs",
            "naïve_ünïcode_näme.rs",
            "a.b",
            "ab.cd",
        ] {
            let (front, tail) = name_cut(name);
            assert_eq!(format!("{front}{tail}"), name);
            assert!(tail.chars().count() <= MAX_NAME_TAIL_CHARS);
        }
    }
    use super::*;

    /// The quadratic rule before review 0c5ed7a L3, kept to check the
    /// faster one gives exactly its labels.
    fn group_labels_before<'a>(group: &[&'a str]) -> Vec<&'a str> {
        let dirs: Vec<Option<&str>> = group
            .iter()
            .map(|path| path.rsplit_once('/').map(|(dir, _)| dir))
            .collect();
        let split: Vec<Vec<&str>> = dirs
            .iter()
            .map(|dir| dir.map_or_else(Vec::new, |dir| dir.split('/').collect()))
            .collect();
        // Each label is folders `from..=to`: `to` is where the path parts
        // from the rival it shares most with (its own last folder at most).
        let mut spans: Vec<(usize, usize)> = split
            .iter()
            .enumerate()
            .map(|(i, mine)| {
                let last = mine.len().saturating_sub(1);
                let parts_at = split
                    .iter()
                    .enumerate()
                    .filter(|(j, theirs)| *j != i && **theirs != *mine)
                    .map(|(_, theirs)| {
                        mine.iter()
                            .zip(theirs.iter().filter(|f| !f.is_empty()))
                            .take_while(|(a, b)| *a == *b)
                            .count()
                    })
                    .max()
                    .unwrap_or(last);
                (parts_at.min(last), parts_at.min(last))
            })
            .collect();
        let label = |i: usize, spans: &[(usize, usize)]| -> &'a str {
            dirs[i].map_or("", |dir| folders(dir, spans[i].0, spans[i].1))
        };
        // Widen colliding labels leftwards, one folder a round; bounded by the
        // deepest path, so it always ends.
        let depth = split.iter().map(Vec::len).max().unwrap_or(0);
        for _ in 0..depth {
            let labels: Vec<&str> = (0..group.len()).map(|i| label(i, &spans)).collect();
            let mut widened = false;
            for i in 0..group.len() {
                let collides = (0..group.len())
                    .any(|j| j != i && labels[j] == labels[i] && split[j] != split[i]);
                if collides && spans[i].0 > 0 {
                    spans[i].0 -= 1;
                    widened = true;
                }
            }
            if !widened {
                break;
            }
        }
        (0..group.len()).map(|i| label(i, &spans)).collect()
    }

    /// Review 0c5ed7a L3: the same labels as before, on groups with
    /// shared starts, nested folders, a root file, and repeats of a
    /// folder name at different depths.
    #[test]
    fn faster_labels_match_the_quadratic_rule() {
        let mut groups: Vec<Vec<String>> = vec![
            vec!["f.rs".into(), "lib/f.rs".into(), "lib/lib/f.rs".into()],
            vec![
                "a/b/c/f.rs".into(),
                "a/b/d/f.rs".into(),
                "x/b/c/f.rs".into(),
            ],
            vec![
                "src/f.rs".into(),
                "src/src/f.rs".into(),
                "src/src/src/f.rs".into(),
            ],
        ];
        let folders = ["a", "b", "src", "lib", "a-b", "B"];
        let mut seed = 7u32;
        for size in [2, 3, 5, 8, 13, 40] {
            for _ in 0..30 {
                let mut group = Vec::new();
                while group.len() < size {
                    let mut path = String::new();
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    for d in 0..(seed >> 16) % 5 {
                        let pick = ((seed >> (d * 3)) as usize) % folders.len();
                        path.push_str(folders[pick]);
                        path.push('/');
                    }
                    path.push_str("package.json");
                    if !group.contains(&path) {
                        group.push(path);
                    }
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                }
                groups.push(group);
            }
        }
        for group in &groups {
            let paths: Vec<&str> = group.iter().map(String::as_str).collect();
            assert_eq!(
                group_labels(&paths),
                group_labels_before(&paths),
                "{paths:?}"
            );
        }
        // Only a path with an empty folder name (never sent by the forge)
        // reads differently: `/a/f.rs` is now `/a`, where the old rule
        // gave it the root file's empty label.
        assert_eq!(
            group_labels(&["/a/f.rs", "a/f.rs", "a//f.rs", "/f.rs"]),
            ["/a", "a", "a/", ""]
        );
        // The batch form keeps repeats and order.
        let listed = ["a/f.rs", "b/f.rs", "a/f.rs", "g.rs"];
        assert_eq!(distinguishing_parents(&listed), ["a", "b", "a", ""]);
    }

    /// Review b8ef629 #6: a path whose folders begin a rival's no longer
    /// reads the same as it, and a rival that parts early no longer widens
    /// the label to the whole directory.
    #[test]
    fn labels_tell_nested_twins_apart_and_stay_short() {
        let nested = ["lib/f.rs", "lib/lib/f.rs"];
        assert_eq!(distinguishing_parents(&nested), ["lib", "lib/lib"]);
        let modules = ["x/mod.rs", "x/x/mod.rs"];
        assert_eq!(distinguishing_parents(&modules), ["x", "x/x"]);
        let spread = ["a/b/c/d/e/g/f.rs", "z/f.rs", "a/b/c/d/e/h/f.rs"];
        assert_eq!(distinguishing_parents(&spread), ["g", "z", "h"]);
        for (i, path) in spread.iter().enumerate() {
            assert_eq!(
                distinguishing_parent(path, &spread),
                distinguishing_parents(&spread)[i]
            );
        }
    }

    /// Review nit (11fc2f9): the headers' parents come from one pass over
    /// the listing, and say what the per-path rule says.
    #[test]
    fn every_parent_at_once_matches_each_alone() {
        let listed = [
            "src/a/mod.rs",
            "src/b/mod.rs",
            "lib/x/b/mod.rs",
            "README.md",
            "docs/README.md",
            "src/one.rs",
        ];
        let each: Vec<&str> = listed
            .iter()
            .map(|p| distinguishing_parent(p, &listed))
            .collect();
        assert_eq!(distinguishing_parents(&listed), each);
    }

    #[test]
    fn a_header_shows_the_folder_that_tells_a_file_apart() {
        let listed = [
            "core/src/reader/copy.rs",
            "src/reader/copy.rs",
            "src/app.rs",
            "core/src/lib.rs",
            "local/src/lib.rs",
            "a/x/mod.rs",
            "b/x/mod.rs",
            "README.md",
        ];
        let parent = |p| distinguishing_parent(p, &listed);
        assert_eq!(parent("src/app.rs"), "src", "unique name: its own folder");
        assert_eq!(parent("README.md"), "", "at the root");
        // Hub 1215 (Amp): the first folder that differs after the common
        // prefix, not the trailing ones.
        assert_eq!(parent("core/src/lib.rs"), "core");
        assert_eq!(parent("local/src/lib.rs"), "local");
        assert_eq!(parent("core/src/reader/copy.rs"), "core");
        assert_eq!(parent("src/reader/copy.rs"), "src");
        assert_eq!(parent("a/x/mod.rs"), "a");
        // A name listed once more at the root needs no extra folder.
        assert_eq!(
            distinguishing_parent("lib/a.rs", &["lib/a.rs", "a.rs"]),
            "lib"
        );
    }

    /// Hub 1215: rust-lang/rust#164952's 17 files. Each duplicate name
    /// keeps the first folder that differs after the common prefix, so the
    /// three simd.rs name their backends; a collision that remains takes
    /// the next folders, and only there.
    #[test]
    fn duplicate_names_show_where_each_parts_from_its_closest_rival() {
        let listed = [
            "compiler/rustc_codegen_cranelift/src/intrinsics/simd.rs",
            "compiler/rustc_codegen_gcc/src/builder.rs",
            "compiler/rustc_codegen_gcc/src/intrinsic/simd.rs",
            "compiler/rustc_codegen_llvm/src/builder.rs",
            "compiler/rustc_codegen_llvm/src/intrinsic.rs",
            "compiler/rustc_const_eval/src/interpret/intrinsics/simd.rs",
            "compiler/rustc_const_eval/src/interpret/machine.rs",
            "compiler/rustc_hir_analysis/src/check/intrinsic.rs",
            "compiler/rustc_span/src/symbol.rs",
            "library/core/src/intrinsics/simd/mod.rs",
            "src/tools/miri/src/machine.rs",
            "src/tools/miri/tests/pass/float.rs",
            "src/tools/miri/tests/pass/intrinsics/portable-simd.rs",
            "src/tools/miri/tests/utils/float.rs",
            "src/tools/miri/tests/utils/mod.rs",
            "tests/ui/simd/intrinsic/generic-arithmetic-algebraic-pass.rs",
            "tests/ui/simd/intrinsic/generic-arithmetic-pass.rs",
        ];
        assert_eq!(
            distinguishing_parents(&listed),
            [
                "rustc_codegen_cranelift",
                "rustc_codegen_gcc",
                "rustc_codegen_gcc",
                "rustc_codegen_llvm",
                "rustc_codegen_llvm",
                "rustc_const_eval",
                "compiler",
                "rustc_hir_analysis",
                "src",
                "library",
                "src",
                "pass",
                "intrinsics",
                "utils",
                "src",
                "intrinsic",
                "intrinsic",
            ]
        );
        // Each label is the folder where the path parts from its closest
        // rival (review b8ef629 #6); twins inside one folder read alike
        // only if nothing tells them apart, which widens them leftwards.
        let nested = [
            "a/x/p/f.rs",
            "a/x/q/f.rs",
            "a/y/p/f.rs",
            "lib/g.rs",
            "lib/x/g.rs",
        ];
        assert_eq!(distinguishing_parents(&nested), ["p", "q", "y", "lib", "x"]);
    }

    fn entry(path: &str, former: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: former.map(str::to_owned),
            kind: if former.is_some() {
                ChangeKind::Renamed
            } else {
                ChangeKind::Modified
            },
            additions: 3,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: None,
        }
    }

    #[test]
    fn the_filter_matches_current_or_former_paths_ignoring_case() {
        let list = vec![
            entry("src/Retry.rs", None),
            entry("src/net/client.rs", Some("src/http/Client.rs")),
            entry("README.md", None),
        ];
        assert_eq!(filter(&list, "retry"), vec![0]);
        assert_eq!(filter(&list, "HTTP/"), vec![1]);
        assert_eq!(filter(&list, "  "), vec![0, 1, 2]);
        assert!(filter(&list, "nothing").is_empty());
        assert_eq!(no_match_text(" x "), "No loaded files match “x”.");
    }

    #[test]
    fn stepping_stops_at_the_ends() {
        assert_eq!(step(3, None, None, true), Some(0));
        assert_eq!(step(3, None, None, false), Some(2));
        assert_eq!(step(3, Some(2), None, true), None);
        assert_eq!(step(3, Some(0), None, false), None);
        assert_eq!(step(3, Some(1), None, true), Some(2));
        assert_eq!(step(0, None, None, true), None);
    }

    #[test]
    fn stepping_skips_filtered_files_even_when_the_current_file_is_hidden() {
        let kept = [false, true, false, false, true, false];
        let next = |current, forward| step(kept.len(), current, Some(&kept), forward);
        assert_eq!(next(None, true), Some(1));
        assert_eq!(next(None, false), Some(4));
        assert_eq!(next(Some(1), false), None);
        assert_eq!(next(Some(4), true), None);
        assert_eq!(next(Some(1), true), Some(4));
        assert_eq!(next(Some(4), false), Some(1));
        assert_eq!(next(Some(2), true), Some(4));
        assert_eq!(next(Some(2), false), Some(1));
        for forward in [false, true] {
            assert_eq!(step(3, Some(1), Some(&[false; 3]), forward), None);
        }
    }

    #[test]
    fn a_header_says_why_code_is_missing_and_never_offers_a_futile_load() {
        let mut held = entry("Cargo.lock", None);
        held.state = FileState::Deferred(Deferred::Lockfile);
        assert_eq!(
            held.note().as_deref(),
            Some("Lockfile. Changes are hidden.")
        );
        assert!(held.loadable());
        held.state = FileState::Withheld(Withheld::Binary);
        assert_eq!(held.note().as_deref(), Some("Binary file. No text diff."));
        assert!(!held.loadable());

        let mut moved = entry("b.rs", Some("a.rs"));
        moved.metadata_only = true;
        assert_eq!(
            moved.note().as_deref(),
            Some("Renamed from a.rs. No content changes.")
        );
        let mut mode = entry("run.sh", None);
        mode.metadata_only = true;
        mode.mode_changed = true;
        assert_eq!(mode.note().as_deref(), Some(FILE_MODE_CHANGED));
        assert_eq!(entry("x", None).note(), None);
        assert_eq!(counts_text(12, 3), "+12 −3");
        assert_eq!(short_name("a/b/c.rs"), "c.rs");
    }

    #[test]
    fn a_placeholder_reads_back_as_the_same_file_without_code() {
        use crate::reader::patch::scan;
        let mut cases = vec![entry("src/a b.rs", None), entry("new.rs", Some("old.rs"))];
        let mut added = entry("dir/q\"uote.rs", None);
        added.kind = ChangeKind::Added;
        cases.push(added);
        let mut removed = entry("gone.rs", None);
        removed.kind = ChangeKind::Removed;
        cases.push(removed);
        for case in cases {
            let text = placeholder_diff(&case);
            let scanned = scan(&text);
            assert_eq!(scanned.len(), 1, "{text}");
            assert_eq!(scanned[0].path, case.path, "{text}");
            assert_eq!(scanned[0].kind, case.kind, "{text}");
            assert!(!scanned[0].has_hunks);
        }
    }
}
