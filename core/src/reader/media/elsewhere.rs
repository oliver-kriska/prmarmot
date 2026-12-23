//! Media on a board that is not GitHub's.
//!
//! On a GitHub board, GitHub's own addresses load because the board already
//! talks to GitHub ([`super::policy`]). On another forge's board GitHub is
//! one more outside host: its pictures ask first, like everyone else's.
//!
//! What loads there without asking is an upload of the request's own
//! project ([`Upload`]), from the host the board is signed in to: the first
//! request carries no credential and goes nowhere the board does not
//! already go. An upload of another project, or one on another host, asks,
//! and never reaches the signed-in route.

use super::fetch::{Fetched, LoadTicket, Unsupported};
use super::{host_and_path, policy, Decision, MediaRef};

/// Whether an upload of the request's own project asks before it loads,
/// like any other host's picture. The one switch for that choice.
pub const OWN_UPLOADS_ASK: bool = false;

/// The hexadecimal digits naming one upload.
const SECRET_LEN: usize = 32;
/// The longest file name kept, before it is encoded.
const MAX_NAME_BYTES: usize = 255;

/// A file uploaded to the request's own project, named as the forge's API
/// asks for it. Every part is checked, so the path it gives is one file of
/// one project and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    project: u64,
    secret: String,
    name: String,
}

impl Upload {
    /// `None` for a name that is not one file's: empty, `.`, `..`, or
    /// holding a slash or a control character, encoded or not.
    pub fn new(project: u64, secret: &str, name: &str) -> Option<Self> {
        let named = secret.len() == SECRET_LEN && secret.bytes().all(|b| b.is_ascii_hexdigit());
        if project == 0 || !named {
            return None;
        }
        Some(Upload {
            project,
            secret: secret.to_ascii_lowercase(),
            name: file_name(name)?,
        })
    }

    /// The API's path to the file, below its REST root.
    pub fn path(&self) -> String {
        format!(
            "projects/{}/uploads/{}/{}",
            self.project, self.secret, self.name
        )
    }

    /// The file's own page address on `site` (scheme, host and any folder
    /// the forge is served from), which a public project answers to anyone.
    pub fn address(&self, site: &str) -> String {
        format!(
            "{site}/-/project/{}/uploads/{}/{}",
            self.project, self.secret, self.name
        )
    }

    /// Whether the name says it is a video, which this version keeps as
    /// words on such a board.
    pub fn is_video(&self) -> bool {
        self.name.rsplit_once('.').is_some_and(|(_, ending)| {
            ["mp4", "m4v", "mov", "webm", "ogv"]
                .iter()
                .any(|video| ending.eq_ignore_ascii_case(video))
        })
    }

    pub(crate) fn held_bytes(&self) -> usize {
        self.secret.len() + self.name.len()
    }
}

/// One path segment, percent-encoded: what was encoded stays so, and two
/// dots in a row are written so that no check reads them as a step up.
fn file_name(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    let hex = |at: usize| {
        let digit = |b: &u8| char::from(*b).to_digit(16);
        Some((digit(bytes.get(at)?)? * 16 + digit(bytes.get(at + 1)?)?) as u8)
    };
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let (byte, used) = match bytes[at] {
            b'%' => hex(at + 1).map_or((b'%', 1), |byte| (byte, 3)),
            byte => (byte, 1),
        };
        if matches!(byte, b'/' | b'\\') || byte.is_ascii_control() {
            return None;
        }
        decoded.push(byte);
        at += used;
    }
    if decoded.is_empty()
        || decoded.len() > MAX_NAME_BYTES
        || matches!(decoded.as_slice(), b"." | b"..")
    {
        return None;
    }
    let mut out = String::with_capacity(decoded.len());
    for (at, &byte) in decoded.iter().enumerate() {
        let beside_a_dot = byte == b'.'
            && (decoded.get(at + 1) == Some(&b'.') || at > 0 && decoded[at - 1] == b'.');
        if !beside_a_dot
            && (byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(out)
}

/// What a picture on such a board needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The project's own upload: load it.
    Load(LoadTicket),
    /// Ask for its host, or refuse its address; never a `Load`.
    Decided(Decision),
    /// Ends in words with no request at all.
    Ended(Fetched),
}

/// [`policy`] where GitHub is an outside host too: every `https` address
/// asks.
pub fn decide(url: &str) -> Decision {
    match policy(url, None) {
        Decision::Load { url, .. } => Decision::Ask {
            host: host_and_path(&url).0,
            url,
        },
        decision => decision,
    }
}

/// What `media` needs on the board signed in to `host`.
pub fn verdict(media: &MediaRef, host: &str) -> Verdict {
    if let Some(upload) = own(media, host) {
        if upload.is_video() {
            return Verdict::Ended(Fetched::Unsupported(Unsupported::Video));
        }
        if !OWN_UPLOADS_ASK {
            if let Some(ticket) = accept(media, host) {
                return Verdict::Load(ticket);
            }
        }
    }
    Verdict::Decided(decide(&media.url))
}

/// The ticket `media` gives once its host is accepted.
pub fn accept(media: &MediaRef, host: &str) -> Option<LoadTicket> {
    let ticket = decide(&media.url).accept()?.elsewhere();
    Some(match own(media, host) {
        Some(upload) => ticket.for_upload(upload.clone()),
        None => ticket,
    })
}

/// The project's own upload `media` is, when it is on the board's host.
fn own<'a>(media: &'a MediaRef, host: &str) -> Option<&'a Upload> {
    media
        .upload
        .as_ref()
        .filter(|_| host_and_path(&media.url).0.eq_ignore_ascii_case(host))
}

#[cfg(test)]
mod tests {
    use super::super::{media_ref, Refusal};
    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    const SITE: &str = "https://gitlab.example";

    fn upload(name: &str) -> Upload {
        Upload::new(42, SECRET, name).expect(name)
    }

    fn placed(upload: Upload, site: &str) -> MediaRef {
        let mut media = media_ref(&upload.address(site), "Map".into(), None, None).unwrap();
        media.upload = Some(upload);
        media
    }

    #[test]
    fn an_upload_names_one_file_of_one_project() {
        for (typed, kept) in [
            ("map.png", "map.png"),
            ("trail%20map.png", "trail%20map.png"),
            ("trail map.png", "trail%20map.png"),
            ("100%.png", "100%25.png"),
            ("sn\u{ed}mka.png", "sn%C3%ADmka.png"),
            ("sn%c3%admka.png", "sn%C3%ADmka.png"),
            ("a..b.png", "a%2E%2Eb.png"),
            ("a?b#c.png", "a%3Fb%23c.png"),
        ] {
            let path = upload(typed).path();
            assert_eq!(path, format!("projects/42/uploads/{SECRET}/{kept}"));
            assert!(!path.contains("..") && path.bytes().all(|b| b.is_ascii_graphic()));
        }
        assert_eq!(
            upload("map.png").address(SITE),
            format!("{SITE}/-/project/42/uploads/{SECRET}/map.png")
        );
        for bad in [
            "",
            ".",
            "..",
            "%2e%2e",
            "a/b.png",
            "a%2Fb.png",
            "a%5cb.png",
            "a\\b",
            "a%00b",
            "a\nb",
        ] {
            assert_eq!(Upload::new(42, SECRET, bad), None, "{bad:?}");
        }
        assert_eq!(Upload::new(42, SECRET, &"a".repeat(256)), None);
        assert_eq!(Upload::new(0, SECRET, "a.png"), None);
        assert_eq!(Upload::new(42, "0a1b2c", "a.png"), None);
        assert_eq!(Upload::new(42, &"g".repeat(32), "a.png"), None);
    }

    /// The project's own upload loads, from the signed-in host only. The
    /// same file on another host, and another project's upload, ask.
    #[test]
    fn only_the_projects_own_upload_on_the_boards_host_loads_unasked() {
        let own = placed(upload("map.png"), SITE);
        let Verdict::Load(ticket) = verdict(&own, "GitLab.example") else {
            panic!("own upload")
        };
        assert_eq!(ticket.accepted_host(), Some("gitlab.example"));
        assert_eq!(ticket.upload(), Some(&upload("map.png")));

        let ask = |media: &MediaRef, host: &str| {
            assert_eq!(
                verdict(media, "gitlab.example"),
                Verdict::Decided(Decision::Ask {
                    host: host.into(),
                    url: media.url.clone()
                })
            );
            accept(media, "gitlab.example").unwrap()
        };
        let moved = placed(upload("map.png"), "https://other.example");
        assert_eq!(ask(&moved, "other.example").upload(), None);
        let another = media_ref(
            &format!("{SITE}/-/project/7/uploads/{SECRET}/map.png"),
            String::new(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(ask(&another, "gitlab.example").upload(), None);
    }

    #[test]
    fn a_video_of_the_project_ends_in_words_with_no_request() {
        for name in ["clip.mp4", "clip.MOV", "a.b.webm"] {
            assert_eq!(
                verdict(&placed(upload(name), SITE), "gitlab.example"),
                Verdict::Ended(Fetched::Unsupported(Unsupported::Video)),
                "{name}"
            );
        }
        assert!(!upload("mp4").is_video() && !upload("clip.mp4.png").is_video());
    }

    /// Off GitHub every address GitHub serves asks by its own host, while
    /// on GitHub's board the same addresses load as they always did.
    #[test]
    fn github_is_an_outside_host_off_githubs_board() {
        let uuid = "786f3c1a-2b4d-4e5f-8a9b-0c1d2e3f4a5b";
        for (url, host) in [
            (
                format!("https://github.com/user-attachments/assets/{uuid}"),
                "github.com",
            ),
            (
                "https://github.com/o/r/raw/main/a.png".to_owned(),
                "github.com",
            ),
            (
                "https://raw.githubusercontent.com/o/r/main/a.png".to_owned(),
                "raw.githubusercontent.com",
            ),
            (
                "https://camo.githubusercontent.com/aa/bb".to_owned(),
                "camo.githubusercontent.com",
            ),
            (
                "https://user-images.githubusercontent.com/1/a.png".to_owned(),
                "user-images.githubusercontent.com",
            ),
        ] {
            assert_eq!(
                decide(&url),
                Decision::Ask {
                    host: host.into(),
                    url: url.clone()
                }
            );
            // GitHub's board: unchanged.
            assert_eq!(
                super::super::decide(&url, &[], None),
                Decision::Load {
                    url: url.clone(),
                    expires_at: None
                }
            );
        }
        for (url, reason) in [
            ("http://github.com/a.png", Refusal::Insecure),
            ("javascript:alert(1)", Refusal::NotALink),
        ] {
            assert_eq!(decide(url), Decision::Refuse { reason });
        }
    }
}
