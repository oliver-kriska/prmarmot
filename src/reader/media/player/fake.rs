//! Headless scenes never construct an AVPlayer. The test clock moves only
//! by seeking, so every screenshot shows the same synthetic frame.

use super::{MediaCache, Phase, Snapshot};
use gpui::{div, px, rgb, AnyElement, App, IntoElement, ParentElement, Styled};
use std::cell::Cell;
use std::io::Read;
use std::path::Path;

thread_local! {
    static SAMPLES: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

pub(super) struct Native {
    clock: Snapshot,
    portrait: bool,
}

impl Native {
    pub(super) fn open(path: &Path) -> Result<Self, ()> {
        let mut header = [0; 4];
        std::fs::File::open(path)
            .unwrap()
            .read_exact(&mut header)
            .unwrap();
        let (phase, duration) = match &header {
            b"clip" | b"tall" => (Phase::Playing, Some(65.)),
            b"live" => (Phase::Playing, None),
            b"wait" => (Phase::Preparing, None),
            _ => return Err(()),
        };
        LIVE.set(LIVE.get() + 1);
        Ok(Self {
            portrait: &header == b"tall",
            clock: Snapshot {
                phase,
                elapsed: 12.,
                duration,
            },
        })
    }

    pub(super) fn play(&mut self) {
        if self.clock.phase == Phase::Ended {
            self.clock.elapsed = 0.;
        }
        self.clock.phase = Phase::Playing;
    }

    pub(super) fn pause(&mut self) {
        self.clock.phase = Phase::Paused;
    }
    pub(super) fn mute(&mut self, _: bool) {}

    pub(super) fn seek(&mut self, seconds: f64, done: impl FnOnce() + Send + 'static) {
        self.clock.elapsed = seconds;
        if self.clock.phase == Phase::Ended {
            self.clock.phase = Phase::Paused;
        }
        done();
    }

    pub(super) fn sample(&mut self) -> Result<Snapshot, ()> {
        SAMPLES.set(SAMPLES.get() + 1);
        if Some(self.clock.elapsed) == self.clock.duration {
            self.clock.phase = Phase::Ended;
        }
        Ok(Snapshot { ..self.clock })
    }

    pub(super) fn frame(&self) -> Option<AnyElement> {
        if self.clock.phase == Phase::Preparing {
            return None;
        }
        if self.portrait {
            return Some(
                div()
                    .size_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .h_full()
                            .aspect_ratio(9. / 16.)
                            .bg(rgb(0x183c46))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(0xf4faf8))
                            .child("Offline maps")
                            .children(crate::app::shots_probe("portrait-frame")),
                    )
                    .into_any_element(),
            );
        }
        Some(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x183c46))
                .child(
                    div()
                        .p(px(24.))
                        .rounded(px(8.))
                        .bg(rgb(0xf4faf8))
                        .text_color(rgb(0x183c46))
                        .child("Offline maps · Download complete"),
                )
                .into_any_element(),
        )
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        LIVE.set(LIVE.get() - 1);
    }
}

impl MediaCache {
    pub(crate) fn shots_player(&self, cx: &App) -> (String, usize, usize, bool) {
        let player = self.active.as_ref().map(|a| a.view.read(cx));
        (
            player.map_or_else(String::new, |p| format!("{:?}", p.phase)),
            SAMPLES.get(),
            LIVE.get(),
            player.is_some_and(|p| p.pending),
        )
    }

    pub(crate) fn shots_muted(&self, cx: &App) -> bool {
        self.active.as_ref().unwrap().view.read(cx).muted
    }
}
