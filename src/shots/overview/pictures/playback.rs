//! Only the headless test platform and a hand-drawn frame source.

use super::{overview_at, upload, Board, Fetched, LoadTicket, Mock, CLIP};
use gpui::{point, px};
use prmarmot_core::reader::media::fetch::client::DownloadError;
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

mod sheet;

#[derive(Default)]
pub(super) struct Movies {
    seen: Mutex<Vec<String>>,
    replies: Mutex<Vec<Result<&'static [u8], DownloadError>>>,
}

impl Movies {
    pub(super) fn download(
        &self,
        mock: &Mock,
        ticket: &LoadTicket,
        output: &mut dyn Write,
    ) -> Result<(), DownloadError> {
        self.seen.lock().unwrap().push(ticket.url().to_string());
        let bytes = self.replies.lock().unwrap().pop().unwrap_or(Ok(b"clip"))?;
        let mut movie = bytes.to_vec();
        movie.resize(CLIP.bytes.unwrap() as usize, 0);
        let (first, last) = movie.split_at(movie.len() / 2);
        output.write_all(first).map_err(|_| DownloadError::Failed)?;
        let _held = mock
            .wake
            .wait_timeout_while(mock.hold.lock().unwrap(), Duration::from_secs(10), |held| {
                *held
            })
            .unwrap();
        output.write_all(last).map_err(|_| DownloadError::Failed)
    }
}

impl Board {
    fn still(&mut self, n: u32, ready: bool) {
        let media = self.media();
        self.cx
            .update_window(self.any, |_, w, cx| {
                media.update(cx, |cache, cx| {
                    cache.shots_still(&upload(n), ready, w);
                    cx.notify();
                });
            })
            .unwrap();
        self.rest(Duration::from_millis(100));
    }

    pub(super) fn play_clip(&mut self, n: u32) {
        let focus = crate::reader::media::SHOTS_FOCUS.with(|map| map.borrow()[&upload(n)].clone());
        self.cx
            .update_window(self.any, |_, w, cx| {
                w.activate_window();
                focus.focus(w, cx);
            })
            .unwrap();
        self.rest(Duration::from_millis(60));
        self.press("enter");
        self.rest(Duration::from_millis(100));
    }

    pub(super) fn player(&mut self) -> (String, usize, usize, bool) {
        let media = self.media();
        self.cx.update(|cx| media.read(cx).shots_player(cx))
    }

    fn copies(&self) -> usize {
        let dir = self.home.join("prmarmot/video-preview");
        ["0", "1"]
            .into_iter()
            .flat_map(|slot| std::fs::read_dir(dir.join(slot)).into_iter().flatten())
            .count()
    }

    fn stopped(&mut self, phase: &str, copies: usize) {
        let before = self.player().1;
        for _ in 0..3 {
            self.cx
                .update_window(self.any, |_, w, cx| w.simulate_next_frame(cx))
                .unwrap();
        }
        let after = self.player();
        assert_eq!(after.0, phase);
        assert_eq!(after.1, before, "no more samples");
        assert!(!after.3, "no pending frame");
        assert_eq!(self.copies(), copies);
        if copies == 0 {
            assert_eq!(after.2, 0);
        }
    }
}

#[test]
fn playback_fits_the_track_before_the_download_finishes() {
    for theme in ["light", "dark"] {
        for (dimensions, width, name) in [
            (Some((1420, 1000)), 511., "landscape"),
            (Some((1920, 1080)), 640., "wide"),
            (Some((1200, 1200)), 360., "square"),
            (Some((900, 1600)), 320., "portrait"),
            (None, 660., "unknown"),
        ] {
            let url = upload(1);
            let clip = super::Video { dimensions, ..CLIP };
            let mock = Mock::new(vec![(url.clone(), Fetched::Video(clip))]);
            let mut board =
                overview_at(&format!("[Offline maps]({url})"), theme, &mock, 960., 1120.);
            board.settle_pictures();
            let area = board.probe("video-play").unwrap();
            if name == "portrait" {
                mock.movies.replies.lock().unwrap().push(Ok(b"tall"));
            }
            mock.hold(true);
            board.play_clip(1);
            let picture = board.probe("video-picture").unwrap();
            assert_eq!(picture.origin, area.origin);
            assert!(
                (picture.size.width - px(width)).abs() <= px(3.),
                "{picture:?}"
            );
            assert!((picture.size.height - px(360.)).abs() <= px(3.));
            mock.hold(false);
            board.rest(Duration::from_millis(100));
            assert_eq!(board.player().0, "Playing");
            assert_eq!(board.probe("video-picture"), Some(picture));
            board.shoot(&format!("overview-fitted-{name}-{theme}"));
            board.press("escape");
            assert_eq!(board.probe("video-play"), Some(area));
            board.finish();
        }
    }
}

#[test]
fn the_first_frame_and_player_share_the_reserved_area() {
    for (theme, width) in [("light", 470.), ("dark", 960.)] {
        let url = upload(1);
        let clip = super::Video {
            dimensions: Some((1600, 1000)),
            ..CLIP
        };
        let mock = Mock::new(vec![(url.clone(), Fetched::Video(clip))]);
        let mut board = overview_at(
            &format!("[Offline maps]({url})"),
            theme,
            &mock,
            width,
            1120.,
        );
        board.settle_pictures();
        board.still(1, false);
        let area = board.probe("video-play").unwrap();
        assert!(area.size.height > px(112.) && area.size.height <= px(360.));
        board.shoot(&format!("overview-still-waiting-{theme}"));
        board.still(1, true);
        assert_eq!(board.stats().drawn_bytes, 480 * 300 * 4);
        assert_eq!(board.probe("video-play"), Some(area));
        assert!(mock.movies.seen.lock().unwrap().is_empty());
        board.stopped("", 0);
        board.shoot(&format!("overview-still-{theme}"));
        board.play_clip(1);
        assert_eq!(board.probe("video-picture"), Some(area));
        board.shoot(&format!("overview-still-playing-{theme}"));
        board.press("escape");
        assert_eq!(board.probe("video-play"), Some(area));
        board.finish();
    }
}

#[test]
fn standalone_play_replaces_the_target_once_and_keeps_the_caption_in_place() {
    for (theme, width) in [("light", 470.), ("dark", 960.)] {
        let url = upload(1);
        let mock = Mock::new(vec![(url.clone(), Fetched::Video(CLIP))]);
        let body = format!("[Resuming the route after losing the connection]({url})");
        let mut board = overview_at(&body, theme, &mock, width, 1120.);
        board
            .cx
            .update_window(board.any, |_, w, _| w.activate_window())
            .unwrap();
        board.settle_pictures();
        let stage = board.probe("video-play").unwrap();
        assert!((px(110.)..=px(112.)).contains(&stage.size.height));
        assert!(stage.size.width <= px(660.));
        assert!(mock.movies.seen.lock().unwrap().is_empty());
        board.stopped("", 0);
        board.shoot(&format!("overview-play-block-{theme}"));

        // The edge of the stage, well outside the circle, is Play too.
        mock.hold(true);
        let edge = point(stage.left() + px(12.), stage.center().y);
        board.mouse_at(true, edge);
        board.mouse_at(false, edge);
        board.rest(Duration::from_millis(100));
        board.stopped("Downloading", 1);
        assert!(board.probe("video-play").is_none());
        let picture = board.probe("video-picture").unwrap();
        assert_eq!(picture.top(), stage.top());
        let pending = board.slot(&url);
        board.shoot(&format!("overview-inline-downloading-{theme}"));
        mock.hold(false);
        board.rest(Duration::from_millis(100));
        assert_eq!(board.player().0, "Playing");
        assert_eq!(board.probe("video-picture"), Some(picture));
        assert_eq!(board.slot(&url), pending);
        board.shoot(&format!("overview-inline-playing-{theme}"));
        board.press("escape");
        assert_eq!(board.probe("video-play"), Some(stage));
        assert!(board.picture_focused(&url));
        board.press("tab");
        assert!(board.picture_focused(&format!("open:{url}")));
        board.press("shift-tab");
        board.press("space");
        board.rest(Duration::from_millis(100));
        assert_eq!(board.player().0, "Playing");
        board.press("escape");
        board.stopped("", 0);
        board.finish();
    }
}

#[test]
fn the_selected_cell_plays_below_the_table_and_stops_on_escape() {
    let body = format!(
        "| Before | After |\n| --- | --- |\n| {} | [No connection]({}) |\n\n{}",
        upload(1),
        upload(2),
        "Notes.\n\n".repeat(32)
    );
    for (theme, width) in [("light", 1120.), ("dark", 640.)] {
        let mock = Mock::new(vec![
            (upload(1), Fetched::Video(CLIP)),
            (upload(2), Fetched::Video(CLIP)),
        ]);
        let mut board = overview_at(&body, theme, &mock, width, 1120.);
        board.settle_pictures();
        assert!(mock.movies.seen.lock().unwrap().is_empty());
        let cell = board.probe("video-play").unwrap();
        assert!((px(94.)..=px(96.)).contains(&cell.size.height));
        board.shoot(&format!("overview-play-table-{theme}"));
        board.stopped("", 0);
        mock.hold(true);
        board.play_clip(2);
        board.stopped("Downloading", 1);
        let picture = board.probe("video-picture").unwrap();
        assert!(picture.top() > board.slot(&upload(2)).bottom());
        assert!(picture.size.width > cell.size.width);
        board.shoot(&format!("overview-player-downloading-{theme}"));
        if theme == "light" {
            board.play_clip(2); // the selected cell is now Close player
        } else {
            board.press("space"); // Cancel
        }
        mock.hold(false);
        board.rest(Duration::from_millis(100));
        board.stopped("", 0);
        assert!(board.picture_focused(&upload(2)));

        mock.hold(true);
        board.play_clip(2);
        board.press("tab");
        mock.hold(false);
        board.rest(Duration::from_millis(100));
        board.stopped("Ready", 1);
        board.shoot(&format!("overview-player-ready-{theme}"));
        board.press("escape");
        board.stopped("", 0);

        board.play_clip(2);
        assert_eq!(board.player().0, "Playing");
        assert_eq!(board.player().2, 1);
        board.shoot(&format!("overview-player-playing-{theme}"));
        let before = board.player().1;
        for _ in 0..5 {
            board
                .cx
                .update_window(board.any, |_, w, cx| w.simulate_next_frame(cx))
                .unwrap();
        }
        assert_eq!(board.player().1, before + 5);
        board.press("shift-tab"); // scrubber
        board.press("shift-tab"); // picture
        board.press("space");
        board.stopped("Paused", 1);
        board.shoot(&format!("overview-player-paused-{theme}"));
        board.press("tab");
        for _ in 0..11 {
            board.press("right");
        }
        board.stopped("Ended", 1);
        board.shoot(&format!("overview-player-ended-{theme}"));
        board.press("tab");
        board.press("enter");
        assert_eq!(board.player().0, "Playing");
        board.scroll_page(1300.);
        board.stopped("Paused", 1);
        board.scroll_page(-1300.);
        board.stopped("Paused", 1);
        board.press("escape");
        board.stopped("", 0);
        assert!(board.picture_focused(&upload(2)));
        assert_eq!(*mock.movies.seen.lock().unwrap(), vec![upload(2); 3]);
        board.finish();
    }
}

#[test]
fn escape_closes_the_player_before_overview_find() {
    let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
    let mut board = overview_at(
        &format!("Compare the recording.\n\n{}", upload(1)),
        "light",
        &mock,
        900.,
        1100.,
    );
    board.settle_pictures();
    let requests = mock.seen();
    board.edit_find();
    board.type_query("recording");
    assert_eq!(mock.seen(), requests);
    assert!(mock.movies.seen.lock().unwrap().is_empty());
    board.play_clip(1);
    assert!(board.probe("video-picture").is_some());
    board.press("escape");
    board.stopped("", 0);
    assert!(board
        .cx
        .update(|cx| board.root.read(cx).shots_overview_find(cx))
        .is_some());
    board.press("escape");
    assert!(board
        .cx
        .update(|cx| board.root.read(cx).shots_overview_find(cx))
        .is_none());
    assert!(board.drawn_overview().is_some());
    board.finish();
}

#[test]
fn retry_mute_close_and_quit_release_the_player() {
    let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
    let mut board = overview_at(&upload(1), "light", &mock, 900., 1100.);
    board.settle_pictures();
    mock.movies.replies.lock().unwrap().push(Ok(b"wait"));
    board.play_clip(1);
    board.stopped("Preparing", 1);
    board.shoot("overview-player-preparing");
    board.press("escape");
    board.rest(Duration::from_millis(240));
    board.stopped("", 0);
    mock.movies
        .replies
        .lock()
        .unwrap()
        .push(Err(DownloadError::Failed));
    board.play_clip(1);
    board.stopped("Failed", 0);
    let failed = board.slot(&upload(1));
    board.press("enter"); // Try again
    board.rest(Duration::from_millis(100));
    assert_eq!(board.player().0, "Playing");
    assert_eq!(board.slot(&upload(1)), failed);
    let media = board.media();
    assert!(board.cx.update(|cx| media.read(cx).shots_muted(cx)));
    board.press("tab");
    board.press("space"); // Unmute
    assert!(!board.cx.update(|cx| media.read(cx).shots_muted(cx)));
    board.press("tab");
    board.press("enter"); // Close
    board.stopped("", 0);
    assert!(board.picture_focused(&upload(1)));
    board.play_clip(1);
    assert!(board.cx.update(|cx| media.read(cx).shots_muted(cx)));
    assert_eq!(board.copies(), 1);
    board.cx.update(gpui::App::shutdown);
    let (phase, _, live, pending) = board.player();
    assert!(phase.is_empty() && !pending);
    assert_eq!(live, 0);
    assert_eq!(board.copies(), 0);
    board.finish();
}

#[test]
fn the_player_releases_the_copy_on_failures_replacement_and_reader_entry() {
    let mock = Mock::new(vec![
        (upload(1), Fetched::Video(CLIP)),
        (upload(2), Fetched::Video(CLIP)),
    ]);
    let body = format!("[Offline]({})\n\n{}", upload(1), upload(2));
    let mut board = overview_at(&body, "light", &mock, 900., 1100.);
    board.settle_pictures();
    *mock.movies.replies.lock().unwrap() = vec![
        Ok(b"live"),
        Ok(b"bad"),
        Err(DownloadError::TooLarge),
        Err(DownloadError::Failed),
    ];
    for phase in ["Failed", "Large", "Unsupported"] {
        board.play_clip(1);
        board.stopped(phase, 0);
        board.shoot(&format!("overview-player-{}", phase.to_lowercase()));
        board.press("escape");
    }
    board.play_clip(1);
    assert_eq!(board.player().0, "Playing");
    board.shoot("overview-player-unknown-duration");
    board.play_clip(2);
    assert_eq!(board.player().2, 1);
    assert_eq!(board.copies(), 1);
    let fixture = crate::shots::fixture_variant(
        concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/demo/reader/atlas-128").as_ref(),
        "description",
        |pull| {
            pull["number"] = 284.into();
            pull["html_url"] = "https://github.com/demo-labs/atlas/pull/284".into();
        },
        None,
    );
    std::env::set_var("PRMARMOT_DEMO_READER", &fixture);
    board
        .cx
        .update_window(board.any, |_, w, cx| {
            board.root.update(cx, |app, cx| app.open_reader(w, cx))
        })
        .unwrap();
    board.cx.run_until_parked();
    assert!(board
        .cx
        .update(|cx| board.root.read(cx).shots_reader().is_some()));
    board.stopped("", 0);
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn one_renewal_for_a_private_clip_and_no_restart_after_folding() {
    use super::{rendered_answer, signed, Bodies, PINNED};
    let first = signed(8, "mp4", PINNED + 300);
    let second = signed(8, "mp4", PINNED + 290);
    let answer = |url: &str| Some(rendered_answer(&[format!("<video src=\"{url}\"></video>")]));
    let (bodies, _guard) = Bodies::install(vec![answer(&first), answer(&second)]);
    let mock = Mock::new(vec![(first.clone(), Fetched::Video(CLIP))]);
    mock.movies
        .replies
        .lock()
        .unwrap()
        .push(Err(DownloadError::Expired));
    let body = format!(
        "Steps.\n\n<details>\n<summary>Clips</summary>\n\n{}\n\n</details>",
        upload(8)
    );
    let mut board = overview_at(&body, "light", &mock, 900., 1100.);
    let id = format!("overview-md-{}-1", board.id_of(284));
    let fold = |board: &mut Board| {
        board
            .cx
            .update_window(board.any, |_, w, cx| {
                crate::reader::markdown::toggle_details(&id, w, cx)
            })
            .unwrap();
        board.settle_pictures();
    };
    fold(&mut board);
    assert_eq!(bodies.asked(), 1);
    assert!(mock.movies.seen.lock().unwrap().is_empty());
    board.play_clip(8);
    board.settle_pictures();
    assert_eq!(bodies.asked(), 2);
    assert_eq!(*mock.movies.seen.lock().unwrap(), [first, second]);
    assert_eq!(board.player().0, "Playing");
    fold(&mut board);
    board.stopped("Paused", 1);
    fold(&mut board);
    board.stopped("Paused", 1);
    board
        .cx
        .update_window(board.any, |_, w, cx| {
            board
                .root
                .update(cx, |app, cx| app.shots_close_overview(w, cx))
        })
        .unwrap();
    board.stopped("", 0);
    board.finish();
}
