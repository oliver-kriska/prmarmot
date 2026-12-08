//! Asking the allocator to give a closed reader's memory back to the system.
//!
//! An experiment, off unless a measurement build asks for it with
//! `PRMARMOT_PERF_AFTER_READER=relief|frames`. Measured on 2026-12-08 on
//! three fixtures (12k, 15k and 20k admitted lines): macOS released 0 bytes
//! and the settled footprint after Back did not move (228/207/208 MB without,
//! 224/210/210 MB with relief, 231/207/208 MB after 121 drawn frames first).
//! What stays after Back is live: about 91 MB of window surfaces and the
//! framework's retained layout, not free heap pages.

use std::time::Duration;

use gpui::{Context, Window};

/// What happens after a reader closes. Measurement builds can choose with
/// `PRMARMOT_PERF_AFTER_READER=none|relief|frames`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(feature = "perf"), allow(dead_code))]
pub enum AfterReader {
    Nothing,
    /// Return freed heap pages to the system.
    Relief,
    /// Draw enough board frames for the framework to drop the reader's
    /// list layers (it drops a layer 120 frames after its last use), then
    /// return freed pages. Measurement only.
    FramesThenRelief,
}

pub fn after_reader() -> AfterReader {
    #[cfg(feature = "perf")]
    if let Some(choice) = std::env::var_os("PRMARMOT_PERF_AFTER_READER") {
        return match choice.to_str() {
            Some("none") => AfterReader::Nothing,
            Some("frames") => AfterReader::FramesThenRelief,
            Some("relief") => AfterReader::Relief,
            _ => AfterReader::Nothing,
        };
    }
    AfterReader::Nothing
}

/// How long after Back to wait, so the views and their state have dropped.
const SETTLE: Duration = Duration::from_secs(1);
const LAYER_FRAMES: u32 = 121;

/// Schedules the release chosen by [`after_reader`] for the window `V`
/// draws in.
pub fn release_after_reader<V: 'static>(window: &mut Window, cx: &mut Context<V>) {
    let choice = after_reader();
    if choice == AfterReader::Nothing {
        return;
    }
    cx.spawn_in(window, async move |_, cx| {
        cx.background_executor().timer(SETTLE).await;
        let _ = cx.update(|window, _| match choice {
            AfterReader::FramesThenRelief => draw_then_relieve(window, LAYER_FRAMES),
            _ => relieve_now(),
        });
    })
    .detach();
}

fn draw_then_relieve(window: &mut Window, left: u32) {
    if left == 0 {
        relieve_now();
        return;
    }
    window.on_next_frame(move |window, _| draw_then_relieve(window, left - 1));
    window.refresh();
}

fn relieve_now() {
    let started = std::time::Instant::now();
    let released = relieve();
    #[cfg(feature = "perf")]
    {
        crate::perf::mark("relief", started.elapsed());
        eprintln!("prmarmot perf: relief released {released} bytes");
    }
    let _ = (started, released);
}

/// Hands the allocator's free pages back to the system; the bytes it
/// released where the platform says.
fn relieve() -> usize {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone; a goal of 0 means as much as
        // possible. The call only returns free pages and touches no live
        // allocation.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: glibc's malloc_trim only returns free memory at the top of
        // the heap and in free chunks to the system.
        unsafe { malloc_trim(0) };
        0
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
    {
        0
    }
}
