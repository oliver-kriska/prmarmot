//! The command-line tool's GitLab sign-in refusals, through the real binary:
//! each case prints exactly the line it printed before its sign-in facts
//! reached the wording, with the same exit code. Token cases talk to a local
//! stand-in for GitLab on 127.0.0.1 only; glab cases put a stand-in `glab`
//! first on PATH, so the lookup never reaches a real one. Every value is
//! invented and nothing reaches a hosted service.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Made up, passed only to the child process; never a real token.
const TOKEN: &str = "fixture-only";

const EXIT_AUTH: i32 = 3;

/// The line every GitLab refusal without glab's own 401 prints today.
const GENERAL: &str = "prmarmot-cli: Not signed in to GitLab. Use a read_api token (set \
                       PRMARMOT_GITLAB_TOKEN or run `prmarmot-cli auth login --with-token`). In \
                       auto mode, you can also sign in to this host with `glab auth login`.\n";

/// Answers GitLab's GraphQL: the viewer while `accept` is set, else 401.
/// Records each request's authorization header.
struct Server {
    port: u16,
    accept: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (open, log) = (accept.clone(), seen.clone());
        thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                answer(socket, open.load(Ordering::SeqCst), &log);
            }
        });
        Self { port, accept, seen }
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn answer(mut socket: TcpStream, accept: bool, log: &Mutex<Vec<String>>) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    // Bounded: a request head this test sends is far smaller.
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
        match socket.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let length: usize = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length.min(64 * 1024)];
    let _ = socket.read_exact(&mut body);
    let authorization = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().to_owned())
        })
        .unwrap_or_default();
    log.lock().unwrap().push(authorization);
    let (status, body) = if accept {
        (
            "200 OK",
            r#"{"data":{"currentUser":{"username":"morgan"},"metadata":{"version":"17.0.0","enterprise":false}}}"#,
        )
    } else {
        ("401 Unauthorized", r#"{"message":"401 Unauthorized"}"#)
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes());
}

/// What `glab` is on PATH for a run.
enum Glab {
    /// None on PATH: only for cases that never ask glab.
    Absent,
    /// A stand-in that runs and prints `script`'s body.
    StandIn(&'static str),
}

/// A scratch home whose config points the CLI at `host`, removed when
/// dropped.
struct Home {
    root: PathBuf,
    bin: PathBuf,
}

impl Home {
    fn new(host: &str, mode: &str, glab: Glab) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prmarmot-cli-gitlab-sign-in-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let config = root.join("config").join("prmarmot");
        std::fs::create_dir_all(&config).unwrap();
        let mode = if mode.is_empty() {
            String::new()
        } else {
            format!("mode = \"{mode}\"\n")
        };
        std::fs::write(
            config.join("config.toml"),
            format!(
                "repo = \"demo-labs/atlas\"\n[auth]\nprovider = \"gitlab\"\nhost = \"{host}\"\n\
                 store = \"file\"\n{mode}"
            ),
        )
        .unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        if let Glab::StandIn(script) = glab {
            let path = bin.join("glab");
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for dir in ["/usr/bin", "/bin"] {
            assert!(!Path::new(dir).join("glab").exists(), "a glab in {dir}");
        }
        Self { root, bin }
    }

    fn command(&self, args: &[&str], token: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_prmarmot-cli"));
        command
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"));
        if let Some(token) = token {
            command.env("PRMARMOT_GITLAB_TOKEN", token);
        }
        command
    }

    fn run(&self, args: &[&str], token: Option<&str>) -> Output {
        self.command(args, token).output().unwrap()
    }

    /// `auth login --with-token` with `token` on standard input.
    fn save(&self, token: &str) -> Output {
        let mut child = self
            .command(&["auth", "login", "--with-token"], None)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(token.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn assert_refused(output: &Output, line: &str, case: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr, line, "{case}");
    assert_eq!(output.status.code(), Some(EXIT_AUTH), "{case}");
    assert!(output.stdout.is_empty(), "{case}");
}

/// A token GitLab refuses (401): set in the environment, or saved by
/// `auth login --with-token`. One request, sent with that token, refused;
/// glab is never asked (there is none on PATH, and a token wins anyway).
#[test]
fn a_rejected_token_prints_what_it_printed_before() {
    let server = Server::start();
    let home = Home::new(&server.host(), "", Glab::Absent);
    for args in [&["mine"][..], &["auth", "status"][..]] {
        let output = home.run(args, Some(TOKEN));
        assert_refused(&output, GENERAL, &format!("environment {args:?}"));
    }
    assert_eq!(
        server.seen(),
        [format!("Bearer {TOKEN}"), format!("Bearer {TOKEN}")]
    );

    let server = Server::start();
    let home = Home::new(&server.host(), "", Glab::Absent);
    server.accept.store(true, Ordering::SeqCst);
    let saved = home.save(TOKEN);
    assert_eq!(saved.status.code(), Some(0), "{saved:?}");
    server.accept.store(false, Ordering::SeqCst);
    for args in [&["mine"][..], &["auth", "status"][..]] {
        let output = home.run(args, None);
        assert_refused(&output, GENERAL, &format!("saved {args:?}"));
    }
    assert!(server
        .seen()
        .iter()
        .all(|seen| seen == &format!("Bearer {TOKEN}")));
    assert_eq!(server.seen().len(), 3);
}

/// `mode = "token"` with no token anywhere: refused before anything is sent.
#[test]
fn token_mode_with_no_token_prints_what_it_printed_before() {
    let server = Server::start();
    let home = Home::new(&server.host(), "token", Glab::Absent);
    for args in [&["mine"][..], &["auth", "status"][..]] {
        assert_refused(&home.run(args, None), GENERAL, &format!("{args:?}"));
    }
    assert!(server.seen().is_empty());
}

/// Automatic mode with no token, glab first on PATH: one that is not
/// signed in, and one that cannot start. glab mode with a glab whose
/// request GitLab refuses prints glab's own line.
#[test]
fn a_glab_refusal_prints_what_it_printed_before() {
    let host = "127.0.0.1:9";
    for (script, case) in [
        ("#!/bin/sh\nexit 1\n", "signed out"),
        (
            "#!/nonexistent/prmarmot-interpreter\nexit 0\n",
            "cannot start",
        ),
    ] {
        let home = Home::new(host, "", Glab::StandIn(script));
        for args in [&["mine"][..], &["auth", "status"][..]] {
            assert_refused(&home.run(args, None), GENERAL, &format!("{case} {args:?}"));
        }
    }
    let home = Home::new(
        host,
        "glab",
        Glab::StandIn("#!/bin/sh\nprintf 'HTTP/2.0 401 Unauthorized\\r\\n\\r\\n{}'\nexit 1\n"),
    );
    let line = format!(
        "prmarmot-cli: glab is not signed in to {host} \u{2014} run `glab auth login --hostname \
         {host}`\n"
    );
    for args in [&["mine"][..], &["auth", "status"][..]] {
        assert_refused(&home.run(args, None), &line, &format!("glab mode {args:?}"));
    }
}
