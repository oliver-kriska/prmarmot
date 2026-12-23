use std::cell::RefCell;

use serde_json::{json, Value};

use super::*;
use crate::reader::description::{self, BURST, INTERVAL_MS};

fn key(updated: &str) -> Key {
    Key {
        account: "github.com/octo".into(),
        host: "github.com".into(),
        repo: "demo-labs/atlas".into(),
        number: 284,
        updated_at: Some(updated.into()),
    }
}

fn comment(id: &str, login: &str, body: &str) -> Value {
    json!({
        "__typename": "IssueComment",
        "id": id,
        "author": { "__typename": "User", "login": login },
        "createdAt": "2026-12-11T09:12:00Z",
        "lastEditedAt": null,
        "body": body,
        "isMinimized": false,
        "minimizedReason": null,
        "url": format!("https://github.com/demo-labs/atlas/pull/284#{id}"),
    })
}

fn review(id: &str, state: &str, body: &str, inline: Option<&str>) -> Value {
    json!({
        "__typename": "PullRequestReview",
        "id": id,
        "author": { "__typename": "User", "login": "sol" },
        "state": state,
        "submittedAt": "2026-12-11T09:40:00Z",
        "lastEditedAt": null,
        "body": body,
        "url": "https://github.com/demo-labs/atlas/pull/284#review",
        "comments": { "nodes": inline.map(|id| vec![json!({ "id": id })]).unwrap_or_default() },
    })
}

fn answer(nodes: Vec<Value>, previous: Option<bool>, cursor: Option<&str>) -> Value {
    let mut info = serde_json::Map::new();
    if let Some(previous) = previous {
        info.insert("hasPreviousPage".into(), json!(previous));
    }
    info.insert("startCursor".into(), json!(cursor));
    json!({ "data": { "repository": { "pullRequest": { "timelineItems": {
        "pageInfo": Value::Object(info),
        "nodes": nodes,
    } } } } })
}

fn page(ids: &[&str], earlier: Option<&str>) -> Page {
    let nodes = ids.iter().map(|id| comment(id, "ivo", id)).collect();
    parse_answer(&answer(nodes, Some(earlier.is_some()), earlier)).unwrap()
}

fn ids(conversation: &Conversation) -> Vec<&str> {
    conversation.entries.iter().map(|e| e.id.as_str()).collect()
}

fn ready(loads: &Loads, key: &Key) -> (Arc<Conversation>, Earlier) {
    match loads.shown_for_at(key, &Pause::default(), 0) {
        Shown::Ready {
            conversation,
            earlier,
        } => (conversation, earlier),
        other => panic!("not ready: {other:?}"),
    }
}

fn first(node: Value) -> Entry {
    parse_answer(&answer(vec![node], Some(false), None))
        .unwrap()
        .entries
        .remove(0)
}

/// C.1: the newest page asks for the last 30 comments and reviews with no
/// cursor; the earlier page adds `before`; no total count is ever asked.
#[test]
fn the_query_reads_the_newest_page_and_the_one_before_a_cursor() {
    let newest = query(284, false, PAGE_SIZE);
    assert!(newest.contains("pullRequest(number:284)"));
    assert!(
        newest.contains("timelineItems(last:30, itemTypes:[ISSUE_COMMENT, PULL_REQUEST_REVIEW])")
    );
    assert!(!newest.contains("$before"));
    let earlier = query(284, true, PAGE_SIZE);
    assert!(earlier.contains("$before:String!"));
    assert!(earlier.contains("last:30, before:$before"));
    for q in [&newest, &earlier] {
        assert!(!q.contains("totalCount"), "{q}");
        assert!(q.contains("comments(first:1){ nodes{ id } }"));
        assert!(q.contains("hasPreviousPage startCursor"));
    }
}

/// C.1: one request a page; an answer too large at 30 is asked once at 10.
#[test]
fn a_page_too_large_is_asked_once_smaller() {
    let calls = RefCell::new(Vec::new());
    let graphql = |q: &str, vars: &[(&str, &str)]| {
        calls.borrow_mut().push((
            q.to_owned(),
            vars.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>(),
        ));
        Ok(if q.contains("last:30") {
            None
        } else {
            Some(answer(vec![comment("c1", "ivo", "hi")], Some(false), None))
        })
    };
    let got = fetch(&graphql, "demo-labs/atlas", 284, Some("CUR")).unwrap();
    assert_eq!(ids(&Conversation::from_newest(got)), ["c1"]);
    let calls = calls.into_inner();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].0.contains("last:10, before:$before"));
    assert_eq!(calls[1].1, ["owner=demo-labs", "name=atlas", "before=CUR"]);

    let never = |_: &str, _: &[(&str, &str)]| Ok(None);
    assert!(fetch(&never, "demo-labs/atlas", 284, None).is_err());
    let unused = |_: &str, _: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
        panic!("no request for a bad repository")
    };
    assert!(fetch(&unused, "not a repo", 284, None).is_err());
}

/// C.2, C.3: what is read from each node.
#[test]
fn comments_and_reviews_are_read_with_their_author_fold_and_decision() {
    let mut bot = comment("b", "atlas-build", "\n\nOffline fixture passed\nmore");
    bot["author"]["__typename"] = json!("Bot");
    let mut hidden = comment("h", "ivo", "old note");
    hidden["isMinimized"] = json!(true);
    hidden["minimizedReason"] = json!("OUTDATED");
    let mut edited = comment("e", "mira", "Yes.");
    edited["lastEditedAt"] = json!("2026-12-11T09:30:00Z");
    let nodes = vec![
        comment(
            "c",
            "ivo",
            "Does the saved map still open in airplane mode?",
        ),
        bot,
        hidden,
        edited,
        review(
            "r1",
            "CHANGES_REQUESTED",
            "Please cover an interrupted download too.",
            Some("RC_1"),
        ),
        review("r2", "COMMENTED", "  ", Some("RC_2")),
        review("r3", "APPROVED", "", None),
        review("r4", "PENDING", "draft", None),
        json!({ "__typename": "HeadRefForcePushedEvent", "id": "x" }),
    ];
    let page = parse_answer(&answer(nodes, Some(false), None)).unwrap();
    let got: Vec<&Entry> = page.entries.iter().collect();
    assert_eq!(got.len(), 8, "an unknown typename is skipped");

    assert_eq!(got[0].fold(false), None, "a person's reply never folds");
    assert_eq!(
        got[0].fold(true),
        Some(Fold::Bot),
        "a configured agent folds"
    );
    assert!(got[1].author.bot);
    assert_eq!(got[1].fold(false), Some(Fold::Bot));
    assert_eq!(got[1].first_line(), "Offline fixture passed");
    assert_eq!(got[2].fold(false), Some(Fold::Hidden("OUTDATED".into())));
    assert_eq!(
        Fold::Hidden("OUTDATED".into()).words(),
        "hidden as outdated"
    );
    assert_eq!(
        Fold::Hidden("off_topic".into()).words(),
        "hidden as off-topic"
    );
    assert!(got[3].edited && !got[0].edited);

    assert_eq!(got[4].decision(), Some(Decision::RequestedChanges));
    assert_eq!(got[4].decision().unwrap().words(), "changes requested");
    assert_eq!(got[4].fold(true), None, "a review's decision never folds");
    assert_eq!(
        got[4].kind,
        Kind::Review {
            state: ReviewVerdict::ChangesRequested,
            first_inline: Some("RC_1".into())
        }
    );
    assert_eq!(got[4].at.as_deref(), Some("2026-12-11T09:40:00Z"));
    assert!(got[4].shown());
    assert!(!got[5].shown(), "an empty commented review is left out");
    assert!(
        got[6].shown(),
        "an empty approval is a decision worth showing"
    );
    assert!(!got[7].shown(), "a pending review is left out");
    assert_eq!(
        Decision::Dismissed.spoken("Sol Reed"),
        "Sol Reed. Review status: dismissed."
    );
}

/// Design 1840: a null author is GitHub's deleted account; an author
/// without a login is only unavailable; "ghost" is never shown.
#[test]
fn a_deleted_author_and_an_unavailable_one_are_named_apart() {
    let mut deleted = comment("d", "x", "hi");
    deleted["author"] = Value::Null;
    let mut nameless = comment("n", "x", "hi");
    nameless["author"] = json!({ "__typename": "User" });
    assert_eq!(first(deleted).author.name(), "Deleted user");
    assert_eq!(first(nameless).author.name(), "Author unavailable");
    assert_eq!(first(comment("i", "ivo", "hi")).author.name(), "ivo");
}

#[test]
fn a_folded_line_is_the_first_line_that_says_something_cut_short() {
    let long = "word ".repeat(60);
    let entry = first(comment("l", "ivo", &format!("<br>\n\n{long}")));
    let line = entry.first_line();
    assert_eq!(line.chars().count(), FIRST_LINE_CHARS + 1);
    assert!(line.ends_with('…') && line.starts_with("word word"));
}

#[test]
fn a_body_is_kept_to_its_bound() {
    let big = "é".repeat(MAX_ENTRY_BYTES);
    let entry = first(comment("big", "ivo", &big));
    assert!(entry.truncated && entry.body.len() <= MAX_ENTRY_BYTES);
    assert!(!first(comment("s", "ivo", "short")).truncated);
}

/// Design 1840: the sentence in Load earlier's place, by condition.
#[test]
fn the_history_notice_says_only_what_is_known() {
    let complete = Conversation::from_newest(page(&["a"], None));
    assert_eq!(complete.notice(), None);
    let more = Conversation::from_newest(page(&["a"], Some("C")));
    assert_eq!(more.notice(), None, "Load earlier can still ask");

    let mut capped = Conversation::default();
    for n in (0..MAX_PAGES).rev() {
        capped.prepend(page(&[&format!("p{n}")], Some("C")));
    }
    assert!(capped.capped && capped.earlier.is_none());
    // Longer pages reach the bound on entries first.
    let ids: Vec<String> = (0..100).map(|n| format!("n{n}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut long = Conversation::default();
    for _ in 0..2 {
        long.prepend(page(&ids, Some("C")));
        assert!(!long.capped && long.earlier.is_some());
    }
    long.prepend(page(&ids, Some("C")));
    assert!(long.capped && long.earlier.is_none());
    assert_eq!(long.entries.len(), MAX_ENTRIES);
    assert_eq!(capped.notice(), Some("Earlier entries aren’t shown here."));

    let unsaid = parse_answer(&answer(vec![comment("a", "ivo", "a")], None, None)).unwrap();
    assert_eq!(
        Conversation::from_newest(unsaid).notice(),
        Some("Conversation history may be incomplete.")
    );
    let no_cursor =
        parse_answer(&answer(vec![comment("a", "ivo", "a")], Some(true), None)).unwrap();
    assert_eq!(
        Conversation::from_newest(no_cursor).notice(),
        Some("Conversation history may be incomplete.")
    );
}

#[test]
fn the_kept_bytes_stop_load_earlier() {
    let body = "x".repeat(MAX_ENTRY_BYTES);
    let big = |n: usize| {
        let nodes = (0..10)
            .map(|i| comment(&format!("{n}-{i}"), "ivo", &body))
            .collect();
        parse_answer(&answer(nodes, Some(true), Some("C"))).unwrap()
    };
    let mut conversation = Conversation::from_newest(big(0));
    let mut pages = 1;
    while conversation.earlier.is_some() {
        conversation.prepend(big(pages));
        pages += 1;
    }
    assert!(
        pages < MAX_PAGES,
        "the byte bound came first ({pages} pages)"
    );
    assert!(conversation.capped);
    assert!(conversation.held >= MAX_HELD_BYTES);
    assert!(conversation.held < MAX_HELD_BYTES + 10 * (2 * MAX_ENTRY_BYTES + 200));
}

/// C.1, C.6: open reads the newest page once; Load earlier reads the one
/// before and prepends it; one request at a time.
#[test]
fn open_then_load_earlier_prepends_one_page_per_click() {
    let now = 0;
    let pause = Pause::default();
    let k = key("v1");
    let mut loads = Loads::default();
    assert_eq!(loads.shown_for_at(&k, &pause, now), Shown::Idle);
    assert_eq!(
        loads.open(Some(k.clone()), &pause, now),
        Step::Fetch {
            key: k.clone(),
            before: None
        }
    );
    assert_eq!(loads.shown_for_at(&k, &pause, now), Shown::Loading);
    assert_eq!(loads.open(Some(k.clone()), &pause, now), Step::Nothing);
    loads.arrived(&k, None, Ok(page(&["c3", "c4"], Some("C2"))));
    let (conversation, earlier) = ready(&loads, &k);
    assert_eq!(
        (ids(&conversation), earlier),
        (vec!["c3", "c4"], Earlier::Offered)
    );
    assert_eq!(
        loads.open(Some(k.clone()), &pause, now),
        Step::Nothing,
        "kept"
    );

    assert_eq!(
        loads.earlier(&pause, now),
        Step::Fetch {
            key: k.clone(),
            before: Some("C2".into())
        }
    );
    assert_eq!(ready(&loads, &k).1, Earlier::Loading);
    assert_eq!(loads.earlier(&pause, now), Step::Nothing, "one at a time");
    loads.arrived(&k, Some("C2".into()), Ok(page(&["c1", "c2"], None)));
    let (conversation, earlier) = ready(&loads, &k);
    assert_eq!(ids(&conversation), ["c1", "c2", "c3", "c4"]);
    assert_eq!(earlier, Earlier::None);
    assert_eq!(loads.earlier(&pause, now), Step::Nothing, "nothing before");
}

/// C.6: a failed newest page is shown and asked again only on Try again;
/// a failed earlier page keeps what was read.
#[test]
fn a_failure_keeps_what_was_read_and_waits_for_try_again() {
    let pause = Pause::default();
    let k = key("v1");
    let mut loads = Loads::default();
    loads.open(Some(k.clone()), &pause, 0);
    loads.arrived(&k, None, Err(Failure::Refused));
    assert_eq!(
        loads.shown_for_at(&k, &pause, 0),
        Shown::Failed {
            why: Failure::Refused
        }
    );
    loads.open(None, &pause, 0);
    assert_eq!(
        loads.open(Some(k.clone()), &pause, 0),
        Step::Nothing,
        "not by itself"
    );
    assert_eq!(
        loads.retry(&pause, 0),
        Step::Fetch {
            key: k.clone(),
            before: None
        }
    );
    loads.arrived(&k, None, Ok(page(&["c3"], Some("C2"))));
    loads.earlier(&pause, 0);
    loads.arrived(&k, Some("C2".into()), Err(Failure::GaveUp));
    let (conversation, earlier) = ready(&loads, &k);
    assert_eq!(
        (ids(&conversation), earlier),
        (vec!["c3"], Earlier::Failed(Failure::GaveUp))
    );
    assert_eq!(
        loads.retry(&pause, 0),
        Step::Fetch {
            key: k.clone(),
            before: Some("C2".into())
        }
    );
}

/// The description's pause holds conversation requests too, and the wait
/// resumes only the request it held.
#[test]
fn a_rate_limit_pause_holds_the_request_until_it_ends() {
    let mut pause = Pause::default();
    pause.hit(0, 60_000);
    let k = key("v1");
    let mut loads = Loads::default();
    let Step::Wait {
        generation,
        after_ms,
    } = loads.open(Some(k.clone()), &pause, 0)
    else {
        panic!("not held")
    };
    assert_eq!(after_ms, 60_000);
    assert_eq!(
        loads.shown_for_at(&k, &pause, 1_000),
        Shown::Paused { left_ms: 59_000 }
    );
    assert_eq!(loads.due(generation + 1, &pause, 60_000), Step::Nothing);
    assert_eq!(
        loads.due(generation, &pause, 60_000),
        Step::Fetch {
            key: k.clone(),
            before: None
        }
    );
    loads.arrived(&k, None, Err(Failure::RateLimited));
    pause.hit(60_000, 60_000);
    assert_eq!(
        loads.shown_for_at(&k, &pause, 61_000),
        Shown::Paused { left_ms: 59_000 }
    );
}

#[test]
fn an_earlier_page_for_a_version_no_longer_kept_is_dropped() {
    let pause = Pause::default();
    let (v1, v2) = (key("v1"), key("v2"));
    let mut loads = Loads::default();
    loads.open(Some(v1.clone()), &pause, 0);
    loads.arrived(&v1, None, Ok(page(&["c3"], Some("C2"))));
    loads.arrived(&v2, Some("C2".into()), Ok(page(&["c1"], None)));
    assert!(loads.find(&v2).is_none());
    assert_eq!(ids(&ready(&loads, &v1).0), ["c3"]);
}

#[test]
fn at_most_four_conversations_are_kept() {
    let pause = Pause::default();
    let mut loads = Loads::default();
    let keys: Vec<Key> = (0..MAX_CONVERSATIONS as u64 + 1)
        .map(|n| Key {
            number: n,
            ..key("v1")
        })
        .collect();
    for k in &keys {
        loads.open(Some(k.clone()), &pause, 0);
        loads.arrived(k, None, Ok(page(&["c"], None)));
    }
    assert_eq!(loads.kept.len(), MAX_CONVERSATIONS);
    assert!(loads.find(&keys[0]).is_none(), "the oldest went first");
}

/// Change e: a newer version keeps the earlier pages read and replaces the
/// tail from its newest page's oldest entry on.
#[test]
fn a_newer_version_joins_the_pages_already_read() {
    let pause = Pause::default();
    let (v1, v2) = (key("v1"), key("v2"));
    let mut loads = Loads::default();
    loads.open(Some(v1.clone()), &pause, 0);
    loads.arrived(&v1, None, Ok(page(&["c3", "c4"], Some("C2"))));
    loads.earlier(&pause, 0);
    loads.arrived(&v1, Some("C2".into()), Ok(page(&["c1", "c2"], Some("C0"))));

    loads.open(Some(v2.clone()), &pause, 0);
    let (old, _) = ready(&loads, &v2);
    assert_eq!(ids(&old), ["c1", "c2", "c3", "c4"], "kept while read again");
    loads.arrived(&v2, None, Ok(page(&["c4", "c5"], Some("C3"))));
    let (joined, earlier) = ready(&loads, &v2);
    assert_eq!(ids(&joined), ["c1", "c2", "c3", "c4", "c5"]);
    assert_eq!(joined.earlier.as_deref(), Some("C0"));
    assert_eq!((joined.restarted, earlier), (0, Earlier::Offered));
    assert!(loads.find(&v1).is_none(), "one version per pull request");
}

/// Change e: when the newer page cannot be joined, it replaces the old one
/// and says so to the front end through `restarted`.
#[test]
fn a_newer_version_that_cannot_be_joined_restarts() {
    let pause = Pause::default();
    let (v1, v2) = (key("v1"), key("v2"));
    let mut loads = Loads::default();
    loads.open(Some(v1.clone()), &pause, 0);
    loads.arrived(&v1, None, Ok(page(&["c3", "c4"], Some("C2"))));
    loads.open(Some(v2.clone()), &pause, 0);
    loads.arrived(&v2, None, Ok(page(&["c40", "c41"], Some("C39"))));
    let (fresh, _) = ready(&loads, &v2);
    assert_eq!(ids(&fresh), ["c40", "c41"]);
    assert_eq!(
        (fresh.restarted, fresh.earlier.as_deref()),
        (1, Some("C39"))
    );
}

/// Answer 3: the re-read after a refresh is background work: only for the
/// conversation on screen, once per version, inside the description's
/// budget, never waiting.
#[test]
fn a_refresh_reads_the_open_conversation_again_inside_the_budget() {
    let pause = Pause::default();
    let (v1, v2) = (key("v1"), key("v2"));
    let other = Key {
        number: 9,
        ..key("v2")
    };
    let mut budget = description::Loads::default();
    let mut loads = Loads::default();
    assert_eq!(
        loads.reread(v2.clone(), &pause, &mut budget, 0),
        Step::Nothing,
        "nothing open"
    );
    loads.open(Some(v1.clone()), &pause, 0);
    loads.arrived(&v1, None, Ok(page(&["c1"], None)));
    assert_eq!(
        loads.reread(other, &pause, &mut budget, 0),
        Step::Nothing,
        "not on screen"
    );

    let now = 10 * INTERVAL_MS;
    for _ in 0..BURST {
        assert!(budget.take_budget(now));
    }
    assert_eq!(
        loads.reread(v2.clone(), &pause, &mut budget, now),
        Step::Nothing,
        "no room"
    );
    let later = now + BURST * INTERVAL_MS;
    assert_eq!(
        loads.reread(v2.clone(), &pause, &mut budget, later),
        Step::Fetch {
            key: v2.clone(),
            before: None
        }
    );
    assert_eq!(
        loads.reread(v2.clone(), &pause, &mut budget, later),
        Step::Nothing,
        "once"
    );
    loads.arrived(&v2, None, Ok(page(&["c1", "c2"], None)));
    assert_eq!(
        loads.reread(v2.clone(), &pause, &mut budget, later * 2),
        Step::Nothing,
        "read"
    );
    assert_eq!(ids(&ready(&loads, &v2).0), ["c1", "c2"]);

    // A conversation still kept, but no longer the one on screen.
    let nine = Key {
        number: 9,
        ..key("v1")
    };
    loads.open(Some(nine.clone()), &pause, later * 2);
    loads.arrived(&nine, None, Ok(page(&["n1"], None)));
    assert_eq!(
        loads.reread(key("v3"), &pause, &mut budget, later * 3),
        Step::Nothing,
        "#284 is kept but not on screen"
    );
    loads.open(Some(v2.clone()), &pause, later * 3);

    let mut paused = Pause::default();
    paused.hit(later * 2, 60_000);
    assert_eq!(
        loads.reread(key("v3"), &paused, &mut budget, later * 2),
        Step::Nothing,
        "a pause holds it"
    );
}

/// Change c: whether a provider serves the conversation is in its
/// capabilities table, never a host check; the board's JSON is unchanged.
#[test]
fn github_and_gitlab_serve_the_conversation_and_the_board_json_is_unchanged() {
    use crate::provider::Capabilities;
    let serves = [
        Capabilities::GITHUB,
        Capabilities::GITLAB,
        Capabilities::PUSHIN,
    ]
    .map(|capabilities| capabilities.conversation);
    assert_eq!(serves, [true, true, false]);
    let json = serde_json::to_value(Capabilities::GITHUB).unwrap();
    assert!(json.get("conversation").is_none(), "{json}");
    assert!(json.get("outdated_threads").is_some());
}

/// A conversation opened while another page is out is asked for once that
/// answer is in; a failed one waits for Try again.
#[test]
fn a_conversation_opened_while_another_is_read_is_asked_for_next() {
    let pause = description::Pause::default();
    let mut loads = Loads::default();
    let a = key("2026-12-11T09:00:00Z");
    let b = Key {
        number: 9,
        ..key("2026-12-11T09:00:00Z")
    };
    assert_eq!(
        loads.open(Some(a.clone()), &pause, 0),
        Step::Fetch {
            key: a.clone(),
            before: None
        }
    );
    assert_eq!(loads.open(Some(b.clone()), &pause, 10), Step::Nothing);
    assert_eq!(loads.resume(&pause, 20), Step::Nothing, "a is still out");
    loads.arrived(&a, None, Ok(page(&["IC_1"], None)));
    assert_eq!(
        loads.resume(&pause, 30),
        Step::Fetch {
            key: b.clone(),
            before: None
        }
    );
    loads.arrived(&b, None, Err(Failure::GaveUp));
    assert_eq!(loads.resume(&pause, 40), Step::Nothing);
    assert_eq!(
        loads.shown_for_at(&b, &pause, 40),
        Shown::Failed {
            why: Failure::GaveUp
        }
    );
}

/// A review's decision carries the board's reviewer tones.
#[test]
fn a_decision_has_the_board_reviewer_tone() {
    use crate::cells::Tone;
    let tones = [
        Decision::Approved,
        Decision::RequestedChanges,
        Decision::Commented,
        Decision::Dismissed,
    ]
    .map(Decision::tone);
    assert_eq!(
        tones,
        [Tone::Success, Tone::Danger, Tone::Muted, Tone::Muted]
    );
}

/// Load earlier is offered while the conversation on screen has a page
/// before it, and not once the last one is in (where the keyboard goes
/// then is the front end's).
#[test]
fn load_earlier_is_offered_while_a_page_before_is_left() {
    let pause = description::Pause::default();
    let mut loads = Loads::default();
    let a = key("2026-12-11T09:00:00Z");
    assert!(!loads.earlier_offered(), "nothing on screen");
    loads.open(Some(a.clone()), &pause, 0);
    assert!(!loads.earlier_offered(), "nothing read yet");
    loads.arrived(&a, None, Ok(page(&["IC_3"], Some("c-2"))));
    assert!(loads.earlier_offered());
    loads.earlier(&pause, 10);
    loads.arrived(&a, Some("c-2".into()), Ok(page(&["IC_2"], Some("c-1"))));
    assert!(loads.earlier_offered(), "one more before");
    loads.earlier(&pause, 20);
    loads.arrived(&a, Some("c-1".into()), Ok(page(&["IC_1"], None)));
    assert!(!loads.earlier_offered(), "the last page is in");
    loads.open(None, &pause, 30);
    assert!(!loads.earlier_offered(), "nothing on screen");
}

/// A comment GitHub hid says who and why only: none of its words are in
/// the folded line until it is opened. A bot's post keeps its first words,
/// unless GitHub hid it too, when the hidden rule wins. No reason from
/// GitHub reads "hidden on GitHub".
#[test]
fn a_hidden_comment_folds_to_who_and_why_only() {
    let body = "Purchase discounted chronometers immediately";
    let hidden = |login: &str, typename: &str, reason: Value| {
        let mut node = comment("h", login, body);
        node["author"]["__typename"] = json!(typename);
        node["isMinimized"] = json!(true);
        node["minimizedReason"] = reason;
        first(node)
    };
    let says_none_of_the_body = |line: &str| {
        for word in body.split_whitespace() {
            assert!(!line.contains(word), "{line:?} says {word:?}");
        }
    };

    let spam = hidden("ivo", "User", json!("SPAM"));
    let line = spam.folded_line(&spam.fold(false).expect("folds"));
    assert_eq!(line, "ivo · hidden as spam");
    says_none_of_the_body(&line);

    let no_reason = hidden("ivo", "User", Value::Null);
    let line = no_reason.folded_line(&no_reason.fold(false).expect("folds"));
    assert_eq!(line, format!("ivo · {}", copy::HIDDEN_ON_GITHUB));
    says_none_of_the_body(&line);

    // A bot GitHub also hid: the hidden rule wins.
    let bot_hidden = hidden("atlas-build", "Bot", json!("OUTDATED"));
    let fold = bot_hidden.fold(false).expect("folds");
    assert_eq!(fold, Fold::Hidden("OUTDATED".into()));
    let line = bot_hidden.folded_line(&fold);
    assert_eq!(line, "atlas-build · hidden as outdated");
    says_none_of_the_body(&line);

    // An agent's post GitHub hid: the same.
    let agent_hidden = hidden("mira-agent", "User", json!("off_topic"));
    let line = agent_hidden.folded_line(&agent_hidden.fold(true).expect("folds"));
    assert_eq!(line, "mira-agent · hidden as off-topic");

    // A bot's post nobody hid keeps its first words.
    let mut node = comment(
        "b",
        "atlas-build",
        "Offline fixture passed.\n\nDetails below.",
    );
    node["author"]["__typename"] = json!("Bot");
    let bot = first(node);
    let line = bot.folded_line(&bot.fold(false).expect("folds"));
    assert_eq!(line, "atlas-build · bot · Offline fixture passed.");
}
