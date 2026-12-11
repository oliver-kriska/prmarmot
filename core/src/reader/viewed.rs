//! Viewed marks (Oliver, 2026-12-09): like GitHub's "Viewed", a file the
//! reader marks stays folded until its content changes. The marks are
//! local, never sent to GitHub, and kept with the reading place, so its
//! 32-place / 30-day retention, Forget and Clear apply to them too.
//!
//! A mark is `{path digest}.{version}`: the first 24 hex digits of the
//! path's SHA-256 and the first 16 of the file's blob (the new side's, the
//! old side's for a removed file). No path is stored. A mark holds only
//! while the file's blob still matches; an unknown blob never counts as
//! the same (as for places, R40).

use std::collections::HashSet;

use super::anchor::{hex, sha256};

/// Marks kept per pull request, marks and unchecks together. Over it,
/// marking is refused with words rather than silently dropping the oldest
/// mark (which would unfold a file the reader already put away).
///
/// 1,000 since a folder can be marked in one step: 300 files of one folder
/// must fit. A mark is 44 bytes in the reading file, so 32 places at this
/// bound stay under [`super::place::MAX_READING_BYTES`]. A build from
/// before (100 marks, 512 KiB) reading a newer file: over 512 KiB it
/// leaves the file untouched and keeps this session's places only; under
/// it, each place keeps its first 100 marks, unchecks only in the room
/// left, and its next save writes the file back cut to that.
pub const MAX_VIEWED_FILES: usize = 1000;
const DIGEST_HEX: usize = 24;
const VERSION_HEX: usize = 16;
/// The shortest blob abbreviation git writes.
const MIN_VERSION_HEX: usize = 7;

/// A path's digest as marks store it.
pub fn digest(path: &str) -> String {
    let mut full = hex(&sha256(path.as_bytes()));
    full.truncate(DIGEST_HEX);
    full
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A blob id worth trusting: long enough, hex, and not all zeros.
fn blob(id: &str) -> Option<&str> {
    (id.len() >= MIN_VERSION_HEX && is_hex(id) && id.bytes().any(|b| b != b'0')).then_some(id)
}

/// The mark for a file at a version; `None` without a usable version.
pub fn mark(path: &str, version: Option<&str>) -> Option<String> {
    let version = blob(version?)?;
    let short = &version[..version.len().min(VERSION_HEX)];
    Some(format!("{}.{}", digest(path), short.to_ascii_lowercase()))
}

/// A stored mark is well-formed.
pub fn valid(mark: &str) -> bool {
    mark.split_once('.').is_some_and(|(d, v)| {
        d.len() == DIGEST_HEX
            && is_hex(d)
            && (MIN_VERSION_HEX..=VERSION_HEX).contains(&v.len())
            && is_hex(v)
    })
}

/// The version a file has for Viewed, from an `index a..b` pair: the new
/// blob, or the old one for a removed file. All-zero ids are no blob.
pub fn version_from_index(pair: &str, removed: bool) -> Option<String> {
    let (old, new) = pair.split_whitespace().next()?.split_once("..")?;
    blob(if removed { old } else { new }).map(str::to_owned)
}

/// What a saved mark says about a listed file now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// Marked at this version: it stays viewed.
    Viewed,
    /// Marked, but the version differs or is unknown: the mark is lost and
    /// the header says so.
    Changed,
}

/// Look up `path` among the saved marks.
pub fn reconcile(saved: &[String], path: &str, version: Option<&str>) -> Option<Saved> {
    let wanted = digest(path);
    let stored = saved
        .iter()
        .find_map(|m| m.split_once('.').filter(|(d, _)| *d == wanted))?
        .1;
    let same = version
        .and_then(blob)
        .is_some_and(|now| same_version(stored, now));
    Some(if same { Saved::Viewed } else { Saved::Changed })
}

/// Two abbreviations of one blob: equal over the shorter (git writes 7+
/// hex, a paged list's sha is cut to 16), case aside.
fn same_version(a: &str, b: &str) -> bool {
    let n = a.len().min(b.len());
    a[..n].eq_ignore_ascii_case(&b[..n])
}

/// Two marks for one file at one version, whatever length each version was
/// written at (Q5).
fn same_mark(a: &str, b: &str) -> bool {
    match (a.split_once('.'), b.split_once('.')) {
        (Some((da, va)), Some((db, vb))) => da == db && same_version(va, vb),
        _ => false,
    }
}

/// The marks to save: the live ones, then saved marks for files this
/// reader does not list (pages not fetched yet), at most
/// [`MAX_VIEWED_FILES`].
pub fn merge(live: &[String], saved: &[String], listed: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let unlisted = saved
        .iter()
        .filter(|m| m.split_once('.').is_some_and(|(d, _)| !listed.contains(d)));
    live.iter()
        .chain(unlisted)
        .filter(|m| valid(m) && seen.insert(m.split_once('.').map(|(d, _)| d.to_owned())))
        .take(MAX_VIEWED_FILES)
        .cloned()
        .collect()
}

/// GitHub's own Viewed marks seed the reader's (hub 1166): a listed file
/// with a known version, GitHub says VIEWED, and no local decision yet,
/// meaning no mark of ours for it at any version and no local uncheck at
/// this version. Returns at most [`MAX_VIEWED_FILES`] marks to tick. They
/// are not saved, so they never count against the saved marks and
/// unchecks (review 11fc2f9 S5). Nothing is ever sent back.
pub fn seed(
    on_github: &[String],
    files: &[(&str, Option<&str>)],
    marks: &[String],
    unviewed: &[String],
) -> Vec<String> {
    let on_github: HashSet<&str> = on_github.iter().map(String::as_str).collect();
    let digest_of = |m: &String| m.split_once('.').map(|(d, _)| d.to_owned());
    let decided: HashSet<String> = marks.iter().filter_map(digest_of).collect();
    files
        .iter()
        .filter(|(path, _)| on_github.contains(path))
        .filter_map(|(path, version)| mark(path, *version))
        .filter(|m| {
            !unviewed.iter().any(|u| same_mark(u, m))
                && digest_of(m).is_some_and(|d| !decided.contains(&d))
        })
        .take(MAX_VIEWED_FILES)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Q5: an uncheck saved from the whole diff (git's 7-hex abbreviation)
    /// still holds against GitHub's mark when the pull request later opens
    /// paged (its sha cut to 16 hex), and the other way round.
    #[test]
    fn an_uncheck_holds_whatever_length_the_version_was_written_at() {
        let full = "abcdef0123456789abcdef0123456789abcdef01";
        for (then, now) in [(&full[..7], full), (full, &full[..7])] {
            let unviewed = [mark("a.rs", Some(then)).unwrap()];
            assert!(
                seed(&["a.rs".into()], &[("a.rs", Some(now))], &[], &unviewed).is_empty(),
                "{then} then, {now} now"
            );
        }
        // A different blob is a new version: GitHub's mark seeds it.
        let unviewed = [mark("a.rs", Some("1234567")).unwrap()];
        assert_eq!(
            seed(&["a.rs".into()], &[("a.rs", Some(full))], &[], &unviewed).len(),
            1
        );
    }

    #[test]
    fn github_seeds_only_files_without_a_local_decision() {
        let new = "1111111111111111111111111111111111111111";
        let old = "2222222222222222222222222222222222222222";
        let github: Vec<String> = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "gone.rs"]
            .map(String::from)
            .into();
        let files = [
            ("a.rs", Some(new)),
            ("b.rs", Some(new)),
            ("c.rs", Some(new)),
            ("d.rs", Some(new)),
            ("e.rs", None),
            ("f.rs", Some(new)),
        ];
        let marks = vec![mark("b.rs", Some(old)).unwrap()];
        let unviewed = vec![
            mark("c.rs", Some(new)).unwrap(),
            mark("d.rs", Some(old)).unwrap(),
        ];
        let seeded = seed(&github, &files, &marks, &unviewed);
        // a: no decision. b: our own mark wins (reconcile judges it).
        // c: unchecked at this version. d: unchecked at an older one, so
        // GitHub's newer VIEWED seeds. e: no version. f: not viewed on
        // GitHub. gone: not listed.
        assert_eq!(
            seeded,
            [
                mark("a.rs", Some(new)).unwrap(),
                mark("d.rs", Some(new)).unwrap()
            ]
        );
        // Seeds are not saved (S5): a full saved list never stops them,
        // and they keep their own bound.
        let full: Vec<String> = (2..MAX_VIEWED_FILES - 1)
            .map(|ix| mark(&format!("x{ix}.rs"), Some(old)).unwrap())
            .chain(marks.iter().cloned())
            .collect();
        assert_eq!(full.len() + unviewed.len(), MAX_VIEWED_FILES);
        assert_eq!(seed(&github, &files, &full, &unviewed), seeded);
        let many: Vec<String> = (0..MAX_VIEWED_FILES + 5)
            .map(|ix| format!("m{ix}.rs"))
            .collect();
        let listed: Vec<(&str, Option<&str>)> =
            many.iter().map(|path| (path.as_str(), Some(new))).collect();
        assert_eq!(seed(&many, &listed, &[], &[]).len(), MAX_VIEWED_FILES);
    }

    const BLOB: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_mark_names_the_path_by_digest_and_the_file_by_its_blob() {
        let m = mark("src/lib.rs", Some(BLOB)).unwrap();
        assert_eq!(m.len(), DIGEST_HEX + 1 + VERSION_HEX);
        assert!(!m.contains("lib"), "no path is stored: {m}");
        assert!(m.ends_with(".0123456789abcdef"));
        assert!(valid(&m));
        assert_eq!(digest("src/lib.rs"), m[..DIGEST_HEX]);
        assert_ne!(digest("src/lib.rs"), digest("src/main.rs"));
        assert_eq!(mark("src/lib.rs", None), None, "no version, no mark");
        assert_eq!(mark("src/lib.rs", Some("abc")), None, "too short to trust");
        for bad in [
            "",
            "x.y",
            "zz.0123456",
            &format!("{}.{}", "a".repeat(24), "g".repeat(7)),
        ] {
            assert!(!valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_version_is_the_new_blob_or_the_old_one_for_a_removed_file() {
        assert_eq!(
            version_from_index("1111111..2222222", false).as_deref(),
            Some("2222222")
        );
        assert_eq!(
            version_from_index("1111111..0000000", true).as_deref(),
            Some("1111111")
        );
        assert_eq!(
            version_from_index("0000000..3333333", false).as_deref(),
            Some("3333333")
        );
        assert_eq!(version_from_index("1111111..0000000", false), None);
        assert_eq!(version_from_index("nonsense", false), None);
    }

    #[test]
    fn a_mark_holds_only_while_the_blob_matches() {
        let saved = vec![mark("a.rs", Some(BLOB)).unwrap()];
        assert_eq!(reconcile(&saved, "a.rs", Some(BLOB)), Some(Saved::Viewed));
        // An abbreviation of the same blob is the same file.
        assert_eq!(
            reconcile(&saved, "a.rs", Some("0123456789")),
            Some(Saved::Viewed)
        );
        assert_eq!(
            reconcile(&saved, "a.rs", Some("fedcba98765")),
            Some(Saved::Changed)
        );
        assert_eq!(
            reconcile(&saved, "a.rs", None),
            Some(Saved::Changed),
            "unknown is not same"
        );
        assert_eq!(reconcile(&saved, "b.rs", Some(BLOB)), None);
    }

    #[test]
    fn saving_keeps_marks_for_unlisted_files_and_stops_at_the_cap() {
        let a = mark("a.rs", Some(BLOB)).unwrap();
        let b = mark("b.rs", Some(BLOB)).unwrap();
        let c = mark("c.rs", Some(BLOB)).unwrap();
        // b is listed and no longer marked; c is on a page not fetched.
        let listed: HashSet<String> = [digest("a.rs"), digest("b.rs")].into();
        assert_eq!(
            merge(std::slice::from_ref(&a), &[b, c.clone()], &listed),
            vec![a.clone(), c]
        );
        let many: Vec<String> = (0..MAX_VIEWED_FILES + 5)
            .map(|n| mark(&format!("f{n}"), Some(BLOB)).unwrap())
            .collect();
        assert_eq!(merge(&many, &[], &HashSet::new()).len(), MAX_VIEWED_FILES);
        // A duplicate is kept once.
        assert_eq!(
            merge(
                &[a.clone(), a.clone()],
                std::slice::from_ref(&a),
                &HashSet::new()
            ),
            vec![a]
        );
    }
}
