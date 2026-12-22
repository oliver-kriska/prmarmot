//! The views read from All open against the views' own refreshes, both
//! answered from one hand-written repository.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde_json::{json, Value};

use super::super::*;
use crate::github::query::MAX_TURN_IDS;
use crate::search::{FilterChip, Qualifier};

const REPO: &str = "acme/widgets";
const ALL_OPEN: &str = "repo:acme/widgets is:pr is:open sort:updated-desc";

/// One repository's open PRs, answered the way GitHub's searches would:
/// All open in pages of `page` (newest update first, as the fixtures are
/// listed), My PRs and the review queue from the same nodes.
struct Repository {
    nodes: Vec<Value>,
    /// What `review-requested:me` matches: named or through a team.
    requested: Vec<String>,
    /// Unresolved threads by PR id, for the turns request.
    threads: HashMap<String, Vec<Value>>,
    page: usize,
    /// All open's count, when GitHub's differs from the nodes it pages.
    count: Option<u64>,
    /// The All open page (from 0) that GitHub refuses.
    refuse_page: Option<usize>,
    refuse_turns: bool,
    requests: Mutex<Vec<String>>,
    turns_asked: Mutex<Vec<Vec<String>>>,
}

impl Repository {
    fn new(nodes: Vec<Value>, requested: &[&str]) -> Self {
        Self {
            nodes,
            requested: requested.iter().map(|id| (*id).to_owned()).collect(),
            threads: HashMap::new(),
            page: 3,
            count: None,
            refuse_page: None,
            refuse_turns: false,
            requests: Mutex::new(Vec::new()),
            turns_asked: Mutex::new(Vec::new()),
        }
    }

    fn id(node: &Value) -> &str {
        node["id"].as_str().unwrap()
    }

    fn own(node: &Value) -> bool {
        node["author"]["login"] == "me"
    }

    fn answered(&self, nodes: Vec<&Value>) -> Vec<Value> {
        nodes.into_iter().cloned().collect()
    }

    fn all_open(&self, variables: &HashMap<&str, &str>) -> Result<Value, GhError> {
        let index = variables
            .get("after")
            .map_or(0, |cursor| cursor[1..].parse::<usize>().unwrap());
        if self.refuse_page == Some(index) {
            return Err(GhError::Http {
                status: 502,
                message: "gh: HTTP 502".into(),
            });
        }
        let start = index * self.page;
        let end = (start + self.page).min(self.nodes.len());
        let next = (end < self.nodes.len()).then(|| format!("a{}", index + 1));
        let mut data = json!({
            "scopeRepository": {"nameWithOwner": REPO},
            "search": {
                "issueCount": self.count.unwrap_or(self.nodes.len() as u64),
                "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                "nodes": self.answered(self.nodes[start..end].iter().collect())
            },
            "rateLimit": null
        });
        if let Some(requested) = variables.get("requested") {
            assert_eq!(
                *requested, "repo:acme/widgets is:pr is:open review-requested:me -author:me",
                "All open asks the review queue's own requested search"
            );
            data["requested"] = json!({"nodes": self.requested.iter()
                .map(|id| json!({"id": id})).collect::<Vec<_>>()});
        }
        Ok(json!({ "data": data }))
    }

    fn authored(&self) -> Value {
        let own: Vec<&Value> = self.nodes.iter().filter(|node| Self::own(node)).collect();
        json!({"data": {
            "scopeRepository": {"nameWithOwner": REPO},
            "search": {
                "issueCount": own.len(),
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": self.answered(own)
            },
            "rateLimit": null
        }})
    }

    fn review(&self) -> Value {
        let asked: HashSet<&str> = self.requested.iter().map(String::as_str).collect();
        let requested: Vec<&Value> = self
            .nodes
            .iter()
            .filter(|node| !Self::own(node) && asked.contains(Self::id(node)))
            .collect();
        let available: Vec<&Value> = self
            .nodes
            .iter()
            .filter(|node| !Self::own(node) && !asked.contains(Self::id(node)))
            .collect();
        json!({"data": {
            "scopeRepository": {"nameWithOwner": REPO},
            "requested": {"pageInfo": {"hasNextPage": false, "endCursor": null},
                          "nodes": self.answered(requested)},
            "available": {"pageInfo": {"hasNextPage": false, "endCursor": null},
                          "nodes": self.answered(available)},
            "rateLimit": null
        }})
    }
}

impl GithubTransport for Repository {
    fn graphql(&self, query: &str, variables: &[(&str, &str)]) -> Result<Value, GhError> {
        let variables: HashMap<&str, &str> = variables.iter().copied().collect();
        let asked = match (variables.get("q"), variables.get("available")) {
            (Some(&ALL_OPEN), _) => "all open",
            (Some(&"repo:acme/widgets is:pr is:open author:me"), _) => "my prs",
            (None, Some(_)) => "review",
            other => panic!("unexpected search {other:?} in {query}"),
        };
        self.requests.lock().unwrap().push(asked.to_owned());
        match asked {
            "all open" => self.all_open(&variables),
            "my prs" => Ok(self.authored()),
            _ => Ok(self.review()),
        }
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        if !query.contains("turns: nodes(ids:") {
            assert!(ids.is_empty());
            return self.graphql(query, variables);
        }
        self.requests.lock().unwrap().push("turns".to_owned());
        self.turns_asked.lock().unwrap().push(ids.to_vec());
        if self.refuse_turns {
            return Err(GhError::Http {
                status: 502,
                message: "gh: HTTP 502".into(),
            });
        }
        let turns: Vec<Value> = ids
            .iter()
            .map(|id| {
                json!({"id": id, "reviewThreads": {"nodes":
                    self.threads.get(id).cloned().unwrap_or_default()}})
            })
            .collect();
        Ok(json!({"data": {"turns": turns, "rateLimit": null}}))
    }
}

fn cfg() -> BoardConfig {
    BoardConfig {
        default_reviewers: vec!["alice".into()],
        ..Default::default()
    }
}

/// An open PR of `acme/widgets`, updated at `hour` o'clock.
fn pr(number: u64, author: &str, hour: u32) -> Value {
    json!({
        "id": format!("PR_{number}"),
        "number": number,
        "title": format!("Change {number}"),
        "isDraft": false,
        "reviewDecision": null,
        "mergeable": "MERGEABLE",
        "createdAt": "2026-12-01T10:00:00Z",
        "updatedAt": format!("2026-12-22T{hour:02}:00:00Z"),
        "author": {"login": author},
        "repository": {"nameWithOwner": REPO},
        "headRepository": {"nameWithOwner": REPO},
        "baseRefName": "main",
        "headRefName": format!("branch-{number}"),
        "labels": {"nodes": []},
        "reviewRequests": {"totalCount": 0, "nodes": []},
        "reviews": {"nodes": []},
        "reviewThreads": {"totalCount": 0, "nodes": []},
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}
    })
}

fn asking(mut node: Value, reviewers: Value) -> Value {
    let count = reviewers.as_array().unwrap().len();
    node["reviewRequests"] = json!({"totalCount": count, "nodes": reviewers});
    node
}

fn user(login: &str) -> Value {
    json!({"requestedReviewer": {"__typename": "User", "login": login}})
}

fn team(slug: &str) -> Value {
    json!({"requestedReviewer": {"__typename": "Team", "slug": slug}})
}

fn unresolved(mut node: Value, threads: usize) -> Value {
    node["reviewThreads"] = json!({
        "totalCount": threads,
        "nodes": (0..threads).map(|_| json!({"isResolved": false})).collect::<Vec<_>>()
    });
    node
}

fn reviewed_by_me(mut node: Value) -> Value {
    node["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "me"},
        "state": "COMMENTED",
        "submittedAt": "2026-12-21T08:00:00Z"
    }]});
    node
}

fn thread(opened: &str, latest: &str) -> Value {
    json!({"isResolved": false,
           "opened": {"nodes": [{"author": {"login": opened}}]},
           "latest": {"nodes": [{"author": {"login": latest}, "createdAt": "2026-12-22T07:00:00Z"}]}})
}

/// A repository with one of each case the two views read differently.
fn mixed() -> Repository {
    let mut base_of_stack = pr(10, "alice", 23);
    base_of_stack["headRefName"] = json!("alice-base");
    let mut on_alices_branch = pr(11, "me", 22);
    on_alices_branch["baseRefName"] = json!("alice-base");
    let mut on_my_branch = pr(12, "me", 21);
    on_my_branch["baseRefName"] = json!("branch-11");
    let mut own_draft = pr(13, "me", 20);
    own_draft["isDraft"] = json!(true);
    let mut asked_draft = asking(pr(14, "bob", 19), json!([user("me")]));
    asked_draft["isDraft"] = json!(true);
    let nodes = vec![
        base_of_stack,
        on_alices_branch,
        on_my_branch,
        own_draft,
        asked_draft,
        // Asked of you by name, and through a team.
        asking(pr(15, "bob", 18), json!([user("me")])),
        asking(pr(16, "carol", 17), json!([team("platform")])),
        // Your own PR that names you among its reviewers: My PRs only.
        asking(pr(17, "me", 16), json!([user("me"), user("alice")])),
        // Someone else's, asked of someone else: neither view.
        asking(pr(18, "dave", 15), json!([user("alice")])),
        // Open to review, asking nobody, with a thread All open asks about
        // and the review queue does not (you never reviewed it).
        unresolved(pr(19, "erin", 14), 1),
        // Your own with open threads: you answered one of two.
        unresolved(asking(pr(20, "me", 13), json!([user("bob")])), 2),
        // You reviewed it and the author answered your comment.
        unresolved(reviewed_by_me(pr(21, "frank", 12)), 1),
        // You reviewed it; nobody answered.
        reviewed_by_me(pr(22, "grace", 11)),
    ];
    let mut repository = Repository::new(nodes, &["PR_14", "PR_15", "PR_16"]);
    repository.threads.insert(
        "PR_20".into(),
        vec![thread("bob", "me"), thread("bob", "bob")],
    );
    repository
        .threads
        .insert("PR_21".into(), vec![thread("me", "frank")]);
    repository
}

fn fetch(transport: &Repository, mode: Mode, filter: &RemoteFilter) -> BoardFetch {
    fetch_view_with_progress(
        transport,
        mode,
        &BoardScope::Repository(REPO.into()),
        "me",
        &cfg(),
        filter,
        Tracked::default(),
        PageSize::Full,
        &mut |_| {},
    )
    .unwrap()
}

fn all_open(transport: &Repository) -> BoardFetch {
    fetch(transport, Mode::AllOpen, &RemoteFilter::default())
}

fn as_json(rows: &[BoardRow]) -> Vec<Value> {
    rows.iter()
        .map(|row| serde_json::to_value(row).unwrap())
        .collect()
}

fn numbers(rows: &[BoardRow]) -> Vec<u64> {
    rows.iter().map(|row| row.number).collect()
}

#[test]
fn a_whole_all_open_reads_my_prs_and_the_queue_exactly_as_their_own_refreshes() {
    let repository = mixed();
    let mut board = all_open(&repository);
    let all_open_requests = repository.requests.lock().unwrap().clone();
    let views = board.take_other_views().expect("a whole repository");
    assert_eq!(
        all_open_requests,
        ["all open", "all open", "all open", "all open", "all open", "turns"],
        "five pages of three and one turns request, as before: reading costs nothing"
    );
    assert!(board.take_other_views().is_none(), "handed over once");

    let own = fetch(&repository, Mode::Authored, &RemoteFilter::default());
    let review = fetch(&repository, Mode::Review, &RemoteFilter::default());
    assert_eq!(as_json(&views.authored), as_json(&own.rows));
    assert_eq!(as_json(&views.review), as_json(&review.rows));

    // What the comparison covers, said once so a fixture change cannot
    // empty it: every case is on the board it belongs to.
    assert_eq!(numbers(&views.authored).len(), 5);
    let mut mine = numbers(&views.authored);
    mine.sort_unstable();
    assert_eq!(mine, [11, 12, 13, 17, 20]);
    let mut queue = numbers(&views.review);
    queue.sort_unstable();
    assert_eq!(queue, [10, 14, 15, 16, 19, 21, 22], "{:?}", views.review);
    let row = |rows: &[BoardRow], number: u64| -> BoardRow {
        rows.iter()
            .find(|row| row.number == number)
            .unwrap()
            .clone()
    };
    let team = row(&views.review, 16);
    assert_eq!(team.queue_provenance, Some(QueueProvenance::Requested));
    assert_eq!(team.category, Category::Todo);
    assert_eq!(row(&views.review, 14).category, Category::Draft);
    assert_eq!(
        row(&views.review, 19).queue_provenance,
        Some(QueueProvenance::Available)
    );
    assert_eq!(row(&views.review, 22).category, Category::Done);
    let returned = row(&views.review, 21);
    assert_eq!(returned.category, Category::Todo, "the author answered you");
    assert!(returned.turns.is_some());
    assert_eq!(row(&views.authored, 20).turns.as_ref().unwrap().replied, 1);
    assert_eq!(
        row(&views.authored, 12).base_pr,
        Some(11),
        "stack in My PRs"
    );
    assert_eq!(
        row(&views.authored, 11).base_pr,
        None,
        "Alice's branch is not in My PRs, so it is no parent there"
    );
}

#[test]
fn a_refused_later_page_leaves_all_open_partial_and_the_views_unread() {
    let mut repository = mixed();
    repository.refuse_page = Some(2);
    let mut board = all_open(&repository);
    assert!(board.truncated, "the rows before the refusal are kept");
    assert!(board.take_other_views().is_none());
}

#[test]
fn a_count_that_disagrees_with_the_pages_leaves_the_views_unread() {
    // A PR updated while the pages were read moves to the top of the
    // search and is skipped by the later pages: fewer rows than counted.
    let mut repository = mixed();
    repository.count = Some(14);
    assert!(all_open(&repository).take_other_views().is_none());
}

#[test]
fn chips_sent_to_github_leave_the_views_unread() {
    let repository = mixed();
    let filter = RemoteFilter::from_chips(&[FilterChip::new(Qualifier::Author, "bob")]);
    let mut board = fetch_view_with_progress(
        &Filtered(&repository),
        Mode::AllOpen,
        &BoardScope::Repository(REPO.into()),
        "me",
        &cfg(),
        &filter,
        Tracked::default(),
        PageSize::Full,
        &mut |_| {},
    )
    .unwrap();
    assert!(!board.rows.is_empty());
    assert!(board.take_other_views().is_none());
}

/// Answers a filtered All open search with the whole repository, so only
/// the chip tells it apart.
struct Filtered<'a>(&'a Repository);

impl GithubTransport for Filtered<'_> {
    fn graphql(&self, query: &str, variables: &[(&str, &str)]) -> Result<Value, GhError> {
        let unfiltered: Vec<(&str, &str)> = variables
            .iter()
            .map(|&(key, value)| {
                if key == "q" {
                    assert_ne!(value, ALL_OPEN);
                    (key, ALL_OPEN)
                } else {
                    (key, value)
                }
            })
            .collect();
        self.0.graphql(query, &unfiltered)
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<Value, GhError> {
        if ids.is_empty() {
            self.graphql(query, variables)
        } else {
            self.0.graphql_with_ids(query, variables, ids)
        }
    }
}

#[test]
fn a_full_requested_search_may_hold_more_and_leaves_the_views_unread() {
    let mut repository = mixed();
    repository.requested = (0..crate::github::query::MAX_ALL_OPEN_REQUESTED)
        .map(|n| format!("PR_{}", 1000 + n))
        .chain(["PR_15".to_owned()])
        .collect();
    assert!(all_open(&repository).take_other_views().is_none());
    repository
        .requested
        .truncate(crate::github::query::MAX_ALL_OPEN_REQUESTED - 1);
    assert!(
        all_open(&repository).take_other_views().is_some(),
        "one below the bound is the whole search"
    );
}

#[test]
fn a_refused_turns_request_leaves_the_views_unread() {
    let mut repository = mixed();
    repository.refuse_turns = true;
    let mut board = all_open(&repository);
    assert!(
        !board.rows.is_empty(),
        "All open itself stays on the plain rule"
    );
    assert!(board.take_other_views().is_none());
}

#[test]
fn turns_all_open_did_not_ask_about_leave_the_views_unread() {
    // More of your PRs with open threads than one turns request carries:
    // My PRs' own refresh asks about its first 30, All open about 30 too,
    // but not the same ones once other people's are among them.
    let mut nodes: Vec<Value> = (0..MAX_TURN_IDS as u64 + 1)
        .map(|n| unresolved(pr(100 + n, "me", 12), 1))
        .collect();
    nodes.push(unresolved(reviewed_by_me(pr(300, "frank", 13)), 1));
    let repository = Repository {
        page: 60,
        ..Repository::new(nodes, &[])
    };
    let mut board = all_open(&repository);
    assert_eq!(
        repository.turns_asked.lock().unwrap()[0].len(),
        MAX_TURN_IDS
    );
    assert!(board.take_other_views().is_none());
}

#[test]
fn other_views_are_read_from_all_open_only() {
    let repository = mixed();
    let mut own = fetch(&repository, Mode::Authored, &RemoteFilter::default());
    let mut review = fetch(&repository, Mode::Review, &RemoteFilter::default());
    assert!(own.take_other_views().is_none());
    assert!(review.take_other_views().is_none());
}

#[test]
fn load_more_pages_are_read_into_the_views_too() {
    // Page one alone holds part of the repository; once Load more has
    // brought the rest, each page's turns asked as it came, the views are
    // whole as a refresh that pages by itself has them.
    let repository = mixed();
    let first = fetch_all_open(
        &repository,
        REPO,
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap();
    assert!(first.truncated);
    assert!(first.clone().take_other_views().is_none());
    let mut more = first;
    while more.pagination.can_load_more(Mode::AllOpen) {
        more = fetch_more_board(&repository, Mode::AllOpen, REPO, "me", &cfg(), &more).unwrap();
    }
    let views = more.take_other_views().expect("every page in");
    let own = fetch(&repository, Mode::Authored, &RemoteFilter::default());
    let review = fetch(&repository, Mode::Review, &RemoteFilter::default());
    assert_eq!(as_json(&views.authored), as_json(&own.rows));
    assert_eq!(as_json(&views.review), as_json(&review.rows));
}
