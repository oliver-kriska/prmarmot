//! The same fake player over a live diff. No native player or network.

use super::super::{open, overview, rendered_answer, sheet::show, signed, Bodies, Setup, PINNED};
use super::*;
use gpui::{point, px, size, AppContext};

fn clip_page(sheet: bool, body: String, mock: &std::sync::Arc<Mock>) -> Board {
    if !sheet {
        return overview_at(&body, "light", mock, 900., 820.);
    }
    let mut board = open(Setup {
        width: 900.,
        height: 820.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    board.read_atlas();
    show(&mut board, body);
    board
}

#[test]
fn the_sheet_fits_the_clip_inside_its_narrow_column() {
    for theme in ["light", "dark"] {
        let clip = super::super::Video {
            dimensions: Some((1920, 1080)),
            ..CLIP
        };
        let mock = Mock::new(vec![(upload(1), Fetched::Video(clip))]);
        let mut board = open(Setup {
            theme,
            width: 470.,
            height: 770.,
            fetcher: Some(mock.clone()),
            ..Setup::default()
        });
        board.read_atlas();
        show(&mut board, format!("[Offline maps]({})", upload(1)));
        board.settle_pictures();
        let area = board.probe("video-play").unwrap();
        board.play_clip(1);
        let picture = board.probe("video-picture").unwrap();
        assert_eq!(picture.size.width, area.size.width);
        assert!(
            (picture.size.height - picture.size.width * (9. / 16.)).abs() < px(3.),
            "{picture:?}"
        );
        board.shoot(&format!("reader-description-fitted-narrow-{theme}"));
        board.finish();
    }
}

fn scroll_by(board: &mut Board, down: gpui::Pixels) {
    if board.has_sheet() {
        let scroll = crate::app::chrome::SHOTS_SHEET_SCROLL.with_borrow(|s| s.clone().unwrap());
        scroll.set_offset(scroll.offset() - point(px(0.), down));
        board
            .cx
            .update_window(board.any, |_, w, _| w.refresh())
            .unwrap();
        board.rest(Duration::from_millis(100));
    } else {
        let offset = board.overview_scroll();
        board.scroll_page(offset + f32::from(down));
    }
}

#[test]
fn closing_an_offscreen_player_keeps_the_line_being_read() {
    for (sheet, table) in [(false, false), (true, false), (false, true), (true, true)] {
        let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
        let marker = upload(2);
        let clip = format!("[Clip]({})", upload(1));
        let clip = if table {
            format!("| Preview |\n| --- |\n| {clip} |")
        } else {
            clip
        };
        let body = format!(
            "{clip}\n\n{}[Trace]({marker})\n\n{}",
            "A route.\n\n".repeat(12),
            "More notes.\n\n".repeat(60),
        );
        let mut board = clip_page(sheet, body, &mock);
        board.settle_pictures();
        board.play_clip(1);
        assert_eq!(board.player().0, "Playing");
        let down = board.slot(&marker).top() - px(270.);
        scroll_by(&mut board, down);
        board.settle_pictures();
        board.stopped("Paused", 1);
        let before = board.slot(&marker).top();
        assert!((before - px(270.)).abs() < px(1.));
        board.press("escape");
        board.stopped("", 0);
        assert_eq!(board.slot(&marker).top(), before, "sheet: {sheet}");
        assert!(!board.picture_focused(&upload(1)));
        board.finish();
    }
}

#[test]
fn close_reverses_only_the_reveal_even_after_retry_and_picture_growth() {
    for sheet in [false, true] {
        let first = upload(2);
        let clip = upload(1);
        let mut mock = Mock::new(vec![
            (clip.clone(), Fetched::Video(CLIP)),
            (
                first.clone(),
                super::super::picture(600, 320, [72, 120, 200]),
            ),
        ]);
        std::sync::Arc::get_mut(&mut mock).unwrap().hold_only = Some(first.clone());
        mock.hold(true);
        let body = format!(
            "![Map]({first})\n\n{}[Clip]({clip})\n\n{}",
            "A route.\n\n".repeat(24),
            "More notes.\n\n".repeat(60),
        );
        let mut board = clip_page(sheet, body, &mock);
        let down = board.slot(&clip).top() - px(520.);
        scroll_by(&mut board, down);
        let origin = board.slot(&clip).top();
        assert!(board.slot(&first).bottom() < px(0.));
        let old = board.slot(&first).size.height;
        mock.movies
            .replies
            .lock()
            .unwrap()
            .push(Err(DownloadError::Failed));
        board.play_clip(1);
        board.stopped("Failed", 0);
        let revealed = board.slot(&clip).top();
        assert!(revealed < origin);
        board.press("enter");
        mock.hold(false);
        board.settle_pictures();
        assert!(board.slot(&first).size.height > old);
        assert_eq!(board.player().0, "Playing");
        assert_eq!(board.slot(&clip).top(), revealed);
        board.press("escape");
        assert_eq!(board.slot(&clip).top(), origin);
        assert!(board.picture_focused(&clip));
        board.play_clip(1);
        assert_eq!(board.slot(&clip).top(), revealed);
        let close = board.probe("video-close").unwrap();
        board.click(close);
        assert_eq!(board.slot(&clip).top(), origin);
        board.finish();
    }
}

#[test]
fn narrow_sheet_only_offers_play_for_the_supported_cell() {
    use super::super::{Format, Video};
    let mock = Mock::new(vec![
        (
            upload(1),
            Fetched::Video(Video {
                format: Format::WebM,
                ..CLIP
            }),
        ),
        (
            upload(2),
            Fetched::Video(Video {
                seconds: None,
                ..CLIP
            }),
        ),
    ]);
    let mut board = open(Setup {
        theme: "dark",
        width: 470.,
        height: 900.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    board.read_atlas();
    show(
        &mut board,
        format!(
            "| Before | After |\n| --- | --- |\n| {} | [No connection]({}) |",
            upload(1),
            upload(2)
        ),
    );
    board.settle_pictures();
    let left = board.slot(&upload(1));
    let right = board.slot(&upload(2));
    assert!(left.right() < right.left() && right.right() <= px(470.));
    assert!(left.size.height < right.size.height);
    let play = board.probe("video-play").unwrap();
    assert!(play.left() >= right.left() && play.right() <= right.right());
    assert!(mock.movies.seen.lock().unwrap().is_empty());
    board.shoot("reader-description-play-table-narrow");
    board.still(2, true);
    assert_eq!(board.probe("video-play"), Some(play));
    board.shoot("reader-description-still-table-narrow");
    board.finish();
}

#[test]
fn the_sheet_keeps_play_available_with_or_without_a_frame() {
    for ready in [false, true] {
        let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
        let mut board = clip_page(true, format!("[Route]({})", upload(1)), &mock);
        board.settle_pictures();
        board.still(1, ready);
        board.stopped("", 0);
        board.shoot(if ready {
            "reader-description-still"
        } else {
            "reader-description-still-failed"
        });
        board.play_clip(1);
        assert_eq!(board.player().0, "Playing");
        board.press("escape");
        board.press("escape");
        assert_eq!(board.stats().drawn_bytes, 0);
        board.finish();
    }
}

#[test]
fn player_keys_and_visibility_belong_to_the_sheet() {
    let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
    let mut board = open(Setup {
        width: 900.,
        height: 560.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    let reader = board.read_atlas();
    let line = board.cx.update(|cx| reader.read(cx).shots_top_line(cx));
    show(
        &mut board,
        format!(
            "{}[Offline maps]({})\n\n{}",
            "Check the map.\n\n".repeat(6),
            upload(1),
            "Check the route.\n\n".repeat(40)
        ),
    );
    board.settle_pictures();
    assert!(mock.movies.seen.lock().unwrap().is_empty());
    let scroll = crate::app::chrome::SHOTS_SHEET_SCROLL.with_borrow(|s| s.clone().unwrap());
    board.shoot("reader-description-play-short");
    mock.movies.replies.lock().unwrap().push(Ok(b"tall"));
    board.play_clip(1);
    assert_eq!(board.player().0, "Playing");
    let media = board.media();
    assert!(board.cx.update(|cx| media.read(cx).shots_muted(cx)));
    board.shoot("reader-description-playing-short");
    let frame = board.probe("portrait-frame").unwrap();
    let controls = board.probe("video-action").unwrap();
    assert!(frame.size.height > frame.size.width && frame.size.width > px(0.));
    assert!(frame.top() >= scroll.bounds().top() && frame.bottom() < controls.top());
    assert!(controls.bottom() <= scroll.bounds().bottom());
    let before = scroll.offset();
    board.press("space");
    board.stopped("Paused", 1);
    for key in ["down", "pagedown", "up", "pageup", "end", "home"] {
        board.press(key);
        assert_eq!(scroll.offset(), before, "{key}");
    }
    board.press("shift-tab");
    board.press("right");
    board.press("left");
    board.press("tab");
    board.press("enter");
    assert_eq!(board.player().0, "Playing");
    assert_eq!(scroll.offset(), before);
    for y in [px(-900.), before.y] {
        scroll.set_offset(point(px(0.), y));
        board
            .cx
            .update_window(board.any, |_, w, _| w.refresh())
            .unwrap();
        board.rest(Duration::from_millis(80));
        board.stopped("Paused", 1);
    }
    board.press("enter");
    assert_eq!(board.player().0, "Playing");
    let other = board
        .cx
        .open_window(size(px(100.), px(100.)), |_, cx| cx.new(|_| gpui::Empty))
        .unwrap();
    for window in [other.into(), board.any] {
        board
            .cx
            .update_window(window, |_, w, _| w.activate_window())
            .unwrap();
        board.rest(Duration::from_millis(80));
        board.stopped("Paused", 1);
    }
    board.press("escape");
    assert!(board.has_sheet() && board.picture_focused(&upload(1)));
    // Scrolling away and back was deliberate. Keep that position.
    assert_eq!(scroll.offset(), before);
    board.press("pagedown");
    assert_eq!(scroll.offset(), before);
    board.press("escape");
    assert!(!board.has_sheet());
    board
        .cx
        .update_window(board.any, |_, w, cx| {
            assert_eq!(reader.read(cx).shots_focus(w, cx), "code");
            assert_eq!(reader.read(cx).shots_top_line(cx), line);
        })
        .unwrap();
    board.finish();
}

#[test]
fn closing_the_sheet_stops_playback_and_cancels_partial_copies() {
    for pending in [false, true] {
        for exit in [
            "player", "escape", "i", "done", "outside", "back", "replace", "account", "window",
            "quit",
        ] {
            let mock = Mock::new(vec![(upload(1), Fetched::Video(CLIP))]);
            let mut board = open(Setup {
                fetcher: Some(mock.clone()),
                ..Setup::default()
            });
            let reader = board.read_atlas();
            show(&mut board, upload(1));
            board.settle_pictures();
            mock.hold(pending);
            board.play_clip(1);
            assert_eq!(
                board.player().0,
                if pending { "Downloading" } else { "Playing" },
                "{exit}"
            );
            assert_eq!(board.copies(), 1);
            let mut fixture = None;
            match exit {
                "player" => {
                    let key = if pending {
                        "video-action"
                    } else {
                        "video-close"
                    };
                    let button = board.probe(key).unwrap();
                    board.click(button);
                }
                "escape" | "i" => board.press(exit),
                "done" => {
                    let done = board.probe("description-done").unwrap();
                    board.click(done);
                }
                "outside" => board.click(gpui::Bounds::new(
                    point(px(28.), px(200.)),
                    size(px(4.), px(4.)),
                )),
                "back" => board.cx.update(|cx| {
                    reader.update(cx, |_, cx| cx.emit(crate::reader::ReaderEvent::Back))
                }),
                "replace" => {
                    fixture = Some(crate::shots::overview::peek::read_selected_atlas(
                        &mut board,
                    ))
                }
                "account" => board.cx.update(|cx| {
                    board.state.update(cx, |state, cx| {
                        assert!(state.reading.take().is_some());
                        cx.notify();
                    })
                }),
                "window" => board
                    .cx
                    .update_window(board.any, |_, w, _| w.remove_window())
                    .unwrap(),
                "quit" => board.cx.update(gpui::App::shutdown),
                _ => unreachable!(),
            }
            board.cx.run_until_parked();
            assert_eq!(board.copies(), 0, "{exit} (pending: {pending})");
            let samples = board.player().1;
            mock.hold(false);
            board.rest(Duration::from_millis(100));
            assert_eq!(board.player(), (String::new(), samples, 0, false), "{exit}");
            if !matches!(exit, "window" | "quit") {
                let still_open = matches!(exit, "escape" | "player");
                assert_eq!(board.has_sheet(), still_open, "{exit}");
                if still_open {
                    assert!(board.picture_focused(&upload(1)));
                    board.press("i");
                }
            }
            board.finish();
            if let Some(path) = fixture {
                std::fs::remove_dir_all(path).unwrap();
            }
        }
    }
}

#[test]
fn private_clip_uses_the_diff_pr_and_never_restarts_the_overview() {
    let address = signed(2, "mp4", PINNED + 300);
    let (bodies, _guard) = Bodies::install(vec![Some(rendered_answer(&[format!(
        "<video src=\"{address}\"></video>"
    )]))]);
    let mock = Mock::new(vec![
        (upload(1), Fetched::Video(CLIP)),
        (address.clone(), Fetched::Video(CLIP)),
    ]);
    let mut board = overview(&upload(1), "dark", &mock, 980.);
    board.settle_pictures();
    board.play_clip(1);
    assert_eq!(board.player().0, "Playing");
    let position = board.overview_scroll();
    let fixture = crate::shots::overview::peek::read_selected_atlas(&mut board);
    board.stopped("", 0);
    board.open_atlas();
    show(&mut board, upload(2));
    board.settle_pictures();
    assert_eq!(bodies.asked(), 1);
    assert!(bodies.asked.lock().unwrap()[0]
        .0
        .contains("pullRequest(number:128)"));
    board.shoot("reader-description-play-dark");
    board.play_clip(2);
    assert_eq!(board.player().0, "Playing");
    assert_eq!(board.copies(), 1);
    board.shoot("reader-description-playing-dark");
    assert_unsigned(&board.home, &address);
    board.press("i");
    board.press("escape");
    board.settle_pictures();
    board.stopped("", 0);
    assert_eq!(board.overview_scroll(), position);
    assert_unsigned(&board.home, &address);
    assert_eq!(*mock.movies.seen.lock().unwrap(), [upload(1), address]);
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

fn assert_unsigned(dir: &std::path::Path, address: &str) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            assert_unsigned(&entry.path(), address);
        } else if kind.is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(address));
        }
    }
}
