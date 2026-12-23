use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::*;
use crate::reader::comment::Block;

type Answer = Result<Option<Value>, GhError>;

/// Answers in order, and what was asked.
struct Script {
    answers: Mutex<VecDeque<Answer>>,
    asked: Mutex<Vec<(String, Vec<String>)>>,
}

impl Script {
    fn new(answers: Vec<Answer>) -> Self {
        Script {
            answers: Mutex::new(answers.into()),
            asked: Mutex::new(Vec::new()),
        }
    }

    fn asked(&self) -> Vec<(String, Vec<String>)> {
        self.asked.lock().unwrap().clone()
    }
}

impl GithubTransport for Script {
    fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<Value, GhError> {
        panic!("the conversation's request is bounded")
    }

    fn graphql_bounded(&self, query: &str, vars: &[(&str, &str)], max_bytes: usize) -> Answer {
        assert_eq!(max_bytes, MAX_RESPONSE_BYTES);
        self.asked.lock().unwrap().push((
            query.to_owned(),
            vars.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        ));
        self.answers.lock().unwrap().pop_front().expect("scripted")
    }
}

/// Minute `n` of one morning.
fn at(n: u32) -> String {
    format!("2026-12-11T{:02}:{:02}:00Z", 8 + n / 60, n % 60)
}

fn note(n: u32, login: &str, body: &str) -> Value {
    json!({
        "id": format!("gid://gitlab/Note/{n}"),
        "createdAt": at(n),
        "author": {"username": login, "bot": false},
        "url": format!("https://gitlab.example/demo/atlas/-/merge_requests/7#note_{n}"),
        "body": body,
        "lastEditedBy": null,
        "position": null,
    })
}

fn event(n: u32, login: &str, action: &str) -> Value {
    json!({
        "id": format!("gid://gitlab/Note/{n}"),
        "createdAt": at(n),
        "author": {"username": login, "bot": false},
        "url": format!("https://gitlab.example/demo/atlas/-/merge_requests/7#note_{n}"),
        "systemNoteMetadata": {"action": action},
    })
}

fn list(notes: Vec<Value>, more: bool) -> Value {
    let edges: Vec<Value> = notes
        .into_iter()
        .map(|node| {
            let cursor = node["id"].as_str().unwrap().rsplit('/').next().unwrap();
            json!({"cursor": format!("c{cursor}"), "node": node})
        })
        .collect();
    json!({"pageInfo": {"hasPreviousPage": more}, "edges": edges})
}

fn answer(comments: Option<Value>, events: Option<Value>, approving: &[&str]) -> Answer {
    let mut request = json!({
        "webUrl": "https://gitlab.example/demo/atlas/-/merge_requests/7",
        "approvedBy": {"nodes": approving.iter().map(|u| json!({"username": u})).collect::<Vec<_>>()},
    });
    for (name, list) in [("comments", comments), ("events", events)] {
        if let Some(list) = list {
            request[name] = list;
        }
    }
    Ok(Some(json!({"data": {"project": {
        "id": "gid://gitlab/Project/42", "fullPath": "demo/atlas", "mergeRequest": request,
    }}})))
}

fn read(answers: Vec<Answer>, before: Option<&str>) -> (Page, Vec<(String, Vec<String>)>) {
    let script = Script::new(answers);
    let page = fetch(&script, "demo/atlas", 7, before).unwrap();
    (page, script.asked())
}

fn ids(page: &Page) -> Vec<u32> {
    page.entries
        .iter()
        .map(|e| e.id.rsplit('/').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn one_request_gives_comments_and_decisions_in_order_of_time() {
    let mut edited = note(5, "ivo", "Second look");
    edited["lastEditedBy"] = json!({"username": "ivo"});
    let mut bot = note(6, "scanner", "Clean");
    bot["author"]["bot"] = json!(true);
    let mut gone = note(7, "x", "From an old account");
    gone["author"] = Value::Null;
    let mut inline = note(8, "sol", "On a line");
    inline["position"] = json!({"filePath": "src/lib.rs"});
    let (page, asked) = read(
        vec![answer(
            Some(list(
                vec![note(1, "ivo", "Hello **there**"), edited, bot, gone, inline],
                false,
            )),
            Some(list(
                vec![
                    event(0, "ana", "commit"),
                    event(2, "sol", "requested_changes"),
                    event(3, "ana", "reviewed"),
                    event(5, "sol", "approved"),
                    event(9, "kai", "approved"),
                ],
                false,
            )),
            &["sol"],
        )],
        None,
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, ["fullPath=demo/atlas", "iid=7"]);
    assert!(asked[0]
        .0
        .contains("comments: notes(last: 100, filter: ONLY_COMMENTS)"));
    assert!(asked[0]
        .0
        .contains("events: notes(last: 100, filter: ONLY_ACTIVITY)"));
    // The comment of minute 5 before the decision of the same minute.
    assert_eq!(ids(&page), [1, 2, 5, 5, 6, 7, 9]);
    assert_eq!((page.earlier, page.unknown_earlier), (None, false));
    let e = &page.entries;
    let decisions: Vec<Option<String>> =
        e.iter().map(|e| e.decision().map(|d| d.words())).collect();
    assert_eq!(
        decisions,
        [
            None,
            Some("changes requested".into()),
            None,
            Some("approved".into()),
            None,
            None,
            // Not among those who approve now.
            Some("dismissed".into()),
        ]
    );
    assert!(e.iter().all(Entry::shown));
    assert_eq!(
        e.iter().map(|e| e.edited).collect::<Vec<_>>(),
        [false, false, true, false, false, false, false]
    );
    assert!(e[4].author.bot && e[4].fold(false).is_some());
    assert_eq!(e[5].author.name(), "Deleted user");
    assert_eq!(e[0].at.as_deref(), Some("2026-12-11T08:01:00Z"));
    assert_eq!(
        e[0].url,
        "https://gitlab.example/demo/atlas/-/merge_requests/7#note_1"
    );
}

/// 100 comments fit one request; the next 100 are one more, and a list read
/// to its beginning is not asked for again.
#[test]
fn each_hundred_earlier_comments_are_one_more_request() {
    let page_of = |range: std::ops::Range<u32>, more| {
        list(range.map(|n| note(n, "ivo", "x")).collect(), more)
    };
    let (first, _) = read(
        vec![answer(
            Some(page_of(100..200, true)),
            Some(list(vec![event(150, "sol", "approved")], false)),
            &["sol"],
        )],
        None,
    );
    assert_eq!(first.entries.len(), 101);
    assert_eq!(first.earlier.as_deref(), Some("c100:-"));
    let (second, asked) = read(
        vec![answer(Some(page_of(0..100, false)), None, &["sol"])],
        first.earlier.as_deref(),
    );
    assert_eq!(second.entries.len(), 100);
    assert_eq!((second.earlier, second.unknown_earlier), (None, false));
    assert!(asked[0].0.contains("$comments: String!"));
    assert!(asked[0]
        .0
        .contains("comments: notes(last: 100, before: $comments,"));
    assert!(!asked[0].0.contains("events"), "{}", asked[0].0);
    assert_eq!(
        asked[0].1,
        ["fullPath=demo/atlas", "iid=7", "comments=c100"]
    );
}

/// System notes that end before the comments do: the page ends where they
/// end, so an approval older than them is never missing without a word, and
/// nothing is skipped or shown twice.
#[test]
fn a_page_ends_where_either_list_was_not_read_further() {
    let comments = || [1, 4, 8].map(|n| note(n, "ivo", "x")).to_vec();
    let (first, _) = read(
        vec![answer(
            Some(list(comments(), false)),
            Some(list(
                vec![event(5, "ana", "commit"), event(9, "sol", "approved")],
                true,
            )),
            &["sol", "kai"],
        )],
        None,
    );
    assert_eq!(ids(&first), [8, 9]);
    assert_eq!(first.earlier.as_deref(), Some("c8:c5"));
    let (second, asked) = read(
        vec![answer(
            Some(list(comments()[..2].to_vec(), false)),
            Some(list(vec![event(3, "kai", "approved")], false)),
            &["sol", "kai"],
        )],
        first.earlier.as_deref(),
    );
    assert_eq!(asked[0].1[2..], ["comments=c8", "events=c5"]);
    assert_eq!(ids(&second), [1, 3, 4]);
    assert_eq!(second.earlier, None);

    // Every comment is older than the system notes read: they wait whole.
    let (none, _) = read(
        vec![answer(
            Some(list(comments(), false)),
            Some(list(vec![event(20, "ana", "commit")], true)),
            &[],
        )],
        None,
    );
    assert!(none.entries.is_empty());
    assert_eq!(none.earlier.as_deref(), Some("*:c20"));
    let (_, asked) = read(
        vec![answer(
            Some(list(comments(), false)),
            Some(list(vec![], false)),
            &[],
        )],
        Some("*:c20"),
    );
    assert_eq!(asked[0].1[2..], ["events=c20"]);
}

#[test]
fn an_answer_that_does_not_say_whether_there_is_more_says_so() {
    let mut quiet = list(vec![note(3, "ivo", "x")], false);
    quiet["pageInfo"] = Value::Null;
    let (page, _) = read(
        vec![answer(Some(quiet), Some(list(vec![], false)), &[])],
        None,
    );
    assert_eq!(ids(&page), [3]);
    assert_eq!((page.earlier, page.unknown_earlier), (None, true));
    let mut blind = list(vec![note(3, "ivo", "x")], true);
    blind["edges"][0]["cursor"] = json!("not a cursor");
    let (page, _) = read(
        vec![answer(Some(blind), Some(list(vec![], false)), &[])],
        None,
    );
    assert_eq!((page.earlier, page.unknown_earlier), (None, true));
}

#[test]
fn a_page_too_large_is_asked_once_more_smaller() {
    let (page, asked) = read(
        vec![
            Ok(None),
            answer(
                Some(list(vec![note(1, "ivo", "x")], false)),
                Some(list(vec![], false)),
                &[],
            ),
        ],
        None,
    );
    assert_eq!(page.entries.len(), 1);
    assert!(asked[1].0.contains("comments: notes(last: 10, "));
    let script = Script::new(vec![Ok(None), Ok(None)]);
    assert!(matches!(
        fetch(&script, "demo/atlas", 7, None),
        Err(GhError::Parse(_))
    ));
}

/// A refusal, a merge request out of reach and an answer without its lists
/// are errors, never an empty conversation; a bad project or cursor asks
/// nothing.
#[test]
fn what_cannot_be_read_is_an_error() {
    let gone = json!({"data": {"project": null}});
    let hidden = json!({"data": {"project": {"mergeRequest": null}}});
    let refused = json!({"errors": [{"message": "Timeout"}], "data": {"project": null}});
    let bare = json!({"data": {"project": {"mergeRequest": {"webUrl": "x"}}}});
    for body in [gone, hidden, refused, bare] {
        let script = Script::new(vec![Ok(Some(body.clone()))]);
        assert!(fetch(&script, "demo/atlas", 7, None).is_err(), "{body}");
    }
    let script = Script::new(vec![]);
    for (repo, before) in [
        ("atlas", None),
        ("demo/atlas", Some("")),
        ("demo/atlas", Some("abc")),
        ("demo/atlas", Some("a b:-")),
        ("demo/atlas", Some("a:b:c")),
    ] {
        assert!(
            fetch(&script, repo, 7, before).is_err(),
            "{repo} {before:?}"
        );
    }
    assert!(script.asked().is_empty());
}

/// A picture in a comment is placed as one in the description is.
#[test]
fn a_comments_own_upload_is_the_projects() {
    let secret = "0123456789abcdef0123456789abcdef";
    let body = format!("![shot](/uploads/{secret}/a.png)");
    let (page, _) = read(
        vec![answer(
            Some(list(vec![note(1, "ivo", &body)], false)),
            Some(list(vec![], false)),
            &[],
        )],
        None,
    );
    let drawn = format!("{:?}", page.entries[0].blocks() as &[Block]);
    assert!(
        drawn.contains(&format!(
            "https://gitlab.example/-/project/42/uploads/{secret}/a.png"
        )),
        "{drawn}"
    );
}

/// A hand-written refusal in the shape GitLab gives a query its schema does
/// not hold: HTTP 200, no data, one error per unknown name.
fn schema_refusal(messages: &[&str]) -> Answer {
    let errors: Vec<Value> = messages
        .iter()
        .map(|message| {
            json!({
                "message": message,
                "locations": [{"line": 1, "column": 120}],
                "path": ["query", "project", "mergeRequest", "comments", "filter"],
                "extensions": {"code": "argumentNotAccepted", "name": "comments",
                               "typeName": "Field", "argumentName": "filter"},
            })
        })
        .collect();
    Ok(Some(json!({ "errors": errors })))
}

#[test]
fn a_server_older_than_the_query_is_told_apart_from_a_failure() {
    use crate::provider::Provider;
    let gitlab = crate::gitlab::GitlabProvider::new(std::sync::Arc::new(Script::new(vec![])));
    let refused = |messages: &[&str]| {
        let script = Script::new(vec![schema_refusal(messages)]);
        let error = fetch(&script, "demo/atlas", 7, None).unwrap_err();
        // One request: a refusal is not asked again smaller.
        assert_eq!(script.asked().len(), 1);
        gitlab.too_old_for(&error)
    };
    // GitLab 16 has no `filter` on notes.
    assert!(refused(&[
        "Field 'comments' doesn't accept argument 'filter'",
        "Field 'events' doesn't accept argument 'filter'",
    ]));
    assert!(refused(&["Field 'bot' doesn't exist on type 'UserCore'"]));
    assert!(refused(&[
        "Argument 'filter' on Field 'events' has an invalid value (ONLY_ACTIVITY). \
         Expected type 'NotesFilterType'."
    ]));
    assert!(refused(&[
        "NotesFilterType isn't a defined input type (on $filter)"
    ]));
    // Anything else keeps the failure that Try again may mend.
    assert!(!refused(&["Request timed out"]));
    assert!(!refused(&[
        "Field 'comments' doesn't accept argument 'filter'",
        "Internal server error",
    ]));
    assert!(!refused(&[]));
    for other in [
        GhError::Http {
            status: 404,
            message: "Not Found".into(),
        },
        GhError::Network("offline".into()),
    ] {
        assert!(!gitlab.too_old_for(&other));
    }
    // GitHub's requests are written against its own schema.
    let github = crate::github::provider::GithubProvider::for_cli("github.com");
    let unknown = GhError::GraphqlErrors(vec!["Field 'x' doesn't exist on type 'Y'".into()]);
    assert!(!github.too_old_for(&unknown));
}
