//! A door for one glab read that opens to one host.
//!
//! glab follows redirects, and with a personal access token it sends the
//! token along to wherever one leads (measured, glab 1.141.0). An uploads
//! answer may be a redirect to a storage host, so for that read glab is
//! given a proxy of our own: a listener on 127.0.0.1 that answers
//! `CONNECT` for the signed-in host and port, and refuses everything else
//! before a byte goes on. What passes is glab's TLS with that host; nothing
//! here can read it.
//!
//! What glab (Go) does with the proxy variables, each measured with that
//! version against local servers: `HTTPS_PROXY` carries every `https`
//! request and `HTTP_PROXY` every `http` one, so both are set;
//! `NO_PROXY` opens a way around them and `REQUEST_METHOD` turns
//! `HTTP_PROXY` off, so both are removed; `ALL_PROXY` is not read.
//!
//! **Known limit.** Go sends no loopback address to a proxy, whatever the
//! variables say, so a redirect from the signed-in host to `localhost` or
//! `127.0.0.1` is followed past this door, credential included. Only that
//! host, which holds the credential already, can send one, and nothing
//! leaves this computer for any other host or port.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Connections taken in one door's life; after them it is closed. glab
/// makes one, or two when it tries a refusal again.
const MAX_CONNECTIONS: usize = 4;
/// The most read of a request before it is refused.
const MAX_HEAD_BYTES: usize = 8 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Addresses of the host tried, sharing that time.
const MAX_ADDRESSES: usize = 4;
/// How often the listener looks whether its read is over.
const LOOK: Duration = Duration::from_millis(5);

/// What sends glab's requests to a proxy.
const PROXIES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"];
/// What would send them around it.
const WAYS_AROUND: [&str; 5] = [
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
    "REQUEST_METHOD",
];

/// Opens a connection to `name:port` within a time.
pub(super) type Dial = fn(&str, Duration) -> io::Result<TcpStream>;

/// Whether a read for `host` can be guarded: the user has set none of the
/// variables this would replace, which are not ours to change, and the host
/// is not this computer, which glab reaches past any proxy.
pub(super) fn possible(host: &str, var: impl Fn(&str) -> Option<OsString>) -> bool {
    let name = match host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((v6, _)) => v6,
        None if host.parse::<IpAddr>().is_ok() => host,
        None => super::host_name(host),
    }
    .to_ascii_lowercase();
    let loopback = name == "localhost"
        || name.ends_with(".localhost")
        // An IPv4 address written as IPv6 is loopback to Go, not to Rust.
        || name
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback());
    let proxied = PROXIES
        .iter()
        .chain(&["ALL_PROXY", "all_proxy", "REQUEST_METHOD"])
        .any(|key| var(key).is_some_and(|value| !value.is_empty()));
    !loopback && !proxied
}

/// The open door. Dropping it closes every connection and waits for its
/// threads to end.
pub(super) struct Guard {
    port: u16,
    door: Arc<Door>,
    listening: Option<JoinHandle<()>>,
}

struct Door {
    /// The one `name:port` it opens to.
    host: String,
    within: Duration,
    dial: Dial,
    passed: AtomicUsize,
    refused: AtomicUsize,
    /// Every connection made, to close them all at the end; `None` once
    /// it is over.
    open: Mutex<Option<Vec<TcpStream>>>,
}

impl Guard {
    /// A door to `host` (port 443 unless it names one) for at most
    /// `within`.
    pub(super) fn open(host: &str, within: Duration, dial: Dial) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let door = Arc::new(Door {
            host: if host.contains(':') {
                host.to_owned()
            } else {
                format!("{host}:443")
            },
            within,
            dial,
            passed: AtomicUsize::new(0),
            refused: AtomicUsize::new(0),
            open: Mutex::new(Some(Vec::new())),
        });
        let shared = door.clone();
        let listening = std::thread::Builder::new()
            .name("glab-guard".into())
            .spawn(move || shared.listen(listener))?;
        Ok(Guard {
            port,
            door,
            listening: Some(listening),
        })
    }

    /// Make `cmd`, and no other process, go through this door.
    pub(super) fn shield(&self, cmd: &mut Command) {
        for key in PROXIES {
            cmd.env(key, format!("http://127.0.0.1:{}", self.port));
        }
        for key in WAYS_AROUND {
            cmd.env_remove(key);
        }
    }

    /// Whether a connection to the host went through.
    pub(super) fn passed(&self) -> bool {
        self.door.passed.load(Ordering::SeqCst) > 0
    }

    /// Whether anything else was asked for: a redirect elsewhere, or a
    /// login that sends to another address. What glab printed is then not
    /// the host's answer.
    pub(super) fn refused(&self) -> bool {
        self.door.refused.load(Ordering::SeqCst) > 0
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        for socket in self.door.open().take().into_iter().flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        if let Some(listening) = self.listening.take() {
            let _ = listening.join();
        }
    }
}

impl Door {
    fn open(&self) -> std::sync::MutexGuard<'_, Option<Vec<TcpStream>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Remember `socket` for the end; `false` when that has come.
    fn keep(&self, socket: &TcpStream) -> bool {
        let Ok(socket) = socket.try_clone() else {
            return false;
        };
        self.open()
            .as_mut()
            .map(|sockets| sockets.push(socket))
            .is_some()
    }

    fn listen(&self, listener: TcpListener) {
        std::thread::scope(|scope| {
            let mut taken = 0;
            // Core reads no clock: the time is counted in looks.
            let mut looks = self.within.as_millis() / LOOK.as_millis();
            while taken < MAX_CONNECTIONS && looks > 0 && self.open().is_some() {
                match listener.accept() {
                    Ok((client, _)) => {
                        taken += 1;
                        if client.set_nonblocking(false).is_ok() && self.keep(&client) {
                            scope.spawn(move || {
                                let _ = self.serve(&client);
                                // The copy kept for the end holds it open.
                                let _ = client.shutdown(Shutdown::Both);
                            });
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        looks -= 1;
                        std::thread::sleep(LOOK);
                    }
                    Err(_) => break,
                }
            }
            // No further connection, while the last ones finish.
            drop(listener);
        });
    }

    fn serve(&self, mut client: &TcpStream) -> io::Result<()> {
        client.set_read_timeout(Some(self.within.max(LOOK)))?;
        if !self.asks_for_the_host(client)? {
            self.refused.fetch_add(1, Ordering::SeqCst);
            return client.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        client.set_read_timeout(None)?;
        let server =
            match (self.dial)(&self.host, self.within.min(CONNECT_TIMEOUT)) {
                Ok(server) => server,
                Err(_) => return client.write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                ),
            };
        if !self.keep(&server) {
            return Ok(());
        }
        self.passed.fetch_add(1, Ordering::SeqCst);
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
        std::thread::scope(|scope| {
            scope.spawn(|| pour(client, &server));
            pour(&server, client);
        });
        Ok(())
    }

    /// Whether the request is `CONNECT` to the host. It is read a byte at a
    /// time and no further than the first one that differs, so a plain
    /// `http` request's headers, where a credential would be, stay unread.
    /// A `CONNECT` is read to its end, so its refusal arrives.
    fn asks_for_the_host(&self, mut client: &TcpStream) -> io::Result<bool> {
        const METHOD: &str = "CONNECT ";
        let wanted = format!("{METHOD}{} HTTP/1.1\r\n", self.host);
        let mut same = true;
        let mut end = [0; 4];
        for at in 0..MAX_HEAD_BYTES {
            let mut byte = [0];
            client.read_exact(&mut byte)?;
            if let Some(want) = wanted.as_bytes().get(at) {
                same &= want.eq_ignore_ascii_case(&byte[0]);
                if !same && at < METHOD.len() {
                    return Ok(false);
                }
            }
            end.rotate_left(1);
            end[3] = byte[0];
            if end == *b"\r\n\r\n" {
                return Ok(same && at >= wanted.len());
            }
        }
        Ok(false)
    }
}

/// Everything from one side to the other, then its end.
fn pour(mut from: &TcpStream, mut to: &TcpStream) {
    let _ = io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Write);
}

/// [`Dial`] over the network: the name's addresses in turn.
pub(super) fn dial(host: &str, within: Duration) -> io::Result<TcpStream> {
    let addresses: Vec<_> = host.to_socket_addrs()?.take(MAX_ADDRESSES).collect();
    let each = within / addresses.len().max(1) as u32;
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in addresses {
        match TcpStream::connect_timeout(&address, each) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WITHIN: Duration = Duration::from_secs(5);

    /// The host's name leads to this computer, on the port it names.
    fn here(host: &str, within: Duration) -> io::Result<TcpStream> {
        let (_, port) = host.rsplit_once(':').unwrap();
        let address = (Ipv4Addr::LOCALHOST, port.parse::<u16>().unwrap()).into();
        TcpStream::connect_timeout(&address, within)
    }

    fn nowhere(host: &str, _: Duration) -> io::Result<TcpStream> {
        panic!("{host} was dialled")
    }

    fn soon(true_now: impl Fn() -> bool) -> bool {
        (0..400).any(|_| {
            let yes = true_now();
            if !yes {
                std::thread::sleep(LOOK);
            }
            yes
        })
    }

    /// Send `request` to the door and read until it closes.
    fn ask(guard: &Guard, request: &str) -> String {
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, guard.port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        // A request refused unread may end in a reset after its answer.
        if let Err(e) = client.read_to_end(&mut answer) {
            let waited = matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            );
            assert!(!waited, "{request}: closed at once");
        }
        String::from_utf8(answer).unwrap()
    }

    #[test]
    fn the_signed_in_host_gives_the_whole_file() {
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = host.local_addr().unwrap().port();
        let file: Vec<u8> = (0..=255).cycle().take(300_000).collect();
        let sent = file.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = host.accept().unwrap();
            let mut hello = [0; 5];
            socket.read_exact(&mut hello).unwrap();
            socket.write_all(&sent).unwrap();
            hello
        });
        let guard = Guard::open(&format!("gitlab.test:{port}"), WITHIN, here).unwrap();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, guard.port)).unwrap();
        client.set_read_timeout(Some(WITHIN)).unwrap();
        write!(
            client,
            "CONNECT GitLab.test:{port} HTTP/1.1\r\nHost: gitlab.test:{port}\r\n\r\n"
        )
        .unwrap();
        let mut answer = [0; 19];
        client.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"HTTP/1.1 200 OK\r\n\r\n");
        client.write_all(b"hello").unwrap();
        let mut got = Vec::new();
        client.read_to_end(&mut got).unwrap();
        assert!(got == file, "{} bytes", got.len());
        assert_eq!(&server.join().unwrap(), b"hello");
        assert!(guard.passed() && !guard.refused());
    }

    /// Another host, the host on another port, a longer or shorter name,
    /// plain `http` and any other method: refused with nothing dialled.
    #[test]
    fn everything_else_is_refused_before_anything_is_dialled() {
        for request in [
            "CONNECT storage.test:443 HTTP/1.1\r\nHost: storage.test:443\r\n\r\n",
            "CONNECT gitlab.test:8443 HTTP/1.1\r\n\r\n",
            "CONNECT gitlab.test:4433 HTTP/1.1\r\n\r\n",
            "CONNECT gitlab.test:44 HTTP/1.1\r\n\r\n",
            "CONNECT gitlab.test HTTP/1.1\r\n\r\n",
            "CONNECT gitlab.test:443\r\n\r\n",
            "GET http://gitlab.test/api/v4/projects/1 HTTP/1.1\r\nPrivate-Token: made-up\r\n\r\n",
            "GET / HTTP/1.1\r\n\r\n",
            "POST http://storage.test/ HTTP/1.1\r\n\r\n",
        ] {
            let guard = Guard::open("gitlab.test", WITHIN, nowhere).unwrap();
            let answer = ask(&guard, request);
            assert!(
                answer.is_empty() || answer.starts_with("HTTP/1.1 403 "),
                "{request}: {answer}"
            );
            if request.starts_with("CONNECT") {
                assert!(!answer.is_empty(), "{request}");
            }
            assert!(soon(|| guard.refused()), "{request}");
            assert!(guard.refused() && !guard.passed(), "{request}");
        }
    }

    /// Nothing listens and no connection stays once the read is over, also
    /// when it ends in the middle of one.
    #[test]
    fn the_door_is_gone_with_its_read() {
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = host.local_addr().unwrap().port();
        let guard = Guard::open(&format!("gitlab.test:{port}"), WITHIN, here).unwrap();
        let door = guard.port;
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, door)).unwrap();
        client.set_read_timeout(Some(WITHIN)).unwrap();
        write!(client, "CONNECT gitlab.test:{port} HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = [0; 19];
        client.read_exact(&mut answer).unwrap();
        let (mut server, _) = host.accept().unwrap();
        server.set_read_timeout(Some(WITHIN)).unwrap();
        // One that never says what it wants.
        let mut silent = TcpStream::connect((Ipv4Addr::LOCALHOST, door)).unwrap();
        silent.set_read_timeout(Some(WITHIN)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let shared = guard.door.clone();
        let (gone, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(guard);
            gone.send(()).unwrap();
        });
        ended.recv_timeout(Duration::from_secs(1)).unwrap();
        // Its threads held the only other counts.
        assert_eq!(Arc::strong_count(&shared), 1);
        for socket in [&mut client, &mut server, &mut silent] {
            assert!(matches!(socket.read(&mut [0; 1]), Ok(0) | Err(_)));
        }
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, door)).is_err());
    }

    #[test]
    fn it_takes_few_connections_and_ends_by_itself() {
        let guard = Guard::open("gitlab.test", WITHIN, nowhere).unwrap();
        for _ in 0..MAX_CONNECTIONS {
            ask(&guard, "GET / HTTP/1.1\r\n\r\n");
        }
        let gone = |port| soon(|| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
        assert!(gone(guard.port), "closed after its last connection");
        let brief = Guard::open("gitlab.test", Duration::from_millis(50), nowhere).unwrap();
        assert!(gone(brief.port), "closed at its time");
    }

    #[test]
    fn a_users_own_proxy_or_a_loopback_host_is_not_guarded() {
        let none = |_: &str| None;
        for host in [
            "gitlab.com",
            "gitlab.example:8443",
            "10.0.0.4",
            "::ffff:10.0.0.4",
            "localhost.example",
        ] {
            assert!(possible(host, none), "{host}");
        }
        for host in [
            "localhost",
            "LocalHost:8443",
            "gitlab.localhost",
            "GitLab.LocalHost:8443",
            "127.0.0.1",
            "127.0.0.1:9",
            "127.8.0.1",
            "::1",
            "[::1]",
            "[::1]:8443",
            "::ffff:127.0.0.1",
            "[::FFFF:127.0.0.1]:8443",
            "[::ffff:7f00:1]",
        ] {
            assert!(!possible(host, none), "{host}");
        }
        for set in PROXIES
            .iter()
            .chain(&["ALL_PROXY", "all_proxy", "REQUEST_METHOD"])
        {
            let var = |key: &str| (key == *set).then(|| "http://proxy.example:3128".into());
            assert!(!possible("gitlab.com", var), "{set}");
        }
        // Set but empty is no proxy.
        assert!(possible("gitlab.com", |_| Some(OsString::new())));
    }
}
