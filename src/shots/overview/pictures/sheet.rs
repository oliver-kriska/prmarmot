//! Pictures in the Description sheet above a live diff.

use super::*;
use prmarmot_core::reader::description::Description;

fn show(board: &mut Board, body: String) {
    board.hold_descriptions();
    board.press("i");
    assert!(board.has_sheet() && board.holding());
    board.answer_held(Ok(Description::new(body, false, None)));
}

#[test]
fn the_sheet_draws_pictures_and_reuses_them_until_leaving_the_diff() {
    let (url, clip) = (upload(31), upload(32));
    let mock = Mock::new(vec![
        (url.clone(), picture(360, 720, [72, 120, 200])),
        (clip.clone(), Fetched::Video(CLIP)),
        (ASKED.to_owned(), picture(320, 100, [110, 180, 70])),
    ]);
    let mut board = open(Setup {
        theme: "dark",
        width: 1120.,
        height: 870.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    let reader = board.read_atlas();
    let place = board.cx.update(|cx| reader.read(cx).shots_top_line(cx));
    assert!(place.is_some());
    mock.hold(true);
    show(&mut board, format!("## Offline maps\n\n![Library after restart]({url})\n\n{clip}\n\n![Sync chart]({ASKED})"));
    board.shoot("reader-description-pictures-loading");
    mock.hold(false);
    board.settle_pictures();
    assert!(board.ready(&url));
    assert_eq!(board.slot(&url).size.height, px(360.));
    crate::reader::media::SHOTS_FOCUS.with_borrow(|map| {
        assert!(map.contains_key(&url), "picture drawn on arrival");
        assert!(map.contains_key(&format!("open:{clip}")));
        assert!(!map.contains_key(&clip), "no Play button in the sheet");
    });
    assert_eq!(mock.seen().len(), 2, "no external fetch");
    board.shoot("reader-description-pictures-dark");
    crate::open::SHOTS_OPENED.with_borrow_mut(Vec::clear);
    board.press("enter");
    assert!(board.has_sheet());
    assert!(crate::open::SHOTS_OPENED.with_borrow(Vec::is_empty));
    for _ in 0..10 {
        if board.picture_focused(&url) {
            break;
        }
        board.press("tab");
    }
    assert!(board.picture_focused(&url));
    board.press("enter");
    board.press("space");
    assert_eq!(
        crate::open::SHOTS_OPENED.with_borrow(Clone::clone),
        [url.clone(), url.clone()]
    );
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.accept(ASKED, cx)));
    board.settle_pictures();
    assert!(board.ready(ASKED));
    board.press("i");
    assert!(!board.has_sheet());
    assert!(!board.ready(ASKED));
    board.press("i");
    board.settle_pictures();
    assert!(board.ready(&url));
    assert_eq!(
        mock.seen()
            .iter()
            .filter(|(u, _)| u == &url || u == ASKED)
            .count(),
        2
    );
    assert_eq!(board.stats().rendered_asks, 0);
    board.press("escape");
    assert_eq!(
        board.cx.update(|cx| reader.read(cx).shots_top_line(cx)),
        place
    );
    assert!(board.conversation_requests().is_empty());
    board.press("escape");
    assert_eq!(board.stats().drawn_bytes, 0);
    board.finish();
}

#[test]
fn the_sheet_uses_its_own_pr_and_restores_the_overview() {
    let (shared, private) = (upload(41), upload(42));
    let address = signed(42, "png", PINNED + 300);
    let (bodies, _guard) = Bodies::install(vec![Some(rendered_answer(&[img(&address)]))]);
    let mock = Mock::new(vec![
        (shared.clone(), picture(400, 150, [72, 120, 200])),
        (ASKED.into(), picture(180, 110, [110, 180, 70])),
        (address, picture(680, 330, [85, 168, 123])),
    ]);
    let mut board = overview(
        &format!("![Map]({shared})\n\n![Chart]({ASKED})"),
        "light",
        &mock,
        820.,
    );
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.accept(ASKED, cx)));
    board.settle_pictures();
    assert!(board.ready(&shared) && board.ready(ASKED));
    let bytes = board.stats().drawn_bytes;
    let fixture = super::super::peek::read_selected_atlas(&mut board);
    board.press("i");
    board.settle_pictures();
    assert!(board.ready(&shared) && !board.ready(ASKED));
    assert_eq!(
        mock.seen().len(),
        2,
        "the same PR reuses its GitHub picture"
    );
    board.press("escape");
    board.open_atlas();
    show(
        &mut board,
        format!("## Route preview\n\n![Trail after restart]({private})\n\n![Chart]({ASKED})"),
    );
    board.settle_pictures();
    assert!(board.ready(&private) && !board.ready(ASKED));
    assert_eq!(bodies.asked(), 1);
    assert!(bodies.asked.lock().unwrap()[0]
        .0
        .contains("pullRequest(number:128)"));
    board.shoot("reader-description-pictures-light");
    board.press("escape");
    board.press("i");
    board.settle_pictures();
    assert!(board.ready(&private));
    assert_eq!(bodies.asked(), 1);
    board.press("escape");
    board.press("escape");
    board.settle_pictures();
    assert!(board.ready(&shared) && board.ready(ASKED));
    assert!(!board.ready(&private));
    assert_eq!(board.stats().drawn_bytes, bytes);
    assert_eq!(mock.seen().len(), 4);
    board.finish();
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn the_sheet_loads_near_its_own_viewport_and_keeps_the_visible_line() {
    let (first, marker, last) = (upload(51), upload(52), upload(53));
    let mock = Mock::new(vec![
        (first.clone(), picture(600, 320, [72, 120, 200])),
        (marker.clone(), picture(320, 120, [110, 180, 70])),
        (last.clone(), picture(240, 110, [85, 168, 123])),
    ]);
    let mut board = open(Setup {
        height: 560.,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    board.read_atlas();
    mock.hold(true);
    show(
        &mut board,
        format!(
            "![Library]({first})\n\n{}![Route]({marker})\n\n{}![End]({last})",
            "A route.\n\n".repeat(9),
            "More notes.\n\n".repeat(70)
        ),
    );
    board.press("pagedown");
    let top = board.slot(&marker).top();
    assert!(board.slot(&first).bottom() < px(0.));
    assert!(top > px(0.) && top < px(450.));
    mock.hold(false);
    board.settle_pictures();
    assert!(board.ready(&first) && board.ready(&marker));
    assert_eq!(board.slot(&marker).top(), top);
    assert_eq!(mock.seen(), [(first, None), (marker, None)]);
    board.press("end");
    board.settle_pictures();
    assert!(board.ready(&last));
    board.finish();
}
