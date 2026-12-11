//! The command-line tool's GitLab sign-in refusals, through the real binary:
//! each case names its own step on the host the run used, on standard error
//! only (a watch prints no event for it), with the sign-in exit code. Token
//! cases talk to a local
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

/// Every command that signs in: a view, a watch writing NDJSON, and the
/// status check a person runs first.
const COMMANDS: [&[&str]; 3] = [&["mine"], &["watch", "--json"], &["auth", "status"]];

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

    /// `auth login --with-token --host HOST` with `token` on standard input:
    /// the command the refusals name.
    fn save(&self, token: &str, host: &str) -> Output {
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

/// A token GitLab refuses (401): set in the environment, or saved by the
/// command the sentence names. One request per run, sent with that token;
/// glab is never asked (there is none on PATH, and a token wins anyway).
#[test]
fn a_rejected_token_names_where_it_came_from() {
    let server = Server::start();
    let host = server.host();
    let home = Home::new(&host, "", Glab::Absent);
    let line = format!(
        "prmarmot-cli: {host} rejected the token in PRMARMOT_GITLAB_TOKEN. Set \
         PRMARMOT_GITLAB_TOKEN to a new read_api token for {host} and run the original command \
         again.\n"
    );
    for args in COMMANDS {
        let output = home.run(args, Some(TOKEN));
        assert_refused(&output, &line, &format!("environment {args:?}"));
    }
    assert_eq!(server.seen(), vec![format!("Bearer {TOKEN}"); 3]);

    // Saved with the named command, refused, then replaced the same way:
    // the replacement lands under the key the run looks up.
    let server = Server::start();
    let host = server.host();
    let home = Home::new(&host, "", Glab::Absent);
    server.accept.store(true, Ordering::SeqCst);
    let saved = home.save(TOKEN, &host);
    assert_eq!(saved.status.code(), Some(0), "{saved:?}");
    server.accept.store(false, Ordering::SeqCst);
    let line = format!(
        "prmarmot-cli: {host} rejected your saved token. Pass a new read_api token to \
         `prmarmot-cli auth login --with-token --host {host}` on standard input.\n"
    );
    for args in COMMANDS {
        assert_refused(&home.run(args, None), &line, &format!("saved {args:?}"));
    }
    server.accept.store(true, Ordering::SeqCst);
    assert_eq!(home.save("fixture-new", &host).status.code(), Some(0));
    let status = home.run(&["auth", "status"], None);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        format!("{host}: signed in as morgan via token.\n")
    );
    let seen = server.seen();
    assert_eq!(
        seen.last(),
        Some(&"Bearer fixture-new".to_owned()),
        "{seen:?}"
    );
}

/// A run with --host names that host, not the configured one, and a token
/// saved for it with the named command is the one that run reads.
#[test]
fn a_host_override_is_the_host_named() {
    let server = Server::start();
    let host = server.host();
    let home = Home::new("gitlab.invalid", "", Glab::Absent);
    server.accept.store(true, Ordering::SeqCst);
    assert_eq!(home.save(TOKEN, &host).status.code(), Some(0));
    server.accept.store(false, Ordering::SeqCst);
    let output = home.run(&["mine", "--host", &host], None);
    assert_refused(
        &output,
        &format!(
            "prmarmot-cli: {host} rejected your saved token. Pass a new read_api token to \
             `prmarmot-cli auth login --with-token --host {host}` on standard input.\n"
        ),
        "override",
    );
    assert_eq!(server.seen().last(), Some(&format!("Bearer {TOKEN}")));
}

/// `mode = "token"` with no token anywhere: refused before anything is sent.
#[test]
fn token_mode_with_no_token_asks_for_one() {
    let server = Server::start();
    let host = server.host();
    let home = Home::new(&host, "token", Glab::Absent);
    let line = format!(
        "prmarmot-cli: No token found for {host}. Pass a read_api token to `prmarmot-cli auth \
         login --with-token --host {host}` on standard input.\n"
    );
    for args in COMMANDS {
        assert_refused(&home.run(args, None), &line, &format!("{args:?}"));
    }
    assert!(server.seen().is_empty());
}

/// Automatic mode with no token, glab first on PATH: one that is not
/// signed in, and one that cannot start. glab mode with a glab whose
/// request GitLab refuses names glab's login only.
#[test]
fn a_glab_refusal_names_its_step() {
    let host = "127.0.0.1:9";
    let save = format!("`prmarmot-cli auth login --with-token --host {host}`");
    // A host on a port signs in to glab under its name, the port in its
    // API host.
    let login = "glab auth login --hostname 127.0.0.1 --api-host 127.0.0.1:9";
    for (script, line) in [
        (
            "#!/bin/sh\nexit 1\n",
            format!(
                "prmarmot-cli: glab isn't signed in to {host}. Run `{login}`, or pass a \
                 read_api token to {save} on standard input.\n"
            ),
        ),
        (
            "#!/nonexistent/prmarmot-interpreter\nexit 0\n",
            format!(
                "prmarmot-cli: Couldn't start glab, the GitLab CLI. Check that `glab --version` \
                 runs, or pass a read_api token to {save} on standard input.\n"
            ),
        ),
    ] {
        let home = Home::new(host, "", Glab::StandIn(script));
        for args in COMMANDS {
            assert_refused(&home.run(args, None), &line, &format!("{line} {args:?}"));
        }
    }
    // glab signed in (its status check passes) and GitLab answering its
    // request: 401, the host didn't accept glab's sign-in; as nobody (a
    // null user, what glab without a login for the host gets), glab isn't
    // signed in. `mode = "glab"` names no token; automatic mode does.
    // Its login is for this host and port (`config get api_host`).
    let refused = "#!/bin/sh\n[ \"$1\" = auth ] && exit 0\n\
                   [ \"$1\" = config ] && printf 127.0.0.1:9 && exit 0\n\
                   printf 'HTTP/2.0 401 Unauthorized\\r\\n\\r\\n{}'\nexit 1\n";
    let nobody = "#!/bin/sh\n[ \"$1\" = auth ] && exit 0\n\
                  [ \"$1\" = config ] && printf 127.0.0.1:9 && exit 0\n\
                  printf 'HTTP/2.0 200 OK\\r\\n\\r\\n{\"data\":{\"currentUser\":null}}'\n";
    // A login for the name on another port passes `auth status` but is
    // not a sign-in to this host: automatic mode says glab isn't signed in
    // to it, with the documented command.
    let elsewhere = "#!/bin/sh\n[ \"$1\" = auth ] && exit 0\n\
                     [ \"$1\" = config ] && printf 127.0.0.1:10 && exit 0\n\
                     printf 'HTTP/2.0 200 OK\\r\\n\\r\\n{}'\n";
    for (mode, script, line) in [
        (
            "",
            elsewhere,
            format!(
                "prmarmot-cli: glab isn't signed in to {host}. Run `{login}`, or pass a \
                 read_api token to {save} on standard input.\n"
            ),
        ),
        (
            "glab",
            refused,
            format!("prmarmot-cli: {host} didn't accept glab's sign-in. Run `{login}`.\n"),
        ),
        (
            "",
            refused,
            format!(
                "prmarmot-cli: {host} didn't accept glab's sign-in. Run `{login}`, or pass a \
                 read_api token to {save} on standard input.\n"
            ),
        ),
        (
            "glab",
            nobody,
            format!("prmarmot-cli: glab isn't signed in to {host}. Run `{login}`.\n"),
        ),
        (
            "",
            nobody,
            format!(
                "prmarmot-cli: glab isn't signed in to {host}. Run `{login}`, or pass a \
                 read_api token to {save} on standard input.\n"
            ),
        ),
    ] {
        let home = Home::new(host, mode, Glab::StandIn(script));
        for args in COMMANDS {
            assert_refused(
                &home.run(args, None),
                &line,
                &format!("mode {mode:?} {line} {args:?}"),
            );
        }
    }
}

/// Every file under `root` with its bytes, to tell whether a run changed any.
fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.push((path.clone(), std::fs::read(&path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

/// A token just passed to `auth login --with-token` that GitLab refuses:
/// nothing is saved, so a token saved earlier for the host is still there
/// and still used, and with none saved no store file appears.
#[test]
fn a_refused_supplied_token_saves_nothing() {
    let server = Server::start();
    let host = server.host();
    let line = format!(
        "prmarmot-cli: {host} rejected the token you supplied. Nothing was saved. Pass a \
         different read_api token for {host} to `prmarmot-cli auth login --with-token --host \
         {host}` on standard input.\n"
    );
    // None saved before.
    let home = Home::new(&host, "", Glab::Absent);
    let before = snapshot(&home.root);
    assert_refused(&home.save("fixture-refused", &host), &line, "none saved");
    assert_eq!(snapshot(&home.root), before, "nothing written");

    // One saved before: untouched, and the next run still sends it.
    let home = Home::new(&host, "", Glab::Absent);
    server.accept.store(true, Ordering::SeqCst);
    assert_eq!(home.save(TOKEN, &host).status.code(), Some(0));
    server.accept.store(false, Ordering::SeqCst);
    let before = snapshot(&home.root);
    assert!(
        before.len() > 1,
        "a store file beside the config: {before:?}"
    );
    assert_refused(&home.save("fixture-refused", &host), &line, "one saved");
    assert_eq!(snapshot(&home.root), before, "the saved token untouched");
    server.accept.store(true, Ordering::SeqCst);
    let status = home.run(&["auth", "status"], None);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    assert_eq!(server.seen().last(), Some(&format!("Bearer {TOKEN}")));
}

/// With --host naming another host than the configured one, a sentence
/// names that host; the token-saving command it names saves for that host,
/// the same command with the same --host then finds it, and a run on the
/// configured host does not (it is another host's token).
#[test]
fn the_named_command_saves_for_the_host_the_run_used() {
    let server = Server::start();
    let host = server.host();
    let save = format!("`prmarmot-cli auth login --with-token --host {host}`");
    let (name, _) = host.split_once(':').expect("the loopback server's port");
    let login = format!("glab auth login --hostname {name} --api-host {host}");
    for (mode, glab, line) in [
        (
            "",
            Glab::StandIn("#!/bin/sh\nexit 1\n"),
            format!(
                "prmarmot-cli: glab isn't signed in to {host}. Run `{login}`, or pass a \
                 read_api token to {save} on standard input.\n"
            ),
        ),
        (
            "token",
            Glab::Absent,
            format!(
                "prmarmot-cli: No token found for {host}. Pass a read_api token to {save} on \
                 standard input.\n"
            ),
        ),
    ] {
        let home = Home::new("gitlab.invalid", mode, glab);
        server.accept.store(false, Ordering::SeqCst);
        assert_refused(&home.run(&["mine", "--host", &host], None), &line, mode);
        server.accept.store(true, Ordering::SeqCst);
        assert_eq!(home.save(TOKEN, &host).status.code(), Some(0), "{mode}");
        let status = home.run(&["auth", "status", "--host", &host], None);
        assert_eq!(status.status.code(), Some(0), "{mode}: {status:?}");
        assert_eq!(
            String::from_utf8_lossy(&status.stdout),
            format!("{host}: signed in as morgan via token.\n"),
            "{mode}"
        );
        // The configured host has no token of its own.
        let configured = home.run(&["auth", "status"], None);
        assert_eq!(configured.status.code(), Some(3), "{mode}: {configured:?}");
        assert!(
            String::from_utf8_lossy(&configured.stderr).contains("gitlab.invalid"),
            "{mode}: {configured:?}"
        );
    }
}

/// The third provider's refusal of a token passed to `auth login
/// --with-token` keeps its own text and code, and saves nothing either.
#[test]
fn another_provider_keeps_its_own_refusal_of_a_supplied_token() {
    let server = Server::start();
    let host = server.host();
    let home = Home::new(&host, "", Glab::Absent);
    let config = home
        .root
        .join("config")
        .join("prmarmot")
        .join("config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        text.replace("provider = \"gitlab\"", "provider = \"pushin\""),
    )
    .unwrap();
    let before = snapshot(&home.root);
    assert_refused(
        &home.save("fixture-refused", &host),
        "prmarmot-cli: Pushin rejected the token (HTTP 401): it may be invalid, expired, or \
         revoked\n",
        "pushin",
    );
    assert_eq!(snapshot(&home.root), before, "nothing written");
    assert_eq!(
        server.seen().last(),
        Some(&"Bearer fixture-refused".to_owned())
    );
}
