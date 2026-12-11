//! The diff reader's private reading places, one file per account beside
//! (never inside) the attention state: `reading-<host>-<account>.json`.
//!
//! Same discipline as `attention_state`: a versioned envelope validated
//! before it is used, an atomic owner-only replacement, a bounded read. A
//! file that cannot be used (unreadable, another account's, a newer
//! version, over its bounds) is preserved untouched, and the places of this
//! run stay in memory with a session-only warning.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_core::reader::place::{Place, Places, MAX_READING_BYTES};
use serde::{Deserialize, Serialize};

pub const READING_SCHEMA_VERSION: u32 = 1;

#[derive(Deserialize)]
struct Header {
    schema_version: u32,
}

#[derive(Deserialize)]
struct Envelope {
    namespace: SnapshotNamespace,
    places: Vec<Place>,
}

#[derive(Serialize)]
struct EnvelopeRef<'a> {
    schema_version: u32,
    namespace: &'a SnapshotNamespace,
    places: Vec<&'a Place>,
}

pub struct ReadingState {
    namespace: SnapshotNamespace,
    pub places: Places,
    /// Why the places are this session's only, when they are.
    storage_error: Option<String>,
    writable: bool,
}

impl ReadingState {
    pub fn empty(namespace: SnapshotNamespace) -> Self {
        Self {
            namespace,
            places: Places::default(),
            storage_error: None,
            writable: true,
        }
    }

    pub fn load(namespace: SnapshotNamespace, now: DateTime<Utc>) -> Self {
        Self::load_from(&reading_path(&namespace), namespace, now)
    }

    fn load_from(path: &Path, namespace: SnapshotNamespace, now: DateTime<Utc>) -> Self {
        let unusable = |namespace, error: String| Self {
            storage_error: Some(error),
            writable: false,
            ..Self::empty(namespace)
        };
        match read_bounded(path) {
            Ok(bytes) => match Self::from_bytes(namespace.clone(), &bytes, now) {
                Ok(state) => state,
                Err(error) => unusable(
                    namespace,
                    format!(
                        "Reading places weren't loaded; {} is preserved: {error}",
                        path.display()
                    ),
                ),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::empty(namespace),
            Err(error) => unusable(
                namespace,
                format!("Couldn't read {}: {error}", path.display()),
            ),
        }
    }

    pub fn from_bytes(
        namespace: SnapshotNamespace,
        bytes: &[u8],
        now: DateTime<Utc>,
    ) -> Result<Self, String> {
        if bytes.len() > MAX_READING_BYTES {
            return Err(format!("file is too large ({} bytes)", bytes.len()));
        }
        let header: Header = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if header.schema_version != READING_SCHEMA_VERSION {
            return Err(format!("unsupported schema {}", header.schema_version));
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if envelope.namespace != namespace {
            return Err("account/host namespace mismatch".into());
        }
        let places = Places::restore(envelope.places, now)?;
        Ok(Self {
            namespace,
            places,
            storage_error: None,
            writable: true,
        })
    }

    /// Serialize under the byte ceiling, evicting the oldest inserted places
    /// until it fits.
    pub fn to_bytes(&mut self) -> Result<Vec<u8>, String> {
        loop {
            let bytes = serde_json::to_vec(&EnvelopeRef {
                schema_version: READING_SCHEMA_VERSION,
                namespace: &self.namespace,
                places: self.places.iter().collect(),
            })
            .map_err(|e| e.to_string())?;
            if bytes.len() <= MAX_READING_BYTES {
                return Ok(bytes);
            }
            if self.places.evict_oldest().is_none() {
                return Err("an empty envelope exceeds the byte ceiling".into());
            }
        }
    }

    /// Write the file; a session-only state refuses with its reason.
    pub fn save(&mut self) -> Result<(), String> {
        let path = reading_path(&self.namespace);
        self.save_to(&path)
    }

    fn save_to(&mut self, path: &Path) -> Result<(), String> {
        if !self.writable {
            return Err(self
                .storage_error
                .clone()
                .unwrap_or_else(|| "reading places are session-only".into()));
        }
        let bytes = self.to_bytes()?;
        crate::attention_state::atomic_write(path, &bytes)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Save a place read under `account`; refused, and false, when that is
    /// not this file's account (R46: a reader outlives a sign-in change).
    pub fn save_for(
        &mut self,
        account: &SnapshotNamespace,
        place: Place,
        now: DateTime<Utc>,
    ) -> bool {
        if account != &self.namespace {
            return false;
        }
        self.places.save(place, now);
        true
    }

    /// The file and the bytes to write, so the write itself can run off
    /// the UI thread ([`write`]); a session-only state refuses with its
    /// reason.
    pub fn snapshot(&mut self) -> Result<(PathBuf, Vec<u8>), String> {
        if !self.writable {
            return Err(self
                .storage_error
                .clone()
                .unwrap_or_else(|| "reading places are session-only".into()));
        }
        Ok((reading_path(&self.namespace), self.to_bytes()?))
    }

    /// After a failed write: this run's places stay in memory only, and the
    /// file is no longer replaced (R46).
    pub fn mark_session_only(&mut self, error: String) {
        self.writable = false;
        self.storage_error = Some(error);
    }

    /// The reason places are this session's only, for the warning.
    pub fn storage_error(&self) -> Option<&str> {
        self.storage_error.as_deref()
    }

    pub fn namespace(&self) -> &SnapshotNamespace {
        &self.namespace
    }
}

/// Orders the writes of one places file: each snapshot takes a number
/// when it is taken, and a write whose number is older than the last one
/// written is dropped. The lock is held across the write and its rename,
/// so the quit's synchronous write and an in-flight background write
/// cannot land out of order (P15).
#[derive(Clone, Default)]
pub struct WriteGate {
    taken: std::sync::Arc<std::sync::atomic::AtomicU64>,
    written: std::sync::Arc<std::sync::Mutex<u64>>,
}

impl WriteGate {
    /// The number for a snapshot taken now.
    pub fn next(&self) -> u64 {
        self.taken.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    /// Write `bytes` taken as snapshot `seq`: false, and nothing written,
    /// when a later snapshot is already on disk.
    pub fn write(&self, seq: u64, path: &Path, bytes: &[u8]) -> Result<bool, String> {
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if seq <= *written {
            return Ok(false);
        }
        write(path, bytes)?;
        *written = seq;
        Ok(true)
    }
}

/// Replace the file atomically, owner-only.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::attention_state::atomic_write(path, bytes)
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn reading_path(namespace: &SnapshotNamespace) -> PathBuf {
    crate::attention_state::namespaced_path("reading", namespace)
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take((MAX_READING_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_READING_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file is too large (more than {MAX_READING_BYTES} bytes)"),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use prmarmot_core::reader::place::{Anchor, AnchorKind, Side, MAX_READING_PLACES};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap()
    }

    /// A fresh directory per test, without a dev-dependency.
    fn scratch() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "prmarmot-reading-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ns(account: &str) -> SnapshotNamespace {
        SnapshotNamespace::new("github.com", account)
    }

    /// P15: the quit write and a background write race to rename the same
    /// file; an older snapshot landing last must not replace a newer one.
    #[test]
    fn an_older_write_never_replaces_a_newer_one() {
        let dir = scratch();
        let path = dir.join("reading.json");
        let gate = WriteGate::default();
        let quit = gate.next();
        let background = gate.next();
        // The later snapshot (the quit's own, taken last) lands first...
        assert_eq!(gate.write(background, &path, b"newer"), Ok(true));
        // ...and the older one, finishing after, is dropped.
        assert_eq!(gate.write(quit, &path, b"older"), Ok(false));
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// R46: a reader opened under one account and saved after a switch to
    /// another must not put its place in the other account's file.
    #[test]
    fn a_place_from_another_account_is_refused() {
        let mut reading = ReadingState::empty(ns("ana"));
        assert!(!reading.save_for(&ns("bo"), place(1, 4), now()));
        assert!(!reading.save_for(
            &SnapshotNamespace::new("ghe.example", "ana"),
            place(2, 4),
            now()
        ));
        assert!(reading.places.is_empty());
        assert!(reading.save_for(&ns("ana"), place(3, 4), now()));
        assert_eq!(reading.places.marked(now()), ["PR_3"]);
    }

    /// R45: Clear empties this account's places and writes this account's
    /// file only: another account keeps its places, and the file written is
    /// the reading file, never the attention state beside it.
    #[test]
    fn clear_touches_only_this_accounts_reading_file() {
        let mut ana = ReadingState::empty(ns("ana"));
        let mut bo = ReadingState::empty(ns("bo"));
        assert!(ana.save_for(&ns("ana"), place(1, 4), now()));
        assert!(bo.save_for(&ns("bo"), place(2, 4), now()));
        ana.places.clear();
        let (path, bytes) = ana.snapshot().unwrap();
        assert_eq!(path, reading_path(&ns("ana")));
        assert_ne!(path, reading_path(&ns("bo")));
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("reading-") && !name.contains("attention"),
            "{name}"
        );
        let reread = ReadingState::from_bytes(ns("ana"), &bytes, now()).unwrap();
        assert!(reread.places.is_empty());
        assert_eq!(bo.places.marked(now()), ["PR_2"]);
    }

    /// R5: the same `owner/name#12` on two hosts never shares a place. A
    /// session reads from one host, and a file written for another host is
    /// refused on load.
    #[test]
    fn a_file_for_another_host_does_not_load() {
        let bytes =
            br#"{"schema_version":1,"namespace":{"host":"github.com","account":"ana"},"places":[]}"#;
        assert!(ReadingState::from_bytes(ns("ana"), bytes, now()).is_ok());
        let other = SnapshotNamespace::new("ghe.example", "ana");
        assert!(ReadingState::from_bytes(other, bytes, now()).is_err());
    }

    fn place(n: u64, path_len: usize) -> Place {
        Place {
            pr_id: format!("PR_{n}"),
            repo: "tools/demo".into(),
            number: n,
            inserted: 0,
            visited_at: now(),
            base_ref: "main".into(),
            base_oid: None,
            head_oid: None,
            anchor: Anchor {
                kind: AnchorKind::Line,
                path: "p".repeat(path_len),
                side: Some(Side::Old),
                line: Some(85),
                blob: None,
                renamed_from: None,
                thread_id: None,
            },
            threads_visit_cutoff: None,
            viewed: Vec::new(),
            unviewed: Vec::new(),
            finished_at: None,
        }
    }

    #[test]
    fn a_saved_file_loads_back_for_the_same_account_only() {
        let dir = scratch();
        let path = dir.join("reading-github.com-me.json");
        let mut state = ReadingState::empty(ns("me"));
        state.places.save(place(1, 10), now());
        state.save_to(&path).unwrap();
        let loaded = ReadingState::load_from(&path, ns("me"), now());
        assert!(loaded.storage_error().is_none());
        assert_eq!(
            loaded.places.get("PR_1", now()).unwrap().anchor.line,
            Some(85)
        );
        let other = ReadingState::load_from(&path, ns("someone"), now());
        assert!(
            other.places.is_empty(),
            "another account's places are never shown"
        );
        assert!(other
            .storage_error()
            .unwrap()
            .contains("namespace mismatch"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn an_unusable_file_is_preserved_and_the_session_keeps_working() {
        let dir = scratch();
        let path = dir.join("reading.json");
        let future =
            br#"{"schema_version":2,"namespace":{"host":"github.com","account":"me"},"places":[]}"#;
        std::fs::write(&path, future).unwrap();
        let mut state = ReadingState::load_from(&path, ns("me"), now());
        assert!(state
            .storage_error()
            .unwrap()
            .contains("unsupported schema 2"));
        assert!(
            state.places.save(place(1, 10), now()).is_some(),
            "places still work in memory"
        );
        assert!(state.save_to(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), future, "never overwritten");
    }

    #[test]
    fn the_field_ceilings_fit_the_envelope_at_full_capacity() {
        use prmarmot_core::reader::place::{MAX_ID_BYTES, MAX_PATH_BYTES, MAX_REF_BYTES};
        let mut state = ReadingState::empty(ns("me"));
        for n in 1..=MAX_READING_PLACES as u64 {
            let mut p = place(n, MAX_PATH_BYTES);
            p.anchor.renamed_from = Some("r".repeat(MAX_PATH_BYTES));
            p.anchor.kind = AnchorKind::Thread;
            p.anchor.thread_id = Some("t".repeat(MAX_ID_BYTES));
            p.pr_id = format!("{n}{}", "i".repeat(MAX_ID_BYTES - 3));
            p.repo = "o".repeat(MAX_REF_BYTES);
            p.base_ref = "b".repeat(MAX_REF_BYTES);
            p.base_oid = Some("a".repeat(64));
            p.head_oid = Some("c".repeat(64));
            p.anchor.blob = Some("d".repeat(64));
            p.threads_visit_cutoff = Some(now());
            // Every place with its full set of viewed marks, longest form.
            p.viewed = (0..prmarmot_core::reader::viewed::MAX_VIEWED_FILES)
                .map(|f| {
                    let path = format!("{n}/{f}");
                    prmarmot_core::reader::viewed::mark(&path, Some(&"e".repeat(40))).unwrap()
                })
                .collect();
            state.places.save(p, now());
        }
        assert_eq!(state.places.len(), MAX_READING_PLACES);
        let bytes = state.to_bytes().unwrap();
        assert!(bytes.len() <= MAX_READING_BYTES, "{} bytes", bytes.len());
        assert_eq!(state.places.len(), MAX_READING_PLACES, "nothing evicted");
        let back = ReadingState::from_bytes(ns("me"), &bytes, now()).unwrap();
        assert_eq!(back.places.len(), MAX_READING_PLACES);
        let marks = prmarmot_core::reader::viewed::MAX_VIEWED_FILES;
        assert!(back.places.iter().all(|p| p.viewed.len() == marks));
    }

    #[test]
    fn an_oversized_file_is_refused_before_parsing() {
        let dir = scratch();
        let path = dir.join("reading.json");
        std::fs::write(&path, vec![b' '; MAX_READING_BYTES + 1]).unwrap();
        let state = ReadingState::load_from(&path, ns("me"), now());
        assert!(state.storage_error().unwrap().contains("too large"));
    }

    /// A folder of 300 files marked in one step fits the bound: saved
    /// with the place, read back from the file as 300 ticks, and the step
    /// undone in one.
    #[test]
    fn a_300_file_folder_marks_survives_the_file_and_undoes_in_one_step() {
        use prmarmot_core::reader::files::{FileEntry, FileState};
        use prmarmot_core::reader::marks;
        use prmarmot_core::reader::patch::ChangeKind;
        use std::collections::HashSet;
        let entries: Vec<FileEntry> = (0..300u64)
            .map(|n| FileEntry {
                path: format!("lib/atlas/f{n:03}.ex"),
                former_path: None,
                kind: ChangeKind::Modified,
                additions: 1,
                deletions: 1,
                state: FileState::Shown,
                metadata_only: false,
                mode_changed: false,
                version: Some(format!("{:016x}", 0xabc0_0000u64 + n)),
            })
            .collect();
        let files: Vec<usize> = marks::cover(&entries, "lib/atlas", true, None)
            .files
            .iter()
            .map(|&(at, _)| at)
            .collect();
        assert_eq!(files.len(), 300);
        let (mut viewed, mut changed) = (HashSet::new(), HashSet::new());
        let (mut ticks, mut unviewed) = (Vec::new(), Vec::new());
        let point = marks::undo_point(&viewed, &changed, &ticks, &unviewed, &entries, &files);
        let none = HashSet::new();
        let batch = marks::mark_many(
            &mut viewed,
            &mut ticks,
            &mut unviewed,
            &none,
            &entries,
            &files,
            true,
        );
        assert_eq!((batch.changed, batch.refused), (300, 0));

        let path = scratch().join("reading.json");
        let mut state = ReadingState::empty(ns("me"));
        let mut p = place(1, 10);
        p.viewed = ticks.clone();
        state.places.save(p, now());
        state.save_to(&path).unwrap();
        let back = ReadingState::load_from(&path, ns("me"), now());
        assert!(back.storage_error().is_none());
        let mut saved = back.places.get("PR_1", now()).unwrap().viewed.clone();
        let (ticked, lost) = marks::reconcile_marks(&mut saved, &entries, &none);
        assert_eq!((ticked.len(), lost.len()), (300, 0), "all 300 back");

        marks::undo(&mut viewed, &mut changed, &mut ticks, &mut unviewed, &point);
        assert!(viewed.is_empty() && ticks.is_empty() && unviewed.is_empty());
    }

    /// A finished place goes through the reading file as it is, under the
    /// same schema version: written, read back finished, its marks kept;
    /// a v0.24.0 file, which has no such field, reads unfinished.
    #[test]
    fn a_finished_place_survives_the_reading_file() {
        let mut state = ReadingState::empty(ns("me"));
        let mut p = place(1, 10);
        p.viewed = vec![prmarmot_core::reader::viewed::mark("a.rs", Some("0123456789")).unwrap()];
        state.places.save(p, now());
        state.places.save(place(2, 10), now());
        assert!(state.places.finish("PR_1", now()));
        let bytes = state.to_bytes().unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.starts_with(r#"{"schema_version":1,"#), "{text}");
        let back = ReadingState::from_bytes(ns("me"), &bytes, now()).unwrap();
        let finished = back.places.get("PR_1", now()).unwrap();
        assert_eq!(finished.finished_at, Some(now()));
        assert_eq!(finished.viewed.len(), 1);
        assert_eq!(back.places.last(now()).unwrap().pr_id, "PR_2");
        let v024 = br#"{"schema_version":1,"namespace":{"host":"github.com","account":"me"},"places":[{"pr_id":"PR_7","repo":"demo-labs/atlas","number":7,"inserted":0,"visited_at":1796000000,"base_ref":"main","anchor":{"kind":"header","path":"src/turns.rs"},"viewed":["0123456789abcdef01234567.0123456789abcdef"]}]}"#;
        let old = ReadingState::from_bytes(ns("me"), v024, now()).unwrap();
        let p = old.places.get("PR_7", now()).unwrap();
        assert_eq!((p.finished_at, p.viewed.len()), (None, 1));
    }
}
