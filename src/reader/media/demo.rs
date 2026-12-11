//! The demo's pictures (`scripts/demo.sh`, and the scenes): drawn in code
//! the first time they are asked for and answered from memory. Nothing is
//! ever sent; an address the demo does not know fails as GitHub's would.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Mutex;
use std::time::Duration;

use image::{Rgba, RgbaImage};
use prmarmot_core::reader::media::fetch::client::MediaFetch;
use prmarmot_core::reader::media::fetch::{Fetched, LoadTicket};
use prmarmot_core::reader::media::header::ImageKind;

/// The demo's upload of an offline trail map (`scripts/demo/gh`, #284).
pub const DEMO_MAP: &str =
    "https://github.com/user-attachments/assets/5f3c9a2e-8b1d-4c7a-9e6f-2d4b8a1c3e70";
/// The demo's one picture from another site: it asks first, and once
/// Load is pressed the demo answers it too.
pub const DEMO_LIBRARY: &str = "https://example.invalid/library.png";

/// Answers the demo's own addresses with pictures drawn in code.
#[derive(Default)]
pub struct DemoFetch {
    drawn: Mutex<HashMap<&'static str, Fetched>>,
}

impl MediaFetch for DemoFetch {
    fn fetch(&self, ticket: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
        let Some((url, draw)) = [
            (DEMO_MAP, map as fn() -> RgbaImage),
            (DEMO_LIBRARY, library),
        ]
        .into_iter()
        .find(|(url, _)| *url == ticket.url()) else {
            return Fetched::Failed {
                status: Some(404),
                retry: false,
            };
        };
        let mut drawn = self.drawn.lock().unwrap_or_else(|e| e.into_inner());
        drawn.entry(url).or_insert_with(|| png(draw())).clone()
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
fn map() -> RgbaImage {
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

/// The map library: a sidebar and a list of saved maps with thumbnails.
fn library() -> RgbaImage {
    let (width, height) = (1200, 900);
    let mut picture = window(width, height, [255, 255, 255]);
    fill(&mut picture, 0, 58, 260, height - 58, [245, 246, 248]);
    for n in 0..6 {
        let y = 90 + n * 44;
        let ink = if n == 1 {
            [40, 120, 220]
        } else {
            [120, 128, 138]
        };
        fill(&mut picture, 28, y, 18, 18, ink);
        fill(&mut picture, 58, y + 3, 140 - n * 9, 12, ink);
    }
    fill(&mut picture, 300, 90, 280, 22, [48, 54, 61]);
    let tints = [
        [200, 224, 190],
        [176, 210, 232],
        [226, 214, 184],
        [206, 220, 200],
        [190, 206, 226],
    ];
    for (n, tint) in tints.into_iter().enumerate() {
        let y = 140 + n as u32 * 140;
        fill(&mut picture, 300, y, 860, 1, [228, 231, 235]);
        fill(&mut picture, 300, y + 20, 160, 100, tint);
        fill(
            &mut picture,
            488,
            y + 34,
            300 - n as u32 * 20,
            16,
            [48, 54, 61],
        );
        fill(&mut picture, 488, y + 66, 220, 12, [140, 148, 158]);
        fill(&mut picture, 1040, y + 56, 100, 28, [232, 240, 252]);
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_answers_its_own_pictures_and_nothing_else() {
        let fetch = DemoFetch::default();
        let ticket = |url: &str| {
            prmarmot_core::reader::media::policy(url, None)
                .ticket()
                .expect("a load")
        };
        let time = || Duration::from_secs(1);
        let accepted = prmarmot_core::reader::media::policy(DEMO_LIBRARY, None)
            .accept()
            .expect("an ask");
        for ticket in [ticket(DEMO_MAP), accepted] {
            let url = ticket.url().to_owned();
            match fetch.fetch(&ticket, &time) {
                Fetched::Loaded { kind, .. } => assert_eq!(kind, ImageKind::Png),
                other => panic!("{url}: {other:?}"),
            }
        }
        assert_eq!(
            fetch.fetch(
                &ticket("https://github.com/user-attachments/assets/00000000-0000-4000-8000-000000000000"),
                &time
            ),
            Fetched::Failed {
                status: Some(404),
                retry: false
            }
        );
    }
}
