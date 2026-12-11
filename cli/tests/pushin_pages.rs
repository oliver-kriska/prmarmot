//! `--pages` against a local stand-in for Pushin, through the real binary:
//! the provider stops a board at its own page bound, and the footer names
//! that bound rather than another provider's. Every value is invented; the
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
const PULLS: &str = "/api/v1/repos/demo-labs/atlas/pulls";

/// Answers `user` with a login and every page of the pull list with one
/// pull request someone else opened, always with a next page; anything else
/// 404. Records each request's path.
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
                answer(socket, port, &log);
            }
        });
        Self { port, seen }
    }

    fn list_pages(&self) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|p| *p == PULLS)
            .count()
    }
}

fn answer(mut socket: TcpStream, port: u16, log: &Mutex<Vec<String>>) {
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
    let pull = r#"[{"number":7,"title":"Fixture change","state":"open","draft":false,
        "merged":false,"created_at":"2026-12-01T09:00:00Z","updated_at":"2026-12-01T09:00:00Z",
        "html_url":"http://127.0.0.1/demo-labs/atlas/pulls/7","user":{"login":"riley"},
        "base":{"ref":"main","sha":"a1"},"head":{"ref":"topic","sha":"b2"},"labels":[]}]"#;
    let (status, body, link) = match path.as_str() {
        "/api/v1/user" => ("200 OK", r#"{"login":"morgan","id":1}"#, String::new()),
        PULLS => (
            "200 OK",
            pull,
            format!("Link: <http://127.0.0.1:{port}{PULLS}?page=9>; rel=\"next\"\r\n"),
        ),
        _ => ("404 Not Found", r#"{"message":"not found"}"#, String::new()),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{link}\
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
            "prmarmot-cli-pushin-pages-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let config = root.join("config").join("prmarmot");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.toml"),
            format!(
                "repo = \"demo-labs/atlas\"\n[auth]\nprovider = \"pushin\"\n\
                 host = \"127.0.0.1:{}\"\nstore = \"file\"\n",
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

/// With more pages there, the footer offers the pages Pushin serves; asked
/// for more than its bound, the board stops at the bound and says the
/// results are truncated, with no error.
#[test]
fn pages_stop_at_the_providers_bound_and_the_footer_names_it() {
    for (pages, loaded, footer) in [
        (
            "1",
            1,
            "More results on Pushin — pass --pages N (up to 3) to load them",
        ),
        (
            "2",
            2,
            "More results on Pushin — pass --pages N (up to 3) to load them",
        ),
        ("3", 3, "Results from Pushin are truncated"),
        ("5", 3, "Results from Pushin are truncated"),
    ] {
        let server = Server::start();
        let home = Home::new(&server);
        let output = home.run(&["mine", "--pages", pages, "--format", "markdown"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{pages}: {output:?}");
        assert_eq!(server.list_pages(), loaded, "--pages {pages}");
        assert!(stdout.contains(footer), "--pages {pages}: {stdout}");
        assert!(!stdout.contains("up to 5"), "--pages {pages}: {stdout}");
    }
}
