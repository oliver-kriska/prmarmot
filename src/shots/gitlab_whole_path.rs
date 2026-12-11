//! A GitLab configuration from boot to board, reader and Open MR…, through
//! the app's own connector: `[auth] provider = "gitlab"` with the host set to
//! a fixture server on loopback (GitLab's transport already speaks plain HTTP
//! to a `127.0.0.1:<port>` host), and a made-up token set only in this
//! process, so the session is the token path, not `glab`. The server answers
//! hand-written, fictional demo-labs data in the shape of GitLab's GraphQL
//! and REST answers (the reader's merge request, diff and threads are the
//! existing demo files under scripts/demo/reader), reads each whole request
//! before answering, and records every request: a mutation, a GraphQL POST
//! that is not a query, any method but a GraphQL POST or a REST GET, a path
//! or query it does not know, or a missing or wrong token fails the test.
//! Nothing reaches a network.
//!
//! The fixture's `webUrl`s name the configured host, as a GitLab server's
//! own answers name its external URL, so a link a row opens and a link Open
//! MR… builds can be compared.
//!
//! Drawn, light and dark at 1440×860: My MRs, Details, Review queue and All
//! open for one project; the reader opened from a row by keyboard; Open MR…
//! with a link and with a reference; the project picker; My MRs, Review
//! queue and All open for all projects.
//!
//!     cargo test -p prmarmot --features shots shots::gitlab_whole_path -- --test-threads=1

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
const TOKEN: &str = "gitlab-scene-token-not-a-secret";
const ME: &str = "robin";
const ATLAS: &str = "demo-labs/platform/atlas";
const DOCS: &str = "demo-labs/docs";
/// What project discovery lists, newest activity first.
const PROJECTS: [&str; 3] = [ATLAS, DOCS, "demo-labs/mobile"];

// --- The fixture -----------------------------------------------------------

/// One request as the fixture read it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    /// The path, or for GraphQL the operation's first words.
    what: String,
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
                std::thread::spawn(move || serve(socket, port, &log));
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

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// The request line, the headers, then `Content-Length` bytes of body: the
/// whole request, before anything is answered.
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
        if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" {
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

/// The web base every link names: the configured host, as GitLab's own
/// answers name its external URL.
fn web(port: u16) -> String {
    format!("https://127.0.0.1:{port}")
}

enum Answer {
    Json(Value),
    Text(String),
}

fn serve(mut socket: TcpStream, port: u16, log: &Mutex<Vec<Seen>>) {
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
    let token = headers
        .iter()
        .find(|(key, _)| key == "authorization")
        .map(|(_, value)| value.clone());
    let (what, answer, fault) = match (method.as_str(), path) {
        ("POST", "/api/graphql") => {
            let request: Option<Value> = serde_json::from_slice(&body).ok();
            let text = request
                .as_ref()
                .and_then(|r| r["query"].as_str())
                .unwrap_or_default()
                .to_owned();
            let vars = request
                .as_ref()
                .map(|r| r["variables"].clone())
                .unwrap_or(Value::Null);
            let what = text
                .split(['(', '{'])
                .next()
                .unwrap_or("")
                .trim()
                .to_owned();
            let fault = if !text.trim_start().starts_with("query") {
                Some(format!("not a query: {what}"))
            } else if text.contains("mutation") {
                Some("a mutation inside a query".to_owned())
            } else {
                None
            };
            let answer = graphql(&text, &vars, port).map(Answer::Json);
            (what, answer, fault)
        }
        ("GET", path) if path.starts_with("/api/v4/") => {
            let fault = (!body.is_empty()).then(|| "a GET with a body".to_owned());
            (
                path.to_owned(),
                rest(&path["/api/v4/".len()..], &query, port),
                fault,
            )
        }
        (method, path) => (
            path.to_owned(),
            None,
            Some(format!(
                "{method} {path}: only GraphQL queries and REST GETs"
            )),
        ),
    };
    let fault = fault
        .or_else(|| {
            (token.as_deref() != Some(&format!("Bearer {TOKEN}")))
                .then(|| "missing or wrong token".to_owned())
        })
        .or_else(|| answer.is_none().then(|| format!("unknown request {what}")));
    log.lock().unwrap().push(Seen {
        method: method.clone(),
        what,
        fault: fault.clone(),
    });
    let (status, kind, body) = match (fault, answer) {
        (None, Some(Answer::Json(body))) => ("200 OK", "application/json", body.to_string()),
        (None, Some(Answer::Text(text))) => ("200 OK", "text/plain", text),
        (Some(fault), _) => (
            "404 Not Found",
            "application/json",
            json!({ "message": fault }).to_string(),
        ),
        (None, None) => unreachable!(),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         X-Next-Page: \r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    let _ = socket.write_all(response.as_bytes());
    let _ = socket.flush();
}

/// One fictional merge request.
struct Mr {
    project: &'static str,
    iid: u64,
    title: &'static str,
    author: &'static str,
    draft: bool,
    /// The head pipeline's status, `None` for no pipeline.
    ci: Option<&'static str>,
    /// A failed job, linked from the row's check chip.
    failed_job: bool,
    /// (reviewer, review state)
    reviewers: &'static [(&'static str, &'static str)],
    approved_by: &'static [&'static str],
    /// (resolvable, resolved) discussions.
    threads: (u64, u64),
    updated: &'static str,
}

const MRS: [Mr; 7] = [
    Mr {
        project: ATLAS,
        iid: 12,
        title: "Keep the picker's words with the count",
        author: ME,
        draft: false,
        ci: Some("FAILED"),
        failed_job: true,
        reviewers: &[("sam", "UNREVIEWED")],
        approved_by: &[],
        threads: (2, 1),
        updated: "2026-12-10T11:00:00Z",
    },
    Mr {
        project: ATLAS,
        iid: 9,
        title: "Name a merge request by its project",
        author: ME,
        draft: false,
        ci: Some("SUCCESS"),
        failed_job: false,
        reviewers: &[("lee", "APPROVED")],
        approved_by: &["lee"],
        threads: (0, 0),
        updated: "2026-12-10T10:00:00Z",
    },
    Mr {
        project: ATLAS,
        iid: 10,
        title: "Try a compact header",
        author: ME,
        draft: true,
        ci: None,
        failed_job: false,
        reviewers: &[],
        approved_by: &[],
        threads: (0, 0),
        updated: "2026-12-10T09:00:00Z",
    },
    Mr {
        project: ATLAS,
        iid: 7,
        title: "Group the board by whose turn it is",
        author: "sam",
        draft: false,
        ci: Some("SUCCESS"),
        failed_job: false,
        reviewers: &[(ME, "UNREVIEWED")],
        approved_by: &[],
        threads: (1, 0),
        updated: "2026-12-10T08:00:00Z",
    },
    Mr {
        project: ATLAS,
        iid: 8,
        title: "Bump the chart colours",
        author: "alex",
        draft: false,
        ci: Some("SUCCESS"),
        failed_job: false,
        reviewers: &[],
        approved_by: &[],
        threads: (0, 0),
        updated: "2026-12-10T07:00:00Z",
    },
    Mr {
        project: DOCS,
        iid: 3,
        title: "Explain merge trains in the guide",
        author: ME,
        draft: false,
        ci: Some("SUCCESS"),
        failed_job: false,
        reviewers: &[("alex", "UNREVIEWED")],
        approved_by: &[],
        threads: (0, 0),
        updated: "2026-12-10T06:00:00Z",
    },
    Mr {
        project: DOCS,
        iid: 4,
        title: "Fix the install page's links",
        author: "lee",
        draft: false,
        ci: Some("SUCCESS"),
        failed_job: false,
        reviewers: &[(ME, "UNREVIEWED")],
        approved_by: &[],
        threads: (0, 0),
        updated: "2026-12-10T05:00:00Z",
    },
];

fn gid(mr: &Mr) -> String {
    let base = if mr.project == ATLAS { 4200 } else { 5200 };
    format!("gid://gitlab/MergeRequest/{}", base + mr.iid)
}

/// The merge request as the board's `Facts` fragment selects it.
fn facts(mr: &Mr, port: u16) -> Value {
    let user = |name: &str| json!({ "username": name, "bot": false });
    let approved = !mr.approved_by.is_empty();
    // !7's head is the reader demo's, so the reader sees the same head.
    let head = if mr.project == ATLAS && mr.iid == 7 {
        "b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8".to_owned()
    } else {
        format!("{:040x}", mr.iid)
    };
    let pipeline = mr.ci.map(|status| {
        let jobs: Vec<Value> = if mr.failed_job {
            vec![json!({
                "name": "test: unit",
                "webPath": format!("/{}/-/jobs/812", mr.project),
                "allowFailure": false,
            })]
        } else {
            Vec::new()
        };
        json!({ "status": status, "jobs": { "nodes": jobs } })
    });
    json!({
        "id": gid(mr), "iid": mr.iid.to_string(), "state": "opened", "title": mr.title,
        "webUrl": format!("{}/{}/-/merge_requests/{}", web(port), mr.project, mr.iid),
        "draft": mr.draft, "createdAt": "2026-12-01T09:00:00Z", "updatedAt": mr.updated,
        "project": { "fullPath": mr.project }, "sourceProject": { "fullPath": mr.project },
        "sourceBranch": format!("part/{}", mr.iid), "targetBranch": "main",
        "diffHeadSha": head, "author": user(mr.author),
        "detailedMergeStatus": if mr.draft {
            "DRAFT_STATUS"
        } else if approved {
            "MERGEABLE"
        } else {
            "NOT_APPROVED"
        },
        "conflicts": false, "approved": approved,
        "approvedBy": { "nodes": mr.approved_by.iter().map(|n| user(n)).collect::<Vec<_>>() },
        "labels": { "nodes": [] },
        "headPipeline": pipeline,
        "reviewers": { "nodes": mr.reviewers.iter().map(|(name, state)| json!({
            "username": name, "bot": false,
            "mergeRequestInteraction": { "reviewState": state, "updatedAt": "2026-12-09T10:00:00Z" },
        })).collect::<Vec<_>>() },
        "stack": null,
        "resolvableDiscussionsCount": mr.threads.0, "resolvedDiscussionsCount": mr.threads.1,
        "approvalsRequired": 1, "approvalsLeft": if approved { 0 } else { 1 },
        "changeRequesters": { "nodes": [] },
    })
}

fn page(rows: Vec<Value>) -> Value {
    json!({ "data": { "scope": { "prs": {
        "count": rows.len(), "nodes": rows,
        "pageInfo": { "hasNextPage": false, "endCursor": null },
    } } } })
}

/// Every `idN` variable, as the alias batches (`mrN`) name them.
fn aliases(vars: &Value) -> Vec<(String, String)> {
    vars.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let n = key.strip_prefix("id")?;
            n.parse::<usize>().ok()?;
            Some((format!("mr{n}"), value.as_str()?.to_owned()))
        })
        .collect()
}

/// What the fixture answers for one GraphQL query, or `None` for a query it
/// does not know.
fn graphql(text: &str, vars: &Value, port: u16) -> Option<Value> {
    let var = |key: &str| vars[key].as_str();
    let metadata = json!({ "version": "19.7.0", "enterprise": true });
    let op = text.split(['(', '{']).next().unwrap_or("").trim();
    Some(match op {
        "query GitlabViewer" => {
            json!({ "data": { "currentUser": { "username": ME }, "metadata": metadata } })
        }
        "query GitlabVersion" => json!({ "data": { "metadata": metadata } }),
        "query GitlabProjects" => json!({ "data": {
            "currentUser": { "username": ME },
            "projects": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": PROJECTS.iter().map(|p| json!({ "fullPath": p })).collect::<Vec<_>>(),
            },
        } }),
        "query GitlabAuthored"
        | "query GitlabRequested"
        | "query GitlabAvailable"
        | "query GitlabAllOpen" => {
            if var("after").is_some() {
                return None; // one page holds every row
            }
            let path = var("path");
            if path.is_some_and(|p| !PROJECTS.contains(&p)) {
                return None;
            }
            if path.is_none() && !matches!(op, "query GitlabAuthored" | "query GitlabRequested") {
                return None; // GitLab has no all-projects connection for these
            }
            // A project's searches name the viewer; GitLab's own
            // all-projects connections are the viewer's already.
            if path.is_some() && op != "query GitlabAllOpen" && var("me") != Some(ME) {
                return None;
            }
            let rows = MRS
                .iter()
                .filter(|mr| path.is_none_or(|p| mr.project == p))
                .filter(|mr| match op {
                    "query GitlabAuthored" => mr.author == ME,
                    "query GitlabRequested" => mr.reviewers.iter().any(|(r, _)| *r == ME),
                    "query GitlabAvailable" => {
                        !mr.draft && mr.reviewers.is_empty() && mr.author != ME
                    }
                    _ => var("author").is_none_or(|a| mr.author == a),
                })
                .map(|mr| facts(mr, port))
                .collect();
            page(rows)
        }
        "query GitlabSize" => {
            let path = var("path")?;
            let iids: Vec<String> = vars
                .as_object()?
                .iter()
                .filter(|(key, _)| key.starts_with("iid"))
                .filter_map(|(_, v)| v.as_str().map(str::to_owned))
                .collect();
            json!({ "data": { "project": { "mergeRequests": { "nodes": MRS
                .iter()
                .filter(|mr| mr.project == path && iids.contains(&mr.iid.to_string()))
                .map(|mr| json!({ "id": gid(mr),
                    "diffStatsSummary": { "additions": 12, "deletions": 3, "fileCount": 2 } }))
                .collect::<Vec<_>>() } } } })
        }
        "query GitlabTurns" => {
            let mut data = serde_json::Map::new();
            for (alias, id) in aliases(vars) {
                MRS.iter().find(|mr| gid(mr) == id)?;
                data.insert(alias, json!({ "id": id, "notes": { "nodes": [] } }));
            }
            json!({ "data": data })
        }
        "query GitlabTracked" => {
            let mut data = serde_json::Map::new();
            for (alias, id) in aliases(vars) {
                let mr = MRS.iter().find(|mr| gid(mr) == id)?;
                data.insert(alias, facts(mr, port));
            }
            json!({ "data": data })
        }
        "query GitlabResolve" => {
            let (path, iid) = (var("path")?, var("iid")?);
            let mr = MRS
                .iter()
                .find(|mr| mr.project == path && mr.iid.to_string() == iid)?;
            json!({ "data": { "project": { "mergeRequest": { "id": gid(mr) } } } })
        }
        // The reader's outdated-thread excerpts: none in the demo.
        "query" if text.contains("truncatedDiffLines") => json!({ "data": { "project": {
            "mergeRequest": { "discussions": {
                "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [],
            } },
        } } }),
        _ => return None,
    })
}

fn demo(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/demo/reader")
        .join(name)
}

/// What the fixture answers for one REST read: the reader's demo merge
/// request (atlas!7) only, its links on the configured host.
fn rest(path: &str, query: &[(String, String)], port: u16) -> Option<Answer> {
    let path = path.replace("%2f", "/").replace("%2F", "/");
    let tail = path.strip_prefix(&format!("projects/{ATLAS}/merge_requests/7"))?;
    let page = query
        .iter()
        .find(|(k, _)| k == "page")
        .map_or("1", |(_, v)| v.as_str());
    let file = |dir: &str, name: &str| {
        std::fs::read_to_string(demo(dir).join(name))
            .expect("demo file")
            .replace("https://gitlab.example", &web(port))
    };
    Some(match tail {
        "" => Answer::Text(file("gitlab-atlas-7", "mr.json")),
        "/raw_diffs" => Answer::Text(file("atlas-128", "compare.diff")),
        "/discussions" if page == "1" => Answer::Text(file("gitlab-atlas-7", "discussions.json")),
        "/discussions" => Answer::Text("[]".into()),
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

fn config(theme: &str, host: &str) -> String {
    format!(
        r#"repo = "{ATLAS}"
scope = "repo"
refresh_secs = 300
theme = "{theme}"
colors = "classic"
skin = "classic"
view = "authored"
automatic_update_checks = false

[auth]
provider = "gitlab"
host = "{host}"
"#
    )
}

fn boot(theme: &str, fixture: &Fixture) -> Board {
    let home = isolate(&config(theme, &fixture.host()));
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    for key in [
        "PRMARMOT_HOST",
        "PRMARMOT_AUTH",
        "PRMARMOT_PUSHIN_TOKEN",
        "GH_HOST",
    ] {
        std::env::remove_var(key);
    }
    // Made up, set only in this process; never a real token.
    std::env::set_var("PRMARMOT_GITLAB_TOKEN", TOKEN);
    crate::open::SHOTS_OPENED.with(|opened| opened.borrow_mut().clear());
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    assert_eq!(
        settings.provider,
        prmarmot_local::config::ProviderKind::Gitlab
    );
    assert_eq!(settings.host, fixture.host());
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

    /// Waits until `mode` has finished loading from the fixture.
    fn loaded(&mut self, mode: Mode) {
        let state = self.state.clone();
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            let board = state.read(cx);
            board.mode == mode && board.last_synced.is_some() && !board.syncing()
        });
        // The bounded follow-ups (size, turns) land after the rows.
        for _ in 0..10 {
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(30));
        }
        self.draw();
    }

    fn act(&mut self, action: Box<dyn gpui::Action>) -> bool {
        self.cx
            .update_window(self.any, |_, window, cx| window.dispatch_action(action, cx))
            .expect("dispatch");
        self.cx.run_until_parked();
        self.dialog()
    }

    fn dialog(&mut self) -> bool {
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

    /// Each row's repo, number and the links it would open.
    fn rows(&mut self) -> Vec<(String, u64, Vec<String>)> {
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
                    (row.repo.clone(), row.number, links)
                })
                .collect()
        })
    }

    /// Every word the board's own furniture shows for this view: section
    /// headings, column names, the header's count line, its status, and
    /// the empty board's sentence and button.
    fn words(&mut self) -> Vec<String> {
        let table = self.table.clone();
        let mut words = self.cx.update(|cx| {
            let delegate = table.read(cx).delegate();
            let mut words = delegate.shots_header_labels();
            words.extend(delegate.shots_column_names(cx));
            let (empty, action) = delegate.shots_empty();
            words.push(empty);
            words.extend(action.map(str::to_owned));
            words
        });
        words.extend(
            crate::app::chrome::SHOTS_HEADER.with(|slot| slot.borrow().clone().map(|(t, _)| t)),
        );
        words.extend(crate::app::chrome::SHOTS_STATUS.with(|slot| slot.borrow().clone()));
        words
    }

    fn opened(&self) -> Vec<String> {
        crate::open::SHOTS_OPENED.with(|opened| opened.borrow().clone())
    }

    fn sheet(&self) -> gpui::Entity<crate::app::open_pr::OpenPrSheet> {
        crate::app::SHOTS_OPEN_PR
            .with(|slot| slot.borrow().clone())
            .and_then(|(_, sheet)| sheet.upgrade())
            .expect("the Open MR sheet")
    }

    fn type_in_sheet(&mut self, text: &str) -> (Option<String>, bool) {
        let sheet = self.sheet();
        self.cx
            .update_window(self.any, |_, window, cx| {
                sheet.update(cx, |sheet, cx| sheet.shots_type(text, window, cx))
            })
            .expect("type");
        self.cx.run_until_parked();
        let (sentence, open, _) = self.cx.update(|cx| sheet.read(cx).shots_state(cx));
        (sentence, open)
    }

    fn press_open(&mut self) {
        let sheet = self.sheet();
        self.cx
            .update_window(self.any, |_, window, cx| {
                sheet.update(cx, |sheet, cx| sheet.open(window, cx))
            })
            .expect("open");
    }

    /// Waits for the reader to show its changes; its repo, number and URL.
    fn reader_shown(&mut self) -> (String, u64, String) {
        let root = self.root.clone();
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            root.read(cx)
                .shots_reader()
                .is_some_and(|reader| reader.read(cx).shown() && reader.read(cx).shots_settled())
        });
        for _ in 0..10 {
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(30));
        }
        let_time_pass(&mut self.cx, self.any, Duration::from_millis(300));
        self.cx.update(|cx| {
            let reader = root.read(cx).shots_reader().expect("the reader opened");
            let reader = reader.read(cx);
            assert!(reader.shown(), "the reader shows the changes");
            let target = reader.target();
            (target.repo.clone(), target.number, target.url.clone())
        })
    }

    fn reader_open(&mut self) -> bool {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_reader().is_some())
    }

    fn finish(self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// A heading, column or footer word that names GitHub's thing on a GitLab
/// board: a PR, a pull request, a repository.
fn github_shaped(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "PR" || word == "PRs")
        || lower.contains("pull request")
        || lower.contains("repositor")
        || lower.contains("github")
}

/// Every link a row would open is its merge request on the configured host
/// (`/-/merge_requests/N`) or its failed job there.
fn assert_gitlab_links(base: &str, rows: &[(String, u64, Vec<String>)]) {
    for (repo, number, links) in rows {
        assert_eq!(links[0], format!("{base}/{repo}/-/merge_requests/{number}"));
        for link in links {
            assert!(link.starts_with(&format!("{base}/{repo}/-/")), "{link}");
            assert!(!link.contains("/pull/"), "GitHub's path: {link}");
            assert!(!link.contains("github"), "{link}");
        }
    }
}

fn numbers(rows: &[(String, u64, Vec<String>)]) -> Vec<(String, u64)> {
    let mut numbers: Vec<(String, u64)> = rows.iter().map(|(r, n, _)| (r.clone(), *n)).collect();
    numbers.sort();
    numbers
}

fn atlas(ns: &[u64]) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = ns.iter().map(|n| (ATLAS.to_owned(), *n)).collect();
    v.sort();
    v
}

fn gitlab_whole_path(theme: &str) {
    let fixture = Fixture::start();
    let base = web(fixture.port);
    let mut board = boot(theme, &fixture);
    let mut requests: Vec<(&str, usize)> = Vec::new();
    let mut mark = 0;
    let mut step = |name: &'static str, fixture: &Fixture, requests: &mut Vec<(&str, usize)>| {
        let now = fixture.count();
        let sent: Vec<String> = fixture.seen()[mark..now]
            .iter()
            .map(|s| format!("{} {}", s.method, s.what))
            .collect();
        println!("shots: gitlab step {name}: {sent:?}");
        requests.push((name, now - mark));
        mark = now;
    };
    board.loaded(Mode::Authored);
    step("boot and My MRs, one project", &fixture, &mut requests);

    // Connected through the configured host, as GitLab, on a token.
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
    println!("shots: gitlab whole path reading host {host:?}");
    assert_eq!(name, "GitLab");
    assert_eq!(noun.short(), "MR");
    assert_eq!(setup, SetupStatus::Ready);
    assert_eq!(me.as_deref(), Some(ME));
    assert!(
        host.as_deref()
            .is_some_and(|h| h.ends_with(&fixture.host())),
        "{host:?}"
    );
    assert_eq!(error, None);

    // My MRs in atlas: the viewer's three.
    let rows = board.rows();
    let words = board.words();
    println!("shots: gitlab mine {rows:?} {words:?}");
    assert_eq!(numbers(&rows), atlas(&[9, 10, 12]));
    assert_gitlab_links(&base, &rows);
    let failing = rows.iter().find(|(_, n, _)| *n == 12).expect("!12");
    assert!(failing.2.contains(&format!("{base}/{ATLAS}/-/jobs/812")));
    assert!(words.iter().any(|w| w == "MR"), "{words:?}");
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-mine-{theme}"),
    );

    // o opens the selected row in the browser; y copies the same link.
    board.select(12);
    board.key("o");
    let mr12 = format!("{base}/{ATLAS}/-/merge_requests/12");
    assert_eq!(board.opened().last(), Some(&mr12));
    board.key("y");
    let copied = board
        .cx
        .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_ref(), Some(&mr12));

    // Details for the failing row.
    let root = board.root.clone();
    board
        .cx
        .update_window(board.any, |_, _, cx| {
            root.update(cx, |app, cx| app.shots_open_details(cx))
        })
        .expect("details");
    board.draw();
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-details-{theme}"),
    );
    let _ = board.act(Box::new(crate::app::CloseDetails));

    // Review queue in atlas: !7 asks the viewer, !8 is available.
    assert!(!board.act(Box::new(crate::app::ShowReviewQueue)));
    board.loaded(Mode::Review);
    step("Review queue, one project", &fixture, &mut requests);
    let rows = board.rows();
    let words = board.words();
    println!("shots: gitlab review {rows:?} {words:?}");
    assert_eq!(numbers(&rows), atlas(&[7, 8]));
    assert_gitlab_links(&base, &rows);
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-review-{theme}"),
    );

    // The reader from a row, by keyboard: `d` on the focused row.
    board.select(7);
    board.key("d");
    let (repo, number, url) = board.reader_shown();
    step("reader opened from !7", &fixture, &mut requests);
    assert_eq!((repo.as_str(), number), (ATLAS, 7));
    assert_eq!(url, format!("{base}/{ATLAS}/-/merge_requests/7"));
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-reader-{theme}"),
    );
    board.key("escape");
    if board.reader_open() {
        board.key("escape");
    }
    assert!(!board.reader_open(), "Escape closes the reader");

    // All open in atlas: every open merge request there.
    assert!(!board.act(Box::new(crate::app::ShowAllOpen)));
    board.loaded(Mode::AllOpen);
    step("All open, one project", &fixture, &mut requests);
    let rows = board.rows();
    let words = board.words();
    println!("shots: gitlab all {rows:?} {words:?}");
    assert_eq!(numbers(&rows), atlas(&[7, 8, 9, 10, 12]));
    assert_gitlab_links(&base, &rows);
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-all-{theme}"),
    );

    // Open MR… with a link on this host.
    assert!(
        board.act(Box::new(crate::app::OpenPr)),
        "⌘O opens the sheet"
    );
    let link = format!("{base}/{ATLAS}/-/merge_requests/7/diffs");
    let (sentence, open) = board.type_in_sheet(&link);
    println!("shots: gitlab open link {sentence:?} {open}");
    assert_eq!(sentence, None);
    assert!(open, "a merge request link on this host is offered");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-open-link-{theme}"),
    );
    board.press_open();
    let (repo, number, url) = board.reader_shown();
    step("Open MR… with a link", &fixture, &mut requests);
    assert_eq!((repo.as_str(), number), (ATLAS, 7));
    assert_eq!(url, format!("{base}/{ATLAS}/-/merge_requests/7"));
    board.key("escape");
    if board.reader_open() {
        board.key("escape");
    }

    // Open MR… with a reference.
    assert!(
        board.act(Box::new(crate::app::OpenPr)),
        "⌘O opens the sheet"
    );
    let (sentence, open) = board.type_in_sheet(&format!("{ATLAS}!7"));
    println!("shots: gitlab open reference {sentence:?} {open}");
    assert_eq!(sentence, None);
    assert!(open, "a project!iid reference is offered");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-open-reference-{theme}"),
    );
    board.press_open();
    let (repo, number, url) = board.reader_shown();
    step("Open MR… with a reference", &fixture, &mut requests);
    assert_eq!((repo.as_str(), number), (ATLAS, 7));
    assert_eq!(url, format!("{base}/{ATLAS}/-/merge_requests/7"));
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-open-reader-{theme}"),
    );
    board.key("escape");
    if board.reader_open() {
        board.key("escape");
    }
    if board.dialog() {
        board.close_dialog();
    }

    // The project picker, after discovery through the fixture.
    let root_read = root.clone();
    settle(&mut board.cx, Duration::from_secs(20), |cx| {
        let app = root_read.read(cx);
        !app.shots_discovery().0
            && app
                .shots_repo_outline(cx)
                .iter()
                .any(|(_, rows)| rows.iter().any(|row| row == "demo-labs/mobile"))
    });
    let outline = board.cx.update(|cx| root.read(cx).shots_repo_outline(cx));
    println!("shots: gitlab picker {outline:?}");
    assert!(outline
        .iter()
        .any(|(_, rows)| rows.iter().any(|row| row == "demo-labs/mobile")));
    board.draw();
    let at = crate::app::SHOTS_BOUNDS
        .with(|map| map.borrow().get("repo-picker").copied())
        .expect("the picker was drawn")
        .center();
    click(&mut board.cx, board.any, at);
    for _ in 0..12 {
        board.draw();
        board.cx.advance_clock(Duration::from_millis(250));
        std::thread::sleep(Duration::from_millis(40));
    }
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-picker-{theme}"),
    );
    step("picker opened", &fixture, &mut requests);

    // All projects, chosen with the keyboard while All open is showing (the
    // picker lists All projects first and the current project, atlas, last
    // of three). GitLab's All open needs one project; what the board does
    // is recorded, not assumed.
    for _ in 0..3 {
        board.key("up");
    }
    board.key("enter");
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(20), |cx| {
        let board = state.read(cx);
        board.scope.is_all() && board.last_synced.is_some() && !board.syncing()
    });
    for _ in 0..10 {
        board.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(30));
    }
    board.draw();
    step("All projects chosen from All open", &fixture, &mut requests);
    let (all, mode, error) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (state.scope.is_all(), state.mode, state.error_text())
    });
    let rows = board.rows();
    let words = board.words();
    println!("shots: gitlab all projects chosen {mode:?} {error:?} {rows:?} {words:?}");
    assert!(all, "All projects chosen");
    assert_eq!(error, None);
    // The board moves to My MRs: atlas's three and docs!3.
    assert_eq!(mode, Mode::Authored);
    let mut want = atlas(&[9, 10, 12]);
    want.push((DOCS.to_owned(), 3));
    want.sort();
    assert_eq!(numbers(&rows), want);
    assert_gitlab_links(&base, &rows);
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-all-projects-mine-{theme}"),
    );

    // Review queue across all projects: the two that ask the viewer.
    assert!(!board.act(Box::new(crate::app::ShowReviewQueue)));
    board.loaded(Mode::Review);
    step("Review queue, all projects", &fixture, &mut requests);
    let rows = board.rows();
    let words = board.words();
    println!("shots: gitlab all projects review {rows:?} {words:?}");
    let mut want = atlas(&[7]);
    want.push((DOCS.to_owned(), 4));
    want.sort();
    assert_eq!(numbers(&rows), want);
    assert_gitlab_links(&base, &rows);
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-all-projects-review-{theme}"),
    );

    // All open across all projects, asked for directly.
    let _ = board.act(Box::new(crate::app::ShowAllOpen));
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(10), |cx| {
        !state.read(cx).syncing()
    });
    board.draw();
    step("All open asked for, all projects", &fixture, &mut requests);
    let (mode, error, count) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (state.mode, state.error_text(), state.rows.len())
    });
    let words = board.words();
    println!("shots: gitlab all projects all open {mode:?} {error:?} rows {count} {words:?}");
    assert!(!words.iter().any(|w| github_shaped(w)), "{words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-path-all-projects-all-{theme}"),
    );

    // Every link the app handed to the browser was this host's.
    let opened = board.opened();
    println!("shots: gitlab opened {opened:?}");
    assert!(!opened.is_empty());
    for url in &opened {
        assert!(url.starts_with(&format!("{base}/")), "{url}");
        assert!(
            url.contains("/-/merge_requests/") || url.contains("/-/jobs/"),
            "{url}"
        );
    }

    // Only reads the fixture knows, each with the made-up token.
    let seen = fixture.seen();
    let faults: Vec<_> = seen.iter().filter(|s| s.fault.is_some()).collect();
    assert!(faults.is_empty(), "{faults:#?}");
    assert!(seen
        .iter()
        .all(|s| s.method == "POST" && s.what.starts_with("query")
            || s.method == "GET" && s.what.starts_with("/api/v4/")));
    let mut kinds: Vec<String> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.what))
        .collect();
    kinds.sort();
    kinds.dedup();
    println!(
        "shots: gitlab requests {} {requests:?} {kinds:?}",
        seen.len()
    );
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_GITLAB_TOKEN");
}

#[test]
fn gitlab_whole_path_scene() {
    for theme in ["light", "dark"] {
        gitlab_whole_path(theme);
    }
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
