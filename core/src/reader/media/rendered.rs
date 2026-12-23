//! A private repository's uploads, loaded through the signed addresses in
//! the description's rendered HTML.
//!
//! GitHub serves an upload in a private repository only to a signed-in
//! browser: its address in the body (`github.com/user-attachments/…`)
//! answers 404 without one, and no token is ever sent to it. The body's
//! rendered HTML (`bodyHTML`, one GraphQL request, 1 point) names each
//! upload it draws by a signed `private-user-images.githubusercontent.com`
//! address that loads without credentials for 300 s ([`super::access`]).
//!
//! When it is read: never before an upload has been refused. A picture is
//! first fetched by its own address, so a public repository never sends
//! the request. The first upload answering 404 sends it once for the
//! Overview; the uploads wait for it rather than each being refused, and an
//! upload never refused by its own address (a public one beside a deleted
//! one) still loads by it, whatever the answer says.
//!
//! It is sent again only when a picture has to be fetched right then (its
//! first draw, a folded section opened, a picture evicted and scrolled back
//! into view) and its signed address is within [`super::RENEW_MARGIN`] of
//! expiring, so an expired address is never fetched; when a signed address
//! was refused (once per answer); and after a failed request, only by the
//! reader's Try again. Nothing here runs on a timer: an Overview whose
//! pictures are all drawn sends nothing however long it stays open, and a
//! board refresh never asks. [`MAX_ASKS`] per visit is a backstop.
//!
//! The signed addresses are a secret while they live: [`Rendered`] holds
//! them in memory only, the front end drops it with the Overview, and no
//! error or debug text here carries one ([`Unread`] is empty). An upload
//! the rendered body does not draw as an image or a video ends in words
//! with Open on GitHub; one it draws as a video reads as a video. Only
//! uploads are taken from the rendered body here: external images keep
//! their own rule ([`super::policy`]).
//!
//! Pure: no clock (the front end passes `now`), no network (the front end
//! sends [`query`] through its provider and hands the answer back).

use serde_json::Value;

use super::fetch::Fetched;
use super::MAX_MEDIA_PER_BODY;
use super::{classify, decide, signed_for, signed_urls, Decision, MediaKind, MediaOrigin};
use super::{Access, SignedKey, SignedMedia, RENEW_MARGIN};
use crate::github::diff::valid_repo;
use crate::github::review_threads::Graphql;

/// The ceiling on the answer: GitHub's longest body renders to well under
/// it, and the HTML is read only up to [`super::MAX_BODY_HTML_SCAN`].
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Requests for the rendered body per Overview visit: the first, and
/// renewals every 270 s for about an hour while pictures are wanted.
pub const MAX_ASKS: u32 = 12;

/// The request: the pull request's rendered body, and the rate limit. The
/// number is inlined, as in the reader's other pull-request queries.
pub fn query(number: u64) -> String {
    format!(
        "query($owner:String!,$name:String!){{\n  rateLimit {{ limit cost remaining resetAt }}\n  repository(owner:$owner, name:$name){{ pullRequest(number:{number}){{ bodyHTML }} }}\n}}"
    )
}

/// The rendered body could not be read. Deliberately empty: nothing from
/// the request or its answer is kept with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread;

/// The uploads GitHub's answer to [`query`] draws, by uuid. The HTML is
/// read and let go; only the uploads' signed addresses are kept.
pub fn parse_answer(answer: &Value) -> Result<Vec<SignedMedia>, Unread> {
    let html = answer
        .pointer("/data/repository/pullRequest/bodyHTML")
        .and_then(Value::as_str)
        .ok_or(Unread)?;
    Ok(uploads_in(html))
}

/// The uploads one rendered body draws, by uuid.
pub(super) fn uploads_in(html: &str) -> Vec<SignedMedia> {
    signed_urls(html)
        .into_iter()
        .filter(|signed| matches!(signed.key, SignedKey::Attachment(_)))
        .collect()
}

/// Send [`query`] for `repo`'s pull request `number` and read the answer.
/// An answer too large, refused or malformed is [`Unread`].
pub fn fetch(graphql: Graphql, repo: &str, number: u64) -> Result<Vec<SignedMedia>, Unread> {
    let (owner, name) = repo
        .split_once('/')
        .filter(|_| valid_repo(repo))
        .ok_or(Unread)?;
    match graphql(&query(number), &[("owner", owner), ("name", name)]) {
        Ok(Some(answer)) => parse_answer(&answer),
        _ => Err(Unread),
    }
}

/// What the rendered body says for one Overview visit.
#[derive(Debug, Default)]
pub struct Rendered {
    phase: Phase,
    asks: u32,
    /// The uploads refused by their own address in this visit, by uuid (at
    /// most [`super::MAX_MEDIA_PER_BODY`]). Any other upload is public, or
    /// not tried yet: it loads by its own address whatever the rendered
    /// body says, so one refused upload never holds back the rest.
    refused: Vec<String>,
}

#[derive(Debug)]
enum Phase {
    /// Not being read. `needed`: an upload was refused by its own address,
    /// or the last answer is due again. `after_refusal`: the next answer
    /// follows a signed address being refused.
    Unasked {
        needed: bool,
        after_refusal: bool,
    },
    Asking {
        after_refusal: bool,
    },
    Known {
        media: Vec<SignedMedia>,
        after_refusal: bool,
    },
    Failed,
}

impl Default for Phase {
    fn default() -> Self {
        Phase::Unasked {
            needed: false,
            after_refusal: false,
        }
    }
}

/// What to do for one address in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendering {
    /// Core's decision, as for any picture: a signed address is a `Load`
    /// good until its `expires_at`.
    Decided(Decision),
    /// Send [`query`] now ([`Rendered::asking`]), then wait for it.
    Ask,
    /// The rendered body is being read: wait.
    Wait,
    /// Ends without a fetch, in [`super::fetch::fetched_slot`]'s words.
    Ended(Fetched),
}

/// What to do with a fetch that ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Show it as it ended.
    End,
    /// Forget it: the picture is decided again when it is drawn, after the
    /// rendered body is read.
    Again,
}

/// The words for an upload the rendered body does not draw as an image or
/// a video (a file, or an address inside code): Couldn't load image, Open
/// on GitHub.
const NOT_DRAWN: Fetched = Fetched::Failed {
    status: Some(404),
    retry: false,
};

fn upload_uuid(url: &str) -> Option<String> {
    match classify(url) {
        MediaOrigin::GithubAttachment { uuid } => Some(uuid),
        _ => None,
    }
}

impl Rendered {
    /// An upload written as an image or a plain link can be a movie.
    pub fn is_video(&self, url: &str) -> bool {
        matches!(&self.phase, Phase::Known { media, .. }
            if signed_for(url, media).is_some_and(|s| s.kind == MediaKind::Video))
    }

    /// What to do for `url`, a body's address, at `now` (seconds since the
    /// Unix epoch).
    pub fn decide(&self, url: &str, now: u64) -> Rendering {
        let direct = || Rendering::Decided(decide(url, &[], Some(now)));
        let Some(uuid) = upload_uuid(url) else {
            return direct();
        };
        let refused = self.refused.contains(&uuid);
        match &self.phase {
            Phase::Unasked { needed: false, .. } => direct(),
            Phase::Unasked { needed: true, .. } => self.ask_or_end(),
            Phase::Asking { .. } => Rendering::Wait,
            Phase::Failed if refused => Rendering::Ended(Fetched::Failed {
                status: None,
                retry: true,
            }),
            Phase::Failed => direct(),
            Phase::Known { media, .. } => match signed_for(url, media) {
                None if refused => Rendering::Ended(NOT_DRAWN),
                None => direct(),
                Some(_) => match decide(url, media, Some(now)) {
                    Decision::Renew => self.ask_or_end(),
                    decision => Rendering::Decided(decision),
                },
            },
        }
    }

    fn ask_or_end(&self) -> Rendering {
        if self.asks >= MAX_ASKS {
            Rendering::Ended(Fetched::Failed {
                status: None,
                retry: false,
            })
        } else {
            Rendering::Ask
        }
    }

    /// The request is being sent. `false` (and nothing changes) when it is
    /// already under way or the visit's [`MAX_ASKS`] are spent.
    pub fn asking(&mut self) -> bool {
        if matches!(self.phase, Phase::Asking { .. }) || self.asks >= MAX_ASKS {
            return false;
        }
        let after_refusal = matches!(
            self.phase,
            Phase::Unasked {
                after_refusal: true,
                ..
            }
        );
        self.phase = Phase::Asking { after_refusal };
        self.asks += 1;
        true
    }

    /// The request's answer. Ignored unless one is under way.
    pub fn answered(&mut self, answer: Result<Vec<SignedMedia>, Unread>) {
        let Phase::Asking { after_refusal } = self.phase else {
            return;
        };
        self.phase = match answer {
            Ok(media) => Phase::Known {
                media,
                after_refusal,
            },
            Err(Unread) => Phase::Failed,
        };
    }

    /// A fetch of `url` ended with `result`; `signed` when its ticket was a
    /// signed address.
    pub fn ended(&mut self, url: &str, signed: bool, result: &Fetched) -> After {
        let Some(uuid) = upload_uuid(url) else {
            return After::End;
        };
        match (signed, result) {
            // Refused by its own address: a private repository's upload.
            (
                false,
                Fetched::Failed {
                    status: Some(404), ..
                },
            ) => {
                if !self.refused.contains(&uuid) && self.refused.len() < MAX_MEDIA_PER_BODY {
                    self.refused.push(uuid);
                }
                if let Phase::Unasked { needed, .. } = &mut self.phase {
                    *needed = true;
                }
                After::Again
            }
            (true, Fetched::Expired) => match self.phase {
                Phase::Known {
                    after_refusal: false,
                    ..
                } => {
                    self.phase = Phase::Unasked {
                        needed: true,
                        after_refusal: true,
                    };
                    After::Again
                }
                // A newer answer is coming or due.
                Phase::Asking { .. } | Phase::Unasked { needed: true, .. } => After::Again,
                _ => After::End,
            },
            _ => After::End,
        }
    }

    /// Whether a read that is being sent for another body anyway should
    /// take this one along: it was never read, is due again, or names an
    /// address about to expire.
    pub(super) fn due(&self, now: u64) -> bool {
        match &self.phase {
            Phase::Unasked { .. } => true,
            Phase::Known { media, .. } => media.iter().any(|signed| {
                matches!(signed.access, Access::Signed { expires_at }
                    if now.saturating_add(RENEW_MARGIN) >= expires_at)
            }),
            Phase::Asking { .. } | Phase::Failed => false,
        }
    }

    /// The request under way was dropped: it is due again.
    pub(super) fn interrupted(&mut self) {
        if matches!(self.phase, Phase::Asking { .. }) {
            self.phase = Phase::Unasked {
                needed: true,
                after_refusal: false,
            };
        }
    }

    /// Whether the last request failed (the uploads show Try again).
    pub fn failed(&self) -> bool {
        matches!(self.phase, Phase::Failed)
    }

    /// The reader's Try again after a failed request: the next upload
    /// drawn asks once more (within [`MAX_ASKS`]). Nothing else changes.
    pub fn try_again(&mut self) {
        if matches!(self.phase, Phase::Failed) {
            self.phase = Phase::Unasked {
                needed: true,
                after_refusal: false,
            };
        }
    }

    /// Requests sent in this visit.
    pub fn asks(&self) -> u32 {
        self.asks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::GhError;
    use std::cell::{Cell, RefCell};

    /// The pinned moment the tests read as "now".
    const NOW: u64 = 1_765_368_000;
    const IMAGE: &str = "0a1b2c3d-1111-4a2b-8c3d-4e5f6a7b8c9d";
    const VIDEO: &str = "0a1b2c3d-2222-4a2b-8c3d-4e5f6a7b8c9d";
    const FILE: &str = "0a1b2c3d-3333-4a2b-8c3d-4e5f6a7b8c9d";

    fn upload(uuid: &str) -> String {
        format!("https://github.com/user-attachments/assets/{uuid}")
    }

    fn encode(bytes: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (k, b)| n | u32::from(*b) << (16 - 8 * k));
            for k in 0..=chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            }
        }
        out
    }

    /// A made-up signed address for `uuid`, good until `exp`.
    fn signed(uuid: &str, ext: &str, exp: u64) -> String {
        let claims = format!(r#"{{"exp":{exp},"nbf":{}}}"#, exp - 300);
        format!(
            "https://private-user-images.githubusercontent.com/1/2-{uuid}.{ext}?jwt={}.{}.made-up",
            encode(br#"{"alg":"HS256"}"#),
            encode(claims.as_bytes())
        )
    }

    /// A hand-written GraphQL answer whose rendered body draws an image and
    /// a video through signed addresses good until `exp`, an external
    /// image through the proxy, and leaves a third upload as a link.
    fn answer(exp: u64) -> Value {
        let html = format!(
            "<p><a href=\"{image}\"><img src=\"{image}\" alt=\"Map\"></a></p>\
             <video src=\"{video}\"></video>\
             <p><img src=\"https://camo.githubusercontent.com/abc/def\" data-canonical-src=\"https://img.shields.io/x.svg\"></p>\
             <p><a href=\"{file}\">notes.zip</a></p>",
            image = signed(IMAGE, "png", exp).replace('&', "&amp;"),
            video = signed(VIDEO, "mp4", exp),
            file = upload(FILE),
        );
        serde_json::json!({
            "data": {
                "rateLimit": { "limit": 5000, "cost": 1, "remaining": 4999, "resetAt": "2026-12-10T13:00:00Z" },
                "repository": { "pullRequest": { "bodyHTML": html } }
            }
        })
    }

    fn known(exp: u64) -> Rendered {
        let mut rendered = Rendered::default();
        rendered.ended(&upload(IMAGE), false, &NOT_FOUND);
        assert!(rendered.asking());
        rendered.answered(parse_answer(&answer(exp)));
        rendered
    }

    const NOT_FOUND: Fetched = Fetched::Failed {
        status: Some(404),
        retry: false,
    };

    fn loads(rendering: &Rendering) -> &str {
        match rendering {
            Rendering::Decided(Decision::Load { url, .. }) => url,
            other => panic!("not a load: {other:?}"),
        }
    }

    #[test]
    fn the_request_reads_only_the_rendered_body() {
        let query = query(284);
        assert!(query.contains("pullRequest(number:284){ bodyHTML }"));
        assert!(query.contains("rateLimit"));
        assert!(!query.contains("mutation"));
        let sent = RefCell::new(Vec::new());
        let graphql = |q: &str, vars: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
            sent.borrow_mut().push((
                q.to_owned(),
                vars.iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect::<Vec<_>>(),
            ));
            Ok(Some(answer(NOW + 300)))
        };
        let media = fetch(&graphql, "demo-labs/atlas", 284).expect("read");
        assert_eq!(sent.borrow().len(), 1);
        assert_eq!(
            sent.borrow()[0].1,
            vec![
                ("owner".to_string(), "demo-labs".to_string()),
                ("name".to_string(), "atlas".to_string())
            ]
        );
        // Uploads only, by uuid: the proxied badge is not taken here.
        let keys: Vec<_> = media.iter().map(|m| (m.key.clone(), m.kind)).collect();
        assert_eq!(
            keys,
            vec![
                (SignedKey::Attachment(IMAGE.into()), MediaKind::Image),
                (SignedKey::Attachment(VIDEO.into()), MediaKind::Video),
            ]
        );
        assert_eq!(fetch(&graphql, "not a repo", 1), Err(Unread));
    }

    #[test]
    fn an_unreadable_answer_keeps_nothing_of_it() {
        let refused = |_: &str, _: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
            Err(GhError::Parse("anything".into()))
        };
        let too_large =
            |_: &str, _: &[(&str, &str)]| -> Result<Option<Value>, GhError> { Ok(None) };
        let no_pr = |_: &str, _: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
            Ok(Some(
                serde_json::json!({"data": {"repository": {"pullRequest": null}}}),
            ))
        };
        for graphql in [
            &refused as Graphql,
            &too_large as Graphql,
            &no_pr as Graphql,
        ] {
            assert_eq!(fetch(graphql, "demo-labs/atlas", 1), Err(Unread));
        }
        // The error says nothing: no address, no answer.
        assert_eq!(format!("{Unread:?}"), "Unread");
    }

    /// A public repository: the upload's own address loads, nothing else
    /// is asked.
    #[test]
    fn a_public_upload_loads_by_its_own_address() {
        let mut rendered = Rendered::default();
        assert_eq!(loads(&rendered.decide(&upload(IMAGE), NOW)), upload(IMAGE));
        let busy = Fetched::Failed {
            status: Some(503),
            retry: true,
        };
        assert_eq!(rendered.ended(&upload(IMAGE), false, &busy), After::End);
        assert_eq!(loads(&rendered.decide(&upload(IMAGE), NOW)), upload(IMAGE));
        assert_eq!(rendered.asks(), 0);
        // Not an upload: never waits on the rendered body.
        let raw = "https://raw.githubusercontent.com/o/r/main/a.png";
        assert_eq!(rendered.ended(raw, false, &NOT_FOUND), After::End);
        assert_eq!(loads(&rendered.decide(raw, NOW)), raw);
    }

    /// The first upload refused by its own address sends one request; the
    /// others wait for it, then load by their signed addresses.
    #[test]
    fn one_request_for_the_visit_then_the_signed_addresses() {
        let mut rendered = Rendered::default();
        assert_eq!(
            rendered.ended(&upload(IMAGE), false, &NOT_FOUND),
            After::Again
        );
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Ask);
        assert!(rendered.asking());
        assert!(!rendered.asking(), "one at a time");
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Wait);
        // A second upload refused while the request is out waits too.
        assert_eq!(
            rendered.ended(&upload(FILE), false, &NOT_FOUND),
            After::Again
        );
        rendered.answered(parse_answer(&answer(NOW + 300)));
        let image = rendered.decide(&upload(IMAGE), NOW);
        assert_eq!(loads(&image), signed(IMAGE, "png", NOW + 300));
        assert_eq!(
            image,
            Rendering::Decided(Decision::Load {
                url: signed(IMAGE, "png", NOW + 300),
                expires_at: Some(NOW + 300)
            })
        );
        // Drawn as a video: probe by its signed address, with the same renewal margin.
        assert!(rendered.is_video(&upload(VIDEO)));
        assert_eq!(
            loads(&rendered.decide(&upload(VIDEO), NOW)),
            signed(VIDEO, "mp4", NOW + 300)
        );
        assert_eq!(rendered.decide(&upload(VIDEO), NOW + 270), Rendering::Ask);
        // Not drawn as media (a file): words with Open on GitHub.
        assert_eq!(
            rendered.decide(&upload(FILE), NOW),
            Rendering::Ended(NOT_DRAWN)
        );
        // An upload never refused (a public one beside a deleted one)
        // still loads by its own address.
        let other = upload("0a1b2c3d-4444-4a2b-8c3d-4e5f6a7b8c9d");
        assert_eq!(loads(&rendered.decide(&other, NOW)), other);
        // Within its life the address is used again without a request.
        assert_eq!(
            loads(&rendered.decide(&upload(IMAGE), NOW + 200)),
            signed(IMAGE, "png", NOW + 300)
        );
        assert_eq!(rendered.asks(), 1);
    }

    /// An address at or near its end is never handed on: the rendered body
    /// is asked again, and the fresh address is used.
    #[test]
    fn an_expired_address_is_not_fetched() {
        let mut rendered = known(NOW - 10);
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Ask);
        // Within the margin counts as expired too.
        let mut soon = known(NOW + 20);
        assert_eq!(soon.decide(&upload(IMAGE), NOW), Rendering::Ask);
        assert!(soon.asking());
        assert!(rendered.asking());
        assert_eq!(rendered.asks(), 2);
        rendered.answered(parse_answer(&answer(NOW + 300)));
        assert_eq!(
            loads(&rendered.decide(&upload(IMAGE), NOW)),
            signed(IMAGE, "png", NOW + 300)
        );
        // Time passes while the picture is still wanted: asked once more.
        assert_eq!(rendered.decide(&upload(IMAGE), NOW + 280), Rendering::Ask);
    }

    /// A signed address refused asks once more; refused again, it ends.
    #[test]
    fn a_refused_address_asks_once_more() {
        let mut rendered = known(NOW + 300);
        let address = signed(IMAGE, "png", NOW + 300);
        assert_eq!(loads(&rendered.decide(&upload(IMAGE), NOW)), address);
        assert_eq!(
            rendered.ended(&upload(IMAGE), true, &Fetched::Expired),
            After::Again
        );
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Ask);
        assert!(rendered.asking());
        rendered.answered(parse_answer(&answer(NOW + 300)));
        assert_eq!(rendered.asks(), 2);
        assert_eq!(
            rendered.ended(&upload(IMAGE), true, &Fetched::Expired),
            After::End
        );
        assert_eq!(rendered.asks(), 2);
    }

    /// A failed request: the uploads say Couldn't load image with Try
    /// again, which asks once more.
    #[test]
    fn a_failed_request_offers_try_again() {
        let mut rendered = Rendered::default();
        rendered.ended(&upload(IMAGE), false, &NOT_FOUND);
        assert!(rendered.asking());
        rendered.answered(Err(Unread));
        assert!(rendered.failed());
        let failed = Rendering::Ended(Fetched::Failed {
            status: None,
            retry: true,
        });
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), failed);
        // One not refused yet tries its own address.
        assert_eq!(loads(&rendered.decide(&upload(FILE), NOW)), upload(FILE));
        rendered.try_again();
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Ask);
        assert!(rendered.asking());
        rendered.answered(parse_answer(&answer(NOW + 300)));
        assert_eq!(
            loads(&rendered.decide(&upload(IMAGE), NOW)),
            signed(IMAGE, "png", NOW + 300)
        );
        // An answer nobody waits for is dropped.
        rendered.answered(Err(Unread));
        assert!(!rendered.failed());
    }

    /// However long the Overview stays open, the requests are bounded.
    #[test]
    fn requests_per_visit_are_bounded() {
        let mut rendered = Rendered::default();
        rendered.ended(&upload(IMAGE), false, &NOT_FOUND);
        let now = Cell::new(NOW);
        for _ in 0..MAX_ASKS {
            assert_eq!(rendered.decide(&upload(IMAGE), now.get()), Rendering::Ask);
            assert!(rendered.asking());
            rendered.answered(parse_answer(&answer(now.get() + 300)));
            now.set(now.get() + 300);
        }
        assert_eq!(rendered.asks(), MAX_ASKS);
        assert!(!rendered.asking());
        assert_eq!(
            rendered.decide(&upload(IMAGE), now.get()),
            Rendering::Ended(Fetched::Failed {
                status: None,
                retry: false
            })
        );
    }

    /// Deciding costs nothing: only [`Rendered::asking`] sends, and the
    /// front end calls it only for a picture it has to fetch right then.
    /// With every wanted picture drawn, an hour passes and nothing is
    /// asked; the next picture that has to be fetched asks once.
    #[test]
    fn drawn_pictures_send_nothing_however_long() {
        let mut rendered = known(NOW + 300);
        let mut sent = rendered.asks();
        // The picture loads and is drawn; the reader stays an hour. Its
        // place is decided again on every frame, which sends nothing.
        for minute in 0..=60 {
            let _ = rendered.decide(&upload(IMAGE), NOW + minute * 60);
        }
        assert_eq!(rendered.asks(), sent, "an hour with every picture drawn");
        // Evicted and scrolled back: now it has to be fetched, once.
        assert_eq!(rendered.decide(&upload(IMAGE), NOW + 3600), Rendering::Ask);
        assert!(rendered.asking());
        sent += 1;
        assert_eq!(rendered.asks(), sent);
    }

    /// A board refresh asks nothing: a failed request stays failed until the
    /// reader's Try again (or the Overview opens again: a new `Rendered`).
    #[test]
    fn only_the_reader_asks_again_after_a_failure() {
        let mut rendered = Rendered::default();
        rendered.ended(&upload(IMAGE), false, &NOT_FOUND);
        assert!(rendered.asking());
        rendered.answered(Err(Unread));
        // Nothing but Try again leaves the failure; Known is never reset.
        assert!(rendered.failed());
        let mut known = known(NOW + 300);
        known.try_again();
        assert_eq!(
            loads(&known.decide(&upload(IMAGE), NOW)),
            signed(IMAGE, "png", NOW + 300)
        );
        assert_eq!(known.asks(), 1);
        rendered.try_again();
        assert_eq!(rendered.decide(&upload(IMAGE), NOW), Rendering::Ask);
        assert_eq!(Rendered::default().asks(), 0);
    }

    /// What a public repository pays for a deleted upload, once per visit:
    /// its own address answers 404, one request for the rendered body, and
    /// "Couldn't load image" with Open on GitHub. Its other uploads load
    /// by their own addresses at no further cost.
    #[test]
    fn a_deleted_upload_in_a_public_repository_costs_one_request() {
        let deleted = upload("0a1b2c3d-5555-4a2b-8c3d-4e5f6a7b8c9d");
        let public = upload(IMAGE);
        let mut rendered = Rendered::default();
        let (mut direct, mut signed_fetches) = (0, 0);
        // The public picture loads by its own address before the deleted
        // one is refused; the rendered body draws it, not the deleted one.
        assert_eq!(loads(&rendered.decide(&public, NOW)), public);
        direct += 1;
        assert_eq!(loads(&rendered.decide(&deleted, NOW)), deleted);
        direct += 1;
        assert_eq!(rendered.ended(&deleted, false, &NOT_FOUND), After::Again);
        assert_eq!(rendered.decide(&deleted, NOW), Rendering::Ask);
        assert!(rendered.asking());
        rendered.answered(parse_answer(&answer(NOW + 300)));
        assert_eq!(rendered.decide(&deleted, NOW), Rendering::Ended(NOT_DRAWN));
        // Another public upload drawn later: its own address, no request.
        let later = upload("0a1b2c3d-6666-4a2b-8c3d-4e5f6a7b8c9d");
        assert_eq!(loads(&rendered.decide(&later, NOW)), later);
        direct += 1;
        assert_eq!((direct, signed_fetches, rendered.asks()), (3, 0, 1));

        // Should GitHub still draw the deleted upload by a signed address,
        // that address is refused, asked for once more, and then it ends:
        // two requests, two refused signed fetches, at most.
        let mut drawn = Rendered::default();
        drawn.ended(&upload(IMAGE), false, &NOT_FOUND);
        assert!(drawn.asking());
        drawn.answered(parse_answer(&answer(NOW + 300)));
        for round in 0..2 {
            let Rendering::Decided(Decision::Load { .. }) = drawn.decide(&upload(IMAGE), NOW)
            else {
                panic!("round {round}: a signed load");
            };
            signed_fetches += 1;
            match drawn.ended(&upload(IMAGE), true, &Fetched::Expired) {
                After::Again => {
                    assert_eq!(drawn.decide(&upload(IMAGE), NOW), Rendering::Ask);
                    assert!(drawn.asking());
                    drawn.answered(parse_answer(&answer(NOW + 300)));
                }
                After::End => break,
            }
        }
        assert_eq!((signed_fetches, drawn.asks()), (2, 2));
    }
}
