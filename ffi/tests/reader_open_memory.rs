//! What the reader allocates when a very large pull request is opened: a
//! counting global allocator around the iPad's own route (ReaderClient ->
//! ReaderSession over a fake reader transport) and around core's stages on
//! their own. Investigation harness, ignored by default; run it by name:
//!
//!     cargo test --release -p prmarmot-ffi --test reader_open_memory -- --ignored --nocapture --test-threads=1
//!
//! Every diff here is generated text: no real pull request's content.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

use futures::executor::block_on;
use prmarmot_ffi::{
    BoundedRequest, BoundedResponse, ClientConfig, FfiError, GithubTransport, GraphqlRequest,
    HttpResponse, ReaderCancel, ReaderClient, ReaderOpen, ReaderSession, ReaderTransport,
    RestRequest, TokenSource,
};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let live = LIVE.fetch_add(by, Relaxed) + by;
    PEAK.fetch_max(live, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
            BYTES.fetch_add(layout.size(), Relaxed);
            COUNT.fetch_add(1, Relaxed);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            grew(layout.size());
            BYTES.fetch_add(layout.size(), Relaxed);
            COUNT.fetch_add(1, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let out = unsafe { System.realloc(ptr, layout, new_size) };
        if !out.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Relaxed);
            }
            BYTES.fetch_add(new_size, Relaxed);
            COUNT.fetch_add(1, Relaxed);
        }
        out
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const MB: f64 = 1024.0 * 1024.0;

/// One stage's figures: peak live above what was live when it started,
/// bytes and allocations it made, and what it left live.
struct Stage {
    start: usize,
    bytes: usize,
    count: usize,
    at: std::time::Instant,
}

impl Stage {
    fn begin() -> Self {
        let start = LIVE.load(Relaxed);
        PEAK.store(start, Relaxed);
        Self {
            start,
            bytes: BYTES.load(Relaxed),
            count: COUNT.load(Relaxed),
            at: std::time::Instant::now(),
        }
    }

    fn end(self, label: &str) {
        let live = LIVE.load(Relaxed);
        println!(
            "| {label} | {:.1} | {:.1} | {:.1} | {} | {:+.1} | {:.1} | {:.1} |",
            (PEAK.load(Relaxed) - self.start) as f64 / MB,
            PEAK.load(Relaxed) as f64 / MB,
            (BYTES.load(Relaxed) - self.bytes) as f64 / MB,
            COUNT.load(Relaxed) - self.count,
            (live as f64 - self.start as f64) / MB,
            live as f64 / MB,
            self.at.elapsed().as_secs_f64() * 1000.0,
        );
    }
}

fn header(title: &str) {
    println!("\n### {title}\n");
    println!("| stage | peak above start MB | peak live MB | allocated MB | allocations | live change MB | live after MB | ms |");
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");
}

// ---- generated diffs ----------------------------------------------------

struct File {
    path: String,
    patch: String,
}

/// Three small files and three generated tables sharing `lines` added
/// lines: the shape of the iPad's long-diff check.
fn tables(lines: usize) -> Vec<File> {
    let mut files = vec![
        File {
            path: "src/alpha.rs".into(),
            patch: "@@ -1,3 +1,4 @@\n fn one() {}\n-fn two() {}\n+fn two() -> u8 { 2 }\n+fn three() {}\n fn four() {}\n".into(),
        },
        File {
            path: "src/beta.rs".into(),
            patch: "@@ -5,2 +5,2 @@\n let a = 1;\n-let b = 2;\n+let b = 3;\n".into(),
        },
        File {
            path: "tests/gamma.rs".into(),
            patch: "@@ -1,1 +1,2 @@\n #[test]\n+fn added() {}\n".into(),
        },
    ];
    let each = lines.div_ceil(3);
    for part in 1..=3 {
        let count = each.min(lines.saturating_sub(each * (part - 1)));
        if count == 0 {
            break;
        }
        let mut patch = format!("@@ -0,0 +1,{count} @@\n");
        for n in 1..=count {
            patch.push_str(&format!(
                "+    Row {{ key: {n}, label: \"row-{n}\", bucket: {} }},\n",
                n % 89
            ));
        }
        files.push(File {
            path: format!("src/generated/table_{part}.rs"),
            patch,
        });
    }
    files
}

/// `lines` changed lines (added plus removed) over many modified files of
/// mixed sizes, each hunk ten removed and ten added lines that differ by a
/// word, between three lines of context: a spread like a large refactor.
fn spread(lines: usize) -> Vec<File> {
    const SIZES: [usize; 8] = [20, 60, 140, 300, 600, 1_000, 1_600, 3_000];
    let mut files = Vec::new();
    let mut left = lines;
    let mut i = 0;
    while left > 0 {
        let changed = SIZES[i % SIZES.len()].min(left);
        left -= changed;
        let hunks = changed.div_ceil(20);
        let mut patch = String::new();
        let (mut old, mut new) = (1usize, 1usize);
        let mut remaining = changed;
        for h in 0..hunks {
            let here = remaining.min(20);
            remaining -= here;
            let removed = here / 2;
            let added = here - removed;
            let old_len = 6 + removed;
            let new_len = 6 + added;
            patch.push_str(&format!(
                "@@ -{old},{old_len} +{new},{new_len} @@ fn block_{h}()\n"
            ));
            for c in 0..3 {
                patch.push_str(&format!("     let before_{c} = context({h}, {c});\n"));
            }
            for r in 0..removed {
                patch.push_str(&format!("-    total += weigh(item_{r}, limit_{h}) * 3;\n"));
            }
            for a in 0..added {
                patch.push_str(&format!("+    total += weigh(item_{a}, bound_{h}) * 4;\n"));
            }
            for c in 0..3 {
                patch.push_str(&format!("     let after_{c} = context({h}, {c});\n"));
            }
            old += old_len + 10;
            new += new_len + 10;
        }
        files.push(File {
            path: format!("crates/part_{:02}/src/module_{i:04}.rs", i % 37),
            patch,
        });
        i += 1;
    }
    files
}

fn diff_of(files: &[File]) -> String {
    let mut text = String::new();
    for file in files {
        let added = file.patch.starts_with("@@ -0,0");
        let old = if added {
            "/dev/null".to_owned()
        } else {
            format!("a/{}", file.path)
        };
        text.push_str(&format!("diff --git a/{0} b/{0}\n", file.path));
        if added {
            text.push_str("new file mode 100644\n");
        }
        text.push_str(&format!(
            "index 1111111..2222222 100644\n--- {old}\n+++ b/{}\n",
            file.path
        ));
        text.push_str(&file.patch);
    }
    text
}

fn pull(files: usize) -> String {
    format!(
        r#"{{"number":7,"node_id":"PR_mem","title":"Generated","html_url":"https://github.com/o/r/pull/7","state":"open","changed_files":{files},"user":{{"login":"sam"}},"base":{{"ref":"main","sha":"aaaaaaa1"}},"head":{{"ref":"gen","sha":"bbbbbbb2"}}}}"#
    )
}

// ---- the fake wire ------------------------------------------------------

struct Fake {
    diff: Vec<u8>,
    pull: String,
}

#[async_trait::async_trait]
impl ReaderTransport for Fake {
    async fn fetch(&self, request: BoundedRequest) -> Result<BoundedResponse, FfiError> {
        // A copy per answer, as lowering Swift's Data into Rust makes one.
        let body = if request.url.contains("/compare/") {
            self.diff.clone()
        } else {
            self.pull.clone().into_bytes()
        };
        Ok(BoundedResponse {
            status: 200,
            headers: Vec::new(),
            over_limit: body.len() as u64 > request.max_bytes,
            body,
        })
    }
}

#[async_trait::async_trait]
impl GithubTransport for Fake {
    async fn send(&self, _: GraphqlRequest) -> Result<HttpResponse, FfiError> {
        Err(FfiError::NotAuthenticated)
    }

    async fn get(&self, _: RestRequest) -> Result<HttpResponse, FfiError> {
        Err(FfiError::NotAuthenticated)
    }
}

struct Token;

#[async_trait::async_trait]
impl TokenSource for Token {
    async fn token(&self) -> Result<String, FfiError> {
        Ok("ghu_offline".into())
    }
}

fn open(fake: Arc<Fake>) -> Arc<ReaderSession> {
    let client = ReaderClient::new(
        ClientConfig {
            host: "github.com".into(),
            viewer: "me".into(),
            user_agent: "prmarmot-memory/0".into(),
        },
        fake.clone(),
        fake,
        Arc::new(Token),
    );
    let opened =
        block_on(client.open_session("o/r".into(), 7, None, Arc::new(ReaderCancel::new())))
            .expect("bridge");
    match opened {
        ReaderOpen::Opened { session } => session,
        ReaderOpen::Failed { failure } => panic!("open failed: {}", failure.sentence),
        ReaderOpen::Cancelled => panic!("cancelled"),
    }
}

/// What the iPad's ReaderModel.reload() asks for.
fn reload(session: &ReaderSession) -> usize {
    let summary = session.summary();
    let files = session.files();
    summary.files as usize + files.len()
}

/// The first `pages` pages of 500 rows of `path`, kept as the iPad keeps
/// up to eight.
fn scroll(session: &ReaderSession, path: &str, pages: u32) -> usize {
    let mut kept = Vec::new();
    for page in 0..pages {
        if let Ok(rows) = session.rows(path.into(), page * 500, 500) {
            kept.push(rows);
        }
    }
    kept.iter().map(Vec::len).sum()
}

fn ipad_route(lines: usize) {
    let files = tables(lines);
    let diff = diff_of(&files);
    header(&format!(
        "iPad route, tables shape: {lines} added lines in 3 tables + 3 small files, diff {:.1} MB",
        diff.len() as f64 / MB
    ));
    let fake = Arc::new(Fake {
        pull: pull(files.len()),
        diff: diff.into_bytes(),
    });
    drop(files);
    let stage = Stage::begin();
    let session = open(fake.clone());
    stage.end("open_session (identity, whole diff, scan, admit)");
    let stage = Stage::begin();
    reload(&session);
    let first = session
        .files()
        .into_iter()
        .find(|file| file.rows > 0)
        .map(|file| file.path)
        .expect("a shown file");
    scroll(&session, &first, 1);
    stage.end("first screen: summary + files + one 500-row page");
    for part in 1..=3 {
        let path = format!("src/generated/table_{part}.rs");
        let stage = Stage::begin();
        let loaded = session.load_file(path.clone()).expect("load file");
        stage.end(&format!("load_file table_{part} ({} rows)", loaded.rows));
        let stage = Stage::begin();
        reload(&session);
        stage.end(&format!("reload after table_{part} (summary + files)"));
        let stage = Stage::begin();
        let rows = scroll(&session, &path, 8);
        stage.end(&format!(
            "eight 500-row pages of table_{part} ({rows} rows)"
        ));
    }
    let stage = Stage::begin();
    let split = session
        .split_rows("src/generated/table_1.rs".into(), 0, 500)
        .map_or(0, |rows| rows.len());
    stage.end(&format!("one split page of table_1 ({split} pairs)"));
    let stage = Stage::begin();
    drop(session);
    drop(fake);
    stage.end("drop the session and the fake's diff");
}

fn spread_route(lines: usize) {
    let files = spread(lines);
    let count = files.len();
    let diff = diff_of(&files);
    header(&format!(
        "iPad route, spread shape: {lines} changed lines over {count} modified files, diff {:.1} MB",
        diff.len() as f64 / MB
    ));
    let fake = Arc::new(Fake {
        pull: pull(count),
        diff: diff.into_bytes(),
    });
    drop(files);
    let stage = Stage::begin();
    let session = open(fake.clone());
    stage.end("open_session (identity, whole diff, scan, admit, words)");
    let stage = Stage::begin();
    reload(&session);
    let first = session
        .files()
        .into_iter()
        .find(|file| file.rows > 0)
        .map(|file| file.path)
        .expect("a shown file");
    scroll(&session, &first, 1);
    stage.end("first screen: summary + files + one 500-row page");
    let stage = Stage::begin();
    let loaded = session.load_remaining(Arc::new(ReaderCancel::new()));
    stage.end(&format!(
        "load_remaining ({} loaded, {} browser only)",
        loaded.loaded, loaded.browser_only
    ));
    let stage = Stage::begin();
    reload(&session);
    stage.end("reload after load_remaining (summary + files)");
    let stage = Stage::begin();
    drop(session);
    drop(fake);
    stage.end("drop the session and the fake's diff");
}

/// Core's stages one at a time over the whole diff, for attribution.
fn core_stages(name: &str, files: Vec<File>) {
    use prmarmot_core::reader::{lines, patch, words};
    let diff = diff_of(&files);
    drop(files);
    header(&format!(
        "core stages alone, {name}: diff {:.1} MB",
        diff.len() as f64 / MB
    ));
    let stage = Stage::begin();
    let copy = String::from_utf8_lossy(diff.as_bytes()).into_owned();
    stage.end("bytes -> text (one copy of the diff)");
    drop(copy);
    let stage = Stage::begin();
    let scanned = patch::scan(&diff);
    stage.end(&format!("patch::scan ({} files)", scanned.len()));
    let stage = Stage::begin();
    let mut texts = Vec::with_capacity(scanned.len());
    for file in &scanned {
        texts.push(diff[file.range.clone()].to_owned());
    }
    stage.end("each file's text owned (Shown.text / Kept.text)");
    let stage = Stage::begin();
    let rows: Vec<_> = texts.iter().filter_map(|t| lines::parse(t).ok()).collect();
    let total: usize = rows.iter().map(Vec::len).sum();
    stage.end(&format!("lines::parse every file ({total} rows)"));
    let stage = Stage::begin();
    let spans: usize = texts
        .iter()
        .map(|t| words::changed_words_within(t, words::MAX_WORD_CELLS, &|| false).len())
        .sum();
    stage.end(&format!(
        "words::changed_words_within every file ({spans} spans)"
    ));
    let stage = Stage::begin();
    let split: usize = rows.iter().map(|r| lines::split_rows(r).len()).sum();
    stage.end(&format!(
        "lines::split_rows every file once ({split} pairs)"
    ));
    drop((rows, texts, scanned, diff));
}

#[test]
#[ignore = "an investigation harness: run by name with --ignored --nocapture"]
fn reader_open_memory() {
    println!(
        "profile: {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    for lines in [10_000, 50_000, 112_500] {
        ipad_route(lines);
    }
    for lines in [10_000, 50_000, 112_500] {
        spread_route(lines);
    }
    core_stages("tables 112,500", tables(112_500));
    core_stages("spread 112,500", spread(112_500));
}
