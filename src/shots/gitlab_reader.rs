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

/// Reads of the demo merge request's own resource (its identity).
static IDENTITY_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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
            Some("") => {
                IDENTITY_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                demo("gitlab-atlas-7").join("mr.json")
            }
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

/// The demo merge request with its project named, and a thread written in
/// GitLab's own short forms: a reference, a file of the project, a name and
/// an own upload.
struct ShortForms;

impl GithubTransport for ShortForms {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("the demo answers REST reads only".into()))
    }

    fn rest_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        let (body, headers) = DemoGitlab.rest_text(path, query, accept, max)?;
        let TextBody::Complete(text) = body else {
            panic!("a whole demo file")
        };
        let edited = |edit: &dyn Fn(&mut serde_json::Value)| {
            let mut value = serde_json::from_str(&text).expect("demo json");
            edit(&mut value);
            value.to_string()
        };
        let text = if path.ends_with("/merge_requests/7") {
            edited(&|mr| {
                mr["project_id"] = 42.into();
                mr["references"] = serde_json::json!({"full": "demo-labs/platform/atlas!7"});
            })
        } else if path.ends_with("/discussions") {
            edited(&|list| {
                list[1]["notes"][0]["body"] = "Same rule as #3 and !12: see \
                    [the turns guide](docs/turns.md).\n\n\
                    ![Turns drawn as a chart]\
                    (/uploads/0123456789abcdef0123456789abcdef/turns.png){width=640}"
                    .into();
                list[1]["notes"][1]["body"] = "Thanks @alex, fixed in !14.".into();
            })
        } else {
            text
        };
        Ok((TextBody::Complete(text), headers))
    }
}

/// The demo merge request while GitLab is still preparing its diff:
/// `diff_refs` is null, as GitLab answers for a new merge request.
struct NotReady;

impl GithubTransport for NotReady {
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
        if path != "projects/demo-labs%2Fplatform%2Fatlas/merge_requests/7" {
            return Err(GhError::Http {
                status: 404,
                message: "not in the demo".into(),
            });
        }
        let text =
            std::fs::read_to_string(demo("gitlab-atlas-7").join("mr.json")).expect("demo file");
        let mut mr: serde_json::Value = serde_json::from_str(&text).expect("demo json");
        mr["diff_refs"] = serde_json::Value::Null;
        Ok((TextBody::Complete(mr.to_string()), Vec::new()))
    }
}

/// The reader on a merge request GitLab has not finished preparing: the
/// sentence asks to try again, with Try again under it and Reload changes
/// in the toolbar.
#[test]
fn gitlab_reader_not_ready() {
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
        let mut view = None;
        let window = cx
            .open_window(size(px(1100.), px(600.)), |window, cx| {
                pref.apply(window, cx);
                let provider: Arc<dyn prmarmot_core::provider::Provider> =
                    Arc::new(GitlabProvider::new(Arc::new(NotReady)));
                let reader = cx.new(|cx| {
                    crate::reader::ReaderView::new(target(), provider, defaults(), window, cx)
                });
                view = Some(reader.clone());
                cx.new(|cx| gpui_component::Root::new(reader, window, cx))
            })
            .expect("headless window");
        let view = view.expect("reader");
        settle(&mut cx, Duration::from_secs(30), |cx| {
            view.read(cx).shots_settled()
        });
        assert_eq!(
            cx.update(|cx| view.read(cx).shots_failed()),
            Some((
                "GitLab is still preparing these changes. Try again in a moment.".to_owned(),
                false
            ))
        );
        let any: AnyWindowHandle = window.into();
        let_time_pass(&mut cx, any, Duration::from_millis(300));
        shoot(&mut cx, any, &format!("gitlab-reader-not-ready-{theme}"));
    }
}

fn target() -> crate::reader::ReaderTarget {
    crate::reader::ReaderTarget {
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
        thread_comment: None,
    }
}

fn defaults() -> crate::reader::Defaults {
    crate::reader::Defaults {
        mode: gpui_component::diff::DiffMode::Unified,
        syntax: true,
        resolved: false,
        comments: crate::reader::Comments::Expanded,
    }
}

/// One frame of the reader on the demo merge request, at `path`.
fn scene(theme: &'static str, path: &'static str, name: &str) {
    scene_of(Arc::new(DemoGitlab), None, theme, path, name);
}

/// The same frame from `transport`'s answers, with the card `open` opened.
fn scene_of(
    transport: Arc<dyn GithubTransport>,
    open: Option<&str>,
    theme: &'static str,
    path: &'static str,
    name: &str,
) {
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
        thread_comment: None,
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
                Arc::new(GitlabProvider::new(transport));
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
            reader.shots_tree(TreeOp::Jump(path), window, cx);
            if let Some(id) = open {
                reader.shots_open_card(id, window, cx);
            }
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

/// A thread's references, relative link and name are links, and its own
/// upload is its words, without the size note after it.
#[test]
fn gitlab_reader_thread_short_forms() {
    for theme in ["light", "dark"] {
        scene_of(
            Arc::new(ShortForms),
            Some("d1turns"),
            theme,
            "src/turns.rs",
            &format!("gitlab-reader-short-forms-{theme}"),
        );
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
/// then `#7` (an issue on GitLab) refused with its own sentence. The sheet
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
                "#7",
                "gitlab-open-mr-refused",
                Some("#7 refers to an issue. To open a merge request, use !7."),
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

/// The whole path on a GitLab board: the menu's Open MR… action opens the
/// sheet; a merge request link on the board's own host is offered (another
/// GitLab host is refused, naming this one); Open reads the merge
/// request's identity and hands it to the reader, which shows the merge
/// request's changes, without touching the board. The board is the demo board given the GitLab provider and
/// the GitLab state namespace a GitLab sign-in sets (`gitlab/<host>`), as
/// the GitLab board itself needs GitLab's board reads, which the demo does
/// not answer.
#[test]
fn gitlab_open_mr_from_the_menu_lands_in_the_reader() {
    let mut board = open_pr_board(&demo("atlas-128"), false);
    let rows = board.cx.update(|cx| board.state.read(cx).rows.len());
    board.cx.update(|cx| {
        board.state.update(cx, |state, _| {
            state.transport = Arc::new(GitlabProvider::new(Arc::new(DemoGitlab)));
            let key = prmarmot_local::config::ProviderKind::Gitlab.state_host("gitlab.example");
            state.reading = Some(prmarmot_local::reading_state::ReadingState::load(
                prmarmot_core::attention::SnapshotNamespace::new(key, "demo-user"),
                chrono::Utc::now(),
            ));
        })
    });
    IDENTITY_READS.store(0, std::sync::atomic::Ordering::SeqCst);
    board.dispatch(Box::new(crate::app::OpenPr));
    assert!(board.dialog(), "Open MR… opened the sheet");
    let (sentence, open, _) =
        board.type_and_read("https://gitlab.com/demo-labs/platform/atlas/-/merge_requests/7");
    assert_eq!(
        sentence,
        Some(prmarmot_core::reader::copy::other_host(
            "gitlab.com",
            "gitlab.example"
        ))
    );
    assert!(!open);
    let (sentence, open, _) = board
        .type_and_read("https://gitlab.example/demo-labs/platform/atlas/-/merge_requests/7/diffs");
    assert_eq!(sentence, None);
    assert!(
        open,
        "a merge request link on this host is one merge request"
    );
    board.press_open();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(root, _)| root.upgrade())
            .and_then(|root| root.read(cx).shots_reader())
            .is_some_and(|reader| reader.read(cx).shown())
    });
    let reading = board.reading().expect("the reader opened");
    assert_eq!(
        (reading.0.as_str(), reading.1),
        ("demo-labs/platform/atlas", 7)
    );
    assert_eq!(reading.2, None, "not a board row");
    assert_eq!(
        reading.3, None,
        "an open merge request: no Merged or Closed"
    );
    let root = crate::app::SHOTS_OPEN_PR
        .with(|slot| slot.borrow().clone())
        .and_then(|(root, _)| root.upgrade())
        .expect("the window");
    let (shown, url) = board.cx.update(|cx| {
        let reader = root.read(cx).shots_reader().expect("the reader");
        let reader = reader.read(cx);
        (reader.shown(), reader.target().url.clone())
    });
    assert!(shown, "the reader shows the merge request's changes");
    assert_eq!(
        url,
        "https://gitlab.example/demo-labs/platform/atlas/-/merge_requests/7"
    );
    assert!(!board.dialog(), "the sheet closed");
    // The sheet's read is handed to the reader, which reads the identity
    // again only to check the head did not move under the raw diff (GitLab's
    // raw diff names no commit) and for the threads read, whose head is the
    // base of "outdated". A dropped hand-over would make it four.
    assert_eq!(IDENTITY_READS.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(
        board.cx.update(|cx| board.state.read(cx).rows.len()),
        rows,
        "the board is untouched"
    );
    let any = board.window;
    let_time_pass(&mut board.cx, any, Duration::from_millis(500));
    shoot(&mut board.cx, any, "gitlab-open-mr-reader-light");
    board.finish();
}

/// A saved place whose merge request is no longer on the board (Continue,
/// Recent reads) reopens on the board's web host at the merge request's
/// own address, not under the `gitlab/` state key or GitHub's `/pull/`.
#[test]
fn gitlab_place_off_the_board_reopens_at_its_merge_request() {
    let mut board = open_pr_board(&demo("atlas-128"), false);
    let provider: Arc<dyn prmarmot_core::provider::Provider> =
        Arc::new(GitlabProvider::new(Arc::new(DemoGitlab)));
    board.cx.update(|cx| {
        board.state.update(cx, |state, _| {
            state.transport = provider.clone();
            let key = prmarmot_local::config::ProviderKind::Gitlab.state_host("gitlab.example");
            state.reading = Some(prmarmot_local::reading_state::ReadingState::load(
                prmarmot_core::attention::SnapshotNamespace::new(key, "demo-user"),
                chrono::Utc::now(),
            ));
        })
    });
    let pull = provider
        .reader_identity("demo-labs/platform/atlas", 7)
        .expect("the demo merge request");
    let place = crate::reader::places::checkpoint(
        &pull,
        crate::reader::places::header_anchor("lib/atlas/board.ex"),
        None,
        chrono::Utc::now(),
    );
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    board
        .cx
        .update_window(board.window, |_, window, cx| {
            root.update(cx, |app, cx| app.open_place(place, window, cx))
        })
        .expect("open the place");
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        root.read(cx)
            .shots_reader()
            .is_some_and(|reader| reader.read(cx).shown())
    });
    let (repo, number, url, row) = board.cx.update(|cx| {
        let reader = root.read(cx).shots_reader().expect("the reader");
        let target = reader.read(cx).target();
        let row = root.read(cx).shots_reading(cx).and_then(|r| r.2);
        (target.repo.clone(), target.number, target.url.clone(), row)
    });
    assert_eq!((repo.as_str(), number), ("demo-labs/platform/atlas", 7));
    assert_eq!(row, None, "not on the board");
    assert_eq!(
        url,
        "https://gitlab.example/demo-labs/platform/atlas/-/merge_requests/7"
    );
    board.finish();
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

/// A merge request whose file leaves unchanged lines out: its patch, the
/// file at the head commit behind GitLab's repository files raw route, and
/// every file read logged as `path ref`.
struct DemoLines {
    diff: String,
    head: String,
    reads: std::sync::Mutex<Vec<String>>,
}

impl DemoLines {
    fn new() -> Self {
        let (diff, head) =
            super::more_lines::patch_and_head(super::more_lines::TURNS, 120, &[30, 80, 100]);
        Self {
            diff,
            head,
            reads: std::sync::Mutex::default(),
        }
    }
}

impl GithubTransport for DemoLines {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
        Err(GhError::Network("the demo answers REST reads only".into()))
    }

    fn rest_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        let project = "projects/demo-labs%2Fplatform%2Fatlas";
        let missing = || GhError::Http {
            status: 404,
            message: "404 File Not Found".into(),
        };
        let text = if let Some(file) = path
            .strip_prefix(&format!("{project}/repository/files/"))
            .and_then(|rest| rest.strip_suffix("/raw"))
        {
            let file = percent_decode(file);
            let at = query.iter().find(|(k, _)| *k == "ref").map(|(_, v)| *v);
            self.reads
                .lock()
                .unwrap()
                .push(format!("{file} {}", at.unwrap_or("-")));
            if file != super::more_lines::TURNS {
                return Err(missing());
            }
            self.head.clone()
        } else {
            match path.strip_prefix(&format!("{project}/merge_requests/7")) {
                Some("") => {
                    let mr = std::fs::read_to_string(demo("gitlab-atlas-7").join("mr.json"))
                        .expect("demo file");
                    let mut mr: serde_json::Value = serde_json::from_str(&mr).expect("mr.json");
                    mr["changes_count"] = "1".into();
                    mr.to_string()
                }
                Some("/raw_diffs") => self.diff.clone(),
                Some("/discussions") => "[]".into(),
                _ => return Err(missing()),
            }
        };
        Ok((
            TextBody::Complete(text),
            vec![("x-next-page".into(), String::new())],
        ))
    }
}

/// `%XX` back to bytes, for the demo's route.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).expect("ascii");
            out.push(u8::from_str_radix(hex, 16).expect("hex"));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).expect("utf-8 path")
}

/// Load unchanged lines on a GitLab merge request: one read of the file at
/// the head commit through the repository files route, then the same fold
/// rows as on GitHub.
#[test]
fn gitlab_reader_unchanged_lines() {
    let theme = "light";
    let _home = isolate(&demo_config(theme));
    let (file, _) = crate::config::ConfigWarnings::load();
    let look = crate::skin::Look::from_file(&file);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(look);
    });
    let pref = crate::theme::ThemePref::resolve(Some(theme));
    let demo = Arc::new(DemoLines::new());
    let transport = demo.clone();
    let mut view = None;
    let window = cx
        .open_window(size(px(1100.), px(H)), |window, cx| {
            pref.apply(window, cx);
            let provider: Arc<dyn prmarmot_core::provider::Provider> =
                Arc::new(GitlabProvider::new(transport));
            let reader = cx.new(|cx| {
                crate::reader::ReaderView::new(target(), provider, defaults(), window, cx)
            });
            view = Some(reader.clone());
            cx.new(|cx| gpui_component::Root::new(reader, window, cx))
        })
        .expect("headless window");
    let view = view.expect("reader");
    settle(&mut cx, Duration::from_secs(60), |cx| view.read(cx).shown());
    let turns = super::more_lines::TURNS;
    assert_eq!(
        cx.update(|cx| view.read(cx).shots_more_offer(turns))
            .as_deref(),
        Some("load"),
        "a GitLab file that leaves lines out offers them"
    );
    assert!(!cx.update(|cx| view.read(cx).shots_has_new_line(turns, 55, cx)));
    cx.update(|cx| view.update(cx, |r, cx| r.shots_more_lines(turns, cx)));
    settle(&mut cx, Duration::from_secs(30), |cx| {
        view.read(cx).shots_more_offer(turns).as_deref() != Some("loading")
    });
    assert_eq!(
        cx.update(|cx| view.read(cx).shots_more_offer(turns)),
        None,
        "the lines went in"
    );
    assert!(cx.update(|cx| view.read(cx).shots_has_new_line(turns, 55, cx)));
    assert!(cx.update(|cx| view.read(cx).shots_has_new_line(turns, 120, cx)));
    assert_eq!(
        *demo.reads.lock().unwrap(),
        [format!("{turns} b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8")],
        "one read of the file, at the head commit"
    );
    let any: AnyWindowHandle = window.into();
    let_time_pass(&mut cx, any, Duration::from_millis(300));
    shoot(&mut cx, any, "gitlab-reader-unchanged-lines-light");
}
