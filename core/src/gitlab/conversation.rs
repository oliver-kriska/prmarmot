//! A merge request's conversation on the overview: its comments, and who
//! approved it or asked for changes, oldest to newest, in the types and
//! under the bounds of [`crate::reader::conversation`].
//!
//! GitLab keeps both as notes, and an approval is a system note among many
//! others (labels, pushes, mentions). One request therefore reads two lists:
//! the newest [`PAGE_SIZE`] comments with their text, and the newest
//! [`MAX_EVENTS`] system notes without theirs. They are merged by time. A
//! list that goes further back than was read says nothing about the time
//! before its oldest note, so the page ends there and the next one goes on
//! from the same place in both.
//!
//! FACT (gitlab.com, 2026-12-23): of 70 recently updated open merge requests
//! of three public projects one had more than 100 system notes, and for none
//! would they have shortened the page. The query's complexity is 85 of 200.
//!
//! A comment on the diff is left out: the reader shows it at its line, as
//! it does on GitHub. So is a system note that decides nothing.

use serde_json::Value;

use super::place::ProjectPlace;
use super::{checked, valid_project_path};
use crate::board::ReviewVerdict;
use crate::github::{GhError, GithubTransport};
use crate::reader::conversation::{Author, Entry, Kind, Page, MAX_RESPONSE_BYTES};

/// Comments asked for per request.
pub const PAGE_SIZE: usize = 100;
/// The smaller page asked for once when [`PAGE_SIZE`] comments were too
/// large for one answer: GitLab takes about a million characters in one.
pub const SMALL_PAGE_SIZE: usize = 10;
/// System notes asked for beside them, GitLab's own page limit.
pub const MAX_EVENTS: usize = 100;

const MAX_CURSOR_BYTES: usize = 1024;

/// Where one of the two lists stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Spot {
    /// Nothing of it shown yet.
    Newest,
    Before(String),
    /// Read to its beginning: not asked for again.
    Done,
}

impl Spot {
    fn read(text: &str) -> Option<Self> {
        match text {
            "*" => Some(Spot::Newest),
            "-" => Some(Spot::Done),
            cursor => valid_cursor(cursor).then(|| Spot::Before(cursor.to_owned())),
        }
    }

    fn write(&self) -> &str {
        match self {
            Spot::Newest => "*",
            Spot::Done => "-",
            Spot::Before(cursor) => cursor,
        }
    }
}

fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= MAX_CURSOR_BYTES
        && cursor.bytes().all(|b| b.is_ascii_graphic() && b != b':')
}

/// Both lists' places as the one cursor the front end keeps.
fn cursor(comments: &Spot, events: &Spot) -> Option<String> {
    (*comments != Spot::Done || *events != Spot::Done)
        .then(|| format!("{}:{}", comments.write(), events.write()))
}

fn places(before: Option<&str>) -> Option<(Spot, Spot)> {
    match before {
        None => Some((Spot::Newest, Spot::Newest)),
        Some(cursor) => {
            let (comments, events) = cursor.split_once(':')?;
            Some((Spot::read(comments)?, Spot::read(events)?))
        }
    }
}

/// The request for one page. The cursors are variables; the rest is ours.
fn query(comments: &Spot, events: &Spot, size: usize) -> String {
    let list = |name: &str, from: &Spot, last: usize, filter: &str, fields: &str| {
        let before = match from {
            Spot::Done => return (String::new(), String::new()),
            Spot::Newest => "",
            Spot::Before(_) => ", before: $",
        };
        let (var, arg) = if before.is_empty() {
            (String::new(), String::new())
        } else {
            (format!(", ${name}: String!"), format!("{before}{name}"))
        };
        (
            var,
            format!(
                " {name}: notes(last: {last}{arg}, filter: {filter}) {{ pageInfo {{ hasPreviousPage }} edges {{ cursor node {{ id createdAt author {{ username bot }} {fields} }} }} }}"
            ),
        )
    };
    let (comments_var, comments) = list(
        "comments",
        comments,
        size,
        "ONLY_COMMENTS",
        "url body lastEditedBy { username } position { filePath }",
    );
    let (events_var, events) = list(
        "events",
        events,
        MAX_EVENTS,
        "ONLY_ACTIVITY",
        "url systemNoteMetadata { action }",
    );
    format!(
        "query GitlabConversation($fullPath: ID!, $iid: String!{comments_var}{events_var}) {{ project(fullPath: $fullPath) {{ id fullPath mergeRequest(iid: $iid) {{ webUrl approvedBy(first: 100) {{ nodes {{ username }} }}{comments}{events} }} }} }}"
    )
}

/// Read one page: the newest (`before` = `None`) or the one before a
/// cursor of [`Page::earlier`].
pub fn fetch(
    transport: &dyn GithubTransport,
    repo: &str,
    number: u64,
    before: Option<&str>,
) -> Result<Page, GhError> {
    if !valid_project_path(repo) {
        return Err(GhError::Parse(format!("not a project: {repo}")));
    }
    let (comments, events) =
        places(before).ok_or_else(|| GhError::Parse("conversation: not a cursor".into()))?;
    let iid = number.to_string();
    let mut vars = vec![("fullPath", repo), ("iid", iid.as_str())];
    for (name, from) in [("comments", &comments), ("events", &events)] {
        if let Spot::Before(cursor) = from {
            vars.push((name, cursor));
        }
    }
    for size in [PAGE_SIZE, SMALL_PAGE_SIZE] {
        let query = query(&comments, &events, size);
        if let Some(answer) = transport.graphql_bounded(&query, &vars, MAX_RESPONSE_BYTES)? {
            return page(&checked(answer)?, comments, events);
        }
    }
    Err(GhError::Parse(
        "conversation: the answer was too large".into(),
    ))
}

/// One note with its place in its list.
struct Note<'a> {
    cursor: Option<&'a str>,
    at: &'a str,
    node: &'a Value,
}

/// One list as answered, oldest first.
struct List<'a> {
    notes: Vec<Note<'a>>,
    /// Whether older ones exist; `None` when the answer did not say.
    more: Option<bool>,
}

impl<'a> List<'a> {
    fn read(request: &'a Value, name: &str, from: &Spot) -> Result<Self, GhError> {
        if *from == Spot::Done {
            return Ok(List {
                notes: Vec::new(),
                more: Some(false),
            });
        }
        let list = request.get(name);
        let edges = list
            .and_then(|list| list.get("edges"))
            .and_then(Value::as_array)
            .ok_or_else(|| GhError::Parse(format!("conversation: no {name} in the response")))?;
        let notes = edges
            .iter()
            .filter_map(|edge| {
                let node = edge.get("node").filter(|node| node.is_object())?;
                Some(Note {
                    cursor: edge
                        .get("cursor")
                        .and_then(Value::as_str)
                        .filter(|cursor| valid_cursor(cursor)),
                    at: node.get("createdAt").and_then(Value::as_str)?,
                    node,
                })
            })
            .collect();
        Ok(List {
            notes,
            more: list
                .and_then(|list| list.pointer("/pageInfo/hasPreviousPage"))
                .and_then(Value::as_bool),
        })
    }

    /// The time before which this list has notes it did not give.
    fn known_since(&self) -> Option<&'a str> {
        let oldest = self.notes.first()?;
        (self.more != Some(false)).then_some(oldest.at)
    }

    /// Only the notes from `since` on, and where the next page goes on;
    /// `None` when the answer did not say.
    fn cut(&mut self, since: Option<&str>, from: Spot) -> Option<Spot> {
        let all = self.notes.len();
        // GitLab writes every time in one form, UTC to the second.
        self.notes
            .retain(|note| since.is_none_or(|since| note.at >= since));
        if self.notes.is_empty() && all > 0 {
            return Some(from);
        }
        if self.notes.len() == all && self.more == Some(false) {
            return Some(Spot::Done);
        }
        if self.notes.len() == all && self.more.is_none() {
            return None;
        }
        let cursor = self.notes.first()?.cursor?;
        Some(Spot::Before(cursor.to_owned()))
    }
}

fn page(answer: &Value, from_comments: Spot, from_events: Spot) -> Result<Page, GhError> {
    let project = answer.pointer("/data/project");
    let request = project
        .and_then(|project| project.get("mergeRequest"))
        .filter(|request| request.is_object())
        .ok_or_else(|| GhError::Parse("conversation: no merge request in the response".into()))?;
    let mut comments = List::read(request, "comments", &from_comments)?;
    let mut events = List::read(request, "events", &from_events)?;
    let since = comments.known_since().max(events.known_since());
    let next = (
        comments.cut(since, from_comments),
        events.cut(since, from_events),
    );
    let unknown_earlier = next.0.is_none() || next.1.is_none();
    let earlier = match next {
        (Some(comments), Some(events)) => cursor(&comments, &events),
        _ => None,
    };

    let place = project.and_then(|project| {
        let id = project.get("id")?.as_str()?;
        ProjectPlace::new(
            id.strip_prefix("gid://gitlab/Project/")?.parse().ok()?,
            project.get("fullPath")?.as_str()?,
            request.get("webUrl")?.as_str()?,
        )
    });
    let approving: Vec<&str> = request
        .pointer("/approvedBy/nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|user| user.get("username")?.as_str())
        .collect();
    let mut entries: Vec<(&str, Entry)> = Vec::new();
    entries.extend(
        comments
            .notes
            .iter()
            .filter_map(|note| Some((note.at, comment(note, place.as_ref())?))),
    );
    entries.extend(
        events
            .notes
            .iter()
            .filter_map(|note| Some((note.at, decision(note, &approving)?))),
    );
    // Stable: a comment sent with a decision, in one second, stands first.
    entries.sort_by_key(|(at, _)| *at);
    Ok(Page {
        entries: entries.into_iter().map(|(_, entry)| entry).collect(),
        earlier,
        unknown_earlier,
    })
}

fn text(node: &Value, field: &str) -> Option<String> {
    node.get(field).and_then(Value::as_str).map(str::to_owned)
}

fn author(node: &Value) -> Author {
    match node.get("author").filter(|author| author.is_object()) {
        Some(author) => Author {
            login: text(author, "username"),
            bot: author.get("bot").and_then(Value::as_bool) == Some(true),
            deleted: false,
        },
        None => Author {
            login: None,
            bot: false,
            deleted: true,
        },
    }
}

fn comment(note: &Note, place: Option<&ProjectPlace>) -> Option<Entry> {
    let node = note.node;
    if node.get("position").is_some_and(Value::is_object) {
        return None;
    }
    Some(Entry::read(
        text(node, "id")?,
        author(node),
        Some(note.at.to_owned()),
        // `lastEditedAt` moves when a thread is resolved; who edited is
        // set by an edit alone.
        node.get("lastEditedBy").is_some_and(Value::is_object),
        node.get("body").and_then(Value::as_str).unwrap_or(""),
        text(node, "url").unwrap_or_default(),
        Kind::Comment { hidden: None },
        place.map(|place| place as &dyn crate::reader::comment::Place),
    ))
}

/// An approval or a request for changes. An approval that no longer counts
/// (taken back, or reset by a push) is dismissed, as GitHub shows its own:
/// GitLab's note of it stays as written.
fn decision(note: &Note, approving: &[&str]) -> Option<Entry> {
    let node = note.node;
    let author = author(node);
    let state = match node.pointer("/systemNoteMetadata/action")?.as_str()? {
        "approved" => {
            let counts = author
                .login
                .as_deref()
                .is_some_and(|login| approving.contains(&login));
            if counts {
                ReviewVerdict::Approved
            } else {
                ReviewVerdict::Dismissed
            }
        }
        "requested_changes" => ReviewVerdict::ChangesRequested,
        _ => return None,
    };
    Some(Entry::read(
        text(node, "id")?,
        author,
        Some(note.at.to_owned()),
        false,
        "",
        text(node, "url").unwrap_or_default(),
        Kind::Review {
            state,
            first_inline: None,
        },
        None,
    ))
}

#[cfg(test)]
mod tests;
