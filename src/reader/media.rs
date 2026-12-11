//! Pictures in a pull request's description, drawn on the Overview only
//! (the `prose` drawing; comments and cards keep words). Core decides what
//! may load and fetches it ([`prmarmot_core::reader::media`]); this module
//! asks for the pictures near the reader, decodes each at the size it is
//! drawn and keeps them within bounds.
//!
//! One [`MediaCache`] per window, held by its root view. A picture is
//! asked for when its slot is drawn within one viewport of the visible
//! part of the page (a prepaint probe), never before, so a picture inside a
//! folded `<details>` is not fetched until it is opened.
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
//! - Remembered sizes: at most [`MAX_SIZES`]; ended fetches (failures, too
//!   large, a host to ask about) at most [`MAX_FAILURES`], the oldest
//!   forgotten first. Failures are cleared when the board refreshes and
//!   otherwise never retried by themselves.
//!
//! Closing the Overview drops every picture from the window's atlas,
//! cancels what was under way (a fetch already sent finishes on its thread
//! within its time and is thrown away), and forgets every host the reader
//! accepted: accepting is per picture, in memory only, never written down.
//!
//! No credential reaches this module: core's fetcher holds none and is
//! given none, and the ticket it is handed carries an address only.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, img, px, AnyElement, App, AppContext, Bounds, Context, Entity, Global,
    ImageSource, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderImage,
    SharedString, StatefulInteractiveElement, Styled, Task, Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::Sizable;
use gpui_component::{h_flex, v_flex, ActiveTheme};
use image::ImageFormat;
use prmarmot_core::reader::comment::{Block, Inline};
use prmarmot_core::reader::copy;
use prmarmot_core::reader::media::fetch::{
    client::MediaFetch, decided_slot, fetched_slot, Fetched, LoadTicket, Slot, SlotAction, TooLarge,
};
use prmarmot_core::reader::media::header::ImageKind;
use prmarmot_core::reader::media::{decide, Decision, MediaKind, MediaRef};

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

/// The fetcher every window's pictures go through.
#[derive(Clone)]
pub struct MediaFetcher(pub Arc<dyn MediaFetch>);

impl Global for MediaFetcher {}

impl MediaFetcher {
    fn of(cx: &App) -> Arc<dyn MediaFetch> {
        if let Some(fetcher) = cx.try_global::<MediaFetcher>() {
            return fetcher.0.clone();
        }
        // A scene that did not install its own fetcher never reaches the
        // network.
        #[cfg(all(test, feature = "shots"))]
        return Arc::new(NoNetwork);
        #[cfg(not(all(test, feature = "shots")))]
        Arc::new(prmarmot_core::reader::media::fetch::client::UreqFetch::new(
            env!("CARGO_PKG_VERSION"),
        ))
    }
}

#[cfg(all(test, feature = "shots"))]
struct NoNetwork;

#[cfg(all(test, feature = "shots"))]
impl MediaFetch for NoNetwork {
    fn fetch(&self, _: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
        Fetched::Failed {
            status: None,
            retry: false,
        }
    }
}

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
}

enum State {
    /// Waiting for a fetch.
    Queued(LoadTicket),
    Fetching,
    /// Fetched; waiting for or in a decode.
    Decoding,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
    },
    /// Shown as words: a failure, too large, or a host to ask about.
    Ended(Fetched),
}

#[derive(Clone, Copy)]
struct Slotted {
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    attrs: (Option<u32>, Option<u32>),
}

struct Job {
    url: String,
    bytes: Vec<u8>,
    kind: ImageKind,
    width: u32,
    height: u32,
}

/// One window's pictures.
pub struct MediaCache {
    fetcher: Arc<dyn MediaFetch>,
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
    /// Each slot's last bounds, the viewport it was drawn in and the
    /// picture's `width`/`height` attributes.
    slots: HashMap<String, Slotted>,
    scale: f32,
    anchor: f32,
    scrolled: bool,
    pressed: bool,
    generation: u64,
    tasks: HashMap<String, Task<()>>,
    stats: Stats,
}

impl MediaCache {
    pub fn new(cx: &App) -> Self {
        Self::with_fetcher(MediaFetcher::of(cx))
    }

    pub fn with_fetcher(fetcher: Arc<dyn MediaFetch>) -> Self {
        Self {
            fetcher,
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
            scale: 2.,
            anchor: 0.,
            scrolled: false,
            pressed: false,
            generation: 0,
            tasks: HashMap::new(),
            stats: Stats::default(),
        }
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn stats(&self) -> Stats {
        Stats {
            drawn_bytes: self.drawn_bytes as u64,
            ..self.stats
        }
    }

    /// The decision for a picture, the reader's acceptance included.
    fn ticket(&self, media: &MediaRef) -> Result<LoadTicket, Option<Slot>> {
        if let Some(ticket) = self.accepted.get(&media.url) {
            return Ok(ticket.clone());
        }
        let decision = decide(&media.url, &[], None);
        match decision.ticket() {
            Some(ticket) => Ok(ticket),
            None => Err(decided_slot(&decision).or_else(|| {
                // A signed address due for renewal: not read here yet.
                matches!(decision, Decision::Renew).then(|| Slot {
                    words: copy::IMAGE_FAILED.to_owned(),
                    action: SlotAction::OpenOnProvider,
                })
            })),
        }
    }

    fn look(&self, media: &MediaRef) -> Look {
        if let Err(slot) = self.ticket(media) {
            return match slot {
                Some(slot) => Look::Decided(slot),
                None => Look::Loading,
            };
        }
        match self.states.get(&media.url) {
            Some(State::Ready { image, .. }) => Look::Picture(image.clone()),
            Some(State::Ended(result)) => match fetched_slot(result, &media.alt) {
                Some(slot) => Look::Ended(slot),
                None => Look::Loading,
            },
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

    /// A slot was laid out: remember where, and whether it is near the
    /// reader. Returns whether it should be asked for now.
    fn record(
        &mut self,
        media: &MediaRef,
        bounds: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        scale: f32,
    ) -> bool {
        self.scale = scale;
        if self.slots.len() >= MAX_SIZES && !self.slots.contains_key(&media.url) {
            self.slots.clear();
        }
        self.slots.insert(
            media.url.clone(),
            Slotted {
                bounds,
                viewport,
                attrs: (media.width, media.height),
            },
        );
        let reach = viewport.size.height;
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
        !self.states.contains_key(&media.url) && self.ticket(media).is_ok()
    }

    /// Ask for a picture near the reader.
    pub fn want(&mut self, media: &MediaRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.states.contains_key(&media.url) || self.queue.len() >= MAX_QUEUE {
            return;
        }
        let Ok(ticket) = self.ticket(media) else {
            return;
        };
        self.states
            .insert(media.url.clone(), State::Queued(ticket.clone()));
        self.queue.push_back(media.url.clone());
        self.pump(window, cx);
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
            let Some(State::Queued(ticket)) = self.states.get(&url) else {
                continue;
            };
            let ticket = ticket.clone();
            self.start_fetch(url, ticket, window, cx);
        }
    }

    fn start_fetch(
        &mut self,
        url: String,
        ticket: LoadTicket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.states.insert(url.clone(), State::Fetching);
        self.fetching += 1;
        self.stats.fetches += 1;
        if self.decoded_once.contains(&url) {
            self.stats.refetches += 1;
        }
        let fetcher = self.fetcher.clone();
        let (tx, rx) = async_channel::bounded(1);
        // Its own thread: a fetch blocks for as long as the network takes,
        // within its time.
        let started = std::thread::Builder::new()
            .name("picture fetch".into())
            .spawn(move || {
                let deadline = Instant::now() + FETCH_TIME;
                let remaining = move || deadline.saturating_duration_since(Instant::now());
                let _ = tx.send_blocking(fetcher.fetch(&ticket, &remaining));
            })
            .is_ok();
        let generation = self.generation;
        let key = url.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = match started {
                true => rx.recv().await.ok(),
                false => None,
            }
            .unwrap_or(Fetched::Failed {
                status: None,
                retry: true,
            });
            let _ = this.update_in(cx, |this, window, cx| {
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
        match result {
            Fetched::Loaded {
                bytes,
                kind,
                width,
                height,
            } => {
                self.remember_size(&url, (width, height));
                self.keep_place(&url);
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

    /// A picture's size just became known: its slot takes that height.
    /// When the slot is above the reader, the page below it moves by the
    /// difference, so the reader's place is kept.
    fn keep_place(&mut self, url: &str) {
        let Some(slotted) = self.slots.get(url).copied() else {
            return;
        };
        if slotted.bounds.bottom() > slotted.viewport.top() {
            return;
        }
        let height = drawn_size(slotted.attrs, self.sizes.get(url).copied())
            .map_or(LOADING_HEIGHT, |(_, h)| h);
        self.anchor += height - f32::from(slotted.bounds.size.height);
    }

    /// Evict the least recently near pictures past the bound, never `kept`
    /// and never one near the reader in the latest frame.
    fn evict(&mut self, kept: &str, window: &mut Window) {
        while self.drawn_bytes > MAX_DRAWN_BYTES {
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
            if let Some(State::Ready { image, bytes }) = self.states.remove(&url) {
                self.drawn_bytes = self.drawn_bytes.saturating_sub(bytes);
                let _ = window.drop_image(image);
            }
        }
    }

    fn end(&mut self, url: String, result: Fetched) {
        if self.ended.len() >= MAX_FAILURES {
            if let Some(oldest) = self.ended.pop_front() {
                if matches!(self.states.get(&oldest), Some(State::Ended(_))) {
                    self.states.remove(&oldest);
                }
            }
        }
        self.ended.push_back(url.clone());
        self.states.insert(url, State::Ended(result));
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

    /// "Load image from HOST": this picture only, until the Overview closes.
    pub fn accept(&mut self, url: &str, cx: &mut Context<Self>) {
        let ticket = match self.states.get(url) {
            Some(State::Ended(result)) => result.accept(),
            _ => decide(url, &[], None).accept(),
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

    /// "Try again": the picture is asked for again when it is drawn.
    pub fn try_again(&mut self, url: &str, cx: &mut Context<Self>) {
        if matches!(self.states.get(url), Some(State::Ended(_))) {
            self.states.remove(url);
            cx.notify();
        }
    }

    /// The board refreshed: failed pictures may load now.
    pub fn clear_failures(&mut self, cx: &mut Context<Self>) {
        let before = self.states.len();
        self.states
            .retain(|_, state| !matches!(state, State::Ended(_)));
        self.ended.clear();
        if self.states.len() != before {
            cx.notify();
        }
    }

    /// The Overview closed: let everything go but the remembered sizes.
    pub fn clear(&mut self, window: &mut Window) {
        self.generation += 1;
        self.tasks.clear();
        for (_, state) in self.states.drain() {
            if let State::Ready { image, .. } = state {
                let _ = window.drop_image(image);
            }
        }
        self.queue.clear();
        self.decode_queue.clear();
        self.fetching = 0;
        self.decoding = 0;
        self.decoding_pixels = 0;
        self.decoding_bytes = 0;
        self.drawn_bytes = 0;
        self.near.clear();
        self.ended.clear();
        self.accepted.clear();
        self.decoded_once.clear();
        self.slots.clear();
        self.anchor = 0.;
        self.scrolled = false;
        self.pressed = false;
    }

    /// Called as the Overview is drawn: how far to move the page so the
    /// reader's place holds, unless the reader is moving it.
    pub fn take_anchor(&mut self) -> Option<f32> {
        self.frame_start = self.tick;
        let anchor = std::mem::take(&mut self.anchor);

        let moving = std::mem::take(&mut self.scrolled) || self.pressed;
        anchor_move(anchor, moving)
    }
}

#[cfg(all(test, feature = "shots"))]
impl MediaCache {
    /// Where a picture's slot was last laid out.
    pub fn shots_slot(&self, url: &str) -> Option<Bounds<Pixels>> {
        self.slots.get(url).map(|slotted| slotted.bounds)
    }

    pub fn shots_ready(&self, url: &str) -> bool {
        matches!(self.states.get(url), Some(State::Ready { .. }))
    }

    /// Whether anything is under way.
    pub fn shots_busy(&self) -> bool {
        self.fetching + self.decoding + self.queue.len() + self.decode_queue.len() > 0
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

/// Watch the Overview's scrolled page for the reader moving it.
pub fn watch_scroll<E: InteractiveElement>(element: E, cache: &Entity<MediaCache>) -> E {
    let wheel = cache.clone();
    let down = cache.clone();
    let up = cache.clone();
    let out = cache.clone();
    element
        .on_scroll(move |_, _, cx| wheel.update(cx, |c, _| c.scrolled = true))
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

enum Look {
    /// Not fetched: words decided from the address alone.
    Decided(Slot),
    Loading,
    Picture(Arc<RenderImage>),
    /// Fetched and shown as words.
    Ended(Slot),
}

/// What a description's drawing needs for its pictures.
#[derive(Clone)]
pub struct Pictures {
    pub cache: Entity<MediaCache>,
    pub provider: SharedString,
}

thread_local! {
    static PICTURES: RefCell<Option<Pictures>> = const { RefCell::new(None) };
}

/// Draw `f` with pictures: the description's Markdown drawing reads them
/// from here, so the comment drawing it shares never sees them.
pub fn with_pictures<R>(pictures: &Pictures, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Pictures>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            PICTURES.with(|p| *p.borrow_mut() = previous);
        }
    }
    let _restore = Restore(PICTURES.with(|p| p.replace(Some(pictures.clone()))));
    f()
}

/// The images of a block that holds only images (and the spaces and
/// breaks between them), each with its address when it has one.
pub fn image_refs(block: &Block) -> Option<Vec<(String, Option<MediaRef>)>> {
    let inlines = match block {
        Block::Paragraph(inlines) => inlines,
        Block::Media {
            media,
            kind: MediaKind::Image,
            ..
        } => return Some(vec![(media.alt.clone(), Some(media.clone()))]),
        _ => return None,
    };
    let mut images = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Image { alt, src } => images.push((alt.clone(), src.clone())),
            Inline::Break => {}
            Inline::Text(text) if text.trim().is_empty() => {}
            _ => return None,
        }
    }
    (!images.is_empty()).then_some(images)
}

/// The blocks as they are drawn, each with its index: while pictures are
/// drawn, image blocks one after another (the parser makes a block of each
/// image of a paragraph) are one row; otherwise every block is alone.
pub fn runs(blocks: &[Block]) -> Vec<(usize, &[Block])> {
    let active = PICTURES.with(|p| p.borrow().is_some());
    let mut out = Vec::new();
    let mut n = 0;
    while n < blocks.len() {
        let mut end = n + 1;
        if active && image_refs(&blocks[n]).is_some() {
            while end < blocks.len() && image_refs(&blocks[end]).is_some() {
                end += 1;
            }
        }
        out.push((n, &blocks[n..end]));
        n = end;
    }
    out
}

/// A row of pictures, when pictures are being drawn and every block of
/// `run` is only images; `None` otherwise. Pictures that fit side by side
/// sit side by side; the rest wrap.
pub fn picture_run(id: &str, run: &[Block], cx: &App) -> Option<AnyElement> {
    let pictures = PICTURES.with(|p| p.borrow().clone())?;
    let mut images = Vec::new();
    for block in run {
        images.extend(image_refs(block)?);
    }
    Some(
        h_flex()
            .w_full()
            .flex_wrap()
            .items_start()
            .gap(px(8.))
            .children(images.into_iter().enumerate().map(|(k, (alt, src))| {
                let id = format!("{id}-{k}");
                match src {
                    Some(media) => slot(&id, &media, &pictures, cx),
                    None => {
                        let text = copy::image_not_loaded(&alt);
                        words(&id, &text, Some(&text), None, None, cx)
                    }
                }
            }))
            .into_any_element(),
    )
}

fn slot(id: &str, media: &MediaRef, pictures: &Pictures, cx: &App) -> AnyElement {
    let cache = pictures.cache.read(cx);
    let look = cache.look(media);
    let (width, height) = cache.size_of(media);
    let action = |slot: &Slot| action(id, media, &slot.action, pictures, cx);
    let body = match &look {
        Look::Decided(slot) => {
            return words(
                id,
                &slot.words,
                said(slot),
                action(slot),
                disclosure(slot),
                cx,
            );
        }
        Look::Picture(image) => {
            let alt = if media.alt.trim().is_empty() {
                "Image".to_owned()
            } else {
                media.alt.clone()
            };
            div()
                .id(SharedString::from(format!("mdp-{id}")))
                .role(gpui::Role::Image)
                .aria_label(alt)
                .size_full()
                .child(img(ImageSource::Render(image.clone())).size_full())
                .into_any_element()
        }
        Look::Loading => boxed_words(
            id,
            copy::IMAGE_LOADING,
            Some(copy::IMAGE_LOADING),
            None,
            None,
            cx,
        ),
        Look::Ended(slot) => boxed_words(
            id,
            &slot.words,
            said(slot),
            action(slot),
            disclosure(slot),
            cx,
        ),
    };
    let probe = {
        let cache = pictures.cache.clone();
        let media = media.clone();
        canvas(
            move |bounds, window, cx| {
                let viewport = window.content_mask().bounds;
                let scale = window.scale_factor();
                let wanted = cache.update(cx, |c, _| c.record(&media, bounds, viewport, scale));
                if wanted {
                    let cache = cache.clone();
                    window.defer(cx, move |window, cx| {
                        cache.update(cx, |c, cx| c.want(&media, window, cx));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    };
    div()
        .relative()
        .flex_none()
        .map(|d| match width {
            Some(w) => d.w(px(w)).max_w_full(),
            None => d.w_full(),
        })
        .h(px(height))
        .child(body)
        .child(probe)
        .into_any_element()
}

/// A slot's words beside its action: none when the action says them
/// ("Load image from HOST" is its own button).
fn said(slot: &Slot) -> Option<&str> {
    (!matches!(slot.action, SlotAction::Load { .. })).then_some(slot.words.as_str())
}

fn disclosure(slot: &Slot) -> Option<String> {
    match &slot.action {
        SlotAction::Load { .. } => Some(copy::LOAD_IMAGE_DISCLOSURE.to_owned()),
        _ => None,
    }
}

fn action(
    id: &str,
    media: &MediaRef,
    action: &SlotAction,
    pictures: &Pictures,
    _cx: &App,
) -> Option<AnyElement> {
    let button = |key: &str, label: String| {
        Button::new(SharedString::from(format!("mdp-{key}-{id}")))
            .link()
            .small()
            .label(label)
    };
    let url = media.url.clone();
    let cache = pictures.cache.clone();
    Some(match action {
        SlotAction::None => return None,
        SlotAction::TryAgain => button("retry", copy::TRY_AGAIN.to_owned())
            .on_click(move |_, _, cx| cache.update(cx, |c, cx| c.try_again(&url, cx)))
            .into_any_element(),
        SlotAction::OpenOnProvider => button("open", format!("Open on {}", pictures.provider))
            .role(gpui::Role::Link)
            .on_click(move |_, _, cx| {
                crate::open::open_web_url(cx, &url);
            })
            .into_any_element(),
        SlotAction::Load { host } => button("load", copy::load_image_from(host))
            .on_click(move |_, _, cx| cache.update(cx, |c, cx| c.accept(&url, cx)))
            .into_any_element(),
    })
}

/// A picture's place drawn as words, the size it keeps.
fn boxed_words(
    id: &str,
    label: &str,
    text: Option<&str>,
    action: Option<AnyElement>,
    disclosure: Option<String>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .id(SharedString::from(format!("mdw-{id}")))
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(label.to_owned()))
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .px(px(12.))
        .rounded(px(6.))
        .bg(theme.muted)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .children(text.map(str::to_owned))
        .children(action)
        .children(disclosure.map(|d| div().text_size(px(11.)).child(d)))
        .into_any_element()
}

/// Words in place of a picture that is not fetched: the overview's dashed
/// placeholder, as wide as the column.
fn words(
    id: &str,
    label: &str,
    text: Option<&str>,
    action: Option<AnyElement>,
    disclosure: Option<String>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .id(SharedString::from(format!("mdi-{id}")))
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(label.to_owned()))
        .w_full()
        .gap(px(2.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(6.))
        .bg(theme.muted)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .children(text.map(str::to_owned))
                .children(action),
        )
        .children(disclosure.map(|d| div().text_size(px(11.)).child(d)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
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
