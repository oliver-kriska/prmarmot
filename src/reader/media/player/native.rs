//! One local movie on the GPUI main thread. The parent owns the playback clock.

use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::{
    AVAssetReferenceRestrictions, AVPlayer, AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification,
    AVPlayerItemFailedToPlayToEndTimeNotification, AVPlayerItemStatus, AVPlayerItemVideoOutput,
    AVPlayerStatus, AVPlayerTimeControlStatus, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{kCMTimeZero, CMTime};
use objc2_core_video::{
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as FORMAT,
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferGetWidthOfPlane,
};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol, NSString, NSURL,
};

use super::{Phase, Snapshot};

pub(super) struct Native {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    latest: Option<CFRetained<CVPixelBuffer>>,
    paused: bool,
    ended: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    observers: [Retained<ProtocolObject<dyn NSObjectProtocol>>; 2],
}

impl Native {
    pub(super) fn open(path: &Path) -> Result<Self, ()> {
        let main = MainThreadMarker::new().ok_or(())?;
        let url = NSURL::from_file_path(path).ok_or(())?;
        // SAFETY: The framework key takes an NSNumber wrapping the restriction bits.
        // Construct the item on the main thread from this file URL only.
        let item = unsafe {
            let restrictions =
                NSNumber::numberWithUnsignedInteger(AVAssetReferenceRestrictions::ForbidAll.bits());
            let options = NSDictionary::<NSString, AnyObject>::from_slices(
                &[AVURLAssetReferenceRestrictionsKey],
                &[&restrictions],
            );
            let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
            AVPlayerItem::playerItemWithAsset(&asset, main)
        };

        // SAFETY: Core Video's constant CFString keys bridge to NSString. Their
        // values are the format number, a boolean and an empty IOSurface dictionary.
        // Configure this fresh output before it is shared with the item.
        let output = unsafe {
            let attributes = NSDictionary::<NSString, AnyObject>::from_slices::<NSString>(
                &[
                    kCVPixelBufferPixelFormatTypeKey.as_ref(),
                    kCVPixelBufferMetalCompatibilityKey.as_ref(),
                    kCVPixelBufferIOSurfacePropertiesKey.as_ref(),
                ],
                &[
                    &NSNumber::numberWithUnsignedInt(FORMAT),
                    &NSNumber::numberWithBool(true),
                    &NSDictionary::<NSString, AnyObject>::new(),
                ],
            );
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                AVPlayerItemVideoOutput::alloc(),
                Some(&attributes),
            );
            output.setSuppressesPlayerRendering(true);
            item.addOutput(&output);
            output
        };

        // A rate of zero alone cannot distinguish a pause, a stall and the end.
        let ended = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: Both notification names are framework constants for this item.
        // The center copies each block; only an owned atomic crosses threads.
        let observers = unsafe {
            [
                (AVPlayerItemDidPlayToEndTimeNotification, ended.clone()),
                (
                    AVPlayerItemFailedToPlayToEndTimeNotification,
                    failed.clone(),
                ),
            ]
            .map(|(name, flag)| {
                let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                    flag.store(true, Ordering::Relaxed);
                });
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(&item),
                    None,
                    &block,
                )
            })
        };

        // SAFETY: A new main-thread player, configured before attaching its only item.
        let player = unsafe {
            let player = AVPlayer::playerWithPlayerItem(None, main);
            player.setAllowsExternalPlayback(false);
            player.setMuted(true);
            player.replaceCurrentItemWithPlayerItem(Some(&item));
            player.play();
            player
        };
        Ok(Self {
            player,
            item,
            output,
            latest: None,
            paused: false,
            ended,
            failed,
            observers,
        })
    }

    pub(super) fn pause(&mut self) {
        self.paused = true;
        // SAFETY: Native retains the main-thread-only player for this call.
        unsafe { self.player.pause() };
    }

    pub(super) fn play(&mut self) {
        if self.ended.load(Ordering::Relaxed) {
            self.seek(0.0, || {});
        }
        self.paused = false;
        // SAFETY: Native retains the main-thread-only player for this call.
        unsafe { self.player.play() };
    }

    pub(super) fn mute(&mut self, muted: bool) {
        // SAFETY: Native retains the main-thread-only player for this call.
        unsafe { self.player.setMuted(muted) };
    }

    pub(super) fn seek(&mut self, seconds: f64, done: impl FnOnce() + Send + 'static) {
        if !seconds.is_finite() || seconds < 0.0 {
            return done();
        }
        self.ended.store(false, Ordering::Relaxed);
        let done = Mutex::new(Some(done));
        let completion = RcBlock::new(move |_: Bool| {
            // AVFoundation also completes interrupted seeks, possibly synchronously.
            if let Some(done) = done.lock().ok().and_then(|mut slot| slot.take()) {
                done();
            }
        });
        // SAFETY: Finite time and positive timescale, with zero tolerance for a
        // paused frame. The copied block owns its Send callback, not the player.
        unsafe {
            self.player
                .seekToTime_toleranceBefore_toleranceAfter_completionHandler(
                    CMTime::with_seconds(seconds, 600),
                    kCMTimeZero,
                    kCMTimeZero,
                    &completion,
                );
        }
    }

    pub(super) fn sample(&mut self) -> Result<Snapshot, ()> {
        // SAFETY: Main-thread reads of the retained player and its sole item.
        // CMTimeGetSeconds accepts indefinite and invalid times (returns NaN).
        let (status, control, time, elapsed, duration) = unsafe {
            let status = self.item.status();
            if status == AVPlayerItemStatus::Failed
                || self.player.status() == AVPlayerStatus::Failed
                || self.failed.load(Ordering::Relaxed)
            {
                return Err(());
            }
            let time = self.item.currentTime();
            (
                status,
                self.player.timeControlStatus(),
                time,
                time.seconds(),
                self.item.duration().seconds(),
            )
        };
        let ready = status == AVPlayerItemStatus::ReadyToPlay && elapsed.is_finite();
        if ready {
            // presentationSize can still be zero when the item becomes ready.
            // Wait for a real frame within the preparation deadline instead.
            // SAFETY: The time belongs to the item this output is attached to.
            // The optional display-time out pointer may be null; copy returns +1.
            let next = unsafe {
                if self.output.hasNewPixelBufferForItemTime(time) {
                    self.output
                        .copyPixelBufferForItemTime_itemTimeForDisplay(time, ptr::null_mut())
                } else {
                    None
                }
            };
            if let Some(buffer) = next {
                // GPUI Fast's Metal surface reads exactly these two 420f planes.
                let w = CVPixelBufferGetWidth(&buffer);
                let h = CVPixelBufferGetHeight(&buffer);
                if CVPixelBufferGetPixelFormatType(&buffer) != FORMAT
                    || !(1..=8192).contains(&w)
                    || !(1..=8192).contains(&h)
                    || w * h > 4096 * 4096
                    || CVPixelBufferGetPlaneCount(&buffer) != 2
                    || CVPixelBufferGetWidthOfPlane(&buffer, 0) != w
                    || CVPixelBufferGetHeightOfPlane(&buffer, 0) != h
                    || CVPixelBufferGetWidthOfPlane(&buffer, 1) != w.div_ceil(2)
                    || CVPixelBufferGetHeightOfPlane(&buffer, 1) != h.div_ceil(2)
                {
                    return Err(());
                }
                self.latest = Some(buffer.into());
            }
        }
        let phase = if self.ended.load(Ordering::Relaxed) {
            self.latest.as_ref().ok_or(())?;
            // Seeking away from the end doesn't restart AVPlayer by itself.
            self.paused = true;
            Phase::Ended
        } else if self.paused {
            Phase::Paused
        } else if ready && self.latest.is_some() && control == AVPlayerTimeControlStatus::Playing {
            Phase::Playing
        } else {
            Phase::Preparing
        };
        Ok(Snapshot {
            phase,
            elapsed: if elapsed.is_finite() {
                elapsed.max(0.0)
            } else {
                0.0
            },
            duration: (duration.is_finite() && duration > 0.0).then_some(duration),
        })
    }

    pub(super) fn frame(&self) -> Option<gpui::AnyElement> {
        use gpui::{IntoElement, Styled};
        self.latest
            .clone()
            .map(|buffer| gpui::surface(buffer).size_full().into_any_element())
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: These tokens came from the default center. On the main thread,
        // detach exactly the output and item attached in open, both still retained.
        unsafe {
            for observer in &self.observers {
                center.removeObserver(observer.as_ref());
            }
            self.player.pause();
            self.item.cancelPendingSeeks();
            self.item.removeOutput(&self.output);
            self.player.replaceCurrentItemWithPlayerItem(None);
        }
    }
}
