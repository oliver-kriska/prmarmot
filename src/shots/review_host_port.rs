//! Review edges for glab's login on a host with a port, as the sign-in
//! sentences draw it (design: whole while it fits a line of its own; wider
//! than the column, one break before `--api-host`, the flag with its value;
//! a part wider than the column breaks between its words). Headless; no
//! picture, nothing reaches a network.
//!
//!     cargo test -p prmarmot --features shots shots::review_host_port -- --test-threads=1

use super::*;

/// Each word of `detail` drawn in a column `width` wide: (word, top, height).
fn drawn(detail: &str, width: f32) -> Vec<(String, f32, f32)> {
    struct Column(String, f32);
    impl gpui::Render for Column {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui::div()
                .w(px(self.1))
                .child(crate::app::between_words(&self.0))
        }
    }
    let mut cx = headless();
    cx.update(gpui_component::init);
    let text = detail.to_owned();
    let window = cx
        .open_window(size(px(width + 50.), px(600.)), move |_, cx| {
            cx.new(|_| Column(text, width))
        })
        .expect("window");
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    cx.update_window(window.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    crate::app::SHOTS_WORDS.with(|words| {
        words
            .borrow()
            .iter()
            .map(|(word, bounds)| {
                (
                    word.clone(),
                    f32::from(bounds.top()),
                    f32::from(bounds.size.height),
                )
            })
            .collect()
    })
}

/// The command's words in `words`, split into the lines they were drawn on.
fn parts(words: &[(String, f32, f32)], command: &[&str]) -> Vec<Vec<String>> {
    let at = words
        .windows(command.len())
        .position(|run| run.iter().zip(command).all(|((w, _, _), c)| w == c))
        .unwrap_or_else(|| panic!("{command:?} uninterrupted in {words:?}"));
    let mut found: Vec<(f32, Vec<String>)> = Vec::new();
    for (word, top, _) in &words[at..at + command.len()] {
        match found.last_mut() {
            Some((y, part)) if *y == *top => part.push(word.clone()),
            _ => found.push((*top, vec![word.clone()])),
        }
    }
    found.into_iter().map(|(_, part)| part).collect()
}

/// The first width, 10 px at a time down from `from`, at which `command`
/// no longer sits on one line, with its parts there.
fn first_break(detail: &str, command: &[&str], from: f32) -> (f32, Vec<Vec<String>>) {
    let mut width = from;
    loop {
        width -= 10.;
        assert!(width > 100., "{command:?} never broke");
        let words = drawn(detail, width);
        let held = parts(&words, command);
        if held.len() > 1 {
            for (word, _, height) in &words {
                assert_eq!(*height, words[0].2, "{word:?} one line tall at {width} px");
            }
            return (width, held);
        }
    }
}

/// A host name longer than the 40 characters a word is kept whole for:
/// at the first width where the command breaks, it breaks before
/// `--api-host`, and the host is not split inside itself.
#[test]
fn a_long_host_still_breaks_first_before_its_api_host() {
    let host = "review-environment-for-merge-requests.gitlab.example.org:8443";
    assert!(host.len() > 41);
    let detail = prmarmot_core::gitlab::sign_in_glab_signed_out(host);
    let login = prmarmot_core::gitlab::glab_login(host);
    let command: Vec<&str> = login.split(' ').collect();
    let (width, held) = first_break(&detail, &command, 1600.);
    println!("long host: first break at {width} px: {held:?}");
    assert_eq!(
        held,
        [
            command[..5]
                .iter()
                .map(|w| w.to_string())
                .collect::<Vec<_>>(),
            command[5..]
                .iter()
                .map(|w| w.to_string())
                .collect::<Vec<_>>(),
        ],
        "one break, before --api-host, at {width} px"
    );
}

/// The sentence for a missing glab names two commands: glab's login and
/// the token-saving one. Each keeps the rule on its own: glab's login
/// breaks first before `--api-host`.
#[test]
fn two_commands_in_one_sentence_each_keep_the_rule() {
    let host = "gitlab.example.org:8443";
    let detail = prmarmot_core::gitlab::sign_in_glab_missing(host);
    let login = prmarmot_core::gitlab::glab_login(host);
    let command: Vec<&str> = login.split(' ').collect();
    let (width, held) = first_break(&detail, &command, 900.);
    println!("two commands: first break at {width} px: {held:?}");
    assert_eq!(held.len(), 2, "{held:?}");
    assert_eq!(held[1][0], "--api-host", "{held:?}");
    let token = ["prmarmot-cli", "auth", "login", "--with-token"];
    assert_eq!(parts(&drawn(&detail, width), &token).len(), 1);
}

/// A very narrow column: every word still drawn once, in order, one line
/// tall, the host name wrapping only inside itself if wider than the column.
#[test]
fn a_very_narrow_column_keeps_every_word() {
    let host = "gitlab.example.org:8443";
    let detail = prmarmot_core::gitlab::sign_in_glab_signed_out(host);
    let words = drawn(&detail, 120.);
    assert_eq!(
        words.iter().map(|(w, _, _)| w.as_str()).collect::<Vec<_>>(),
        detail.split_whitespace().collect::<Vec<_>>()
    );
    let login = prmarmot_core::gitlab::glab_login(host);
    let command: Vec<&str> = login.split(' ').collect();
    let held = parts(&words, &command);
    println!("120 px: {held:?}");
    // `--api-host` starts a line of its own part.
    assert!(held.iter().any(|part| part[0] == "--api-host"), "{held:?}");
}
