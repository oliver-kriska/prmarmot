//! Single-use, in-memory ranges for a movie the metadata probe identified.
//! Never give the decoder the ticket or a URL it could load itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{
    agent, config, prefix, Body, Format, LoadTicket, PublicResolver, Response, Transfer, UreqFetch,
    Video, MAX_VIDEO_BYTES,
};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_RANGES: usize = 6;
const READ_AHEAD: u64 = 224 * 1024;
pub const MAX_TIME: Duration = Duration::from_secs(5);

/// Reserve before each request. A failed or cancelled read gets no refund.
#[derive(Clone)]
pub struct PageBudget(Arc<Mutex<u64>>);

impl Default for PageBudget {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(4 * MAX_BYTES)))
    }
}

impl PageBudget {
    fn charge(&self, bytes: u64) -> bool {
        let Ok(mut left) = self.0.lock() else {
            return false;
        };
        if *left < bytes {
            return false;
        }
        *left -= bytes;
        true
    }

    fn remaining(&self) -> u64 {
        self.0.lock().map_or(0, |left| *left)
    }
}

pub(super) fn validator(response: &Response<Body>) -> Option<String> {
    let headers = response.headers();
    let tag = headers.get("etag")?.to_str().ok()?;
    (response.status() == 206
        && !headers.contains_key("content-encoding")
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag.len() > 2
        && headers.get_all("etag").iter().count() == 1)
        .then(|| tag.to_owned())
}

/// Shutting down the dedicated agent interrupts a blocked socket read without
/// touching the shared agent serving pictures, probes or playback.
#[derive(Clone)]
pub struct Cancel {
    stopped: Arc<AtomicBool>,
    agent: ureq::Agent,
}

impl Cancel {
    pub fn stop(&self) {
        if !self.stopped.swap(true, Ordering::Relaxed) {
            self.agent.clone().shutdown();
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

pub struct Preview {
    client: UreqFetch,
    ticket: LoadTicket,
    tag: String,
    size: u64,
    ranges: Vec<(u64, Vec<u8>)>,
    page: Option<PageBudget>,
    cancel: Cancel,
}

impl Preview {
    pub(super) fn new(
        parent: &UreqFetch,
        ticket: &LoadTicket,
        video: Video,
        tag: String,
        head: &[u8],
        suffix: Option<Vec<u8>>,
    ) -> Option<Self> {
        let size = video.bytes?;
        if size > MAX_VIDEO_BYTES
            || video.format == Format::WebM
            || ticket.accepted_host().is_some()
        {
            return None;
        }
        let mut ranges = vec![(0, head.to_vec())];
        if let Some(bytes) = suffix {
            ranges.push((size.checked_sub(bytes.len() as u64)?, bytes));
        }
        let client = UreqFetch {
            agent: agent(config(MAX_TIME, MAX_TIME, true), PublicResolver::default()),
            github_agent: parent.github_agent.clone(),
            gate: parent.gate.clone(),
            wait: MAX_TIME,
            #[cfg(test)]
            plain_http: false,
        };
        let cancel = Cancel {
            stopped: Arc::default(),
            agent: client.agent.clone(),
        };
        Some(Self {
            client,
            ticket: ticket.clone(),
            tag,
            size,
            ranges,
            page: None,
            cancel,
        })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    fn bytes(&self) -> u64 {
        self.ranges.iter().map(|(_, data)| data.len() as u64).sum()
    }

    /// Count the prefix and any suffix already transferred for duration.
    pub fn begin(&mut self, page: &PageBudget) -> Option<Cancel> {
        if self.page.is_some() || !page.charge(self.bytes()) {
            return None;
        }
        self.page = Some(page.clone());
        Some(self.cancel.clone())
    }

    /// Serve at most one contiguous piece, yielding between pieces so the
    /// loader can cancel read-ahead or seek to the index.
    pub fn read(&mut self, offset: u64, remaining: &dyn Fn() -> Duration) -> Option<&[u8]> {
        if self.cancel.stopped() || remaining().is_zero() || offset >= self.size {
            return None;
        }
        if let Some(i) = self
            .ranges
            .iter()
            .position(|(start, data)| (*start..*start + data.len() as u64).contains(&offset))
        {
            let (start, data) = &self.ranges[i];
            return data.get((offset - start) as usize..);
        }
        let Some(bytes) = self.fetch(offset, remaining) else {
            self.cancel.stop();
            return None;
        };
        self.ranges.push((offset, bytes));
        Some(&self.ranges.last()?.1)
    }

    fn fetch(&self, offset: u64, remaining: &dyn Fn() -> Duration) -> Option<Vec<u8>> {
        let page = self.page.as_ref()?;
        if self.ranges.len() >= MAX_RANGES {
            return None;
        }
        let next = self
            .ranges
            .iter()
            .map(|(start, _)| *start)
            .filter(|&start| start > offset)
            .min()
            .unwrap_or(self.size);
        let length = (next - offset)
            .min(READ_AHEAD)
            .min(MAX_BYTES - self.bytes())
            .min(page.remaining());
        if length == 0 || !page.charge(length) {
            return None;
        }
        let _turn = self.client.gate.enter(remaining().min(MAX_TIME))?;
        let range = format!("{offset}-{}", offset + length - 1);
        let response = self
            .client
            .request(
                &self.ticket,
                remaining,
                Transfer::Probe(&format!("bytes={range}")),
            )
            .ok()?;
        if validator(&response)? != self.tag
            || response.headers().get("content-range")?
                != format!("bytes {range}/{}", self.size).as_str()
            || response.body().content_length() != Some(length)
        {
            return None;
        }
        let bytes = prefix(response, length, true).ok()?;
        (!self.cancel.stopped() && !remaining().is_zero()).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::reader::media::fetch::client::MediaFetch;
    use crate::reader::media::policy;

    fn local(listener: &TcpListener) -> UreqFetch {
        let resolver = PublicResolver {
            names: Some(vec![(
                "github.com".into(),
                listener.local_addr().unwrap(),
                true,
            )]),
            ..Default::default()
        };
        UreqFetch {
            agent: agent(config(MAX_TIME, MAX_TIME, false), resolver),
            plain_http: true,
            ..UreqFetch::new("test")
        }
    }

    // Use the real range path and an independent pool for every preview.
    fn preview(listener: &TcpListener) -> Preview {
        let ticket = policy("https://github.com/movie", None).ticket().unwrap();
        let mut preview = local(listener)
            .probe_preview(&ticket, &|| MAX_TIME)
            .1
            .unwrap();
        preview.client = local(listener);
        preview.cancel.agent = preview.client.agent.clone();
        preview
    }

    fn reply(listener: &TcpListener, tag: &str, stall: Option<mpsc::Sender<()>>) {
        listener.set_nonblocking(true).unwrap();
        let mut attempts = 0;
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && attempts < 1000 => {
                    attempts += 1;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("missing request: {e}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket.set_read_timeout(Some(MAX_TIME)).unwrap();
        let mut range = String::new();
        for header in BufReader::new(&socket)
            .lines()
            .map_while(Result::ok)
            .take_while(|s| !s.is_empty())
        {
            if let Some(value) = header.to_lowercase().strip_prefix("range: bytes=") {
                range = value.to_owned();
            }
        }
        let (start, end) = range.split_once('-').unwrap();
        let mut data = vec![0; end.parse::<usize>().unwrap() + 1 - start.parse::<usize>().unwrap()];
        if start == "0" {
            data[..16].copy_from_slice(b"\0\0\0\x10ftypisom\0\0\0\0");
        }
        write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}/4000000\r\nContent-Length: {}\r\nETag: \"{tag}\"\r\nConnection: close\r\n\r\n", data.len()).unwrap();
        if let Some(sent) = stall {
            socket.write_all(&data[..1]).unwrap();
            // The peer must observe EOF well before the client's five-second timeout.
            socket
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            sent.send(()).unwrap();
            assert_eq!(
                socket.read(&mut [0]).unwrap(),
                0,
                "client must interrupt the read"
            );
        } else {
            let _ = socket.write_all(&data);
        }
    }

    #[test]
    fn cancel_interrupts_a_stalled_preview_body() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let (sent, reading) = mpsc::channel();
        thread::scope(|s| {
            let peer = s.spawn(|| {
                reply(&server, "a", None);
                reply(&server, "a", Some(sent));
            });
            let mut data = preview(&server);
            let cancel = data.begin(&PageBudget::default()).unwrap();
            let worker = s.spawn(move || data.read(65536, &|| MAX_TIME).is_none());
            reading.recv_timeout(MAX_TIME).unwrap();
            thread::sleep(Duration::from_millis(30));
            assert!(!worker.is_finished());
            cancel.stop();
            assert!(worker.join().unwrap());
            peer.join().unwrap();
        });
    }

    #[test]
    fn ranges_share_the_probe_budget_and_a_stop_is_final() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        thread::scope(|s| {
            s.spawn(|| {
                for _ in 0..25 {
                    reply(&server, "a", None);
                }
            });
            let page = PageBudget::default();
            for _ in 0..4 {
                let mut data = preview(&server);
                let cancel = data.begin(&page).unwrap();
                assert_eq!(data.read(4, &|| MAX_TIME).unwrap()[..4], *b"ftyp");
                for offset in [65536, 294912, 524288, 753664, 983040] {
                    assert!(data.read(offset, &|| MAX_TIME).is_some());
                }
                assert_eq!(data.bytes(), 1048576);
                assert!(data.read(1048576, &|| MAX_TIME).is_none());
                assert!(cancel.stopped());
                assert!(data.read(0, &|| MAX_TIME).is_none());
                assert!(data.begin(&page).is_none());
            }
            assert_eq!(page.remaining(), 0);
            assert!(preview(&server).begin(&page).is_none());
        });
    }

    #[test]
    fn a_changed_validator_ends_the_attempt() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        thread::scope(|s| {
            s.spawn(|| {
                reply(&server, "first", None);
                reply(&server, "changed", None);
            });
            let mut data = preview(&server);
            let cancel = data.begin(&PageBudget::default()).unwrap();
            assert!(data.read(65536, &|| MAX_TIME).is_none());
            assert!(cancel.stopped());
        });
    }
}
