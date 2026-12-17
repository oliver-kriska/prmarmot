//! A first frame, never a player. The only URL AVFoundation sees is local
//! to this delegate. Only the checked range reader knows the real address.

use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::{Cancel, Format, Job, Outcome};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained, DispatchTime};
use image::RgbaImage;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, Message};
use objc2_av_foundation::{
    AVAssetImageGenerator, AVAssetImageGeneratorResult, AVAssetReferenceRestrictions,
    AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest,
    AVMediaTypeVideo, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage};
use objc2_core_media::{
    kCMTimeZero, CMTime, CMVideoFormatDescription, CMVideoFormatDescriptionGetDimensions,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSNumber, NSObjectProtocol, NSString, NSValue, NSURL,
};

struct Source {
    queue: DispatchRetained<DispatchQueue>,
    job: Mutex<Option<Job>>,
    size: u64,
    format: Format,
    cancel: Cancel,
    deadline: Instant,
}

impl Source {
    fn remaining(&self) -> Duration {
        if self.cancel.stopped() {
            Duration::ZERO
        } else {
            self.deadline.saturating_duration_since(Instant::now())
        }
    }
}

const URL: &str = "prmarmot-frame://local/movie";

define_class!(
    // SAFETY: NSObject has no subclassing requirements. Ivars are thread-safe.
    #[unsafe(super = NSObject)]
    #[name = "PRMarmotFrameLoader"]
    #[ivars = Arc<Source>]
    struct Loader;

    // SAFETY: NSObject supplies the protocol methods.
    unsafe impl NSObjectProtocol for Loader {}

    // SAFETY: This selector matches the delegate protocol. Retain the request
    // until finished or cancelled, always on the assigned serial queue.
    unsafe impl AVAssetResourceLoaderDelegate for Loader {
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn load(&self, _: &AVAssetResourceLoader, request: &AVAssetResourceLoadingRequest) -> bool {
            let source = self.ivars();
            // SAFETY: AVFoundation supplies a live loading request for this call.
            unsafe {
                if request.request().URL().and_then(|u| u.absoluteString()).as_deref() != Some(&NSString::from_str(URL)) {
                    return false.into();
                }
                if let Some(info) = request.contentInformationRequest() {
                    let kind = if source.format == Format::Mov { "com.apple.quicktime-movie" } else { "public.mpeg-4" };
                    info.setContentType(Some(&NSString::from_str(kind)));
                    info.setContentLength(source.size as i64);
                    info.setByteRangeAccessSupported(true);
                }
                Pending(request.retain()).serve(source.clone());
            }
            true
        }
    }
);

struct Pending(Retained<AVAssetResourceLoadingRequest>);
// SAFETY: Only moved to the same serial delegate queue, which can change
// threads. No request is concurrently accessed by two delegate callbacks.
unsafe impl Send for Pending {}

impl Pending {
    fn serve(self, source: Arc<Source>) {
        // SAFETY: This request is retained and used only on its delegate queue.
        unsafe {
            let request = &self.0;
            if request.isCancelled() || request.isFinished() {
                return;
            }
            let result = self.piece(&source);
            if request.isCancelled() {
                return;
            }
            match result {
                Some(true) => request.finishLoading(),
                Some(false) => {
                    // Give AVFoundation a chance to cancel speculative reads
                    // after receiving the index or the first compressed sample.
                    let queue = source.queue.clone();
                    let delay = DispatchTime::NOW.time(30_000_000);
                    let _ = queue.after(delay, move || self.serve(source));
                }
                None => {
                    let error = NSError::errorWithDomain_code_userInfo(
                        &NSString::from_str("PRMarmotFrame"),
                        1,
                        None,
                    );
                    request.finishLoadingWithError(Some(&error));
                }
            }
        }
    }

    fn piece(&self, source: &Source) -> Option<bool> {
        if source.remaining().is_zero() {
            return None;
        }
        // SAFETY: The retained request owns its data request. NSData copies
        // the borrowed slice before we release the buffer lock.
        unsafe {
            let Some(data) = self.0.dataRequest() else {
                return Some(true);
            };
            let offset = u64::try_from(data.currentOffset()).ok()?;
            let end = if data.requestsAllDataToEndOfResource() {
                source.size
            } else {
                let start = u64::try_from(data.requestedOffset()).ok()?;
                start
                    .checked_add(u64::try_from(data.requestedLength()).ok()?)?
                    .min(source.size)
            };
            let left = end.checked_sub(offset)? as usize;
            if left == 0 {
                return Some(true);
            }
            let mut cache = source.job.lock().ok()?;
            let bytes = cache.as_mut()?.data.read(offset, &|| source.remaining())?;
            let n = left.min(bytes.len());
            let chunk = NSData::with_bytes(&bytes[..n]);
            drop(cache);
            if source.remaining().is_zero() {
                return None;
            }
            if !self.0.isCancelled() {
                data.respondWithData(&chunk);
            }
            Some(n == left)
        }
    }
}

pub(super) fn frame(job: Job, deadline: Instant, target: (u32, u32)) -> Option<Outcome> {
    let source = Arc::new(Source {
        size: job.data.size(),
        format: job.format,
        cancel: job.cancel.clone(),
        job: Mutex::new(Some(job)),
        deadline,
        queue: DispatchQueue::new("dev.oliverkriska.prmarmot.frame", None),
    });
    let image = if source.remaining().is_zero() {
        None
    } else {
        autoreleasepool(|_| generate(&source, target))
    };
    source.cancel.stop();
    if let Some(image) = image {
        return Some(Outcome::Ready(image));
    }
    // Take the ranges away from late delegate callbacks before giving the
    // next decoder its own cancellation handle. Only scrolling can resume.
    let mut job = source.job.lock().ok()?.take()?;
    job.remaining = deadline.checked_duration_since(Instant::now())?;
    job.cancel = job.data.resume()?;
    Some(Outcome::Paused(Box::new(job)))
}

// Synchronous metadata and the array-based generation API support macOS 12.
#[allow(deprecated)]
fn generate(source: &Arc<Source>, target: (u32, u32)) -> Option<RgbaImage> {
    let url = NSURL::URLWithString(&NSString::from_str(URL))?;
    let delegate = Loader::alloc().set_ivars(source.clone());
    // SAFETY: NSObject init, a private URL with external references forbidden,
    // and a strong local reference to the otherwise weak serial delegate.
    unsafe {
        let delegate: Retained<Loader> = msg_send![super(delegate), init];
        let restrictions =
            NSNumber::numberWithUnsignedInteger(AVAssetReferenceRestrictions::ForbidAll.bits());
        let options = NSDictionary::<NSString, AnyObject>::from_slices(
            &[AVURLAssetReferenceRestrictionsKey],
            &[&restrictions],
        );
        let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
        asset.resourceLoader().setDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&source.queue),
        );
        let tracks = asset.tracksWithMediaType(AVMediaTypeVideo?);
        if tracks.count() != 1 {
            return None;
        }
        let track = tracks.objectAtIndex(0);
        let formats = track.formatDescriptions();
        if formats.count() == 0 {
            return None;
        }
        for i in 0..formats.count() {
            // AVAssetTrack guarantees CMFormatDescription objects. Check the
            // encoded dimensions, not a possibly smaller presentation size.
            let format = formats.objectAtIndex(i);
            let desc = &*Retained::as_ptr(&format).cast::<CMVideoFormatDescription>();
            let size = CMVideoFormatDescriptionGetDimensions(desc);
            let (w, h) = (size.width, size.height);
            if !(1..=3840).contains(&w) || !(1..=3840).contains(&h) || w * h > 8_300_000 {
                return None;
            }
        }
        if source.remaining().is_zero() {
            return None;
        }
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setMaximumSize(CGSize::new(target.0.into(), target.1.into()));
        generator.setAppliesPreferredTrackTransform(true);
        generator.setRequestedTimeToleranceBefore(kCMTimeZero);
        generator.setRequestedTimeToleranceAfter(kCMTimeZero);
        let (tx, rx) = mpsc::sync_channel(1);
        // The generator copies this block. Only owned bytes leave the callback.
        let block = RcBlock::new(
            move |_: CMTime,
                  image: *mut CGImage,
                  _: CMTime,
                  result: AVAssetImageGeneratorResult,
                  _: *mut NSError| {
                let frame = if result == AVAssetImageGeneratorResult::Succeeded {
                    image.as_ref().and_then(|image| pixels(image, target))
                } else {
                    None
                };
                let _ = tx.try_send(frame);
            },
        );
        let times = NSArray::from_retained_slice(&[NSValue::new(kCMTimeZero)]);
        generator.generateCGImagesAsynchronouslyForTimes_completionHandler(
            &times,
            RcBlock::as_ptr(&block),
        );
        while !source.remaining().is_zero() {
            match rx.recv_timeout(source.remaining().min(Duration::from_millis(25))) {
                Ok(image) if !source.remaining().is_zero() => return image,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        source.cancel.stop();
        generator.cancelAllCGImageGeneration();
        asset.cancelLoading();
        None
    }
}

fn pixels(image: &CGImage, target: (u32, u32)) -> Option<RgbaImage> {
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    if !(1..=target.0 as usize).contains(&w) || !(1..=target.1 as usize).contains(&h) {
        return None;
    }
    let rgb = CGColorSpace::new_device_rgb()?;
    let mut bytes = RgbaImage::new(w as u32, h as u32);
    // SAFETY: 8-bit premultiplied-first, 32-bit little endian (BGRA).
    // The context is dropped before moving or reading the backing allocation.
    let context = unsafe {
        CGBitmapContextCreate(
            bytes.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            Some(&rgb),
            0x2002,
        )
    }?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)),
        Some(image),
    );
    drop(context);
    Some(bytes)
}
