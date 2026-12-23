//! An upload of the request's own project, on a forge whose private
//! uploads only its API gives.
//!
//! First the file's own address, through the fetcher every picture uses: no
//! credential, no cookie, and a redirect only within the same host. A
//! public project's uploads all load this way. Only when that is refused is
//! the file asked for through the board's own sign-in, by the closure the
//! front end gives ([`OwnUploads::new`]), which sends it to the API of the
//! signed-in host and follows no redirect. Once that route has given one
//! file, the body's other uploads go straight to it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::super::super::elsewhere::Upload;
use super::super::super::header::sniff;
use super::super::{Fetched, LoadTicket, Refused, TooLarge, Unsupported, MAX_IMAGE_WIRE_BYTES};
use super::{judged, Gate, MediaFetch, FAILED, REQUEST_TIMEOUT};
use crate::github::GhError;

/// Reads one upload through the sign-in: at most this many bytes
/// (`Ok(None)` when it is larger), within this time.
type Read = dyn Fn(&Upload, usize, Duration) -> Result<Option<Vec<u8>>, GhError> + Send + Sync;

/// Reads of every window through a sign-in, at most
/// [`super::super::MAX_CONCURRENT_FETCHES`] at once.
static GATE: Gate = Gate::new();

/// One body's uploads and how to read them.
pub struct OwnUploads {
    read: Box<Read>,
    /// The API gave a file its own address refused.
    private: AtomicBool,
}

impl OwnUploads {
    pub fn new(
        read: impl Fn(&Upload, usize, Duration) -> Result<Option<Vec<u8>>, GhError>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        OwnUploads {
            read: Box::new(read),
            private: AtomicBool::new(false),
        }
    }

    /// Fetch `ticket`, as [`MediaFetch::fetch`] does for anything that is
    /// not the project's own upload.
    pub fn fetch(
        &self,
        fetcher: &dyn MediaFetch,
        ticket: &LoadTicket,
        remaining: &dyn Fn() -> Duration,
    ) -> Fetched {
        let Some(upload) = ticket.upload() else {
            return fetcher.fetch(ticket, remaining);
        };
        let direct = if self.private.load(Ordering::Relaxed) {
            None
        } else {
            let direct = fetcher.fetch(ticket, remaining);
            if !may_need_the_sign_in(&direct) {
                return direct;
            }
            Some(direct)
        };
        let read = self.read(upload, remaining);
        match (&read, direct) {
            // The sign-in had no more to give: what the address said stands.
            (Fetched::Failed { retry: false, .. }, Some(direct)) => direct,
            (Fetched::Failed { .. }, _) => read,
            _ => {
                self.private.store(true, Ordering::Relaxed);
                read
            }
        }
    }

    fn read(&self, upload: &Upload, remaining: &dyn Fn() -> Duration) -> Fetched {
        let Some(_turn) = GATE.enter(remaining().min(REQUEST_TIMEOUT)) else {
            return FAILED;
        };
        let left = remaining().min(REQUEST_TIMEOUT);
        if left.is_zero() {
            return FAILED;
        }
        match (self.read)(upload, MAX_IMAGE_WIRE_BYTES as usize, left) {
            Ok(Some(bytes)) => match judged(sniff(&bytes)) {
                Ok((kind, width, height)) => Fetched::Loaded {
                    bytes,
                    kind,
                    width,
                    height,
                },
                Err(result) => result,
            },
            Ok(None) => Fetched::TooLarge(TooLarge::Bytes),
            Err(error) => failed(&error),
        }
    }
}

/// Whether an address's own answer is what a private project, or a host
/// only the sign-in reaches, gives: refused, a sign-in page, a redirect off
/// the host, or a host the picture fetcher does not go to (a private
/// address, a port).
fn may_need_the_sign_in(direct: &Fetched) -> bool {
    matches!(
        direct,
        Fetched::Failed {
            status: Some(401 | 403 | 404),
            ..
        } | Fetched::Unsupported(Unsupported::Html)
            | Fetched::AskHost { .. }
            | Fetched::Refused(
                Refused::PrivateAddress | Refused::NotALink | Refused::TooManyRedirects
            )
    )
}

/// The error's kind only: nothing of its text reaches a picture's words.
fn failed(error: &GhError) -> Fetched {
    let (status, retry) = match error {
        GhError::Http { status, .. } => (Some(*status), *status == 429 || *status >= 500),
        GhError::RateLimited { .. } | GhError::ProviderRateLimited { .. } => (Some(429), true),
        GhError::Timeout(_) | GhError::Network(_) => (None, true),
        _ => (None, false),
    };
    Fetched::Failed { status, retry }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::elsewhere::{accept, Upload};
    use super::super::super::super::header::ImageKind;
    use super::super::super::super::media_ref;
    use super::*;
    use std::sync::{Arc, Mutex};

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    const HOST: &str = "gitlab.example";

    /// Answers every address alike and keeps what it was asked.
    struct Direct(Fetched, Mutex<Vec<String>>);

    impl MediaFetch for Direct {
        fn fetch(&self, ticket: &LoadTicket, _: &dyn Fn() -> Duration) -> Fetched {
            self.1.lock().unwrap().push(ticket.url().to_owned());
            self.0.clone()
        }
    }

    fn direct(answer: Fetched) -> Direct {
        Direct(answer, Mutex::default())
    }

    fn png() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 4, 8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn ticket(name: &str) -> LoadTicket {
        let upload = Upload::new(42, SECRET, name).unwrap();
        let address = upload.address(&format!("https://{HOST}"));
        let mut media = media_ref(&address, String::new(), None, None).unwrap();
        media.upload = Some(upload);
        accept(&media, HOST).unwrap()
    }

    type Asked = Arc<Mutex<Vec<(String, usize)>>>;

    fn uploads(
        answer: impl Fn() -> Result<Option<Vec<u8>>, GhError> + Send + Sync + 'static,
    ) -> (OwnUploads, Asked) {
        let asked = Asked::default();
        let log = asked.clone();
        let own = OwnUploads::new(move |upload: &Upload, max, within| {
            assert!(within <= REQUEST_TIMEOUT);
            log.lock().unwrap().push((upload.path(), max));
            answer()
        });
        (own, asked)
    }

    fn time() -> Duration {
        Duration::from_secs(5)
    }

    fn status(status: u16) -> Fetched {
        Fetched::Failed {
            status: Some(status),
            retry: false,
        }
    }

    #[test]
    fn a_public_upload_never_uses_the_sign_in() {
        let loaded = Fetched::Loaded {
            bytes: png(),
            kind: ImageKind::Png,
            width: 8,
            height: 4,
        };
        let too_large = Fetched::TooLarge(TooLarge::Bytes);
        for answer in [loaded, too_large, FAILED] {
            let fetcher = direct(answer.clone());
            let (own, asked) = uploads(|| Ok(Some(png())));
            assert_eq!(own.fetch(&fetcher, &ticket("map.png"), &time), answer);
            assert!(asked.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_refused_upload_is_read_once_through_the_sign_in_and_the_rest_follow() {
        for refusal in [
            status(401),
            status(403),
            status(404),
            Fetched::Unsupported(Unsupported::Html),
            Fetched::AskHost {
                host: "sso.example".into(),
                url: "https://sso.example/in".into(),
            },
            Fetched::Refused(Refused::PrivateAddress),
            Fetched::Refused(Refused::NotALink),
        ] {
            let fetcher = direct(refusal);
            let (own, asked) = uploads(|| Ok(Some(png())));
            for name in ["map.png", "next.png"] {
                let got = own.fetch(&fetcher, &ticket(name), &time);
                assert!(
                    matches!(
                        got,
                        Fetched::Loaded {
                            width: 8,
                            height: 4,
                            ..
                        }
                    ),
                    "{got:?}"
                );
            }
            let max = MAX_IMAGE_WIRE_BYTES as usize;
            assert_eq!(
                *asked.lock().unwrap(),
                [
                    (format!("projects/42/uploads/{SECRET}/map.png"), max),
                    (format!("projects/42/uploads/{SECRET}/next.png"), max),
                ]
            );
            // The second went straight to the sign-in.
            assert_eq!(fetcher.1.lock().unwrap().len(), 1);
        }
    }

    /// A deleted file of a public project does not turn the project's
    /// other pictures to the sign-in.
    #[test]
    fn a_file_neither_route_has_leaves_the_others_on_their_own_address() {
        let fetcher = direct(status(404));
        let (own, _) = uploads(|| {
            Err(GhError::Http {
                status: 404,
                message: "Not found".into(),
            })
        });
        for _ in 0..2 {
            assert_eq!(own.fetch(&fetcher, &ticket("a.png"), &time), status(404));
        }
        assert_eq!(fetcher.1.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_sign_in_that_cannot_read_leaves_what_the_address_said() {
        let ask = Fetched::AskHost {
            host: "store.example".into(),
            url: "https://store.example/a.png".into(),
        };
        for said in [status(404), ask] {
            let (own, _) = uploads(|| Err(GhError::Parse("no".into())));
            assert_eq!(
                own.fetch(&direct(said.clone()), &ticket("a.png"), &time),
                said
            );
        }
        for (error, want) in [
            (
                GhError::Timeout("t".into()),
                Fetched::Failed {
                    status: None,
                    retry: true,
                },
            ),
            (
                GhError::Http {
                    status: 502,
                    message: String::new(),
                },
                Fetched::Failed {
                    status: Some(502),
                    retry: true,
                },
            ),
        ] {
            let (own, _) = uploads(move || Err(error.clone()));
            assert_eq!(
                own.fetch(&direct(status(404)), &ticket("a.png"), &time),
                want
            );
        }
    }

    #[test]
    fn what_the_sign_in_gives_is_judged_like_any_picture() {
        for (body, want) in [
            (None, Fetched::TooLarge(TooLarge::Bytes)),
            (
                Some(b"<!DOCTYPE html><html>".to_vec()),
                Fetched::Unsupported(Unsupported::Html),
            ),
            (
                Some(b"%PDF-1.7 and more".to_vec()),
                Fetched::Unsupported(Unsupported::Other),
            ),
        ] {
            let (own, _) = uploads(move || Ok(body.clone()));
            assert_eq!(
                own.fetch(&direct(status(404)), &ticket("a.png"), &time),
                want
            );
        }
    }

    /// Another host's picture never reaches the sign-in, however it ends.
    #[test]
    fn anything_else_only_goes_through_the_fetcher() {
        let media = media_ref("https://gitlab.example/a.png", String::new(), None, None).unwrap();
        let other = accept(&media, HOST).unwrap();
        let (own, asked) = uploads(|| Ok(Some(png())));
        assert_eq!(own.fetch(&direct(status(403)), &other, &time), status(403));
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn no_time_left_sends_nothing() {
        let (own, asked) = uploads(|| Ok(Some(png())));
        let none = || Duration::ZERO;
        assert_eq!(
            own.fetch(&direct(status(404)), &ticket("a.png"), &none),
            FAILED
        );
        assert!(asked.lock().unwrap().is_empty());
    }
}
