//! Pictures in the Overview's description, fetched through a fetcher that
//! answers with hand-made pictures and records every ticket it is handed:
//! loaded, loading, failed, too large, a host to ask about, a tall picture
//! at its height cap, two in one paragraph, a private upload GitHub will
//! not give, pictures inside a folded section, and the reader's place
//! kept while a picture above it loads.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpui::{px, Bounds, Entity, Pixels};
use prmarmot_core::reader::media::fetch::client::MediaFetch;
use prmarmot_core::reader::media::fetch::{Fetched, LoadTicket, SlotAction, TooLarge, Unsupported};
use prmarmot_core::reader::media::header::ImageKind;
use prmarmot_core::reader::media::video::{Format, Video};
use prmarmot_core::reader::media::{media_ref, MediaRef};

use super::{open, Board, Setup};
use crate::reader::media::MediaCache;

mod comments;
mod elsewhere;
#[cfg(target_os = "macos")]
mod playback;
mod sheet;

/// A user-attachments address for picture `n`.
fn upload(n: u32) -> String {
    format!("https://github.com/user-attachments/assets/{n:08}-5c1e-4b7a-9f2d-3a8e6c1d2b4f")
}

const ASKED: &str = "https://images.example.com/sync-chart.png";
const SVG: &str = "https://raw.githubusercontent.com/demo-labs/atlas/main/docs/flow.svg";

/// A picture of nothing but its address, as a body names it.
fn plain(url: &str) -> MediaRef {
    media_ref(url, String::new(), None, None).expect("an address")
}

/// A picture drawn by hand: a tinted page with a header bar and a few
/// blocks, like a screenshot.
fn picture(width: u32, height: u32, tint: [u8; 3]) -> Fetched {
    let canvas = image::RgbaImage::from_fn(width, height, |x, y| {
        let bar = y < height / 8;
        let block = (x / (width / 6).max(1)) % 2 == 1 && (y / (height / 5).max(1)) % 2 == 1;
        let [r, g, b] = tint;
        if bar {
            image::Rgba([r / 2, g / 2, b / 2, 255])
        } else if block {
            image::Rgba([255 - r / 3, 255 - g / 3, 255 - b / 3, 255])
        } else {
            image::Rgba([r, g, b, 255])
        }
    });
    let mut out = std::io::Cursor::new(Vec::new());
    canvas
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("a PNG");
    Fetched::Loaded {
        bytes: out.into_inner(),
        kind: ImageKind::Png,
        width,
        height,
    }
}

/// Answers by address; holds every fetch while `hold` is set.
#[derive(Default)]
struct Mock {
    answers: Mutex<HashMap<String, Fetched>>,
    seen: Mutex<Vec<(String, Option<String>)>>,
    probes: Mutex<Vec<String>>,
    #[cfg(target_os = "macos")]
    movies: playback::Movies,
    hold: Mutex<bool>,
    hold_only: Option<String>,
    wake: Condvar,
}

impl Mock {
    fn new(answers: Vec<(String, Fetched)>) -> Arc<Self> {
        Arc::new(Mock {
            answers: Mutex::new(answers.into_iter().collect()),
            ..Mock::default()
        })
    }

    fn hold(&self, hold: bool) {
        *self.hold.lock().unwrap() = hold;
        self.wake.notify_all();
    }

    fn answer(&self, url: &str, answer: Fetched) {
        self.answers.lock().unwrap().insert(url.to_owned(), answer);
    }

    /// The tickets handed over, as (address, accepted host), sorted.
    fn seen(&self) -> Vec<(String, Option<String>)> {
        let mut seen = self.seen.lock().unwrap().clone();
        seen.sort();
        seen
    }
}

impl MediaFetch for Mock {
    #[cfg(target_os = "macos")]
    fn download(
        &self,
        ticket: &LoadTicket,
        _: Video,
        _: &dyn Fn() -> Duration,
        output: &mut dyn std::io::Write,
    ) -> Result<(), prmarmot_core::reader::media::fetch::client::DownloadError> {
        self.movies.download(self, ticket, output)
    }

    fn probe(&self, ticket: &LoadTicket, left: &dyn Fn() -> Duration) -> Fetched {
        self.probes.lock().unwrap().push(ticket.url().to_owned());
        self.fetch(ticket, left)
    }

    fn fetch(&self, ticket: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
        self.seen.lock().unwrap().push((
            ticket.url().to_owned(),
            ticket.accepted_host().map(str::to_owned),
        ));
        let held = self.hold.lock().unwrap();
        let _held = self
            .wake
            .wait_timeout_while(held, Duration::from_secs(20), |hold| {
                *hold
                    && self
                        .hold_only
                        .as_deref()
                        .is_none_or(|url| url == ticket.url())
            })
            .unwrap();
        self.answers
            .lock()
            .unwrap()
            .get(ticket.url())
            .cloned()
            .unwrap_or(Fetched::Failed {
                status: Some(404),
                retry: false,
            })
    }
}

/// The board with the overview example's description replaced by `body`,
/// its overview open and its description in.
fn overview(body: &str, theme: &str, mock: &Arc<Mock>, height: f32) -> Board {
    overview_at(body, theme, mock, 1120., height)
}

/// [`overview`] in a window `width` wide.
fn overview_at(body: &str, theme: &str, mock: &Arc<Mock>, width: f32, height: f32) -> Board {
    let mut board = open(Setup {
        theme,
        width,
        height,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    let file = board.home.join("body.md");
    std::fs::write(&file, body).expect("the body");
    std::env::set_var("PRMARMOT_DEMO_BODY_FILE", &file);
    board.select(284);
    board.open_details();
    board.wait_for(284);
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_open_overview(window, cx))
        })
        .expect("overview");
    board.rest(Duration::from_millis(200));
    board
}

impl Board {
    fn media(&mut self) -> Entity<MediaCache> {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_media())
    }

    /// Until nothing is under way (or 10 s).
    pub(super) fn settle_pictures(&mut self) {
        let media = self.media();
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            self.rest(Duration::from_millis(40));
            if !self.cx.update(|cx| media.read(cx).shots_busy()) {
                break;
            }
        }
        self.rest(Duration::from_millis(100));
    }

    fn slot(&mut self, url: &str) -> Bounds<Pixels> {
        let media = self.media();
        self.cx
            .update(|cx| media.read(cx).shots_slot(url))
            .unwrap_or_else(|| panic!("{url} is drawn"))
    }

    pub(super) fn ready(&mut self, url: &str) -> bool {
        let media = self.media();
        self.cx.update(|cx| media.read(cx).shots_ready(url))
    }

    fn scroll_page(&mut self, down: f32) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, _, cx| {
                root.update(cx, |app, cx| app.shots_scroll_overview(down, cx))
            })
            .expect("scroll");
        self.rest(Duration::from_millis(100));
    }

    fn mouse(&mut self, down: bool) {
        self.mouse_at(down, gpui::point(px(560.), px(500.)));
    }

    /// A click in the middle of `bounds`.
    pub(super) fn click(&mut self, bounds: Bounds<Pixels>) {
        let position = bounds.center();
        self.mouse_at(true, position);
        self.mouse_at(false, position);
    }

    /// Whether the picture of `url` has the keyboard.
    fn picture_focused(&mut self, url: &str) -> bool {
        let handle = crate::reader::media::SHOTS_FOCUS
            .with(|map| map.borrow().get(url).cloned())
            .unwrap_or_else(|| panic!("{url} is a tab stop"));
        self.cx
            .update_window(self.any, |_, window, _| handle.is_focused(window))
            .expect("focus")
    }

    fn mouse_at(&mut self, down: bool, position: gpui::Point<Pixels>) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                let event = if down {
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    })
                } else {
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        button: gpui::MouseButton::Left,
                        position,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                    })
                };
                window.dispatch_event(event, cx);
            })
            .expect("mouse");
        self.cx.run_until_parked();
    }
}

fn gallery_body() -> String {
    format!(
        "Screens from the offline run.\n\n\
         ![Library after restart]({})\n\n\
         Before and after the fix:\n\n\
         ![Before]({}) ![After]({})\n\n\
         Two paragraphs, one picture each:\n\n\
         ![Map tile]({})\n\n\
         ![Legend]({})\n\n\
         The whole sync trace, shown at its height:\n\n\
         ![Sync trace]({})\n\n\
         The build that made it:\n\n\
         [![Build log]({})](https://ci.example/run/7)\n\n\
         ![Sync timing chart]({ASKED})\n\n\
         ![Crash on a flaky network]({})\n\n\
         ![Full-resolution capture]({})\n\n\
         ![Private screenshot]({})\n\n\
         ![Flow diagram]({SVG})\n\n\
         <video src=\"{}\" title=\"Offline run\"></video>\n\n\
         ![Screen recording]({})\n\n\
         ![Moved picture]({})\n",
        upload(1),
        upload(2),
        upload(3),
        upload(8),
        upload(9),
        upload(4),
        upload(10),
        upload(5),
        upload(6),
        upload(7),
        upload(12),
        upload(11),
        upload(13),
    )
}

/// The GitHub addresses the gallery asks for by itself.
fn gallery_github() -> Vec<String> {
    [1, 2, 3, 8, 9, 4, 10, 5, 6, 7, 11, 12, 13]
        .into_iter()
        .map(upload)
        .chain([SVG.to_owned()])
        .collect()
}

fn gallery_answers() -> Vec<(String, Fetched)> {
    vec![
        (upload(1), picture(1600, 900, [72, 120, 200])),
        (upload(2), picture(320, 200, [200, 110, 90])),
        (upload(3), picture(320, 200, [90, 170, 110])),
        (upload(4), picture(400, 3000, [150, 110, 190])),
        (upload(8), picture(200, 120, [110, 160, 90])),
        (upload(9), picture(200, 120, [170, 140, 100])),
        (upload(10), picture(900, 500, [70, 70, 80])),
        (ASKED.to_owned(), picture(800, 360, [60, 150, 160])),
        (
            upload(5),
            Fetched::Failed {
                status: Some(503),
                retry: true,
            },
        ),
        (upload(6), Fetched::TooLarge(TooLarge::Bytes)),
        // upload(7): GitHub answers 404 for a private upload without a
        // signed address (the mock's default).
        (SVG.to_owned(), Fetched::Unsupported(Unsupported::Svg)),
        // An image address whose bytes are a video, and a failed video.
        (upload(11), Fetched::Video(CLIP)),
        (
            upload(12),
            Fetched::Failed {
                status: Some(503),
                retry: true,
            },
        ),
        // A GitHub address that redirects to another site.
        (
            upload(13),
            Fetched::AskHost {
                host: "tracker.example".into(),
                url: "https://tracker.example/p.png".into(),
            },
        ),
    ]
}

/// Every state in one description, light and dark: a picture at the
/// column's width, two of one paragraph side by side, two paragraphs of
/// one stacked, a tall one at its 360 pt cap with its words beside it, a
/// linked picture, a host to ask about, a failure to try again, one too
/// large, a private upload and an SVG as words, each words slot 60 pt; a
/// failed video and an image whose bytes are a video, both named
/// as a video; and a GitHub picture that moved to another site, which
/// asks before anything is sent there. Only GitHub's addresses are fetched, each once and
/// with nothing but its address; the asked host only after Load, and then
/// with that host accepted.
#[test]
fn pictures_in_the_description() {
    for theme in ["light", "dark"] {
        let mock = Mock::new(gallery_answers());
        let mut board = overview(&gallery_body(), theme, &mock, 2900.);
        board.settle_pictures();
        let github: Vec<(String, Option<String>)> = gallery_github()
            .into_iter()
            .map(|url| (url, None))
            .collect();
        let mut expected = github.clone();
        expected.sort();
        assert_eq!(mock.seen(), expected, "GitHub's addresses, once each");
        for n in [1, 2, 3, 4, 8, 9, 10] {
            assert!(board.ready(&upload(n)), "picture {n}");
        }
        // Two paragraphs of one picture: one under the other.
        let (tile, legend) = (board.slot(&upload(8)), board.slot(&upload(9)));
        assert!(legend.top() > tile.bottom(), "stacked");
        // Words slots: 60 pt, as the place keeping counts them.
        for url in [upload(5), upload(6), upload(7), SVG.to_owned()] {
            assert_eq!(f32::from(board.slot(&url).size.height), 60., "{url}");
        }
        // The image identified as a movie gets a Play target and a two-line
        // caption on macOS. Without a player it stays a words slot.
        let movie = board.slot(&upload(11));
        if cfg!(target_os = "macos") {
            assert_eq!(movie.size.height, px(112. + 6. + 2. * 18.));
        } else {
            assert_eq!(movie.size.height, px(60.));
        }
        let media = board.media();
        let ended = |board: &mut Board, url: &str, alt: &str| {
            board
                .cx
                .update(|cx| media.read(cx).shots_ended(url, alt))
                .unwrap_or_else(|| panic!("{url} ended"))
        };
        assert_eq!(
            board
                .cx
                .update(|cx| media.read(cx).shots_video(&upload(11))),
            Some(CLIP)
        );
        assert_eq!(*mock.probes.lock().unwrap(), [upload(12)]);
        let moved = ended(&mut board, &upload(13), "Moved picture");
        assert_eq!(
            moved.action,
            SlotAction::Load {
                host: "tracker.example".into()
            }
        );
        let column = board.slot(&upload(1));
        assert_eq!(
            (f32::from(column.size.width), f32::from(column.size.height)),
            (640., 360.)
        );
        let tall = board.slot(&upload(4));
        assert_eq!(f32::from(tall.size.height), 360.);
        let (before, after) = (board.slot(&upload(2)), board.slot(&upload(3)));
        assert_eq!(before.top(), after.top(), "side by side");
        assert!(after.left() > before.right());
        board.shoot(&format!("overview-pictures-{theme}"));

        // Load image from images.example.com: that picture alone, with
        // its host accepted.
        board
            .cx
            .update(|cx| media.update(cx, |m, cx| m.accept(&plain(ASKED), cx)));
        board.settle_pictures();
        assert!(board.ready(ASKED));
        let mut expected = github.clone();
        expected.push((ASKED.to_owned(), Some("images.example.com".to_owned())));
        expected.sort();
        assert_eq!(mock.seen(), expected);

        // Try again on the failure: asked once more, and in.
        mock.answer(&upload(5), picture(600, 300, [180, 150, 70]));
        board
            .cx
            .update(|cx| media.update(cx, |m, cx| m.try_again(&upload(5), cx)));
        board.settle_pictures();
        assert!(board.ready(&upload(5)));
        assert_eq!(mock.seen().len(), expected.len() + 1);
        board.shoot(&format!("overview-pictures-accepted-{theme}"));

        // Closing the Overview lets every picture go.
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_close_overview(window, cx))
            })
            .expect("back");
        board.rest(Duration::from_millis(100));
        assert_eq!(board.cx.update(|cx| media.read(cx).shots_pictures()), 0);
        board.finish();
    }
}

const CLIP: Video = Video {
    format: Format::Mp4,
    seconds: Some(65),
    bytes: Some(2_204_284),
    dimensions: None,
};

#[test]
fn video_uploads_in_reading_order() {
    let body = format!(
        "{}\n\n[Sync after restart]({})\n\n\
        | Before | After |\n| --- | --- |\n| {} | [No connection]({}) |\n\n\
        <video src=\"{}\" title=\"Full recording\"></video>\n\n\
        [Download the trace]({})\n\nSee [the build]({}) for details.\n\n\
        <details><summary>Older builds</summary>\n\n{}\n\n</details>",
        upload(1),
        upload(2),
        upload(3),
        upload(4),
        upload(5),
        upload(6),
        upload(7),
        upload(8)
    );
    for (theme, width) in [("light", 1120.), ("dark", 640.)] {
        let webm = Video {
            format: Format::WebM,
            bytes: Some(191_825),
            seconds: None,
            ..CLIP
        };
        let mov = Video {
            format: Format::Mov,
            bytes: Some(37_984_172),
            seconds: Some(8),
            ..CLIP
        };
        let mock = Mock::new(vec![
            (upload(1), Fetched::Video(CLIP)),
            (upload(2), Fetched::Video(mov)),
            (upload(3), Fetched::Video(webm)),
            (upload(4), Fetched::Video(CLIP)),
            (
                upload(5),
                Fetched::Video(Video {
                    bytes: Some(130_000_000),
                    ..mov
                }),
            ),
            (upload(6), Fetched::Unsupported(Unsupported::Other)),
        ]);
        mock.hold(true);
        let mut board = overview_at(&body, theme, &mock, width, 1160.);
        board.shoot(&format!("overview-videos-loading-{theme}"));
        mock.hold(false);
        board.settle_pictures();
        let mut probes = mock.probes.lock().unwrap().clone();
        probes.sort();
        assert_eq!(probes, (1..=6).map(upload).collect::<Vec<_>>());
        assert_eq!(mock.seen().len(), 6);
        let media = board.media();
        for (n, video) in [(1, CLIP), (2, mov), (3, webm), (4, CLIP)] {
            assert_eq!(
                board.cx.update(|cx| media.read(cx).shots_video(&upload(n))),
                Some(video)
            );
        }
        assert_eq!(board.slot(&upload(3)).top(), board.slot(&upload(4)).top());
        assert!(board.slot(&upload(3)).right() < board.slot(&upload(4)).left());
        assert_eq!(
            board.slot(&upload(3)).size.width,
            board.slot(&upload(4)).size.width
        );
        assert_eq!(board.stats().decoded, 0);
        board.shoot(&format!("overview-videos-{theme}"));
        board.finish();
    }
}

#[test]
fn repeated_upload_links_wait_for_visibility_and_share_one_renewal() {
    let url = upload(22);
    let refused = signed(22, "mp4", PINNED + 300);
    let next = signed(22, "mp4", PINNED + 290);
    let video = |src: &str| rendered_answer(&[format!("<video src=\"{src}\"></video>")]);
    let (bodies, _guard) = Bodies::install(vec![Some(video(&refused)), Some(video(&next))]);
    let mock = Mock::new(vec![
        (refused.clone(), Fetched::Expired),
        (next.clone(), Fetched::Video(CLIP)),
    ]);
    let body = format!("{}{url}\n\n[Replay]({url})", "A line.\n\n".repeat(24));
    let mut board = overview(&body, "light", &mock, 640.);
    board.settle_pictures();
    assert!(mock.seen().is_empty());
    assert_eq!(bodies.asked(), 0);
    let top = f32::from(board.slot(&url).top());
    board.scroll_page(top - 300.);
    board.settle_pictures();
    assert_eq!(*mock.probes.lock().unwrap(), [url.clone(), refused, next]);
    assert_eq!(bodies.asked(), 2);
    let media = board.media();
    assert_eq!(
        board.cx.update(|cx| media.read(cx).shots_video(&url)),
        Some(CLIP)
    );
    board.finish();
}

/// While GitHub has not answered, each picture keeps its place under
/// "Loading image…"; a picture with a size in its `width`/`height` keeps
/// exactly that size.
#[test]
fn pictures_loading() {
    for theme in ["light", "dark"] {
        let mock = Mock::new(vec![
            (upload(1), picture(1600, 900, [72, 120, 200])),
            (upload(2), picture(640, 300, [200, 110, 90])),
        ]);
        mock.hold(true);
        let body = format!(
            "Screens from the offline run.\n\n![Library after restart]({})\n\n\
             <img width=\"320\" height=\"150\" alt=\"Sync status\" src=\"{}\">\n\n\
             The restore runs before the connection check.\n",
            upload(1),
            upload(2)
        );
        let mut board = overview(&body, theme, &mock, 820.);
        board.rest(Duration::from_millis(300));
        assert_eq!(f32::from(board.slot(&upload(1)).size.height), 96.);
        let sized = board.slot(&upload(2));
        assert_eq!(
            (f32::from(sized.size.width), f32::from(sized.size.height)),
            (320., 150.)
        );
        board.shoot(&format!("overview-pictures-loading-{theme}"));
        mock.hold(false);
        board.settle_pictures();
        assert!(board.ready(&upload(1)) && board.ready(&upload(2)));
        assert_eq!(f32::from(board.slot(&upload(2)).size.height), 150.);
        board.finish();
    }
}

/// A picture inside a folded section is not asked for; opening the
/// section asks for it, once.
#[test]
fn pictures_inside_folded_details_wait_for_it_to_open() {
    let mock = Mock::new(vec![(upload(1), picture(1600, 900, [72, 120, 200]))]);
    let body = format!(
        "Steps to reproduce are in the folded section.\n\n\
         <details>\n<summary>Screens</summary>\n\n![Library after restart]({})\n\n</details>\n",
        upload(1)
    );
    let mut board = overview(&body, "light", &mock, 820.);
    board.settle_pictures();
    assert_eq!(mock.seen(), vec![], "folded: nothing asked for");
    board.shoot("overview-pictures-folded");
    let id = format!("overview-md-{}-1", board.id_of(284));
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            crate::reader::markdown::toggle_details(&id, window, cx)
        })
        .expect("open the section");
    board.settle_pictures();
    assert_eq!(mock.seen(), vec![(upload(1), None)]);
    assert!(board.ready(&upload(1)));
    board.shoot("overview-pictures-unfolded");
    board.finish();
}

fn long_body(url: &str) -> String {
    let mut body = format!("![Sync trace]({url})\n\n");
    for n in 1..=40 {
        body.push_str(&format!(
            "Paragraph {n}: the restore runs before the connection check, so a \
             map downloaded offline stays in the library after a restart.\n\n"
        ));
    }
    body
}

/// Read a line below a lone upload and two uploads sharing a table row.
/// The marker is a non-video link, so its own height never changes.
#[test]
fn video_promotions_keep_the_line_below_the_table_once() {
    let body = format!(
        "[Recording]({})\n\n| Before | After |\n| --- | --- |\n| [Old]({}) | [After reconnecting]({}) |\n\nNotes on the recordings.\n\n[Trace]({})\n\n{}",
        upload(1), upload(2), upload(3), upload(4), "Paragraph to read.\n\n".repeat(60)
    );
    for moving in ["still", "drag", "wheel"] {
        let mock = Mock::new((1..=3).map(|n| (upload(n), Fetched::Video(CLIP))).collect());
        mock.hold(true);
        let mut board = overview_at(&body, "light", &mock, 640., 900.);
        assert_eq!(mock.probes.lock().unwrap().len(), 4);
        let marker = upload(4);
        let root = board.root.clone();
        let top = board
            .cx
            .update(|cx| root.read(cx).shots_overview_viewport_top().unwrap());
        let down = f32::from(board.slot(&marker).top()) - top - 35.;
        board.scroll_page(down);
        let before = board.slot(&marker).top();
        assert!(board.slot(&upload(2)).bottom() < px(top));
        let old = board.slot(&upload(2)).size.height;
        if moving == "drag" {
            board.mouse(true);
        } else if moving == "wheel" {
            board
                .cx
                .update_window(board.any, |_, w, cx| {
                    w.dispatch_event(
                        gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                            position: gpui::point(px(300.), px(400.)),
                            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-12.))),
                            ..Default::default()
                        }),
                        cx,
                    );
                })
                .unwrap();
        }
        let offset = board.overview_scroll();
        mock.hold(false);
        board.settle_pictures();
        for n in 1..=3 {
            assert!(
                board.slot(&upload(n)).size.height > old,
                "link {n} promoted"
            );
        }
        if moving == "still" {
            assert!((board.slot(&marker).top() - before).abs() < px(1.));
            let new_top = board
                .cx
                .update(|cx| root.read(cx).shots_overview_viewport_top().unwrap());
            assert!(
                new_top > top && px(new_top) < before,
                "notice above the line"
            );
        } else {
            if moving == "drag" {
                board.mouse(false);
            }
            board.rest(Duration::from_millis(200));
            assert_eq!(
                board.overview_scroll(),
                offset,
                "no catch-up after {moving}"
            );
        }
        board.finish();
    }
}

#[test]
fn a_partly_visible_upload_expands_in_place_and_keeps_focus_on_open() {
    let url = upload(1);
    let body = format!(
        "[Recording]({url})\n\n{}",
        "Paragraph to read.\n\n".repeat(60)
    );
    let mock = Mock::new(vec![(url.clone(), Fetched::Video(CLIP))]);
    mock.hold(true);
    let mut board = overview(&body, "light", &mock, 820.);
    let key = format!("open:{url}");
    let focus = crate::reader::media::SHOTS_FOCUS.with_borrow(|map| map[&key].clone());
    board
        .cx
        .update_window(board.any, |_, w, cx| {
            w.activate_window();
            focus.focus(w, cx);
        })
        .unwrap();
    let root = board.root.clone();
    let top = board
        .cx
        .update(|cx| root.read(cx).shots_overview_viewport_top().unwrap());
    let down = f32::from(board.slot(&url).center().y) - top;
    board.scroll_page(down);
    let before = board.slot(&url);
    assert!(before.top() < px(top) && before.bottom() > px(top));
    assert!(board.picture_focused(&key));
    crate::open::SHOTS_OPENED.with_borrow_mut(Vec::clear);
    board.press("enter");
    mock.hold(false);
    board.settle_pictures();
    let after = board.slot(&url);
    assert!(after.size.height > before.size.height);
    assert_eq!(after.top(), before.top());
    assert!(board.picture_focused(&key));
    assert!(!board.picture_focused(&url));
    board.press("enter");
    assert_eq!(crate::open::SHOTS_OPENED.take(), [url.clone(), url]);
    board.finish();
}

/// A picture above the reader that loads after the reader scrolled past
/// it: the page below it stays where it was (the first visible line does
/// not move), and the page holds still only while the reader is not
/// moving it: with the mouse held down the page is left alone.
#[test]
fn a_picture_loading_above_the_reader_keeps_the_place() {
    for held in [false, true] {
        let url = upload(8);
        let mock = Mock::new(vec![(url.clone(), picture(1600, 900, [72, 120, 200]))]);
        mock.hold(true);
        let mut board = overview(&long_body(&url), "light", &mock, 820.);
        board.rest(Duration::from_millis(300));
        assert_eq!(mock.seen().len(), 1, "asked for while near");
        board.scroll_page(600.);
        let before = board.slot(&url);
        assert_eq!(f32::from(before.size.height), 96.);
        if held {
            board.mouse(true);
        }
        mock.hold(false);
        board.settle_pictures();
        let after = board.slot(&url);
        assert_eq!(f32::from(after.size.height), 360.);
        let moved = f32::from(after.bottom()) - f32::from(before.bottom());
        if held {
            assert!((moved - 264.).abs() < 1., "left alone while held: {moved}");
            board.mouse(false);
        } else {
            assert!(moved.abs() < 1., "the first visible line stays: {moved}");
            board.shoot("overview-pictures-place-kept");
        }
        board.finish();
    }
}

/// This process's resident memory, in MiB.
fn resident_mib() -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .unwrap_or(0.)
        / 1024.
}

/// `count` pictures of 1200 × 900, for the memory measurements.
fn screens(count: u32) -> Vec<(String, Fetched)> {
    (0..count)
        .map(|n| {
            let shade = (n * 7 % 200) as u8;
            (
                upload(100 + n),
                picture(1200, 900, [shade, 120, 200 - shade]),
            )
        })
        .collect()
}

/// A body that draws these of them.
fn screens_body(numbers: std::ops::Range<u32>) -> String {
    numbers
        .map(|n| format!("Screen {n}.\n\n![Screen {n}]({})\n\n", upload(100 + n)))
        .collect()
}

/// The memory measurement (run by hand, `--ignored --nocapture`): 36
/// pictures of 1200 × 900, the page read from top to bottom and back, the Overview
/// closed, then opened and closed 100 times more. Prints resident memory
/// at each point and the cache's counts.
#[test]
#[ignore]
fn picture_memory() {
    const COUNT: u32 = 36;
    let mock = Mock::new(screens(COUNT));
    let board = overview(&screens_body(0..COUNT), "light", &mock, 820.);
    measure_memory("picture memory", board, 40);
}

/// Reads `steps` × 400 px down the page and back, then closes, reopens and
/// closes it 100 times.
fn measure_memory(name: &str, mut board: Board, steps: u32) {
    let baseline = resident_mib();
    board.settle_pictures();
    let mut peak = resident_mib();
    let mut peak_drawn = 0;
    let media = board.media();
    for step in 1..=steps {
        board.scroll_page(step as f32 * 400.);
        board.settle_pictures();
        peak = peak.max(resident_mib());
        peak_drawn = peak_drawn.max(board.cx.update(|cx| media.read(cx).stats().drawn_bytes));
    }
    // And back to the top: what was evicted on the way down is fetched
    // again.
    board.scroll_page(0.);
    board.settle_pictures();
    peak = peak.max(resident_mib());
    let read = board.cx.update(|cx| media.read(cx).stats());
    let root = board.root.clone();
    let close = |board: &mut Board| {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_close_overview(window, cx))
            })
            .expect("back");
        board.rest(Duration::from_millis(50));
    };
    close(&mut board);
    let after_close = resident_mib();
    let root = board.root.clone();
    for _ in 0..100 {
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        board.settle_pictures();
        peak = peak.max(resident_mib());
        close(&mut board);
    }
    let after_cycles = resident_mib();
    let stats = board.cx.update(|cx| media.read(cx).stats());
    println!(
        "{name}: baseline {baseline:.1} MiB, peak {peak:.1} MiB, after close \
         {after_close:.1} MiB, after 100 cycles {after_cycles:.1} MiB; drawn peak {:.1} MiB; \
         read once: fetched {}, decoded {}, refetched {}; in all: fetched {}, decoded {}, \
         refetched {}, peak in-flight decode {:.1} MiB",
        peak_drawn as f64 / 1048576.,
        read.fetches,
        read.decoded,
        read.refetches,
        stats.fetches,
        stats.decoded,
        stats.refetches,
        stats.peak_decode_bytes as f64 / 1048576.,
    );
    assert_eq!(board.cx.update(|cx| media.read(cx).shots_pictures()), 0);
    board.finish();
}

/// A loaded picture is a tab stop with a ring: Tab reaches it, Return
/// opens it; a click opens it too, and a picture inside the author's link
/// opens that link instead.
#[test]
fn a_picture_opens_on_a_click_or_return() {
    let (plain, linked) = (upload(1), upload(2));
    let mock = Mock::new(vec![
        (plain.clone(), picture(800, 400, [72, 120, 200])),
        (linked.clone(), picture(600, 300, [90, 170, 110])),
    ]);
    let body = format!(
        "The map after restart:\n\n![Map]({plain})\n\n\
         The run that made it:\n\n[![Build log]({linked})](https://ci.example/run/7)\n"
    );
    let mut board = overview(&body, "light", &mock, 1200.);
    board.settle_pictures();
    assert!(board.ready(&plain) && board.ready(&linked));
    crate::open::SHOTS_OPENED.with(|opened| opened.borrow_mut().clear());
    let mut presses = 0;
    while !board.picture_focused(&plain) {
        presses += 1;
        assert!(presses < 80, "Tab never reached the picture");
        board.press("tab");
    }
    board.shoot("overview-picture-focused");
    board.press("enter");
    let linked_slot = board.slot(&linked);
    board.click(linked_slot);
    let opened = crate::open::SHOTS_OPENED.with(|opened| opened.borrow().clone());
    assert_eq!(
        opened,
        [plain.clone(), "https://ci.example/run/7".to_owned()]
    );
    board.finish();
}

/// Words in place of a picture take the words-only look once its fetch
/// ends: the reserved size goes, and a slot above the reader that shrinks
/// to words leaves the reader's line where it was.
#[test]
fn a_picture_ending_in_words_above_the_reader_keeps_the_place() {
    let url = upload(8);
    let mock = Mock::new(vec![(
        url.clone(),
        Fetched::Failed {
            status: Some(503),
            retry: true,
        },
    )]);
    mock.hold(true);
    let mut board = overview(&long_body(&url), "light", &mock, 820.);
    board.rest(Duration::from_millis(300));
    board.scroll_page(600.);
    let before = board.slot(&url);
    assert_eq!(f32::from(before.size.height), 96.);
    mock.hold(false);
    board.settle_pictures();
    let after = board.slot(&url);
    assert_eq!(f32::from(after.size.height), 60.);
    let moved = f32::from(after.bottom()) - f32::from(before.bottom());
    assert!(moved.abs() < 1., "the first visible line stays: {moved}");
    board.finish();
}

/// The demo as `scripts/demo.sh` runs it: #284's map is drawn by the demo
/// itself, and Load on its second picture (another site) ends as a picture
/// that cannot load, with Open on GitHub: nothing is ever sent.
#[test]
fn the_demo_draws_its_map_and_sends_nothing() {
    let library = "https://example.invalid/library.png";
    let mut board = open(Setup {
        theme: "light",
        width: 1120.,
        height: 1400.,
        ..Setup::default()
    });
    board.select(284);
    board.open_details();
    board.wait_for(284);
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_open_overview(window, cx))
        })
        .expect("overview");
    board.settle_pictures();
    assert!(board.ready(crate::reader::media::demo::DEMO_MAP));
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.accept(&plain(library), cx)));
    board.settle_pictures();
    let ended = board
        .cx
        .update(|cx| media.read(cx).shots_ended(library, ""));
    assert_eq!(
        ended.map(|slot| slot.action),
        Some(prmarmot_core::reader::media::fetch::SlotAction::OpenOnProvider)
    );
    board.shoot("overview-pictures-demo");
    board.finish();
}

/// In a column narrower than a picture's drawn width, the picture keeps its
/// shape: its height follows its width, with no empty band above or below.
#[test]
fn a_picture_keeps_its_shape_in_a_narrow_column() {
    let url = upload(1);
    let mock = Mock::new(vec![(url.clone(), picture(1600, 900, [72, 120, 200]))]);
    let body = format!("The map after restart:\n\n![Map]({url})\n");
    let mut board = overview_at(&body, "light", &mock, 448., 1000.);
    board.settle_pictures();
    assert!(board.ready(&url));
    let slot = board.slot(&url);
    let (w, h) = (f32::from(slot.size.width), f32::from(slot.size.height));
    assert!(w < 640., "narrower than drawn: {w}");
    assert!((h - w * 900. / 1600.).abs() < 1., "{w} x {h}");
    board.shoot("overview-pictures-narrow");
    board.finish();
}

/// The scenes' pinned moment (`PRMARMOT_DEMO_NOW`, 2026-12-10 12:00 UTC),
/// in seconds since the Unix epoch.
const PINNED: u64 = 1_796_904_000;

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (k, b)| n | u32::from(*b) << (16 - 8 * k));
        for k in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
    }
    out
}

/// A made-up signed address for picture `n`, good until `exp`.
fn signed(n: u32, ext: &str, exp: u64) -> String {
    let uuid = upload(n).rsplit('/').next().unwrap().to_owned();
    let claims = format!(r#"{{"exp":{exp},"nbf":{}}}"#, exp - 300);
    format!(
        "https://private-user-images.githubusercontent.com/7/9-{uuid}.{ext}?jwt={}.{}.made-up",
        base64url(br#"{"alg":"HS256"}"#),
        base64url(claims.as_bytes())
    )
}

/// A hand-written GraphQL answer whose rendered body draws `tags`.
fn rendered_answer(tags: &[String]) -> serde_json::Value {
    serde_json::json!({
        "data": {
            "rateLimit": { "limit": 5000, "cost": 1, "remaining": 4990, "resetAt": "2026-12-10T13:00:00Z" },
            "repository": { "pullRequest": { "bodyHTML": tags.concat() } }
        }
    })
}

fn img(src: &str) -> String {
    format!(
        "<p><img src=\"{}\" alt=\"\"></p>",
        src.replace('&', "&amp;")
    )
}

/// Answers the rendered-body request in turn (the last again), counting
/// the requests and keeping what each asked.
struct Bodies {
    answers: Mutex<Vec<Option<serde_json::Value>>>,
    asked: Mutex<Vec<Asked>>,
}

/// One request: its query and variables.
type Asked = (String, Vec<(String, String)>);

impl Bodies {
    /// Installed for the scene; removed when the guard goes.
    fn install(answers: Vec<Option<serde_json::Value>>) -> (Arc<Bodies>, BodiesGuard) {
        let bodies = Arc::new(Bodies {
            answers: Mutex::new(answers),
            asked: Mutex::new(Vec::new()),
        });
        let serving = bodies.clone();
        crate::reader::media::set_shots_rendered(Some(Arc::new(move |query, vars| {
            let mut asked = serving.asked.lock().unwrap();
            asked.push((
                query.to_owned(),
                vars.iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ));
            let answers = serving.answers.lock().unwrap();
            match answers.get(asked.len() - 1).or(answers.last()).cloned() {
                Some(Some(answer)) => Ok(Some(answer)),
                _ => Err(prmarmot_core::github::GhError::Parse("refused".into())),
            }
        })));
        (bodies, BodiesGuard)
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

struct BodiesGuard;

impl Drop for BodiesGuard {
    fn drop(&mut self) {
        crate::reader::media::set_shots_rendered(None);
    }
}

impl Board {
    fn stats(&mut self) -> crate::reader::media::Stats {
        let media = self.media();
        self.cx.update(|cx| media.read(cx).stats())
    }

    fn ended_slot(&mut self, url: &str, alt: &str) -> prmarmot_core::reader::media::fetch::Slot {
        let media = self.media();
        self.cx
            .update(|cx| media.read(cx).shots_ended(url, alt))
            .unwrap_or_else(|| panic!("{url} ended"))
    }

    fn reopen_overview(&mut self) {
        let root = self.root.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.shots_close_overview(window, cx);
                    app.shots_open_overview(window, cx);
                })
            })
            .expect("reopen");
        self.rest(Duration::from_millis(200));
    }
}

fn private_body() -> String {
    format!(
        "Screens from the private build.\n\n\
         ![Library after restart]({})\n\n\
         ![Map]({})\n\n\
         ![Recording]({})\n\n\
         ![Notes]({})\n",
        upload(21),
        upload(22),
        upload(23),
        upload(24),
    )
}

/// A private repository: each upload's own address answers 404 (the
/// mock's default), the Overview reads its rendered body once, and the
/// pictures load through their signed addresses with nothing but the
/// address. An upload drawn as a video reads as a video; one the rendered
/// body does not draw ends with Open on GitHub. A second visit reads it
/// once more.
#[test]
fn a_private_upload_loads_through_its_signed_address() {
    let fresh = PINNED + 300;
    let (a, b) = (signed(21, "png", fresh), signed(22, "png", fresh));
    let (bodies, _guard) = Bodies::install(vec![Some(rendered_answer(&[
        img(&a),
        img(&b),
        format!("<video src=\"{}\"></video>", signed(23, "mp4", fresh)),
    ]))]);
    let mock = Mock::new(vec![
        (a.clone(), picture(1600, 900, [72, 120, 200])),
        (b.clone(), picture(640, 360, [90, 170, 110])),
        (signed(23, "mp4", fresh), Fetched::Video(CLIP)),
    ]);
    let mut board = overview(&private_body(), "light", &mock, 1600.);
    board.settle_pictures();
    assert!(board.ready(&upload(21)));
    assert!(board.ready(&upload(22)));
    assert_eq!(bodies.asked(), 1, "one request for the visit");
    assert_eq!(board.stats().rendered_asks, 1);
    let (query, vars) = bodies.asked.lock().unwrap()[0].clone();
    assert!(query.contains("pullRequest(number:284){ bodyHTML }"));
    assert_eq!(
        vars,
        vec![
            ("owner".to_string(), "demo-labs".to_string()),
            ("name".to_string(), "atlas".to_string())
        ]
    );
    // Each signed address once, nothing accepted; the video probed; an
    // upload's own address at most once.
    let seen = mock.seen();
    for address in [&a, &b] {
        assert_eq!(seen.iter().filter(|(u, _)| u == address).count(), 1);
    }
    assert!(seen.iter().all(|(_, host)| host.is_none()));
    assert_eq!(*mock.probes.lock().unwrap(), [signed(23, "mp4", fresh)]);
    for n in 21..=24 {
        assert!(seen.iter().filter(|(u, _)| *u == upload(n)).count() <= 1);
    }
    let media = board.media();
    assert_eq!(
        board
            .cx
            .update(|cx| media.read(cx).shots_video(&upload(23))),
        Some(CLIP)
    );
    let notes = board.ended_slot(&upload(24), "Notes");
    assert_eq!(notes.words, "Couldn\u{2019}t load image");
    assert_eq!(notes.action, SlotAction::OpenOnProvider);
    board.shoot("overview-pictures-private");

    // An hour with every picture drawn: frames keep coming, nothing is
    // asked, however long past the addresses' five minutes.
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T13:00:00Z");
    for _ in 0..3 {
        board.scroll_page(200.);
        board.scroll_page(-200.);
    }
    board.settle_pictures();
    assert_eq!(
        bodies.asked(),
        1,
        "nothing asked while every picture is drawn"
    );
    assert!(board.ready(&upload(21)));
    std::env::set_var("PRMARMOT_DEMO_NOW", "2026-12-10T12:00:00Z");

    // Another visit: its own request, once.
    board.reopen_overview();
    board.settle_pictures();
    assert!(board.ready(&upload(21)));
    assert_eq!(bodies.asked(), 2);
    board.finish();
}

/// A signed address at its end is never fetched: the rendered body is read
/// again and the fresh address loads. One refused by its host is read
/// again once.
#[test]
fn an_expired_signed_address_is_asked_for_again() {
    let (old, fresh) = (
        signed(21, "png", PINNED - 10),
        signed(21, "png", PINNED + 300),
    );
    let (bodies, _guard) = Bodies::install(vec![
        Some(rendered_answer(&[img(&old)])),
        Some(rendered_answer(&[img(&fresh)])),
    ]);
    let mock = Mock::new(vec![(fresh.clone(), picture(1600, 900, [150, 110, 190]))]);
    let body = format!("The map after restart:\n\n![Map]({})\n", upload(21));
    let mut board = overview(&body, "light", &mock, 1000.);
    board.settle_pictures();
    assert!(board.ready(&upload(21)));
    assert_eq!(bodies.asked(), 2, "asked again for the expired address");
    let seen = mock.seen();
    assert!(
        !seen.iter().any(|(u, _)| *u == old),
        "the expired address is not fetched"
    );
    assert_eq!(seen.iter().filter(|(u, _)| *u == fresh).count(), 1);
    board.shoot("overview-pictures-private-renewed");
    board.finish();

    // Refused by its host (GitHub's answer for a used-up address): read
    // again once, and the next address loads.
    let (refused, next) = (
        signed(22, "png", PINNED + 300),
        signed(22, "png", PINNED + 290),
    );
    let (bodies, _guard) = Bodies::install(vec![
        Some(rendered_answer(&[img(&refused)])),
        Some(rendered_answer(&[img(&next)])),
    ]);
    let mock = Mock::new(vec![
        (refused.clone(), Fetched::Expired),
        (next.clone(), picture(640, 360, [90, 170, 110])),
    ]);
    let body = format!("The map after restart:\n\n![Map]({})\n", upload(22));
    let mut board = overview(&body, "light", &mock, 1000.);
    board.settle_pictures();
    assert!(board.ready(&upload(22)));
    assert_eq!(bodies.asked(), 2);
    board.finish();
}

/// The rendered body could not be read: the upload says Couldn't load
/// image with Try again, which reads it once more and loads the picture.
#[test]
fn a_failed_rendered_body_offers_try_again() {
    let fresh = signed(21, "png", PINNED + 300);
    let (bodies, _guard) = Bodies::install(vec![None, Some(rendered_answer(&[img(&fresh)]))]);
    let mock = Mock::new(vec![(fresh.clone(), picture(1600, 900, [72, 120, 200]))]);
    let body = format!("The map after restart:\n\n![Map]({})\n", upload(21));
    let mut board = overview(&body, "light", &mock, 1000.);
    board.settle_pictures();
    assert_eq!(bodies.asked(), 1);
    let failed = board.ended_slot(&upload(21), "Map");
    assert_eq!(failed.words, "Couldn\u{2019}t load image");
    assert_eq!(failed.action, SlotAction::TryAgain);
    assert!(!mock.seen().iter().any(|(u, _)| *u == fresh));
    board.shoot("overview-pictures-private-failed");
    // A board refresh asks nothing: the picture still offers Try again.
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.clear_failures(cx)));
    board.settle_pictures();
    assert_eq!(bodies.asked(), 1, "a refresh never asks");
    assert_eq!(
        board.ended_slot(&upload(21), "Map").action,
        SlotAction::TryAgain
    );
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.try_again(&upload(21), cx)));
    board.settle_pictures();
    assert!(board.ready(&upload(21)));
    assert_eq!(bodies.asked(), 2);
    board.finish();
}
