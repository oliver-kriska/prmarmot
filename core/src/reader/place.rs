//! Reading places: where a person stopped in a pull request's changes, kept
//! per account so Continue and Recent reads can bring them back (spec §6).
//!
//! Decided retention (Oliver, via the coordinator, 2026-12-08): 32 places
//! per account, 30 days since the last deliberate visit. Capacity evicts in
//! strict insertion order, independent of how recently a place was visited;
//! expiry counts from the last visit. Nothing here reads the clock: every
//! operation takes `now`.

use std::collections::VecDeque;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

pub const MAX_READING_PLACES: usize = 32;
pub const READING_PLACE_TTL_DAYS: i64 = 30;
/// One namespace's file, enforced by the store that writes it: room for
/// 32 places at [`super::viewed::MAX_VIEWED_FILES`] each. 512 KiB before
/// the Viewed bound rose to 1,000 marks; a build from before leaves a
/// larger file untouched and keeps its session's places only.
pub const MAX_READING_BYTES: usize = 2 * 1024 * 1024;

/// Field ceilings. A required field over its ceiling rejects the record; an
/// optional one is dropped, never cut into another valid identity.
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_ID_BYTES: usize = 256;
pub const MAX_REF_BYTES: usize = 256;
const MAX_OID_BYTES: usize = 64;

pub fn ttl() -> Duration {
    Duration::days(READING_PLACE_TTL_DAYS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Old,
    New,
}

/// What the place points at. A thread keeps a source or header fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorKind {
    Header,
    Line,
    Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub kind: AnchorKind,
    /// The path on `side`, or the file's path for a header.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The side's blob, evidence for carrying the line to another revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// A confirmed rename: the path the file had before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

/// One saved place. No source, comment text, title, URL or scroll offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The pull request's stable node ID: the key within a namespace.
    pub pr_id: String,
    /// `owner/name` and number, to reopen without a board row.
    pub repo: String,
    pub number: u64,
    /// Insertion order, for capacity eviction; a revisit keeps it.
    pub inserted: u64,
    /// The last deliberate, successful visit: expiry and menu order.
    #[serde(with = "epoch")]
    pub visited_at: DateTime<Utc>,
    /// The target branch when saved, to notice a retarget.
    pub base_ref: String,
    /// The comparison's commits, when verified; unknown ones never qualify
    /// for an exact restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<String>,
    pub anchor: Anchor,
    /// The start of the previous complete Threads visit (spec R31).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "epoch_opt")]
    pub threads_visit_cutoff: Option<DateTime<Utc>>,
    /// Files marked viewed (local only): see [`super::viewed`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewed: Vec<String>,
    /// Files unchecked here at a version GitHub may still call viewed: a
    /// GitHub seed never re-checks them (hub 1166). Same form as `viewed`,
    /// and counted inside the same cap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unviewed: Vec<String>,
    /// The reader said it is done with this pull request: the place leaves
    /// Continue and Recent reads but keeps its marks, until a deliberate
    /// visit saves it again. Absent in files written before it existed,
    /// and ignored by readers that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "epoch_opt")]
    pub finished_at: Option<DateTime<Utc>>,
}

impl Place {
    /// Enforce the field ceilings: `None` when a required field is unfit,
    /// otherwise the place with any unfit optional field removed.
    pub fn validated(mut self) -> Option<Self> {
        let fits = |value: &str, max: usize| !value.is_empty() && value.len() <= max;
        if !fits(&self.pr_id, MAX_ID_BYTES)
            || !fits(&self.repo, MAX_REF_BYTES)
            || !fits(&self.base_ref, MAX_REF_BYTES)
            || !fits(&self.anchor.path, MAX_PATH_BYTES)
            || self.number == 0
        {
            return None;
        }
        let oid = |value: Option<String>| {
            value.filter(|v| {
                !v.is_empty()
                    && v.len() <= MAX_OID_BYTES
                    && v.bytes().all(|b| b.is_ascii_hexdigit())
            })
        };
        self.base_oid = oid(self.base_oid.take());
        self.head_oid = oid(self.head_oid.take());
        self.anchor.blob = oid(self.anchor.blob.take());
        self.anchor.renamed_from = self
            .anchor
            .renamed_from
            .take()
            .filter(|v| fits(v, MAX_PATH_BYTES));
        self.anchor.thread_id = self
            .anchor
            .thread_id
            .take()
            .filter(|v| fits(v, MAX_ID_BYTES));
        // Unfit marks are dropped, duplicates kept once, the rest capped.
        self.viewed = super::viewed::merge(&self.viewed, &[], &Default::default());
        self.unviewed = super::viewed::merge(&self.unviewed, &[], &Default::default());
        self.unviewed
            .truncate(super::viewed::MAX_VIEWED_FILES.saturating_sub(self.viewed.len()));
        if self.anchor.kind == AnchorKind::Thread && self.anchor.thread_id.is_none() {
            self.anchor.kind = if self.anchor.line.is_some() {
                AnchorKind::Line
            } else {
                AnchorKind::Header
            };
        }
        if self.anchor.kind == AnchorKind::Line
            && (self.anchor.line.is_none() || self.anchor.side.is_none())
        {
            self.anchor.kind = AnchorKind::Header;
            self.anchor.line = None;
        }
        Some(self)
    }

    fn expired(&self, now: DateTime<Utc>) -> bool {
        // A visit too near the end of time to add the TTL to is not a
        // trustworthy record: treat it as expired rather than panic.
        self.visited_at
            .checked_add_signed(ttl())
            .is_none_or(|end| now >= end)
    }
}

/// One account's places, in insertion order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Places {
    places: VecDeque<Place>,
    next: u64,
}

impl Places {
    /// Restore from storage: invalid records dropped, duplicates and
    /// overflow rejected rather than repaired.
    pub fn restore(places: Vec<Place>, now: DateTime<Utc>) -> Result<Self, String> {
        if places.len() > MAX_READING_PLACES {
            return Err("more places than the bound".into());
        }
        let mut restored = Places::default();
        for place in places {
            let mut place = place.validated().ok_or("a place with an unfit field")?;
            // A visit stamped ahead of the clock (set ahead, then fixed)
            // counts as a visit now: never first forever, never past its TTL.
            place.visited_at = place.visited_at.min(now);
            place.finished_at = place.finished_at.map(|at| at.min(now));
            if restored.places.iter().any(|p| p.pr_id == place.pr_id) {
                return Err("two places for one pull request".into());
            }
            restored.places.push_back(place);
        }
        restored
            .places
            .make_contiguous()
            .sort_by_key(|place| place.inserted);
        // Only the order of insertion matters, so renumber from zero: a
        // stored counter near its limit can then never overflow.
        for (order, place) in restored.places.iter_mut().enumerate() {
            place.inserted = order as u64;
        }
        restored.next = restored.places.len() as u64;
        restored.purge(now);
        Ok(restored)
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// Drop places whose last visit is a full TTL old or older.
    pub fn purge(&mut self, now: DateTime<Utc>) -> usize {
        let before = self.places.len();
        self.places.retain(|place| !place.expired(now));
        before - self.places.len()
    }

    /// Save a deliberate visit. A known pull request keeps its insertion
    /// order; a new one is appended and the oldest inserted is evicted past
    /// the bound. A visit reads the pull request again, so a finished place
    /// is no longer finished. `None` when the place has an unfit required
    /// field.
    pub fn save(&mut self, place: Place, now: DateTime<Utc>) -> Option<&Place> {
        let mut place = place.validated()?;
        self.purge(now);
        place.visited_at = now;
        place.finished_at = None;
        match self.places.iter().position(|p| p.pr_id == place.pr_id) {
            Some(index) => {
                place.inserted = self.places[index].inserted;
                self.places[index] = place;
                self.places.get(index)
            }
            None => {
                place.inserted = self.next;
                self.next += 1;
                self.places.push_back(place);
                while self.places.len() > MAX_READING_PLACES {
                    self.evict_oldest();
                }
                self.places.back()
            }
        }
    }

    /// Evict one place, past the 32 slots or for a store over its byte
    /// ceiling: the oldest inserted finished place first, since the reader
    /// is done with it, else the oldest inserted.
    pub fn evict_oldest(&mut self) -> Option<Place> {
        match self.places.iter().position(|p| p.finished_at.is_some()) {
            Some(index) => self.places.remove(index),
            None => self.places.pop_front(),
        }
    }

    /// The pull requests with a place to resume, sorted: what the board
    /// marks (R37). It changes on a first save, a finish and the visit
    /// after it, an eviction, an expiry, Forget and Clear, never on a
    /// revisit. A finished place keeps its marks but has nothing to resume.
    pub fn marked(&self, now: DateTime<Utc>) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .places
            .iter()
            .filter(|p| !p.expired(now) && p.finished_at.is_none())
            .map(|p| p.pr_id.as_str())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The unexpired place of `pr_id` (P16: a long-running app may hold
    /// one past its TTL until the next purge).
    pub fn get(&self, pr_id: &str, now: DateTime<Utc>) -> Option<&Place> {
        self.places
            .iter()
            .find(|place| place.pr_id == pr_id && !place.expired(now))
    }

    /// The reader is done with this pull request: its place leaves
    /// Continue and Recent reads and keeps everything else, its Viewed
    /// marks included, until the next deliberate visit ([`Places::save`])
    /// or its expiry. Neither its visit time nor its insertion order
    /// changes. False when there is no unexpired place still being read:
    /// nothing left Continue.
    pub fn finish(&mut self, pr_id: &str, now: DateTime<Utc>) -> bool {
        match self.places.iter_mut().find(|place| {
            place.pr_id == pr_id && !place.expired(now) && place.finished_at.is_none()
        }) {
            Some(place) => {
                place.finished_at = Some(now);
                true
            }
            None => false,
        }
    }

    /// Undo [`Places::finish`]: the place is back in Continue and Recent
    /// reads where it was, nothing else changed. False when there is no
    /// unexpired finished place of `pr_id`.
    pub fn unfinish(&mut self, pr_id: &str, now: DateTime<Utc>) -> bool {
        match self.places.iter_mut().find(|place| {
            place.pr_id == pr_id && !place.expired(now) && place.finished_at.is_some()
        }) {
            Some(place) => {
                place.finished_at = None;
                true
            }
            None => false,
        }
    }

    /// Forget this place, or a pull request confirmed closed or merged.
    pub fn forget(&mut self, pr_id: &str) -> Option<Place> {
        let index = self.places.iter().position(|place| place.pr_id == pr_id)?;
        self.places.remove(index)
    }

    pub fn clear(&mut self) {
        self.places.clear();
    }

    /// Recent reads: newest deliberate visit first, unexpired and not
    /// finished.
    pub fn recent(&self, now: DateTime<Utc>) -> Vec<&Place> {
        let mut list: Vec<&Place> = self
            .places
            .iter()
            .filter(|p| !p.expired(now) && p.finished_at.is_none())
            .collect();
        list.sort_by(|a, b| {
            b.visited_at
                .cmp(&a.visited_at)
                .then(b.inserted.cmp(&a.inserted))
        });
        list
    }

    /// What Continue opens.
    pub fn last(&self, now: DateTime<Utc>) -> Option<&Place> {
        self.recent(now).into_iter().next()
    }

    /// In insertion order, for storage.
    pub fn iter(&self) -> impl Iterator<Item = &Place> {
        self.places.iter()
    }
}

/// Times as whole Unix seconds: small, and no serde feature on chrono.
mod epoch {
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(time: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(time.timestamp())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
        let secs = i64::deserialize(d)?;
        DateTime::from_timestamp(secs, 0)
            .ok_or_else(|| serde::de::Error::custom("time out of range"))
    }
}

mod epoch_opt {
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(time: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
        match time {
            Some(time) => s.serialize_some(&time.timestamp()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
        match Option::<i64>::deserialize(d)? {
            None => Ok(None),
            Some(secs) => DateTime::from_timestamp(secs, 0)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom("time out of range")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(day: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap() + Duration::days(day)
    }

    /// Earlier finding #14: a visit stamped in the future (the clock was
    /// set ahead, then fixed) is read as a visit now, so it neither stays
    /// first in Continue nor outlives its TTL.
    #[test]
    fn a_future_visit_is_read_as_now() {
        let mut ahead = place(1);
        ahead.visited_at = at(400);
        let mut today = place(2);
        today.visited_at = at(0);
        let restored = Places::restore(vec![ahead, today], at(0)).unwrap();
        assert!(restored.iter().all(|p| p.visited_at <= at(0)));
        assert!(restored.get("PR_1", at(30)).is_none(), "expires 30 days on");
    }

    /// P16: a place that expires while the app runs is gone from the
    /// row marks and from a row's lookup, as from Recent reads.
    #[test]
    fn an_expired_place_is_neither_marked_nor_found() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(20));
        assert_eq!(places.marked(at(25)), ["PR_1", "PR_2"]);
        assert!(places.get("PR_1", at(25)).is_some());
        // Thirty days after its visit PR_1 has expired, unpurged.
        assert_eq!(places.marked(at(30)), ["PR_2"]);
        assert!(places.get("PR_1", at(30)).is_none());
        assert!(places.get("PR_2", at(30)).is_some());
    }

    fn place(n: u64) -> Place {
        Place {
            pr_id: format!("PR_{n}"),
            repo: "tools/demo".into(),
            number: n,
            inserted: 0,
            visited_at: at(0),
            base_ref: "main".into(),
            base_oid: Some("1".repeat(40)),
            head_oid: Some("2".repeat(40)),
            anchor: Anchor {
                kind: AnchorKind::Line,
                path: "src/retry.rs".into(),
                side: Some(Side::New),
                line: Some(86),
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

    /// R49's store: places are kept per pull request, so saving A again
    /// leaves B's untouched. A stack-layer switch A → B → A relies on it;
    /// the app's switch itself is not modelled here (review b8ef629).
    #[test]
    fn places_are_kept_per_pull_request() {
        let mut places = Places::default();
        let mut a = place(41);
        a.anchor.line = Some(40);
        let mut b = place(42);
        b.anchor.line = Some(7);
        places.save(b, at(0)).unwrap();
        places.save(a, at(0)).unwrap();
        let line = |places: &Places, id: &str| places.get(id, at(0)).and_then(|p| p.anchor.line);
        assert_eq!(line(&places, "PR_41"), Some(40));
        assert_eq!(line(&places, "PR_42"), Some(7));
        let mut a_again = place(41);
        a_again.anchor.line = Some(55);
        places.save(a_again, at(0)).unwrap();
        assert_eq!(line(&places, "PR_41"), Some(55));
        assert_eq!(line(&places, "PR_42"), Some(7));
        assert_eq!(places.len(), 2);
    }

    /// R43: reaching the end is not finishing. A place on the last line of
    /// the last file is saved like any other; with the store full,
    /// revisiting a pull request there evicts nothing and keeps its order.
    /// Only an explicit [`Places::finish`] finishes a place.
    #[test]
    fn reaching_the_last_line_is_neither_an_eviction_nor_a_removal() {
        let mut places = Places::default();
        // All saved on one day, well inside the TTL.
        for n in 1..=MAX_READING_PLACES as u64 {
            places.save(place(n), at(0)).unwrap();
        }
        let mut end = place(1);
        end.anchor.path = "zz/last.rs".into();
        end.anchor.line = Some(9_999);
        let later = at(1);
        assert_eq!(
            places.save(end, later).map(|p| (p.inserted, p.anchor.line)),
            Some((0, Some(9_999)))
        );
        assert_eq!(places.len(), MAX_READING_PLACES);
        assert_eq!(places.marked(later).len(), MAX_READING_PLACES);
        assert_eq!(
            places.get("PR_1", later).and_then(|p| p.anchor.line),
            Some(9_999)
        );
    }

    #[test]
    fn the_marked_set_changes_only_when_a_pull_request_gains_or_loses_a_place() {
        let mut places = Places::default();
        for n in 1..=32 {
            places.save(place(n), at(0));
        }
        let before: Vec<String> = places.marked(at(1)).iter().map(|s| s.to_string()).collect();
        // A revisit is not a change of marks.
        places.save(place(5), at(1));
        assert_eq!(places.marked(at(1)), before);
        // A 33rd evicts the first: one gained, one lost.
        places.save(place(33), at(1));
        let after = places.marked(at(1));
        assert!(after.contains(&"PR_33") && !after.contains(&"PR_1"));
        places.forget("PR_33");
        assert!(!places.marked(at(1)).contains(&"PR_33"));
        places.clear();
        assert!(places.marked(at(1)).is_empty());
    }

    #[test]
    fn a_revisit_does_not_save_the_first_place_from_fifo_eviction() {
        let mut places = Places::default();
        for n in 1..=32 {
            places.save(place(n), at(0));
        }
        // Revisit the first, then insert a 33rd: insertion order still evicts it.
        places.save(place(1), at(1));
        assert_eq!(places.last(at(1)).unwrap().pr_id, "PR_1");
        places.save(place(33), at(2));
        assert_eq!(places.len(), MAX_READING_PLACES);
        assert!(places.get("PR_1", at(2)).is_none());
        assert!(places.get("PR_2", at(2)).is_some() && places.get("PR_33", at(2)).is_some());
    }

    #[test]
    fn a_record_at_the_edge_of_time_or_counter_cannot_panic_the_loader() {
        let mut late = place(1);
        late.visited_at = DateTime::<Utc>::MAX_UTC - Duration::days(1);
        late.inserted = u64::MAX;
        let mut early = place(2);
        early.inserted = u64::MAX - 1;
        let mut places = Places::restore(vec![late, early], at(0)).expect("restores");
        // The far-future visit is read as a visit now (finding #14), so
        // its expiry is computable and it stays.
        assert_eq!(places.len(), 2);
        assert!(places.get("PR_2", at(2)).is_some());
        assert_eq!(places.get("PR_1", at(0)).unwrap().visited_at, at(0));
        // Insertion after a counter near its limit keeps FIFO order.
        places.save(place(3), at(1));
        assert_eq!(places.len(), 3);
    }

    #[test]
    fn expiry_is_at_the_boundary_and_counts_from_the_last_visit() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(10));
        let boundary = at(0) + ttl();
        assert_eq!(places.recent(boundary - Duration::seconds(1)).len(), 2);
        assert_eq!(places.recent(boundary).len(), 1, "expires at the boundary");
        // Looking does not extend; only a save does.
        let _ = places.recent(at(29));
        assert_eq!(places.purge(boundary), 1);
        places.save(place(2), at(39));
        assert_eq!(
            places.purge(at(10) + ttl()),
            0,
            "the revisit moved its expiry"
        );
    }

    #[test]
    fn recent_reads_are_newest_visit_first_and_continue_takes_the_newest() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(1));
        places.save(place(1), at(2));
        let order: Vec<_> = places.recent(at(3)).iter().map(|p| p.number).collect();
        assert_eq!(order, vec![1, 2]);
        assert_eq!(places.last(at(3)).unwrap().number, 1);
    }

    #[test]
    fn viewed_marks_are_checked_deduplicated_and_capped() {
        use super::super::viewed::{mark, MAX_VIEWED_FILES};
        let blob = "0123456789abcdef";
        let good = mark("a.rs", Some(blob)).unwrap();
        let mut p = place(1);
        p.viewed = vec![good.clone(), "not a mark".into(), good.clone()];
        assert_eq!(p.clone().validated().unwrap().viewed, vec![good]);
        p.viewed = (0..MAX_VIEWED_FILES + 3)
            .map(|n| mark(&format!("f{n}"), Some(blob)).unwrap())
            .collect();
        assert_eq!(p.validated().unwrap().viewed.len(), MAX_VIEWED_FILES);
    }

    #[test]
    fn unchecks_are_checked_too_and_share_the_cap_with_marks() {
        use super::super::viewed::{mark, MAX_VIEWED_FILES};
        let blob = "0123456789abcdef";
        let mut p = place(1);
        p.viewed = (0..60)
            .map(|n| mark(&format!("v{n}"), Some(blob)).unwrap())
            .collect();
        // 20 more than the room the marks leave.
        p.unviewed = (0..MAX_VIEWED_FILES - 40)
            .map(|n| mark(&format!("u{n}"), Some(blob)).unwrap())
            .chain(["junk".to_owned()])
            .collect();
        let p = p.validated().unwrap();
        assert_eq!(p.viewed.len(), 60);
        assert_eq!(p.unviewed.len(), MAX_VIEWED_FILES - 60);
        assert!(!p.unviewed.contains(&"junk".to_owned()));
    }

    #[test]
    fn forget_removes_exactly_one_and_clear_removes_all() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(0));
        assert!(places.forget("PR_1").is_some());
        assert!(places.forget("PR_1").is_none());
        assert_eq!(places.len(), 1);
        places.clear();
        assert!(places.is_empty());
    }

    #[test]
    fn unfit_fields_reject_or_drop_but_never_truncate() {
        let mut long = place(1);
        long.anchor.path = "x".repeat(MAX_PATH_BYTES + 1);
        assert!(long.validated().is_none());
        let mut optional = place(1);
        optional.anchor.renamed_from = Some("y".repeat(MAX_PATH_BYTES + 1));
        optional.head_oid = Some("not hex".into());
        let kept = optional.validated().unwrap();
        assert_eq!(kept.anchor.renamed_from, None);
        assert_eq!(kept.head_oid, None);
        let mut thread = place(1);
        thread.anchor.kind = AnchorKind::Thread;
        thread.anchor.thread_id = Some("t".repeat(MAX_ID_BYTES + 1));
        assert_eq!(
            thread.validated().unwrap().anchor.kind,
            AnchorKind::Line,
            "falls back to its line"
        );
    }

    #[test]
    fn restore_rejects_duplicates_and_overflow_and_keeps_insertion_order() {
        let mut a = place(1);
        a.inserted = 5;
        let mut b = place(2);
        b.inserted = 3;
        let restored = Places::restore(vec![a.clone(), b], at(1)).unwrap();
        assert_eq!(
            restored.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert!(Places::restore(vec![a.clone(), a], at(1)).is_err());
        let many: Vec<_> = (1..=33).map(place).collect();
        assert!(Places::restore(many, at(1)).is_err());
        let mut restored = restored;
        restored.save(place(3), at(1));
        assert_eq!(
            restored.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![2, 1, 3],
            "new insertions continue the order"
        );
        let newest = restored.get("PR_3", at(1)).unwrap().inserted;
        assert!(restored.iter().all(|p| p.inserted <= newest));
    }

    /// A finished place leaves Continue and Recent reads and keeps its
    /// marks, anchor, visit time and order; the board's marks still list
    /// it (whether they should is the front end's to decide).
    #[test]
    fn a_finished_place_leaves_continue_and_keeps_its_marks() {
        use super::super::viewed::mark;
        let mut places = Places::default();
        let mut read = place(1);
        read.viewed = vec![mark("src/retry.rs", Some("0123456789abcdef")).unwrap()];
        places.save(read, at(0));
        places.save(place(2), at(1));
        assert_eq!(places.last(at(2)).unwrap().pr_id, "PR_2");
        assert!(places.finish("PR_2", at(2)));
        assert_eq!(
            places.last(at(2)).unwrap().pr_id,
            "PR_1",
            "Continue skips it"
        );
        let recent: Vec<&str> = places
            .recent(at(2))
            .iter()
            .map(|p| p.pr_id.as_str())
            .collect();
        assert_eq!(recent, ["PR_1"]);
        assert!(places.finish("PR_1", at(2)));
        assert!(places.last(at(2)).is_none() && places.recent(at(2)).is_empty());
        let kept = places.get("PR_1", at(2)).expect("still kept");
        assert_eq!(kept.viewed.len(), 1, "its Viewed marks stay");
        assert_eq!((kept.visited_at, kept.inserted), (at(0), 0));
        assert_eq!(kept.finished_at, Some(at(2)));
        assert!(
            places.marked(at(2)).is_empty(),
            "no Resume on the board rows"
        );
        // Expiry still counts from the last visit.
        assert!(places.get("PR_1", at(0) + ttl()).is_none());
    }

    /// A deliberate visit reads the pull request again: saved, it is back
    /// in Continue and no longer finished, its order unchanged.
    #[test]
    fn a_visit_after_finishing_brings_the_place_back() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(0));
        places.finish("PR_1", at(1));
        let mut again = place(1);
        // Even a place handed back with its finish still on it.
        again.finished_at = Some(at(1));
        let saved = places.save(again, at(3)).unwrap();
        assert_eq!((saved.finished_at, saved.inserted), (None, 0));
        assert_eq!(places.last(at(3)).unwrap().pr_id, "PR_1");
    }

    #[test]
    fn only_a_kept_unexpired_place_can_be_finished() {
        let mut places = Places::default();
        assert!(!places.finish("PR_1", at(0)), "no place");
        places.save(place(1), at(0));
        assert!(!places.finish("PR_1", at(0) + ttl()), "expired");
        assert!(places.finish("PR_1", at(29)));
        assert!(
            !places.finish("PR_1", at(29)),
            "already finished: nothing left"
        );
        assert_eq!(
            places.get("PR_1", at(29)).unwrap().finished_at,
            Some(at(29))
        );
    }

    /// With every slot taken, a new place evicts the oldest finished one
    /// before any place still being read; with none finished, the oldest
    /// inserted as before. The byte ceiling's eviction follows the same
    /// order.
    #[test]
    fn a_full_store_evicts_finished_places_first() {
        let mut places = Places::default();
        for n in 1..=MAX_READING_PLACES as u64 {
            places.save(place(n), at(0));
        }
        places.finish("PR_9", at(1));
        places.finish("PR_5", at(2));
        places.save(place(100), at(3));
        let ids: Vec<&str> = places.iter().map(|p| p.pr_id.as_str()).collect();
        assert!(
            !ids.contains(&"PR_5"),
            "oldest inserted finished goes first"
        );
        assert!(ids.contains(&"PR_1") && ids.contains(&"PR_9"));
        assert_eq!(places.evict_oldest().unwrap().pr_id, "PR_9");
        assert_eq!(places.evict_oldest().unwrap().pr_id, "PR_1", "then FIFO");
        assert_eq!(places.len(), MAX_READING_PLACES - 2);
    }

    /// Undo of Done reading: back in Continue, Recent reads and the board's
    /// marks, where it was; nothing to undo for an active or missing place.
    #[test]
    fn a_finish_can_be_undone() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(1));
        assert!(!places.unfinish("PR_2", at(2)), "not finished");
        places.finish("PR_2", at(2));
        assert!(places.unfinish("PR_2", at(2)));
        assert_eq!(places.last(at(2)).unwrap().pr_id, "PR_2");
        assert_eq!(places.marked(at(2)), ["PR_1", "PR_2"]);
        let back = places.get("PR_2", at(2)).unwrap();
        assert_eq!((back.visited_at, back.inserted), (at(1), 1));
        assert!(!places.unfinish("PR_3", at(2)));
    }

    /// Clear reading history leaves no finished record behind either.
    #[test]
    fn clear_takes_finished_places_too() {
        let mut places = Places::default();
        places.save(place(1), at(0));
        places.save(place(2), at(0));
        places.finish("PR_1", at(1));
        places.clear();
        assert!(places.is_empty() && places.get("PR_1", at(1)).is_none());
    }

    /// The reading file stays readable both ways. A file written before
    /// finishing existed has no `finished_at` and loads unfinished; a
    /// finished place written now loads in a reader that predates the
    /// field (`V024Place` is v0.24.0's `Place`, attributes included),
    /// which ignores it, so the place is simply back under Continue there.
    #[test]
    fn finished_places_round_trip_and_older_readers_ignore_the_field() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct V024Place {
            pr_id: String,
            repo: String,
            number: u64,
            inserted: u64,
            #[serde(with = "epoch")]
            visited_at: DateTime<Utc>,
            base_ref: String,
            #[serde(default)]
            base_oid: Option<String>,
            #[serde(default)]
            head_oid: Option<String>,
            anchor: Anchor,
            #[serde(default, with = "epoch_opt")]
            threads_visit_cutoff: Option<DateTime<Utc>>,
            #[serde(default)]
            viewed: Vec<String>,
            #[serde(default)]
            unviewed: Vec<String>,
        }
        let mut places = Places::default();
        let mut p = place(1);
        p.viewed = vec![super::super::viewed::mark("a.rs", Some("0123456789")).unwrap()];
        places.save(p, at(0));
        places.finish("PR_1", at(1));
        let written = serde_json::to_string(places.get("PR_1", at(1)).unwrap()).unwrap();
        assert!(written.contains(&format!("\"finished_at\":{}", at(1).timestamp())));
        // Read back now: the same place, still finished.
        let back: Place = serde_json::from_str(&written).unwrap();
        assert_eq!(&back, places.get("PR_1", at(1)).unwrap());
        // Read by v0.24.0: accepted, the field ignored, the marks kept.
        let old: V024Place = serde_json::from_str(&written).expect("v0.24.0 reads it");
        assert_eq!((old.pr_id.as_str(), old.viewed.len()), ("PR_1", 1));
        // Written by v0.24.0 (no field at all): read as unfinished.
        let v024 = r#"{"pr_id":"PR_9","repo":"demo-labs/atlas","number":9,"inserted":0,
            "visited_at":1796000000,"base_ref":"main",
            "anchor":{"kind":"header","path":"src/turns.rs"}}"#;
        let p: Place = serde_json::from_str(v024).unwrap();
        assert_eq!(p.finished_at, None);
        let mut restored = Places::restore(vec![p], at(0)).unwrap();
        assert_eq!(restored.last(at(0)).unwrap().pr_id, "PR_9");
        assert!(restored.finish("PR_9", at(0)));
        // Without the field the bytes are exactly what v0.24.0 wrote.
        let unfinished = serde_json::to_string(&place(3)).unwrap();
        assert!(!unfinished.contains("finished_at"));
    }
}
