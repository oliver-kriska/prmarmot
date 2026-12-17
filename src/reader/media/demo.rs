//! The demo's pictures (`scripts/demo.sh`, and the scenes): one picture,
//! a plain drawing with no words, drawn in code the first time it is asked
//! for and kept with the fetcher. Nothing is ever sent; every other
//! address, a host the reader accepted included, fails as an unreachable
//! picture does (Open on GitHub, never Try again).

use std::io::Cursor;
use std::sync::OnceLock;
use std::time::Duration;

use image::{Rgba, RgbaImage};
use prmarmot_core::reader::media::fetch::client::MediaFetch;
use prmarmot_core::reader::media::fetch::{Fetched, LoadTicket};
use prmarmot_core::reader::media::header::ImageKind;

/// The demo's upload of an offline trail map (`scripts/demo/gh`, #284).
pub const DEMO_MAP: &str =
    "https://github.com/user-attachments/assets/5f3c9a2e-8b1d-4c7a-9e6f-2d4b8a1c3e70";
/// Answers the demo's own picture, drawn in code once.
#[derive(Default)]
pub struct DemoFetch {
    map: OnceLock<Fetched>,
}

impl MediaFetch for DemoFetch {
    fn fetch(&self, ticket: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
        if ticket.url() != DEMO_MAP {
            return Fetched::Failed {
                status: None,
                retry: false,
            };
        }
        self.map.get_or_init(|| png(map())).clone()
    }
}

fn png(picture: RgbaImage) -> Fetched {
    let (width, height) = picture.dimensions();
    let mut out = Cursor::new(Vec::new());
    if picture.write_to(&mut out, image::ImageFormat::Png).is_err() {
        return Fetched::Failed {
            status: None,
            retry: false,
        };
    }
    Fetched::Loaded {
        bytes: out.into_inner(),
        kind: ImageKind::Png,
        width,
        height,
    }
}

fn fill(picture: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, colour: [u8; 3]) {
    let (pw, ph) = picture.dimensions();
    for py in y..(y + h).min(ph) {
        for px in x..(x + w).min(pw) {
            picture.put_pixel(px, py, Rgba([colour[0], colour[1], colour[2], 255]));
        }
    }
}

/// An app's window: a title bar with its three lights.
fn window(width: u32, height: u32, page: [u8; 3]) -> RgbaImage {
    let mut picture = RgbaImage::from_pixel(width, height, Rgba([page[0], page[1], page[2], 255]));
    fill(&mut picture, 0, 0, width, 56, [236, 238, 241]);
    fill(&mut picture, 0, 56, width, 2, [214, 218, 224]);
    for (n, colour) in [[237, 106, 94], [245, 191, 79], [98, 197, 84]]
        .into_iter()
        .enumerate()
    {
        fill(&mut picture, 24 + n as u32 * 30, 20, 16, 16, colour);
    }
    fill(&mut picture, width / 2 - 120, 22, 240, 12, [190, 196, 204]);
    picture
}

/// A trail map: land, a lake, roads and the trail, with the map's panel.
pub(super) fn map() -> RgbaImage {
    let (width, height) = (1600, 1000);
    let mut picture = window(width, height, [222, 236, 214]);
    // A lake.
    for y in 58..height {
        for x in 0..width {
            let (dx, dy) = (x as f32 - 1150., y as f32 - 640.);
            if (dx / 300.).powi(2) + (dy / 190.).powi(2) < 1. {
                picture.put_pixel(x, y, Rgba([170, 205, 232, 255]));
            }
        }
    }
    // Contour bands.
    for y in (120..height).step_by(90) {
        for x in 0..width {
            let wave = ((x as f32 / 140.).sin() * 18.) as i32;
            let py = (y as i32 + wave).clamp(58, height as i32 - 1) as u32;
            picture.put_pixel(x, py, Rgba([196, 216, 186, 255]));
        }
    }
    // Roads.
    fill(&mut picture, 0, 420, width, 14, [250, 250, 250]);
    fill(&mut picture, 520, 58, 14, height - 58, [250, 250, 250]);
    // The trail, dashed.
    for x in 120..1400u32 {
        if (x / 18) % 2 == 0 {
            continue;
        }
        let y = 820. - x as f32 * 0.42 + (x as f32 / 90.).sin() * 40.;
        fill(&mut picture, x, y as u32, 3, 7, [214, 76, 58]);
    }
    // The map's side panel with its saved state.
    fill(&mut picture, 40, 98, 380, 230, [255, 255, 255]);
    fill(&mut picture, 64, 126, 220, 18, [48, 54, 61]);
    fill(&mut picture, 64, 164, 300, 12, [140, 148, 158]);
    fill(&mut picture, 64, 190, 260, 12, [140, 148, 158]);
    fill(&mut picture, 64, 250, 150, 40, [40, 120, 220]);
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_answers_its_own_picture_and_nothing_else() {
        let fetch = DemoFetch::default();
        let time = || Duration::from_secs(1);
        let map = prmarmot_core::reader::media::policy(DEMO_MAP, None)
            .ticket()
            .expect("a load");
        let Fetched::Loaded { bytes, kind, .. } = fetch.fetch(&map, &time) else {
            panic!("the map");
        };
        assert_eq!(kind, ImageKind::Png);
        // Small: the one picture the demo holds.
        assert!(bytes.len() < 64 * 1024, "{}", bytes.len());
        let failed = Fetched::Failed {
            status: None,
            retry: false,
        };
        let other = prmarmot_core::reader::media::policy(
            "https://github.com/user-attachments/assets/00000000-0000-4000-8000-000000000000",
            None,
        )
        .ticket()
        .expect("a load");
        assert_eq!(fetch.fetch(&other, &time), failed);
        // A host the reader accepted fails too: the demo sends nothing.
        let accepted =
            prmarmot_core::reader::media::policy("https://example.invalid/library.png", None)
                .accept()
                .expect("an ask");
        assert_eq!(fetch.fetch(&accepted, &time), failed);
    }
}
