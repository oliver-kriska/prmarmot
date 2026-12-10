//! What the reader holds for a diff at its own ceiling (hub 1545 #3): the
//! live heap after an open and Load remaining files over 100,000 lines of
//! changes, counted by this binary's own allocator. Fictional code, written
//! here.
//!
//! `cargo test -p prmarmot-core --test reader_memory -- --nocapture` prints
//! the numbers.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use prmarmot_core::github::{GhError, TextBody};
use prmarmot_core::reader::admission::{Budget, MAX_TOTAL_LINES};
use prmarmot_core::reader::load;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarded unchanged to the system allocator.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

/// One measurement at a time: the counters are process-wide.
static SERIAL: Mutex<()> = Mutex::new(());

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const PULL: &str = r#"{"node_id":"PR_x","number":7,"title":"T","html_url":"https://github.com/o/r/pull/7","state":"open","changed_files":50,"user":{"login":"sam"},"base":{"ref":"main","sha":"aaaaaaa"},"head":{"ref":"f","sha":"bbbbbbb"}}"#;

/// `files` files of `hunks` hunks, each hunk a header, three context
/// lines, a changed pair and three more context lines: the shape of an
/// ordinary change, lines of 30 to 60 bytes.
fn diff(files: usize, hunks: usize) -> String {
    let mut out = String::new();
    for file in 0..files {
        out.push_str(&format!(
            "diff --git a/src/m{file:02}.rs b/src/m{file:02}.rs\nindex 1111111..2222222 100644\n--- a/src/m{file:02}.rs\n+++ b/src/m{file:02}.rs\n"
        ));
        for hunk in 0..hunks {
            let at = hunk * 20 + 1;
            out.push_str(&format!("@@ -{at},8 +{at},8 @@ fn part_{hunk}()\n"));
            for i in 0..3 {
                out.push_str(&format!("     let keep_{hunk}_{i} = previous(keep_{i});\n"));
            }
            out.push_str(&format!(
                "-    let value_{hunk} = compute(old_{hunk}, 1);\n"
            ));
            out.push_str(&format!(
                "+    let value_{hunk} = compute(new_{hunk}, 2);\n"
            ));
            for i in 3..6 {
                out.push_str(&format!("     let keep_{hunk}_{i} = previous(keep_{i});\n"));
            }
        }
    }
    out
}

/// Open `diff`, Load remaining files, and report what stays live.
fn measure(name: &str, diff: String, files: usize) {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let diff_lines = diff
        .lines()
        .filter(|l| {
            l.starts_with([' ', '+', '-']) && !l.starts_with("---") && !l.starts_with("+++")
        })
        .count();
    assert_eq!(diff_lines, MAX_TOTAL_LINES, "at the ceiling");
    let text_bytes = diff.len();
    let get = |path: &str, _: &[(&str, &str)], _: &str, _: usize| -> Result<TextBody, GhError> {
        Ok(TextBody::Complete(if path.contains("/compare/") {
            diff.clone()
        } else {
            PULL.to_owned()
        }))
    };
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut opened = load::open(&get, "o/r", 7, None, &Budget::DEFAULT, &|| false).unwrap();
    let after_open = LIVE.load(Ordering::Relaxed) - base;
    let shown_at_open = opened.batch.shown.len();
    let out = load::load_remaining(
        &mut opened.batch.entries,
        &mut opened.batch.shown,
        &mut opened.batch.deferred,
        &Budget::DEFAULT,
        &mut opened.used,
        &|| false,
    );
    let held = LIVE.load(Ordering::Relaxed) - base;
    let peak = PEAK.load(Ordering::Relaxed) - base;
    let rows: usize = opened.batch.shown.values().map(|s| s.rows.len()).sum();
    let words: usize = opened.batch.shown.values().map(|s| s.words.len()).sum();
    let mib = |n: usize| n as f64 / 1_048_576.0;
    eprintln!(
        "{name}: {diff_lines} lines in {files} files, {:.1} MiB of text; the open showed \
         {shown_at_open}, Load remaining files {} more ({} browser-only); held {:.1} MiB after \
         the open, {:.1} MiB after Load remaining ({rows} rows, {words} word spans); peak {:.1} MiB",
        mib(text_bytes),
        out.loaded,
        out.browser_only,
        mib(after_open),
        mib(held),
        mib(peak)
    );
    assert_eq!(opened.batch.shown.len(), files, "every file shown");
    // The text once, its rows and its spans: under three times the text.
    assert!(
        held < 3 * text_bytes,
        "held {held} for {text_bytes} of text"
    );
    drop(opened);
}

#[test]
fn a_diff_at_the_ceiling_in_large_files_held_once() {
    // 20 files of 5,000 lines: past the colouring bound, no word spans.
    measure("large files", diff(20, 625), 20);
}

#[test]
fn a_diff_at_the_ceiling_in_coloured_files_held_once() {
    // 50 files of 2,000 lines: inside the colouring bound, with spans.
    measure("coloured files", diff(50, 250), 50);
}
