//! Pushin's sign-in lines through the real binary, against a local
//! stand-in: no token found names the host the run used, and the command
//! it names saves a token that the same run then finds; the variable is read
//! for whichever host a run names. Every value is invented; the server
//! listens on 127.0.0.1 only and nothing reaches the hosted service.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Made up, passed only to the child process; never real tokens.
const SAVED: &str = "fixture-saved";
const VARIABLE: &str = "fixture-variable";
/// The configured host: never asked, since no token is found for it.
const CONFIGURED: &str = "pushin.invalid";

/// Answers `user` with a login and anything else with 404, recording each
/// request's Authorization header.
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

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn bearers(&self) -> Vec<String> {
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
    let path = target.split('?').next().unwrap_or_default();
    let bearer = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().to_owned())
        })
        .unwrap_or_default();
    log.lock().unwrap().push(bearer);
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

/// A scratch home configured for Pushin on `host`, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new(host: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prmarmot-cli-pushin-sign-in-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let config = root.join("config").join("prmarmot");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.toml"),
            if host.is_empty() {
                "repo = \"demo-labs/atlas\"\n[auth]\nprovider = \"pushin\"\nstore = \"file\"\n"
                    .to_owned()
            } else {
                format!(
                    "repo = \"demo-labs/atlas\"\n[auth]\nprovider = \"pushin\"\nhost = \
                     \"{host}\"\nstore = \"file\"\n"
                )
            },
        )
        .unwrap();
        Self(root)
    }

    fn command(&self, args: &[&str], variable: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_prmarmot-cli"));
        command
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"));
        if let Some(token) = variable {
            command.env("PRMARMOT_PUSHIN_TOKEN", token);
        }
        command
    }

    fn run(&self, args: &[&str], variable: Option<&str>) -> Output {
        self.command(args, variable).output().unwrap()
    }

    /// The command the sentence names, the token on standard input.
    fn save(&self, host: &str) -> Output {
        let mut child = self
            .command(&["auth", "login", "--with-token", "--host", host], None)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(SAVED.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn no_token(host: &str) -> String {
    format!(
        "prmarmot-cli: No Pushin token found for {host}. Set PRMARMOT_PUSHIN_TOKEN to a token \
         for {host}, or pass one to `prmarmot-cli auth login --with-token --host {host}` on \
         standard input.\n"
    )
}

fn signed_in(host: &str) -> String {
    format!("Pushin {host}: signed in as morgan with a token (experimental provider).\n")
}

fn assert_line(output: &Output, line: &str, code: i32, case: &str) {
    assert_eq!(String::from_utf8_lossy(&output.stderr), line, "{case}");
    assert_eq!(output.status.code(), Some(code), "{case}");
}

/// No token for the host a run used: the line names that host, flag or
/// config, port included; the command it names saves a token the same run
/// then finds, and the configured host still has none of its own.
#[test]
fn no_token_names_the_runs_host_and_the_named_command_saves_for_it() {
    // The configured host, with its port.
    let server = Server::start();
    let host = server.host();
    let home = Home::new(&host);
    for args in [&["mine"][..], &["auth", "status"]] {
        assert_line(&home.run(args, None), &no_token(&host), 1, "configured");
    }
    assert!(server.bearers().is_empty(), "nothing sent without a token");
    assert_eq!(home.save(&host).status.code(), Some(0));
    let status = home.run(&["auth", "status"], None);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    assert_eq!(String::from_utf8_lossy(&status.stdout), signed_in(&host));
    assert_eq!(server.bearers().last(), Some(&format!("Bearer {SAVED}")));

    // --host naming another host than the configured one.
    let server = Server::start();
    let host = server.host();
    let home = Home::new(CONFIGURED);
    for args in [
        &["mine", "--host", &host][..],
        &["auth", "status", "--host", &host],
    ] {
        assert_line(&home.run(args, None), &no_token(&host), 1, "--host");
    }
    assert_eq!(home.save(&host).status.code(), Some(0));
    let status = home.run(&["auth", "status", "--host", &host], None);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    assert_eq!(String::from_utf8_lossy(&status.stdout), signed_in(&host));
    assert_eq!(server.bearers().last(), Some(&format!("Bearer {SAVED}")));
    // The configured host has no token of its own.
    assert_line(
        &home.run(&["auth", "status"], None),
        &no_token(CONFIGURED),
        1,
        "configured after --host",
    );
}

/// With no host configured the line names Pushin's default host, and a
/// host given as a URL or with its API prefix is named as the key it is
/// saved under. No token, so nothing is sent anywhere.
#[test]
fn no_token_names_the_default_host_and_a_normalised_flag() {
    let home = Home::new("");
    assert_line(
        &home.run(&["mine"], None),
        &no_token("pushin.eu"),
        1,
        "default",
    );
    for given in ["HTTPS://Pushin.EU/", "api.pushin.eu"] {
        assert_line(
            &home.run(&["mine", "--host", given], None),
            &no_token("pushin.eu"),
            1,
            given,
        );
    }
}

/// PRMARMOT_PUSHIN_TOKEN is read for whichever host a run names, the
/// configured one or another given with --host, as the line says.
#[test]
fn the_variable_is_read_for_any_host() {
    let server = Server::start();
    let host = server.host();
    for (config, args) in [
        (host.clone(), vec!["auth", "status"]),
        (
            CONFIGURED.to_owned(),
            vec!["auth", "status", "--host", &host],
        ),
    ] {
        let home = Home::new(&config);
        let status = home.run(&args, Some(VARIABLE));
        assert_eq!(status.status.code(), Some(0), "{args:?}: {status:?}");
        assert_eq!(String::from_utf8_lossy(&status.stdout), signed_in(&host));
        assert_eq!(server.bearers().last(), Some(&format!("Bearer {VARIABLE}")));
    }
}

/// `auth login` without --with-token: Pushin has no device sign-in, and the
/// line names the token command with the run's host; the sign-in exit code
/// as before, and nothing is sent.
#[test]
fn no_device_sign_in_names_the_token_command_for_the_runs_host() {
    let server = Server::start();
    let host = server.host();
    for (config, args) in [
        (host.clone(), vec!["auth", "login"]),
        (
            CONFIGURED.to_owned(),
            vec!["auth", "login", "--host", &host],
        ),
    ] {
        let home = Home::new(&config);
        assert_line(
            &home.run(&args, None),
            &format!(
                "Pushin doesn't support device sign-in. Pass a Pushin token to `prmarmot-cli \
                 auth login --with-token --host {host}` on standard input.\n"
            ),
            3,
            &format!("{args:?}"),
        );
    }
    assert!(server.bearers().is_empty());
}
