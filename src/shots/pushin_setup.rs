//! The signed-out screen of a Pushin or GitLab configuration. Pushin: a
//! missing token, and a token Pushin refused (HTTP 401) from the
//! environment, saved, or from where the sign-in did not note; every
//! token-saving command names --host with the app's host, its port
//! included, and only the refused environment token drops Retry. GitLab: no usable
//! sign-in, and `glab` not signed in to the host. Each reads "Sign-in
//! required" with its own step, the commands without backticks. The screen
//! is set from the error the session would return; nothing reads a token
//! store or reaches a network. Light and dark at 1100×600:
//!
//!     cargo test -p prmarmot --features shots shots::pushin_setup -- --test-threads=1

use std::time::Duration;

use prmarmot_core::github::GhError;

use super::*;

/// The host the Pushin scenes sign in to, with a port.
const PUSHIN_HOST: &str = "pushin.example:8443";

/// What a Pushin sign-in to [`PUSHIN_HOST`] noted about its token.
fn pushin_sign_in(
    token: Option<prmarmot_local::session::TokenOrigin>,
) -> crate::state::GitlabSignIn {
    crate::state::GitlabSignIn {
        host: PUSHIN_HOST.into(),
        token,
        ..Default::default()
    }
}

fn signed_out(
    theme: &str,
    provider: prmarmot_local::config::ProviderKind,
    error: GhError,
    sign_in: crate::state::GitlabSignIn,
    retry: bool,
    name: &str,
) -> PathBuf {
    let detail = crate::state::signed_out(&error, &sign_in).expect("a sign-in problem");
    assert!(!detail.contains('`'), "{detail}");
    let setup = crate::state::SetupStatus::NotAuthenticated(detail.clone());
    let (path, words) = drawn(theme, provider, setup, sign_in, name, 1100.);
    // The title and sentence as drawn: what they were before GitLab's
    // no-answer title, which no attempt here learnt.
    let title = crate::app::SHOTS_TITLE.with(|title| title.borrow().clone());
    assert_eq!(title, "Sign-in required", "{name}");
    assert_eq!(
        crate::app::SHOTS_RETRY.with(std::cell::Cell::get),
        retry,
        "{name}: Retry drawn"
    );
    let shown: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
    assert_eq!(
        shown.join(" "),
        detail.split_whitespace().collect::<Vec<_>>().join(" "),
        "{name}"
    );
    path
}

/// A word of the detail and its laid-out box.
type Word = (String, gpui::Bounds<gpui::Pixels>);

/// The screen at `width`, its picture, and the detail's words as drawn (none
/// when the detail is one text, as GitHub's is).
fn drawn(
    theme: &str,
    provider: prmarmot_local::config::ProviderKind,
    setup: crate::state::SetupStatus,
    sign_in: crate::state::GitlabSignIn,
    name: &str,
    width: f32,
) -> (PathBuf, Vec<Word>) {
    let home = isolate(&demo_config(theme));
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    let boot = crate::Boot::read(&file, warnings, auth, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
    });
    let mut state = None;
    let window = cx
        .open_window(size(px(width), px(600.)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
    settle(&mut cx, Duration::from_secs(30), |cx| {
        state.read(cx).last_synced.is_some()
    });
    let any: AnyWindowHandle = window.into();
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    cx.update_window(any, |_, window, cx| {
        root.update(cx, |app, cx| app.shots_boot_as(provider, window, cx));
        state.update(cx, |state, cx| {
            state.setup = setup;
            state.gitlab_sign_in = sign_in;
            cx.notify();
        });
        window.refresh();
    })
    .expect("sign out");
    settle(&mut cx, Duration::from_secs(5), |_| true);
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    crate::app::SHOTS_TITLE.with(|title| title.borrow_mut().clear());
    cx.update_window(any, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
    let path = shoot(&mut cx, any, &format!("{name}-{theme}"));
    let _ = std::fs::remove_dir_all(home);
    (path, words)
}

#[test]
fn pushin_signed_out() {
    use prmarmot_local::config::ProviderKind::Pushin;
    use prmarmot_local::session::TokenOrigin::{Environment, Saved};
    let missing = GhError::Network(prmarmot_local::session::PUSHIN_NEEDS_TOKEN.into());
    let rejected = || GhError::PushinTokenRejected;
    for theme in ["light", "dark"] {
        for (error, token, retry, name) in [
            (missing.clone(), None, true, "pushin-no-token"),
            (rejected(), None, true, "pushin-token-rejected"),
            (
                rejected(),
                Some(Environment),
                false,
                "pushin-token-environment-rejected",
            ),
            (rejected(), Some(Saved), true, "pushin-token-saved-rejected"),
        ] {
            let path = signed_out(theme, Pushin, error, pushin_sign_in(token), retry, name);
            assert!(path.exists(), "{name}");
        }
    }
}

#[test]
fn gitlab_signed_out() {
    use prmarmot_local::config::ProviderKind::Gitlab;
    let glab = GhError::GlabNotAuthenticated("gitlab.example".into());
    for theme in ["light", "dark"] {
        // GitLab's Retry as it was.
        assert!(signed_out(
            theme,
            Gitlab,
            GhError::GitlabNotAuthenticated,
            Default::default(),
            true,
            "gitlab-not-signed-in"
        )
        .exists());
        assert!(signed_out(
            theme,
            Gitlab,
            glab.clone(),
            Default::default(),
            true,
            "gitlab-glab-not-signed-in"
        )
        .exists());
    }
}

/// The command in a Pushin sign-in step, `--host` and its host included, is
/// never split inside a flag: at the pictured width it stays on one line,
/// and on a narrow window lines break only between words (the text wrapper
/// alone breaks after a flag's hyphen). GitHub's setup text stays one text.
#[test]
fn the_sign_in_command_is_not_split_inside_its_flag() {
    use prmarmot_local::config::ProviderKind::{Github, Pushin};
    let command = [
        "prmarmot-cli",
        "auth",
        "login",
        "--with-token",
        "--host",
        PUSHIN_HOST,
    ];
    let rejected = crate::state::signed_out(&GhError::PushinTokenRejected, &pushin_sign_in(None))
        .expect("a step");
    assert!(rejected.contains(&command.join(" ")), "{rejected}");
    assert!(rejected.is_ascii(), "plain ASCII: {rejected}");

    for (width, name) in [(1100., "wide"), (480., "narrow"), (280., "tight")] {
        for theme in ["light", "dark"] {
            let (_, words) = drawn(
                theme,
                Pushin,
                crate::state::SetupStatus::NotAuthenticated(rejected.clone()),
                pushin_sign_in(None),
                &format!("pushin-token-rejected-{name}"),
                width,
            );
            assert_eq!(
                words.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(),
                rejected.split_whitespace().collect::<Vec<_>>(),
                "every word drawn once, in order"
            );
            let line = words[0].1.size.height;
            let mut lines: Vec<(f32, Vec<&str>)> = Vec::new();
            for (word, bounds) in &words {
                assert_eq!(bounds.size.height, line, "{word:?} is one line tall");
                let top = f32::from(bounds.top());
                match lines.last_mut() {
                    Some((y, row)) if *y == top => row.push(word),
                    _ => lines.push((top, vec![word])),
                }
            }
            println!("{name} {theme}:");
            for (y, row) in &lines {
                println!("  y={y:.1} {}", row.join(" "));
            }
            if name == "wide" {
                assert!(
                    lines
                        .iter()
                        .any(|(_, row)| row.windows(command.len()).any(|w| w == command)),
                    "the command on one line at the pictured width"
                );
            }
        }
    }

    // Narrower than the whole command (design ruling: keep it whole while
    // it fits a line of its own): it breaks first before --host, which
    // stays with its host while the two fit, and only then between the
    // other arguments; never inside one.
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
    let mut in_column = |width: f32| -> Vec<Word> {
        let text = rejected.clone();
        let window = cx
            .open_window(size(px(width + 50.), px(400.)), move |_, cx| {
                cx.new(|_| Column(text, width))
            })
            .expect("window");
        crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .expect("draw");
        let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
        let line = words[0].1.size.height;
        let at = words
            .windows(command.len())
            .position(|run| run.iter().zip(&command).all(|((w, _), c)| w == c))
            .expect("the command, drawn in order");
        let drawn = words[at..at + command.len()].to_vec();
        for (word, bounds) in &drawn {
            println!(
                "  {width:.0} px: {word} y={:.1} w={:.1} h={:.1}",
                f32::from(bounds.top()),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height)
            );
            assert_eq!(bounds.size.height, line, "{word:?} is one line tall");
        }
        drawn
    };
    let top = |words: &[Word], ix: usize| f32::from(words[ix].1.top());
    let width = |words: &[Word], range: std::ops::Range<usize>| -> f32 {
        words[range]
            .iter()
            .map(|(_, b)| f32::from(b.size.width))
            .sum()
    };
    let host = command.len() - 2; // `--host`

    // 150 px: narrower than either part, so each part breaks inside too;
    // the break before --host is there all the same.
    let narrow = in_column(150.);
    assert!(
        top(&narrow, host) > top(&narrow, host - 1),
        "at 150 px --host starts a line"
    );
    assert!(
        narrow
            .windows(2)
            .take(host - 1)
            .any(|pair| pair[0].1.top() != pair[1].1.top()),
        "at 150 px the part before --host breaks between its arguments"
    );

    // Columns wider than each part and narrower than the whole command,
    // from just wide enough for the first part to just short of the whole
    // (where `--host` alone would still fit the first line): exactly one
    // break, before --host.
    let (first, tail, whole) = (
        width(&narrow, 0..host),
        width(&narrow, host..command.len()),
        width(&narrow, 0..command.len()),
    );
    let columns = [first.max(tail) + 8., whole - 8.];
    assert!(
        columns[1] > first + width(&narrow, host..host + 1),
        "{first} {tail} {whole}"
    );
    for column in columns {
        let split = in_column(column);
        assert!(
            (0..host).all(|ix| top(&split, ix) == top(&split, 0)),
            "at {column:.0} px the command's first part stays on one line"
        );
        assert!(
            top(&split, host) > top(&split, 0) && top(&split, host + 1) == top(&split, host),
            "at {column:.0} px --host and its host start the next line together"
        );
    }

    // GitHub's setup screen keeps its one text: no words are laid out.
    for theme in ["light", "dark"] {
        let (_, words) = drawn(
            theme,
            Github,
            crate::state::SetupStatus::Network("offline".into()),
            Default::default(),
            "github-setup-network",
            1100.,
        );
        assert!(words.is_empty(), "GitHub's detail is untouched: {words:?}");
        let title = crate::app::SHOTS_TITLE.with(|title| title.borrow().clone());
        assert_eq!(
            title, "GitHub could not be reached",
            "GitHub's title is untouched"
        );
        assert!(
            crate::app::SHOTS_RETRY.with(std::cell::Cell::get),
            "GitHub's Retry is untouched"
        );
    }
}
