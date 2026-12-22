//! Views GitHub could not answer at full pages, remembered between
//! `prmarmot-cli` runs. GitHub cuts a GraphQL request off at about ten
//! seconds; a view that hit that once is asked again at 30 rows, then at 15
//! (Oliver, 2026-12-10), and the app keeps asking small for as long as it
//! runs. A one-shot CLI run would start at 60 rows every time and pay the
//! timeout before the retry, so it reads and records the fallback here, for
//! an hour.
//!
//! The file maps a view's key to when GitHub last gave up on it: 30 rows. A
//! view that needed 15 has a second entry under its key and [`TINY_SUFFIX`],
//! so a file written before the 15-row step reads as it did, and an older
//! CLI reading a newer file still finds the 30-row entry it knows.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_core::board::PageSize;

/// How long a view stays on small pages after GitHub last gave up on it.
pub const REMEMBER_SECS: i64 = 60 * 60;
/// At most this many views are remembered; the ones remembered longest ago go
/// first.
const MAX_VIEWS: usize = 64;
/// A file larger than this is not ours to read; it is ignored and replaced.
const MAX_BYTES: u64 = 64 * 1024;
/// Appended to a view's key for the entry that says it needed 15 rows.
pub const TINY_SUFFIX: &str = "|15";

/// Which view of whose board: host, account, scope and view name.
pub fn key(host: &str, account: &str, scope: &str, view: &str) -> String {
    format!("{host}|{account}|{scope}|{view}")
}

/// The page size GitHub last answered `key` at within the last hour:
/// [`PageSize::Full`] when it has not given up on it.
pub fn remembered(key: &str, now: i64) -> PageSize {
    remembered_at(&path(), key, now)
}

/// Record that GitHub answered `key` only at `pages` at `now` (nothing for
/// full pages). Best effort: a failed write only costs the next run its
/// first, larger request.
pub fn remember(key: &str, now: i64, pages: PageSize) {
    let _ = remember_at(&path(), key, now, pages);
}

pub(crate) const FILE: &str = "small-pages.json";

fn path() -> PathBuf {
    crate::config::state_root().join(FILE)
}

/// Whether a key is one of this account's views: `host|account|…`.
fn is_accounts(key: &str, account: &SnapshotNamespace) -> bool {
    let mut parts = key.splitn(3, '|');
    let (Some(host), Some(login)) = (parts.next(), parts.next()) else {
        return false;
    };
    crate::account_files::same_account(&SnapshotNamespace::new(host, login), account)
}

/// Whether the file in `root` names `account`.
pub(crate) fn names_account(root: &Path, account: &SnapshotNamespace) -> bool {
    read(&root.join(FILE))
        .keys()
        .any(|key| is_accounts(key, account))
}

/// Take `account`'s views out of the file in `root`, for Disconnect. The
/// file goes when nothing is left in it, or when it cannot be read: whose
/// views it names is then unknown, and it only ever saves a request.
pub(crate) fn forget(root: &Path, account: &SnapshotNamespace) -> std::io::Result<()> {
    let path = root.join(FILE);
    if !path.try_exists()? {
        return Ok(());
    }
    let mut views = read(&path);
    let before = views.len();
    views.retain(|key, _| !is_accounts(key, account));
    if views.is_empty() {
        return std::fs::remove_file(path);
    }
    if views.len() == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&views).map_err(std::io::Error::other)?;
    crate::attention_state::atomic_write(&path, &bytes)
}

fn read(path: &Path) -> BTreeMap<String, i64> {
    let too_large = std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_BYTES);
    if too_large {
        return BTreeMap::new();
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn remembered_at(path: &Path, key: &str, now: i64) -> PageSize {
    let views = read(path);
    let recent = |key: &str| {
        views
            .get(key)
            .is_some_and(|since| now - since < REMEMBER_SECS)
    };
    if recent(&format!("{key}{TINY_SUFFIX}")) {
        PageSize::Tiny
    } else if recent(key) {
        PageSize::Small
    } else {
        PageSize::Full
    }
}

fn remember_at(path: &Path, key: &str, now: i64, pages: PageSize) -> std::io::Result<()> {
    if !pages.is_reduced() {
        return Ok(());
    }
    let mut views = read(path);
    views.retain(|_, since| now - *since < REMEMBER_SECS);
    views.insert(key.to_owned(), now);
    if pages == PageSize::Tiny {
        views.insert(format!("{key}{TINY_SUFFIX}"), now);
    }
    while views.len() > MAX_VIEWS {
        let oldest = views
            .iter()
            .min_by_key(|(_, since)| **since)
            .map(|(key, _)| key.clone());
        match oldest {
            Some(oldest) => views.remove(&oldest),
            None => break,
        };
    }
    let bytes = serde_json::to_vec(&views).map_err(std::io::Error::other)?;
    crate::attention_state::atomic_write(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "prmarmot-small-pages-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn a_view_is_remembered_for_an_hour_and_only_that_view() {
        let path = temp("hour");
        let _ = std::fs::remove_file(&path);
        let mine = key("github.com", "octocat", "all", "authored");
        let review = key("github.com", "octocat", "all", "review");
        assert_eq!(remembered_at(&path, &mine, 1_000), PageSize::Full);
        remember_at(&path, &mine, 1_000, PageSize::Small).unwrap();
        assert_eq!(
            remembered_at(&path, &mine, 1_000 + REMEMBER_SECS - 1),
            PageSize::Small
        );
        assert_eq!(
            remembered_at(&path, &mine, 1_000 + REMEMBER_SECS),
            PageSize::Full
        );
        assert_eq!(remembered_at(&path, &review, 1_000), PageSize::Full);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_file_stays_bounded_and_a_broken_one_is_replaced() {
        let path = temp("bounded");
        std::fs::write(&path, "not json").unwrap();
        for n in 0..(MAX_VIEWS as i64 + 10) {
            remember_at(
                &path,
                &key("h", "a", &n.to_string(), "v"),
                5_000 + n,
                PageSize::Small,
            )
            .unwrap();
        }
        let views = read(&path);
        assert_eq!(views.len(), MAX_VIEWS);
        assert!(
            !views.contains_key(&key("h", "a", "0", "v")),
            "oldest goes first"
        );
        assert!(views.contains_key(&key("h", "a", &(MAX_VIEWS as i64 + 9).to_string(), "v")));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_disconnected_accounts_views_go_and_the_others_stay() {
        let root = std::env::temp_dir().join(format!(
            "prmarmot-small-pages-forget-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(FILE);
        let octo = SnapshotNamespace::new("github.com", "octo");
        forget(&root, &octo).unwrap();

        let mine = key("github.com", "octo", "acme/widgets", "all-open");
        let others = [
            key("github.com", "octo-two", "all", "review"),
            key("ghe.acme.test", "octo", "all", "review"),
        ];
        // Fifteen rows writes two entries, and both are the account's.
        remember_at(&path, &mine, 1_000, PageSize::Tiny).unwrap();
        for other in &others {
            remember_at(&path, other, 1_000, PageSize::Small).unwrap();
        }
        assert!(names_account(&root, &octo));
        forget(&root, &octo).unwrap();
        assert!(!names_account(&root, &octo));
        let left = read(&path);
        assert_eq!(left.len(), 2);
        assert!(others.iter().all(|other| left.contains_key(other)));

        // The last account's views, or a file nobody can read: no file.
        std::fs::write(&path, format!(r#"{{"{mine}":1000}}"#)).unwrap();
        forget(&root, &octo).unwrap();
        assert!(!path.exists());
        std::fs::write(&path, "not json").unwrap();
        forget(&root, &octo).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Oliver, 2026-12-10: a view that needed 15 rows is remembered as 15,
    /// a file from before the 15-row step still reads as 30, and the newer
    /// file keeps the entry an older CLI looks for.
    #[test]
    fn fifteen_rows_round_trip_and_an_older_file_still_reads() {
        let path = temp("tiny");
        let mine = key("github.com", "octocat", "rust-lang/rust", "all-open");
        std::fs::write(&path, format!(r#"{{"{mine}":1000}}"#)).unwrap();
        assert_eq!(remembered_at(&path, &mine, 1_100), PageSize::Small);

        remember_at(&path, &mine, 1_200, PageSize::Tiny).unwrap();
        assert_eq!(remembered_at(&path, &mine, 1_300), PageSize::Tiny);
        let views = read(&path);
        assert_eq!(views.get(&mine), Some(&1_200), "what an older CLI reads");
        assert_eq!(views.get(&format!("{mine}{TINY_SUFFIX}")), Some(&1_200));

        remember_at(&path, &mine, 1_400, PageSize::Full).unwrap();
        assert_eq!(remembered_at(&path, &mine, 1_500), PageSize::Tiny);
        assert_eq!(
            remembered_at(&path, &mine, 1_200 + REMEMBER_SECS),
            PageSize::Full
        );
        std::fs::remove_file(path).unwrap();
    }
}
