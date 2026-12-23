//! Pictures in a pull request's description, on the Overview and over a diff,
//! and in the Overview's comments and review summaries (the `prose` drawing;
//! the reader's own comment threads keep words). Core decides what
//! may load and fetches it ([`prmarmot_core::reader::media`]); this module
//! asks for the pictures near the reader, decodes each at the size it is
//! drawn and keeps them within bounds.
//!
//! One [`MediaCache`] per window, held by its root view. A picture is
//! asked for when its slot is drawn within one viewport of the visible
//! part of the page (a prepaint probe), never before, so a picture inside a
//! folded `<details>` is not fetched until it is opened. A video or a lone
//! upload link waits until it is visible. Its probe shares the picture
//! queue. On macOS, a pending first frame can keep checked ranges in
//! memory while offscreen, within the same 1 MiB per clip and 4 MiB per page.
//!
//! Bounds, and the worst case each allows:
//! - Fetches: at most [`MAX_FETCHES`] per window in flight, each on its own
//!   thread so nothing waits on the UI thread, and the pictures fetched but
//!   not yet decoded count against the same four: at most 4 × 10 MiB of
//!   fetched bytes held. Core's gate holds every window together to the
//!   same four requests, so a second window's fetches queue behind the
//!   first's (each waits only within its own 30 s).
//! - Decodes: at most [`MAX_DECODES`] at once and at most
//!   [`MAX_DECODE_PIXELS`] (24 MP) of source pixels together; a source
//!   larger than what is left decodes alone. The decoder refuses sides over
//!   12,000 px and any decode needing more than [`MAX_ALLOC`] (128 MiB), so
//!   two decodes together hold at most 24 MP × 8 bytes = 192 MiB (16-bit
//!   RGBA), 96 MiB at 8 bits, plus the small drawn copy.
//! - Drawn pictures: at most [`MAX_DRAWN_BYTES`] (64 MiB) of decoded pixels
//!   per window, the least recently near the reader evicted first. An
//!   evicted picture is not a failed one: it goes back to idle and is
//!   fetched again when it is drawn again ([`Stats::refetches`]). Pictures
//!   near the reader in the latest frame are never evicted, so a window
//!   showing more than that at once holds what it shows (at most about
//!   three viewports of pictures, each at most 660 × 360 pt at the
//!   screen's scale).
//! - Drawn slots: at most [`MAX_MEDIA_PER_PAGE`] (80, a proposed maximum,
//!   not a measurement) for a whole Overview, its description and every
//!   comment together, and as many places remembered ([`MAX_SLOTS`]).
//!   Which ones is settled as they are first drawn and holds for the visit
//!   ([`PageMedia`]); the rest keep their words.
//! - Remembered sizes: at most [`MAX_SIZES`]; ended fetches (failures, too
//!   large, a host to ask about, video probe results) at most [`MAX_FAILURES`],
//!   the oldest forgotten first. A board refresh clears picture failures
//!   but keeps probe results so non-video links are not checked again.
//!
//! Keeping the reader's place: a slot changes height twice, when its
//! picture's size becomes known (at fetch, from the header) and when its
//! fetch ends in words ([`WORDS_HEIGHT`]). When that slot lies wholly above
//! the visible part of the page, the difference is added to an anchor that
//! the next frame applies to the scroll offset, so the first visible line
//! stays put. A picture drawn in several places counts once for each. Video promotions use the measured height of the entire row.
//! Drop corrections during a scroll or drag, never catching up afterward.
//!
//! Two Overview windows: each has its own cache and bounds; only the fetch
//! gate is shared, so the worst case is twice the drawn and decode bounds
//! above, with four requests in flight between them.
//!
//! Closing the Overview drops every picture from the window's atlas,
//! cancels what was under way (a fetch already sent finishes on its thread
//! within its time and is thrown away), and forgets every host the reader
//! accepted: accepting is per picture, in memory only, never written down.
//! Closing the Description sheet forgets its permissions and signed addresses
//! too. The reader keeps decoded GitHub pictures across toggles of the sheet
//! until it leaves that PR. They share the window's single eviction budget.
//!
//! A private repository's uploads ([`prmarmot_core::reader::media::rendered`]):
//! an upload refused by its own address makes the window read the
//! current PR's rendered body once, through its [`Asker`], and the uploads
//! load by the signed addresses it names. The Overview's comments are read
//! the same way, several in one request
//! ([`prmarmot_core::reader::media::bodies`]). The addresses live in the
//! cache's [`Bodies`] and the fetch tickets only, until that page closes.
//!
//! On a board that is not GitHub's ([`Elsewhere`]), every outside host asks,
//! GitHub included, and the rendered body is never asked for. An upload of
//! the request's own project loads through [`OwnUploads`]: its own address
//! first, and only when that is refused the closure the window gave.
//!
//! No credential reaches this module: core's fetcher holds none and is
//! given none, the ticket it is handed carries an address only, and the
//! closure gives back a file or nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Bounds, Context, Entity, Global, InteractiveElement, MouseButton, Pixels,
    RenderImage, Task, Window,
};
use image::ImageFormat;
use prmarmot_core::reader::copy;
use prmarmot_core::reader::media::bodies::{Answer, Ask, Bodies};
use prmarmot_core::reader::media::elsewhere::{self, Verdict};
use prmarmot_core::reader::media::fetch::{
    client::{own::OwnUploads, MediaFetch},
    decided_slot, fetched_slot, Fetched, LoadTicket, Slot, SlotAction, TooLarge,
};
use prmarmot_core::reader::media::header::ImageKind;
use prmarmot_core::reader::media::rendered::{After, Rendering, Unread};
use prmarmot_core::reader::media::video::Video;
use prmarmot_core::reader::media::{decide, Decision, MediaRef, MAX_MEDIA_PER_PAGE};

mod anchor;
pub(crate) mod demo;
mod draw;
#[cfg(target_os = "macos")]
mod player;
#[cfg(target_os = "macos")]
mod still;
#[cfg(target_os = "macos")]
pub(crate) use player::sweep;

pub use demo::DemoFetch;
use draw::Look;
#[cfg(all(test, feature = "shots"))]
pub use draw::SHOTS_FOCUS;
pub use draw::{
    attachment, picture_run, player_row, runs, upload_row, video_stage, with_entry_pictures,
    with_pictures, PageMedia, Pictures,
};

/// Fetches in flight per window, fetched pictures waiting for a decode
/// included.
pub const MAX_FETCHES: usize = prmarmot_core::reader::media::fetch::MAX_CONCURRENT_FETCHES;
/// Decodes at once.
pub const MAX_DECODES: usize = 2;
/// Source pixels being decoded at once.
pub const MAX_DECODE_PIXELS: u64 = prmarmot_core::reader::media::header::MAX_SOURCE_PIXELS;
/// The most one decode may allocate.
pub const MAX_ALLOC: u64 = 128 * 1024 * 1024;
/// Decoded pixels kept for drawing, per window.
pub const MAX_DRAWN_BYTES: usize = 64 * 1024 * 1024;
/// Picture sizes remembered (to keep a picture's place before it loads).
pub const MAX_SIZES: usize = 512;
/// Ended fetches remembered.
pub const MAX_FAILURES: usize = 256;
/// Drawn slots whose place is remembered. One page draws no more
/// ([`PageMedia`]), so this is reached only by slots no longer drawn (a
/// closed section), which go first. Past it a picture still loads, but its
/// change of height is not taken back from the reader's place.
pub const MAX_SLOTS: usize = MAX_MEDIA_PER_PAGE;
/// Pictures waiting for a fetch.
const MAX_QUEUE: usize = 64;
/// The time one picture has, every request and wait included.
const FETCH_TIME: Duration = Duration::from_secs(30);
/// The widest a picture is drawn: the reading column.
pub const MAX_WIDTH: f32 = 660.;
/// The tallest a picture is drawn.
pub const MAX_HEIGHT: f32 = 360.;
/// The height kept for a picture whose size is not known yet.
pub const LOADING_HEIGHT: f32 = 96.;
/// The height of a slot that shows words in place of a picture, two lines
/// of them; longer words wrap and the slot grows.
pub const WORDS_HEIGHT: f32 = 60.;

/// Reads the open Overview's rendered description, or some of its comments',
/// for their uploads' signed addresses (a private repository's pictures):
/// one GraphQL request, blocking, sent off the UI thread. It carries no
/// answer text back.
pub type Asker = Arc<dyn Fn(&Ask) -> Answer + Send + Sync>;

/// The board a description is on, when it is not GitHub's.
#[derive(Clone)]
pub struct Elsewhere {
    /// The host the board is signed in to.
    pub host: String,
    pub uploads: Arc<OwnUploads>,
}

/// Where one description's pictures come from, and on the overview its
/// comments', beside the fetcher.
pub struct BodySource {
    pub asker: Asker,
    pub elsewhere: Option<Elsewhere>,
}

/// A scene's stand-in for the provider's reader request, answering the
/// rendered-body query with hand-written GraphQL.
#[cfg(all(test, feature = "shots"))]
pub type ShotsGraphql = Arc<
    dyn Fn(
            &str,
            &[(&str, &str)],
        ) -> Result<Option<serde_json::Value>, prmarmot_core::github::GhError>
        + Send
        + Sync,
>;

#[cfg(all(test, feature = "shots"))]
static SHOTS_RENDERED: std::sync::Mutex<Option<ShotsGraphql>> = std::sync::Mutex::new(None);

/// Install (or with `None` remove) a scene's rendered-body answers.
#[cfg(all(test, feature = "shots"))]
pub fn set_shots_rendered(graphql: Option<ShotsGraphql>) {
    *SHOTS_RENDERED.lock().unwrap() = graphql;
}

/// A scene's rendered body: its own GraphQL through the real query and
/// reading, or one that draws nothing. A scene never reaches a provider.
#[cfg(all(test, feature = "shots"))]
pub(crate) fn shots_asker(repo: String, number: u64) -> Asker {
    let graphql = SHOTS_RENDERED.lock().unwrap().clone();
    Arc::new(move |ask| match &graphql {
        Some(graphql) => {
            prmarmot_core::reader::media::bodies::fetch(&|q, v| graphql(q, v), &repo, number, ask)
        }
        None => Ok(Vec::new()),
    })
}

/// The fetcher every window's pictures go through.
#[derive(Clone)]
pub struct MediaFetcher(pub Arc<dyn MediaFetch>);

impl Global for MediaFetcher {}

impl MediaFetcher {
    fn of(cx: &App) -> Arc<dyn MediaFetch> {
        if let Some(fetcher) = cx.try_global::<MediaFetcher>() {
            return fetcher.0.clone();
        }
        match Source::of(std::env::var_os(DEMO_PICTURES).is_some()) {
            Source::Demo => Arc::new(DemoFetch::default()),
            Source::Network => {
                Arc::new(prmarmot_core::reader::media::fetch::client::UreqFetch::new(
                    env!("CARGO_PKG_VERSION"),
                ))
            }
        }
    }
}

/// Where a window's pictures come from when no fetcher is installed.
#[derive(Debug, PartialEq)]
enum Source {
    /// [`DemoFetch`]: no network fetcher is made at all.
    Demo,
    Network,
}

impl Source {
    /// The demo (`demo` set: [`DEMO_PICTURES`]), and every scene that
    /// installs no fetcher of its own, never reach the network.
    fn of(demo: bool) -> Source {
        if demo || cfg!(all(test, feature = "shots")) {
            Source::Demo
        } else {
            Source::Network
        }
    }
}

/// Set by `scripts/demo.sh`: pictures come from [`DemoFetch`], drawn in
/// code, and no request is ever sent.
pub const DEMO_PICTURES: &str = "PRMARMOT_DEMO_PICTURES";

/// What the cache has counted, for the memory measurement.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Requests for a picture (each a whole fetch, redirects included).
    pub fetches: u64,
    /// Fetches of a picture decoded earlier in the same Overview visit and
    /// evicted since.
    pub refetches: u64,
    /// Pictures decoded.
    pub decoded: u64,
    /// The most bytes decodes held at once: fetched bytes plus the decoded
    /// source at four bytes a pixel.
    pub peak_decode_bytes: u64,
    /// Decoded pixels kept now.
    pub drawn_bytes: u64,
    /// Requests for rendered bodies (a private repository's uploads).
    pub rendered_asks: u64,
}

enum State {
    /// Waiting for a fetch.
    Queued { ticket: LoadTicket, probe: bool },
    /// `signed`: by a signed address from the rendered body.
    Fetching { signed: bool, probe: bool },
    /// No movie bytes retained. An unrecognised upload stays a link.
    Probed(Option<Video>),
    /// Fetched; waiting for or in a decode.
    Decoding,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
    },
    /// Shown as words: a failure, too large, or a host to ask about.
    Ended(Fetched),
}

/// One drawn slot. The same picture can have several: in the description
/// and in comments.
struct Slotted {
    url: String,
    /// The frame it was last drawn in ([`MediaCache::frame`]).
    frame: u64,
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    probe: bool,
    attrs: (Option<u32>, Option<u32>),
}

struct Job {
    url: String,
    bytes: Vec<u8>,
    kind: ImageKind,
    width: u32,
    height: u32,
}

/// The overview hidden behind the diff. Only completed results are parked;
/// any cancelled work starts again when its slot is next drawn.
struct ParkedOverview {
    same_pr: bool,
    #[cfg(target_os = "macos")]
    stills: still::Page,
    states: HashMap<String, State>,
    ended: VecDeque<String>,
    accepted: HashMap<String, LoadTicket>,
    rendered: Bodies,
    asker: Option<Asker>,
    elsewhere: Option<Elsewhere>,
    anchor: f32,
}

/// One window's pictures.
pub struct MediaCache {
    fetcher: Arc<dyn MediaFetch>,
    parked: Option<ParkedOverview>,
    states: HashMap<String, State>,
    queue: VecDeque<String>,
    decode_queue: VecDeque<Job>,
    fetching: usize,
    decoding: usize,
    decoding_pixels: u64,
    decoding_bytes: u64,
    drawn_bytes: usize,
    /// When each picture was last near the reader.
    near: HashMap<String, u64>,
    tick: u64,
    frame_start: u64,
    sizes: HashMap<String, (u32, u32)>,
    size_order: VecDeque<String>,
    ended: VecDeque<String>,
    /// Tickets the reader accepted a host for, by the picture's address.
    accepted: HashMap<String, LoadTicket>,
    /// Pictures decoded before, to count a fetch after an eviction.
    decoded_once: HashSet<String>,
    /// Each drawn slot's last bounds, the viewport it was drawn in and the
    /// picture's `width`/`height` attributes, by the slot's id. At most
    /// [`MAX_SLOTS`].
    slots: HashMap<String, Slotted>,
    /// Counts the drawn frames, to tell a slot still drawn from one in a
    /// section closed since.
    frame: u64,
    scale: f32,
    anchor: f32,
    last_scroll: Option<Instant>,
    pressed: bool,
    generation: u64,
    tasks: HashMap<String, Task<()>>,
    stats: Stats,
    /// What the open Overview's rendered bodies said about their uploads:
    /// their signed addresses live here only, and go with the Overview.
    rendered: Bodies,
    asker: Option<Asker>,
    /// The description's request, and the comments'.
    ask: Option<Task<()>>,
    ask_comments: Option<Task<()>>,
    elsewhere: Option<Elsewhere>,
    #[cfg(target_os = "macos")]
    stills: still::Page,
    #[cfg(target_os = "macos")]
    active: Option<player::Active>,
}

/// What a picture with no fetch under way needs.
enum Plan {
    Fetch(LoadTicket),
    /// The rendered body must be read first.
    Ask,
    /// It is being read.
    Wait,
    /// Words, decided from the address alone (`None`: loading).
    Decided(Option<Slot>),
    /// Ends without a fetch.
    Ended(Fetched),
}

/// Seconds since the Unix epoch: the wall clock, pinned in scenes.
fn now() -> u64 {
    u64::try_from(crate::table::board_now().timestamp()).unwrap_or(0)
}

impl MediaCache {
    pub fn new(cx: &App) -> Self {
        Self::with_fetcher(MediaFetcher::of(cx))
    }

    pub fn with_fetcher(fetcher: Arc<dyn MediaFetch>) -> Self {
        Self {
            fetcher,
            parked: None,
            states: HashMap::new(),
            queue: VecDeque::new(),
            decode_queue: VecDeque::new(),
            fetching: 0,
            decoding: 0,
            decoding_pixels: 0,
            decoding_bytes: 0,
            drawn_bytes: 0,
            near: HashMap::new(),
            tick: 0,
            frame_start: 0,
            sizes: HashMap::new(),
            size_order: VecDeque::new(),
            ended: VecDeque::new(),
            accepted: HashMap::new(),
            decoded_once: HashSet::new(),
            slots: HashMap::new(),
            frame: 0,
            scale: 2.,
            anchor: 0.,
            last_scroll: None,
            pressed: false,
            generation: 0,
            tasks: HashMap::new(),
            stats: Stats::default(),
            rendered: Bodies::default(),
            asker: None,
            ask: None,
            ask_comments: None,
            elsewhere: None,
            #[cfg(target_os = "macos")]
            stills: still::Page::default(),
            #[cfg(target_os = "macos")]
            active: None,
        }
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn stats(&self) -> Stats {
        Stats {
            drawn_bytes: self.drawn_bytes as u64,
            ..self.stats
        }
    }

    /// What a picture needs, the reader's acceptance and the rendered
    /// body included.
    fn plan(&self, media: &MediaRef) -> Plan {
        if let Some(ticket) = self.accepted.get(&media.url) {
            return Plan::Fetch(ticket.clone());
        }
        if let Some(board) = &self.elsewhere {
            return match elsewhere::verdict(media, &board.host) {
                Verdict::Load(ticket) => Plan::Fetch(ticket),
                Verdict::Decided(decision) => Plan::Decided(decided_slot(&decision)),
                Verdict::Ended(result) => Plan::Ended(result),
            };
        }
        match self.rendered.decide(&media.url, now()) {
            Rendering::Decided(decision) => match decision.ticket() {
                Some(ticket) => Plan::Fetch(ticket),
                None => Plan::Decided(decided_slot(&decision).or_else(|| {
                    // Renewal is the rendered body's; never reached.
                    matches!(decision, Decision::Renew).then(|| Slot {
                        words: copy::IMAGE_FAILED.to_owned(),
                        action: SlotAction::OpenOnProvider,
                    })
                })),
            },
            Rendering::Ask => Plan::Ask,
            Rendering::Wait => Plan::Wait,
            Rendering::Ended(result) => Plan::Ended(result),
        }
    }

    fn look(&self, media: &MediaRef) -> Look {
        match self.states.get(&media.url) {
            Some(State::Ready { image, .. }) => return Look::Picture(image.clone()),
            Some(State::Ended(result)) => {
                return match fetched_slot(result, &media.alt) {
                    Some(slot) => Look::Ended(slot),
                    None => Look::Loading,
                }
            }
            Some(_) => return Look::Loading,
            None => {}
        }
        match self.plan(media) {
            Plan::Decided(Some(slot)) => Look::Decided(slot),
            // An ending without a fetch is shown once the picture is near
            // the reader and recorded ([`Self::want`]), so its place is kept.
            _ => Look::Loading,
        }
    }

    /// The size a picture is drawn at, or kept for it while it loads, in
    /// points: its width (`None`: the column's) and height.
    fn size_of(&self, media: &MediaRef) -> (Option<f32>, f32) {
        match drawn_size(
            (media.width, media.height),
            self.sizes.get(&media.url).copied(),
        ) {
            Some((w, h)) => (Some(w), h),
            None => (None, LOADING_HEIGHT),
        }
    }

    /// The slot `id` was laid out in `entry` (`None`: the description):
    /// remember where, and whether it is near the reader. Returns whether
    /// its picture should be asked for now.
    fn record(
        &mut self,
        (id, entry): (&str, Option<&str>),
        media: &MediaRef,
        probe: bool,
        bounds: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        scale: f32,
    ) -> bool {
        self.scale = scale;
        if self.elsewhere.is_none() && self.slots.get(id).is_none_or(|s| s.url != media.url) {
            self.rendered.holds(entry, &media.url);
        }
        if self.slots.len() >= MAX_SLOTS && !self.slots.contains_key(id) {
            let frame = self.frame;
            self.slots.retain(|_, slot| slot.frame == frame);
        }
        if self.slots.len() < MAX_SLOTS || self.slots.contains_key(id) {
            self.slots.insert(
                id.to_owned(),
                Slotted {
                    url: media.url.clone(),
                    frame: self.frame,
                    bounds,
                    viewport,
                    probe,
                    attrs: (media.width, media.height),
                },
            );
        }
        let reach = if probe {
            gpui::px(0.)
        } else {
            viewport.size.height
        };
        let near =
            bounds.bottom() >= viewport.top() - reach && bounds.top() <= viewport.bottom() + reach;
        if !near {
            return false;
        }
        self.tick += 1;
        if self.near.len() >= MAX_SIZES && !self.near.contains_key(&media.url) {
            self.near.clear();
        }
        self.near.insert(media.url.clone(), self.tick);
        // The same upload may be both a link and an authored image. A
        // negative video probe is not a failed image request.
        if !probe && matches!(self.states.get(&media.url), Some(State::Probed(None))) {
            self.states.remove(&media.url);
            self.ended.retain(|url| url != &media.url);
        }
        !self.states.contains_key(&media.url)
            && matches!(
                self.plan(media),
                Plan::Fetch(_) | Plan::Ask | Plan::Ended(_)
            )
    }

    /// Ask for a picture near the reader.
    fn want(&mut self, media: &MediaRef, probe: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.states.contains_key(&media.url) || self.queue.len() >= MAX_QUEUE {
            return;
        }
        let ticket = match self.plan(media) {
            Plan::Fetch(ticket) => ticket,
            Plan::Ask => return self.ask(&media.url, window, cx),
            Plan::Ended(result) => {
                self.end(media.url.clone(), result);
                return cx.notify();
            }
            Plan::Wait | Plan::Decided(_) => return,
        };
        self.states
            .insert(media.url.clone(), State::Queued { ticket, probe });
        self.queue.push_back(media.url.clone());
        self.pump(window, cx);
        cx.notify();
    }

    /// Read the rendered body `url` is in, or for a comment's those of the
    /// comments together, each once at a time: the uploads waiting on it are
    /// decided again when it is in.
    fn ask(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.rendered.asking(url, now()) else {
            return;
        };
        self.stats.rendered_asks += 1;
        let Some(asker) = self.asker.clone() else {
            self.rendered.answered(&ask, Err(Unread));
            return cx.notify();
        };
        let generation = self.generation;
        let description = ask == Ask::Description;
        let task = cx.spawn_in(window, async move |this, cx| {
            let (ask, answer) = cx
                .background_spawn(async move {
                    let answer = asker(&ask);
                    (ask, answer)
                })
                .await;
            let _ = this.update_in(cx, |this, _window, cx| {
                if this.generation != generation {
                    return;
                }
                if description {
                    this.ask = None;
                } else {
                    this.ask_comments = None;
                }
                this.rendered.answered(&ask, answer);
                #[cfg(target_os = "macos")]
                this.continue_video(_window, cx);
                cx.notify();
            });
        });
        if description {
            self.ask = Some(task);
        } else {
            self.ask_comments = Some(task);
        }
        cx.notify();
    }

    /// Start what the bounds allow: decodes first, then fetches.
    fn pump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(job) = self.decode_queue.front() {
            let pixels = u64::from(job.width) * u64::from(job.height);
            if self.decoding >= MAX_DECODES
                || (self.decoding > 0 && self.decoding_pixels + pixels > MAX_DECODE_PIXELS)
            {
                break;
            }
            let job = self.decode_queue.pop_front().expect("a job");
            self.start_decode(job, window, cx);
        }
        while self.fetching + self.decode_queue.len() + self.decoding < MAX_FETCHES {
            let Some(url) = self.queue.pop_front() else {
                break;
            };
            let Some(State::Queued { ticket, probe }) = self.states.get(&url) else {
                continue;
            };
            // A signed address that ran out while it waited is never sent:
            // the picture is decided again when it is drawn.
            if ticket.expires_at().is_some_and(|at| {
                now().saturating_add(prmarmot_core::reader::media::RENEW_MARGIN) >= at
            }) {
                self.states.remove(&url);
                continue;
            }
            let ticket = ticket.clone();
            self.start_fetch(url, ticket, *probe, window, cx);
        }
    }

    fn start_fetch(
        &mut self,
        url: String,
        ticket: LoadTicket,
        probe: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.states.insert(
            url.clone(),
            State::Fetching {
                signed: ticket.expires_at().is_some(),
                probe,
            },
        );
        self.fetching += 1;
        self.stats.fetches += 1;
        if self.decoded_once.contains(&url) {
            self.stats.refetches += 1;
        }
        let fetcher = self.fetcher.clone();
        let uploads = self.elsewhere.as_ref().map(|board| board.uploads.clone());
        let (tx, rx) = async_channel::bounded(1);
        // Its own thread: a fetch blocks for as long as the network takes,
        // within its time.
        let started = std::thread::Builder::new()
            .name("picture fetch".into())
            .spawn(move || {
                let started = Instant::now();
                let deadline = started + FETCH_TIME;
                let remaining = move || deadline.saturating_duration_since(Instant::now());
                let result = if probe && cfg!(target_os = "macos") {
                    fetcher.probe_preview(&ticket, &remaining)
                } else if probe {
                    (fetcher.probe(&ticket, &remaining), None)
                } else if let Some(uploads) = uploads {
                    (uploads.fetch(&*fetcher, &ticket, &remaining), None)
                } else {
                    (fetcher.fetch(&ticket, &remaining), None)
                };
                let _ = tx.send_blocking((result, started));
            })
            .is_ok();
        let generation = self.generation;
        let key = url.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let reply = match started {
                true => rx.recv().await.ok(),
                false => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let result = match reply {
                    Some(((result, _preview), _started)) => {
                        #[cfg(target_os = "macos")]
                        if generation == this.generation {
                            if let (Fetched::Video(video), Some(data)) = (&result, _preview) {
                                this.stills.offer(&key, video.format, data, _started);
                            }
                        }
                        result
                    }
                    None => Fetched::Failed {
                        status: None,
                        retry: true,
                    },
                };
                this.fetched(key, generation, result, window, cx);
            });
        });
        self.tasks.insert(url, task);
    }

    fn fetched(
        &mut self,
        url: String,
        generation: u64,
        result: Fetched,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.tasks.remove(&url);
        self.fetching = self.fetching.saturating_sub(1);
        let Some(State::Fetching { signed, probe }) = self.states.remove(&url) else {
            return;
        };
        if self.elsewhere.is_none() && self.rendered.ended(&url, signed, &result) == After::Again {
            // Decided again once the rendered body is read.
            self.pump(window, cx);
            return cx.notify();
        }
        match result {
            Fetched::Video(details) => self.finish(url, State::Probed(Some(details))),
            _ if probe => self.finish(url, State::Probed(None)),
            Fetched::Loaded {
                bytes,
                kind,
                width,
                height,
            } => {
                self.remember_size(&url, (width, height));
                self.keep_place(&url, |slotted| {
                    let column = f32::from(slotted.bounds.size.width);
                    drawn_size(slotted.attrs, Some((width, height)))
                        .map_or(LOADING_HEIGHT, |size| height_in(size, column))
                });
                self.states.insert(url.clone(), State::Decoding);
                self.decode_queue.push_back(Job {
                    url,
                    bytes,
                    kind,
                    width,
                    height,
                });
            }
            other => self.end(url, other),
        }
        self.pump(window, cx);
        cx.notify();
    }

    fn start_decode(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let pixels = u64::from(job.width) * u64::from(job.height);
        let held = job.bytes.len() as u64 + pixels * 4;
        self.decoding += 1;
        self.decoding_pixels += pixels;
        self.decoding_bytes += held;
        self.stats.peak_decode_bytes = self.stats.peak_decode_bytes.max(self.decoding_bytes);
        let target = self.target(&job);
        let generation = self.generation;
        let url = job.url.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let decoded = cx
                .background_spawn(async move { decode(&job.bytes, job.kind, target) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.decoded(url, generation, (pixels, held), decoded, window, cx);
            });
        });
        self.tasks.insert(job.url, task);
    }

    /// The size in pixels a picture is decoded to: its drawn size at the
    /// screen's scale, never more than its own.
    fn target(&self, job: &Job) -> (u32, u32) {
        let (w, h) = drawn_size((None, None), Some((job.width, job.height)))
            .unwrap_or((MAX_WIDTH, MAX_HEIGHT));
        let at = |pt: f32, own: u32| ((pt * self.scale).ceil() as u32).clamp(1, own.max(1));
        (at(w, job.width), at(h, job.height))
    }

    fn decoded(
        &mut self,
        url: String,
        generation: u64,
        (pixels, held): (u64, u64),
        decoded: Decoded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.tasks.remove(&url);
        self.decoding = self.decoding.saturating_sub(1);
        self.decoding_pixels = self.decoding_pixels.saturating_sub(pixels);
        self.decoding_bytes = self.decoding_bytes.saturating_sub(held);
        match decoded {
            Decoded::Picture { image, bytes } => {
                self.stats.decoded += 1;
                if self.decoded_once.len() >= MAX_SIZES {
                    self.decoded_once.clear();
                }
                self.decoded_once.insert(url.clone());
                self.drawn_bytes += bytes;
                self.states
                    .insert(url.clone(), State::Ready { image, bytes });
                self.evict(&url, window);
            }
            Decoded::TooLarge => self.end(url, Fetched::TooLarge(TooLarge::Pixels)),
            Decoded::Failed => self.end(
                url,
                Fetched::Failed {
                    status: None,
                    retry: true,
                },
            ),
        }
        self.pump(window, cx);
        cx.notify();
    }

    /// The slots of `url` are about to take `height`: the picture's size
    /// became known, or it ended in words. Where a slot is above the reader,
    /// the page below it moves by the difference, so the reader's place is
    /// kept.
    fn keep_place(&mut self, url: &str, height: impl Fn(&Slotted) -> f32) {
        let moved: f32 = self
            .slots
            .values()
            .filter(|slot| slot.url == url && slot.frame == self.frame && !slot.probe)
            .filter(|slot| slot.bounds.bottom() <= slot.viewport.top())
            .map(|slot| height(slot) - f32::from(slot.bounds.size.height))
            .sum();
        self.anchor += moved;
    }

    /// Evict the least recently near pictures past the bound, never `kept`
    /// and never one near the reader in the latest frame.
    fn evict(&mut self, kept: &str, window: &mut Window) {
        while self.drawn_bytes > MAX_DRAWN_BYTES {
            // A hidden overview never takes space from the visible sheet.
            if let Some(overview) = &mut self.parked {
                #[cfg(target_os = "macos")]
                if overview
                    .stills
                    .evict(window, &mut self.drawn_bytes, &self.near)
                {
                    continue;
                }
                let oldest = overview
                    .states
                    .iter()
                    .filter(|(_, s)| matches!(s, State::Ready { .. }))
                    .min_by_key(|(url, _)| self.near.get(*url).copied().unwrap_or(0))
                    .map(|(url, _)| url.clone());
                if let Some(url) = oldest {
                    let state = overview.states.remove(&url).unwrap();
                    self.release(state, window);
                    continue;
                }
            }
            #[cfg(target_os = "macos")]
            if self.stills.evict(window, &mut self.drawn_bytes, &self.near) {
                continue;
            }
            let oldest = self
                .states
                .iter()
                .filter(|(url, state)| {
                    matches!(state, State::Ready { .. })
                        && url.as_str() != kept
                        && self.near.get(*url).copied().unwrap_or(0) <= self.frame_start
                })
                .min_by_key(|(url, _)| self.near.get(*url).copied().unwrap_or(0))
                .map(|(url, _)| url.clone());
            let Some(url) = oldest else {
                break;
            };
            let state = self.states.remove(&url).unwrap();
            self.release(state, window);
        }
    }

    fn release(&mut self, state: State, window: &mut Window) {
        if let State::Ready { image, bytes } = state {
            self.drawn_bytes -= bytes;
            let _ = window.drop_image(image);
        }
    }

    fn end(&mut self, url: String, result: Fetched) {
        self.finish(url, State::Ended(result));
    }

    fn finish(&mut self, url: String, state: State) {
        if self.ended.len() >= MAX_FAILURES {
            if let Some(oldest) = self.ended.pop_front() {
                if matches!(
                    self.states.get(&oldest),
                    Some(State::Ended(_) | State::Probed(_))
                ) {
                    self.states.remove(&oldest);
                }
            }
        }
        self.ended.push_back(url.clone());
        if !matches!(state, State::Probed(None)) {
            self.keep_place(&url, |_| WORDS_HEIGHT);
        }
        self.states.insert(url, state);
    }

    fn remember_size(&mut self, url: &str, size: (u32, u32)) {
        if !self.sizes.contains_key(url) {
            if self.size_order.len() >= MAX_SIZES {
                if let Some(oldest) = self.size_order.pop_front() {
                    self.sizes.remove(&oldest);
                }
            }
            self.size_order.push_back(url.to_owned());
        }
        self.sizes.insert(url.to_owned(), size);
    }

    /// "Load image from HOST": this picture only, until this description closes.
    pub fn accept(&mut self, media: &MediaRef, cx: &mut Context<Self>) {
        let url = media.url.as_str();
        let ticket = match (self.states.get(url), &self.elsewhere) {
            (Some(State::Ended(result)), None) => result.accept(),
            (Some(State::Ended(result)), Some(_)) => result.accept().map(LoadTicket::elsewhere),
            (_, Some(board)) => elsewhere::accept(media, &board.host),
            (_, None) => decide(url, &[], None).accept(),
        };
        let Some(ticket) = ticket else {
            return;
        };
        if self.accepted.len() >= MAX_FAILURES {
            self.accepted.clear();
        }
        self.accepted.insert(url.to_owned(), ticket);
        self.states.remove(url);
        cx.notify();
    }

    /// "Try again": the picture is asked for again when it is drawn. After
    /// a failed read of its rendered body, every upload that read was for is.
    pub fn try_again(&mut self, url: &str, cx: &mut Context<Self>) {
        let rendered = self.rendered.failed(url);
        if rendered {
            self.rendered.try_again(url);
            self.forget_rendered_failures(url);
        }
        let ended = matches!(self.states.get(url), Some(State::Ended(_)));
        if ended {
            self.states.remove(url);
        }
        if rendered || ended {
            cx.notify();
        }
    }

    /// The uploads that ended because the read `asked` is in failed.
    fn forget_rendered_failures(&mut self, asked: &str) {
        let rendered = &self.rendered;
        self.states.retain(|url, state| {
            !(matches!(
                state,
                State::Ended(Fetched::Failed {
                    status: None,
                    retry: true
                })
            ) && prmarmot_core::reader::media::attachment_uuid(url).is_some()
                && rendered.read_together(asked, url))
        });
    }

    /// Where this description's private uploads are read from, and whose
    /// board it is on.
    pub fn open_body(&mut self, source: BodySource, cx: &mut Context<Self>) {
        self.stop_video(cx);
        self.rendered = Bodies::default();
        self.asker = Some(source.asker);
        self.elsewhere = source.elsewhere;
        self.ask = None;
        self.ask_comments = None;
    }

    pub fn open_sheet(&mut self, same_pr: bool, source: BodySource, cx: &mut Context<Self>) {
        if self.parked.is_none() {
            self.cancel_pending();
            let mut states = std::mem::take(&mut self.states);
            // For the same PR lend the sheet the decoded pictures, never
            // permission to contact a host the overview's reader accepted.
            if same_pr {
                self.states.extend(states.extract_if(|url, state| {
                    matches!(state, State::Ready { .. }) && !self.accepted.contains_key(url)
                }));
            }
            self.parked = Some(ParkedOverview {
                same_pr,
                #[cfg(target_os = "macos")]
                stills: std::mem::take(&mut self.stills),
                states,
                ended: std::mem::take(&mut self.ended),
                accepted: std::mem::take(&mut self.accepted),
                rendered: std::mem::take(&mut self.rendered),
                asker: self.asker.take(),
                elsewhere: self.elsewhere.take(),
                anchor: std::mem::take(&mut self.anchor),
            });
        }
        self.open_body(source, cx);
    }

    pub fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_video(cx);
        self.cancel_pending();
        #[cfg(target_os = "macos")]
        self.stills.clear(window, &mut self.drawn_bytes);
        for (url, state) in std::mem::take(&mut self.states) {
            if matches!(state, State::Ready { .. }) && !self.accepted.contains_key(&url) {
                self.states.insert(url, state);
            } else {
                self.release(state, window);
            }
        }
        self.accepted.clear();
        self.ended.clear();
        self.rendered = Bodies::default();
        self.asker = None;
        self.elsewhere = None;
        self.anchor = 0.;
    }

    /// Called on Back and when replacing one reader target with another.
    pub fn leave_reader(&mut self, window: &mut Window) {
        let Some(overview) = self.parked.take() else {
            return;
        };
        #[cfg(target_os = "macos")]
        {
            self.stills.clear(window, &mut self.drawn_bytes);
            self.stills = overview.stills;
        }
        let pictures = std::mem::replace(&mut self.states, overview.states);
        for (url, state) in pictures {
            if !overview.same_pr {
                self.release(state, window);
            } else if let Some(old) = self.states.insert(url, state) {
                // A successful load in the sheet supersedes an earlier failure.
                self.release(old, window);
            }
        }
        self.ended = overview.ended;
        self.accepted = overview.accepted;
        self.rendered = overview.rendered;
        self.asker = overview.asker;
        self.elsewhere = overview.elsewhere;
        self.anchor = overview.anchor;
    }

    pub fn stop_video(&mut self, _cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        self.stills.stop();
        #[cfg(target_os = "macos")]
        if let Some(active) = self.active.take() {
            active.stop(_cx);
            _cx.notify();
        }
    }

    /// The board refreshed: failed pictures may load now.
    pub fn clear_failures(&mut self, cx: &mut Context<Self>) {
        if let Some(overview) = &mut self.parked {
            overview
                .states
                .retain(|_, state| !matches!(state, State::Ended(_)));
            overview
                .ended
                .retain(|url| overview.states.contains_key(url));
        }
        let before = self.states.len();
        // The rendered body is not asked again here: a refresh is the
        // board's request, and an open Overview adds none by itself.
        self.states
            .retain(|_, state| !matches!(state, State::Ended(_)));
        self.ended.retain(|url| self.states.contains_key(url));
        if self.states.len() != before {
            cx.notify();
        }
    }

    /// The Overview closed: let everything go but the remembered sizes.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_video(cx);
        self.cancel_pending();
        #[cfg(target_os = "macos")]
        self.stills.clear(window, &mut self.drawn_bytes);
        for state in std::mem::take(&mut self.states).into_values() {
            self.release(state, window);
        }
        self.near.clear();
        self.ended.clear();
        self.accepted.clear();
        self.decoded_once.clear();
        self.anchor = 0.;
        self.rendered = Bodies::default();
        self.asker = None;
        self.elsewhere = None;
    }

    fn cancel_pending(&mut self) {
        #[cfg(target_os = "macos")]
        self.stills.stop();
        self.generation += 1;
        self.tasks.clear();
        self.ask = None;
        self.ask_comments = None;
        self.rendered.interrupted();
        self.states
            .retain(|_, s| matches!(s, State::Ready { .. } | State::Ended(_) | State::Probed(_)));
        self.queue.clear();
        self.decode_queue.clear();
        self.fetching = 0;
        self.decoding = 0;
        self.decoding_pixels = 0;
        self.decoding_bytes = 0;
        self.slots.clear();
        self.last_scroll = None;
        self.pressed = false;
    }

    /// Called as the description is drawn: how far to move the page so the
    /// reader's place holds, unless the reader is moving it.
    fn take_anchor(&mut self, row_growth: f32) -> Option<f32> {
        self.frame_start = self.tick;
        self.frame += 1;
        let anchor = std::mem::take(&mut self.anchor) + row_growth;
        // A metadata response can arrive between successive momentum events.
        let moving = self.pressed
            || self
                .last_scroll
                .is_some_and(|t| t.elapsed() < Duration::from_millis(150));
        anchor_move(anchor, moving)
    }
}

#[cfg(all(test, feature = "shots"))]
impl MediaCache {
    /// Where a picture's slot was last laid out; the first down the page
    /// when it is drawn more than once.
    pub fn shots_slot(&self, url: &str) -> Option<Bounds<Pixels>> {
        self.shots_slots(url).into_iter().next()
    }

    /// Where a picture's slots were laid out in the last frame, down the page.
    pub fn shots_slots(&self, url: &str) -> Vec<Bounds<Pixels>> {
        let mut slots: Vec<_> = self
            .slots
            .values()
            .filter(|slot| slot.url == url && slot.frame == self.frame)
            .map(|slot| slot.bounds)
            .collect();
        slots.sort_by(|a, b| f32::from(a.top()).total_cmp(&f32::from(b.top())));
        slots
    }

    /// The words a picture's ended fetch shows, for its `alt`.
    pub fn shots_ended(&self, url: &str, alt: &str) -> Option<Slot> {
        match self.states.get(url) {
            Some(State::Ended(result)) => fetched_slot(result, alt),
            _ => None,
        }
    }

    pub fn shots_ready(&self, url: &str) -> bool {
        matches!(self.states.get(url), Some(State::Ready { .. }))
    }

    pub fn shots_video(&self, url: &str) -> Option<Video> {
        match self.states.get(url) {
            Some(State::Probed(details)) => *details,
            _ => None,
        }
    }

    /// Whether anything is under way.
    pub fn shots_busy(&self) -> bool {
        self.fetching + self.decoding + self.queue.len() + self.decode_queue.len() > 0
            || self.ask.is_some()
            || self.ask_comments.is_some()
    }

    pub fn shots_pictures(&self) -> usize {
        self.states
            .values()
            .filter(|state| matches!(state, State::Ready { .. }))
            .count()
    }
}

/// The page's move for a picture that changed size above the reader:
/// nothing while the reader scrolls or holds the mouse down (a scrollbar
/// or a selection being dragged), and nothing below half a point.
pub fn anchor_move(anchor: f32, moving: bool) -> Option<f32> {
    (!moving && anchor.abs() >= 0.5).then_some(anchor)
}

/// Watch the description's scrolled page for the reader moving it.
pub fn watch_scroll<E: InteractiveElement>(element: E, cache: &Entity<MediaCache>) -> E {
    let wheel = cache.clone();
    let down = cache.clone();
    let up = cache.clone();
    let out = cache.clone();
    element
        .on_scroll(move |_, _, cx| wheel.update(cx, |c, _| c.last_scroll = Some(Instant::now())))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            down.update(cx, |c, _| c.pressed = true)
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            up.update(cx, |c, _| c.pressed = false)
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            out.update(cx, |c, _| c.pressed = false)
        })
}

/// A picture's drawn size in points from its `width`/`height` attributes
/// and its own size: what the page asks for, within 660 × 360, never
/// enlarged. `None` while neither says.
/// The height a picture drawn at `size` takes in a slot `column` wide: as
/// drawn when it fits, scaled with its width when the column is narrower.
pub fn height_in((width, height): (f32, f32), column: f32) -> f32 {
    if column > 0. && column < width {
        height * column / width
    } else {
        height
    }
}

pub fn drawn_size(
    attrs: (Option<u32>, Option<u32>),
    own: Option<(u32, u32)>,
) -> Option<(f32, f32)> {
    let (w, h) = match (attrs, own) {
        ((Some(w), Some(h)), _) => (w as f32, h as f32),
        ((Some(w), None), Some((ow, oh))) if ow > 0 => (w as f32, w as f32 * oh as f32 / ow as f32),
        ((None, Some(h)), Some((ow, oh))) if oh > 0 => (h as f32 * ow as f32 / oh as f32, h as f32),
        (_, Some((ow, oh))) => (ow as f32, oh as f32),
        _ => return None,
    };
    if !(w >= 1. && h >= 1.) {
        return None;
    }
    let k = (MAX_WIDTH / w).min(MAX_HEIGHT / h).min(1.);
    Some(((w * k).round().max(1.), (h * k).round().max(1.)))
}

/// How a decode ended.
pub enum Decoded {
    Picture {
        image: Arc<RenderImage>,
        /// Its pixels' bytes.
        bytes: usize,
    },
    TooLarge,
    Failed,
}

/// Decode `bytes` as `kind` (a GIF's first frame) within the decoder's
/// limits, shrunk to fit `target`, as the BGRA GPUI draws.
pub fn decode(bytes: &[u8], kind: ImageKind, target: (u32, u32)) -> Decoded {
    let format = match kind {
        ImageKind::Png => ImageFormat::Png,
        ImageKind::Jpeg => ImageFormat::Jpeg,
        ImageKind::Gif => ImageFormat::Gif,
        ImageKind::WebP => ImageFormat::WebP,
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(prmarmot_core::reader::media::header::MAX_SOURCE_SIDE);
    limits.max_image_height = Some(prmarmot_core::reader::media::header::MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let picture = match reader.decode() {
        Ok(picture) => picture,
        Err(image::ImageError::Limits(_)) => return Decoded::TooLarge,
        Err(_) => return Decoded::Failed,
    };
    let (tw, th) = (target.0.max(1), target.1.max(1));
    let picture = if picture.width() > tw || picture.height() > th {
        picture.thumbnail(tw, th)
    } else {
        picture
    };
    let mut pixels = picture.into_rgba8();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let bytes = pixels.len();
    Decoded::Picture {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
        bytes,
    }
}

#[cfg(test)]
mod tests {
    /// With the demo's variable set no network fetcher is made, so not
    /// even a Load pressed in the demo can reach a host.
    #[test]
    fn the_demo_never_makes_a_network_fetcher() {
        assert_eq!(super::Source::of(true), super::Source::Demo);
        let without = if cfg!(feature = "shots") {
            super::Source::Demo
        } else {
            super::Source::Network
        };
        assert_eq!(super::Source::of(false), without);
    }

    use super::*;
    use prmarmot_core::reader::media::fetch::fetched_slot;

    /// A PNG's signature, header and an empty data chunk: everything a
    /// decoder reads before it needs the pixels.
    fn png_header(width: u32, height: u32, depth: u8, colour: u8) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[depth, colour, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [
            (b"IHDR", header),
            (b"IDAT", Vec::new()),
            (b"IEND", Vec::new()),
        ] {
            let mut chunk = kind.to_vec();
            chunk.extend_from_slice(&data);
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(&chunk);
            out.extend_from_slice(&crc32(&chunk).to_be_bytes());
        }
        out
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let picture = image::RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        });
        let mut out = Cursor::new(Vec::new());
        picture.write_to(&mut out, ImageFormat::Png).expect("a PNG");
        out.into_inner()
    }

    /// The slot a decode ends in, as the cache shows it.
    fn slot_of(decoded: Decoded) -> Option<Slot> {
        let result = match decoded {
            Decoded::Picture { .. } => return None,
            Decoded::TooLarge => Fetched::TooLarge(TooLarge::Pixels),
            Decoded::Failed => Fetched::Failed {
                status: None,
                retry: true,
            },
        };
        fetched_slot(&result, "alt")
    }

    #[test]
    fn the_decoder_refuses_what_it_may_not_hold() {
        let too_large = Some(Slot {
            words: copy::IMAGE_TOO_LARGE.to_owned(),
            action: SlotAction::OpenOnProvider,
        });
        // A side over 12,000 px, from the header alone.
        let wide = png_header(12_001, 10, 8, 6);
        assert_eq!(
            slot_of(decode(&wide, ImageKind::Png, (660, 360))),
            too_large
        );
        // 20 MP at 16 bits RGBA: 160 MB, over the decode's 128 MiB.
        let deep = png_header(5_000, 4_000, 16, 6);
        assert_eq!(
            slot_of(decode(&deep, ImageKind::Png, (660, 360))),
            too_large
        );
        // The same size at 8 bits RGB passes the limits and fails on the
        // missing pixels instead.
        let shallow = png_header(100, 100, 8, 2);
        assert_eq!(
            slot_of(decode(&shallow, ImageKind::Png, (660, 360))),
            Some(Slot {
                words: copy::IMAGE_FAILED.to_owned(),
                action: SlotAction::TryAgain,
            })
        );
        // A real picture cut short.
        let whole = png(64, 64);
        let cut = &whole[..whole.len() / 2];
        assert_eq!(
            slot_of(decode(cut, ImageKind::Png, (660, 360))),
            Some(Slot {
                words: copy::IMAGE_FAILED.to_owned(),
                action: SlotAction::TryAgain,
            })
        );
    }

    #[test]
    fn a_picture_is_decoded_at_its_drawn_size_as_bgra() {
        let Decoded::Picture { image, bytes } = decode(&png(800, 400), ImageKind::Png, (330, 165))
        else {
            panic!("decoded");
        };
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (330, 165));
        assert_eq!(bytes, 330 * 165 * 4);
        // Never enlarged.
        let Decoded::Picture { image, .. } = decode(&png(40, 20), ImageKind::Png, (660, 360))
        else {
            panic!("decoded");
        };
        assert_eq!(image.size(0).width.0, 40);
        // Red and blue swapped: the first pixel is (0, 0, 128) RGBA.
        let bgra = image.as_bytes(0).expect("pixels");
        assert_eq!(&bgra[..4], &[128, 0, 0, 255]);
    }

    #[test]
    fn a_narrow_column_scales_a_picture_with_its_width() {
        assert_eq!(super::height_in((640., 360.), 1000.), 360.);
        assert_eq!(super::height_in((640., 360.), 640.), 360.);
        assert_eq!(super::height_in((640., 360.), 320.), 180.);
        // Not laid out yet: as drawn.
        assert_eq!(super::height_in((640., 360.), 0.), 360.);
    }

    #[test]
    fn a_picture_fits_the_column_and_never_grows() {
        assert_eq!(
            drawn_size((None, None), Some((2932, 1220))),
            Some((660., 275.))
        );
        assert_eq!(
            drawn_size((None, None), Some((400, 3000))),
            Some((48., 360.))
        );
        assert_eq!(drawn_size((None, None), Some((120, 80))), Some((120., 80.)));
        assert_eq!(
            drawn_size((Some(300), None), Some((600, 400))),
            Some((300., 200.))
        );
        assert_eq!(drawn_size((Some(200), Some(100)), None), Some((200., 100.)));
        assert_eq!(drawn_size((Some(200), None), None), None);
        assert_eq!(drawn_size((None, None), None), None);
        assert_eq!(drawn_size((Some(0), Some(0)), None), None);
    }

    #[test]
    fn the_page_holds_still_only_when_the_reader_is_not_moving_it() {
        assert_eq!(anchor_move(240., false), Some(240.));
        assert_eq!(anchor_move(240., true), None);
        assert_eq!(anchor_move(0.2, false), None);
        assert_eq!(anchor_move(-60., false), Some(-60.));
    }

    /// Nothing that reads a credential is reachable from the pictures'
    /// code: no token, no sign-in, no header carrying either. The real
    /// proof is the scenes' fetcher, which records every ticket it is
    /// handed: an address and nothing else.
    #[test]
    fn no_credential_is_near_a_picture() {
        let sources = [
            ("src/reader/media.rs", include_str!("media.rs")),
            ("src/reader/media/draw.rs", include_str!("media/draw.rs")),
            ("src/reader/media/demo.rs", include_str!("media/demo.rs")),
            ("src/reader/markdown.rs", include_str!("markdown.rs")),
        ];
        let banned = [
            "token",
            "authorization",
            "bearer",
            "tokensource",
            "credential",
            "prmarmot_local::auth",
            "transport",
            "cookie",
        ];
        for (path, text) in sources {
            // This test's own list is not a use.
            let text = text
                .split("fn no_credential_is_near_a_picture")
                .next()
                .unwrap_or(text);
            for line in text.lines() {
                let lower = line.to_lowercase();
                if lower.trim_start().starts_with("//") {
                    continue;
                }
                for word in banned {
                    assert!(!lower.contains(word), "{path}: {line}");
                }
            }
        }
    }
}
