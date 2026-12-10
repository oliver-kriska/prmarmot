//! GitLab project discovery against hand-written responses: membership
//! projects by full path, bounded like GitHub's discovery.
use std::sync::{Arc, Mutex};

use prmarmot_core::github::{GhError, GithubTransport};
use prmarmot_core::gitlab::GitlabProvider;
use prmarmot_core::provider::Provider;
use serde_json::{json, Value};

type Calls = Arc<Mutex<Vec<(String, Option<String>)>>>;

struct Mock<F>(F, Calls);
impl<F> GithubTransport for Mock<F>
where
    F: Fn(Option<&str>) -> Result<Value, GhError> + Send + Sync,
{
    fn graphql(&self, q: &str, vars: &[(&str, &str)]) -> Result<Value, GhError> {
        let after = vars.iter().find(|(k, _)| *k == "after").map(|(_, v)| *v);
        assert!(
            vars.iter().all(|(k, _)| *k == "after"),
            "only the cursor is a variable"
        );
        self.1
            .lock()
            .unwrap()
            .push((q.to_owned(), after.map(str::to_owned)));
        (self.0)(after)
    }
}

fn provider(
    f: impl Fn(Option<&str>) -> Result<Value, GhError> + Send + Sync + 'static,
) -> (GitlabProvider, Calls) {
    let calls = Calls::default();
    (GitlabProvider::new(Arc::new(Mock(f, calls.clone()))), calls)
}

fn page(paths: &[Value], next: Option<&str>) -> Value {
    json!({"data":{
        "currentUser":{"username":"robin"},
        "projects":{
            "pageInfo":{"hasNextPage":next.is_some(),"endCursor":next},
            "nodes":paths.iter().map(|p| if p.is_null() { Value::Null } else { json!({"fullPath":p}) }).collect::<Vec<_>>()
        }
    }})
}

#[test]
fn lists_member_projects_by_full_path_across_pages() {
    let (p, calls) = provider(|after| {
        Ok(match after {
            None => page(
                &[
                    json!("forge/tools/widget"),
                    json!("robin/notes"),
                    Value::Null,
                ],
                Some("c1"),
            ),
            Some("c1") => page(
                &[json!("Robin/Notes"), json!("forge/platform/api/gateway")],
                None,
            ),
            other => panic!("unexpected cursor {other:?}"),
        })
    });
    let found = p.discover_repos().unwrap();
    assert_eq!(
        found.repos,
        [
            "forge/tools/widget",
            "robin/notes",
            "forge/platform/api/gateway"
        ]
    );
    assert!(!found.truncated);
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, None);
    assert_eq!(calls[1].1.as_deref(), Some("c1"));
    // A read: a query, membership only, a fixed page size and order.
    for (q, _) in calls.iter() {
        assert!(q.trim_start().starts_with("query GitlabProjects"));
        assert!(!q.contains("mutation"));
        assert!(q.contains("membership: true") && q.contains("first: 100"));
    }
}

#[test]
fn stops_at_a_thousand_projects_and_ten_requests() {
    let (p, calls) = provider(|after| {
        let n: usize = after.map_or(0, |a| a.parse().unwrap());
        let paths: Vec<Value> = (0..100)
            .map(|i| json!(format!("group/sub/project-{}", n * 100 + i)))
            .collect();
        Ok(page(&paths, Some(&(n + 1).to_string())))
    });
    let found = p.discover_repos().unwrap();
    assert_eq!(found.repos.len(), 1_000);
    assert!(found.truncated);
    assert_eq!(calls.lock().unwrap().len(), 10);
}

/// Exactly 1,000 projects and no next page is the whole list, not "limit
/// reached". The cap can only fall before a page's last node when GitLab
/// sends more nodes than the 100 asked for (ten full pages are needed to
/// reach 1,000, so the 1,000th is otherwise the last node of the tenth);
/// the nodes past it were not listed, so that list is truncated even with
/// no next page.
#[test]
fn exactly_a_thousand_is_whole_and_nodes_past_the_cap_are_truncation() {
    let pages = |last_page_len: usize| {
        provider(move |after| {
            let n: usize = after.map_or(0, |a| a.parse().unwrap());
            let len = if n == 9 { last_page_len } else { 100 };
            let paths: Vec<Value> = (0..len)
                .map(|i| json!(format!("group/sub/project-{}", n * 100 + i)))
                .collect();
            let next = (n < 9).then(|| (n + 1).to_string());
            Ok(page(&paths, next.as_deref()))
        })
    };
    let (p, calls) = pages(100);
    let found = p.discover_repos().unwrap();
    assert_eq!(found.repos.len(), 1_000);
    assert!(!found.truncated, "exactly 1,000 and nothing after");
    assert_eq!(calls.lock().unwrap().len(), 10);

    let (p, calls) = pages(101);
    let found = p.discover_repos().unwrap();
    assert_eq!(found.repos.len(), 1_000);
    assert_eq!(found.repos.last().unwrap(), "group/sub/project-999");
    assert!(found.truncated, "a node past the cap on the last page");
    assert_eq!(calls.lock().unwrap().len(), 10);
}

#[test]
fn a_cursor_that_does_not_move_ends_discovery_as_truncated() {
    let (p, calls) = provider(|_| Ok(page(&[json!("robin/notes")], Some("same"))));
    let found = p.discover_repos().unwrap();
    assert_eq!(found.repos, ["robin/notes"]);
    assert!(found.truncated);
    assert_eq!(calls.lock().unwrap().len(), 2);
}

#[test]
fn signed_out_refused_and_malformed_pages_fail_instead_of_listing_part() {
    let (p, _) = provider(|_| {
        Ok(
            json!({"data":{"currentUser":null,"projects":{"pageInfo":{"hasNextPage":false},"nodes":[]}}}),
        )
    });
    assert_eq!(
        p.discover_repos().unwrap_err(),
        GhError::GitlabNotAuthenticated
    );
    let (p, _) = provider(|after| {
        Ok(match after {
            None => page(&[json!("robin/notes")], Some("c1")),
            _ => json!({"data":null,"errors":[{"message":"Timeout on validation of query"}]}),
        })
    });
    assert!(p.discover_repos().is_err());
    let (p, _) = provider(|_| Ok(page(&[json!("../escape")], None)));
    assert!(p.discover_repos().is_err());
    let (p, _) =
        provider(|_| Ok(json!({"data":{"currentUser":{"username":"robin"},"projects":null}})));
    assert!(p.discover_repos().is_err());
}
