//! Pause offscreen work, keeping its remaining allowance and reserved slot.
//! Failed or evicted frames keep their slots but never retry.

mod native;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{Context, RenderImage, Task, Window};
use prmarmot_core::reader::media::fetch::client::preview::{Cancel, PageBudget, Preview, MAX_TIME};
use prmarmot_core::reader::media::video::Format;
use prmarmot_core::reader::media::MAX_MEDIA_PER_BODY;

use super::{MediaCache, MAX_HEIGHT, MAX_WIDTH};

#[derive(Default)]
pub(super) struct Page {
    budget: PageBudget,
    stages: Vec<Stage>,
    running: Option<Running>,
}

struct Stage {
    url: String,
    target: Option<(u32, u32)>,
    pending: Option<Job>,
    picture: Option<(Arc<RenderImage>, usize)>,
}

struct Job {
    data: Preview,
    format: Format,
    remaining: Duration,
    cancel: Cancel,
}

enum Outcome {
    Ready(image::RgbaImage),
    Paused(Box<Job>),
}

struct Running {
    url: String,
    cancel: Cancel,
    _task: Task<()>,
    _closed: gpui::Subscription,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

impl Page {
    pub(super) fn offer(&mut self, url: &str, format: Format, mut data: Preview, started: Instant) {
        if self.stages.len() >= MAX_MEDIA_PER_BODY
            || self.reserved(url)
            || started.elapsed() >= MAX_TIME
        {
            return;
        }
        let Some(cancel) = data.begin(&self.budget) else {
            return;
        };
        self.stages.push(Stage {
            url: url.to_owned(),
            target: None,
            pending: Some(Job {
                data,
                format,
                remaining: MAX_TIME.saturating_sub(started.elapsed()),
                cancel,
            }),
            picture: None,
        });
    }

    pub(super) fn start_frame(&mut self) {
        for stage in &mut self.stages {
            stage.target = None;
        }
    }

    pub(super) fn visible(&mut self, url: &str, width: f32, height: f32, scale: f32) {
        if let Some(stage) = self.stages.iter_mut().find(|s| s.url == url) {
            let w = (width * scale).ceil().min(MAX_WIDTH * 2.) as u32;
            let h = (height * scale).ceil().min(MAX_HEIGHT * 2.) as u32;
            if w > 0 && h > 0 {
                stage.target = Some((w, h));
            }
        }
    }

    pub(super) fn reserved(&self, url: &str) -> bool {
        self.stages.iter().any(|s| s.url == url)
    }

    pub(super) fn picture(&self, url: &str) -> Option<Arc<RenderImage>> {
        let stage = self.stages.iter().find(|s| s.url == url)?;
        stage.picture.as_ref().map(|(image, _)| image.clone())
    }

    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || self.stages.iter().any(|s| s.pending.is_some())
    }

    pub(super) fn stop(&mut self) {
        self.running = None;
        for stage in &mut self.stages {
            stage.pending = None;
        }
    }

    pub(super) fn clear(&mut self, window: &mut Window, drawn: &mut usize) {
        for stage in std::mem::take(self).stages {
            if let Some((image, bytes)) = stage.picture {
                *drawn -= bytes;
                let _ = window.drop_image(image);
            }
        }
    }

    pub(super) fn evict(
        &mut self,
        window: &mut Window,
        drawn: &mut usize,
        near: &std::collections::HashMap<String, u64>,
    ) -> bool {
        let Some(stage) = self
            .stages
            .iter_mut()
            .filter(|s| s.picture.is_some())
            .min_by_key(|s| near.get(&s.url).copied().unwrap_or(0))
        else {
            return false;
        };
        let (image, bytes) = stage.picture.take().unwrap();
        *drawn -= bytes;
        let _ = window.drop_image(image);
        true
    }
}

impl MediaCache {
    /// Run after all slots have reported visibility, including repeated links.
    pub(super) fn pump_stills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(running) = &self.stills.running {
            if !self
                .stills
                .stages
                .iter()
                .any(|s| s.url == running.url && s.target.is_some())
            {
                running.cancel.pause();
            }
            return;
        }
        if self.active.is_some() {
            return;
        }
        for stage in &mut self.stills.stages {
            let Some(target) = stage.target else { continue };
            let Some(job) = stage.pending.take() else {
                continue;
            };
            if job.data.expires_at().is_some_and(|at| {
                super::now().saturating_add(prmarmot_core::reader::media::RENEW_MARGIN) >= at
            }) {
                continue;
            }
            let deadline = Instant::now() + job.remaining;
            let url = stage.url.clone();
            let cancel = job.cancel.clone();
            let (tx, rx) = async_channel::bounded(1);
            let worker = std::thread::Builder::new()
                .name("video still".into())
                .spawn(move || {
                    // A cancelled page may still be unwinding when another opens.
                    static SERIAL: Mutex<()> = Mutex::new(());
                    let Ok(_guard) = SERIAL.lock() else { return };
                    if let Some(outcome) = native::frame(job, deadline, target) {
                        let _ = tx.send_blocking(outcome);
                    }
                });
            if worker.is_err() {
                continue;
            }
            let id = window.window_handle().window_id();
            let closed = cancel.clone();
            let subscription = cx.on_window_closed(move |_, window| {
                if window == id {
                    closed.stop();
                }
            });
            let key = url.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let outcome = rx.recv().await.ok();
                let _ = this.update_in(cx, |this, window, cx| {
                    this.stills.running = None;
                    match outcome {
                        Some(Outcome::Ready(pixels)) => this.save_frame(&key, pixels, window),
                        Some(Outcome::Paused(job)) => {
                            if let Some(stage) =
                                this.stills.stages.iter_mut().find(|s| s.url == key)
                            {
                                stage.pending = Some(*job);
                            }
                        }
                        None => {}
                    }
                    cx.notify();
                });
            });
            self.stills.running = Some(Running {
                url,
                cancel,
                _task: task,
                _closed: subscription,
            });
            break;
        }
    }

    fn save_frame(&mut self, url: &str, pixels: image::RgbaImage, window: &mut Window) {
        let Some(stage) = self.stills.stages.iter_mut().find(|s| s.url == url) else {
            return;
        };
        let bytes = pixels.len();
        self.drawn_bytes += bytes;
        stage.picture = Some((
            Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
            bytes,
        ));
        self.evict(url, window);
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn shots_still(&mut self, url: &str, ready: bool, window: &mut Window) {
        if !self.stills.reserved(url) {
            self.stills.stages.push(Stage {
                url: url.to_owned(),
                target: None,
                pending: None,
                picture: None,
            });
        }
        if ready {
            let mut picture = image::imageops::thumbnail(&super::demo::map(), 480, 300);
            for pixel in picture.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            self.save_frame(url, picture, window);
        }
    }
}
