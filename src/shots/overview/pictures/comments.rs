//! Pictures in the Overview's comments and review summaries: drawn as the
//! description's are, a folded one asked for only when it is opened, the
//! reader's place kept, one bound for the whole page, and a private
//! repository's uploads read for all comments in one request.

use super::*;

/// The Overview of #284 with `body` as its description and these comments'
/// bodies by entry id, its conversation in.
fn talk(body: &str, comments: &[(&str, String)], mock: &Arc<Mock>, height: f32) -> Board {
    let mut board = open(Setup {
        theme: "light",
        width: 1120.,
        height,
        fetcher: Some(mock.clone()),
        ..Setup::default()
    });
    let bodies: HashMap<_, _> = comments.iter().cloned().collect();
    for (var, name, text) in [
        ("PRMARMOT_DEMO_BODY_FILE", "body.md", body.to_owned()),
        (
            "PRMARMOT_DEMO_CONVERSATION_FILE",
            "comments.json",
            serde_json::to_string(&bodies).expect("JSON"),
        ),
    ] {
        let file = board.home.join(name);
        std::fs::write(&file, text).expect("a body");
        std::env::set_var(var, &file);
    }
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
    let lines = board.conversation_settled();
    assert!(lines.iter().any(|l| l.starts_with("card: ")), "{lines:?}");
    board.rest(Duration::from_millis(200));
    board
}

/// An answer to the comments' request: what each entry's body draws.
fn comments_answer(entries: &[(&str, String)]) -> serde_json::Value {
    let nodes: Vec<_> = entries
        .iter()
        .map(|(id, html)| serde_json::json!({"__typename": "IssueComment", "id": id, "bodyHTML": html}))
        .collect();
    serde_json::json!({"data": {"nodes": nodes}})
}

impl Board {
    fn slots(&mut self, url: &str) -> Vec<Bounds<Pixels>> {
        let media = self.media();
        self.cx.update(|cx| media.read(cx).shots_slots(url))
    }

    fn unfold(&mut self, id: &str) {
        let root = self.root.clone();
        self.cx
            .update(|cx| root.update(cx, |app, cx| app.shots_unfold(id, false, cx)));
        self.rest(Duration::from_millis(100));
    }
}

/// A comment's picture, the description's again in a comment (fetched
/// once), a review summary's, one on another site that asks first, and one
/// in a folded post that nothing is asked for until it is opened.
#[test]
fn comments_and_review_summaries_draw_their_pictures() {
    let mock = Mock::new(vec![
        (upload(1), picture(1600, 900, [72, 120, 200])),
        (upload(2), picture(640, 360, [90, 170, 110])),
        (upload(3), picture(800, 300, [150, 110, 190])),
        (upload(4), picture(320, 200, [200, 110, 90])),
        (ASKED.to_owned(), picture(800, 360, [60, 150, 160])),
    ]);
    let mut board = talk(
        &format!("The map after a restart:\n\n![Map]({})\n", upload(1)),
        &[
            (
                "IC_284_2",
                format!(
                    "Here the map stays empty:\n\n![Empty map]({})\n\nand yours was:\n\n![Map]({})",
                    upload(2),
                    upload(1)
                ),
            ),
            (
                "IC_284_3",
                format!("Offline fixture passed.\n\n![Run]({})", upload(4)),
            ),
            (
                "IC_284_5",
                format!("The timing:\n\n![Sync timing chart]({ASKED})"),
            ),
            (
                "PRR_284_2",
                format!("Cover this too:\n\n![Interrupted]({})", upload(3)),
            ),
        ],
        &mock,
        2400.,
    );
    board.settle_pictures();
    for n in [1, 2, 3] {
        assert!(board.ready(&upload(n)), "{n}");
    }
    assert_eq!(board.slots(&upload(1)).len(), 2);
    let mut expected: Vec<_> = [1, 2, 3].map(|n| (upload(n), None)).to_vec();
    assert_eq!(mock.seen(), expected, "each once, the rest not asked for");
    board.shoot("overview-comment-pictures");

    board.unfold("IC_284_3");
    board.settle_pictures();
    assert!(board.ready(&upload(4)), "asked for once it is open");
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.accept(&plain(ASKED), cx)));
    board.settle_pictures();
    assert!(board.ready(ASKED));
    expected.push((upload(4), None));
    expected.push((ASKED.to_owned(), Some("images.example.com".to_owned())));
    expected.sort();
    assert_eq!(mock.seen(), expected);
    assert_eq!(board.stats().rendered_asks, 0, "a public repository");
    board.finish();
}

/// One picture drawn in the description and in a comment, both above the
/// reader: when it arrives, both grow and the reader's line stays.
#[test]
fn a_picture_arriving_in_two_places_above_the_reader_keeps_the_place() {
    let url = upload(8);
    let mock = Mock::new(vec![(url.clone(), picture(1600, 900, [72, 120, 200]))]);
    mock.hold(true);
    let image = format!("![Sync trace]({url})");
    let long = long_body(&url).replacen(&format!("{image}\n\n"), "", 1);
    let mut board = talk(
        &image,
        &[("IC_284_2", image.clone()), ("IC_284_5", long)],
        &mock,
        820.,
    );
    assert_eq!(mock.seen().len(), 1, "asked for once while near");
    let reach = f32::from(board.slots(&url)[1].bottom());
    board.scroll_page(reach + 100.);
    let before = board.slots(&url);
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|s| f32::from(s.size.height) == 96.));
    assert!(f32::from(before[1].bottom()) < 0., "{before:?}");
    mock.hold(false);
    board.settle_pictures();
    let after = board.slots(&url);
    // The card is narrower than the description, so the picture is too.
    let heights: Vec<f32> = after.iter().map(|s| f32::from(s.size.height)).collect();
    assert!(
        heights[0] == 360. && heights[1] > 340. && heights[1] < 360.,
        "{heights:?}"
    );
    let moved = f32::from(after[1].bottom()) - f32::from(before[1].bottom());
    assert!(moved.abs() < 1., "the first visible line stays: {moved}");
    board.shoot("overview-comment-pictures-place-kept");
    board.finish();
}

/// The bound is the page's, not each body's: the first 80 pictures down the
/// page are drawn, the rest keep their words. An earlier page that comes in
/// above takes none of them.
#[test]
fn one_bound_holds_for_the_whole_page() {
    let mock = Mock::new(Vec::new());
    mock.hold(true);
    let gallery = |from: u32, count: u32| -> String {
        (from..from + count)
            .map(|n| format!("![Screen {n}]({})\n\n", upload(n)))
            .collect()
    };
    let mut board = talk(
        &gallery(100, 30),
        &[
            ("IC_284_2", gallery(200, 40)),
            ("PRR_284_2", gallery(300, 30)),
            ("IC_284_1", gallery(400, 2)),
        ],
        &mock,
        820.,
    );
    let drawn = |board: &mut Board| -> Vec<u32> {
        (100..500)
            .filter(|n| !board.slots(&upload(*n)).is_empty())
            .collect()
    };
    let first: Vec<u32> = (100..130).chain(200..240).chain(300..310).collect();
    assert_eq!(
        first.len(),
        prmarmot_core::reader::media::MAX_MEDIA_PER_PAGE
    );
    assert_eq!(drawn(&mut board), first);

    let button = board.probe("conversation-earlier").expect("Load earlier");
    board.scroll_page(f32::from(button.top()) - 400.);
    let button = board.probe("conversation-earlier").expect("Load earlier");
    board.click(button);
    let start = std::time::Instant::now();
    while !board
        .conversation()
        .iter()
        .any(|line| line.contains("Dec 9, 16:02"))
    {
        assert!(start.elapsed() < Duration::from_secs(20), "earlier page");
        board.rest(Duration::from_millis(20));
    }
    assert_eq!(drawn(&mut board), first, "nothing drawn turns into words");
    mock.hold(false);
    board.finish();
}

/// A private repository: the comments' uploads answer 404 at their own
/// addresses, and one request reads every comment that holds one. An
/// upload its rendered body does not draw ends in words.
#[test]
fn private_uploads_in_comments_are_read_in_one_request() {
    let fresh = PINNED + 300;
    let (a, b) = (signed(22, "png", fresh), signed(23, "png", fresh));
    let (bodies, _guard) = Bodies::install(vec![Some(comments_answer(&[
        ("IC_284_2", img(&a)),
        ("IC_284_5", img(&b)),
        ("PRR_284_2", "<p>Cover this too.</p>".to_owned()),
    ]))]);
    let mock = Mock::new(vec![
        (a.clone(), picture(640, 360, [90, 170, 110])),
        (b.clone(), picture(800, 300, [72, 120, 200])),
    ]);
    let mut board = talk(
        "Restores the trail cache after a restart.",
        &[
            (
                "IC_284_2",
                format!("Mine is empty:\n\n![Map]({})", upload(22)),
            ),
            ("IC_284_5", format!("Now:\n\n![Map]({})", upload(23))),
            (
                "PRR_284_2",
                format!("Cover this:\n\n![Notes]({})", upload(24)),
            ),
        ],
        &mock,
        1800.,
    );
    board.settle_pictures();
    assert!(board.ready(&upload(22)) && board.ready(&upload(23)));
    assert_eq!(bodies.asked(), 1, "one request for all three");
    let (query, vars) = bodies.asked.lock().unwrap()[0].clone();
    for id in ["IC_284_2", "IC_284_5", "PRR_284_2"] {
        assert!(query.contains(&format!("\"{id}\"")), "{query}");
    }
    assert!(
        !query.contains("pullRequest(") && vars.is_empty(),
        "{query}"
    );
    let seen = mock.seen();
    assert!(seen.iter().all(|(_, host)| host.is_none()));
    assert_eq!(seen.len(), 5, "three refused, two signed: {}", seen.len());
    let notes = board.ended_slot(&upload(24), "Notes");
    assert_eq!(notes.words, "Couldn\u{2019}t load image");
    assert_eq!(notes.action, SlotAction::OpenOnProvider);
    board.shoot("overview-comment-pictures-private");
    board.finish();
}

/// When that request fails, each upload says so with Try again; nothing is
/// asked again by itself, and Try again on one reads them all.
#[test]
fn a_failed_read_of_the_comments_offers_try_again() {
    let fresh = PINNED + 300;
    let (a, b) = (signed(22, "png", fresh), signed(23, "png", fresh));
    let (bodies, _guard) = Bodies::install(vec![
        None,
        Some(comments_answer(&[
            ("IC_284_2", img(&a)),
            ("IC_284_5", img(&b)),
        ])),
    ]);
    let mock = Mock::new(vec![
        (a.clone(), picture(640, 360, [90, 170, 110])),
        (b.clone(), picture(800, 300, [72, 120, 200])),
    ]);
    let mut board = talk(
        "Restores the trail cache after a restart.",
        &[
            (
                "IC_284_2",
                format!("Mine is empty:\n\n![Map]({})", upload(22)),
            ),
            ("IC_284_5", format!("Now:\n\n![Map]({})", upload(23))),
        ],
        &mock,
        1400.,
    );
    board.settle_pictures();
    assert_eq!(bodies.asked(), 1);
    for n in [22, 23] {
        let failed = board.ended_slot(&upload(n), "Map");
        assert_eq!(failed.words, "Couldn\u{2019}t load image");
        assert_eq!(failed.action, SlotAction::TryAgain);
    }
    board.shoot("overview-comment-pictures-failed");
    let media = board.media();
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.clear_failures(cx)));
    board.settle_pictures();
    assert_eq!(bodies.asked(), 1, "a refresh never asks");
    board
        .cx
        .update(|cx| media.update(cx, |m, cx| m.try_again(&upload(23), cx)));
    board.settle_pictures();
    assert!(board.ready(&upload(22)) && board.ready(&upload(23)));
    assert_eq!(bodies.asked(), 2);
    board.finish();
}

/// The same clip in the description and in a comment: Play in the comment
/// opens one player, there, and Escape gives the keyboard back to it.
#[cfg(target_os = "macos")]
#[test]
fn a_clip_in_a_comment_plays_in_its_card() {
    let url = upload(1);
    let mock = Mock::new(vec![(url.clone(), Fetched::Video(CLIP))]);
    let link = format!("[Offline maps]({url})");
    let mut board = talk(&link, &[("IC_284_2", link.clone())], &mock, 1600.);
    board
        .cx
        .update_window(board.any, |_, w, _| w.activate_window())
        .unwrap();
    board.settle_pictures();
    let slots = board.slots(&url);
    assert_eq!(slots.len(), 2);
    // The comment's was drawn last, so its Play is the one registered.
    board.play_clip(1);
    let player = board.probe("video-picture").expect("the player");
    assert!(player.top() >= slots[1].top(), "{player:?} in {slots:?}");
    for _ in 0..20 {
        if board.player().0 == "Playing" {
            break;
        }
        board.rest(Duration::from_millis(50));
    }
    assert_eq!(board.player().0, "Playing");
    board.shoot("overview-comment-clip-playing");
    board.press("escape");
    assert!(board.probe("video-picture").is_none());
    assert!(board.picture_focused(&url));
    board.finish();
}

/// `picture_memory` with a page as full as it gets: 80 pictures, 20 in the
/// description and 60 in three comments (run by hand, `--ignored
/// --nocapture`).
#[test]
#[ignore]
fn comment_picture_memory() {
    let mock = Mock::new(screens(80));
    let board = talk(
        &screens_body(0..20),
        &[
            ("IC_284_2", screens_body(20..40)),
            ("IC_284_5", screens_body(40..60)),
            ("PRR_284_2", screens_body(60..80)),
        ],
        &mock,
        820.,
    );
    measure_memory("comment picture memory", board, 120);
}
