//! The diff reader on a GitLab merge request, from hand-written demo data:
//! the fictional demo-labs/platform/atlas!7 (scripts/demo/reader/gitlab-atlas-7,
//! with the atlas demo's diff text). An in-process transport answers the
//! reader's REST reads from those files; nothing runs `glab` or reaches a
//! network. Light and dark at 1440×900, into the usual shots directory:
//!
//!     cargo test -p prmarmot --features shots shots::gitlab_reader -- --test-threads=1

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use prmarmot_core::github::{GhError, GithubTransport, Headers, TextBody};
use prmarmot_core::gitlab::GitlabProvider;

use super::*;

const W: f32 = 1440.;
const H: f32 = 900.;

fn demo(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/demo/reader")
        .join(name)
}

/// The demo merge request's REST reads, answered from files.
struct DemoGitlab;

impl GithubTransport for DemoGitlab {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("the demo answers REST reads only".into()))
    }

    fn rest_text(
        &self,
        path: &str,
        _: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        let mr = "projects/demo-labs%2Fplatform%2Fatlas/merge_requests/7";
        let file = match path.strip_prefix(mr) {
            Some("") => demo("gitlab-atlas-7").join("mr.json"),
            Some("/raw_diffs") => demo("atlas-128").join("compare.diff"),
            Some("/discussions") => demo("gitlab-atlas-7").join("discussions.json"),
            _ => {
                return Err(GhError::Http {
                    status: 404,
                    message: "not in the demo".into(),
                })
            }
        };
        let text = std::fs::read_to_string(file).expect("demo file");
        Ok((
            TextBody::Complete(text),
            vec![("x-next-page".into(), String::new())],
        ))
    }
}

/// One frame of the reader on the demo merge request, at `path`.
fn scene(theme: &'static str, path: &'static str, name: &str) {
    let _home = isolate(&demo_config(theme));
    let (file, _) = crate::config::ConfigWarnings::load();
    let look = crate::skin::Look::from_file(&file);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(look);
    });
    let target = crate::reader::ReaderTarget {
        repo: "demo-labs/platform/atlas".into(),
        number: 7,
        title: "Group the board by whose turn it is".into(),
        url: "https://gitlab.example/demo-labs/platform/atlas/-/merge_requests/7".into(),
        me: Some("demo-user".into()),
        author: Some("sam".into()),
        threads: false,
        resume: None,
        layers: None,
        came_from: None,
        known: None,
    };
    let defaults = crate::reader::Defaults {
        mode: gpui_component::diff::DiffMode::Unified,
        syntax: true,
        resolved: false,
        comments: crate::reader::Comments::Expanded,
    };
    let theme = crate::theme::ThemePref::resolve(Some(theme));
    let mut view = None;
    let window = cx
        .open_window(size(px(W), px(H)), |window, cx| {
            theme.apply(window, cx);
            let provider: Arc<dyn prmarmot_core::provider::Provider> =
                Arc::new(GitlabProvider::new(Arc::new(DemoGitlab)));
            let reader =
                cx.new(|cx| crate::reader::ReaderView::new(target, provider, defaults, window, cx));
            view = Some(reader.clone());
            cx.new(|cx| gpui_component::Root::new(reader, window, cx))
        })
        .expect("headless window");
    let view = view.expect("reader");
    settle(&mut cx, Duration::from_secs(60), |cx| view.read(cx).shown());
    assert!(
        cx.update(|cx| view.read(cx).shown()),
        "the reader did not load the demo merge request"
    );
    for _ in 0..4 {
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    let any: AnyWindowHandle = window.into();
    cx.update_window(any, |_, window, cx| {
        view.update(cx, |reader, cx| {
            reader.shots_tree(TreeOp::Jump(path), window, cx)
        });
    })
    .expect("jump");
    for _ in 0..3 {
        cx.update_window(any, |_, window, cx| {
            window.refresh();
            let arena = window.draw(cx);
            arena.clear(cx);
        })
        .expect("draw");
        cx.advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
    }
    shoot(&mut cx, any, name);
}

/// A thread from a GitLab discussion under its line, in a Rust file in
/// colour, with the Files tree beside it.
#[test]
fn gitlab_reader_thread_on_its_line() {
    for theme in ["light", "dark"] {
        scene(theme, "src/turns.rs", &format!("gitlab-reader-{theme}"));
    }
}

/// A multi-line GitLab thread on the lines it covers.
#[test]
fn gitlab_reader_line_range() {
    for theme in ["light", "dark"] {
        scene(
            theme,
            "src/board/group.rs",
            &format!("gitlab-reader-range-{theme}"),
        );
    }
}

/// Open MR… on its own, on the demo host: a merge request link typed in,
/// then a `#` reference (an issue on GitLab) refused in words. The sheet
/// alone, as the board's dialog holds it, at 520×260.
#[test]
fn gitlab_open_mr_sheet() {
    for theme in ["light", "dark"] {
        let _home = isolate(&demo_config(theme));
        let (file, _) = crate::config::ConfigWarnings::load();
        let look = crate::skin::Look::from_file(&file);
        let mut cx = headless();
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_global(look);
        });
        let pref = crate::theme::ThemePref::resolve(Some(theme));
        let mut sheet = None;
        let window = cx
            .open_window(size(px(520.), px(260.)), |window, cx| {
                pref.apply(window, cx);
                let provider: Arc<dyn prmarmot_core::provider::Provider> =
                    Arc::new(GitlabProvider::new(Arc::new(DemoGitlab)));
                let opened: crate::app::open_pr::Opened = std::rc::Rc::new(|_, _, _| {});
                let check: crate::app::open_pr::CheckSignIn = std::rc::Rc::new(|_, _| {});
                let view = cx.new(|cx| {
                    crate::app::open_pr::OpenPrSheet::new(
                        "gitlab.example".into(),
                        Some("demo-labs/platform/atlas".into()),
                        None,
                        provider,
                        opened,
                        check,
                        window,
                        cx,
                    )
                });
                sheet = Some(view.clone());
                let padded = cx.new(|_| Padded(view.into()));
                cx.new(|cx| gpui_component::Root::new(padded, window, cx))
            })
            .expect("headless window");
        let sheet = sheet.expect("sheet");
        let any: AnyWindowHandle = window.into();
        for (text, name, sentence) in [
            (
                "https://gitlab.example/demo-labs/platform/atlas/-/merge_requests/7/diffs",
                "gitlab-open-mr",
                None,
            ),
            (
                "demo-labs/platform/atlas#7",
                "gitlab-open-mr-refused",
                Some("That isn\u{2019}t a merge request link or number."),
            ),
        ] {
            cx.update_window(any, |_, window, cx| {
                sheet.update(cx, |sheet, cx| sheet.shots_type(text, window, cx))
            })
            .expect("type");
            cx.run_until_parked();
            let (said, open, _) = cx.update(|cx| sheet.read(cx).shots_state(cx));
            assert_eq!(said.as_deref(), sentence, "{text}");
            assert_eq!(open, sentence.is_none(), "{text}");
            shoot(&mut cx, any, &format!("{name}-{theme}"));
        }
    }
}

/// The sheet with the dialog's padding around it.
struct Padded(gpui::AnyView);

impl gpui::Render for Padded {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        use gpui_component::ActiveTheme as _;
        gpui::div()
            .size_full()
            .p_5()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.0.clone())
    }
}
