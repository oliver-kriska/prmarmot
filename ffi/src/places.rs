//! Reading places for the iPad reader (hub 1517, Job 1 (b)): where a person
//! stopped in a pull request's changes, so Continue reading and Recent reads
//! can bring them back.
//!
//! The desktop's own code and file format: core's [`Places`] (32 per
//! account, 30 days since the last visit, insertion-order eviction) inside
//! local's versioned envelope (`reading_state`, at most 512 KiB). As with
//! [`crate::AttentionStore`], bytes cross the boundary and Swift decides
//! where they live; nothing here touches a path or the clock.

use std::sync::Mutex;

use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_core::reader::place::{
    Anchor, AnchorKind, Place, Side, MAX_READING_BYTES, MAX_READING_PLACES, READING_PLACE_TTL_DAYS,
};
use prmarmot_local::reading_state::ReadingState;

use crate::error::FfiError;
use crate::types::instant;

/// Which side of a change a line is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReadingSide {
    Old,
    New,
}

/// What a place points at. A thread keeps a line or header to fall back on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReadingAnchorKind {
    Header,
    Line,
    Thread,
}

/// The spot within the changes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReadingAnchor {
    pub kind: ReadingAnchorKind,
    /// The path on `side`, or the file's path for a header.
    pub path: String,
    pub side: Option<ReadingSide>,
    pub line: Option<u32>,
    /// The side's blob: evidence for carrying the line to another revision.
    pub blob: Option<String>,
    /// A confirmed rename: the path the file had before.
    pub renamed_from: Option<String>,
    pub thread_id: Option<String>,
}

/// One saved place. No source, comment text, title, URL or scroll offset.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReadingPlace {
    /// The pull request's node ID: the key within an account.
    pub pr_id: String,
    /// `owner/name`, to reopen without a board row.
    pub repo: String,
    pub number: u64,
    /// Insertion order, for eviction; set by `save`.
    pub inserted: u64,
    /// Unix seconds of the last deliberate visit; `save` sets it to `now`.
    pub visited_at_epoch: i64,
    /// The target branch when saved, to notice a retarget.
    pub base_ref: String,
    pub base_oid: Option<String>,
    pub head_oid: Option<String>,
    pub anchor: ReadingAnchor,
    /// Unix seconds: the start of the previous complete Threads visit.
    pub threads_visit_cutoff_epoch: Option<i64>,
    /// Files marked viewed here (local only, never sent to GitHub), as
    /// core's marks: a path digest and the file's version, not paths.
    /// Marks of another form are dropped on save.
    pub viewed: Vec<String>,
    /// Files unchecked here that GitHub may still call viewed; same form.
    pub unviewed: Vec<String>,
}

/// The bounds the desktop keeps, for the iPad to say the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReadingPlaceLimits {
    pub max_places: u32,
    pub ttl_days: u32,
    pub max_bytes: u64,
}

#[uniffi::export]
pub fn reading_place_limits() -> ReadingPlaceLimits {
    ReadingPlaceLimits {
        max_places: MAX_READING_PLACES as u32,
        ttl_days: READING_PLACE_TTL_DAYS as u32,
        max_bytes: MAX_READING_BYTES as u64,
    }
}

impl From<&Place> for ReadingPlace {
    fn from(place: &Place) -> Self {
        let anchor = &place.anchor;
        Self {
            pr_id: place.pr_id.clone(),
            repo: place.repo.clone(),
            number: place.number,
            inserted: place.inserted,
            visited_at_epoch: place.visited_at.timestamp(),
            base_ref: place.base_ref.clone(),
            base_oid: place.base_oid.clone(),
            head_oid: place.head_oid.clone(),
            anchor: ReadingAnchor {
                kind: match anchor.kind {
                    AnchorKind::Header => ReadingAnchorKind::Header,
                    AnchorKind::Line => ReadingAnchorKind::Line,
                    AnchorKind::Thread => ReadingAnchorKind::Thread,
                },
                path: anchor.path.clone(),
                side: anchor.side.map(|side| match side {
                    Side::Old => ReadingSide::Old,
                    Side::New => ReadingSide::New,
                }),
                line: anchor.line,
                blob: anchor.blob.clone(),
                renamed_from: anchor.renamed_from.clone(),
                thread_id: anchor.thread_id.clone(),
            },
            threads_visit_cutoff_epoch: place.threads_visit_cutoff.map(|t| t.timestamp()),
            viewed: place.viewed.clone(),
            unviewed: place.unviewed.clone(),
        }
    }
}

impl ReadingPlace {
    pub(crate) fn into_place(self) -> Result<Place, FfiError> {
        let anchor = self.anchor;
        Ok(Place {
            pr_id: self.pr_id,
            repo: self.repo,
            number: self.number,
            inserted: self.inserted,
            visited_at: instant(self.visited_at_epoch)?,
            base_ref: self.base_ref,
            base_oid: self.base_oid,
            head_oid: self.head_oid,
            anchor: Anchor {
                kind: match anchor.kind {
                    ReadingAnchorKind::Header => AnchorKind::Header,
                    ReadingAnchorKind::Line => AnchorKind::Line,
                    ReadingAnchorKind::Thread => AnchorKind::Thread,
                },
                path: anchor.path,
                side: anchor.side.map(|side| match side {
                    ReadingSide::Old => Side::Old,
                    ReadingSide::New => Side::New,
                }),
                line: anchor.line,
                blob: anchor.blob,
                renamed_from: anchor.renamed_from,
                thread_id: anchor.thread_id,
            },
            threads_visit_cutoff: self.threads_visit_cutoff_epoch.map(instant).transpose()?,
            viewed: self.viewed,
            unviewed: self.unviewed,
            finished_at: None,
        })
    }
}

/// One account's reading places.
///
/// Load with `from_bytes`; when that throws, start with `new` and leave the
/// stored file as it is, as the desktop does ("Reading places weren't
/// loaded; … is preserved"), so a newer app's file is never overwritten.
/// Write `to_bytes` after each change you want kept.
#[derive(uniffi::Object)]
pub struct ReadingPlaces {
    inner: Mutex<ReadingState>,
}

#[uniffi::export]
impl ReadingPlaces {
    /// No places yet for `account` on `host`.
    #[uniffi::constructor]
    pub fn new(host: String, account: String) -> Self {
        Self {
            inner: Mutex::new(ReadingState::empty(SnapshotNamespace::new(host, account))),
        }
    }

    /// Restore what `to_bytes` (or the desktop's `reading-<host>-<account>.json`)
    /// wrote. Throws `invalid` for another account's file, a newer schema, a
    /// file over 512 KiB or one that does not validate. Expired places are
    /// dropped on the way in.
    #[uniffi::constructor]
    pub fn from_bytes(
        host: String,
        account: String,
        bytes: Vec<u8>,
        now_epoch: i64,
    ) -> Result<Self, FfiError> {
        let state = ReadingState::from_bytes(
            SnapshotNamespace::new(host, account),
            &bytes,
            instant(now_epoch)?,
        )
        .map_err(FfiError::invalid)?;
        Ok(Self {
            inner: Mutex::new(state),
        })
    }

    /// The whole account's places, under 512 KiB: the oldest inserted are
    /// dropped until it fits.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FfiError> {
        self.lock().to_bytes().map_err(FfiError::invalid)
    }

    /// Save a deliberate visit read under `host`/`account`. Returns the
    /// place as kept (visit time `now`, insertion order assigned), or
    /// `None` when a required field is unfit. Throws `invalid` when the
    /// read was under another account (a reader outlives a sign-in change).
    pub fn save(
        &self,
        host: String,
        account: String,
        place: ReadingPlace,
        now_epoch: i64,
    ) -> Result<Option<ReadingPlace>, FfiError> {
        let now = instant(now_epoch)?;
        let place = place.into_place()?;
        let mut state = self.lock();
        if &SnapshotNamespace::new(host, account) != state.namespace() {
            return Err(FfiError::invalid(
                "this place was read under another account",
            ));
        }
        Ok(state.places.save(place, now).map(ReadingPlace::from))
    }

    /// The unexpired place of one pull request.
    pub fn get(&self, pr_id: String, now_epoch: i64) -> Result<Option<ReadingPlace>, FfiError> {
        let now = instant(now_epoch)?;
        Ok(self.lock().places.get(&pr_id, now).map(ReadingPlace::from))
    }

    /// What Continue reading opens: the newest visit.
    pub fn last(&self, now_epoch: i64) -> Result<Option<ReadingPlace>, FfiError> {
        let now = instant(now_epoch)?;
        Ok(self.lock().places.last(now).map(ReadingPlace::from))
    }

    /// Recent reads, newest visit first, unexpired only.
    pub fn recent(&self, now_epoch: i64) -> Result<Vec<ReadingPlace>, FfiError> {
        let now = instant(now_epoch)?;
        Ok(self
            .lock()
            .places
            .recent(now)
            .into_iter()
            .map(ReadingPlace::from)
            .collect())
    }

    /// The node IDs with a place, sorted: what the board marks.
    pub fn marked(&self, now_epoch: i64) -> Result<Vec<String>, FfiError> {
        let now = instant(now_epoch)?;
        Ok(self
            .lock()
            .places
            .marked(now)
            .into_iter()
            .map(str::to_owned)
            .collect())
    }

    /// Forget one place, or a pull request confirmed closed or merged.
    pub fn forget(&self, pr_id: String) -> Option<ReadingPlace> {
        self.lock()
            .places
            .forget(&pr_id)
            .as_ref()
            .map(ReadingPlace::from)
    }

    /// Clear reading history for this account.
    pub fn clear(&self) {
        self.lock().places.clear();
    }

    /// Drop places a full 30 days old; how many went.
    pub fn purge(&self, now_epoch: i64) -> Result<u32, FfiError> {
        let now = instant(now_epoch)?;
        Ok(self.lock().places.purge(now) as u32)
    }

    pub fn len(&self) -> u32 {
        self.lock().places.len() as u32
    }

    pub fn is_empty(&self) -> bool {
        self.lock().places.is_empty()
    }
}

impl ReadingPlaces {
    fn lock(&self) -> std::sync::MutexGuard<'_, ReadingState> {
        self.inner.lock().expect("reading places")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_796_000_000;

    fn place(pr: &str, number: u64) -> ReadingPlace {
        ReadingPlace {
            pr_id: pr.into(),
            repo: "demo-labs/atlas".into(),
            number,
            inserted: 0,
            visited_at_epoch: 0,
            base_ref: "main".into(),
            base_oid: Some("aaaaaaa1".into()),
            head_oid: Some("bbbbbbb2".into()),
            anchor: ReadingAnchor {
                kind: ReadingAnchorKind::Line,
                path: "src/turns.rs".into(),
                side: Some(ReadingSide::New),
                line: Some(23),
                blob: None,
                renamed_from: None,
                thread_id: None,
            },
            threads_visit_cutoff_epoch: Some(NOW - DAY),
            viewed: vec![prmarmot_core::reader::viewed::mark(
                "docs/turns.md",
                Some("1234567abcdef"),
            )
            .unwrap()],
            unviewed: Vec::new(),
        }
    }

    fn places() -> ReadingPlaces {
        ReadingPlaces::new("github.com".into(), "sam".into())
    }

    fn save(store: &ReadingPlaces, pr: &str, number: u64, now: i64) -> Option<ReadingPlace> {
        store
            .save("github.com".into(), "sam".into(), place(pr, number), now)
            .unwrap()
    }

    #[test]
    fn a_desktop_places_file_reads_on_the_ipad_and_back() {
        // Written by the desktop's own path, local's ReadingState.
        let namespace = SnapshotNamespace::new("github.com", "sam");
        let mut desktop = ReadingState::empty(namespace.clone());
        let saved = place("PR_a", 128).into_place().unwrap();
        desktop.places.save(saved, instant(NOW).unwrap());
        let bytes = desktop.to_bytes().unwrap();

        let ipad =
            ReadingPlaces::from_bytes("github.com".into(), "sam".into(), bytes, NOW + 60).unwrap();
        let last = ipad.last(NOW + 60).unwrap().expect("Continue has a place");
        assert_eq!(last.pr_id, "PR_a");
        assert_eq!(last.number, 128);
        assert_eq!(last.visited_at_epoch, NOW);
        assert_eq!(last.anchor.kind, ReadingAnchorKind::Line);
        assert_eq!(
            (last.anchor.side, last.anchor.line),
            (Some(ReadingSide::New), Some(23))
        );
        assert_eq!(last.threads_visit_cutoff_epoch, Some(NOW - DAY));
        assert_eq!(
            last.viewed,
            place("PR_a", 128).viewed,
            "the Viewed marks travel too"
        );

        // And the iPad's bytes are the desktop's format.
        let back = ReadingState::from_bytes(
            namespace,
            &ipad.to_bytes().unwrap(),
            instant(NOW + 60).unwrap(),
        )
        .unwrap();
        assert_eq!(back.places.len(), 1);
    }

    #[test]
    fn thirty_two_places_by_insertion_and_thirty_days_since_the_last_visit() {
        let store = places();
        for n in 1..=33u64 {
            save(&store, &format!("PR_{n}"), n, NOW + n as i64).expect("saved");
        }
        assert_eq!(store.len(), 32);
        assert!(
            store.get("PR_1".into(), NOW + 40).unwrap().is_none(),
            "the first inserted went"
        );
        // A revisit moves it to the front of Recent reads, not its insertion order.
        let again = save(&store, "PR_2", 2, NOW + 100).unwrap();
        assert_eq!(
            again.visited_at_epoch,
            NOW + 100,
            "save stamps the visit with now"
        );
        assert_eq!(store.recent(NOW + 100).unwrap()[0].pr_id, "PR_2");
        save(&store, "PR_34", 34, NOW + 101).unwrap();
        assert!(
            store.get("PR_2".into(), NOW + 101).unwrap().is_none(),
            "eviction is by insertion"
        );

        let marked = store.marked(NOW + 101).unwrap();
        let mut sorted = marked.clone();
        sorted.sort();
        assert_eq!(marked, sorted);
        // 30 days after its visit a place is gone from every list.
        let later = NOW + 34 + 30 * DAY;
        assert!(store
            .recent(later)
            .unwrap()
            .iter()
            .all(|p| p.pr_id != "PR_3"));
        assert!(store.purge(later).unwrap() > 0);
    }

    #[test]
    fn another_accounts_file_and_another_accounts_read_are_refused() {
        let mut theirs = ReadingState::empty(SnapshotNamespace::new("github.com", "alex"));
        let bytes = theirs.to_bytes().unwrap();
        let out = ReadingPlaces::from_bytes("github.com".into(), "sam".into(), bytes, NOW);
        assert!(matches!(out, Err(FfiError::Invalid { .. })));
        let newer = br#"{"schema_version":2,"namespace":{"host":"github.com","account":"sam"},"places":[]}"#;
        let out = ReadingPlaces::from_bytes("github.com".into(), "sam".into(), newer.to_vec(), NOW);
        assert!(
            matches!(out, Err(FfiError::Invalid { ref message }) if message.contains("schema"))
        );

        let store = places();
        let out = store.save("github.com".into(), "alex".into(), place("PR_a", 1), NOW);
        assert!(matches!(out, Err(FfiError::Invalid { .. })));
        assert!(store.is_empty(), "nothing was saved");
    }

    #[test]
    fn an_unfit_place_is_not_kept_and_unfit_optional_fields_are_dropped() {
        let store = places();
        let mut zero = place("PR_a", 0);
        zero.number = 0;
        assert_eq!(
            store
                .save("github.com".into(), "sam".into(), zero, NOW)
                .unwrap(),
            None
        );
        let mut odd = place("PR_b", 7);
        odd.head_oid = Some("not-hex".into());
        odd.anchor.line = None; // a line anchor without a line is a header
        let kept = store
            .save("github.com".into(), "sam".into(), odd, NOW)
            .unwrap()
            .unwrap();
        assert_eq!(kept.head_oid, None);
        assert_eq!(kept.anchor.kind, ReadingAnchorKind::Header);
        assert_eq!(store.forget("PR_b".into()).map(|p| p.number), Some(7));
        assert!(store.is_empty());
    }

    #[test]
    fn the_limits_are_the_desktops() {
        assert_eq!(
            reading_place_limits(),
            ReadingPlaceLimits {
                max_places: 32,
                ttl_days: 30,
                max_bytes: 512 * 1024,
            }
        );
    }
}
