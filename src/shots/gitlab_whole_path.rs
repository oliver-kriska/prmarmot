//! A GitLab configuration from boot to board, reader and Open MR…, through
//! the app's own connector: `[auth] provider = "gitlab"` with the host set to
//! a fixture server on loopback (GitLab's transport already speaks plain HTTP
//! to a `127.0.0.1:<port>` host), and a made-up token set only in this
//! process, so the session is the token path. The same steps run again with
//! no token, `[auth] store = "file"` (so no keychain is read) and auto mode,
//! which picks the signed-in `glab`: a stand-in this scene writes into its
//! own directory, the only `glab` on a PATH of that directory and the system
//! directories. The stand-in turns each `glab` call into a request to the
//! same fixture, marked with this run's nonce, so every request is proved to
//! come from it and never from a real `glab`. The server answers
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
//! The refusals a person can meet through `glab` are drawn too: not signed
//! in, `glab` missing (auto mode and `mode = "glab"`), a 401 while the board
//! is up, GitLab's time limit (the board steps down to 30 rows and keeps
//! that step), and a project the account cannot read.
//!
//! Drawn, light and dark at 1440×860: My MRs, Details, Review queue and All
//! open for one project; the overview and the reader opened from a row by
//! keyboard; Open MR…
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
/// A project this account cannot read: GitLab answers a null project.
const SECRET: &str = "demo-labs/secret";

// --- The fixture -----------------------------------------------------------

/// One request as the fixture read it.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    /// `GLAB` for the stand-in's own sign-in check, else the HTTP method.
    pub(super) method: String,
    /// The path, or for GraphQL the operation's first words.
    pub(super) what: String,
    pub(super) fault: Option<String>,
    /// Sent by this run's `glab` stand-in (its nonce in a header).
    marked: bool,
    pub(super) status: u16,
    /// A search's page size (`first: N`).
    first: Option<u32>,
}

/// Which way the app reaches the fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Via {
    Token,
    Glab,
}

/// What the fixture answers besides its data.
#[derive(Debug, Default)]
pub(super) struct Control {
    /// `glab auth status` fails.
    signed_out: bool,
    /// The next API request is answered 401.
    refuse_next: bool,
    /// The next GraphQL query is answered as nobody: a null user and a
    /// null scope, as GitLab answers a request sent with no credential.
    nobody_next: bool,
    /// The API host glab's login reports (`config get api_host`); `None`
    /// is this fixture's own host and port.
    api_host: Option<String>,
    /// My MRs searches of 60 rows get GitLab's time-limit answer (504).
    time_limit_at_60: bool,
    /// The next My MRs search fails with a server error (500), once.
    pub(super) fail_authored: bool,
    /// The next watched-row read fails with a server error (500), once.
    pub(super) fail_tracked: bool,
}

pub(super) struct Fixture {
    port: u16,
    via: Via,
    nonce: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    control: Arc<Mutex<Control>>,
    stop: Arc<AtomicBool>,
}

impl Fixture {
    pub(super) fn start(via: Via) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback port");
        let port = listener.local_addr().expect("address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let control = Arc::new(Mutex::new(Control::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let nonce = format!(
            "scene-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let (log, halt, ctl, mark) = (seen.clone(), stop.clone(), control.clone(), nonce.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if halt.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(socket) = socket else { continue };
                let (log, ctl, mark) = (log.clone(), ctl.clone(), mark.clone());
                std::thread::spawn(move || serve(socket, port, via, &mark, &log, &ctl));
            }
        });
        Self {
            port,
            via,
            nonce,
            seen,
            control,
            stop,
        }
    }

    pub(super) fn control(&self) -> std::sync::MutexGuard<'_, Control> {
        self.control.lock().unwrap()
    }

    /// API requests only, not the stand-in's sign-in checks.
    pub(super) fn api(&self) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|s| s.method != "GLAB")
            .collect()
    }

    pub(super) fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub(super) fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub(super) fn stop(self) {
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

fn serve(
    mut socket: TcpStream,
    port: u16,
    via: Via,
    nonce: &str,
    log: &Mutex<Vec<Seen>>,
    control: &Mutex<Control>,
) {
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
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let token = header("authorization");
    let marked = header("x-scene-glab").as_deref() == Some(nonce);
    let mut first = None;
    let (what, answer, fault) = match (method.as_str(), path) {
        // The stand-in's own calls: its sign-in check, and a report of an
        // argument list it does not know (always a fault).
        ("GET", "/__glab/auth-status") => {
            let signed_out = control.lock().unwrap().signed_out;
            let status = if signed_out { 401 } else { 200 };
            let fault = (via != Via::Glab || !marked)
                .then(|| "a sign-in check not from this run's glab".to_owned());
            respond(&mut socket, status, "application/json", "{}");
            log.lock().unwrap().push(Seen {
                method: "GLAB".into(),
                what: "auth status".into(),
                fault,
                marked,
                status,
                first: None,
            });
            return;
        }
        ("GET", "/__glab/api-host") => {
            let api_host = control
                .lock()
                .unwrap()
                .api_host
                .clone()
                .unwrap_or_else(|| format!("127.0.0.1:{port}"));
            let fault = (via != Via::Glab || !marked)
                .then(|| "an API host read not from this run's glab".to_owned());
            respond(&mut socket, 200, "text/plain", &api_host);
            log.lock().unwrap().push(Seen {
                method: "GLAB".into(),
                what: "config api_host".into(),
                fault,
                marked,
                status: 200,
                first: None,
            });
            return;
        }
        ("POST", "/__glab/unknown") => {
            let why = String::from_utf8_lossy(&body).into_owned();
            respond(&mut socket, 200, "application/json", "{}");
            log.lock().unwrap().push(Seen {
                method: "GLAB".into(),
                what: "refused".into(),
                fault: Some(format!("glab was asked for something else: {why}")),
                marked,
                status: 200,
                first: None,
            });
            return;
        }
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
            first = text
                .split_once("sort: UPDATED_DESC, first: ")
                .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|n| n.parse().ok());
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
    let credential = match via {
        Via::Token => token.as_deref() == Some(&format!("Bearer {TOKEN}")) && !marked,
        // glab keeps its own credential; the stand-in sends none, only the
        // nonce that proves which binary ran.
        Via::Glab => marked && token.is_none(),
    };
    let fault = fault
        .or_else(|| (!credential).then(|| format!("not sent the {via:?} way")))
        .or_else(|| answer.is_none().then(|| format!("unknown request {what}")));
    // Refusals the scene asked for: not faults.
    let mut nobody = false;
    let refusal = if fault.is_some() {
        None
    } else {
        let mut control = control.lock().unwrap();
        if std::mem::take(&mut control.refuse_next) {
            Some(401)
        } else if what.starts_with("query ") && std::mem::take(&mut control.nobody_next) {
            nobody = true;
            None
        } else if control.time_limit_at_60 && what == "query GitlabAuthored" && first == Some(60) {
            Some(504)
        } else if (what == "query GitlabAuthored" && std::mem::take(&mut control.fail_authored))
            || (what == "query GitlabTracked" && std::mem::take(&mut control.fail_tracked))
        {
            Some(500)
        } else {
            None
        }
    };
    let (status, kind, body) = match (&fault, refusal, answer) {
        (Some(fault), _, _) => (
            404,
            "application/json",
            json!({ "message": fault }).to_string(),
        ),
        (None, Some(401), _) => (
            401,
            "application/json",
            r#"{"message":"401 Unauthorized"}"#.into(),
        ),
        (None, Some(status), _) => (
            status,
            "application/json",
            r#"{"message":"the request did not finish in time"}"#.into(),
        ),
        (None, None, Some(_)) if nobody => (
            200,
            "application/json",
            json!({ "data": { "currentUser": null, "scope": null } }).to_string(),
        ),
        (None, None, Some(Answer::Json(body))) => (200, "application/json", body.to_string()),
        (None, None, Some(Answer::Text(text))) => (200, "text/plain", text),
        (None, None, None) => unreachable!(),
    };
    log.lock().unwrap().push(Seen {
        method: method.clone(),
        what,
        fault,
        marked,
        status,
        first,
    });
    respond(&mut socket, status, kind, &body);
}

fn respond(socket: &mut TcpStream, status: u16, kind: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Gateway Timeout",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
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
            if path == Some(SECRET) {
                return Some(json!({ "data": { "scope": null } }));
            }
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
        // The stack read after each page: the demo has no native stacks,
        // as its facts' `stack: null` said when pages carried it.
        "query GitlabStack" => {
            let vars = vars.as_object()?;
            let mut data = serde_json::Map::new();
            for (key, path) in vars.iter().filter(|(k, _)| k.starts_with("path")) {
                let p = key.strip_prefix("path")?;
                let path = path.as_str()?;
                PROJECTS.contains(&path).then_some(())?;
                let iids: Vec<&str> = vars
                    .iter()
                    .filter(|(k, _)| {
                        k.strip_prefix("iid")
                            .and_then(|k| k.split_once('_'))
                            .is_some_and(|(q, _)| q == p)
                    })
                    .filter_map(|(_, v)| v.as_str())
                    .collect();
                let nodes: Vec<_> = MRS
                    .iter()
                    .filter(|mr| mr.project == path && iids.contains(&mr.iid.to_string().as_str()))
                    .map(|mr| json!({ "iid": mr.iid.to_string(), "stack": null }))
                    .collect();
                data.insert(
                    format!("p{p}"),
                    json!({ "mergeRequests": { "nodes": nodes } }),
                );
            }
            json!({ "data": data })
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
        // atlas!7's conversation, all on its newest page. Its row is not
        // approved, so the one approval was taken back by a later push.
        "query GitlabConversation" => {
            if (var("fullPath")?, var("iid")?) != (ATLAS, "7") {
                return None;
            }
            let note = |id: u64, at: &str, more: Value| {
                let mut node = json!({
                    "id": format!("gid://gitlab/Note/{id}"),
                    "createdAt": at,
                    "author": { "username": "alex", "bot": false },
                    "url": format!("{}/{ATLAS}/-/merge_requests/7#note_{id}", web(port)),
                });
                for (name, value) in more.as_object().into_iter().flatten() {
                    node[name] = value.clone();
                }
                json!({ "cursor": format!("c{id}"), "node": node })
            };
            let list = |notes: Vec<Value>| json!({ "pageInfo": { "hasPreviousPage": false }, "edges": notes });
            json!({ "data": { "project": {
                "id": "gid://gitlab/Project/42", "fullPath": ATLAS,
                "mergeRequest": {
                    "webUrl": format!("{}/{ATLAS}/-/merge_requests/7", web(port)),
                    "approvedBy": { "nodes": [] },
                    "comments": list(vec![note(9301, "2026-12-09T14:05:00Z", json!({
                        "body": "The groups read well on a full board.",
                        "lastEditedBy": null, "position": null,
                    }))]),
                    "events": list(vec![note(9302, "2026-12-09T14:06:00Z", json!({
                        "systemNoteMetadata": { "action": "approved" },
                    }))]),
                },
            } } })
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

/// Atlas !12's description, as Details shows it.
const MR12_WORDS: &str = "The picker counts words the way the header does.";

/// What the fixture answers for one REST read: the reader's demo merge
/// request (atlas!7), its links on the configured host, and atlas!12's own
/// resource, for its description.
fn rest(path: &str, query: &[(String, String)], port: u16) -> Option<Answer> {
    let path = path.replace("%2f", "/").replace("%2F", "/");
    if path == format!("projects/{ATLAS}/merge_requests/12") {
        return Some(Answer::Json(json!({
            "id": 4212, "iid": 12, "state": "opened",
            "description": format!("{MR12_WORDS}\n\n```\ncargo test picker\n```"),
            "updated_at": "2026-12-10T11:00:00.000Z",
        })));
    }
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

pub(super) struct Board {
    pub(super) cx: HeadlessAppContext,
    pub(super) any: AnyWindowHandle,
    pub(super) state: gpui::Entity<crate::state::AppState>,
    root: gpui::Entity<crate::app::RootView>,
    pub(super) table:
        gpui::Entity<gpui_component::table::TableState<crate::table::BoardTableDelegate>>,
    pub(super) home: PathBuf,
}

fn config(theme: &str, host: &str, repo: &str, auth: &str) -> String {
    format!(
        r#"repo = "{repo}"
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
store = "file"
{auth}
"#
    )
}

/// The `glab` this scene runs: it answers `auth status`, `config get
/// api_host` and `api` calls from the fixture, with this run's nonce on every request, and reports
/// anything else to the fixture as a fault. It never runs another `glab`.
fn stand_in(fixture: &Fixture) -> String {
    format!(
        r##"#!/usr/bin/python3
import json, sys, urllib.request, urllib.error
MARK = "{nonce}"
HOST = "{host}"
BASE = "http://" + HOST
# glab files a login for a host on a port under its name (the port in its
# API host) and refuses a name with a port in `auth status` and `api`.
NAME = HOST.split(":")[0]
args = sys.argv[1:]

def call(method, url, body=None, headers=None):
    req = urllib.request.Request(url, data=body, method=method)
    req.add_header("X-Scene-Glab", MARK)
    for k, v in (headers or {{}}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, r.reason, list(r.headers.items()), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.reason, list(e.headers.items()), e.read()

def refuse(why):
    call("POST", BASE + "/__glab/unknown", json.dumps({{"why": why, "args": args}}).encode())
    sys.stderr.write("scene glab: refused\n")
    sys.exit(2)

def opt(name):
    if name in args:
        i = args.index(name)
        return args[i + 1] if i + 1 < len(args) else None
    return None

if ":" in (opt("--hostname") or ""):
    refuse("a hostname with a port, which glab refuses")
if args[:2] == ["auth", "status"]:
    if opt("--hostname") != NAME:
        refuse("auth status for another host")
    status = call("GET", BASE + "/__glab/auth-status")[0]
    if status == 200:
        sys.exit(0)
    sys.stderr.write(HOST + ": not logged in\n")
    sys.exit(1)
if args[:3] == ["config", "get", "api_host"]:
    if args[3:] != ["--host", NAME]:
        refuse("api_host for another host")
    sys.stdout.write(call("GET", BASE + "/__glab/api-host")[3].decode())
    sys.exit(0)
if args[:1] != ["api"]:
    refuse("not an api call")
if opt("--hostname") != NAME:
    refuse("api for another host")
if "--include" not in args:
    refuse("without --include")
if len(args) > 1 and args[1] == "graphql":
    fields = {{}}
    i = 2
    while i < len(args):
        a = args[i]
        if a in ("-f", "-F") and i + 1 < len(args):
            k, _, v = args[i + 1].partition("=")
            fields[k] = json.loads(v) if a == "-F" else v
            i += 2
        elif a == "--hostname":
            i += 2
        elif a == "--include":
            i += 1
        else:
            refuse("unknown graphql argument " + a)
    query = fields.pop("query", None)
    if query is None:
        refuse("graphql without a query")
    body = json.dumps({{"query": query, "variables": fields}}).encode()
    out = call("POST", BASE + "/api/graphql", body, {{"Content-Type": "application/json"}})
else:
    method = opt("--method") or "GET"
    target = None
    headers = {{}}
    i = 1
    while i < len(args):
        a = args[i]
        if a in ("--hostname", "--method"):
            i += 2
        elif a == "--header" and i + 1 < len(args):
            k, _, v = args[i + 1].partition(":")
            headers[k.strip()] = v.strip()
            i += 2
        elif a == "--include":
            i += 1
        elif a.startswith("-") or target is not None:
            refuse("unknown api argument " + a)
        else:
            target = a
            i += 1
    if target is None:
        refuse("api without a path")
    out = call(method, BASE + "/api/v4/" + target, None, headers)
status, reason, headers, body = out
sys.stdout.buffer.write(("HTTP/1.1 %d %s\r\n" % (status, reason)).encode())
for k, v in headers:
    sys.stdout.buffer.write(("%s: %s\r\n" % (k, v)).encode())
sys.stdout.buffer.write(b"\r\n" + body)
sys.exit(0 if status < 400 else 1)
"##,
        nonce = fixture.nonce,
        host = fixture.host(),
    )
}

/// How a scene's app finds `glab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glab {
    /// The stand-in, first on PATH.
    StandIn,
    /// No `glab` anywhere on PATH.
    Missing,
    /// Not on PATH, but the stand-in at a standard install location, as
    /// Homebrew's is for an app opened from the Dock.
    Installed,
    /// A `glab` first on PATH that never answers, with the sign-in check's
    /// wait cut to half a second.
    Silent,
    /// A `glab` first on PATH that cannot start: the interpreter it names
    /// is not there.
    Broken,
}

pub(super) fn boot(theme: &str, fixture: &Fixture) -> Board {
    boot_with(theme, fixture, ATLAS, "", Glab::StandIn)
}

/// The app on `repo`, with `auth` lines under `[auth]` and `glab` as given.
/// PATH is the stand-in's directory (or an empty one) and the system's own
/// directories, none of which holds a `glab`: a slip cannot reach a real one.
fn boot_with(theme: &str, fixture: &Fixture, repo: &str, auth: &str, glab: Glab) -> Board {
    boot_token(theme, fixture, repo, auth, glab, false)
}

/// [`boot_with`] for a token fixture whose made-up token is saved in this
/// scene's own file store instead of set in the environment.
fn boot_saved_token(theme: &str, fixture: &Fixture, auth: &str) -> Board {
    assert_eq!(fixture.via, Via::Token);
    boot_token(theme, fixture, ATLAS, auth, Glab::Missing, true)
}

fn boot_token(
    theme: &str,
    fixture: &Fixture,
    repo: &str,
    auth: &str,
    glab: Glab,
    saved: bool,
) -> Board {
    let home = isolate(&config(theme, &fixture.host(), repo, auth));
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let write = |script: &Path, text: &str| {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(script.parent().expect("dir")).expect("dir");
        std::fs::write(script, text).expect("stand-in");
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
    };
    use prmarmot_core::gitlab::http::set_glab_lookup_for_scenes;
    match glab {
        Glab::StandIn if fixture.via == Via::Glab => {
            write(&bin.join("glab"), &stand_in(fixture));
        }
        Glab::StandIn | Glab::Missing => {}
        Glab::Installed => {
            let installed = home.join("homebrew/bin/glab");
            write(&installed, &stand_in(fixture));
            set_glab_lookup_for_scenes(Some(vec![installed]), None);
        }
        Glab::Silent => {
            write(&bin.join("glab"), "#!/bin/sh\nexec sleep 30\n");
            set_glab_lookup_for_scenes(Some(Vec::new()), Some(Duration::from_millis(500)));
        }
        Glab::Broken => write(
            &bin.join("glab"),
            "#!/nonexistent/scene-interpreter\nexit 0\n",
        ),
    }
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    for dir in system {
        assert!(!Path::new(dir).join("glab").exists(), "a glab in {dir}");
    }
    let mut paths = vec![bin];
    paths.extend(system.iter().map(PathBuf::from));
    std::env::set_var("PATH", std::env::join_paths(paths).expect("PATH"));
    std::env::remove_var("PRMARMOT_DEMO_ATTENTION");
    for key in [
        "PRMARMOT_HOST",
        "PRMARMOT_AUTH",
        "PRMARMOT_PUSHIN_TOKEN",
        "GH_HOST",
    ] {
        std::env::remove_var(key);
    }
    match fixture.via {
        // Made up, set only in this process; never a real token.
        Via::Token if !saved => std::env::set_var("PRMARMOT_GITLAB_TOKEN", TOKEN),
        Via::Token | Via::Glab => std::env::remove_var("PRMARMOT_GITLAB_TOKEN"),
    }
    if saved {
        // The same made-up token, saved in this scene's file store (isolate
        // proved the store is the file under this home).
        let (file, _) = crate::config::ConfigWarnings::load();
        let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
        assert_eq!(settings.inline_token, None);
        prmarmot_local::auth::token_store(settings.store)
            .save(&prmarmot_local::auth::StoredAuth::pat(
                &settings.token_namespace(),
                TOKEN,
            ))
            .expect("saved token");
    }
    let host = fixture.host();
    open_board(home, |settings| {
        assert_eq!(
            settings.provider,
            prmarmot_local::config::ProviderKind::Gitlab
        );
        assert_eq!(settings.host, host);
    })
}

/// Opens the board `home`'s config describes, headless, after `check` has
/// seen the sign-in settings it will use.
pub(super) fn open_board(
    home: PathBuf,
    check: impl FnOnce(&prmarmot_local::config::AuthSettings),
) -> Board {
    crate::open::SHOTS_OPENED.with(|opened| opened.borrow_mut().clear());
    let (file, warnings) = crate::config::ConfigWarnings::load();
    let settings = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
    check(&settings);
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
    pub(super) fn draw(&mut self) {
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
    pub(super) fn loaded(&mut self, mode: Mode) {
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

    pub(super) fn act(&mut self, action: Box<dyn gpui::Action>) -> bool {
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
    pub(super) fn rows(&mut self) -> Vec<(String, u64, Vec<String>)> {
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
    pub(super) fn words(&mut self) -> Vec<String> {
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

    /// Waits for the description of `number`'s row; its text.
    fn description(&mut self, number: u64) -> String {
        use prmarmot_core::reader::description::Shown;
        let id = self.cx.update(|cx| {
            let rows = &self.state.read(cx).rows;
            let row = rows.iter().find(|row| row.number == number);
            row.expect("the row is loaded").id.clone()
        });
        let root = self.root.clone();
        let shown = |cx: &gpui::App| root.read(cx).shots_description(&id, cx);
        settle(&mut self.cx, Duration::from_secs(30), |cx| {
            !matches!(shown(cx), Shown::Idle | Shown::Loading)
        });
        self.draw();
        match self.cx.update(|cx| shown(cx)) {
            Shown::Ready(found) => found.body.clone(),
            other => panic!("!{number}: {other:?}"),
        }
    }

    /// Waits for the open overview's conversation; its lines as drawn.
    fn conversation(&mut self) -> Vec<String> {
        use crate::app::conversation::SHOTS_DRAWN_CONVERSATION as DRAWN;
        let start = std::time::Instant::now();
        loop {
            DRAWN.with(|drawn| drawn.borrow_mut().clear());
            self.draw();
            let lines = DRAWN.with(|drawn| drawn.borrow().clone());
            let loading = lines.is_empty()
                || lines
                    .iter()
                    .any(|line| line == prmarmot_core::reader::copy::CONVERSATION_LOADING);
            if !loading || start.elapsed() > Duration::from_secs(30) {
                return lines;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn reader_open(&mut self) -> bool {
        let root = self.root.clone();
        self.cx.update(|cx| root.read(cx).shots_reader().is_some())
    }

    pub(super) fn finish(self) {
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

/// One step's requests: its name, API requests, and `glab auth status` runs.
type Count = (&'static str, usize, usize);

fn gitlab_whole_path(via: Via, theme: &str) -> Vec<Count> {
    let fixture = Fixture::start(via);
    let prefix = match via {
        Via::Token => "gitlab-path",
        Via::Glab => "gitlab-glab-path",
    };
    let base = web(fixture.port);
    let mut board = boot(theme, &fixture);
    let mut requests: Vec<Count> = Vec::new();
    let mut mark = 0;
    let mut step = |name: &'static str, fixture: &Fixture, requests: &mut Vec<Count>| {
        let now = fixture.count();
        let slice = fixture.seen()[mark..now].to_vec();
        let sent: Vec<String> = slice
            .iter()
            .map(|s| format!("{} {}", s.method, s.what))
            .collect();
        println!("shots: gitlab {via:?} step {name}: {sent:?}");
        let checks = slice.iter().filter(|s| s.method == "GLAB").count();
        requests.push((name, slice.len() - checks, checks));
        mark = now;
        // The API requests, for a step that names them: two that go out
        // together arrive in either order.
        let mut api: Vec<String> = slice
            .iter()
            .filter(|s| s.method != "GLAB")
            .map(|s| format!("{} {}", s.method, s.what.replace("%2F", "/")))
            .collect();
        api.sort();
        api
    };
    board.loaded(Mode::Authored);
    step("boot and My MRs, one project", &fixture, &mut requests);

    // Connected through the configured host, as GitLab, the way asked.
    let (name, noun, setup, me, host, error, signed_in) = board.cx.update(|cx| {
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
            format!("{:?}", state.signed_in_via),
        )
    });
    println!("shots: gitlab {via:?} signed in via {signed_in}");
    assert_eq!(signed_in, format!("Some({via:?})"));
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
    shoot(&mut board.cx, board.any, &format!("{prefix}-mine-{theme}"));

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
    assert!(board.description(12).starts_with(MR12_WORDS));
    // Its description only: Details has no conversation, the overview does.
    assert_eq!(
        step("Details of !12", &fixture, &mut requests),
        [format!("GET /api/v4/projects/{ATLAS}/merge_requests/12")]
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("{prefix}-details-{theme}"),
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
        &format!("{prefix}-review-{theme}"),
    );

    // The overview from a row, by keyboard: `i` on the focused row.
    board.select(7);
    board.key("i");
    assert!(board.description(7).starts_with("## Why"));
    assert_eq!(
        board.conversation(),
        [
            "card: Dec 9, 14:05 · alex | The groups read well on a full board.",
            "card: Dec 9, 14:06 · alex · dismissed | ",
            "footer: Open conversation on GitLab",
        ]
    );
    // Its description and the newest page of its conversation.
    assert_eq!(
        step("overview opened from !7", &fixture, &mut requests),
        [
            format!("GET /api/v4/projects/{ATLAS}/merge_requests/7"),
            "POST query GitlabConversation".to_owned(),
        ]
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("{prefix}-overview-{theme}"),
    );
    board.key("escape");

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
        &format!("{prefix}-reader-{theme}"),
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
    shoot(&mut board.cx, board.any, &format!("{prefix}-all-{theme}"));

    // Open MR… with a link on this host.
    assert!(
        board.act(Box::new(crate::app::OpenPr)),
        "⌘O opens the sheet"
    );
    // Preview on a stable port, then type and open the actual fixture link.
    let sheet = board.sheet();
    let host = board
        .cx
        .update(|cx| sheet.update(cx, |s, _| s.shots_swap_host(PICTURE_HOST.into())));
    assert_eq!(host, fixture.host());
    let path = format!("/{ATLAS}/-/merge_requests/7/diffs");
    assert_eq!(
        board.type_in_sheet(&format!("https://{PICTURE_HOST}{path}")),
        (None, true)
    );
    shoot(
        &mut board.cx,
        board.any,
        &format!("{prefix}-open-link-{theme}"),
    );
    board
        .cx
        .update(|cx| sheet.update(cx, |s, _| s.shots_swap_host(host)));
    let link = format!("{base}{path}");
    assert_eq!(board.type_in_sheet(&link), (None, true));
    assert_eq!(board.cx.update(|cx| sheet.read(cx).shots_value(cx)), link);
    drop(sheet);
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
        &format!("{prefix}-open-reference-{theme}"),
    );
    board.press_open();
    let (repo, number, url) = board.reader_shown();
    step("Open MR… with a reference", &fixture, &mut requests);
    assert_eq!((repo.as_str(), number), (ATLAS, 7));
    assert_eq!(url, format!("{base}/{ATLAS}/-/merge_requests/7"));
    shoot(
        &mut board.cx,
        board.any,
        &format!("{prefix}-open-reader-{theme}"),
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
        &format!("{prefix}-picker-{theme}"),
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
        &format!("{prefix}-all-projects-mine-{theme}"),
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
        &format!("{prefix}-all-projects-review-{theme}"),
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
        &format!("{prefix}-all-projects-all-{theme}"),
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

    // Only reads the fixture knows, each sent the way asked: with the
    // made-up token, or by this run's glab stand-in and nothing else.
    let all = fixture.seen();
    let faults: Vec<_> = all.iter().filter(|s| s.fault.is_some()).collect();
    assert!(faults.is_empty(), "{faults:#?}");
    let seen = fixture.api();
    let checks = all.len() - seen.len();
    match via {
        Via::Token => assert!(checks == 0 && seen.iter().all(|s| !s.marked)),
        Via::Glab => assert!(checks >= 1 && all.iter().all(|s| s.marked)),
    }
    assert!(seen.iter().all(|s| s.status == 200));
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
        "shots: gitlab {via:?} requests {} and {checks} sign-in checks {kinds:?}",
        seen.len()
    );
    board.finish();
    fixture.stop();
    std::env::remove_var("PRMARMOT_GITLAB_TOKEN");
    requests
}

#[test]
fn gitlab_whole_path_scene() {
    for theme in ["light", "dark"] {
        let token = gitlab_whole_path(Via::Token, theme);
        let glab = gitlab_whole_path(Via::Glab, theme);
        println!("shots: gitlab counts {theme}: step | token API | glab API | glab sign-in check");
        for ((name, http, _), (_, api, checks)) in token.iter().zip(&glab) {
            println!("shots: gitlab counts {theme}: {name} | {http} | {api} | {checks}");
        }
        // The same reads either way; glab adds only its sign-in check: its
        // status, and (the fixture is on a port) its login's API host.
        let api = |counts: &[Count]| counts.iter().map(|(n, a, _)| (*n, *a)).collect::<Vec<_>>();
        assert_eq!(api(&token), api(&glab));
        assert_eq!(glab.iter().map(|(_, _, c)| c).sum::<usize>(), 2);
    }
}

// --- Refusals through glab ------------------------------------------------

impl Board {
    /// Waits for the connection to end, one way or the other.
    pub(super) fn connected(&mut self) -> SetupStatus {
        let state = self.state.clone();
        settle(&mut self.cx, Duration::from_secs(20), |cx| {
            state.read(cx).setup != SetupStatus::Checking
        });
        for _ in 0..5 {
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(30));
        }
        self.draw();
        self.cx.update(|cx| self.state.read(cx).setup.clone())
    }
}

/// The fixture saw no fault, and `api` API requests and `checks` runs of
/// `glab auth status`, all from this run's stand-in.
fn assert_sent(fixture: &Fixture, api: usize, checks: usize) {
    let all = fixture.seen();
    let faults: Vec<_> = all.iter().filter(|s| s.fault.is_some()).collect();
    assert!(faults.is_empty(), "{faults:#?}");
    assert!(all.iter().all(|s| s.marked), "{all:#?}");
    assert_eq!(
        (fixture.api().len(), all.len() - fixture.api().len()),
        (api, checks),
        "{all:#?}"
    );
}

/// The sign-in screen as drawn: its title, its sentence word by word, and
/// whether it offers Retry.
fn assert_screen(board: &mut Board, title: &str, sentence: &str, retry: bool, case: &str) {
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    crate::app::SHOTS_TITLE.with(|title| title.borrow_mut().clear());
    board.draw();
    let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
    let shown: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
    let expected: Vec<&str> = sentence.split_whitespace().collect();
    assert_eq!(shown, expected, "{case}");
    let drawn = crate::app::SHOTS_TITLE.with(|title| title.borrow().clone());
    assert_eq!(drawn, title, "{case}");
    let offered = crate::app::SHOTS_RETRY.with(std::cell::Cell::get);
    assert_eq!(offered, retry, "{case}: Retry drawn");
}

/// The real host has already been checked. Change just the sentence for
/// one frame, then put it back before a Retry can run.
fn sign_in_picture(board: &mut Board, picture: &str) {
    let original = board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            let SetupStatus::NotAuthenticated(text) = &mut state.setup else {
                panic!("expected a sign-in screen");
            };
            let host = &state.gitlab_sign_in.host;
            assert!(host.starts_with("127.0.0.1:"));
            let stable = text.replace(host, PICTURE_HOST);
            cx.notify();
            std::mem::replace(text, stable)
        })
    });
    shoot(&mut board.cx, board.any, picture);
    board.cx.update(|cx| {
        board.state.update(cx, |state, cx| {
            state.setup = SetupStatus::NotAuthenticated(original);
            cx.notify();
        })
    });
}

/// One refused sign-in, drawn: the status, the title, sentence and Retry
/// button on the screen, then the picture.
fn assert_refused(board: &mut Board, title: &str, sentence: &str, retry: bool, picture: &str) {
    let setup = board.connected();
    println!("shots: {picture} {setup:?}");
    assert_eq!(
        setup,
        SetupStatus::NotAuthenticated(sentence.to_owned()),
        "{picture}"
    );
    assert_screen(board, title, sentence, retry, picture);
    sign_in_picture(board, picture);
}

fn glab_refusals(theme: &str) {
    let gitlab = |s: &str| s.to_owned();
    use prmarmot_core::gitlab::{sign_in_glab, sign_in_glab_missing, sign_in_glab_signed_out};
    const REQUIRED: &str = "Sign-in required";
    // Not signed in: `glab auth status` fails, so auto mode has no way in
    // and nothing else is asked. The screen names glab's step for this host
    // and the token.
    let fixture = Fixture::start(Via::Glab);
    fixture.control().signed_out = true;
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::StandIn);
    let setup = board.connected();
    println!("shots: gitlab glab signed out {setup:?}");
    assert_eq!(
        setup,
        SetupStatus::NotAuthenticated(sign_in_glab_signed_out(&fixture.host()))
    );
    assert_screen(
        &mut board,
        REQUIRED,
        &sign_in_glab_signed_out(&fixture.host()),
        true,
        "signed out",
    );
    assert_sent(&fixture, 0, 1);
    sign_in_picture(&mut board, &format!("gitlab-glab-signed-out-{theme}"));
    board.finish();
    fixture.stop();

    // glab signed in to the name, but its login sends to another port (a
    // second GitLab on the same name): not a sign-in to this host. The
    // screen is the signed-out one, and nothing is sent to either.
    let fixture = Fixture::start(Via::Glab);
    fixture.control().api_host = Some("127.0.0.1:1".into());
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::StandIn);
    let setup = board.connected();
    println!("shots: gitlab glab login for another port {setup:?}");
    assert_eq!(
        setup,
        SetupStatus::NotAuthenticated(sign_in_glab_signed_out(&fixture.host()))
    );
    assert_sent(&fixture, 0, 2);
    board.finish();
    fixture.stop();

    // No glab on PATH, auto mode: the sign-in screen says glab could not
    // be found, and nothing is sent.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::Missing);
    let setup = board.connected();
    println!("shots: gitlab glab missing (auto) {setup:?}");
    assert_eq!(
        setup,
        SetupStatus::NotAuthenticated(sign_in_glab_missing(&fixture.host()))
    );
    assert_screen(
        &mut board,
        REQUIRED,
        &sign_in_glab_missing(&fixture.host()),
        true,
        "missing",
    );
    assert_sent(&fixture, 0, 0);
    sign_in_picture(&mut board, &format!("gitlab-glab-missing-auto-{theme}"));
    board.finish();
    fixture.stop();

    // A glab on PATH that cannot start, auto mode: found, so not "couldn't
    // find"; nothing is sent.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::Broken);
    let sentence = prmarmot_core::gitlab::sign_in_glab_could_not_start();
    assert_refused(
        &mut board,
        REQUIRED,
        &sentence,
        true,
        &format!("gitlab-glab-could-not-start-{theme}"),
    );
    assert_sent(&fixture, 0, 0);
    board.finish();
    fixture.stop();

    // glab not on PATH but at a standard install location (Homebrew's,
    // for an app opened from the Dock): auto mode finds it there, the check
    // and every board request run it, and the board loads.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::Installed);
    board.loaded(Mode::Authored);
    let (setup, via) = board.cx.update(|cx| {
        (
            board.state.read(cx).setup.clone(),
            board.state.read(cx).signed_in_via,
        )
    });
    println!("shots: gitlab glab at a standard location {setup:?} {via:?}");
    assert_eq!(setup, SetupStatus::Ready);
    assert_eq!(via, Some(prmarmot_local::session::Connection::Glab));
    assert!(!fixture.api().is_empty());
    assert!(fixture.seen().iter().all(|s| s.fault.is_none() && s.marked));
    board.finish();
    fixture.stop();

    // A glab on PATH that does not answer in time, auto mode: it may well
    // be signed in, so the screen claims no sign-in is required, names no
    // step but Retry, and nothing is sent. The wait is cut for the scene;
    // the sentence still names the check's own ten seconds.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::Silent);
    let sentence = prmarmot_core::gitlab::sign_in_glab_no_answer(&fixture.host());
    assert!(sentence.contains(" 10 seconds "), "{sentence}");
    assert_refused(
        &mut board,
        "Couldn't check sign-in",
        &sentence,
        true,
        &format!("gitlab-glab-no-answer-{theme}"),
    );
    let glab = board
        .cx
        .update(|cx| board.state.read(cx).gitlab_sign_in.clone());
    assert_eq!(
        glab.check,
        Some(prmarmot_core::gitlab::http::GlabLogin::NoAnswer)
    );
    assert_sent(&fixture, 0, 0);
    prmarmot_core::gitlab::http::set_glab_lookup_for_scenes(Some(Vec::new()), None);
    board.finish();
    fixture.stop();

    // GitLab refuses (401) the token the first request sends: saved in
    // this scene's store, or set in the environment. Each sentence names
    // that token's own remedy and never glab; one request, refused.
    use prmarmot_local::session::TokenOrigin;
    for (saved, origin, name) in [
        (true, TokenOrigin::Saved, "gitlab-token-saved-rejected"),
        (
            false,
            TokenOrigin::Environment,
            "gitlab-token-environment-rejected",
        ),
    ] {
        let fixture = Fixture::start(Via::Token);
        fixture.control().refuse_next = true;
        let mut board = if saved {
            boot_saved_token(theme, &fixture, "")
        } else {
            boot_with(theme, &fixture, ATLAS, "", Glab::Missing)
        };
        let host = fixture.host();
        let sentence = if saved {
            prmarmot_core::gitlab::sign_in_saved_token_rejected(&host)
        } else {
            prmarmot_core::gitlab::sign_in_environment_token_rejected(&host)
        };
        assert_refused(
            &mut board,
            REQUIRED,
            &sentence,
            saved,
            &format!("{name}-{theme}"),
        );
        let sign_in = board
            .cx
            .update(|cx| board.state.read(cx).gitlab_sign_in.clone());
        assert_eq!(
            (sign_in.token, sign_in.check),
            (Some(origin), None),
            "{name}"
        );
        let api = fixture.api();
        assert_eq!(
            api.iter().map(|s| s.status).collect::<Vec<_>>(),
            [401],
            "{name}: {api:#?}"
        );
        assert!(fixture
            .seen()
            .iter()
            .all(|s| s.fault.is_none() && !s.marked));
        board.finish();
        fixture.stop();
    }
    std::env::remove_var("PRMARMOT_GITLAB_TOKEN");

    // `mode = "token"` with no token anywhere: it asks for one, never glab,
    // and nothing is sent.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, ATLAS, r#"mode = "token""#, Glab::Missing);
    let sentence = prmarmot_core::gitlab::sign_in_no_token(&fixture.host());
    assert_refused(
        &mut board,
        REQUIRED,
        &sentence,
        true,
        &format!("gitlab-token-mode-no-token-{theme}"),
    );
    assert_sent(&fixture, 0, 0);
    board.finish();
    fixture.stop();

    // `mode = "glab"` with no glab, or one that cannot start: the board's
    // first request cannot run, and the screen says so in the words the
    // CLI prints, with Retry; nothing is sent.
    let cannot_run = "Couldn't run glab, the GitLab CLI. Check that it's installed and that \
                      glab --version runs in your terminal.";
    for (glab, name) in [
        (Glab::Missing, "gitlab-glab-missing"),
        (Glab::Broken, "gitlab-glab-mode-could-not-start"),
    ] {
        let fixture = Fixture::start(Via::Glab);
        let mut board = boot_with(theme, &fixture, ATLAS, r#"mode = "glab""#, glab);
        let setup = board.connected();
        println!("shots: {name} (glab mode) {setup:?}");
        assert_eq!(setup, SetupStatus::Network(gitlab(cannot_run)), "{name}");
        assert_screen(
            &mut board,
            "Could not open the board",
            cannot_run,
            true,
            name,
        );
        assert_sent(&fixture, 0, 0);
        shoot(&mut board.cx, board.any, &format!("{name}-{theme}"));
        board.finish();
        fixture.stop();
    }

    // A 401 for one request while the board is up, in auto mode and with
    // `mode = "glab"`: the host didn't accept glab's sign-in, with glab's
    // own step for this host; only auto mode offers the token too. Retry
    // connects again, and GitLab answering that connect as nobody (no 401)
    // says glab isn't signed in: the new connect does not inherit the 401.
    for (auth, explicit) in [("", false), (r#"mode = "glab""#, true)] {
        let fixture = Fixture::start(Via::Glab);
        let mut board = boot_with(theme, &fixture, ATLAS, auth, Glab::StandIn);
        board.loaded(Mode::Authored);
        let before = fixture.api().len();
        fixture.control().refuse_next = true;
        let _ = board.act(Box::new(crate::app::RefreshBoard));
        let state = board.state.clone();
        settle(&mut board.cx, Duration::from_secs(20), |cx| {
            state.read(cx).setup != SetupStatus::Ready
        });
        board.draw();
        let setup = board.cx.update(|cx| board.state.read(cx).setup.clone());
        println!("shots: gitlab glab 401 while up ({auth:?}) {setup:?}");
        let host = fixture.host();
        assert_eq!(
            setup,
            SetupStatus::NotAuthenticated(if explicit {
                prmarmot_core::gitlab::sign_in_glab_refused(&host)
            } else {
                prmarmot_core::gitlab::sign_in_glab_refused_or_token(&host)
            })
        );
        let refused: Vec<_> = fixture.api()[before..].to_vec();
        assert_eq!(
            refused.iter().filter(|s| s.status == 401).count(),
            1,
            "{refused:#?}"
        );
        assert!(fixture.seen().iter().all(|s| s.fault.is_none() && s.marked));
        let name = if explicit {
            "gitlab-glab-mode-401"
        } else {
            "gitlab-glab-401"
        };
        sign_in_picture(&mut board, &format!("{name}-{theme}"));
        // Retry, answered as nobody.
        let before = fixture.api().len();
        fixture.control().nobody_next = true;
        let nobody = SetupStatus::NotAuthenticated(if explicit {
            sign_in_glab(&host)
        } else {
            sign_in_glab_signed_out(&host)
        });
        board
            .cx
            .update(|cx| state.update(cx, |state, cx| state.validate_setup(cx)));
        settle(&mut board.cx, Duration::from_secs(20), |cx| {
            state.read(cx).setup == nobody
        });
        board.draw();
        let setup = board.cx.update(|cx| board.state.read(cx).setup.clone());
        println!("shots: gitlab glab answered as nobody after a 401 ({auth:?}) {setup:?}");
        assert_eq!(setup, nobody);
        let retried: Vec<_> = fixture.api()[before..].to_vec();
        assert!(
            retried.iter().all(|s| s.status == 200) && !retried.is_empty(),
            "{retried:#?}"
        );
        assert!(fixture.seen().iter().all(|s| s.fault.is_none() && s.marked));
        board.finish();
        fixture.stop();
    }

    // GitLab's time limit on a 60-row page: the board steps down to 30,
    // loads, and the next refresh asks for 30 again.
    let fixture = Fixture::start(Via::Glab);
    fixture.control().time_limit_at_60 = true;
    let mut board = boot(theme, &fixture);
    board.loaded(Mode::Authored);
    let authored = |fixture: &Fixture| -> Vec<(Option<u32>, u16)> {
        fixture
            .api()
            .iter()
            .filter(|s| s.what == "query GitlabAuthored")
            .map(|s| (s.first, s.status))
            .collect()
    };
    let (rows, error) = (
        board.rows().len(),
        board.cx.update(|cx| board.state.read(cx).error_text()),
    );
    println!(
        "shots: gitlab glab time limit {:?} rows {rows} {error:?}",
        authored(&fixture)
    );
    assert_eq!(authored(&fixture), [(Some(60), 504), (Some(30), 200)]);
    assert_eq!((rows, error), (3, None));
    let _ = board.act(Box::new(crate::app::RefreshBoard));
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(20), |cx| {
        let board = state.read(cx);
        !board.syncing()
    });
    for _ in 0..5 {
        board.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(30));
    }
    println!(
        "shots: gitlab glab time limit after refresh {:?}",
        authored(&fixture)
    );
    assert_eq!(authored(&fixture).last(), Some(&(Some(30), 200)));
    assert_eq!(authored(&fixture).len(), 3);
    assert!(fixture.seen().iter().all(|s| s.fault.is_none() && s.marked));
    board.draw();
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-glab-time-limit-{theme}"),
    );
    board.finish();
    fixture.stop();

    // A project this account cannot read: GitLab answers a null project.
    let fixture = Fixture::start(Via::Glab);
    let mut board = boot_with(theme, &fixture, SECRET, "", Glab::StandIn);
    assert_eq!(board.connected(), SetupStatus::Ready);
    let state = board.state.clone();
    settle(&mut board.cx, Duration::from_secs(20), |cx| {
        let board = state.read(cx);
        board.error.is_some() && !board.syncing()
    });
    board.draw();
    let (setup, error) = board.cx.update(|cx| {
        let state = board.state.read(cx);
        (state.setup.clone(), state.error_text())
    });
    let words = board.words();
    println!("shots: gitlab glab no access {setup:?} {error:?} {words:?}");
    shoot(
        &mut board.cx,
        board.any,
        &format!("gitlab-glab-no-access-{theme}"),
    );
    assert_eq!(setup, SetupStatus::Ready);
    assert_eq!(
        error.as_deref(),
        Some("GitLab project demo-labs/secret was not found or is inaccessible.")
    );
    // A failed board draws the error and Retry in place of the empty
    // board's sentence, which keeps the table's first (GitHub) words until
    // a load succeeds: not drawn, so not asserted here.
    let (empty, _) = board
        .cx
        .update(|cx| board.table.read(cx).delegate().shots_empty());
    let drawn: Vec<_> = words.iter().filter(|w| **w != empty).collect();
    assert!(!drawn.iter().any(|w| github_shaped(w)), "{drawn:?}");
    assert!(fixture.seen().iter().all(|s| s.fault.is_none() && s.marked));
    board.finish();
    fixture.stop();
}

#[test]
fn gitlab_whole_path_glab_refusals() {
    for theme in ["light", "dark"] {
        glab_refusals(theme);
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

// Before a connection, and on every sign-in screen that names glab's login:
// what the board offers, and how the command is laid out. Kept apart from
// the refusal scene above, which asserts the sentences and requests.

/// The names the last frame drew (probes and marked elements).
fn drawn(board: &mut Board) -> std::collections::BTreeSet<&'static str> {
    crate::app::SHOTS_DRAWN.with(|drawn| drawn.borrow_mut().clear());
    crate::app::SHOTS_BOUNDS.with(|map| map.borrow_mut().clear());
    board.draw();
    let mut drawn = crate::app::SHOTS_DRAWN.with(|drawn| drawn.borrow().clone());
    drawn.extend(
        crate::app::SHOTS_BOUNDS.with(|map| map.borrow().keys().copied().collect::<Vec<_>>()),
    );
    drawn
}

/// What the filter row, its menus and the sheet offer now.
pub(super) fn offers(board: &mut Board) -> crate::app::chrome::Offers {
    let root = board.root.clone();
    board.cx.update(|cx| root.read(cx).offers(cx))
}

/// Before any connection, a GitLab board offers what GitLab serves: no
/// Stale pill (no review-request times), Agents still drawn.
fn assert_gitlab_offers_before_connecting(board: &mut Board, case: &str) {
    let me = board.cx.update(|cx| board.state.read(cx).me.clone());
    assert_eq!(me, None, "{case}: not connected");
    assert_eq!(
        offers(board),
        crate::app::chrome::Offers::for_capabilities(
            prmarmot_core::provider::Capabilities::GITLAB,
            false
        ),
        "{case}"
    );
    let drawn = drawn(board);
    assert!(!drawn.contains("stale-filter"), "{case}: {drawn:?}");
    assert!(drawn.contains("agent-filter"), "{case}: {drawn:?}");
}

/// The sign-in detail as drawn: glab's login for `host` (a host on a port:
/// its name, then `--api-host` and the whole host) on one line.
fn assert_glab_login_whole(board: &mut Board, host: &str, case: &str) {
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    board.draw();
    let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
    let login = prmarmot_core::gitlab::glab_login(host);
    let command: Vec<&str> = login.split(' ').collect();
    let at = words
        .windows(command.len())
        .position(|run| {
            run.iter()
                .map(|(word, _)| word.as_str())
                .eq(command.iter().copied())
        })
        .unwrap_or_else(|| panic!("{case}: {words:?}"));
    let line = &words[at..at + command.len()];
    assert!(
        line.iter()
            .all(|(_, bounds)| bounds.origin.y == line[0].1.origin.y),
        "{case}: {line:?}"
    );
}

fn sign_in_screens(theme: &str) {
    // glab signed out, auto mode: no connection.
    let fixture = Fixture::start(Via::Glab);
    fixture.control().signed_out = true;
    let mut board = boot_with(theme, &fixture, ATLAS, "", Glab::StandIn);
    let setup = board.connected();
    println!("shots: gitlab sign-in screen, glab signed out {setup:?}");
    assert!(
        matches!(setup, SetupStatus::NotAuthenticated(_)),
        "{setup:?}"
    );
    assert_gitlab_offers_before_connecting(&mut board, "signed out");
    assert_glab_login_whole(&mut board, &fixture.host(), "signed out");
    board.finish();
    fixture.stop();

    // No glab on PATH, auto mode and `mode = "glab"`: no connection.
    for (auth, case) in [
        ("", "missing (auto)"),
        (r#"mode = "glab""#, "missing (glab mode)"),
    ] {
        let fixture = Fixture::start(Via::Glab);
        let mut board = boot_with(theme, &fixture, ATLAS, auth, Glab::Missing);
        let setup = board.connected();
        println!("shots: gitlab sign-in screen, {case} {setup:?}");
        assert_ne!(setup, SetupStatus::Ready);
        assert_gitlab_offers_before_connecting(&mut board, case);
        if auth.is_empty() {
            assert_glab_login_whole(&mut board, &fixture.host(), case);
        }
        board.finish();
        fixture.stop();
    }

    // A 401 while the board is up, in auto mode and with `mode = "glab"`:
    // the connection's own offers stay (no Stale on GitLab either way).
    for auth in ["", r#"mode = "glab""#] {
        let fixture = Fixture::start(Via::Glab);
        let mut board = boot_with(theme, &fixture, ATLAS, auth, Glab::StandIn);
        board.loaded(Mode::Authored);
        fixture.control().refuse_next = true;
        let _ = board.act(Box::new(crate::app::RefreshBoard));
        let state = board.state.clone();
        settle(&mut board.cx, Duration::from_secs(20), |cx| {
            state.read(cx).setup != SetupStatus::Ready
        });
        let setup = board.cx.update(|cx| board.state.read(cx).setup.clone());
        println!("shots: gitlab sign-in screen, 401 while up ({auth:?}) {setup:?}");
        assert!(
            matches!(setup, SetupStatus::NotAuthenticated(_)),
            "{setup:?}"
        );
        assert!(!drawn(&mut board).contains("stale-filter"), "{auth:?}");
        assert_glab_login_whole(&mut board, &fixture.host(), auth);
        board.finish();
        fixture.stop();
    }
}

/// glab's login for a host on a port, drawn in a column of `width`: the
/// words as laid out, grouped into lines.
fn login_lines(theme: &str, detail: &str, width: f32, picture: Option<&str>) -> Vec<Vec<String>> {
    struct Column(String, f32);
    impl gpui::Render for Column {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            use gpui_component::ActiveTheme as _;
            gpui::div()
                .size_full()
                .p(px(12.))
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .child(
                    gpui::div()
                        .w(px(self.1))
                        .child(crate::app::between_words(&self.0)),
                )
        }
    }
    let mut cx = headless();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(crate::skin::Look::default());
    });
    let pref = crate::theme::ThemePref::resolve(Some(theme));
    let window = cx
        .open_window(size(px(width + 24.), px(240.)), |window, cx| {
            pref.apply(window, cx);
            cx.new(|_| Column(detail.to_owned(), width))
        })
        .expect("window");
    crate::app::SHOTS_WORDS.with(|words| words.borrow_mut().clear());
    cx.update_window(window.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("draw");
    let words = crate::app::SHOTS_WORDS.with(|words| words.borrow().clone());
    if let Some(name) = picture {
        shoot(&mut cx, window.into(), name);
    }
    assert_eq!(
        words.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(),
        detail.split_whitespace().collect::<Vec<_>>(),
        "every word drawn once, in order"
    );
    let height = words[0].1.size.height;
    let mut lines: Vec<(gpui::Pixels, Vec<String>)> = Vec::new();
    for (word, bounds) in &words {
        assert_eq!(bounds.size.height, height, "{word:?} is one line tall");
        assert!(
            bounds.right() <= px(12. + width + 0.5),
            "{word:?} within the column"
        );
        match lines.last_mut() {
            Some((y, line)) if *y == bounds.top() => line.push(word.clone()),
            _ => lines.push((bounds.top(), vec![word.clone()])),
        }
    }
    if picture.is_some() || width == 900. || width == 260. {
        println!("shots: glab login at {width} px ({theme}):");
        for (_, line) in &lines {
            println!("  | {}", line.join(" "));
        }
    }
    lines.into_iter().map(|(_, line)| line).collect()
}

/// glab's login for a host on a port in the app's sign-in sentence (design,
/// hub call 1758): whole on one line where it fits; wider than the column,
/// one break, before `--api-host`, the flag with its value; a group wider
/// than the column breaks between its words. Never a word split, never a
/// line it was not given.
fn login_layout(theme: &str) {
    let host = "gitlab.example.org:8443";
    let detail = prmarmot_core::gitlab::sign_in_glab_signed_out(host);
    let login = prmarmot_core::gitlab::glab_login(host);
    let command: Vec<&str> = login.split(' ').collect();
    assert_eq!(
        command,
        [
            "glab",
            "auth",
            "login",
            "--hostname",
            "gitlab.example.org",
            "--api-host",
            host
        ]
    );
    let holding = |lines: &[Vec<String>]| -> Vec<Vec<String>> {
        // The command's words, by the line each was drawn on.
        let words: Vec<(usize, &String)> = lines
            .iter()
            .enumerate()
            .flat_map(|(ix, line)| line.iter().map(move |word| (ix, word)))
            .collect();
        let at = words
            .windows(command.len())
            .position(|run| {
                run.iter()
                    .map(|(_, word)| word.as_str())
                    .eq(command.iter().copied())
            })
            .unwrap_or_else(|| panic!("the command, uninterrupted: {lines:?}"));
        let mut found: Vec<(usize, Vec<String>)> = Vec::new();
        for (ix, word) in &words[at..at + command.len()] {
            match found.last_mut() {
                Some((line, part)) if line == ix => part.push((*word).clone()),
                _ => found.push((*ix, vec![(*word).clone()])),
            }
        }
        found.into_iter().map(|(_, part)| part).collect()
    };
    let wide = holding(&login_lines(theme, &detail, 900., None));
    assert_eq!(wide, std::slice::from_ref(&command), "whole on one line");
    // Narrower, 10 px at a time, until the command no longer fits on a
    // line: its first break is before --api-host.
    let mut width = 900.;
    let medium = loop {
        width -= 10.;
        assert!(width > 260., "the command never broke");
        let held = holding(&login_lines(theme, &detail, width, None));
        if held.len() > 1 {
            break held;
        }
    };
    assert_eq!(
        medium,
        [command[..5].to_vec(), command[5..].to_vec()],
        "one break, before --api-host, at {width} px"
    );
    login_lines(
        theme,
        &detail,
        width,
        Some(&format!("gitlab-sign-in-glab-login-port-{theme}")),
    );
    // Narrower than its first group (each word still fits): between words.
    let narrow = holding(&login_lines(theme, &detail, 260., None));
    assert!(narrow.len() > 2, "between its words: {narrow:?}");
    assert!(narrow.concat() == command, "{narrow:?}");
}

#[test]
fn gitlab_glab_login_for_a_host_on_a_port_breaks_before_its_api_host() {
    for theme in ["light", "dark"] {
        login_layout(theme);
    }
}

#[test]
fn gitlab_sign_in_screens_offers_and_layout() {
    for theme in ["light", "dark"] {
        sign_in_screens(theme);
    }
}
