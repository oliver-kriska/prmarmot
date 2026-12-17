//! A Pushin configuration from boot to board, through the app's own
//! connector: `[auth] provider = "pushin"` with the host set to a fixture
//! server on loopback (the transport's existing `127.0.0.1:<port>` mock
//! host), and a made-up token set only in this process. The server answers
//! hand-written, fictional demo-labs data in the shape of Pushin's API, reads
//! each whole request before answering, and records every request: anything
//! but a GET, a path it does not know, or a missing or wrong token fails the
//! test. Nothing reaches a network.
//!
//! Drawn, light and dark at 1440×860: My PRs, Details for a row, Review
//! queue, All open, the shortcut sheet, Search without Open PR…, the
//! repository picker; then a second boot with every repository restored,
//! which Pushin cannot show: the board asks for a repository, its picker
//! open, and the board once one is chosen. Each of the design ruling's four
//! points (2026-12-11) is asserted as drawn: no All row, Stale, Agents or
//! Smallest first; "Available to review"; a dash in the Review cell with its
//! reason spoken; Pushin named in Details.
//!
//!     cargo test -p prmarmot --features shots shots::pushin_board -- --test-threads=1

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Focusable as _, Keystroke};
use prmarmot_core::board::Mode;
use serde_json::{json, Value};

use super::*;
use crate::state::SetupStatus;

const W: f32 = 1440.;
const H: f32 = 860.;
/// A made-up value; the fixture accepts only this one.
const TOKEN: &str = "pushin-scene-token-not-a-secret";
const ME: &str = "morgan";
const REPO: &str = "demo-labs/atlas";
/// Where Pushin's own pages live; the fixture's `html_url`s name it, as
/// live answers name pushin.eu.
const WEB: &str = "https://pushin.eu";

// --- The fixture -----------------------------------------------------------

/// One request as the fixture read it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    /// What went wrong with it, if anything.
    fault: Option<String>,
}

struct Fixture {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
}

impl Fixture {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback port");
        let port = listener.local_addr().expect("address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (log, halt) = (seen.clone(), stop.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if halt.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(socket) = socket else { continue };
                let log = log.clone();
                std::thread::spawn(move || serve(socket, &log));
            }
        });
        Self { port, seen, stop }
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// The request line, the headers up to the blank line, then
/// `Content-Length` bytes of body if one is announced: the whole request,
/// before anything is answered.
/// A request as read: its line, its headers, its body.
type Request = (String, Vec<(String, String)>, Vec<u8>);

fn read_request(socket: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None; // the accept loop's own wake-up
    }
    let request_line = line.trim_end().to_owned();
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.trim_end().split_once(':') {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            if key == "content-length" {
                length = value.parse().unwrap_or(0);
            }
            headers.push((key, value));
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((request_line, headers, body))
}

fn serve(mut socket: TcpStream, log: &Mutex<Vec<Seen>>) {
    let Some((request_line, headers, body)) = read_request(&socket) else {
        return;
    };
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query: Vec<(String, String)> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key.to_owned(), value.to_owned())
        })
        .collect();
    let path = path.strip_prefix("/api/v1/").unwrap_or(path).to_owned();
    let token = headers
        .iter()
        .find(|(key, _)| key == "authorization")
        .map(|(_, value)| value.as_str());
    let answer = answer(&path, &query);
    let fault = if method != "GET" {
        Some(format!("{method} sent; only GET is allowed"))
    } else if !body.is_empty() {
        Some("a GET with a body".to_owned())
    } else if token != Some(&format!("Bearer {TOKEN}")) {
        Some("missing or wrong token".to_owned())
    } else if answer.is_none() {
        Some(format!("unknown path {path}"))
    } else {
        None
    };
    log.lock().unwrap().push(Seen {
        method,
        path,
        query,
        fault: fault.clone(),
    });
    let (status, body) = match (fault, answer) {
        (None, Some(body)) => ("200 OK", body),
        (Some(fault), _) => ("404 Not Found", json!({ "message": fault })),
        (None, None) => unreachable!(),
    };
    let body = body.to_string();
    let used = log.lock().unwrap().len();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         X-RateLimit-Limit: 5000\r\nX-RateLimit-Remaining: {}\r\nX-RateLimit-Reset: 2000000000\r\n\
         X-RateLimit-Used: {used}\r\nX-RateLimit-Resource: core\r\nConnection: close\r\n\r\n{body}",
        body.len(),
        5000 - used,
    );
    let _ = socket.write_all(response.as_bytes());
    let _ = socket.flush();
}

/// A user object as Pushin sends one.
fn user(login: &str) -> Value {
    json!({
        "id": login.len(), "node_id": format!("user:{login}"), "login": login,
        "type": "User", "avatar_url": null, "html_url": format!("{WEB}/{login}"),
    })
}

fn repository(name: &str) -> Value {
    json!({
        "id": name.len(), "node_id": format!("repo:{name}"),
        "name": name.rsplit('/').next(), "full_name": name,
        "owner": { "login": "demo-labs", "type": "Organization", "html_url": format!("{WEB}/demo-labs") },
        "private": false, "visibility": "public", "description": "Fictional demo data",
        "default_branch": "main", "html_url": format!("{WEB}/{name}"),
        "url": format!("{WEB}/api/v1/repos/{name}"),
    })
}

/// One fictional pull request and what its detail reads answer.
struct Pull {
    number: u64,
    title: &'static str,
    author: &'static str,
    draft: bool,
    branch: &'static str,
    /// The branch it targets: `main`, or another PR's branch (a tree).
    base: &'static str,
    labels: &'static [&'static str],
    /// "success", "failure" or "" for no CI.
    ci: &'static str,
    /// (reviewer, state)
    reviews: &'static [(&'static str, &'static str)],
    /// (commenter, path, resolved)
    comments: &'static [(&'static str, &'static str, bool)],
    updated: &'static str,
}

const PULLS: [Pull; 7] = [
    Pull {
        number: 12,
        title: "Keep the last board while refreshing",
        author: ME,
        draft: false,
        branch: "keep-board",
        base: "main",
        labels: &["bug"],
        ci: "failure",
        reviews: &[],
        comments: &[("sam", "src/board.rs", false)],
        updated: "2026-12-10T11:00:00Z",
    },
    Pull {
        number: 11,
        title: "Show the sync age in the footer",
        author: ME,
        draft: false,
        branch: "sync-age",
        base: "keep-board",
        labels: &[],
        ci: "success",
        reviews: &[],
        comments: &[],
        updated: "2026-12-10T10:00:00Z",
    },
    Pull {
        number: 10,
        title: "Try a compact header",
        author: ME,
        draft: true,
        branch: "compact-header",
        base: "main",
        labels: &[],
        ci: "",
        reviews: &[],
        comments: &[],
        updated: "2026-12-10T09:00:00Z",
    },
    Pull {
        number: 9,
        title: "Add a Slovak greeting",
        author: ME,
        draft: false,
        branch: "slovak-greeting",
        base: "main",
        labels: &[],
        ci: "success",
        reviews: &[("sam", "APPROVED")],
        comments: &[],
        updated: "2026-12-10T08:00:00Z",
    },
    Pull {
        number: 8,
        title: "Read the token from the keychain",
        author: "sam",
        draft: false,
        branch: "keychain-token",
        base: "main",
        labels: &[],
        ci: "success",
        reviews: &[],
        comments: &[],
        updated: "2026-12-10T07:00:00Z",
    },
    Pull {
        number: 7,
        title: "Bump the chart colours",
        author: "alex",
        draft: false,
        branch: "chart-colours",
        base: "main",
        labels: &[],
        ci: "success",
        reviews: &[],
        comments: &[],
        updated: "2026-12-10T06:00:00Z",
    },
    Pull {
        number: 6,
        title: "Sketch the settings page",
        author: "alex",
        draft: true,
        branch: "settings-sketch",
        base: "main",
        labels: &[],
        ci: "",
        reviews: &[],
        comments: &[],
        updated: "2026-12-10T05:00:00Z",
    },
];

fn pull_json(pull: &Pull) -> Value {
    let n = pull.number;
    json!({
        "id": 100 + n, "node_id": format!("pull:{n}"), "number": n,
        "title": pull.title, "body": "Fictional demo data.", "state": "open",
        "draft": pull.draft, "merged": false,
        "created_at": "2026-12-01T09:00:00Z", "updated_at": pull.updated,
        "closed_at": null, "merged_at": null, "merge_commit_sha": null,
        "url": format!("{WEB}/api/v1/repos/{REPO}/pulls/{n}"),
        "html_url": format!("{WEB}/{REPO}/pulls/{n}"),
        "user": user(pull.author),
        "labels": pull.labels.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
        "base": { "ref": pull.base },
        "head": { "ref": pull.branch, "sha": null },
    })
}

fn status_json(pull: &Pull) -> Value {
    let sha = format!("{:040x}", pull.number);
    let statuses = if pull.ci.is_empty() {
        Vec::new()
    } else {
        vec![json!({
            "id": 400 + pull.number, "context": "ci / test", "state": pull.ci,
            "description": "CI", "created_at": "2026-12-10T06:00:00Z",
            "updated_at": "2026-12-10T06:05:00Z", "avatar_url": null,
            "target_url": format!("{WEB}/{REPO}/actions/runs/{}", 400 + pull.number),
        })]
    };
    json!({
        "sha": sha,
        "state": if pull.ci.is_empty() { "pending" } else { pull.ci },
        "total_count": statuses.len(),
        "statuses": statuses,
        "repository": repository(REPO),
    })
}

/// What the fixture answers for `path`, or `None` for a path it does not
/// know.
fn answer(path: &str, query: &[(String, String)]) -> Option<Value> {
    let param = |key: &str| {
        query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let later_page = param("page").is_some_and(|page| page != "1");
    let pull = |number: &str| PULLS.iter().find(|pull| pull.number.to_string() == number);
    let segments: Vec<&str> = path.split('/').collect();
    Some(match segments.as_slice() {
        ["user"] => user(ME),
        ["user", "repos"] => json!(if later_page {
            vec![]
        } else {
            vec![repository(REPO)]
        }),
        ["user", "orgs"] => json!(if later_page {
            vec![]
        } else {
            vec![json!({ "id": 10, "login": "demo-labs", "type": "Organization" })]
        }),
        ["orgs", "demo-labs", "repos"] => json!(if later_page {
            vec![]
        } else {
            ["demo-labs/atlas", "demo-labs/docs", "demo-labs/mobile"]
                .map(repository)
                .to_vec()
        }),
        ["notifications"] => json!(if later_page {
            vec![]
        } else {
            vec![json!({
                "id": 501, "reason": "review_requested", "unread": true,
                "updated_at": "2026-12-10T07:00:00Z",
                "html_url": format!("{WEB}/{REPO}/pulls/8"),
                "subject": {
                    "title": "Read the token from the keychain", "type": "PullRequest",
                    "url": format!("{WEB}/api/v1/repos/{REPO}/pulls/8"),
                },
                "repository": repository(REPO),
            })]
        }),
        ["repos", "demo-labs", "atlas", "pulls"] => {
            if later_page || param("state") != Some("open") {
                return Some(json!([]));
            }
            let creator = param("creator");
            json!(PULLS
                .iter()
                .filter(|pull| creator.is_none_or(|login| login == pull.author))
                .map(pull_json)
                .collect::<Vec<_>>())
        }
        ["repos", "demo-labs", "atlas", "pulls", n] => match n.parse().ok()? {
            number @ 101..=125 => {
                let mut closed = pull_json(&Pull { number, ..PULLS[0] });
                closed["state"] = json!("closed");
                closed
            }
            _ => pull_json(pull(n)?),
        },
        ["repos", "demo-labs", "atlas", "pulls", n, "reviews"] => {
            let pull = pull(n)?;
            json!(if later_page {
                vec![]
            } else {
                pull.reviews
                    .iter()
                    .enumerate()
                    .map(|(i, (login, state))| {
                        json!({
                            "id": 200 + i, "state": state, "body": null,
                            "submitted_at": "2026-12-10T07:30:00Z",
                            "commit_id": format!("{:040x}", pull.number),
                            "user": user(login),
                        })
                    })
                    .collect::<Vec<_>>()
            })
        }
        ["repos", "demo-labs", "atlas", "pulls", n, "comments"] => {
            let pull = pull(n)?;
            json!(if later_page {
                vec![]
            } else {
                pull.comments
                    .iter()
                    .enumerate()
                    .map(|(i, (login, file, resolved))| {
                        json!({
                            "id": 300 + i, "body": "What happens on a failed refresh?",
                            "created_at": "2026-12-10T09:00:00Z",
                            "updated_at": "2026-12-10T09:00:00Z",
                            "in_reply_to_id": null, "resolved": resolved, "path": file,
                            "line": 12, "side": "RIGHT", "user": user(login),
                            "html_url": format!("{WEB}/{REPO}/pulls/{}#comment-{}", pull.number, 300 + i),
                        })
                    })
                    .collect::<Vec<_>>()
            })
        }
        ["repos", "demo-labs", "atlas", "commits", branch, "status"] => {
            status_json(PULLS.iter().find(|pull| pull.branch == *branch)?)
        }
        _ => return None,
    })
}

// --- The app ---------------------------------------------------------------

struct Board {
    cx: HeadlessAppContext,
    any: AnyWindowHandle,
    state: gpui::Entity<crate::state::AppState>,
    root: gpui::Entity<crate::app::RootView>,
    table: gpui::Entity<gpui_component::table::TableState<crate::table::BoardTableDelegate>>,
    home: PathBuf,
}

/// `top`: more top-level lines, ahead of the tables.
fn config(theme: &str, host: &str, scope: &str, top: &str) -> String {
    format!(
        r#"repo = "{REPO}"
scope = "{scope}"
{top}
refresh_secs = 300
theme = "{theme}"
colors = "classic"
skin = "classic"
view = "authored"
automatic_update_checks = false

[sort]
review = "smallest"

[auth]
provider = "pushin"
host = "{host}"
store = "file"
"#
    )
}

fn boot(theme: &str, fixture: &Fixture, scope: &str) -> Board {
    boot_with(theme, fixture, scope, "")
}

fn boot_with(theme: &str, fixture: &Fixture, scope: &str, top: &str) -> Board {
    let home = isolate(&config(theme, &fixture.host(), scope, top));
    // The board is the fixture's alone: no demo watches or snoozes.
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    for key in [
        "PRMARMOT_HOST",
        "PRMARMOT_AUTH",
        "PRMARMOT_GITLAB_TOKEN",
        "GH_HOST",
    ] {
        std::env::remove_var(key);
    }
    // Made up, set only in this process; never a real token.
    std::env::set_var("PRMARMOT_PUSHIN_TOKEN", TOKEN);
    crate::open::SHOTS_OPENED.with(|opened| opened.borrow_mut().clear());
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    assert_eq!(
        settings.provider,
        prmarmot_local::config::ProviderKind::Pushin
    );
    assert_eq!(settings.host, fixture.host());
    // A file under the isolated home, never the keychain.
    assert_eq!(settings.store, prmarmot_local::auth::StoreKind::File);
    let boot = crate::Boot::read(&file, warnings, settings, None, None);
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(boot.look());
        cx.set_reduce_motion(true);
    });
    let mut state = None;
    let window = cx
        .open_window(size(px(W), px(H)), |window, cx| {
            let (root, board) = boot.open(window, cx);
            state = Some(board);
            root
        })
        .expect("headless window");
    let state = state.expect("board state");
    let root = crate::app::SHOTS_ROOT
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's view");
    let table = crate::table::SHOTS_TABLE
        .with(|slot| slot.borrow().clone())
        .and_then(|weak| weak.upgrade())
        .expect("the board's table");
    Board {
        cx,
        any: window.into(),
        state,
        root,
        table,
        home,
    }
}

impl Board {
    fn draw(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            })
            .expect("draw");
        self.cx.run_until_parked();
    }

    /// Waits until `mode` has loaded rows from the fixture.
    fn loaded(&mut self, mode: Mode) {
        let state = self.state.clone();
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            let board = state.read(cx);
            board.mode == mode && board.last_synced.is_some() && !board.syncing()
        });
        self.draw();
    }

    fn act(&mut self, action: Box<dyn gpui::Action>) -> bool {
        self.cx
            .update_window(self.any, |_, window, cx| window.dispatch_action(action, cx))
            .expect("dispatch");
        self.cx.run_until_parked();
        self.cx
            .update_window(self.any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.has_active_dialog(cx)
            })
            .expect("dialog state")
    }

    fn close_dialog(&mut self) {
        self.cx
            .update_window(self.any, |_, window, cx| {
                use gpui_component::WindowExt as _;
                window.close_dialog(cx)
            })
            .expect("close");
        self.cx.run_until_parked();
    }

    fn key(&mut self, key: &str) {
        let keystroke = Keystroke {
            modifiers: Default::default(),
            key: key.into(),
            // A named key (escape) types nothing.
            key_char: (key.chars().count() == 1).then(|| key.into()),
        };
        self.cx
            .update_window(self.any, |_, window, cx| {
                window.dispatch_keystroke(keystroke, cx);
            })
            .expect("key");
        self.cx.run_until_parked();
    }

    /// Select the row for `number` and give the board the keyboard, as a
    /// click on it does.
    fn select(&mut self, number: u64) {
        let table = self.table.clone();
        self.cx
            .update_window(self.any, |_, window, cx| {
                let ix = table
                    .read(cx)
                    .delegate()
                    .shots_pr_rows()
                    .into_iter()
                    .find(|&ix| {
                        table
                            .read(cx)
                            .delegate()
                            .row(ix)
                            .is_some_and(|row| row.number == number)
                    })
                    .expect("the row is on the board");
                table.update(cx, |table, cx| table.set_selected_row(ix, cx));
                table.focus_handle(cx).focus(window, cx);
            })
            .expect("select");
        self.cx.run_until_parked();
    }

    /// The numbers on the board, in display order, and each row's links.
    fn rows(&mut self) -> Vec<(u64, Vec<String>)> {
        let table = self.table.clone();
        self.cx.update(|cx| {
            let delegate = table.read(cx).delegate();
            delegate
                .shots_pr_rows()
                .into_iter()
                .filter_map(|ix| delegate.row(ix))
                .map(|row| {
                    let mut links = vec![row.url.clone()];
                    links.extend(row.failed_checks.iter().filter_map(|c| c.url.clone()));
                    links.extend(row.issue_url.clone());
                    (row.number, links)
                })
                .collect()
        })
    }

    fn headers(&mut self) -> Vec<String> {
        let table = self.table.clone();
        self.cx
            .update(|cx| table.read(cx).delegate().shots_header_labels())
    }

    /// Draw once with the drawn-controls record cleared, and return it.
    fn drawn(&mut self) -> std::collections::BTreeSet<&'static str> {
        crate::app::SHOTS_DRAWN.with(|drawn| drawn.borrow_mut().clear());
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
        self.draw();
        let mut drawn = crate::app::SHOTS_DRAWN.with(|drawn| drawn.borrow().clone());
        drawn.extend(
            crate::app::SHOTS_BOUNDS.with(|map| map.borrow().keys().copied().collect::<Vec<_>>()),
        );
        drawn
    }

    /// The Review column's spoken text for the row numbered `number`.
    fn review_cell(&mut self, number: u64) -> String {
        let table = self.table.clone();
        self.cx.update(|cx| {
            let delegate = table.read(cx).delegate();
            let column = delegate
                .shots_column_names(cx)
                .iter()
                .position(|name| name == "Review")
                .expect("a Review column");
            let ix = delegate
                .shots_pr_rows()
                .into_iter()
                .find(|&ix| delegate.row(ix).is_some_and(|row| row.number == number))
                .expect("the row is on the board");
            delegate.cell_text(ix, column).unwrap_or_default()
        })
    }

    /// Open the picker drawn under `probe` with a click, and let it settle.
    fn open_picker(&mut self, probe: &'static str) {
        let at = crate::app::SHOTS_BOUNDS
            .with(|map| map.borrow().get(probe).copied())
            .expect("the picker was drawn")
            .center();
        click(&mut self.cx, self.any, at);
        for _ in 0..12 {
            self.draw();
            self.cx.advance_clock(Duration::from_millis(250));
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn opened(&self) -> Vec<String> {
        crate::open::SHOTS_OPENED.with(|opened| opened.borrow().clone())
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Every link a row would open names its own pull request on Pushin's web
/// host, with `/pulls/` and the row's number, or its CI run there.
fn assert_pushin_links(rows: &[(u64, Vec<String>)]) {
    for (number, links) in rows {
        assert_eq!(links[0], format!("{WEB}/{REPO}/pulls/{number}"));
        for link in links {
            assert!(link.starts_with(&format!("{WEB}/{REPO}/")), "{link}");
            assert!(!link.contains("github"), "{link}");
            assert!(!link.contains("/pull/"), "GitHub's path: {link}");
        }
    }
}

fn pushin_board(theme: &str) {
    let fixture = Fixture::start();
    let mut board = boot(theme, &fixture, "repo");
    board.loaded(Mode::Authored);

    // Connected through the configured host, as Pushin, signed in as the
    // fixture's user.
    let (name, noun, setup, me, host, error) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (
            state.transport.display_name(),
            state.transport.noun(),
            state.setup.clone(),
            state.me.clone(),
            state
                .reading
                .as_ref()
                .map(|reading| reading.namespace().host.clone()),
            state.error.clone(),
        )
    });
    assert_eq!(name, "Pushin");
    assert_eq!(noun.short(), "PR");
    assert_eq!(setup, SetupStatus::Ready);
    assert_eq!(me.as_deref(), Some(ME));
    assert_eq!(host.as_deref(), Some(fixture.host().as_str()));
    assert_eq!(error, None);

    // My PRs: the viewer's four, each linking to Pushin's page for it.
    let rows = board.rows();
    println!("shots: pushin mine {rows:?} {:?}", board.headers());
    let mut numbers: Vec<u64> = rows.iter().map(|(n, _)| *n).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, [9, 10, 11, 12]);
    assert_pushin_links(&rows);
    // #11 targets #12's branch, so the two draw as a branch tree.
    let headers = board.headers();
    assert!(
        headers
            .iter()
            .any(|label| label.starts_with("Branch tree #12")),
        "{headers:?}"
    );
    let columns = board
        .cx
        .update(|cx| board.table.read(cx).delegate().shots_column_names(cx));
    assert!(columns.iter().any(|c| c == "PR"), "{columns:?}");
    assert!(!columns.iter().any(|c| c == "MR"), "{columns:?}");
    // Ruling 2: no Stale or Agents pill, Approved and Snoozed stay.
    let drawn = board.drawn();
    assert!(!drawn.contains("stale-filter"), "{drawn:?}");
    assert!(!drawn.contains("agent-filter"), "{drawn:?}");
    // Ruling 4: a real review stays as it was; nobody asked is a dash whose
    // reason is spoken.
    assert_eq!(board.review_cell(9), "sam approved");
    assert_eq!(
        board.review_cell(11),
        "Reviewer requests unavailable from Pushin"
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-board-mine-{theme}"),
    );

    // o opens the selected row in the browser; y copies the same link.
    board.select(12);
    board.key("o");
    assert_eq!(
        board.opened().last().map(String::as_str),
        Some(format!("{WEB}/{REPO}/pulls/12").as_str())
    );
    board.key("y");
    let copied = board
        .cx
        .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied, Some(format!("{WEB}/{REPO}/pulls/12")));
    // The same row's menu: Pushin reads neither changes nor descriptions,
    // so neither Read changes nor Read overview is offered.
    let table = board.table.clone();
    let menu: Vec<String> = board.cx.update(|cx| {
        let delegate = table.read(cx).delegate();
        let row = delegate
            .shots_pr_rows()
            .into_iter()
            .filter_map(|ix| delegate.row(ix))
            .find(|row| row.number == 12)
            .expect("#12")
            .clone();
        delegate
            .row_actions(&row)
            .0
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    });
    assert!(menu.iter().any(|l| l == "Show details"), "{menu:?}");
    assert!(
        !menu
            .iter()
            .any(|l| l == "Read changes" || l == prmarmot_core::reader::description::READ_OVERVIEW),
        "{menu:?}"
    );

    // Details for the failing row.
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, _, cx| {
            root.update(cx, |app, cx| app.shots_open_details(cx))
        })
        .expect("details");
    board.draw();
    // Ruling 4: Details names the provider that cannot see the requests.
    let detail = crate::app::SHOTS_DETAIL.with(|drawn| drawn.borrow().clone());
    assert!(
        detail.contains(&(
            Some("Requested reviewers"),
            "unavailable from Pushin".to_owned()
        )),
        "{detail:?}"
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-board-details-{theme}"),
    );
    // Close Details again (Escape, as a person would).
    let _ = board.act(Box::new(crate::app::CloseDetails));

    // Review queue: the requested one and the one available.
    assert!(!board.act(Box::new(crate::app::ShowReviewQueue)));
    board.loaded(Mode::Review);
    let rows = board.rows();
    println!("shots: pushin review {rows:?} {:?}", board.headers());
    let numbers: Vec<u64> = rows.iter().map(|(n, _)| *n).collect();
    assert_eq!(numbers.len(), 2, "{numbers:?}");
    assert!(numbers.contains(&8) && numbers.contains(&7), "{numbers:?}");
    assert_pushin_links(&rows);
    // Ruling 3: the section nobody reviewed is "Available to review"; the
    // notification section keeps its name.
    assert_eq!(
        board.headers(),
        ["Review-request notifications", "Available to review"]
    );
    // Ruling 2: no Smallest first; the saved one reads as the default order
    // and stays saved.
    let drawn = board.drawn();
    assert!(!drawn.contains("smallest-first"), "{drawn:?}");
    let (sort, offers) = board.cx.update(|cx| {
        let app = board.root.read(cx);
        (app.sort_here(board.state.read(cx)), app.offers(cx))
    });
    assert_eq!(sort, prmarmot_core::layout::Sort::Wait);
    assert!(!offers.smallest && !offers.stale && !offers.agents && !offers.conflict);
    let saved =
        std::fs::read_to_string(board.home.join("prmarmot/config.toml")).expect("the config file");
    assert!(saved.contains("review = \"smallest\""), "{saved}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-board-review-{theme}"),
    );

    // All open: every open pull request.
    assert!(!board.act(Box::new(crate::app::ShowAllOpen)));
    board.loaded(Mode::AllOpen);
    let rows = board.rows();
    println!("shots: pushin all {rows:?} {:?}", board.headers());
    assert_eq!(rows.len(), PULLS.len());
    assert_pushin_links(&rows);
    // Ruling 3 and 4 in All open too (the Review queue has no Review column).
    assert!(board.headers().iter().any(|h| h == "Available to review"));
    assert!(!board.headers().iter().any(|h| h == "No submitted review"));
    assert_eq!(
        board.review_cell(7),
        "Reviewer requests unavailable from Pushin"
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-board-all-{theme}"),
    );

    board.select(12);
    let _ = board.act(Box::new(crate::app::ReadChanges));
    let reader = board.cx.update(|cx| root.read(cx).shots_reader());
    assert!(reader.is_none(), "Read changes opens no reader on Pushin");
    // Pushin serves no descriptions: `i` and the View menu's overview
    // entry open nothing.
    let menu = board
        .cx
        .update(|cx| root.read(cx).shots_menu_offers_overview());
    assert_eq!(menu, Some(false), "no overview entry on Pushin");
    board.key("i");
    let _ = board.act(Box::new(crate::app::ReadOverview));
    let page = board.cx.update(|cx| root.read(cx).shots_overview_open());
    assert!(page.is_none(), "no overview on Pushin");

    // What Pushin cannot do: Open PR… is not offered beside Search, the
    // menu bar has it disabled, ⌘O opens nothing, and Read changes opens no
    // reader.
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_search("", window, cx))
        })
        .expect("search");
    board.draw();
    let (offered, menu) = board.cx.update(|cx| {
        let app = root.read(cx);
        (app.shots_opens_links(cx), app.shots_menu_offers_open())
    });
    assert!(!offered, "Open PR… is not offered on Pushin");
    assert_eq!(menu, Some(false));
    assert!(!board.act(Box::new(crate::app::OpenPr)), "⌘O opens nothing");
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-search-without-open-pr-{theme}"),
    );
    board.key("escape");
    board.select(12);

    // The shortcut sheet.
    assert!(board.act(Box::new(crate::app::ShowShortcuts)), "the sheet");
    board.draw();
    // Ruling 2: the sheet teaches only grammar Pushin can serve; drafts keep
    // their half of the mixed row.
    let sheet = crate::app::SHOTS_SHEET.with(|sheet| sheet.borrow().clone());
    assert!(
        !sheet
            .iter()
            .any(|(section, _, _)| *section == Some("Reader")),
        "Pushin has no reader: {sheet:?}"
    );
    for gone in ["is:stale", "is:agent", "is:human", "is:conflict"] {
        assert!(
            !sheet.iter().any(|(_, _, keys)| keys.contains(gone)),
            "{gone}: {sheet:?}"
        );
    }
    assert!(sheet
        .iter()
        .any(|(_, what, keys)| what == "Search drafts" && keys == "is:draft"));
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-shortcuts-{theme}"),
    );
    // The rest of the list, scrolled as a wheel does.
    let wheel = gpui::PlatformInput::Scroll(gpui::ScrollEvent {
        position: gpui::point(px(W / 2.), px(H / 2.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-4000.))),
        ..Default::default()
    });
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            window.dispatch_event(wheel, cx);
        })
        .expect("scroll");
    for _ in 0..6 {
        board.draw();
        board.cx.advance_clock(Duration::from_millis(100));
    }
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-shortcuts-end-{theme}"),
    );
    board.close_dialog();

    // The repository picker, after discovery through the fixture.
    let root_read = root.clone();
    settle(&mut board.cx, Duration::from_secs(20), |cx| {
        let app = root_read.read(cx);
        !app.shots_discovery().0
            && app.shots_repo_outline(cx).last().is_some_and(|(title, _)| {
                title
                    .as_deref()
                    .is_some_and(|t| t.ends_with("repositories"))
            })
    });
    let outline = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    println!("shots: pushin picker {outline:?}");
    assert!(outline
        .iter()
        .any(|(_, rows)| rows.iter().any(|row| row == "demo-labs/mobile")));
    // Ruling 1: no All repositories; the list starts with the repositories.
    assert_eq!(
        outline[0],
        (
            Some("Repositories".to_owned()),
            vec![
                "demo-labs/atlas".to_owned(),
                "demo-labs/docs".to_owned(),
                "demo-labs/mobile".to_owned()
            ]
        )
    );
    assert!(!outline
        .iter()
        .any(|(_, rows)| rows.iter().any(|row| row.starts_with("All "))));
    board.draw();
    board.open_picker("repo-picker");
    shoot(&mut board.cx, board.any, &format!("pushin-picker-{theme}"));
    board.key("escape");

    // Settings offer nothing the provider cannot serve and name the
    // requested section as the board does.
    // Settings reads its own copy of the config on opening. Give that copy
    // a stable host for the pictures, leaving the live connector alone.
    let file = board.home.join("prmarmot/config.toml");
    std::fs::write(&file, config(theme, PICTURE_HOST, "repo", "")).unwrap();
    assert!(board.act(Box::new(crate::app::OpenSettings)), "Settings");
    std::fs::write(file, config(theme, &fixture.host(), "repo", "")).unwrap();
    let drawn = board.drawn();
    println!("shots: pushin settings drew {drawn:?}");
    assert!(!drawn.contains("reviewer-suggestions"));
    assert!(drawn.contains("Review-request notifications"));
    assert!(!drawn.contains("Requested from you"));
    assert!(drawn.contains("Available to review"));
    // No Involving me view on a provider that shows one repository at a
    // time, and no Reading changes where no reader opens.
    assert!(drawn.contains("Review queue, All open"));
    assert!(drawn.contains("My PRs, All open"));
    assert!(!drawn.iter().any(|key| key.contains("Involving me")));
    assert!(!drawn.iter().any(|key| key.starts_with("reading-")));
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-settings-{theme}"),
    );
    for (row, name) in [("refresh", "fields"), ("sections", "sections")] {
        let settings = board
            .cx
            .update(|cx| root.read(cx).shots_settings_view())
            .expect("the Settings view");
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                settings.update(cx, |view, cx| view.shots_focus(row, window, cx));
            })
            .expect("focus");
        board.cx.run_until_parked();
        board.draw();
        shoot(
            &mut board.cx,
            board.any,
            &format!("pushin-settings-{name}-{theme}"),
        );
    }
    board.close_dialog();

    // Every link the app handed to the browser was Pushin's.
    let opened = board.opened();
    assert!(!opened.is_empty());
    for url in &opened {
        assert!(url.starts_with(&format!("{WEB}/{REPO}/pulls/")), "{url}");
    }

    // Only GETs the fixture knows, each with the made-up token.
    let seen = fixture.seen();
    let faults: Vec<_> = seen.iter().filter(|s| s.fault.is_some()).collect();
    assert!(faults.is_empty(), "{faults:#?}");
    assert!(seen.iter().all(|s| s.method == "GET"));
    let mut paths: Vec<String> = seen.iter().map(|s| s.path.clone()).collect();
    paths.sort();
    paths.dedup();
    println!("shots: pushin requests {} {paths:?}", seen.len());
    for s in &seen {
        if s.path == format!("repos/{REPO}/pulls") {
            assert!(s.query.iter().any(|(k, v)| k == "state" && v == "open"));
        }
    }
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_PUSHIN_TOKEN");
}

/// Every repository restored on Pushin, which shows one at a time (ruling
/// 1): the board asks for a repository, fetches no board, counts nothing,
/// fails nothing, and loads once one is chosen from its own picker.
fn pushin_choose(theme: &str) {
    let fixture = Fixture::start();
    let mut board = boot(theme, &fixture, "all");
    let state = board.state.clone();
    let root = board.root.clone();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        let app = root.read(cx);
        state.read(cx).awaits_repository()
            && !app.shots_discovery().0
            && app.shots_repo_outline(cx).len() > 1
    });
    // A refresh asked for anyway (r) still asks nothing.
    board.key("r");
    board.cx.advance_clock(Duration::from_secs(20));
    board.cx.run_until_parked();
    let drawn = board.drawn();
    let (error, synced, status) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (
            state.error_text(),
            state.last_synced,
            crate::app::chrome::SHOTS_STATUS.with(|slot| slot.borrow().clone()),
        )
    });
    assert_eq!(error, None);
    assert_eq!(synced, None);
    assert_eq!(status.as_deref(), Some(""), "no sync, failure or countdown");
    assert!(!drawn.contains("need-you"), "nothing counted: {drawn:?}");
    assert!(drawn.contains("choose-repository"), "{drawn:?}");
    let asked: Vec<String> = fixture
        .seen()
        .iter()
        .map(|s| s.path.clone())
        .filter(|path| path.contains("/pulls") || path == "notifications")
        .collect();
    assert!(asked.is_empty(), "no board before a repository: {asked:?}");
    let outline = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    assert!(!outline
        .iter()
        .any(|(_, rows)| rows.iter().any(|row| row.starts_with("All "))));
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-choose-repository-{theme}"),
    );
    // The board's button opens the picker; the first repository is chosen
    // with the keyboard.
    board.open_picker("choose-repository");
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-choose-repository-open-{theme}"),
    );
    board.key("down");
    board.key("enter");
    board.loaded(Mode::Authored);
    let (scope, rows) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (
            state.scope.repository().map(str::to_owned),
            state.rows.len(),
        )
    });
    assert_eq!(scope.as_deref(), Some(REPO));
    assert_eq!(rows, 4);
    // The header's picker names the repository chosen.
    let named = board
        .cx
        .update(|cx| board.root.read(cx).shots_picker_value(cx));
    assert_eq!(named.as_deref(), Some(REPO));
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-choose-repository-chosen-{theme}"),
    );
    let seen = fixture.seen();
    let faults: Vec<_> = seen.iter().filter(|s| s.fault.is_some()).collect();
    assert!(faults.is_empty(), "{faults:#?}");
    assert!(seen.iter().all(|s| s.method == "GET"));
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_PUSHIN_TOKEN");
}

/// `agent_authors` names alex: the Agents pill, its tooltip, the sheet's
/// line and `is:agent` are offered by the setting alone, where Pushin cannot
/// tell a bot; `is:human` still is not.
fn pushin_agents(theme: &str) {
    let fixture = Fixture::start();
    let mut board = boot_with(theme, &fixture, "repo", "agent_authors = [\"alex\"]\n");
    board.loaded(Mode::Authored);
    assert!(!board.act(Box::new(crate::app::ShowAllOpen)));
    board.loaded(Mode::AllOpen);
    let root = board.root.clone();
    let drawn = board.drawn();
    assert!(drawn.contains("agent-filter"), "{drawn:?}");
    assert!(!drawn.contains("stale-filter"), "{drawn:?}");
    let (offers, tooltip) = board.cx.update(|cx| {
        let app = root.read(cx);
        (app.offers(cx), app.shots_agent_tooltip(cx))
    });
    assert!(offers.agents && !offers.humans, "{offers:?}");
    assert_eq!(
        tooltip,
        "Show PRs whose author matches your agent_authors setting. The count includes all \
         loaded PRs, including those hidden by your search."
    );
    shoot(&mut board.cx, board.any, &format!("pushin-agents-{theme}"));

    // The sheet teaches is:agent by the setting, and no is:human.
    assert!(board.act(Box::new(crate::app::ShowShortcuts)), "the sheet");
    board.draw();
    let sheet = crate::app::SHOTS_SHEET.with(|sheet| sheet.borrow().clone());
    assert!(
        sheet.iter().any(|(_, what, keys)| what
            == "Search PRs whose author matches your agent_authors setting"
            && keys == "is:agent"),
        "{sheet:?}"
    );
    assert!(
        !sheet.iter().any(|(_, _, keys)| keys.contains("is:human")),
        "{sheet:?}"
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-agents-shortcuts-{theme}"),
    );
    board.close_dialog();

    // The pill keeps alex's pull requests alone and is not called
    // unavailable.
    let agent = |board: &mut Board| {
        let root = board.root.clone();
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.shots_quick_filters(&[crate::app::QuickFilter::Agent], window, cx)
                })
            })
            .expect("Agents");
        board.draw();
    };
    agent(&mut board);
    let mut numbers: Vec<u64> = board.rows().iter().map(|(n, _)| *n).collect();
    numbers.sort_unstable();
    let alex: Vec<u64> = PULLS
        .iter()
        .filter(|pull| pull.author == "alex")
        .map(|pull| pull.number)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(!alex.is_empty());
    assert_eq!(numbers, alex);
    let unavailable = board
        .cx
        .update(|cx| root.read(cx).shots_unavailable_terms(cx));
    assert!(unavailable.is_empty(), "{unavailable:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-agents-filtered-{theme}"),
    );
    agent(&mut board);

    // is:human matches nobody, and the board says why.
    board
        .cx
        .update_window(board.any, |_, window, cx| {
            root.update(cx, |app, cx| app.shots_search("is:human", window, cx))
        })
        .expect("search");
    board.draw();
    assert!(board.rows().is_empty(), "{:?}", board.rows());
    let (unavailable, empty) = board.cx.update(|cx| {
        let app = root.read(cx);
        (app.shots_unavailable_terms(cx), app.shots_no_match_text(cx))
    });
    assert_eq!(unavailable, ["is:human"]);
    assert!(empty.contains("is:human"), "{empty}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("pushin-agents-human-{theme}"),
    );
    let seen = fixture.seen();
    assert!(seen.iter().all(|s| s.method == "GET"));
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_PUSHIN_TOKEN");
}

#[test]
fn pushin_whole_path() {
    for theme in ["light", "dark"] {
        pushin_board(theme);
        pushin_choose(theme);
        pushin_agents(theme);
    }
}

#[test]
fn pushin_refresh_rotates_through_more_than_twenty_watches() {
    use prmarmot_local::attention_state::TrackedStatus;

    let fixture = Fixture::start();
    let mut board = boot("light", &fixture, "repo");
    board.loaded(Mode::Authored);
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(30), |cx| {
        state.read(cx).attention.is_some()
    });
    board.cx.update(|cx| {
        state.update(cx, |s, _| {
            let mut row = s.rows[0].clone();
            let attention = Arc::make_mut(s.attention.as_mut().unwrap());
            for number in 101..=125 {
                row.number = number;
                row.id = format!("pushin:{REPO}#{number}");
                row.url = format!("{WEB}/{REPO}/pulls/{number}");
                attention.toggle_watch(&row);
                attention.apply_tracked_status(&row.id, TrackedStatus::Closed);
            }
        });
    });

    let mut watched = std::collections::HashSet::new();
    for _ in 0..2 {
        let before = fixture.seen().len();
        board
            .cx
            .update(|cx| state.update(cx, |s, cx| s.refresh(cx)));
        board.loaded(Mode::Authored);
        board.cx.update(|cx| {
            let s = state.read(cx);
            assert_eq!(s.error, None);
            assert_eq!(s.tracked_total, 25);
            assert!(!s.truncated);
        });
        let seen = fixture.seen();
        assert!(seen.iter().all(|s| s.fault.is_none()));
        let turn: Vec<_> = (101..=125)
            .filter(|number| {
                let path = format!("repos/{REPO}/pulls/{number}");
                seen[before..].iter().any(|s| s.path == path)
            })
            .collect();
        assert_eq!(turn.len(), 20);
        watched.extend(turn);
    }
    assert_eq!(watched.len(), 25);
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_PUSHIN_TOKEN");
}

/// A saved filter with a term Pushin cannot answer is drawn unavailable and
/// applies nothing, not even its other terms; the footer says why. One
/// whose terms Pushin answers applies as on GitHub.
#[test]
fn pushin_saved_filter_with_an_unavailable_term() {
    const SAVED: &str = r#"saved_filters = [
  { name = "Stale bugs", query = "is:stale label:bug" },
  { name = "Ready to merge", query = "state:approved" },
]"#;
    for theme in ["light", "dark"] {
        let fixture = Fixture::start();
        let mut board = boot_with(theme, &fixture, "repo", SAVED);
        board.loaded(Mode::Authored);
        let root = board.root.clone();
        let buttons = board.cx.update(|cx| root.read(cx).shots_saved_buttons(cx));
        assert_eq!(buttons.len(), 2, "{buttons:?}");
        assert_eq!(buttons[0].unavailable, vec!["is:stale"]);
        assert!(buttons[1].unavailable.is_empty(), "{buttons:?}");
        let reason = prmarmot_core::saved_filter::unavailable_text(&buttons[0].unavailable)
            .expect("a reason");
        assert!(buttons[0].description.contains(&reason), "{buttons:?}");
        let before = board.cx.update(|cx| root.read(cx).shots_search_terms());
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_apply_saved(0, window, cx))
            })
            .expect("apply");
        board.draw();
        let (terms, feedback, applied) = board.cx.update(|cx| {
            let app = root.read(cx);
            (
                app.shots_search_terms(),
                app.shots_feedback(),
                app.shots_saved_buttons(cx).iter().any(|b| b.applied),
            )
        });
        assert_eq!(terms, before, "nothing applied, label:bug included");
        assert!(!applied);
        assert_eq!(feedback.as_deref(), Some(reason.as_str()));
        shoot(
            &mut board.cx,
            board.any,
            &format!("pushin-saved-unavailable-{theme}"),
        );
        board
            .cx
            .update_window(board.any, |_, window, cx| {
                root.update(cx, |app, cx| app.shots_apply_saved(1, window, cx))
            })
            .expect("apply");
        board.draw();
        let terms = board.cx.update(|cx| root.read(cx).shots_search_terms());
        assert_eq!(terms.1, vec!["state:approved".to_owned()]);
        assert!(fixture.seen().iter().all(|s| s.method == "GET"));
        board.finish();
        fixture.stop();
    }
    std::env::remove_var("PRMARMOT_PUSHIN_TOKEN");
}

fn click(cx: &mut HeadlessAppContext, any: AnyWindowHandle, at: gpui::Point<gpui::Pixels>) {
    for input in [
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        }),
    ] {
        cx.update_window(any, |_, window, cx| {
            window.dispatch_event(input, cx);
        })
        .expect("click");
        cx.run_until_parked();
    }
}
