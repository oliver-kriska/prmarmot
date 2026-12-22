//! The files the desktop app keeps for one signed-in account, and taking them
//! away again on Disconnect: the attention state, the reading places and the
//! saved boards, with what an interrupted write of them left behind, and the
//! account's entries in the shared small-pages file.
//!
//! The app holds all three in memory and writes them again on a change, a
//! refresh and quit, so deleting them is not enough. Every write goes through
//! [`write`], and [`remove`] retires the account's paths first: a write that is
//! already running ends before the files are deleted, and a later one is
//! dropped, until [`revive`]. This holds inside one process only: an app that is
//! open while `prmarmot-cli auth logout` runs still has its own copy.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use prmarmot_core::attention::SnapshotNamespace;
use serde::Deserialize;

use crate::attention_state::{atomic_write, namespaced_name};

const ATTENTION: &str = "attention";
const READING: &str = "reading";
const BOARDS: &str = "board";
const KINDS: [&str; 3] = [ATTENTION, READING, BOARDS];

/// The most of a file read to see whose it is: a little over the largest one
/// written (the saved boards).
const MAX_OWNER_BYTES: u64 = 33 * 1024 * 1024;

/// Files that must not be written now. Writers share the lock, so they never
/// wait for each other; a removal takes it alone. Never evicted: it holds
/// three paths per account disconnected in this run.
static RETIRED: RwLock<BTreeSet<PathBuf>> = RwLock::new(BTreeSet::new());

/// Replace an account's file atomically: false, and nothing written, when the
/// account was disconnected.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let retired = RETIRED.read().unwrap_or_else(PoisonError::into_inner);
    if retired.contains(path) {
        return Ok(false);
    }
    atomic_write(path, bytes)?;
    Ok(true)
}

/// What this computer keeps for an account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Present {
    /// Watches, snoozes and what changed.
    pub attention: bool,
    /// Reading places and Viewed marks.
    pub reading: bool,
    /// Saved boards, and which views needed small pages.
    pub boards: bool,
}

impl Present {
    pub fn any(self) -> bool {
        self.attention || self.reading || self.boards
    }
}

/// A file that could not be removed, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub path: PathBuf,
    pub error: String,
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

/// What there is to remove for `namespace`, for the confirmation. A directory
/// that cannot be listed reads as nothing here; [`remove`] reports it.
pub fn present(namespace: &SnapshotNamespace) -> Present {
    present_in(&crate::config::state_root(), namespace)
}

/// Remove everything kept for `namespace`, and drop its later writes until
/// [`revive`]. Every file is tried. When one stays, the account does too: its
/// writes are allowed again, and the files that stayed are returned.
///
/// Another account's file under the same name (`c` on `a-b` and `b-c` on `a`
/// spell theirs alike) is left alone. A file nobody can read as an
/// account's goes, since its name is this one's.
pub fn remove(namespace: &SnapshotNamespace) -> Result<(), Vec<Kept>> {
    remove_in(&crate::config::state_root(), namespace)
}

/// Let `namespace` write its files again: it signed in after a Disconnect.
pub fn revive(namespace: &SnapshotNamespace) {
    revive_in(&crate::config::state_root(), namespace);
}

fn paths(root: &Path, namespace: &SnapshotNamespace) -> [PathBuf; 3] {
    KINDS.map(|kind| root.join(namespaced_name(kind, namespace)))
}

fn present_in(root: &Path, namespace: &SnapshotNamespace) -> Present {
    let has = |kind| {
        let name = namespaced_name(kind, namespace);
        found(root, &name, namespace).is_ok_and(|files| !files.is_empty())
    };
    Present {
        attention: has(ATTENTION),
        reading: has(READING),
        boards: has(BOARDS)
            || crate::small_pages::names_account(root, namespace)
            || leftovers(root, crate::small_pages::FILE).is_ok_and(|files| !files.is_empty()),
    }
}

pub(crate) fn remove_in(root: &Path, namespace: &SnapshotNamespace) -> Result<(), Vec<Kept>> {
    let mut retired = RETIRED.write().unwrap_or_else(PoisonError::into_inner);
    let paths = paths(root, namespace);
    retired.extend(paths.iter().cloned());
    let mut kept = Vec::new();
    let mut keep = |path: &Path, error: io::Error| {
        kept.push(Kept {
            path: path.to_owned(),
            error: error.to_string(),
        });
    };
    for kind in KINDS {
        match found(root, &namespaced_name(kind, namespace), namespace) {
            Ok(files) => {
                for file in files {
                    if let Err(error) = remove_file(&file) {
                        keep(&file, error);
                    }
                }
            }
            Err(error) => keep(root, error),
        }
    }
    let small_pages = root.join(crate::small_pages::FILE);
    if let Err(error) = crate::small_pages::forget(root, namespace) {
        keep(&small_pages, error);
    }
    // An interrupted write of the shared file names every account in it, and
    // nothing ever reads one.
    for file in leftovers(root, crate::small_pages::FILE).unwrap_or_default() {
        if let Err(error) = remove_file(&file) {
            keep(&file, error);
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    for path in &paths {
        retired.remove(path);
    }
    kept.dedup();
    Err(kept)
}

pub(crate) fn revive_in(root: &Path, namespace: &SnapshotNamespace) {
    let mut retired = RETIRED.write().unwrap_or_else(PoisonError::into_inner);
    for path in paths(root, namespace) {
        retired.remove(&path);
    }
}

/// The file called `name` and what interrupted writes of it left, less any
/// that says it is another account's.
fn found(root: &Path, name: &str, namespace: &SnapshotNamespace) -> io::Result<Vec<PathBuf>> {
    let mut files = leftovers(root, name)?;
    let path = root.join(name);
    match fs::symlink_metadata(&path) {
        Ok(_) => files.push(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    files.retain(|file| !is_another_accounts(file, namespace));
    Ok(files)
}

/// The temporary files [`atomic_write`] names `.<name>.<pid>-<n>.tmp`.
fn leftovers(root: &Path, name: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let prefix = format!(".{name}.");
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let ours = entry
            .file_name()
            .to_str()
            .and_then(|file| file.strip_prefix(&prefix)?.strip_suffix(".tmp"))
            .and_then(|middle| middle.split_once('-'))
            .is_some_and(|(pid, count)| number(pid) && number(count));
        if ours {
            files.push(entry.path());
        }
    }
    Ok(files)
}

#[derive(Deserialize)]
struct Owner {
    namespace: SnapshotNamespace,
}

/// Whether the file names an account other than `namespace`. One that is
/// broken, too large or not a plain file names nobody.
fn is_another_accounts(path: &Path, namespace: &SnapshotNamespace) -> bool {
    if !fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_OWNER_BYTES) {
        return false;
    }
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Owner>(&bytes).ok())
        .is_some_and(|owner| !same_account(&owner.namespace, namespace))
}

/// Hosts and logins are not case-sensitive.
pub(crate) fn same_account(a: &SnapshotNamespace, b: &SnapshotNamespace) -> bool {
    a.host.eq_ignore_ascii_case(&b.host) && a.account.eq_ignore_ascii_case(&b.account)
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state directory per test, removed with it. Nothing here asks for
    /// the real one.
    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "prmarmot-account-files-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn put(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, text).unwrap();
            path
        }

        /// All three files, as their writers name and stamp them.
        fn fill(&self, account: &SnapshotNamespace) -> [PathBuf; 3] {
            KINDS.map(|kind| self.put(&namespaced_name(kind, account), &owned_by(account)))
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn account(host: &str, login: &str) -> SnapshotNamespace {
        SnapshotNamespace::new(host, login)
    }

    fn owned_by(account: &SnapshotNamespace) -> String {
        serde_json::json!({"schema_version": 1, "namespace": account}).to_string()
    }

    #[test]
    fn only_the_disconnected_accounts_files_go() {
        let root = Root::new();
        let octo = account("github.com", "octo");
        root.fill(&octo);
        for (kind, text) in [("attention", "half a fi"), ("board", "")] {
            root.put(&format!(".{kind}-github.com-octo.json.812-4.tmp"), text);
        }
        root.put(".small-pages.json.812-5.tmp", "{");
        // Everything else a state directory can hold.
        for other in [
            account("github.com", "octo-two"),
            account("ghe.acme.test", "octo"),
            account("gitlab/github.com", "octo"),
        ] {
            root.fill(&other);
        }
        for global in [
            "updates.toml",
            "update-receipt.toml",
            "panics.log",
            "auth.json",
        ] {
            root.put(global, "kept");
        }
        // Not a name a write of ours leaves.
        root.put(".board-github.com-octo.json.backup.tmp", "kept");
        let before = root.names();

        assert_eq!(
            present_in(&root.0, &octo),
            Present {
                attention: true,
                reading: true,
                boards: true
            }
        );
        remove_in(&root.0, &octo).unwrap();

        let gone = [
            ".attention-github.com-octo.json.812-4.tmp",
            ".board-github.com-octo.json.812-4.tmp",
            ".small-pages.json.812-5.tmp",
            "attention-github.com-octo.json",
            "board-github.com-octo.json",
            "reading-github.com-octo.json",
        ];
        let left: Vec<String> = before
            .into_iter()
            .filter(|name| !gone.contains(&name.as_str()))
            .collect();
        assert_eq!(root.names(), left);
        assert!(!present_in(&root.0, &octo).any());
        // Again, with nothing there; and with no directory at all.
        remove_in(&root.0, &octo).unwrap();
        remove_in(&root.0.join("missing"), &octo).unwrap();
    }

    #[test]
    fn a_file_that_names_another_account_stays_and_a_broken_one_goes() {
        let root = Root::new();
        let (mine, other) = (account("a-b", "c"), account("a", "b-c"));
        assert_eq!(
            namespaced_name(ATTENTION, &mine),
            namespaced_name(ATTENTION, &other),
            "two accounts, one name"
        );
        let [attention, reading, board] = root.fill(&other);
        fs::write(&reading, "not json").unwrap();
        fs::File::create(&board)
            .unwrap()
            .set_len(MAX_OWNER_BYTES + 1)
            .unwrap();
        assert_eq!(
            present_in(&root.0, &mine),
            Present {
                attention: false,
                reading: true,
                boards: true
            }
        );
        remove_in(&root.0, &mine).unwrap();
        assert!(attention.exists(), "it says it is the other account's");
        assert!(!reading.exists() && !board.exists());
        // The same account in another case is not another account.
        fs::write(&attention, owned_by(&account("A-B", "C"))).unwrap();
        remove_in(&root.0, &mine).unwrap();
        assert!(!attention.exists());
    }

    #[test]
    fn a_write_after_the_removal_is_dropped_until_the_account_signs_in_again() {
        let root = Root::new();
        let octo = account("github.com", "late-writer");
        let hubot = account("github.com", "hubot");
        let [attention, ..] = root.fill(&octo);
        remove_in(&root.0, &octo).unwrap();
        assert!(!write(&attention, b"late").unwrap());
        assert!(!attention.exists());
        let [other, ..] = paths(&root.0, &hubot);
        assert!(
            write(&other, b"{}").unwrap(),
            "another account still writes"
        );
        revive_in(&root.0, &octo);
        assert!(write(&attention, b"new").unwrap());
        assert_eq!(fs::read(&attention).unwrap(), b"new");
    }

    #[test]
    fn a_write_racing_the_removal_leaves_no_file() {
        let root = Root::new();
        let octo = account("github.com", "racer");
        let files = root.fill(&octo);
        let started = std::sync::Barrier::new(files.len() + 1);
        std::thread::scope(|scope| {
            for file in &files {
                let started = &started;
                scope.spawn(move || {
                    started.wait();
                    // Until one is dropped, which the removal guarantees.
                    while write(file, b"again").unwrap() {}
                });
            }
            started.wait();
            remove_in(&root.0, &octo).unwrap();
        });
        assert_eq!(root.names(), Vec::<String>::new());
    }

    #[test]
    fn a_file_that_cannot_be_removed_is_named_and_the_account_can_write_again() {
        let root = Root::new();
        let octo = account("github.com", "stuck");
        let [attention, reading, board] = paths(&root.0, &octo);
        fs::write(&attention, owned_by(&octo)).unwrap();
        // A directory in the file's place: nothing can remove it as a file.
        fs::create_dir(&reading).unwrap();
        fs::write(&board, owned_by(&octo)).unwrap();
        let kept = remove_in(&root.0, &octo).unwrap_err();
        assert_eq!(
            kept.iter().map(|kept| &kept.path).collect::<Vec<_>>(),
            [&reading]
        );
        assert!(kept[0]
            .to_string()
            .starts_with(&reading.display().to_string()));
        assert!(
            !attention.exists() && !board.exists(),
            "the rest were tried"
        );
        assert!(write(&attention, b"{}").unwrap());
    }
}
