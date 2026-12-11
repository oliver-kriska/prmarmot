//! `watch --pr … --until` against a local stand-in for Pushin, through the
//! real binary: a condition the provider can never report is refused after
//! connecting and before any polling request. Every value is invented; the
//! server listens on 127.0.0.1 only and nothing reaches the hosted service.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Made up, passed only to the child process; never a real token.
const TOKEN: &str = "fixture-only";

/// Answers `user` with a login and anything else with 404, recording each
/// request's path.
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                answer(socket, &log);
            }
        });
        Self { port, seen }
    }

    fn paths(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn answer(mut socket: TcpStream, log: &Mutex<Vec<String>>) {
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
    let head = String::from_utf8_lossy(&head);
    let target = head.split(' ').nth(1).unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default().to_owned();
    log.lock().unwrap().push(path.clone());
    let (status, body) = if path == "/api/v1/user" {
        ("200 OK", r#"{"login":"morgan","id":1}"#)
    } else {
        ("404 Not Found", r#"{"message":"not found"}"#)
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         X-RateLimit-Limit: 5000\r\nX-RateLimit-Remaining: 4999\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes());
}

/// A scratch home whose config points the CLI at `server`, removed when
/// dropped.
struct Home(PathBuf);

impl Home {
    fn new(server: &Server) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prmarmot-cli-pushin-until-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let config = root.join("config").join("prmarmot");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.toml"),
            format!(
                "[auth]\nprovider = \"pushin\"\nhost = \"127.0.0.1:{}\"\nstore = \"file\"\n",
                server.port
            ),
        )
        .unwrap();
        Self(root)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_prmarmot-cli"))
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("PRMARMOT_PUSHIN_TOKEN", TOKEN)
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const REFUSAL: &str = "prmarmot-cli: Pushin doesn't report whether a PR is mergeable. \
                       Choose a different --until condition.\n";

/// Alone or in a list, mergeable is refused with the usage exit code once
/// the CLI has signed in, and no pull request is asked for. A list is any
/// of (`until::settle`), and the refusal still turns the whole list away.
#[test]
fn until_mergeable_is_refused_before_any_poll() {
    for until in ["mergeable", "ci-pass,mergeable"] {
        let server = Server::start();
        let home = Home::new(&server);
        let output = home.run(&[
            "watch",
            "--pr",
            "demo-labs/atlas#7",
            "--until",
            until,
            "--json",
        ]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{until}: {stderr}");
        assert!(stderr.starts_with(REFUSAL), "{until}: {stderr}");
        assert!(output.stdout.is_empty(), "{until}: nothing was watched");
        assert_eq!(server.paths(), ["/api/v1/user"], "{until}");
    }
}

/// The control: a condition Pushin can report goes on to ask for the pull
/// request, so the count above would have seen a poll.
#[test]
fn until_merged_goes_on_to_ask_for_the_pull_request() {
    let server = Server::start();
    let home = Home::new(&server);
    let output = home.run(&[
        "watch",
        "--pr",
        "demo-labs/atlas#7",
        "--until",
        "merged",
        "--timeout",
        "30s",
        "--json",
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_ne!(output.status.code(), Some(2), "{stderr}");
    let paths = server.paths();
    assert_eq!(paths.first().map(String::as_str), Some("/api/v1/user"));
    assert!(
        paths.iter().any(|path| path.contains("/pulls/7")),
        "{paths:?}"
    );
}
