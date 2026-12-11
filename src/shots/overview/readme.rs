//! `readme_overview` draws the README's two overview pictures, named as
//! they are kept:
//!
//!     TZ=UTC PRMARMOT_SHOTS_DIR=assets/screenshots \
//!       cargo test -p prmarmot --features shots \
//!       shots::overview::readme::readme_overview -- --test-threads=1
//!
//! The fictional demo-labs/atlas#284 as Read overview opens it: the title,
//! state and Note, the description with its task list and the demo's own
//! picture (drawn in code, nothing sent), and the conversation's cards.

use super::*;

/// The README's name for a theme's picture: `overview.png`,
/// `overview-dark.png`.
fn readme_name(theme: &str) -> String {
    match theme {
        "light" => "overview".into(),
        other => format!("overview-{other}"),
    }
}

impl Board {
    /// The conversation as drawn, once it says something other than
    /// "Loading".
    fn cards_settled(&mut self) -> Vec<String> {
        let start = std::time::Instant::now();
        loop {
            crate::app::conversation::SHOTS_DRAWN_CONVERSATION
                .with(|drawn| drawn.borrow_mut().clear());
            self.drawn_overview();
            let lines = crate::app::conversation::SHOTS_DRAWN_CONVERSATION
                .with(|drawn| drawn.borrow().clone());
            let busy = lines.is_empty()
                || lines
                    .iter()
                    .any(|line| line == prmarmot_core::reader::copy::CONVERSATION_LOADING);
            if !busy || start.elapsed() > Duration::from_secs(20) {
                return lines;
            }
            self.rest(Duration::from_millis(20));
        }
    }
}

/// The README's "The overview" picture, light and dark.
#[test]
fn readme_overview() {
    for theme in ["light", "dark"] {
        let mut board = open(Setup {
            theme,
            width: 1440.,
            height: 1360.,
            ..Setup::default()
        });
        board.select(284);
        board.open_details();
        assert!(matches!(board.wait_for(284), Shown::Ready(_)));
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_open_overview(window, cx))
            })
            .expect("overview");
        let cards = board.cards_settled();
        board.settle_pictures();
        let media = board.cx.update(|cx| root.read(cx).shots_media());
        assert!(
            board.cx.update(|cx| media
                .read(cx)
                .shots_ready(crate::reader::media::demo::DEMO_MAP)),
            "the demo's picture is drawn"
        );
        assert!(
            cards
                .iter()
                .any(|line| line.contains("· changes requested |")),
            "a review asks for changes: {cards:?}"
        );
        assert_eq!(
            cards
                .iter()
                .filter(|line| line.starts_with("folded: "))
                .count(),
            2,
            "a bot's post and a hidden comment, folded: {cards:?}"
        );
        board.shoot(&readme_name(theme));
        board.finish();
    }
}
