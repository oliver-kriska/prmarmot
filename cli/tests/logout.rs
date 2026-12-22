//! `auth logout` through the real binary: what it removes, what it leaves, and
//! that it asks first. Every run has its own home, state directory and file
//! token store, and a stand-in `gh` first on PATH, so no real sign-in, keychain
//! or state is ever read. Nothing reaches a hosted service.
#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_local::auth::{FileTokenStore, StoredAuth, TokenStore};

const KINDS: [&str; 3] = ["attention", "reading", "board"];

/// Signed in as `octo`.
const GH_OCTO: &str = r#"case "$1" in auth) echo gh-fixture;; api) echo octo;; *) exit 9;; esac"#;
/// Installed, with no login.
const GH_NOBODY: &str = r#"echo "no oauth token found for github.com" >&2; exit 1"#;
/// Signed in, and GitHub cannot be reached.
const GH_OFFLINE: &str = r#"case "$1" in auth) echo gh-fixture;; *) echo "error connecting to api.github.com" >&2; exit 1;; esac"#;

struct Home {
    root: PathBuf,
    host: String,
}

impl Home {
    fn new(gh: &str) -> Self {
        Self::on("github.com", "", gh)
    }

    fn on(host: &str, auth: &str, gh: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "prmarmot-cli-logout-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        for dir in ["bin", "config/prmarmot", "state/prmarmot"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join("config/prmarmot/config.toml"),
            format!("[auth]\nhost = \"{host}\"\nstore = \"file\"\n{auth}"),
        )
        .unwrap();
        for tool in ["gh", "glab"] {
            let script = if tool == "gh" { gh } else { "exit 1" };
            let path = root.join("bin").join(tool);
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let home = Self {
            root,
            host: host.to_owned(),
        };
        home.keep("updates.toml", "kept");
        home
    }

    fn state(&self, name: &str) -> PathBuf {
        self.root.join("state/prmarmot").join(name)
    }

    fn keep(&self, name: &str, text: &str) {
        fs::write(self.state(name), text).unwrap();
    }

    /// The three files of a GitHub account.
    fn files(&self, login: &str) -> Vec<PathBuf> {
        KINDS
            .iter()
            .map(|kind| self.state(&format!("{kind}-{}-{login}.json", self.host)))
            .collect()
    }

    fn fill(&self, login: &str) {
        let namespace = SnapshotNamespace::new(&self.host, login);
        let text = serde_json::json!({"schema_version": 1, "namespace": namespace}).to_string();
        for path in self.files(login) {
            fs::write(path, &text).unwrap();
        }
    }

    fn has(&self, login: &str) -> bool {
        let there = self
            .files(login)
            .iter()
            .filter(|path| path.exists())
            .count();
        assert!(there == 0 || there == 3, "{login}: {there} of 3 files");
        there == 3
    }

    fn tokens(&self) -> FileTokenStore {
        FileTokenStore {
            path: self.state("auth.json"),
        }
    }

    fn save_token(&self, login: Option<&str>) {
        let mut auth = StoredAuth::pat(&self.host, "ghp_fixture");
        auth.login = login.map(str::to_owned);
        self.tokens().save(&auth).unwrap();
    }

    fn save_device_token(&self, login: &str) {
        let mut auth = StoredAuth::pat(&self.host, "gho_fixture").with_login(login);
        auth.kind = prmarmot_local::auth::TokenKind::Device;
        self.tokens().save(&auth).unwrap();
    }

    fn has_token(&self) -> bool {
        self.tokens().load(&self.host).unwrap().is_some()
    }

    /// Never on a terminal: standard input is empty.
    fn logout(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_prmarmot-cli"))
            .args(["auth", "logout"])
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

#[test]
fn without_a_terminal_nothing_goes_until_yes() {
    let home = Home::new(GH_NOBODY);
    home.save_token(Some("octo"));
    home.fill("octo");
    home.fill("hubot");

    let refused = home.logout(&[], &[]);
    assert_eq!(code(&refused), Some(2), "{refused:?}");
    assert!(out(&refused).is_empty());
    for part in [
        "for octo on github.com",
        "the stored token",
        "cannot be undone",
        "settings and themes stay",
        "Quit PR Marmot first",
        "--yes",
    ] {
        assert!(err(&refused).contains(part), "{part}: {}", err(&refused));
    }
    assert!(home.has("octo") && home.has_token());

    let done = home.logout(&["--yes"], &[]);
    assert_eq!(code(&done), Some(0), "{done:?}");
    assert!(err(&done).contains("while PR Marmot is open, it writes these files again"));
    assert!(out(&done).contains("Removed what PR Marmot kept for octo on github.com."));
    assert!(out(&done).contains("Removed the stored token for github.com."));
    assert!(out(&done).contains("https://github.com/settings/applications"));
    assert!(!home.has("octo") && !home.has_token());
    assert!(home.has("hubot"), "another account's files stay");
    assert!(home.state("updates.toml").exists());
    assert!(home.root.join("config/prmarmot/config.toml").exists());

    // Again: nothing to remove, so nothing to confirm.
    let again = home.logout(&[], &[]);
    assert_eq!(code(&again), Some(0), "{again:?}");
    assert_eq!(out(&again), "No stored token for github.com.\n");
}

#[test]
fn a_github_cli_login_loses_its_files_and_stays_signed_in() {
    let home = Home::new(GH_OCTO);
    home.fill("octo");
    let refused = home.logout(&[], &[]);
    assert_eq!(code(&refused), Some(2));
    assert!(err(&refused).contains("so does the GitHub CLI login"));
    assert!(!err(&refused).contains("stored token"), "{}", err(&refused));

    let done = home.logout(&["--yes"], &[]);
    assert_eq!(code(&done), Some(0), "{done:?}");
    assert!(!home.has("octo"));
    let again = home.logout(&[], &[]);
    assert_eq!(code(&again), Some(0));
    assert_eq!(
        out(&again),
        "PR Marmot keeps nothing for octo on github.com.\n"
    );
}

#[test]
fn a_pasted_token_in_use_says_the_github_cli_login_is_next() {
    for (gh, next) in [(GH_OCTO, true), (GH_NOBODY, false)] {
        let home = Home::new(gh);
        home.save_token(Some("hubot"));
        let refused = home.logout(&[], &[]);
        assert_eq!(code(&refused), Some(2));
        let said = err(&refused);
        assert!(said.contains("for hubot on github.com, and the stored token"));
        assert_eq!(
            said.contains("so does the GitHub CLI login"),
            next,
            "{said}"
        );
    }
}

#[test]
fn a_token_beside_the_github_cli_login_goes_alone() {
    let home = Home::new(GH_OCTO);
    for (token, own_files_go) in [("hubot", true), ("octo", false)] {
        home.save_device_token(token);
        home.fill("octo");
        home.fill("hubot");
        let done = home.logout(&["--yes"], &[]);
        assert_eq!(code(&done), Some(0), "{done:?}");
        assert!(out(&done).contains("octo is still signed in through the GitHub CLI login."));
        assert!(!home.has_token());
        assert!(home.has("octo"), "the live account's files stay");
        assert_eq!(home.has("hubot"), !own_files_go);
    }

    // Nobody can say who gh is: the token's files could be the live ones.
    let home = Home::new(GH_OFFLINE);
    home.save_device_token("hubot");
    home.fill("hubot");
    let done = home.logout(&["--yes"], &[]);
    assert_eq!(code(&done), Some(1), "{done:?}");
    assert!(err(&done).contains("could not find out who is signed in"));
    assert!(!home.has_token() && home.has("hubot"));
}

#[test]
fn an_account_nobody_can_name_keeps_its_files_and_fails() {
    // Port 1 on this computer: refused at once, and nothing leaves it.
    let home = Home::on("127.0.0.1:1", "mode = \"token\"\n", GH_NOBODY);
    home.save_token(None);
    home.keep("attention-127.0.0.1_1-octo.json", "{}");
    let done = home.logout(&["--yes"], &[]);
    assert_eq!(code(&done), Some(1), "{done:?}");
    assert!(err(&done).contains("could not find out which account"));
    assert!(!home.has_token());
    assert!(home.state("attention-127.0.0.1_1-octo.json").exists());

    // PRMARMOT_TOKEN, and no way to ask whose it is: nothing to remove.
    let supplied = home.logout(&["--yes"], &[("PRMARMOT_TOKEN", "ghp_fixture")]);
    assert_eq!(code(&supplied), Some(1), "{supplied:?}");
    assert!(home.state("attention-127.0.0.1_1-octo.json").exists());
}

#[test]
fn a_file_that_cannot_go_keeps_the_token() {
    let home = Home::new(GH_NOBODY);
    home.save_token(Some("octo"));
    // A directory in the file's place.
    fs::create_dir(home.state("reading-github.com-octo.json")).unwrap();
    let kept = home.logout(&["--yes"], &[]);
    assert_eq!(code(&kept), Some(1), "{kept:?}");
    assert!(err(&kept).contains("octo on github.com is still connected"));
    assert!(err(&kept).contains("reading-github.com-octo.json"));
    assert!(out(&kept).is_empty() && home.has_token());
}

/// One whole request, body included: closing a socket with bytes still unread
/// resets the connection, and the answer is lost.
fn read_request(socket: &mut TcpStream) {
    let mut reader = BufReader::new(socket);
    let (mut line, mut length) = (String::new(), 0);
    while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        line.clear();
    }
    let _ = reader.read_exact(&mut vec![0; length]);
}

/// A token from the environment, checked with a stand-in for the provider on
/// 127.0.0.1: its account's files go, and the variable is the person's.
#[test]
fn a_token_from_the_environment_loses_its_accounts_files() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            read_request(&mut socket);
            let body = r#"{"data":{"currentUser":{"username":"morgan"},"metadata":{"version":"17.0.0","enterprise":false}}}"#;
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let home = Home::on(
        &format!("127.0.0.1:{port}"),
        "provider = \"gitlab\"\n",
        GH_NOBODY,
    );
    let file = format!("attention-gitlab+127.0.0.1_{port}+morgan.json");
    home.keep(&file, "{}");
    let token = [("PRMARMOT_GITLAB_TOKEN", "fixture-only")];
    let refused = home.logout(&[], &token);
    assert_eq!(code(&refused), Some(2), "{refused:?}");
    assert!(err(&refused).contains("so does PRMARMOT_GITLAB_TOKEN"));
    assert!(home.state(&file).exists());
    let done = home.logout(&["--yes"], &token);
    assert_eq!(code(&done), Some(0), "{done:?}");
    assert!(!home.state(&file).exists());
}
