//! Exactly one selected clip per window. The cache owns the selection
//! and download; only the small player view repaints as the clock advances.

mod cache;
#[cfg(not(all(test, feature = "shots")))]
mod native;
#[cfg(all(test, feature = "shots"))]
#[path = "player/fake.rs"]
mod native;
mod ui;

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, FocusHandle, Task, WeakEntity, Window};
use prmarmot_core::reader::media::fetch::client::DownloadError;
use prmarmot_core::reader::media::fetch::Fetched;
use prmarmot_core::reader::media::rendered::After;
use prmarmot_core::reader::media::video::Video;
use prmarmot_core::reader::media::MediaRef;

use super::{MediaCache, Plan};
pub(crate) use cache::sweep;
use cache::CopyFile;
use native::Native;
pub(super) use ui::play;

#[derive(Clone)]
pub(super) struct Clip {
    pub id: String,
    pub name: String,
    pub media: MediaRef,
    pub video: Video,
    pub scroll: gpui::ScrollHandle,
    pub page_focus: FocusHandle,
    pub in_sheet: bool,
}

pub(super) struct Active {
    clip: Clip,
    source: FocusHandle,
    view: Entity<Player>,
    drawn: Cell<bool>,
    deadline: Instant,
    renewed: bool,
    transfer: Option<Task<()>>,
}

impl Active {
    pub(super) fn stop(self, cx: &mut App) {
        // A drawn frame can still hold the entity. Release its resources now.
        self.view.update(cx, |p, _| p.release());
    }
}

enum Update {
    Percent(u64),
    Done(Result<(), DownloadError>),
}

struct Output {
    file: File,
    total: Option<u64>,
    written: u64,
    tx: async_channel::Sender<Update>,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.tx.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = self.file.write(bytes)?;
        let before = self.written;
        self.written += count as u64;
        if let Some(total) = self.total.filter(|&n| n > 0) {
            let percent = self.written * 100 / total;
            if percent != before * 100 / total {
                let _ = self.tx.try_send(Update::Percent(percent));
            }
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl MediaCache {
    fn start_video(
        &mut self,
        clip: Clip,
        source: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Retry replaces the player without revealing it a second time.
        let reveal = self
            .active
            .as_ref()
            .filter(|a| a.source == source)
            .map_or(Reveal::Pending, |a| a.view.read(cx).reveal);
        self.stop_video(cx);
        let owner = cx.weak_entity();
        let view = cx.new(|cx| Player::new(owner, &clip, reveal, window, cx));
        self.active = Some(Active {
            clip,
            source,
            view,
            drawn: Cell::new(false),
            deadline: Instant::now() + Duration::from_secs(120),
            transfer: None,
            renewed: false,
        });
        if let Some(active) = &self.active {
            self.rendered.try_again(&active.clip.media.url);
        }
        self.continue_video(window, cx);
        cx.notify();
    }

    pub(super) fn continue_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = &self.active else { return };
        if active.transfer.is_some() || !matches!(active.view.read(cx).phase, Phase::Downloading) {
            return;
        }
        let ticket = match self.plan(&active.clip.media) {
            Plan::Ask if !active.renewed && self.asker.is_some() => {
                let active = self.active.as_mut().unwrap();
                active.renewed = true;
                let url = active.clip.media.url.clone();
                return self.ask(&url, window, cx);
            }
            Plan::Wait => return,
            Plan::Fetch(ticket) => ticket,
            _ => return active.view.update(cx, |p, cx| p.fail(Phase::Failed, cx)),
        };
        let video = active.clip.video;
        let Some((copy, file)) = CopyFile::create(video.format) else {
            return active.view.update(cx, |p, cx| p.fail(Phase::Failed, cx));
        };
        // Cancel unlinks immediately. Keep the slot occupied until a blocked
        // read returns so repeated clicks cannot accumulate worker threads.
        let writing = copy.lock.clone();
        let view = active.view.clone();
        view.update(cx, |p, _| p.copy = Some(copy));
        let deadline = active.deadline;
        let fetcher = self.fetcher.clone();
        let (tx, rx) = async_channel::bounded(2);
        let started = std::thread::Builder::new()
            .name("video download".into())
            .spawn(move || {
                let mut output = Output {
                    file,
                    total: video.bytes,
                    written: 0,
                    tx: tx.clone(),
                };
                let remaining = || {
                    if tx.is_closed() {
                        Duration::ZERO
                    } else {
                        deadline.saturating_duration_since(Instant::now())
                    }
                };
                let result = fetcher.download(&ticket, video, &remaining, &mut output);
                drop(output);
                drop(writing);
                let _ = tx.send_blocking(Update::Done(result));
            });
        if started.is_err() {
            return view.update(cx, |p, cx| p.fail(Phase::Failed, cx));
        }
        self.active.as_mut().unwrap().transfer =
            Some(cx.spawn_in(window, async move |this, cx| loop {
                let update = rx
                    .recv()
                    .await
                    .unwrap_or(Update::Done(Err(DownloadError::Failed)));
                let done = matches!(update, Update::Done(_));
                let _ = this.update_in(cx, |cache, window, cx| {
                    let Some(active) = cache.active.as_mut().filter(|a| a.view == view) else {
                        return;
                    };
                    match update {
                        Update::Percent(n) => view.update(cx, |p, cx| {
                            p.percent = Some(n);
                            cx.notify();
                        }),
                        Update::Done(result) => {
                            active.transfer = None;
                            if result == Err(DownloadError::Expired)
                                && !active.renewed
                                && cache.rendered.ended(
                                    &active.clip.media.url,
                                    true,
                                    &Fetched::Expired,
                                ) == After::Again
                            {
                                view.update(cx, |p, _| {
                                    p.copy = None;
                                    p.percent = None;
                                });
                                return cache.continue_video(window, cx);
                            }
                            view.update(cx, |p, cx| match result {
                                Ok(()) if Instant::now() <= deadline => p.ready(window, cx),
                                Err(DownloadError::TooLarge) => p.fail(Phase::Large, cx),
                                Err(DownloadError::Invalid) => p.fail(Phase::Unsupported, cx),
                                _ => p.fail(Phase::Failed, cx),
                            });
                        }
                    }
                });
                if done {
                    break;
                }
            }));
    }

    pub(crate) fn close_video(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let scroll = &active.clip.scroll;
        let shift = match active.view.read(cx).reveal {
            Reveal::Shifted { dy, .. } => {
                scroll.set_offset(scroll.offset() + gpui::point(gpui::px(0.), dy));
                dy
            }
            _ => gpui::px(0.),
        };
        if self.slots.get(&active.clip.id).is_some_and(|slot| {
            slot.bounds.top() + shift < slot.viewport.bottom()
                && slot.bounds.bottom() + shift > slot.viewport.top()
        }) {
            active.source.focus(window, cx);
        } else {
            active.clip.page_focus.focus(window, cx);
        }
        self.stop_video(cx);
        true
    }

    pub(crate) fn check_video_drawn(&self, cx: &mut App) {
        if let Some(active) = &self.active {
            if !active.drawn.replace(false) {
                active.view.update(cx, |p, cx| p.hide(cx));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Downloading,
    Ready,
    Preparing,
    Playing,
    Paused,
    Ended,
    Failed,
    Unsupported,
    Large,
    Closed,
}

struct Snapshot {
    phase: Phase,
    elapsed: f64,
    duration: Option<f64>,
}

#[derive(Clone, Copy)]
enum Reveal {
    Pending,
    Shifted { top: gpui::Pixels, dy: gpui::Pixels },
    Done,
}

struct Player {
    owner: WeakEntity<MediaCache>,
    name: String,
    scroll: gpui::ScrollHandle,
    in_sheet: bool,
    dimensions: Option<(u32, u32)>,
    reveal: Reveal,
    _subscriptions: [gpui::Subscription; 4],
    primary: FocusHandle,
    seek_focus: FocusHandle,
    phase: Phase,
    percent: Option<u64>,
    armed: bool,
    visible: bool,
    muted: bool,
    elapsed: f64,
    duration: Option<f64>,
    pending: bool,
    seek_task: Option<Task<()>>,
    preparing: Option<Task<()>>,
    native: Option<Native>,
    copy: Option<CopyFile>,
}

impl Player {
    fn new(
        owner: WeakEntity<MediaCache>,
        clip: &Clip,
        reveal: Reveal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary = cx.focus_handle().tab_stop(true);
        primary.focus(window, cx);
        let blur = cx.on_blur(&primary, window, |p, _, _| p.armed = false);
        let activation = cx.observe_window_activation(window, |p, w, cx| {
            if !w.is_window_active() {
                p.disarm(cx);
            }
        });
        let visibility = cx.observe_window_visibility(window, |p, v, _, cx| {
            if !v.is_visible() {
                p.disarm(cx);
            }
        });
        // The root can outlive its window. Don't leave a private copy
        // around until the last reference drops or the app quits.
        let id = window.window_handle().window_id();
        let cache = owner.clone();
        let closed = cx.on_window_closed(move |cx, closed| {
            if closed == id {
                let _ = cache.update(cx, |media, cx| media.stop_video(cx));
            }
        });
        Self {
            owner,
            name: clip.name.clone(),
            scroll: clip.scroll.clone(),
            in_sheet: clip.in_sheet,
            dimensions: clip.video.dimensions,
            reveal,
            _subscriptions: [blur, activation, visibility, closed],
            primary,
            seek_focus: cx.focus_handle().tab_stop(true),
            phase: Phase::Downloading,
            percent: None,
            armed: window.is_window_active() && window.is_visible(),
            visible: false,
            muted: true,
            elapsed: 0.,
            duration: clip.video.seconds.map(|n| n as f64),
            pending: false,
            seek_task: None,
            preparing: None,
            native: None,
            copy: None,
        }
    }

    fn release(&mut self) {
        self.phase = Phase::Closed;
        self.preparing = None;
        self.seek_task = None;
        self.native = None;
        self.copy = None;
        self.pending = false;
    }

    fn fail(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.release();
        self.phase = phase;
        cx.notify();
    }

    fn ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Ready;
        if self.armed && self.visible {
            self.armed = false;
            if self.primary.is_focused(window) {
                self.toggle(window, cx);
            }
        }
        cx.notify();
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.disarm(cx);
    }

    fn disarm(&mut self, cx: &mut Context<Self>) {
        self.armed = false;
        if matches!(self.phase, Phase::Playing | Phase::Preparing) {
            self.pause(cx);
        }
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        if let Some(native) = &mut self.native {
            native.pause();
        }
        self.phase = Phase::Paused;
        self.preparing = None;
        cx.notify();
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Playing | Phase::Preparing) {
            return self.pause(cx);
        }
        if !window.is_window_active() || !window.is_visible() || !self.visible {
            return;
        }
        match self.phase {
            Phase::Ready => {
                let Some(file) = &self.copy else { return };
                let Ok(native) = Native::open(&file.path) else {
                    return self.fail(Phase::Unsupported, cx);
                };
                self.native = Some(native);
            }
            Phase::Paused | Phase::Ended => {
                if let Some(native) = &mut self.native {
                    native.play();
                }
            }
            _ => return,
        }
        self.phase = Phase::Preparing;
        self.sample(window, cx);
    }

    fn sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(native) = &mut self.native else {
            return;
        };
        let Ok(snapshot) = native.sample() else {
            return self.fail(Phase::Unsupported, cx);
        };
        self.elapsed = snapshot.elapsed;
        self.duration = snapshot.duration;
        self.phase = snapshot.phase;
        if self.phase == Phase::Preparing && self.preparing.is_none() {
            // Waiting for AVFoundation isn't a reason to repaint at display rate.
            self.preparing = Some(cx.spawn_in(window, async move |this, cx| {
                for _ in 0..100 {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if this
                        .update_in(cx, |p, w, cx| {
                            if p.phase == Phase::Preparing {
                                p.sample(w, cx);
                            }
                            p.phase == Phase::Preparing
                        })
                        .ok()
                        != Some(true)
                    {
                        return;
                    }
                }
                let _ = this.update(cx, |p, cx| p.fail(Phase::Unsupported, cx));
            }));
        } else if self.phase != Phase::Preparing {
            self.preparing = None;
        }
        if self.phase == Phase::Playing && !self.pending {
            self.pending = true;
            let view = cx.weak_entity();
            window.on_next_frame(move |w, cx| {
                let _ = view.update(cx, |p, cx| {
                    p.pending = false;
                    if p.phase == Phase::Playing {
                        if p.visible && w.is_window_active() && w.is_visible() {
                            p.sample(w, cx);
                        } else {
                            p.disarm(cx);
                        }
                    }
                });
            });
        }
        cx.notify();
    }

    fn seek(&mut self, target: f64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(native), Some(duration)) = (&mut self.native, self.duration) else {
            return;
        };
        self.elapsed = target.clamp(0., duration);
        if self.phase == Phase::Ended {
            self.phase = Phase::Paused;
        }
        let (tx, rx) = async_channel::bounded(1);
        native.seek(self.elapsed, move || {
            let _ = tx.try_send(());
        });
        self.seek_task = Some(cx.spawn_in(window, async move |this, cx| {
            if rx.recv().await.is_ok() {
                let _ = this.update_in(cx, |p, w, cx| {
                    if p.phase == Phase::Paused && p.visible {
                        p.sample(w, cx);
                    }
                });
            }
        }));
        cx.notify();
    }
}
