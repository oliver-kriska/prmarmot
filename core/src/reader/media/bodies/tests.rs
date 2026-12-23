use super::*;
use crate::github::GhError;
use crate::reader::media::{Decision, SignedKey};
use std::cell::RefCell;

const NOW: u64 = 1_765_368_000;
const NOT_FOUND: Fetched = Fetched::Failed {
    status: Some(404),
    retry: false,
};

fn uuid(n: usize) -> String {
    format!("{n:08}-1111-4a2b-8c3d-4e5f6a7b8c9d")
}

fn upload(n: usize) -> String {
    format!("https://github.com/user-attachments/assets/{}", uuid(n))
}

/// The upload `n` as a rendered body names it, good until `expires_at`.
fn signed(n: usize, expires_at: u64) -> SignedMedia {
    SignedMedia {
        key: SignedKey::Attachment(uuid(n)),
        url: signed_url(n, expires_at),
        kind: crate::reader::media::MediaKind::Image,
        access: crate::reader::media::access(&signed_url(n, expires_at)),
    }
}

fn signed_url(n: usize, exp: u64) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut claims = String::new();
    for chunk in format!(r#"{{"exp":{exp},"nbf":{}}}"#, exp - 300)
        .as_bytes()
        .chunks(3)
    {
        let bits = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (k, b)| n | u32::from(*b) << (16 - 8 * k));
        for k in 0..=chunk.len() {
            claims.push(char::from(ALPHABET[(bits >> (18 - 6 * k) & 63) as usize]));
        }
    }
    format!(
        "https://private-user-images.githubusercontent.com/1/2-{}.png?jwt=made.{claims}.up",
        uuid(n)
    )
}

fn drawn(entry: Option<&str>, media: Vec<SignedMedia>) -> Drawn {
    Drawn {
        entry: entry.map(str::to_owned),
        media,
    }
}

fn loads(rendering: Rendering) -> String {
    match rendering {
        Rendering::Decided(Decision::Load { url, .. }) => url,
        other => panic!("not a load: {other:?}"),
    }
}

fn comments(ids: &[&str]) -> Ask {
    Ask::Comments(ids.iter().map(|id| id.to_string()).collect())
}

/// Three comments, one upload each, and one in the description.
fn page() -> Bodies {
    let mut bodies = Bodies::default();
    bodies.holds(None, &upload(1));
    for n in [2, 3, 4] {
        bodies.holds(Some(&format!("IC_{n}")), &upload(n));
    }
    bodies
}

#[test]
fn the_request_names_entries_and_nothing_else() {
    let query = comments_query(&["IC_kwDO-1=".into(), "PRR_2".into()]).expect("a query");
    assert!(
        query.contains(r#"nodes(ids:["IC_kwDO-1=","PRR_2"])"#),
        "{query}"
    );
    assert!(query.contains("... on IssueComment{ id bodyHTML }"));
    assert!(query.contains("... on PullRequestReview{ id bodyHTML }"));
    assert!(query.contains("rateLimit"));
    assert!(!query.contains("mutation"));
    // Nothing that is not a plain id gets into the text.
    let odd = [
        String::new(),
        "a\"]){x}".to_owned(),
        "a b".to_owned(),
        "x".repeat(MAX_NODE_ID + 1),
    ];
    assert_eq!(comments_query(&odd), None);
    let many: Vec<String> = (0..40).map(|n| format!("IC_{n}")).collect();
    let query = comments_query(&many).expect("a query");
    assert_eq!(query.matches("IC_").count(), MAX_COMMENT_IDS);
}

#[test]
fn an_answer_is_read_by_entry_and_an_error_keeps_nothing() {
    let html = format!("<p><img src=\"{}\"></p>", signed_url(2, NOW + 300));
    let answer = serde_json::json!({"data": {"nodes": [
        {"__typename": "IssueComment", "id": "IC_2", "bodyHTML": html},
        null,
        {"__typename": "PullRequestReview", "id": "PRR_3", "bodyHTML": "<p>No picture.</p>"},
    ]}});
    let asked = RefCell::new(Vec::new());
    let graphql = |query: &str, vars: &[(&str, &str)]| -> Result<Option<Value>, GhError> {
        asked.borrow_mut().push((query.to_owned(), vars.len()));
        Ok(Some(answer.clone()))
    };
    let ask = comments(&["IC_2", "IC_9", "PRR_3"]);
    assert_eq!(
        fetch(&graphql, "demo-labs/atlas", 284, &ask),
        Ok(vec![
            drawn(Some("IC_2"), vec![signed(2, NOW + 300)]),
            drawn(Some("PRR_3"), Vec::new()),
        ])
    );
    assert_eq!(asked.borrow().len(), 1);
    // The description's own request is unchanged.
    let _ = fetch(&graphql, "demo-labs/atlas", 284, &Ask::Description);
    assert_eq!(asked.borrow()[1].0, rendered::query(284));

    let too_large = |_: &str, _: &[(&str, &str)]| Ok(None);
    let refused = |_: &str, _: &[(&str, &str)]| Err(GhError::Parse("anything".into()));
    let no_data = |_: &str, _: &[(&str, &str)]| Ok(Some(serde_json::json!({"data": null})));
    for graphql in [
        &too_large as Graphql,
        &refused as Graphql,
        &no_data as Graphql,
    ] {
        assert_eq!(fetch(graphql, "demo-labs/atlas", 284, &ask), Err(Unread));
    }
}

/// Nothing is asked before a refusal; then one request takes every comment
/// that holds an upload, the refused one first, and not the description.
#[test]
fn one_refused_upload_reads_the_comments_together() {
    let mut bodies = page();
    for n in 1..=4 {
        assert_eq!(loads(bodies.decide(&upload(n), NOW)), upload(n));
    }
    assert_eq!(bodies.ended(&upload(3), false, &NOT_FOUND), After::Again);
    assert_eq!(bodies.decide(&upload(3), NOW), Rendering::Ask);
    // The others are not refused: still their own addresses.
    assert_eq!(loads(bodies.decide(&upload(1), NOW)), upload(1));
    assert_eq!(loads(bodies.decide(&upload(2), NOW)), upload(2));

    let ask = bodies.asking(&upload(3), NOW).expect("asked");
    assert_eq!(ask, comments(&["IC_3", "IC_2", "IC_4"]));
    assert_eq!(bodies.asking(&upload(3), NOW), None, "one at a time");
    for n in 2..=4 {
        assert_eq!(bodies.decide(&upload(n), NOW), Rendering::Wait);
    }
    assert_eq!(loads(bodies.decide(&upload(1), NOW)), upload(1));

    bodies.answered(
        &ask,
        Ok(vec![
            drawn(Some("IC_2"), vec![signed(2, NOW + 300)]),
            drawn(Some("IC_3"), vec![signed(3, NOW + 300)]),
        ]),
    );
    assert_eq!(
        loads(bodies.decide(&upload(3), NOW)),
        signed(3, NOW + 300).url
    );
    assert_eq!(
        loads(bodies.decide(&upload(2), NOW)),
        signed(2, NOW + 300).url
    );
    // Left out of the answer: its own address, and words once refused.
    assert_eq!(loads(bodies.decide(&upload(4), NOW)), upload(4));
    assert_eq!(bodies.ended(&upload(4), false, &NOT_FOUND), After::Again);
    assert_eq!(bodies.decide(&upload(4), NOW), Rendering::Ended(NOT_FOUND));
}

#[test]
fn an_address_about_to_expire_is_read_again_with_the_others_due() {
    let mut bodies = page();
    bodies.ended(&upload(2), false, &NOT_FOUND);
    let ask = bodies.asking(&upload(2), NOW).expect("asked");
    bodies.answered(
        &ask,
        Ok(vec![
            drawn(Some("IC_2"), vec![signed(2, NOW + 300)]),
            drawn(Some("IC_3"), vec![signed(3, NOW + 300)]),
            drawn(Some("IC_4"), Vec::new()),
        ]),
    );
    let later = NOW + 290;
    assert_eq!(bodies.decide(&upload(2), later), Rendering::Ask);
    // The one that draws no upload has nothing to renew.
    assert_eq!(
        bodies.asking(&upload(2), later),
        Some(comments(&["IC_2", "IC_3"]))
    );
}

#[test]
fn a_failed_read_ends_in_words_until_try_again() {
    let mut bodies = page();
    bodies.ended(&upload(2), false, &NOT_FOUND);
    let ask = bodies.asking(&upload(2), NOW).expect("asked");
    bodies.answered(&ask, Err(Unread));
    let failed = Rendering::Ended(Fetched::Failed {
        status: None,
        retry: true,
    });
    assert_eq!(bodies.decide(&upload(2), NOW), failed);
    assert!(bodies.failed(&upload(2)));
    assert!(!bodies.failed(&upload(1)), "the description was not asked");
    // One not refused loads by its own address; refused, it ends too,
    // without a request.
    assert_eq!(loads(bodies.decide(&upload(3), NOW)), upload(3));
    bodies.ended(&upload(3), false, &NOT_FOUND);
    assert_eq!(bodies.decide(&upload(3), NOW), failed);
    assert!(bodies.read_together(&upload(2), &upload(3)));
    assert!(!bodies.read_together(&upload(2), &upload(1)));
    bodies.try_again(&upload(2));
    assert_eq!(bodies.decide(&upload(3), NOW), Rendering::Ask);
}

#[test]
fn a_request_dropped_with_the_page_is_due_again() {
    let mut bodies = page();
    bodies.ended(&upload(1), false, &NOT_FOUND);
    bodies.ended(&upload(2), false, &NOT_FOUND);
    assert_eq!(bodies.asking(&upload(1), NOW), Some(Ask::Description));
    assert!(bodies.asking(&upload(2), NOW).is_some());
    bodies.interrupted();
    assert_eq!(bodies.decide(&upload(1), NOW), Rendering::Ask);
    assert_eq!(bodies.decide(&upload(2), NOW), Rendering::Ask);
}

/// The bounds: ids a request, requests a visit, entries remembered. The
/// refused upload's own entry is in the request however many wait.
#[test]
fn requests_and_entries_are_bounded() {
    let mut bodies = Bodies::default();
    for n in 0..MAX_COMMENT_BODIES + 5 {
        bodies.holds(Some(&format!("IC_{n}")), &upload(n));
    }
    assert_eq!(bodies.comments.len(), MAX_COMMENT_BODIES);
    let last = MAX_COMMENT_BODIES + 4;
    bodies.ended(&upload(last), false, &NOT_FOUND);
    let Some(Ask::Comments(ids)) = bodies.asking(&upload(last), NOW) else {
        panic!("asked");
    };
    assert_eq!(ids.len(), MAX_COMMENT_IDS);
    assert_eq!(ids[0], format!("IC_{last}"));

    let mut bodies = Bodies::default();
    let mut sent = 0;
    for n in 0..20 {
        bodies.holds(Some(&format!("IC_{n}")), &upload(n));
        bodies.ended(&upload(n), false, &NOT_FOUND);
        if let Some(ask) = bodies.asking(&upload(n), NOW) {
            sent += 1;
            bodies.answered(&ask, Ok(Vec::new()));
        }
    }
    assert_eq!(sent, MAX_COMMENT_ASKS);
    assert_eq!(
        bodies.decide(&upload(19), NOW),
        Rendering::Ended(Fetched::Failed {
            status: None,
            retry: false,
        })
    );
}

/// The same upload in the description and in a comment is read with the
/// body that was drawn first.
#[test]
fn an_upload_in_two_bodies_belongs_to_the_first() {
    let mut bodies = Bodies::default();
    bodies.holds(None, &upload(1));
    bodies.holds(Some("IC_1"), &upload(1));
    bodies.holds(Some("IC_1"), &upload(2));
    bodies.holds(None, &upload(2));
    bodies.ended(&upload(1), false, &NOT_FOUND);
    bodies.ended(&upload(2), false, &NOT_FOUND);
    assert_eq!(bodies.asking(&upload(1), NOW), Some(Ask::Description));
    assert_eq!(bodies.asking(&upload(2), NOW), Some(comments(&["IC_1"])));
}
