//! A GitLab merge request's conversation: its comments with who approved it
//! and who asked for changes, in the cards GitHub's has, and the link that
//! names GitLab.

use std::sync::{Arc, Mutex};

use super::*;
use prmarmot_core::gitlab::GitlabProvider;
use serde_json::{json, Value};

/// Two pages of notes, by the cursors asked for.
#[derive(Default)]
struct Notes {
    asked: Mutex<Vec<Vec<String>>>,
}

fn note(id: u64, at: &str, login: &str, extra: Value) -> Value {
    let mut node = json!({
        "id": format!("gid://gitlab/Note/{id}"),
        "createdAt": at,
        "author": {"username": login, "bot": login == "atlas-build"},
        "url": format!("https://gitlab.example/demo-labs/atlas/-/merge_requests/284#note_{id}"),
    });
    for (name, value) in extra.as_object().expect("an object") {
        node[name] = value.clone();
    }
    json!({"cursor": format!("c{id}"), "node": node})
}

fn comment(id: u64, at: &str, login: &str, body: &str) -> Value {
    note(
        id,
        at,
        login,
        json!({"body": body, "lastEditedBy": null, "position": null}),
    )
}

fn event(id: u64, at: &str, login: &str, action: &str) -> Value {
    note(
        id,
        at,
        login,
        json!({"systemNoteMetadata": {"action": action}}),
    )
}

impl GithubTransport for Notes {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
        Err(GhError::Network("offline".into()))
    }

    fn graphql_bounded(
        &self,
        query: &str,
        vars: &[(&str, &str)],
        _: usize,
    ) -> Result<Option<Value>, GhError> {
        assert!(query.contains("GitlabConversation"), "{query}");
        self.asked.lock().unwrap().push(
            vars.iter()
                .skip(2)
                .map(|(name, value)| format!("{name}={value}"))
                .collect(),
        );
        let request = if vars.len() == 2 {
            json!({
                "comments": {"pageInfo": {"hasPreviousPage": true}, "edges": [
                    comment(11, "2026-12-10T09:12:00Z", "ivo-lane", "Does the saved map still open in airplane mode?"),
                    comment(12, "2026-12-10T09:14:00Z", "atlas-build", "Offline fixture passed on iOS 18 and Android 15."),
                    comment(14, "2026-12-10T09:26:00Z", "mira-vale", "Yes. I tested a cold launch with the network disabled."),
                ]},
                "events": {"pageInfo": {"hasPreviousPage": false}, "edges": [
                    event(13, "2026-12-10T09:20:00Z", "sol-reed", "requested_changes"),
                    event(15, "2026-12-10T10:02:00Z", "mira-vale", "commit"),
                    event(16, "2026-12-10T10:30:00Z", "sol-reed", "approved"),
                    event(17, "2026-12-10T10:41:00Z", "ivo-lane", "approved"),
                ]},
            })
        } else {
            json!({"comments": {"pageInfo": {"hasPreviousPage": false}, "edges": [
                comment(10, "2026-12-09T16:02:00Z", "mira-vale", "Opened for the restore bug in MAP-42."),
            ]}})
        };
        let mut request = request;
        request["webUrl"] = json!("https://gitlab.example/demo-labs/atlas/-/merge_requests/284");
        request["approvedBy"] = json!({"nodes": [{"username": "sol-reed"}]});
        Ok(Some(json!({"data": {"project": {
            "id": "gid://gitlab/Project/42",
            "fullPath": "demo-labs/atlas",
            "mergeRequest": request,
        }}})))
    }

    fn rest_text(
        &self,
        _: &str,
        _: &[(&str, &str)],
        _: &str,
        _: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        let request = json!({
            "iid": 284,
            "project_id": 42,
            "web_url": "https://gitlab.example/demo-labs/atlas/-/merge_requests/284",
            "references": {"full": "demo-labs/atlas!284"},
            "description": "Restores the trail cache after a restart.",
        });
        Ok((TextBody::Complete(request.to_string()), Vec::new()))
    }
}

impl Board {
    /// The demo board as a GitLab configuration has it: read through
    /// `provider`, and in GitLab's own words, so the overview's header says
    /// "demo-labs/atlas!284" and its fold "MR facts".
    fn read_through_gitlab(&mut self, provider: GitlabProvider) {
        let (state, root) = (self.state.clone(), self.root.clone());
        self.cx
            .update(|cx| state.update(cx, |state, _| state.transport = Arc::new(provider)));
        self.cx
            .update_window(self.any, |_, window, cx| {
                root.update(cx, |app, cx| {
                    app.shots_boot_as(prmarmot_local::config::ProviderKind::Gitlab, window, cx)
                })
            })
            .expect("a GitLab board");
    }
}

#[test]
fn a_gitlab_conversation_shows_comments_and_approvals_as_cards() {
    let notes = Arc::new(Notes::default());
    let mut board = open(Setup {
        theme: "light",
        width: 1120.,
        height: 820.,
        ..Setup::default()
    });
    board.read_through_gitlab(GitlabProvider::new(notes.clone()));
    board.open_overview_of(284);
    let cards = [
        "card: Dec 10, 09:12 · ivo-lane | Does the saved map still open in airplane mode?",
        "folded: atlas-build · bot · Offline fixture passed on iOS 18 and Android 15.",
        "card: Dec 10, 09:20 · sol-reed · changes requested | ",
        "card: Dec 10, 09:26 · mira-vale | Yes. I tested a cold launch with the network disabled.",
        "card: Dec 10, 10:30 · sol-reed · approved | ",
        // Taken back: not among those who approve now.
        "card: Dec 10, 10:41 · ivo-lane · dismissed | ",
        "footer: Open conversation on GitLab",
    ];
    assert_eq!(board.conversation_settled(), with_earlier(&cards));
    assert_eq!(*notes.asked.lock().unwrap(), [Vec::<String>::new()]);
    board.shoot("overview-conversation-gitlab");
    assert!(board.tab_to("load-earlier", 14).is_ok());
    board.press("space");
    let first = "card: Dec 9, 16:02 · mira-vale | Opened for the restore bug in MAP-42.";
    let all: Vec<String> = std::iter::once(first)
        .chain(cards)
        .map(str::to_owned)
        .collect();
    let start = std::time::Instant::now();
    let mut lines = board.conversation_settled();
    while lines != all && start.elapsed() < Duration::from_secs(10) {
        board.rest(Duration::from_millis(20));
        lines = board.conversation_settled();
    }
    assert_eq!(lines, all);
    assert_eq!(notes.asked.lock().unwrap()[1..], [["comments=c11"]]);
    board.finish();
}

/// A GitLab server older than the conversation's query (before 17.0): its
/// GraphQL refuses the query's `filter` on notes, as GitLab refuses what
/// its schema does not hold, with HTTP 200 and no data. Every query asked
/// is counted.
#[derive(Default)]
struct OldServer {
    asked: Mutex<usize>,
}

impl GithubTransport for OldServer {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
        Err(GhError::Network("offline".into()))
    }

    fn graphql_bounded(
        &self,
        query: &str,
        _: &[(&str, &str)],
        _: usize,
    ) -> Result<Option<Value>, GhError> {
        assert!(query.contains("GitlabConversation"), "{query}");
        *self.asked.lock().unwrap() += 1;
        let refusal = |alias: &str| {
            json!({
                "message": format!("Field '{alias}' doesn't accept argument 'filter'"),
                "locations": [{"line": 1, "column": 120}],
                "path": ["query", "project", "mergeRequest", alias, "filter"],
                "extensions": {"code": "argumentNotAccepted", "name": alias,
                               "typeName": "Field", "argumentName": "filter"},
            })
        };
        Ok(Some(
            json!({"errors": [refusal("comments"), refusal("events")]}),
        ))
    }

    fn rest_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
        max_bytes: usize,
    ) -> Result<(TextBody, Headers), GhError> {
        Notes::default().rest_text(path, query, accept, max_bytes)
    }
}

#[test]
fn a_gitlab_server_too_old_for_the_conversation_says_so_without_try_again() {
    let server = Arc::new(OldServer::default());
    let mut board = open(Setup {
        theme: "light",
        width: 1120.,
        height: 820.,
        ..Setup::default()
    });
    board.read_through_gitlab(GitlabProvider::new(server.clone()));
    board.open_overview_of(284);
    assert_eq!(
        board.conversation_settled(),
        [
            "This GitLab server is too old to show the conversation here.",
            "footer: Open conversation on GitLab",
        ]
    );
    // Asking again cannot help, so nothing offers it.
    assert!(board.probe("conversation-retry").is_none());
    assert!(board.probe("overview-conversation").is_some());
    board.shoot("overview-conversation-gitlab-too-old");
    assert_eq!(
        *server.asked.lock().unwrap(),
        1,
        "one request, never repeated"
    );
    board.finish();
}
