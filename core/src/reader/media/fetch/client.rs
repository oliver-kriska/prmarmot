//! The network half of [`super`]: one `ureq` agent with its own resolver,
//! redirects followed by hand so every hop is checked, and the body read
//! within its bounds.
//!
//! Proxies: like core's GitHub client, the agent takes `ALL_PROXY` /
//! `HTTPS_PROXY` / `HTTP_PROXY` (and `NO_PROXY`) from the environment, so one
//! setting governs both. Through a proxy the target's address is resolved by
//! the proxy, out of this resolver's sight: the host and scheme checks
//! still apply to every hop, the private-address check does not. The proxy
//! itself may sit on the reader's own network and is never refused.
//!
//! Time: core reads no clock, so the caller passes the time a picture has
//! left (`remaining`, from its own clock): it is asked before the wait for
//! a turn and before every request, each request gets at most that long
//! (pictures and probes are capped at [`REQUEST_TIMEOUT`]; full video
//! downloads use the caller's deadline), and at zero the fetch ends as
//! a failure worth retrying with no further request. [`CONNECT_TIMEOUT`]
//! bounds resolving and connecting. Each range makes at most
//! `MAX_REDIRECTS + 1` requests. A fetch waits for its turn among
//! [`MAX_CONCURRENT_FETCHES`] only within its time.

use std::io::Read;
use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use ureq::config::Config;
use ureq::http::{Response, Uri};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::Body;

use super::super::header::{sniff, Sniffed};
use super::super::network::is_public;
use super::super::video::{inspect, Format, Video, HEAD, MAX_VIDEO_BYTES, TAIL};
use super::hop::{first_hop, next_hop, Hop};
use super::{
    Fetched, LoadTicket, Refused, TooLarge, Unsupported, MAX_CONCURRENT_FETCHES,
    MAX_IMAGE_WIRE_BYTES, MAX_REDIRECTS,
};

pub mod own;
pub mod preview;
use preview::Preview;

/// To resolve a host and to connect to it.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The whole of one picture or probe request, its body included.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadError {
    /// A refused signed address: ask for a fresh one.
    Expired,
    TooLarge,
    /// Not a supported movie, or no longer the format or size probed.
    Invalid,
    Failed,
}

/// What the reader accepts: the kinds the app decodes.
const ACCEPT: &str = "image/png, image/jpeg, image/gif, image/webp";
/// The `User-Agent` for any host that is not GitHub's: no version.
const OTHER_AGENT: &str = "PR Marmot";
/// Bytes read at a time.
const CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy)]
enum Transfer<'a> {
    Image,
    Probe(&'a str),
    Download,
}

/// Fetches media for a [`LoadTicket`].
pub trait MediaFetch: Send + Sync {
    /// `remaining`: the time this picture has left, from the caller's clock
    /// (core reads none). Asked before the wait for a turn and before every
    /// request; each request gets at most that long, and at zero the fetch
    /// ends as a failure worth retrying, with no further request.
    fn fetch(&self, ticket: &LoadTicket, remaining: &dyn Fn() -> Duration) -> Fetched;

    /// Check an upload for a video without downloading a picture or file.
    fn probe(&self, _: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
        Fetched::Unsupported(Unsupported::Other)
    }

    /// Keep the checked probe ranges for a single first-frame attempt.
    fn probe_preview(
        &self,
        ticket: &LoadTicket,
        remaining: &dyn Fn() -> Duration,
    ) -> (Fetched, Option<Preview>) {
        (self.probe(ticket, remaining), None)
    }

    /// Stream a previously identified GitHub movie. The caller owns the
    /// deadline and writer, and must discard partial output on any error.
    fn download(
        &self,
        _: &LoadTicket,
        _: Video,
        _: &dyn Fn() -> Duration,
        _: &mut dyn std::io::Write,
    ) -> Result<(), DownloadError> {
        Err(DownloadError::Failed)
    }
}

/// The `ureq` fetcher. It holds no credential and is given none.
pub struct UreqFetch {
    agent: ureq::Agent,
    github_agent: String,
    gate: Arc<Gate>,
    /// The longest picture or probe request, and longest wait for a turn.
    wait: Duration,
    #[cfg(test)]
    plain_http: bool,
}

impl UreqFetch {
    /// A fetcher whose `User-Agent` to GitHub names `app_version`.
    pub fn new(app_version: &str) -> Self {
        let config = config(REQUEST_TIMEOUT, CONNECT_TIMEOUT, true);
        UreqFetch {
            agent: agent(config, PublicResolver::default()),
            github_agent: format!("PR Marmot/{app_version}"),
            gate: Arc::default(),
            wait: REQUEST_TIMEOUT,
            #[cfg(test)]
            plain_http: false,
        }
    }

    fn send(
        &self,
        url: &str,
        github: bool,
        limit: Duration,
        transfer: Transfer<'_>,
    ) -> Result<Response<Body>, ureq::Error> {
        #[cfg(test)]
        let wire = if self.plain_http {
            url.replacen("https://", "http://", 1)
        } else {
            url.to_owned()
        };
        #[cfg(not(test))]
        let wire = url;
        let agent = if github {
            self.github_agent.as_str()
        } else {
            OTHER_AGENT
        };
        let request = self.agent.get(wire).header("User-Agent", agent);
        let request = match transfer {
            Transfer::Image => request.header("Accept", ACCEPT),
            Transfer::Probe(range) => request.header("Range", range).header("Accept", "*/*"),
            Transfer::Download => request.header("Accept", "*/*"),
        };
        request.config().timeout_global(Some(limit)).build().call()
    }

    fn request(
        &self,
        ticket: &LoadTicket,
        remaining: &dyn Fn() -> Duration,
        transfer: Transfer<'_>,
    ) -> Result<Response<Body>, Fetched> {
        let mut hop = first_hop(ticket);
        for redirects in 0..=MAX_REDIRECTS {
            let (url, github) = match hop {
                Hop::Go { url, github } => (url, github),
                Hop::Stop(result) => return Err(result),
            };
            let left = remaining();
            if left.is_zero() {
                return Err(FAILED);
            }
            let limit = match transfer {
                Transfer::Download => left,
                _ => left.min(self.wait),
            };
            let response = self
                .send(&url, github, limit, transfer)
                .map_err(transport_error)?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirects == MAX_REDIRECTS {
                    return Err(Fetched::Refused(Refused::TooManyRedirects));
                }
                let Some(location) = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(Fetched::Failed {
                        status: Some(status),
                        retry: false,
                    });
                };
                hop = next_hop(ticket, &url, location);
                continue;
            }
            if (200..300).contains(&status) {
                return Ok(response);
            }
            return Err(refused_status(ticket, status));
        }
        Err(Fetched::Refused(Refused::TooManyRedirects))
    }

    fn load(
        &self,
        ticket: &LoadTicket,
        remaining: &dyn Fn() -> Duration,
        probe: bool,
        preview: Option<&mut Option<Preview>>,
    ) -> Fetched {
        let left = remaining();
        if left.is_zero() {
            return FAILED;
        }
        let Some(_turn) = self.gate.enter(self.wait.min(left)) else {
            return FAILED;
        };
        let transfer = if probe {
            Transfer::Probe("bytes=0-65535")
        } else {
            Transfer::Image
        };
        let response = match self.request(ticket, remaining, transfer) {
            Ok(response) => response,
            Err(result) => return result,
        };
        let partial = response.status() == 206;
        let total = if partial {
            let Some(size) = range_size(&response, false) else {
                return FAILED;
            };
            Some(size)
        } else {
            response.body().content_length()
        };
        let mut validator = preview.as_ref().and_then(|_| preview::validator(&response));
        let inspect_video = |head: &[u8]| {
            let mut expired = false;
            let mut suffix = None;
            let video = inspect(head, total, || {
                let total = total?;
                if probe && !partial {
                    return None; // The server ignored Range.
                }
                let expected = validator.take();
                let tail = Transfer::Probe("bytes=-131072");
                let response = match self.request(ticket, remaining, tail) {
                    Ok(response) => response,
                    Err(error) => {
                        expired = error == Fetched::Expired;
                        return None;
                    }
                };
                if response.status() != 206 || range_size(&response, true)? != total {
                    return None;
                }
                let tag = preview::validator(&response);
                let bytes = prefix(response, total.min(TAIL), true).ok()?;
                if expected.is_some() && expected == tag {
                    validator = tag;
                    suffix = Some(bytes.clone());
                }
                Some(bytes)
            });
            if let (Some(slot), Some(tag), Some(video)) = (preview, validator, video) {
                *slot = Preview::new(self, ticket, video, tag, head, suffix);
            }
            if expired {
                Fetched::Expired
            } else {
                video.map_or_else(
                    || {
                        let kind = if sniff(head) == Sniffed::Video {
                            Unsupported::Video
                        } else {
                            Unsupported::Other
                        };
                        Fetched::Unsupported(kind)
                    },
                    Fetched::Video,
                )
            }
        };
        if probe {
            match prefix(response, total.unwrap_or(HEAD).min(HEAD), partial) {
                Ok(head) => inspect_video(&head),
                Err(error) => error,
            }
        } else {
            read(response, ticket.accepted_host().is_none(), inspect_video)
        }
    }
}

const FAILED: Fetched = Fetched::Failed {
    status: None,
    retry: true,
};

impl MediaFetch for UreqFetch {
    fn fetch(&self, ticket: &LoadTicket, remaining: &dyn Fn() -> Duration) -> Fetched {
        self.load(ticket, remaining, false, None)
    }

    fn probe(&self, ticket: &LoadTicket, remaining: &dyn Fn() -> Duration) -> Fetched {
        self.load(ticket, remaining, true, None)
    }

    fn probe_preview(
        &self,
        ticket: &LoadTicket,
        remaining: &dyn Fn() -> Duration,
    ) -> (Fetched, Option<Preview>) {
        let mut preview = None;
        let result = self.load(ticket, remaining, true, Some(&mut preview));
        (result, preview)
    }

    fn download(
        &self,
        ticket: &LoadTicket,
        video: Video,
        remaining: &dyn Fn() -> Duration,
        output: &mut dyn std::io::Write,
    ) -> Result<(), DownloadError> {
        use DownloadError::{Expired, Failed, Invalid, TooLarge};

        if ticket.accepted_host().is_some() || !matches!(video.format, Format::Mp4 | Format::Mov) {
            return Err(Invalid);
        }
        if video.bytes.is_some_and(|n| n > MAX_VIDEO_BYTES) {
            return Err(TooLarge);
        }
        let left = remaining();
        if left.is_zero() {
            return Err(Failed);
        }
        let _turn = self.gate.enter(self.wait.min(left)).ok_or(Failed)?;
        let response = self
            .request(ticket, remaining, Transfer::Download)
            .map_err(|error| match error {
                Fetched::Expired => Expired,
                _ => Failed,
            })?;
        if response.status() != 200 {
            return Err(Failed);
        }
        // Check the wire declaration even when decoding hides the length.
        let declared = match response.headers().get("content-length") {
            Some(value) => {
                let length = value.to_str().map_err(|_| Invalid)?;
                Some(length.parse::<u64>().map_err(|_| Invalid)?)
            }
            None => None,
        };
        if declared.is_some_and(|n| n > MAX_VIDEO_BYTES) {
            return Err(TooLarge);
        }
        if video.bytes.zip(declared).is_some_and(|(a, b)| a != b) {
            return Err(Invalid);
        }

        // Read one byte past the expected end to detect an overrun. Hold
        // the prefix back until inspected, then reuse it for each chunk.
        let expected = video.bytes.or(declared);
        let mut reader = response
            .into_body()
            .into_reader()
            .take(expected.unwrap_or(MAX_VIDEO_BYTES) + 1);
        let mut chunk = vec![0; HEAD as usize];
        let mut buffered = 0;
        let mut written = 0;
        loop {
            if remaining().is_zero() {
                return Err(Failed);
            }
            let n = match reader.read(&mut chunk[buffered..]) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Failed),
            };
            buffered += n;
            let total = written + buffered as u64;
            if total > MAX_VIDEO_BYTES {
                return Err(TooLarge);
            }
            if expected.is_some_and(|size| total > size || (n == 0 && total != size)) {
                return Err(Invalid);
            }
            if written == 0 {
                if n != 0 && buffered < chunk.len() {
                    continue;
                }
                let found = inspect(&chunk[..buffered], expected, || None);
                if found.map(|v| v.format) != Some(video.format) {
                    return Err(Invalid);
                }
            }
            // Unlike write_all, do not retry an Interrupted cancellation.
            let mut pending = &chunk[..buffered];
            while !pending.is_empty() {
                if remaining().is_zero() {
                    return Err(Failed);
                }
                match output.write(pending) {
                    Ok(0) | Err(_) => return Err(Failed),
                    Ok(count) => pending = &pending[count..],
                }
            }
            if n == 0 {
                return Ok(());
            }
            written = total;
            buffered = 0;
        }
    }
}

/// A 206 length is the part's, not the file's. Only combine exact ranges.
fn range_size(response: &Response<Body>, tail: bool) -> Option<u64> {
    let value = response.headers().get("content-range")?.to_str().ok()?;
    let (range, size) = value.strip_prefix("bytes ")?.split_once('/')?;
    let size = size.parse::<u64>().ok()?;
    let (start, end) = if tail {
        (size.saturating_sub(TAIL), size.checked_sub(1)?)
    } else {
        (0, size.min(HEAD).checked_sub(1)?)
    };
    (range == format!("{start}-{end}")
        && response
            .body()
            .content_length()
            .is_none_or(|n| n == end - start + 1))
    .then_some(size)
}

fn prefix(response: Response<Body>, limit: u64, exact: bool) -> Result<Vec<u8>, Fetched> {
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| FAILED)?;
    if exact && bytes.len() as u64 != limit {
        return Err(FAILED);
    }
    Ok(bytes)
}

/// The agent's settings. `env_proxy`: take a proxy from the environment,
/// as core's GitHub client does (tests turn it off).
fn config(request: Duration, connect: Duration, env_proxy: bool) -> Config {
    let builder = Config::builder();
    let builder = if env_proxy {
        builder
    } else {
        builder.proxy(None)
    };
    builder
        .http_status_as_error(false)
        // Every redirect comes back here, to be checked before it is taken.
        .max_redirects(0)
        .timeout_global(Some(request))
        .timeout_resolve(Some(connect))
        .timeout_connect(Some(connect))
        // No automatic headers: the request names its own User-Agent and
        // Accept, and asks for no compression (pictures are compressed).
        .user_agent("")
        .accept("")
        .accept_encoding("")
        .build()
}

/// The agent with the resolver that refuses private addresses. Written
/// against ureq 3.5.2's `unversioned` resolver API, which may change in a
/// minor release: a change breaks the build, and
/// `private_addresses_are_refused_before_connecting` pins the behaviour.
fn agent(config: Config, resolver: PublicResolver) -> ureq::Agent {
    ureq::Agent::with_parts(config, DefaultConnector::new(), resolver)
}

/// An answer that is neither a picture nor a redirect.
fn refused_status(ticket: &LoadTicket, status: u16) -> Fetched {
    if ticket.expires_at().is_some() && matches!(status, 400 | 403 | 404) {
        return Fetched::Expired;
    }
    Fetched::Failed {
        status: Some(status),
        retry: status == 429 || status >= 500,
    }
}

fn transport_error(e: ureq::Error) -> Fetched {
    match e {
        ureq::Error::Io(io) if io.get_ref().is_some_and(|inner| inner.is::<NotPublic>()) => {
            Fetched::Refused(Refused::PrivateAddress)
        }
        ureq::Error::BodyExceedsLimit(_) => Fetched::TooLarge(TooLarge::Bytes),
        _ => Fetched::Failed {
            status: None,
            retry: true,
        },
    }
}

/// The body, read within [`MAX_IMAGE_WIRE_BYTES`] and stopped as soon as
/// its first bytes say it is not a picture we show.
fn read(response: Response<Body>, github: bool, video: impl FnOnce(&[u8]) -> Fetched) -> Fetched {
    let html = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|kind| {
            kind.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/html")
        });
    if html {
        return Fetched::Unsupported(Unsupported::Html);
    }
    let body = response.into_body();
    let oversized = body
        .content_length()
        .is_some_and(|declared| declared > MAX_IMAGE_WIRE_BYTES);
    let mut reader = body
        .into_with_config()
        .limit(MAX_IMAGE_WIRE_BYTES + 1)
        .reader();
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    let mut image = None;
    loop {
        let limit = if bytes.len() < 12 {
            CHUNK - bytes.len()
        } else {
            CHUNK
        };
        let n = match reader.read(&mut chunk[..limit]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return transport_error(ureq::Error::from(e)),
        };
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.len() as u64 > MAX_IMAGE_WIRE_BYTES {
            return Fetched::TooLarge(TooLarge::Bytes);
        }
        if image.is_none() {
            let found = sniff(&bytes);
            if github && found == Sniffed::Video {
                let left = HEAD - bytes.len() as u64;
                if reader.take(left).read_to_end(&mut bytes).is_err() {
                    return FAILED;
                }
                return video(&bytes);
            }
            if oversized && bytes.len() >= 12 {
                return Fetched::TooLarge(TooLarge::Bytes);
            }
            match found {
                Sniffed::NeedMore => {}
                found => match judged(found) {
                    Ok(size) => image = Some(size),
                    Err(result) => return result,
                },
            }
        }
    }
    let found = image.map_or_else(|| judged(sniff(&bytes)), Ok);
    match found {
        Ok((kind, width, height)) => Fetched::Loaded {
            bytes,
            kind,
            width,
            height,
        },
        Err(result) => result,
    }
}

type Size = (super::super::header::ImageKind, u32, u32);

/// A sniffed start as a picture to keep reading, or the result to end on.
/// A body that ended before its header could be read is not a picture.
fn judged(found: Sniffed) -> Result<Size, Fetched> {
    match found {
        Sniffed::Image { .. } if found.too_large() => Err(Fetched::TooLarge(TooLarge::Pixels)),
        Sniffed::Image {
            kind,
            width,
            height,
        } => Ok((kind, width, height)),
        Sniffed::Html => Err(Fetched::Unsupported(Unsupported::Html)),
        Sniffed::Svg => Err(Fetched::Unsupported(Unsupported::Svg)),
        Sniffed::Video => Err(Fetched::Unsupported(Unsupported::Video)),
        Sniffed::Other | Sniffed::NeedMore => Err(Fetched::Unsupported(Unsupported::Other)),
    }
}

/// At most [`MAX_CONCURRENT_FETCHES`] fetches at once.
#[derive(Default)]
struct Gate {
    busy: Mutex<usize>,
    free: Condvar,
}

struct Turn<'a>(&'a Gate);

impl Gate {
    const fn new() -> Self {
        Gate {
            busy: Mutex::new(0),
            free: Condvar::new(),
        }
    }

    /// A turn, waiting at most `wait` for one.
    fn enter(&self, wait: Duration) -> Option<Turn<'_>> {
        let busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut busy, _) = self
            .free
            .wait_timeout_while(busy, wait, |busy| *busy >= MAX_CONCURRENT_FETCHES)
            .unwrap_or_else(PoisonError::into_inner);
        if *busy >= MAX_CONCURRENT_FETCHES {
            return None;
        }
        *busy += 1;
        Some(Turn(self))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut busy = self.0.busy.lock().unwrap_or_else(PoisonError::into_inner);
        *busy = busy.saturating_sub(1);
        self.0.free.notify_one();
    }
}

/// The marker inside the error a refused address gives.
#[derive(Debug)]
struct NotPublic;

impl std::fmt::Display for NotPublic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the host resolved to a private network address")
    }
}

impl std::error::Error for NotPublic {}

/// ureq's resolver, keeping only public addresses ([`is_public`]). The
/// connection goes to exactly the addresses kept, so a name cannot resolve
/// one way for the check and another for the connection.
#[derive(Debug, Default)]
struct PublicResolver {
    inner: DefaultResolver,
    /// Tests only: names and the address each stands for, and whether that
    /// address is the test server (let through) or checked like any other.
    /// Any other name is not found: a test never reaches DNS.
    #[cfg(test)]
    names: Option<Vec<(String, SocketAddr, bool)>>,
}

impl PublicResolver {
    fn kept(
        &self,
        found: impl IntoIterator<Item = SocketAddr>,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut kept = self.empty();
        for addr in found {
            if is_public(addr.ip()) {
                kept.push(addr);
            }
        }
        if kept.is_empty() {
            return Err(ureq::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                NotPublic,
            )));
        }
        Ok(kept)
    }
}

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        // The proxy the reader set is theirs to choose, wherever it is.
        if let Some(proxy) = config.proxy() {
            if uri.host() == Some(proxy.host()) {
                return self.inner.resolve(uri, config, timeout);
            }
        }
        #[cfg(test)]
        if let Some(names) = &self.names {
            let host = uri.host().unwrap_or("");
            if let Some((_, addr, server)) = names.iter().find(|(name, _, _)| name == host) {
                if *server {
                    let mut out = self.empty();
                    out.push(*addr);
                    return Ok(out);
                }
                return self.kept([*addr]);
            }
            return match host.parse::<std::net::IpAddr>() {
                Ok(ip) => self.kept([SocketAddr::new(ip, 443)]),
                Err(_) => Err(ureq::Error::HostNotFound),
            };
        }
        let found = self.inner.resolve(uri, config, timeout)?;
        self.kept(found.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::header::tests::{jpeg, png};
    use super::super::super::header::ImageKind;
    use super::super::super::policy;
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const UUID: &str = "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";
    const STORAGE: &str = "github-production-user-asset-6210df.s3.amazonaws.com";
    const VERSION: &str = "9.9.9";

    /// One request the test server received.
    #[derive(Debug, Clone)]
    struct Seen {
        host: String,
        path: String,
        headers: Vec<(String, String)>,
    }

    enum Reply {
        /// Status, extra headers, body; `length: false` sends no
        /// Content-Length (the body runs to the end of the connection).
        Full {
            status: u16,
            headers: Vec<(&'static str, String)>,
            body: Vec<u8>,
            length: bool,
        },
        /// A body sent one byte at a time, slowly.
        Trickle,
        /// An MP4 padded to this size without buffering it or declaring a length.
        Movie(u64),
        /// A reply after a pause.
        Slow(Duration, Vec<u8>),
    }

    fn ok(body: Vec<u8>) -> Reply {
        Reply::Full {
            status: 200,
            headers: vec![("Content-Type", "image/png".into())],
            body,
            length: true,
        }
    }

    fn status(code: u16) -> Reply {
        Reply::Full {
            status: code,
            headers: vec![("Content-Type", "application/xml".into())],
            body: b"<?xml version=\"1.0\"?><Error/>".to_vec(),
            length: true,
        }
    }

    fn redirect(to: &str) -> Reply {
        Reply::Full {
            status: 302,
            headers: vec![("Location", to.to_owned())],
            body: Vec::new(),
            length: true,
        }
    }

    type Routes = HashMap<String, Arc<dyn Fn() -> Reply + Send + Sync>>;

    /// A loopback HTTP server, written for these tests: it answers by host
    /// and path, records every request head, and counts the most requests
    /// it held unanswered at once.
    struct Server {
        port: u16,
        seen: Arc<Mutex<Vec<Seen>>>,
        peak: Arc<AtomicUsize>,
    }

    impl Server {
        fn start(routes: Vec<(&str, Reply)>) -> Server {
            let routes: Routes = routes
                .into_iter()
                .map(|(key, reply)| {
                    let reply = Arc::new(Mutex::new(Some(reply)));
                    let shared: Arc<dyn Fn() -> Reply + Send + Sync> = Arc::new(move || {
                        // A route answers the same way every time.
                        let guard = reply.lock().unwrap();
                        clone_reply(guard.as_ref().unwrap())
                    });
                    (key.to_owned(), shared)
                })
                .collect();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let peak = Arc::new(AtomicUsize::new(0));
            let active = Arc::new(AtomicUsize::new(0));
            let routes = Arc::new(routes);
            {
                let (seen, peak) = (seen.clone(), peak.clone());
                std::thread::spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let (seen, peak, active, routes) =
                            (seen.clone(), peak.clone(), active.clone(), routes.clone());
                        std::thread::spawn(move || {
                            let held = Held {
                                now: &active,
                                peak: &peak,
                            };
                            serve(stream, &seen, &routes, &held);
                        });
                    }
                });
            }
            Server { port, seen, peak }
        }

        fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }

        fn requests_to(&self, host: &str) -> usize {
            self.seen().iter().filter(|s| s.host == host).count()
        }

        /// A fetcher whose names all lead to this server, except those in
        /// `checked`, which resolve to the address given and are checked.
        fn fetcher(&self, checked: &[(&str, &str)]) -> UreqFetch {
            let here = SocketAddr::from(([127, 0, 0, 1], self.port));
            let mut names: Vec<(String, SocketAddr, bool)> = [
                "github.com",
                STORAGE,
                "raw.githubusercontent.com",
                "private-user-images.githubusercontent.com",
                "camo.githubusercontent.com",
                "a.example",
                "b.example",
                "tracker.example",
            ]
            .iter()
            .map(|name| (name.to_string(), here, true))
            .collect();
            for (name, ip) in checked {
                let ip: std::net::IpAddr = ip.parse().unwrap();
                names.push((name.to_string(), SocketAddr::new(ip, self.port), false));
            }
            let resolver = PublicResolver {
                inner: DefaultResolver::default(),
                names: Some(names),
            };
            // No proxy, whatever the environment holds.
            let config = config(
                Duration::from_millis(1500),
                Duration::from_millis(500),
                false,
            );
            UreqFetch {
                agent: agent(config, resolver),
                github_agent: format!("PR Marmot/{VERSION}"),
                gate: Arc::default(),
                wait: Duration::from_millis(1500),
                plain_http: true,
            }
        }

        /// Every request carried only Host, User-Agent and Accept; the
        /// version only to GitHub and its storage; never Authorization,
        /// Cookie, Referer or Accept-Encoding.
        fn assert_clean(&self) {
            let seen = self.seen();
            for request in &seen {
                let names: Vec<&str> = request.headers.iter().map(|(n, _)| n.as_str()).collect();
                for name in &names {
                    assert!(
                        matches!(*name, "host" | "user-agent" | "accept" | "range"),
                        "{name} sent to {} {}",
                        request.host,
                        request.path
                    );
                }
                for absent in [
                    "authorization",
                    "cookie",
                    "referer",
                    "accept-encoding",
                    "proxy-authorization",
                ] {
                    assert!(!names.contains(&absent));
                }
                let agent = &request
                    .headers
                    .iter()
                    .find(|(n, _)| n == "user-agent")
                    .expect("a User-Agent")
                    .1;
                let github = request.host == "github.com"
                    || request.host.ends_with(".githubusercontent.com")
                    || request.host == STORAGE;
                let want = if github {
                    format!("PR Marmot/{VERSION}")
                } else {
                    "PR Marmot".to_owned()
                };
                assert_eq!(agent, &want, "{}", request.host);
            }
        }
    }

    fn clone_reply(reply: &Reply) -> Reply {
        match reply {
            Reply::Full {
                status,
                headers,
                body,
                length,
            } => Reply::Full {
                status: *status,
                headers: headers.clone(),
                body: body.clone(),
                length: *length,
            },
            Reply::Trickle => Reply::Trickle,
            Reply::Movie(size) => Reply::Movie(*size),
            Reply::Slow(pause, body) => Reply::Slow(*pause, body.clone()),
        }
    }

    /// The requests the server holds unanswered. A request is counted from
    /// the moment its pause starts until just before its answer is written:
    /// the fetch that sent it cannot have finished inside that span, so the
    /// count never runs ahead of the fetches in flight. Counting until the
    /// serving thread ended did: a fetch could finish and the next one be
    /// accepted before the first thread had counted itself out.
    struct Held<'a> {
        now: &'a AtomicUsize,
        peak: &'a AtomicUsize,
    }

    fn serve(mut stream: TcpStream, seen: &Mutex<Vec<Seen>>, routes: &Routes, held: &Held) {
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let mut lines = head.split("\r\n");
        let path = lines
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .unwrap_or("")
            .to_owned();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        let host = headers
            .iter()
            .find(|(n, _)| n == "host")
            .map(|(_, v)| v.split(':').next().unwrap_or("").to_owned())
            .unwrap_or_default();
        let route = format!("{host}{path}");
        let ranged = headers
            .iter()
            .find(|(key, _)| key == "range")
            .and_then(|(_, range)| routes.get(&format!("{route} {range}")));
        seen.lock().unwrap().push(Seen {
            host: host.clone(),
            path: path.clone(),
            headers,
        });
        let reply = ranged
            .or_else(|| routes.get(&route))
            .map_or_else(|| status(404), |route| route());
        let _ = match reply {
            Reply::Full {
                status,
                headers,
                body,
                length,
            } => {
                let mut out = format!("HTTP/1.1 {status} X\r\nConnection: close\r\n");
                for (name, value) in headers {
                    out.push_str(&format!("{name}: {value}\r\n"));
                }
                if length {
                    out.push_str(&format!("Content-Length: {}\r\n", body.len()));
                }
                out.push_str("\r\n");
                stream
                    .write_all(out.as_bytes())
                    .and_then(|()| stream.write_all(&body))
            }
            Reply::Movie(size) => {
                let clip = movie();
                let mut padding = std::io::repeat(0).take(size - clip.len() as u64);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                    .and_then(|()| stream.write_all(&clip))
                    .and_then(|()| std::io::copy(&mut padding, &mut stream).map(|_| ()))
            }
            Reply::Trickle => {
                let first = png(10, 10);
                let out = "HTTP/1.1 200 X\r\nConnection: close\r\nContent-Length: 100000\r\n\r\n";
                stream.write_all(out.as_bytes()).and_then(|()| {
                    for b in first.iter().chain(std::iter::repeat_n(&0u8, 200)) {
                        stream.write_all(&[*b])?;
                        stream.flush()?;
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Ok(())
                })
            }
            Reply::Slow(pause, body) => {
                let now = held.now.fetch_add(1, Ordering::SeqCst) + 1;
                held.peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(pause);
                held.now.fetch_sub(1, Ordering::SeqCst);
                let out = format!(
                    "HTTP/1.1 200 X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream
                    .write_all(out.as_bytes())
                    .and_then(|()| stream.write_all(&body))
            }
        };
    }

    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut bytes = png(w, h);
        bytes.resize(4096, 0);
        bytes
    }

    fn attachment() -> String {
        format!("https://github.com/user-attachments/assets/{UUID}")
    }

    /// A fetch with time to spare.
    fn get(fetch: &UreqFetch, ticket: &LoadTicket) -> Fetched {
        fetch.fetch(ticket, &|| Duration::from_secs(5))
    }

    fn ticket(url: &str) -> LoadTicket {
        policy(url, None).ticket().expect("a Load")
    }

    fn loaded(kind: ImageKind, width: u32, height: u32, result: &Fetched) {
        match result {
            Fetched::Loaded {
                kind: k,
                width: w,
                height: h,
                ..
            } => assert_eq!((*k, *w, *h), (kind, width, height)),
            other => panic!("not loaded: {other:?}"),
        }
    }

    fn partial(start: usize, total: usize, body: Vec<u8>) -> Reply {
        let end = start + body.len() - 1;
        Reply::Full {
            status: 206,
            headers: vec![("Content-Range", format!("bytes {start}-{end}/{total}"))],
            body,
            length: true,
        }
    }

    fn movie() -> Vec<u8> {
        let mut clip = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x24moov\0\0\0\x1cmvhd".to_vec();
        clip.extend([0; 12]);
        clip.extend(1000u32.to_be_bytes());
        clip.extend(65_725u32.to_be_bytes());
        clip
    }

    const MP4: Video = Video {
        format: Format::Mp4,
        bytes: None,
        seconds: None,
        dimensions: None,
    };

    #[test]
    fn downloads_follow_checked_hops_with_one_full_get_each() {
        let mut clip = movie();
        clip.resize(2 * CHUNK + 7, 42);
        let mut mov = movie();
        mov[8..12].copy_from_slice(b"qt  ");
        let server = Server::start(vec![
            ("github.com/clip", redirect(&format!("https://{STORAGE}/a"))),
            (&format!("{STORAGE}/a"), ok(clip.clone())),
            ("github.com/mov", ok(mov.clone())),
            ("github.com/away", redirect("https://a.example/a")),
            ("a.example/a", ok(movie())),
            (
                "github.com/signed",
                redirect(&format!("https://{STORAGE}/b")),
            ),
            (&format!("{STORAGE}/b"), status(403)),
        ]);
        let fetch: &dyn MediaFetch = &server.fetcher(&[]);
        let time = || Duration::from_secs(5);
        for (path, format, body) in [("clip", Format::Mp4, clip), ("mov", Format::Mov, mov)] {
            let video = Video {
                format,
                bytes: Some(body.len() as u64),
                ..MP4
            };
            let mut output = Vec::new();
            let source = ticket(&format!("https://github.com/{path}"));
            fetch.download(&source, video, &time, &mut output).unwrap();
            assert_eq!(output, body);
        }
        let download = |t: &LoadTicket| fetch.download(t, MP4, &time, &mut std::io::sink());
        let external = policy("https://a.example/a", None).accept().unwrap();
        assert!(download(&external).is_err());
        assert!(download(&ticket("https://github.com/away")).is_err());
        assert_eq!(server.requests_to("a.example"), 0);
        let url = "https://github.com/signed";
        let signed = LoadTicket::for_test(url, Some(1_900_000_000), None);
        assert_eq!(download(&signed), Err(DownloadError::Expired));
        assert_eq!(download(&ticket(url)), Err(DownloadError::Failed));
        assert_eq!(server.seen().len(), 8);
        for request in server.seen() {
            assert!(!request.headers.iter().any(|(name, _)| name == "range"));
            assert!(request.headers.contains(&("accept".into(), "*/*".into())));
        }
        server.assert_clean();
    }

    #[test]
    fn downloads_reject_partial_changed_or_unsupported_movies_before_writing() {
        use DownloadError::{Failed, Invalid, TooLarge};

        let size = movie().len() as u64;
        let declared = Reply::Full {
            status: 200,
            headers: vec![("Content-Length", (MAX_VIDEO_BYTES + 1).to_string())],
            body: movie(),
            length: false,
        };
        let server = Server::start(vec![
            ("github.com/clip", ok(movie())),
            ("github.com/partial", partial(0, size as usize, movie())),
            ("github.com/page", ok(b"<html>".to_vec())),
            ("github.com/declared", declared),
            ("github.com/unknown", Reply::Movie(size)),
        ]);
        let fetch = server.fetcher(&[]);
        let time = || Duration::from_secs(5);
        for (path, format, bytes, why) in [
            ("clip", Format::WebM, None, Invalid),
            ("clip", Format::Mp4, Some(MAX_VIDEO_BYTES + 1), TooLarge),
            ("clip", Format::Mov, None, Invalid),
            ("clip", Format::Mp4, Some(size + 1), Invalid),
            ("partial", Format::Mp4, None, Failed),
            ("page", Format::Mp4, None, Invalid),
            ("declared", Format::Mp4, None, TooLarge),
            ("unknown", Format::Mp4, Some(size - 1), Invalid),
            ("unknown", Format::Mp4, Some(size + 1), Invalid),
        ] {
            let video = Video {
                format,
                bytes,
                ..MP4
            };
            let source = ticket(&format!("https://github.com/{path}"));
            let mut output = Vec::new();
            let result = fetch.download(&source, video, &time, &mut output);
            assert_eq!(result, Err(why), "{path} {video:?}");
            assert!(output.is_empty());
        }
        // Neither a WebM probe nor a known oversize triggers a request.
        assert_eq!(server.seen().len(), 7);
    }

    #[test]
    fn downloads_bound_the_actual_bytes_without_a_length() {
        let server = Server::start(vec![
            ("github.com/exact", Reply::Movie(MAX_VIDEO_BYTES)),
            ("github.com/over", Reply::Movie(MAX_VIDEO_BYTES + 1)),
        ]);
        let fetch = server.fetcher(&[]);
        let time = || Duration::from_secs(30);
        let download = |url| fetch.download(&ticket(url), MP4, &time, &mut std::io::sink());
        assert_eq!(download("https://github.com/exact"), Ok(()));
        assert_eq!(
            download("https://github.com/over"),
            Err(DownloadError::TooLarge)
        );
    }

    #[test]
    fn downloads_stop_on_writer_interruption_or_deadline() {
        use std::cell::Cell;

        struct Stop<'a>(&'a Cell<usize>);
        impl Write for Stop<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                assert!(bytes.len() <= HEAD as usize);
                self.0.set(self.0.get() + 1);
                match self.0.get() {
                    1 => Ok(bytes.len()),
                    2 => Err(std::io::ErrorKind::Interrupted.into()),
                    _ => panic!("retried a cancelled write"),
                }
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let server = Server::start(vec![("github.com/clip", Reply::Movie(HEAD * 3))]);
        let fetch = server.fetcher(&[]);
        let source = ticket("https://github.com/clip");
        let time = || Duration::from_secs(5);
        let writes = Cell::new(0);
        let failed = Err(DownloadError::Failed);
        assert_eq!(
            fetch.download(&source, MP4, &time, &mut Stop(&writes)),
            failed
        );
        assert_eq!(writes.replace(0), 2);
        let deadline = || {
            if writes.get() == 0 {
                time()
            } else {
                Duration::ZERO
            }
        };
        assert_eq!(
            fetch.download(&source, MP4, &deadline, &mut Stop(&writes)),
            failed
        );
        assert_eq!(writes.get(), 1);
        assert_eq!(server.seen().len(), 2);
    }

    #[test]
    fn probes_only_the_ranges_needed_and_never_decodes_a_link_as_a_picture() {
        let clip = movie();
        let mut late = clip[..16].to_vec();
        late.extend(240_000u32.to_be_bytes());
        late.extend(b"mdat");
        late.resize(240_016, 0);
        late.extend(&clip[16..]);
        let total = late.len();
        let head = || partial(0, total, late[..65536].to_vec());
        let tail = total - 131072;
        let webm = b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm".to_vec();
        let server = Server::start(vec![
            (
                "github.com/early bytes=0-65535",
                partial(0, clip.len(), clip.clone()),
            ),
            (
                "github.com/late",
                redirect(&format!("https://{STORAGE}/video")),
            ),
            (&format!("{STORAGE}/video bytes=0-65535"), head()),
            (
                &format!("{STORAGE}/video bytes=-131072"),
                partial(tail, total, late[tail..].to_vec()),
            ),
            ("github.com/ignored", ok(late.clone())),
            ("github.com/bad", partial(1, total, late[..65536].to_vec())),
            ("github.com/changed bytes=0-65535", head()),
            (
                "github.com/changed bytes=-131072",
                partial(tail + 1, total + 1, late[tail..].to_vec()),
            ),
            ("github.com/webm", partial(0, webm.len(), webm.clone())),
            ("github.com/image", ok(picture(8, 8))),
            ("github.com/blocked", redirect("https://example.com/movie")),
            ("github.com/disguised", ok(clip.clone())),
        ]);
        let fetch = server.fetcher(&[]);
        let probe = |path: &str| {
            fetch.probe(&ticket(&format!("https://github.com/{path}")), &|| {
                Duration::from_secs(5)
            })
        };
        let mp4 = |n, seconds| {
            Fetched::Video(Video {
                format: Format::Mp4,
                bytes: Some(n as u64),
                seconds,
                ..MP4
            })
        };
        assert_eq!(probe("early"), mp4(clip.len(), Some(65)));
        assert_eq!(probe("late"), mp4(total, Some(65)));
        assert_eq!(server.requests_to(STORAGE), 2);
        assert_eq!(probe("ignored"), mp4(total, None));
        assert_eq!(probe("bad"), FAILED);
        assert_eq!(probe("changed"), mp4(total, None));
        assert_eq!(
            probe("webm"),
            Fetched::Video(Video {
                format: Format::WebM,
                bytes: Some(12),
                ..MP4
            })
        );
        assert_eq!(probe("image"), Fetched::Unsupported(Unsupported::Other));
        assert!(matches!(probe("blocked"), Fetched::AskHost { .. }));
        assert_eq!(server.requests_to("example.com"), 0);
        assert_eq!(server.seen().len(), 12);
        assert_eq!(
            get(&fetch, &ticket("https://github.com/disguised")),
            mp4(clip.len(), Some(65))
        );
        server.assert_clean();
    }

    #[test]
    fn a_movie_header_must_fit_its_parent_and_supply_a_finite_duration() {
        let duration = |clip: &[u8]| {
            inspect(clip, Some(clip.len() as u64), || panic!("whole file"))
                .unwrap()
                .seconds
        };
        let mut clip = movie();
        for n in 16..clip.len() {
            assert_eq!(duration(&clip[..n]), None);
        }
        for (at, value) in [(16, 35), (24, 7), (44, 0), (48, u32::MAX)] {
            let mut bad = clip.clone();
            bad[at..at + 4].copy_from_slice(&value.to_be_bytes());
            assert_eq!(duration(&bad), None);
        }
        clip[8..12].copy_from_slice(b"qt  ");
        clip.truncate(16);
        clip.extend(b"\0\0\0\x01moov");
        clip.extend(56u64.to_be_bytes());
        clip.extend(b"\0\0\0\x28mvhd\x01");
        clip.extend([0; 19]);
        clip.extend(100_000_000u32.to_be_bytes());
        clip.extend(6_100_000_000u64.to_be_bytes());
        assert_eq!(duration(&clip), Some(61));
        clip[24..32].copy_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(duration(&clip), None);
    }

    /// GitHub's attachment address redirects to its storage, which serves
    /// the picture: the main path for anything uploaded to a comment.
    #[test]
    fn an_attachment_loads_through_githubs_storage() {
        let stored = format!("https://{STORAGE}/1/2-{UUID}.png?X-Amz-Signature=s");
        let server = Server::start(vec![
            (
                &format!("github.com/user-attachments/assets/{UUID}"),
                redirect(&stored),
            ),
            (
                &format!("{STORAGE}/1/2-{UUID}.png?X-Amz-Signature=s"),
                ok(picture(1600, 556)),
            ),
            ("raw.githubusercontent.com/o/r/main/a.jpg", {
                let mut body = jpeg(1320, 459, 100);
                body.resize(2048, 0);
                ok(body)
            }),
        ]);
        let fetch = server.fetcher(&[]);
        loaded(
            ImageKind::Png,
            1600,
            556,
            &get(&fetch, &ticket(&attachment())),
        );
        loaded(
            ImageKind::Jpeg,
            1320,
            459,
            &get(
                &fetch,
                &ticket("https://raw.githubusercontent.com/o/r/main/a.jpg"),
            ),
        );
        assert_eq!(server.seen().len(), 3);
        server.assert_clean();
    }

    /// A redirect to a host the reader has not accepted ends the fetch
    /// with the ordinary ask, before any request goes there.
    #[test]
    fn a_redirect_to_another_host_asks_first() {
        let server = Server::start(vec![
            ("github.com/r/1", redirect("https://tracker.example/p.gif")),
            ("a.example/x.png", redirect("https://b.example/y.png")),
            ("a.example/move.png", redirect("/moved/y.png")),
            ("a.example/moved/y.png", ok(picture(10, 10))),
            ("b.example/y.png", ok(picture(10, 10))),
            ("tracker.example/p.gif", ok(picture(1, 1))),
        ]);
        let fetch = server.fetcher(&[]);
        assert_eq!(
            get(&fetch, &ticket("https://github.com/r/1")),
            Fetched::AskHost {
                host: "tracker.example".into(),
                url: "https://tracker.example/p.gif".into()
            }
        );
        // An external image starts as an ask; accepted, it loads.
        let ask = policy("https://a.example/x.png", None);
        assert_eq!(
            get(
                &fetch,
                &LoadTicket::for_test("https://a.example/x.png", None, None)
            ),
            Fetched::AskHost {
                host: "a.example".into(),
                url: "https://a.example/x.png".into()
            }
        );
        let asked = get(&fetch, &ask.accept().unwrap());
        assert_eq!(
            asked,
            Fetched::AskHost {
                host: "b.example".into(),
                url: "https://b.example/y.png".into()
            }
        );
        assert_eq!(server.requests_to("tracker.example"), 0);
        assert_eq!(server.requests_to("b.example"), 0);
        // Accepting the second host lets that one load.
        loaded(
            ImageKind::Png,
            10,
            10,
            &get(&fetch, &asked.accept().unwrap()),
        );
        assert_eq!(server.requests_to("b.example"), 1);
        // Within the accepted host, a redirect is followed.
        let moved = policy("https://a.example/move.png", None).accept().unwrap();
        loaded(ImageKind::Png, 10, 10, &get(&fetch, &moved));
        server.assert_clean();
    }

    #[test]
    fn redirects_are_counted_and_checked() {
        let server = Server::start(vec![
            ("github.com/r/0", redirect("https://github.com/r/1")),
            ("github.com/r/1", redirect("https://github.com/r/2")),
            ("github.com/r/2", redirect("https://github.com/r/3")),
            ("github.com/r/3", ok(picture(20, 30))),
            ("github.com/s/0", redirect("https://github.com/s/1")),
            ("github.com/s/1", redirect("https://github.com/s/2")),
            ("github.com/s/2", redirect("https://github.com/s/3")),
            ("github.com/s/3", redirect("https://github.com/s/4")),
            ("github.com/s/4", ok(picture(20, 30))),
            ("github.com/loop", redirect("/loop")),
            ("github.com/plain", redirect("http://github.com/r/3")),
            ("github.com/who", redirect("https://me@github.com/r/3")),
            (
                "github.com/none",
                Reply::Full {
                    status: 302,
                    headers: vec![],
                    body: vec![],
                    length: true,
                },
            ),
        ]);
        let fetch = server.fetcher(&[]);
        loaded(
            ImageKind::Png,
            20,
            30,
            &get(&fetch, &ticket("https://github.com/r/0")),
        );
        for (path, why) in [
            ("s/0", Refused::TooManyRedirects),
            ("loop", Refused::TooManyRedirects),
            ("plain", Refused::NotHttps),
            ("who", Refused::NotALink),
        ] {
            assert_eq!(
                get(&fetch, &ticket(&format!("https://github.com/{path}"))),
                Fetched::Refused(why),
                "{path}"
            );
        }
        // r: 4, s: 4 (the fifth is never asked), loop: 4, plain and who: 1 each.
        assert_eq!(server.requests_to("github.com"), 14);
        assert_eq!(
            get(&fetch, &ticket("https://github.com/none")),
            Fetched::Failed {
                status: Some(302),
                retry: false
            }
        );
        server.assert_clean();
    }

    /// A name that resolves into the reader's own network is refused
    /// before connecting, as the first address or behind a redirect.
    #[test]
    fn private_addresses_are_refused_before_connecting() {
        let server = Server::start(vec![
            (
                "github.com/in",
                redirect("https://intranet.githubusercontent.com/a.png"),
            ),
            ("intranet.githubusercontent.com/a.png", ok(picture(1, 1))),
            ("loop.githubusercontent.com/a.png", ok(picture(1, 1))),
        ]);
        let fetch = server.fetcher(&[
            ("intranet.githubusercontent.com", "10.0.0.1"),
            ("loop.githubusercontent.com", "127.0.0.1"),
            ("meta.githubusercontent.com", "169.254.169.254"),
            ("mapped.githubusercontent.com", "::ffff:192.168.1.1"),
        ]);
        let private = Fetched::Refused(Refused::PrivateAddress);
        for url in [
            "https://github.com/in",
            "https://intranet.githubusercontent.com/a.png",
            "https://loop.githubusercontent.com/a.png",
            "https://meta.githubusercontent.com/a.png",
            "https://mapped.githubusercontent.com/a.png",
        ] {
            assert_eq!(get(&fetch, &ticket(url)), private, "{url}");
        }
        // An address typed as numbers, once accepted, is checked the same.
        for url in ["https://127.0.0.1/a.png", "https://10.1.2.3/a.png"] {
            let accepted = policy(url, None).accept().unwrap();
            assert_eq!(get(&fetch, &accepted), private, "{url}");
        }
        assert_eq!(server.requests_to("intranet.githubusercontent.com"), 0);
        assert_eq!(server.requests_to("loop.githubusercontent.com"), 0);
        assert_eq!(server.seen().len(), 1);
        server.assert_clean();
    }

    /// The reader's own proxy is let through wherever it is; the hosts
    /// behind it are not resolved here at all.
    #[test]
    fn a_proxy_on_the_readers_network_is_theirs() {
        let resolver = PublicResolver::default();
        let config = Config::builder()
            .proxy(Some(ureq::Proxy::new("http://10.1.2.3:3128").unwrap()))
            .build();
        let to =
            |uri: &str| resolver.resolve(&uri.parse().unwrap(), &config, NextTimeout::default());
        assert!(to("http://10.1.2.3:3128").is_ok());
        assert!(matches!(to("http://10.9.9.9/"), Err(ureq::Error::Io(_))));
    }

    #[test]
    fn bodies_are_bounded_as_they_arrive() {
        let max = MAX_IMAGE_WIRE_BYTES as usize;
        let sized = |len: usize, length: bool| {
            let mut body = png(100, 100);
            body.resize(len, 7);
            Reply::Full {
                status: 200,
                headers: vec![],
                body,
                length,
            }
        };
        let declared = Reply::Full {
            status: 200,
            headers: vec![("Content-Length", (max + 1).to_string())],
            body: png(10, 10),
            length: false,
        };
        let server = Server::start(vec![
            ("github.com/exact", sized(max, true)),
            ("github.com/over", sized(max + 1, false)),
            ("github.com/declared", declared),
            ("github.com/huge", ok(picture(6000, 4001))),
            ("github.com/wide", ok(picture(12_001, 10))),
        ]);
        let fetch = server.fetcher(&[]);
        loaded(
            ImageKind::Png,
            100,
            100,
            &get(&fetch, &ticket("https://github.com/exact")),
        );
        for (path, why) in [
            ("over", TooLarge::Bytes),
            ("declared", TooLarge::Bytes),
            ("huge", TooLarge::Pixels),
            ("wide", TooLarge::Pixels),
        ] {
            assert_eq!(
                get(&fetch, &ticket(&format!("https://github.com/{path}"))),
                Fetched::TooLarge(why),
                "{path}"
            );
        }
        server.assert_clean();
    }

    /// A gzip stream of a PNG header followed by zero bytes, `len` in all,
    /// written by hand: fixed Huffman codes, the header as literals, then
    /// copies of 258 bytes at distance 1.
    fn gzip_picture(len: usize) -> Vec<u8> {
        struct Bits {
            out: Vec<u8>,
            acc: u32,
            n: u32,
        }
        impl Bits {
            fn put(&mut self, value: u32, count: u32) {
                self.acc |= value << self.n;
                self.n += count;
                while self.n >= 8 {
                    self.out.push(self.acc as u8);
                    self.acc >>= 8;
                    self.n -= 8;
                }
            }
            /// A Huffman code, most significant bit first.
            fn code(&mut self, code: u32, count: u32) {
                let reversed = (0..count).fold(0, |r, k| r | ((code >> k) & 1) << (count - 1 - k));
                self.put(reversed, count);
            }
        }
        let mut bits = Bits {
            out: vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff],
            acc: 0,
            n: 0,
        };
        bits.put(1, 1); // last block
        bits.put(1, 2); // fixed codes
        let head = png(100, 100);
        assert_eq!(head.last(), Some(&0));
        for &b in &head {
            match b {
                0..=143 => bits.code(0x30 + u32::from(b), 8),
                _ => bits.code(0x190 + u32::from(b) - 144, 9),
            }
        }
        for _ in 0..(len - head.len()) / 258 {
            bits.code(0xc5, 8); // length 258
            bits.code(0, 5); // distance 1
        }
        bits.code(0, 7); // end of block
        bits.put(0, 7);
        let mut out = bits.out;
        out.extend([0; 8]); // checksum and size, never reached
        out
    }

    /// No compression is asked for; a compressed body sent anyway counts
    /// its expanded bytes against the bound.
    #[test]
    fn a_compressed_body_counts_what_it_expands_to() {
        let zeros = gzip_picture(11 * 1024 * 1024);
        assert!(zeros.len() < 100 * 1024);
        let server = Server::start(vec![(
            "github.com/gz",
            Reply::Full {
                status: 200,
                headers: vec![("Content-Encoding", "gzip".into())],
                body: zeros,
                length: true,
            },
        )]);
        let fetch = server.fetcher(&[]);
        assert_eq!(
            get(&fetch, &ticket("https://github.com/gz")),
            Fetched::TooLarge(TooLarge::Bytes)
        );
        server.assert_clean();
    }

    #[test]
    fn pages_drawings_and_videos_are_not_pictures() {
        let typed = |kind: &str, body: &[u8]| Reply::Full {
            status: 200,
            headers: vec![("Content-Type", kind.to_owned())],
            body: body.to_vec(),
            length: true,
        };
        let server = Server::start(vec![
            (
                "github.com/page",
                typed("text/html; charset=utf-8", b"<html>"),
            ),
            (
                "github.com/lying",
                typed("image/png", b"<!DOCTYPE html><title>404</title>"),
            ),
            (
                "github.com/badge.svg",
                typed(
                    "image/svg+xml",
                    b"<svg xmlns=\"http://www.w3.org/2000/svg\">",
                ),
            ),
            (
                "github.com/clip.mp4",
                typed("video/mp4", b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2"),
            ),
            (
                "github.com/still.avif",
                typed("image/avif", b"\0\0\0\x1cftypavif\0\0\0\0avifmif1"),
            ),
            ("github.com/short", typed("image/png", b"\x89PNG\r\n\x1a\n")),
        ]);
        let fetch = server.fetcher(&[]);
        for (path, why) in [
            ("page", Unsupported::Html),
            ("lying", Unsupported::Html),
            ("badge.svg", Unsupported::Svg),
            ("clip.mp4", Unsupported::Video),
            ("still.avif", Unsupported::Other),
            ("short", Unsupported::Other),
        ] {
            assert_eq!(
                get(&fetch, &ticket(&format!("https://github.com/{path}"))),
                Fetched::Unsupported(why),
                "{path}"
            );
        }
        server.assert_clean();
    }

    /// A private repository's upload through its signed address: loaded
    /// with no credential of any kind (the address is the permission), and
    /// a redirect from it to a host the reader has not accepted asks first.
    #[test]
    fn a_signed_address_loads_without_credentials() {
        let path = format!("1/2-{UUID}.png?jwt=made-up");
        let moved = format!("1/3-{UUID}.png?jwt=made-up");
        let server = Server::start(vec![
            (
                &format!("private-user-images.githubusercontent.com/{path}"),
                ok(picture(640, 360)),
            ),
            (
                &format!("private-user-images.githubusercontent.com/{moved}"),
                redirect("https://tracker.example/p.png"),
            ),
        ]);
        let fetch = server.fetcher(&[]);
        let at = Some(1_900_000_000);
        let signed = |path: &str| {
            LoadTicket::for_test(
                &format!("https://private-user-images.githubusercontent.com/{path}"),
                at,
                None,
            )
        };
        loaded(ImageKind::Png, 640, 360, &get(&fetch, &signed(&path)));
        assert!(matches!(
            get(&fetch, &signed(&moved)),
            Fetched::AskHost { host, .. } if host == "tracker.example"
        ));
        assert_eq!(server.requests_to("tracker.example"), 0);
        assert_eq!(server.seen().len(), 2);
        server.assert_clean();
    }

    /// Statuses: a signed address refused is expired (ask the body again);
    /// anything else failed, worth retrying only for 429 and 5xx.
    #[test]
    fn answers_say_whether_to_retry_or_renew() {
        let signed =
            format!("https://private-user-images.githubusercontent.com/1/2-{UUID}.png?jwt=x");
        let server = Server::start(vec![
            ("github.com/gone", status(404)),
            ("github.com/busy", status(503)),
            ("github.com/slow-down", status(429)),
            ("github.com/no", status(403)),
            (
                &format!("private-user-images.githubusercontent.com/1/2-{UUID}.png?jwt=x"),
                status(403),
            ),
            (
                "github.com/signed",
                redirect(&format!("https://{STORAGE}/x")),
            ),
            (&format!("{STORAGE}/x"), status(404)),
        ]);
        let fetch = server.fetcher(&[]);
        for (path, code, retry) in [
            ("gone", 404, false),
            ("busy", 503, true),
            ("slow-down", 429, true),
            ("no", 403, false),
        ] {
            assert_eq!(
                get(&fetch, &ticket(&format!("https://github.com/{path}"))),
                Fetched::Failed {
                    status: Some(code),
                    retry
                },
                "{path}"
            );
        }
        let at = Some(1_900_000_000);
        assert_eq!(
            get(&fetch, &LoadTicket::for_test(&signed, at, None)),
            Fetched::Expired
        );
        assert_eq!(
            get(
                &fetch,
                &LoadTicket::for_test("https://github.com/signed", at, None)
            ),
            Fetched::Expired
        );
        server.assert_clean();
    }

    #[test]
    fn a_slow_host_fails_within_the_limit() {
        let server = Server::start(vec![("github.com/drip", Reply::Trickle)]);
        let fetch = server.fetcher(&[]);
        assert_eq!(
            get(&fetch, &ticket("https://github.com/drip")),
            Fetched::Failed {
                status: None,
                retry: true
            }
        );
        // A host nobody answers for fails the same way, with no request.
        let none = LoadTicket::for_test("https://nowhere.githubusercontent.com/a.png", None, None);
        assert_eq!(
            get(&fetch, &none),
            Fetched::Failed {
                status: None,
                retry: true
            }
        );
        server.assert_clean();
    }

    #[test]
    fn no_more_than_four_fetches_at_once() {
        let server = Server::start(vec![(
            "github.com/wait",
            Reply::Slow(Duration::from_millis(200), picture(8, 8)),
        )]);
        let fetch = Arc::new(server.fetcher(&[]));
        let threads: Vec<_> = (0..9)
            .map(|_| {
                let fetch = fetch.clone();
                std::thread::spawn(move || get(&fetch, &ticket("https://github.com/wait")))
            })
            .collect();
        for thread in threads {
            loaded(ImageKind::Png, 8, 8, &thread.join().unwrap());
        }
        // No fifth request reaches the server while it holds four.
        let peak = server.peak.load(Ordering::SeqCst);
        assert!((1..=MAX_CONCURRENT_FETCHES).contains(&peak), "{peak}");
        // A turn is waited for within the limit, never longer.
        let gate = Gate::default();
        let turns: Vec<_> = (0..MAX_CONCURRENT_FETCHES)
            .map(|_| gate.enter(Duration::ZERO).unwrap())
            .collect();
        assert!(gate.enter(Duration::from_millis(20)).is_none());
        drop(turns);
        assert!(gate.enter(Duration::ZERO).is_some());
        server.assert_clean();
    }

    /// The caller's time runs out: before the first request nothing is
    /// sent, and between hops the fetch stops with no further request.
    #[test]
    fn a_fetch_ends_when_its_time_runs_out() {
        let server = Server::start(vec![
            ("github.com/r/0", redirect("https://github.com/r/1")),
            ("github.com/r/1", ok(picture(4, 4))),
        ]);
        let fetch = server.fetcher(&[]);
        let failed = Fetched::Failed {
            status: None,
            retry: true,
        };
        let none = fetch.fetch(&ticket("https://github.com/r/0"), &|| Duration::ZERO);
        assert_eq!(none, failed);
        assert_eq!(server.seen().len(), 0);
        let seen = server.seen.clone();
        let after_one = move || {
            if seen.lock().unwrap().is_empty() {
                Duration::from_secs(5)
            } else {
                Duration::ZERO
            }
        };
        assert_eq!(
            fetch.fetch(&ticket("https://github.com/r/0"), &after_one),
            failed
        );
        assert_eq!(server.seen().len(), 1);
        // With time left the same address loads.
        loaded(
            ImageKind::Png,
            4,
            4,
            &get(&fetch, &ticket("https://github.com/r/0")),
        );
        server.assert_clean();
    }
}
