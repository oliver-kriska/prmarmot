//! What GitHub's rendered bodies say about the uploads of one overview:
//! the description's ([`super::rendered`]) and its comments' and review
//! summaries'.
//!
//! Each body keeps [`Rendered`]'s rule: an upload is fetched by its own
//! address first, and only a refusal (404, as in a private repository) makes
//! the rendered body be read for the signed address it names. The comments
//! are read together: one request names the entry whose upload was refused
//! and the other drawn entries that hold uploads and are not read yet, at
//! most [`MAX_COMMENT_IDS`], so a conversation full of screenshots does not
//! send one request a card. One such request is out at a time, at most
//! [`MAX_COMMENT_ASKS`] a visit; nothing here runs on a timer.
//!
//! An upload named in the description and in a comment belongs to the body
//! that was drawn first. Pure, as [`super::rendered`]: no clock, no network.

use std::collections::VecDeque;
use std::fmt::Write;

use serde_json::Value;

use super::fetch::Fetched;
use super::rendered::{self, uploads_in, After, Rendered, Rendering, Unread};
use super::{attachment_uuid, SignedMedia, MAX_MEDIA_PER_BODY, MAX_MEDIA_PER_PAGE};
use crate::github::review_threads::Graphql;

/// Entries one request reads. A proposed maximum, not a measurement: the
/// conversation's own page size.
pub const MAX_COMMENT_IDS: usize = 30;
/// Requests for the comments' rendered bodies per overview visit, all
/// comments together. A proposed maximum, not a measurement: the
/// description's own ([`rendered::MAX_ASKS`]).
pub const MAX_COMMENT_ASKS: u32 = 12;
/// Entries holding uploads remembered, the oldest forgotten first: a page
/// draws at most this many pictures.
pub const MAX_COMMENT_BODIES: usize = MAX_MEDIA_PER_PAGE;
/// The longest node id sent.
const MAX_NODE_ID: usize = 128;

/// Which rendered bodies to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Description,
    /// These entries of the conversation, by node id.
    Comments(Vec<String>),
}

/// The uploads one rendered body draws. `entry` is `None` for the
/// description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    pub entry: Option<String>,
    pub media: Vec<SignedMedia>,
}

/// The answer to an [`Ask`].
pub type Answer = Result<Vec<Drawn>, Unread>;

/// The comments' request: each entry's rendered body, and the rate limit.
/// The ids are inlined, checked to be plain node ids; `None` when none is.
pub fn comments_query(ids: &[String]) -> Option<String> {
    let plain = |id: &&String| {
        !id.is_empty()
            && id.len() <= MAX_NODE_ID
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'='))
    };
    let mut list = String::new();
    for id in ids.iter().filter(plain).take(MAX_COMMENT_IDS) {
        let comma = if list.is_empty() { "" } else { "," };
        let _ = write!(list, "{comma}\"{id}\"");
    }
    (!list.is_empty()).then(|| {
        format!(
            "query{{\n  rateLimit {{ limit cost remaining resetAt }}\n  nodes(ids:[{list}]){{ __typename ... on IssueComment{{ id bodyHTML }} ... on PullRequestReview{{ id bodyHTML }} }}\n}}"
        )
    })
}

/// The uploads the answer to [`comments_query`] draws, by entry. An entry
/// GitHub gave nothing for (deleted since) is left out.
fn parse_comments(answer: &Value) -> Answer {
    let nodes = answer
        .pointer("/data/nodes")
        .and_then(Value::as_array)
        .ok_or(Unread)?;
    Ok(nodes
        .iter()
        .filter_map(|node| {
            Some(Drawn {
                entry: Some(node.get("id")?.as_str()?.to_owned()),
                media: uploads_in(node.get("bodyHTML")?.as_str()?),
            })
        })
        .collect())
}

/// Send `ask` for `repo`'s pull request `number` and read the answer.
pub fn fetch(graphql: Graphql, repo: &str, number: u64, ask: &Ask) -> Answer {
    match ask {
        Ask::Description => {
            rendered::fetch(graphql, repo, number).map(|media| vec![Drawn { entry: None, media }])
        }
        Ask::Comments(ids) => match graphql(&comments_query(ids).ok_or(Unread)?, &[]) {
            Ok(Some(answer)) => parse_comments(&answer),
            _ => Err(Unread),
        },
    }
}

/// One comment or review summary that holds uploads.
#[derive(Debug)]
struct Comment {
    id: String,
    /// The uploads drawn in it, at most [`MAX_MEDIA_PER_BODY`].
    uuids: Vec<String>,
    rendered: Rendered,
}

/// What the rendered bodies say for one overview visit.
#[derive(Debug, Default)]
pub struct Bodies {
    description: Rendered,
    /// The uploads drawn in the description, at most
    /// [`MAX_MEDIA_PER_BODY`].
    described: Vec<String>,
    comments: VecDeque<Comment>,
    comment_asks: u32,
    /// The comments' request is out.
    reading: bool,
}

impl Bodies {
    /// `url` is drawn in `entry` (`None`: the description).
    pub fn holds(&mut self, entry: Option<&str>, url: &str) {
        let Some(uuid) = attachment_uuid(url) else {
            return;
        };
        if self.described.contains(&uuid) || self.comment(&uuid).is_some() {
            return;
        }
        let Some(entry) = entry else {
            if self.described.len() < MAX_MEDIA_PER_BODY {
                self.described.push(uuid);
            }
            return;
        };
        if let Some(comment) = self.comments.iter_mut().find(|c| c.id == entry) {
            if comment.uuids.len() < MAX_MEDIA_PER_BODY {
                comment.uuids.push(uuid);
            }
            return;
        }
        if self.comments.len() >= MAX_COMMENT_BODIES {
            self.comments.pop_front();
        }
        self.comments.push_back(Comment {
            id: entry.to_owned(),
            uuids: vec![uuid],
            rendered: Rendered::default(),
        });
    }

    /// The comment `uuid` belongs to; `None` for the description's, and
    /// for an upload not drawn yet.
    fn comment(&self, uuid: &str) -> Option<&Comment> {
        self.comments
            .iter()
            .find(|c| c.uuids.iter().any(|held| held == uuid))
    }

    fn comment_of(&self, url: &str) -> Option<&Comment> {
        if self.comments.is_empty() {
            return None;
        }
        self.comment(&attachment_uuid(url)?)
    }

    fn body_mut(&mut self, url: &str) -> &mut Rendered {
        let uuid = (!self.comments.is_empty())
            .then(|| attachment_uuid(url))
            .flatten();
        let comment =
            uuid.and_then(|uuid| self.comments.iter_mut().find(|c| c.uuids.contains(&uuid)));
        match comment {
            Some(comment) => &mut comment.rendered,
            None => &mut self.description,
        }
    }

    /// [`Rendered::is_video`] of the body `url` belongs to.
    pub fn is_video(&self, url: &str) -> bool {
        self.comment_of(url)
            .map_or(&self.description, |c| &c.rendered)
            .is_video(url)
    }

    /// [`Rendered::decide`] of the body `url` belongs to. An upload of a
    /// comment waits while another comments' request is out, and ends in
    /// words when the visit's [`MAX_COMMENT_ASKS`] are spent.
    pub fn decide(&self, url: &str, now: u64) -> Rendering {
        let Some(comment) = self.comment_of(url) else {
            return self.description.decide(url, now);
        };
        match comment.rendered.decide(url, now) {
            Rendering::Ask if self.reading => Rendering::Wait,
            Rendering::Ask if self.comment_asks >= MAX_COMMENT_ASKS => {
                Rendering::Ended(Fetched::Failed {
                    status: None,
                    retry: false,
                })
            }
            rendering => rendering,
        }
    }

    /// The request [`Rendering::Ask`] for `url` needs, now being sent.
    /// `None` (and nothing changes) when one is out or none is left.
    pub fn asking(&mut self, url: &str, now: u64) -> Option<Ask> {
        let Some(wanted) = self.comment_of(url).map(|c| c.id.clone()) else {
            return self.description.asking().then_some(Ask::Description);
        };
        if self.reading || self.comment_asks >= MAX_COMMENT_ASKS {
            return None;
        }
        let mut ids = Vec::new();
        // The refused upload's own entry first: it is never the one left out.
        for first in [true, false] {
            for comment in &mut self.comments {
                if ids.len() < MAX_COMMENT_IDS
                    && (comment.id == wanted) == first
                    && (first || comment.rendered.due(now))
                    && comment.rendered.asking()
                {
                    ids.push(comment.id.clone());
                }
            }
        }
        if ids.is_empty() {
            return None;
        }
        self.reading = true;
        self.comment_asks += 1;
        Some(Ask::Comments(ids))
    }

    /// The answer to `ask`. An entry the answer leaves out draws nothing.
    pub fn answered(&mut self, ask: &Ask, answer: Answer) {
        let of = |entry: Option<&str>| match &answer {
            Ok(drawn) => Ok(drawn
                .iter()
                .find(|d| d.entry.as_deref() == entry)
                .map(|d| d.media.clone())
                .unwrap_or_default()),
            Err(Unread) => Err(Unread),
        };
        match ask {
            Ask::Description => self.description.answered(of(None)),
            Ask::Comments(ids) => {
                self.reading = false;
                for comment in &mut self.comments {
                    if ids.contains(&comment.id) {
                        comment.rendered.answered(of(Some(&comment.id)));
                    }
                }
            }
        }
    }

    /// [`Rendered::ended`] of the body `url` belongs to.
    pub fn ended(&mut self, url: &str, signed: bool, result: &Fetched) -> After {
        self.body_mut(url).ended(url, signed, result)
    }

    /// Whether the last read of the body `url` belongs to failed.
    pub fn failed(&self, url: &str) -> bool {
        self.comment_of(url)
            .map_or(&self.description, |c| &c.rendered)
            .failed()
    }

    /// The reader's Try again on `url`: the description's read, or every
    /// comment's that failed, since those are read together.
    pub fn try_again(&mut self, url: &str) {
        if self.comment_of(url).is_none() {
            return self.description.try_again();
        }
        for comment in &mut self.comments {
            comment.rendered.try_again();
        }
    }

    /// Whether `url` and `other` are read by the same request.
    pub fn read_together(&self, url: &str, other: &str) -> bool {
        self.comment_of(url).is_some() == self.comment_of(other).is_some()
    }

    /// The requests out were dropped with the page: they are due again.
    pub fn interrupted(&mut self) {
        self.reading = false;
        self.description.interrupted();
        for comment in &mut self.comments {
            comment.rendered.interrupted();
        }
    }
}

#[cfg(test)]
mod tests;
