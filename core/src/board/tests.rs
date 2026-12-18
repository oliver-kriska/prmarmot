use super::*;
use crate::github::query::MAX_TURN_IDS;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;

/// Fetch a complete board flow. Authored mode preserves the legacy single
/// search; review mode combines requested and unrequested candidates in one
/// GraphQL request, with requested rows first and deduplicated.
fn fetch_board(
    transport: &dyn GithubTransport,
    mode: Mode,
    repo: &str,
    me: &str,
    cfg: &BoardConfig,
) -> Result<BoardFetch, GhError> {
    fetch_board_scoped(
        transport,
        mode,
        &BoardScope::Repository(repo.to_owned()),
        me,
        cfg,
    )
}

/// Fetch a queue for either one repository or every repository involving the
/// authenticated user. Both variants retain the same one-operation contract.
fn fetch_board_scoped(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
) -> Result<BoardFetch, GhError> {
    fetch_board_scoped_with_tracked(transport, mode, scope, me, cfg, Tracked::default(), false)
}

/// [`fetch_board_scoped`] plus followed PRs: [`fetch_view`] without a filter.
fn fetch_board_scoped_with_tracked(
    transport: &dyn GithubTransport,
    mode: Mode,
    scope: &BoardScope,
    me: &str,
    cfg: &BoardConfig,
    tracked: Tracked<'_>,
    small_pages: bool,
) -> Result<BoardFetch, GhError> {
    fetch_view(
        transport,
        mode,
        scope,
        me,
        cfg,
        &RemoteFilter::default(),
        tracked,
        if small_pages {
            PageSize::Small
        } else {
            PageSize::Full
        },
    )
}

struct FakeTransport(serde_json::Value);

impl GithubTransport for FakeTransport {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        assert_eq!(query, with_scope_repository(REVIEW_SEARCH_QUERY).unwrap());
        assert_eq!(variables.len(), 5);
        assert!(variables.contains(&("who", "me")));
        assert!(variables.iter().any(|(key, _)| *key == "scopeOwner"));
        assert!(variables.iter().any(|(key, _)| *key == "scopeName"));
        Ok(self.0.clone())
    }
}

struct SequenceTransport(Mutex<VecDeque<Result<serde_json::Value, GhError>>>);

impl SequenceTransport {
    fn new(values: Vec<Result<serde_json::Value, GhError>>) -> Self {
        Self(Mutex::new(values.into()))
    }
}

impl GithubTransport for SequenceTransport {
    fn graphql(
        &self,
        _query: &str,
        _variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.0.lock().unwrap().pop_front().unwrap()
    }
}

/// The all-repositories Review queue: the requested search, then the
/// available one, each its own request.
struct GlobalReviewTransport(Mutex<Vec<String>>);

impl GithubTransport for GlobalReviewTransport {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        let mut asked = self.0.lock().unwrap();
        asked.push(query.to_owned());
        let (alias, search) = match asked.len() {
            1 => {
                assert_eq!(query, REVIEW_REQUESTED_QUERY);
                (
                    "requested",
                    "is:pr is:open review-requested:me -author:me sort:updated-desc",
                )
            }
            2 => {
                assert_eq!(query, REVIEW_AVAILABLE_QUERY);
                (
                    "available",
                    "is:pr is:open involves:me -author:me -review-requested:me sort:updated-desc",
                )
            }
            n => panic!("a third request ({n})"),
        };
        assert!(variables.contains(&(alias, search)), "{variables:?}");
        assert!(variables.contains(&("who", "me")));
        assert_eq!(variables.len(), 2);
        Ok(json!({"data": {
            alias: {"pageInfo":{"hasNextPage":false}, "nodes":[]},
            "rateLimit": null
        }}))
    }
}

fn cfg() -> BoardConfig {
    BoardConfig {
        default_reviewers: vec!["alice".into(), "bob".into()],
        issue_link: Some(
            IssueLinkRule::new("PROJ-[0-9]+", "https://tracker.example.test/issues/{id}").unwrap(),
        ),
        ..Default::default()
    }
}

fn pr(v: serde_json::Value) -> RawPr {
    serde_json::from_value(v).unwrap()
}

fn base(number: u64) -> serde_json::Value {
    json!({
        "number": number,
        "title": "Some change",
        "isDraft": false,
        "reviewDecision": null,
        "mergeable": "MERGEABLE",
        "createdAt": "2026-07-20T10:00:00Z",
        "author": {"login": "me"},
        "labels": {"nodes": []},
        "reviewRequests": {"nodes": []},
        "reviews": {"nodes": []},
        "reviewThreads": {"nodes": []},
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}
    })
}

fn derive_one(v: serde_json::Value, mode: Mode) -> BoardRow {
    derive_rows(&[pr(v)], mode, "acme/widgets", "me", &cfg())
        .into_iter()
        .next()
        .unwrap()
}

#[test]
fn a_token_refused_checks_and_teams_still_gets_its_board() {
    let refused = |path: serde_json::Value| {
        json!({"type": "FORBIDDEN", "path": path,
                   "message": "Resource not accessible by personal access token"})
    };
    // The shape GitHub returned to a fine-grained token on 2026-09-18: the
    // head commit node refused and null, once per pull request.
    let mut first = base(1);
    first["commits"] = json!({"nodes": [null]});
    first["reviewRequests"] = json!({"totalCount": 1, "nodes": [{"requestedReviewer": null}]});
    let mut second = base(2);
    second["commits"] = json!({"nodes": [null]});
    let rollup = |i: u64| json!(["search", "nodes", i, "commits", "nodes", 0]);
    let body = json!({
        "data": {
            "search": {"pageInfo": {"hasNextPage": false}, "nodes": [first, second]},
            "rateLimit": null
        },
        "errors": [
            refused(rollup(0)),
            refused(rollup(1)),
            refused(json!(["search", "nodes", 0, "reviewRequests", "nodes", 0, "requestedReviewer"])),
        ]
    });

    let fetch = fetch_board_scoped(
        &SequenceTransport::new(vec![Ok(body)]),
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .expect("refused fields are not a failed refresh");

    assert_eq!(fetch.rows.len(), 2);
    assert!(fetch.rows.iter().all(|row| row.ci == Ci::Hidden));
    let asked_a_team = fetch.rows.iter().find(|row| row.number == 1).unwrap();
    assert_eq!(
        asked_a_team.requested,
        vec![crate::github::access::HIDDEN_TEAM]
    );
    assert!(
        !asked_a_team.note.contains("No reviewers"),
        "a team the token cannot see was still asked: {}",
        asked_a_team.note
    );
    assert_eq!(
        fetch.access,
        AccessGaps {
            ci: 2,
            teams: 1,
            other: 0,
            pull_requests: 0
        }
    );
    let notice = crate::status::access_notice(&fetch.access).unwrap();
    assert!(notice.starts_with("This token can't read CI on 2 pull requests"));
    assert!(!notice.contains('\n'));
}

#[test]
fn a_refused_search_still_fails_and_says_so_once() {
    let refused = json!({"type": "FORBIDDEN", "path": ["search"],
                             "message": "Resource not accessible by personal access token"});
    let body = json!({"data": null, "errors": [refused.clone(), refused]});
    let error = fetch_board_scoped(
        &SequenceTransport::new(vec![Ok(body)]),
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "GraphQL errors: Resource not accessible by personal access token"
    );
}

#[test]
fn stripping_note_glyphs_keeps_separators_but_drops_the_neutral_lead() {
    assert_eq!(strip_note_glyphs("· draft"), "draft");
    assert_eq!(
        strip_note_glyphs("· draft (not ready)"),
        "draft (not ready)"
    );
    assert_eq!(
        strip_note_glyphs("🔴 draft · merge conflict"),
        "draft · merge conflict"
    );
    assert_eq!(
        strip_note_glyphs("new commits since your review · · draft (not ready)"),
        "new commits since your review · draft (not ready)"
    );
    assert_eq!(
        strip_note_glyphs("🔴 merge conflict — rebase · 🔴 CI failing"),
        "merge conflict — rebase · CI failing"
    );
}

#[test]
fn no_reviewers_is_action_with_assign_note() {
    let row = derive_one(base(1), Mode::Authored);
    assert_eq!(row.category, Category::Action);
    assert_eq!(row.review_state, ReviewState::None);
    assert_eq!(row.note, "⚠️ no reviewers — assign alice + bob");
}

#[test]
fn defaults_are_organization_and_tracker_agnostic() {
    let mut v = base(14);
    v["title"] = json!("[PROJ-1234] Fix the crash");
    let row = derive_rows(
        &[pr(v)],
        Mode::Authored,
        "acme/widgets",
        "me",
        &BoardConfig::default(),
    )
    .into_iter()
    .next()
    .unwrap();

    assert!(row.issue.is_none());
    assert!(row.issue_url.is_none());
    assert_eq!(row.title, "[PROJ-1234] Fix the crash");
    assert_eq!(row.note, "⚠️ no reviewers");
}

#[test]
fn labels_carry_through_and_bug_is_derived() {
    let mut v = base(9);
    v["labels"]["nodes"] = json!([
        {"name": "bug"}, {"name": "backend"}, {"name": "P1"}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.labels, vec!["bug", "backend", "P1"]);
    assert!(row.bug);
    let no_labels = derive_one(base(10), Mode::Authored);
    assert!(no_labels.labels.is_empty());
    assert!(!no_labels.bug);
}

#[test]
fn approved_is_await_mergeable() {
    let mut v = base(2);
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.category, Category::Await);
    assert_eq!(row.review_state, ReviewState::Approved);
    assert_eq!(row.note, "🟢 approved — mergeable");
}

fn approved(number: u64) -> serde_json::Value {
    let mut v = base(number);
    v["reviewDecision"] = json!("APPROVED");
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    v
}

#[test]
fn an_approved_pr_is_mergeable_only_when_github_says_so() {
    let note = |status: &str, ci: &str| {
        let mut v = approved(2);
        v["mergeStateStatus"] = json!(status);
        v["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = json!(ci);
        let row = derive_one(v, Mode::Authored);
        assert_eq!(row.category, Category::Await, "{status} {ci}");
        row.note
    };
    assert_eq!(note("CLEAN", "SUCCESS"), "🟢 approved — mergeable");
    assert_eq!(note("HAS_HOOKS", "SUCCESS"), "🟢 approved — mergeable");
    // An approved PR with four checks still running is not mergeable yet.
    assert_eq!(note("UNSTABLE", "PENDING"), "🟢 approved — waiting for CI");
    assert_eq!(note("BLOCKED", "PENDING"), "🟢 approved — waiting for CI");
    assert_eq!(
        note("UNSTABLE", "SUCCESS"),
        "🟢 approved — checks not passing"
    );
    assert_eq!(
        note("BLOCKED", "SUCCESS"),
        "🟢 approved — blocked by branch rules"
    );
    assert_eq!(
        note("BEHIND", "SUCCESS"),
        "🟢 approved — branch out of date"
    );
    // Still computing: no claim either way.
    assert_eq!(note("UNKNOWN", "SUCCESS"), "🟢 approved");
    assert_eq!(note("DRAFT", "SUCCESS"), "🟢 approved");
    // Not reported (prototype fixtures): the prototype's wording.
    let row = derive_one(approved(2), Mode::Authored);
    assert!(row.merge_state.is_none());
    assert_eq!(row.note, "🟢 approved — mergeable");
}

#[test]
fn a_queued_pr_says_where_it_stands_in_the_merge_queue_not_mergeable() {
    let note = |state: &str, position: Option<u64>| {
        let mut v = approved(2);
        v["mergeStateStatus"] = json!("BLOCKED");
        v["mergeQueueEntry"] = json!({ "state": state, "position": position });
        let row = derive_one(v, Mode::Authored);
        assert_eq!(row.category, Category::Await, "{state}");
        (row.merge_queue, row.note)
    };
    // Queued: GitHub merges it in turn, so "press merge" would be wrong.
    let (queue, text) = note("QUEUED", Some(2));
    assert_eq!(
        queue,
        Some(MergeQueue {
            state: MergeQueueState::Queued,
            position: Some(2)
        })
    );
    assert_eq!(text, "🟢 approved — in merge queue, position 2");
    assert_eq!(
        note("AWAITING_CHECKS", Some(1)).1,
        "🟢 approved — in merge queue, position 1"
    );
    assert_eq!(
        note("MERGEABLE", Some(1)).1,
        "🟢 approved — in merge queue, position 1"
    );
    assert_eq!(note("LOCKED", Some(1)).1, "🟢 approved — merging");
    assert_eq!(
        note("UNMERGEABLE", None).1,
        "🟢 approved — merge queue couldn't merge it"
    );
    // A position GitHub did not give, or a state this build does not know.
    assert_eq!(note("QUEUED", None).1, "🟢 approved — in merge queue");
    let (queue, text) = note("SOMETHING_NEW", Some(3));
    assert_eq!(queue.map(|q| q.state), Some(MergeQueueState::Unknown));
    assert_eq!(text, "🟢 approved — in merge queue, position 3");

    // Not queued: null entry, and the merge-state wording as before.
    let mut v = approved(2);
    v["mergeStateStatus"] = json!("CLEAN");
    v["mergeQueueEntry"] = serde_json::Value::Null;
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.merge_queue, None);
    assert_eq!(row.note, "🟢 approved — mergeable");

    // The rebase tail still follows.
    let mut v = with_methods(approved(2), true, true, true);
    v["canBeRebased"] = json!(false);
    v["mergeQueueEntry"] = json!({ "state": "QUEUED", "position": 4 });
    assert_eq!(
        derive_one(v, Mode::Authored).note,
        "🟢 approved — in merge queue, position 4 · can't rebase"
    );
}

#[test]
fn an_agent_s_pr_is_known_by_github_s_bot_type_or_by_the_configured_authors() {
    let author = |login: Option<&str>, typename: Option<&str>| {
        let mut v = base(3);
        let mut author = serde_json::Map::new();
        if let Some(login) = login {
            author.insert("login".into(), json!(login));
        }
        if let Some(typename) = typename {
            author.insert("__typename".into(), json!(typename));
        }
        v["author"] = serde_json::Value::Object(author);
        v
    };
    // GitHub's account type settles it, whatever the login.
    assert!(derive_one(author(Some("copilot"), Some("Bot")), Mode::Review).agent);
    assert!(!derive_one(author(Some("alice"), Some("User")), Mode::Review).agent);
    // Without the type (older fixtures), only the configured authors count:
    // whole logins or `*` patterns, ignoring case.
    let mut cfg = cfg();
    cfg.agent_authors = vec!["Copilot*".into(), "*[bot]".into(), "devin".into()];
    let agent = |login: Option<&str>, typename: Option<&str>| {
        derive_rows(
            &[pr(author(login, typename))],
            Mode::Review,
            "acme/widgets",
            "me",
            &cfg,
        )
        .into_iter()
        .next()
        .unwrap()
        .agent
    };
    assert!(agent(Some("copilot-swe-agent"), None));
    assert!(agent(Some("claude[bot]"), None));
    assert!(agent(Some("DEVIN"), None));
    assert!(!agent(Some("devin-fan"), None));
    assert!(!agent(Some("alice"), Some("User")));
    assert!(!agent(None, None));
    assert!(agent(Some("alice"), Some("Bot")), "the type still wins");
}

#[test]
fn an_agent_s_unreviewed_pr_says_no_human_has_looked_yet() {
    let mut v = base(4);
    v["author"] = json!({"login": "copilot", "__typename": "Bot"});
    // The review queue: one repository's rows are all requested of you.
    let row = derive_one(v.clone(), Mode::Review);
    assert_eq!(row.category, Category::Todo);
    assert_eq!(row.note, "🔵 needs your review · no human has looked yet");
    let requested = crate::cells::note_presentation(&row).primary;
    assert_eq!(compact_note_primary(&requested), requested);
    let available = derive_review_row(
        &pr(v.clone()),
        "acme/widgets",
        "me",
        &cfg(),
        QueueProvenance::Available,
    );
    let primary = crate::cells::note_presentation(&available).primary;
    assert_eq!(primary, "available for review · no human has looked yet");
    assert_eq!(
        compact_note_primary(&primary),
        "available · no human review"
    );
    // All open, and Involving me, which names the author as for anyone else.
    assert_eq!(
        derive_one(v.clone(), Mode::AllOpen).note,
        "no human has looked yet"
    );
    let mut involving = v.clone();
    involving["id"] = json!("theirs");
    involving["repository"] = json!({"nameWithOwner":"acme/two"});
    let rows = derive_involving_rows(&[pr(involving)], "", "me", &BoardConfig::default());
    assert_eq!(rows[0].note, "copilot's PR · no human has looked yet");
    // A review, or anything against it, is the fact as before.
    let mut reviewed = v.clone();
    reviewed["reviews"] = json!({"nodes": [{"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}]});
    assert_eq!(derive_one(reviewed.clone(), Mode::AllOpen).note, "approved");
    assert_eq!(
        derive_one(reviewed, Mode::Review).note,
        "🔵 needs your review"
    );
    // A review from a Bot account (a CI integration, another agent) is not a
    // person's look: the note stays, and the review is flagged for the
    // Reviews column.
    let mut bot_reviewed = v.clone();
    bot_reviewed["reviews"] = json!({"nodes": [
        {"author": {"login": "copilot-pull-request-reviewer", "__typename": "Bot"}, "state": "COMMENTED", "submittedAt": "2026-07-21T10:00:00Z"},
    ]});
    let row = derive_one(bot_reviewed.clone(), Mode::Review);
    assert_eq!(row.note, "🔵 needs your review · no human has looked yet");
    assert_eq!(row.reviews.len(), 1);
    assert!(row.reviews[0].bot);
    assert!(!row.reviewed_by_a_person());
    assert_eq!(
        derive_one(bot_reviewed, Mode::AllOpen).note,
        "no human has looked yet"
    );
    // A person's review beside the bot's clears it.
    let mut both = v.clone();
    both["reviews"] = json!({"nodes": [
        {"author": {"login": "copilot-pull-request-reviewer", "__typename": "Bot"}, "state": "COMMENTED", "submittedAt": "2026-07-21T10:00:00Z"},
        {"author": {"login": "alice", "__typename": "User"}, "state": "COMMENTED", "submittedAt": "2026-07-21T11:00:00Z"},
    ]});
    let row = derive_one(both, Mode::AllOpen);
    assert!(row.reviewed_by_a_person());
    assert_eq!(row.reviews.iter().filter(|r| !r.bot).count(), 1);
    assert_eq!(row.note, "review comments received");
    v["mergeable"] = json!("CONFLICTING");
    assert_eq!(
        derive_one(v.clone(), Mode::AllOpen).note,
        "merge conflict — waits on its author"
    );
    assert_eq!(derive_one(v, Mode::Review).note, "⚠️ has conflicts");
}

fn with_methods(
    mut v: serde_json::Value,
    merge: bool,
    squash: bool,
    rebase: bool,
) -> serde_json::Value {
    v["repository"] = json!({
        "nameWithOwner": "acme/widgets",
        "mergeCommitAllowed": merge,
        "squashMergeAllowed": squash,
        "rebaseMergeAllowed": rebase,
    });
    v
}

#[test]
fn a_branch_github_cannot_rebase_is_named_and_blocks_only_where_rebase_is_the_only_way() {
    let mut v = with_methods(approved(2), true, true, true);
    v["mergeStateStatus"] = json!("CLEAN");
    v["canBeRebased"] = json!(false);
    // A branch whose newest commit merges main, which rebase can't
    // replay; a merge commit or a squash still goes through.
    let row = derive_one(v.clone(), Mode::Authored);
    assert_eq!(row.category, Category::Await);
    assert!(row.cannot_rebase && !row.rebase_only);
    assert!(row.blockers.is_empty());
    assert_eq!(row.note, "🟢 approved — mergeable · can't rebase");

    let only_rebase = derive_one(with_methods(v.clone(), false, false, true), Mode::Authored);
    assert_eq!(only_rebase.category, Category::Action);
    assert_eq!(only_rebase.blockers, vec![Blocker::CannotRebase]);
    assert_eq!(only_rebase.note, "🔴 can't rebase — rebase locally");

    // Rebase merges not allowed: rebasing is not a way to merge here.
    let no_rebase = derive_one(with_methods(v.clone(), true, true, false), Mode::Authored);
    assert!(!no_rebase.cannot_rebase);
    assert_eq!(no_rebase.note, "🟢 approved — mergeable");

    // A conflict is the blocker; "can't rebase" would only repeat it.
    let mut conflicted = with_methods(v, false, false, true);
    conflicted["mergeable"] = json!("CONFLICTING");
    let conflicted = derive_one(conflicted, Mode::Authored);
    assert_eq!(conflicted.blockers, vec![Blocker::MergeConflict]);

    // Someone else's PR in a rebase-only repository says it as a fact that
    // waits on them, not under Needs action for you.
    let mut theirs = with_methods(approved(3), false, false, true);
    theirs["author"] = json!({"login": "alice"});
    theirs["canBeRebased"] = json!(false);
    let theirs = derive_involving_rows(&[pr(theirs)], "acme/widgets", "me", &cfg())
        .pop()
        .unwrap();
    assert_eq!(theirs.category, Category::Await);
    assert_eq!(
        theirs.note,
        "alice's PR · can't rebase — waits on its author"
    );
}

#[test]
fn action_note_combines_in_blocking_order() {
    let mut v = base(3);
    v["mergeable"] = json!("CONFLICTING");
    v["reviewDecision"] = json!("CHANGES_REQUESTED");
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]);
    v["reviewThreads"]["nodes"] = json!([
        {"isResolved": false}, {"isResolved": false}, {"isResolved": true}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.category, Category::Action);
    assert_eq!(
        row.note,
        "⚠️ no reviewers — assign alice + bob · 🔴 merge conflict — rebase · \
             ❌ CI failing · ✋ changes requested · 🟡 2 unresolved comments"
    );
}

#[test]
fn no_reviewer_blocker_carries_configured_reviewers() {
    let row = derive_one(base(1), Mode::Authored);
    assert_eq!(
        row.blockers,
        vec![Blocker::NoReviewers {
            suggested: vec!["alice".into(), "bob".into()]
        }]
    );
}

#[test]
fn reviewer_suggestions_prefer_the_repository_then_its_owner() {
    let mut cfg = cfg();
    cfg.repo_reviewers
        .insert("acme".into(), vec!["olga".into(), "oscar".into()]);
    cfg.repo_reviewers
        .insert("acme/widgets".into(), vec!["rita".into()]);
    cfg.repo_reviewers.insert("quiet/repo".into(), Vec::new());

    assert_eq!(cfg.suggested_reviewers("Acme/Widgets"), ["rita"]);
    assert_eq!(cfg.suggested_reviewers("acme/api"), ["olga", "oscar"]);
    assert_eq!(cfg.suggested_reviewers("other/repo"), ["alice", "bob"]);
    assert!(cfg.suggested_reviewers("quiet/repo").is_empty());

    let row = derive_rows(&[pr(base(1))], Mode::Authored, "acme/widgets", "me", &cfg)
        .into_iter()
        .next()
        .unwrap();
    assert!(row.note.contains("assign rita"), "{}", row.note);
}

#[test]
fn no_reviewer_blocker_is_empty_without_config() {
    let row = derive_rows(
        &[pr(base(1))],
        Mode::Authored,
        "acme/widgets",
        "me",
        &BoardConfig::default(),
    )
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(
        row.blockers,
        vec![Blocker::NoReviewers { suggested: vec![] }]
    );
}

#[test]
fn kitchen_sink_row_lists_every_blocker_in_prototype_order() {
    let mut v = base(3);
    v["mergeable"] = json!("CONFLICTING");
    v["reviewDecision"] = json!("CHANGES_REQUESTED");
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]);
    v["reviewThreads"]["nodes"] = json!([
        {"isResolved": false}, {"isResolved": false}, {"isResolved": true}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(
        row.blockers,
        vec![
            Blocker::NoReviewers {
                suggested: vec!["alice".into(), "bob".into()]
            },
            Blocker::MergeConflict,
            Blocker::CiFailing,
            Blocker::ChangesRequested,
            Blocker::UnresolvedComments(2),
        ]
    );
    // And the generated note is byte-identical to the legacy wording.
    assert_eq!(
        row.note,
        "⚠️ no reviewers — assign alice + bob · 🔴 merge conflict — rebase · \
             ❌ CI failing · ✋ changes requested · 🟡 2 unresolved comments"
    );
}

#[test]
fn a_note_names_the_failing_checks_who_asked_for_changes_and_the_threads_files() {
    let evidence = |mut v: serde_json::Value| {
        v["reviewDecision"] = json!("CHANGES_REQUESTED");
        v["reviews"]["nodes"] = json!([
            {"author": {"login": "bob"}, "state": "CHANGES_REQUESTED", "submittedAt": "2026-07-21T10:00:00Z"},
            {"author": {"login": "github-actions"}, "state": "CHANGES_REQUESTED", "submittedAt": "2026-07-21T11:00:00Z"},
        ]);
        v["reviewThreads"]["nodes"] = json!([
            {"isResolved": true, "path": "old.rs"},
            {"isResolved": false, "path": "src/app.rs"},
            {"isResolved": false, "path": "README.md"},
            {"isResolved": false, "path": "src/app.rs"},
            {"isResolved": false},
        ]);
        v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {
            "state": "FAILURE",
            "contexts": {
                "checkRunCountsByState": [{"state": "FAILURE", "count": 2}, {"state": "SUCCESS", "count": 3}],
                "statusContextCountsByState": [{"state": "FAILURE", "count": 1}],
                "nodes": [
                    {"__typename": "CheckRun", "name": "lint", "conclusion": "FAILURE", "detailsUrl": "https://ci.example.test/runs/2"},
                    {"__typename": "CheckRun", "name": "build", "conclusion": "SUCCESS", "detailsUrl": "https://ci.example.test/runs/1"},
                    {"__typename": "CheckRun", "name": "slow", "conclusion": null},
                    {"__typename": "CheckRun", "name": "optional", "conclusion": "CANCELLED"},
                    {"__typename": "CheckRun", "name": "lint", "conclusion": "TIMED_OUT"},
                    {"__typename": "StatusContext", "context": "ci/vendor: build", "state": "ERROR", "targetUrl": ""},
                    {"__typename": "StatusContext", "context": "coverage", "state": "SUCCESS"},
                    {"__typename": "Something", "name": "ignored", "conclusion": "FAILURE"},
                ]
            }
        }}}]);
        v
    };
    let row = derive_one(evidence(base(5)), Mode::Authored);
    assert_eq!(
        row.failed_checks,
        vec![
            FailedCheck {
                name: "lint".into(),
                url: Some("https://ci.example.test/runs/2".into())
            },
            FailedCheck {
                name: "ci/vendor: build".into(),
                url: None
            },
        ],
        "each failing name once, a blank url is none"
    );
    // The newest thread first, each file once, a thread with no path skipped.
    assert_eq!(row.unresolved_paths, ["src/app.rs", "README.md"]);
    assert_eq!(row.unresolved, 4);
    assert_eq!(changes_requested_by(&row), ["bob"], "bots never count");
    assert_eq!(
        row.note,
        "❌ CI failing — lint, ci/vendor: build · ✋ changes requested by bob · \
         🟡 4 unresolved comments"
    );
    // The review queue and someone else's PR say the same things their way.
    let row = derive_one(evidence(base(5)), Mode::Review);
    assert_eq!(
        row.note,
        "⚠️ CI red: lint, ci/vendor: build — maybe wait for green"
    );
    let mut theirs = evidence(base(6));
    theirs["author"] = json!({"login": "carol"});
    let row = derive_one(theirs, Mode::AllOpen);
    assert_eq!(
        row.note,
        "CI failing: lint, ci/vendor: build · changes requested by bob · 4 unresolved comments"
    );

    // Without the evidence (prototype fixtures), the prototype's words.
    let mut plain = base(7);
    plain["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]);
    plain["reviewDecision"] = json!("CHANGES_REQUESTED");
    let row = derive_one(plain, Mode::Authored);
    assert!(row.failed_checks.is_empty() && row.unresolved_paths.is_empty());
    assert_eq!(
        row.note,
        "⚠️ no reviewers — assign alice + bob · ❌ CI failing · ✋ changes requested"
    );
}

#[test]
fn failing_checks_and_thread_files_are_bounded() {
    let mut v = base(8);
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {
        "state": "FAILURE",
        "contexts": {"nodes": (0..30).map(|i| json!({"__typename": "CheckRun", "name": format!("check {i}"), "conclusion": "FAILURE"})).collect::<Vec<_>>()}
    }}}]);
    v["reviewThreads"]["nodes"] = json!((0..60)
        .map(|i| json!({"isResolved": false, "path": format!("file{i}.rs")}))
        .collect::<Vec<_>>());
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.failed_checks.len(), MAX_FAILED_CHECKS);
    assert_eq!(row.failed_checks[0].name, "check 0");
    assert_eq!(row.unresolved_paths.len(), MAX_UNRESOLVED_PATHS);
    assert_eq!(row.unresolved_paths[0], "file59.rs", "newest thread first");
}

#[test]
fn await_rows_have_no_blockers() {
    let mut v = base(2);
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.category, Category::Await);
    assert!(row.blockers.is_empty());
}

#[test]
fn approved_with_unresolved_is_still_action() {
    let mut v = base(4);
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "grace"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    v["reviewThreads"]["nodes"] = json!([{"isResolved": false}, {"isResolved": false}]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.category, Category::Action);
    assert_eq!(row.review_state, ReviewState::Approved);
    assert_eq!(row.note, "🟡 2 unresolved comments");

    let mut one = base(5);
    one["reviews"]["nodes"] = json!([
        {"author": {"login": "grace"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    one["reviewThreads"]["nodes"] = json!([{"isResolved": false}]);
    assert_eq!(
        derive_one(one, Mode::Authored).note,
        "🟡 1 unresolved comment"
    );
}

#[test]
fn bot_and_own_reviews_are_excluded() {
    let mut v = base(5);
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "github-actions"}, "state": "COMMENTED", "submittedAt": "2026-07-21T09:00:00Z"},
        {"author": {"login": "chatgpt-codex-connector"}, "state": "COMMENTED", "submittedAt": "2026-07-21T09:05:00Z"},
        {"author": {"login": "me"}, "state": "COMMENTED", "submittedAt": "2026-07-21T09:10:00Z"}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert!(row.reviews.is_empty());
    assert_eq!(row.review_state, ReviewState::None);
    assert_eq!(row.category, Category::Action);
}

#[test]
fn latest_review_per_author_wins() {
    let mut v = base(6);
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "eve"}, "state": "COMMENTED", "submittedAt": "2026-07-21T09:00:00Z"},
        {"author": {"login": "eve"}, "state": "APPROVED", "submittedAt": "2026-07-22T09:00:00Z"}
    ]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(
        row.reviews,
        vec![ReviewSummary {
            login: Some("eve".into()),
            state: "APPROVED".into(),
            submitted_at: Some("2026-07-22T09:00:00Z".into()),
            bot: false,
        }]
    );
    assert_eq!(row.review_state, ReviewState::Approved);
}

#[test]
fn a_comment_does_not_erase_an_approval_or_a_change_request() {
    let mut v = base(60);
    let (t1, t2) = ("2026-07-21T09:00:00Z", "2026-07-22T09:00:00Z");
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "eve"}, "state": "APPROVED", "submittedAt": t1},
        {"author": {"login": "eve"}, "state": "COMMENTED", "submittedAt": t2},
        {"author": {"login": "fay"}, "state": "APPROVED", "submittedAt": t1},
        {"author": {"login": "fay"}, "state": "DISMISSED", "submittedAt": t2},
        {"author": {"login": "gus"}, "state": "DISMISSED", "submittedAt": t1},
        {"author": {"login": "gus"}, "state": "COMMENTED", "submittedAt": t2},
        {"author": {"login": "hal"}, "state": "CHANGES_REQUESTED", "submittedAt": t1},
        {"author": {"login": "hal"}, "state": "COMMENTED", "submittedAt": t2},
        {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": t1},
        {"author": {"login": "me"}, "state": "COMMENTED", "submittedAt": t2}
    ]);
    let row = derive_one(v.clone(), Mode::Authored);
    let standing: Vec<_> = row
        .reviews
        .iter()
        .map(|r| {
            (
                r.login.as_deref().unwrap(),
                r.state.as_str(),
                r.submitted_at.as_deref().unwrap(),
            )
        })
        .collect();
    // The standing review keeps its own time, so a later comment is not
    // reported as a new approval.
    assert_eq!(
        standing,
        vec![
            ("eve", "APPROVED", t1),
            ("fay", "DISMISSED", t2),
            ("gus", "COMMENTED", t2),
            ("hal", "CHANGES_REQUESTED", t1),
        ]
    );
    assert_eq!(row.review_state, ReviewState::Changes);
    // The viewer's own standing review is known in every mode.
    assert_eq!(row.my_review, Some(ReviewVerdict::Approved));
    let review = derive_one(v, Mode::Review);
    assert_eq!(review.my_review, Some(ReviewVerdict::Approved));
    assert_eq!(review.category, Category::Done);
    assert_eq!(review.note, "✅ you approved");
}

#[test]
fn team_slug_counts_as_requested_reviewer() {
    let mut v = base(7);
    v["reviewRequests"]["nodes"] = json!([
        {"requestedReviewer": {"__typename": "Team", "slug": "platform"}},
        {"requestedReviewer": null}
    ]);
    let row = derive_one(v.clone(), Mode::Authored);
    assert_eq!(row.requested, vec!["platform"]);
    assert_eq!(row.requested_teams, vec!["platform"]);
    assert_eq!(row.review_state, ReviewState::Waiting);
    assert_eq!(row.category, Category::Await);
    assert_eq!(
        row.note,
        "✅ awaiting review — team requested, nobody responded"
    );

    // A person asked by name is on the hook.
    let mut named = v.clone();
    named["reviewRequests"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"requestedReviewer": {"__typename": "User", "login": "alice"}}));
    let row = derive_one(named, Mode::Authored);
    assert_eq!(row.requested_teams, vec!["platform"]);
    assert_eq!(row.note, "✅ awaiting review");

    // Someone else's PR in the involving view says the same.
    let mut theirs = v.clone();
    theirs["author"] = json!({"login": "alice"});
    let rows = derive_involving_rows(&[pr(theirs)], "acme/widgets", "me", &cfg());
    assert_eq!(
        rows[0].note,
        "alice's PR · team requested, nobody responded"
    );
    let named = crate::cells::note_presentation(&rows[0]).primary;
    assert_eq!(compact_note_primary(&named), named);

    // The review queue: asked only through the team, and nobody reviewed.
    v["author"] = json!({"login": "alice"});
    let row = derive_one(v.clone(), Mode::Review);
    assert_eq!(row.category, Category::Todo);
    assert_eq!(row.note, "🔵 team requested, nobody responded");
    let primary = crate::cells::note_presentation(&row).primary;
    assert_eq!(compact_note_primary(&primary), "awaiting team review");

    // In All open, a bot can have reviewed while the team still owes a reply.
    let mut bot_only = v.clone();
    bot_only["reviews"]["nodes"] = json!([{
        "author": {"login": "checker", "__typename": "Bot"},
        "state": "COMMENTED", "submittedAt": "2026-07-21T10:00:00Z"
    }]);
    let row = derive_one(bot_only, Mode::AllOpen);
    assert_eq!(row.reviews.len(), 1);
    assert!(row.reviews[0].bot);
    let primary = crate::cells::note_presentation(&row).primary;
    assert_eq!(primary, "team requested, nobody responded");
    assert_eq!(compact_note_primary(&primary), "awaiting team review");

    let mut by_name = v.clone();
    by_name["reviewRequests"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"requestedReviewer": {"__typename": "User", "login": "Me"}}));
    assert_eq!(
        derive_one(by_name, Mode::Review).note,
        "🔵 needs your review"
    );
    let mut reviewed = v.clone();
    reviewed["reviews"]["nodes"] = json!([
        {"author": {"login": "bob"}, "state": "COMMENTED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    assert_eq!(
        derive_one(reviewed, Mode::Review).note,
        "🔵 needs your review"
    );
}

#[test]
fn pickup_age_follows_the_row_not_the_prototype_view() {
    let mut v = base(12);
    v["author"] = json!({"login": "alice"});
    v["timelineItems"] = json!({"nodes": [
        {"__typename": "ReadyForReviewEvent", "createdAt": "2026-07-21T09:00:00Z"}
    ]});
    // Available to review: since opened, moved up to ready for review.
    let available = derive_review_row(
        &pr(v.clone()),
        "acme/widgets",
        "me",
        &cfg(),
        QueueProvenance::Available,
    );
    assert_eq!(available.category, Category::Available);
    assert_eq!(
        available.waiting_since.as_deref(),
        Some("2026-07-21T09:00:00Z")
    );
    // Once you reviewed it, it is not waiting on you.
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "me"}, "state": "COMMENTED", "submittedAt": "2026-07-22T10:00:00Z"}
    ]);
    let done = derive_review_row(
        &pr(v.clone()),
        "acme/widgets",
        "me",
        &cfg(),
        QueueProvenance::Available,
    );
    assert_eq!(done.category, Category::Done);
    assert_eq!(done.waiting_since, None);
    // Someone else's PR you reviewed has been picked up, although your
    // review does not count toward its review state.
    let rows = derive_involving_rows(&[pr(v.clone())], "acme/widgets", "me", &cfg());
    assert_eq!(rows[0].review_state, ReviewState::None);
    assert_eq!(rows[0].waiting_since, None);
    // Your own comment on your PR is not a pickup.
    v["author"] = json!({"login": "me"});
    let mine = derive_one(v, Mode::Authored);
    assert_eq!(mine.waiting_since.as_deref(), Some("2026-07-21T09:00:00Z"));

    let now = chrono::DateTime::parse_from_rfc3339("2026-07-24T08:59:59Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert_eq!(
        crate::pickup::waiting_secs(&mine, now),
        Some(3 * 86_400 - 1)
    );
    assert!(!crate::pickup::is_stale(&mine, now, 3));
    assert!(crate::pickup::is_stale(
        &mine,
        now + chrono::Duration::seconds(1),
        3
    ));
    assert!(crate::pickup::is_stale(&mine, now, 2));
    assert!(!crate::pickup::is_stale(&done, now, 0));
    // A clock behind GitHub's reads as no wait yet.
    let early = now - chrono::Duration::days(30);
    assert_eq!(crate::pickup::waiting_secs(&mine, early), Some(0));
}

#[test]
fn title_issue_extraction_and_stripping() {
    let mut v = base(8);
    v["title"] = json!("WIP [PROJ-1234] Fix the crash");
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.issue.as_deref(), Some("PROJ-1234"));
    assert_eq!(
        row.issue_url.as_deref(),
        Some("https://tracker.example.test/issues/PROJ-1234")
    );
    assert_eq!(row.title, "Fix the crash");
}

#[test]
fn a_matched_issue_id_is_percent_encoded_into_the_link() {
    let rule = IssueLinkRule::new(
        r"T-[a-z #?/]+[0-9]",
        "https://tracker.test/browse/{id}?view=1",
    )
    .unwrap();
    let cfg = BoardConfig {
        issue_link: Some(rule),
        ..cfg()
    };
    let mut v = base(9);
    v["title"] = json!("[T-a b#c?d/1] Odd ticket ids");
    let row = derive_rows(&[pr(v)], Mode::Authored, "acme/widgets", "me", &cfg)
        .into_iter()
        .next()
        .unwrap();
    // The ID reads as written; only the link escapes it.
    assert_eq!(row.issue.as_deref(), Some("T-a b#c?d/1"));
    assert_eq!(
        row.issue_url.as_deref(),
        Some("https://tracker.test/browse/T-a%20b%23c%3Fd%2F1?view=1")
    );
    assert_eq!(row.title, "Odd ticket ids");
    // Unreserved characters and non-ASCII (as UTF-8 bytes).
    assert_eq!(url_component("AZaz09-_.~"), "AZaz09-_.~");
    assert_eq!(url_component("é"), "%C3%A9");
}

#[test]
fn draft_notes_first_match_wins() {
    let mut v = base(9);
    v["isDraft"] = json!(true);
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]);
    assert_eq!(
        derive_one(v.clone(), Mode::Authored).note,
        "🔴 draft · CI failing"
    );
    v["mergeable"] = json!("CONFLICTING");
    assert_eq!(
        derive_one(v.clone(), Mode::Authored).note,
        "🔴 draft · merge conflict"
    );
    v["mergeable"] = json!("MERGEABLE");
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]);
    v["reviewThreads"]["nodes"] = json!([{"isResolved": false}]);
    assert_eq!(
        derive_one(v, Mode::Authored).note,
        "🟡 draft · 1 unresolved comment"
    );
}

#[test]
fn a_cancelled_check_is_not_a_failing_one() {
    let with_counts = |runs: serde_json::Value, statuses: serde_json::Value| {
        let mut v = base(11);
        v["reviewRequests"] =
            json!({"nodes": [{"requestedReviewer": {"__typename": "User", "login": "alice"}}]});
        v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {
            "state": "FAILURE",
            "contexts": {"checkRunCountsByState": runs, "statusContextCountsByState": statuses}
        }}}]);
        derive_one(v, Mode::Authored)
    };
    let counts = |pairs: &[(&str, u64)]| {
        json!(pairs
            .iter()
            .map(|(state, count)| json!({"state": state, "count": count}))
            .collect::<Vec<_>>())
    };

    // GitHub's rollup said FAILURE because one optional check was
    // cancelled; every check that ran passed.
    let row = with_counts(
        counts(&[("SUCCESS", 11), ("SKIPPED", 9), ("CANCELLED", 1)]),
        json!([]),
    );
    assert_eq!(row.ci, Ci::Pass);
    assert_eq!(row.category, Category::Await);
    assert!(!row.note.contains("CI failing"), "{}", row.note);
    assert_eq!(
        row.checks,
        Some(CheckCounts {
            passed: 11,
            skipped: 9,
            cancelled: 1,
            ..CheckCounts::default()
        })
    );

    // Something still running is running, not passing.
    let row = with_counts(counts(&[("CANCELLED", 1), ("IN_PROGRESS", 2)]), json!([]));
    assert_eq!(row.ci, Ci::Running);
    let row = with_counts(counts(&[("CANCELLED", 1)]), counts(&[("PENDING", 1)]));
    assert_eq!(row.ci, Ci::Running);

    // A real failure, a failing status, an unknown state, or nothing to go
    // on keeps GitHub's failure.
    for (runs, statuses) in [
        (counts(&[("CANCELLED", 1), ("FAILURE", 1)]), json!([])),
        (counts(&[("CANCELLED", 1), ("TIMED_OUT", 1)]), json!([])),
        (counts(&[("ACTION_REQUIRED", 1)]), json!([])),
        (counts(&[("CANCELLED", 1)]), counts(&[("ERROR", 1)])),
        (counts(&[("CANCELLED", 1), ("SOMETHING_NEW", 1)]), json!([])),
        (counts(&[("CANCELLED", 0), ("FAILURE", 0)]), json!([])),
        (json!(null), json!(null)),
    ] {
        let row = with_counts(runs.clone(), statuses.clone());
        assert_eq!(row.ci, Ci::Fail, "{runs} {statuses}");
        assert_eq!(row.category, Category::Action, "{runs} {statuses}");
        // The counts agree with the column: a failing check is counted as
        // failed, and so is a state this build does not know.
        if let Some(checks) = row.checks {
            assert!(checks.failed > 0, "{runs} {statuses}");
        }
    }
    let row = with_counts(
        counts(&[("CANCELLED", 1), ("SOMETHING_NEW", 2), ("STALE", 1)]),
        counts(&[("SUCCESS", 3), ("ERROR", 1)]),
    );
    assert_eq!(
        row.checks,
        Some(CheckCounts {
            failed: 3,
            passed: 3,
            cancelled: 1,
            stale: 1,
            ..CheckCounts::default()
        })
    );
    // Zero counts, or none, are no counts at all.
    assert_eq!(
        with_counts(counts(&[("CANCELLED", 0)]), json!(null)).checks,
        None
    );

    // Without counts (the prototype's query) the rollup alone decides.
    let mut v = base(12);
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.ci, Ci::Fail);
    assert_eq!(row.checks, None);
}

#[test]
fn review_mode_categories_and_notes() {
    // Not yet reviewed, green.
    let mut v = base(20);
    v["author"] = json!({"login": "alice"});
    let row = derive_one(v.clone(), Mode::Review);
    assert_eq!(row.category, Category::Todo);
    assert_eq!(row.my_review, Some(ReviewVerdict::NoReview));
    assert_eq!(row.note, "🔵 needs your review");

    // CI red beats conflicts.
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "ERROR"}}}]);
    v["mergeable"] = json!("CONFLICTING");
    assert_eq!(
        derive_one(v.clone(), Mode::Review).note,
        "⚠️ CI red — maybe wait for green"
    );

    // I approved → done.
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]);
    v["mergeable"] = json!("MERGEABLE");
    v["reviews"]["nodes"] = json!([
        {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    let row = derive_one(v.clone(), Mode::Review);
    assert_eq!(row.category, Category::Done);
    assert_eq!(row.note, "✅ you approved");

    // Draft trumps everything.
    v["isDraft"] = json!(true);
    assert_eq!(derive_one(v, Mode::Review).note, "· draft (not ready)");
}

#[test]
fn sort_orders_differ_by_mode() {
    let mk = |n: u64, draft: bool, reviewed: bool| {
        let mut v = base(n);
        v["isDraft"] = json!(draft);
        if reviewed {
            v["reviews"]["nodes"] = json!([
                {"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
            ]);
        }
        pr(v)
    };
    // 10=action (no reviewers), 11=await (approved), 12=draft, 13=action
    let prs = vec![
        mk(10, false, false),
        mk(11, false, true),
        mk(12, true, false),
        mk(13, false, false),
    ];
    let authored = derive_rows(&prs, Mode::Authored, "acme/widgets", "me", &cfg());
    let order: Vec<u64> = authored.iter().map(|r| r.number).collect();
    assert_eq!(order, vec![13, 10, 11, 12]); // action desc, then await, then draft

    // Review mode: todo rows sort ascending, followed by rows I reviewed.
    // — for review-mode sorting use my own reviews instead:
    let mk_r = |n: u64, mine: bool| {
        let mut v = base(n);
        v["author"] = json!({"login": "alice"});
        if mine {
            v["reviews"]["nodes"] = json!([
                {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-07-21T10:00:00Z"}
            ]);
        }
        pr(v)
    };
    let prs = vec![mk_r(31, true), mk_r(30, false), mk_r(28, false)];
    let review = derive_rows(&prs, Mode::Review, "acme/widgets", "me", &cfg());
    let order: Vec<u64> = review.iter().map(|r| r.number).collect();
    assert_eq!(order, vec![28, 30, 31]); // todo asc, then done
}

#[test]
fn rows_are_bounded() {
    let prs: Vec<RawPr> = (0..100).map(|n| pr(base(n))).collect();
    let rows = derive_rows(&prs, Mode::Authored, "acme/widgets", "me", &cfg());
    assert_eq!(rows.len(), MAX_BOARD_ROWS);
}

#[test]
fn expanded_review_queue_filters_deduplicates_and_preserves_states() {
    let mut requested = base(10);
    requested["author"] = json!({"login": "alice"});
    requested["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": "me"}}
    ]});
    requested["reviews"]["nodes"] = json!([
        {"author": {"login": "bob"}, "state": "COMMENTED", "submittedAt": "2026-07-21T10:00:00Z"}
    ]);
    requested["labels"] = json!({"nodes": [{"name": "bug"}, {"name": "backend"}]});
    requested["stack"] = json!({"number": 70, "size": 3, "baseRefName": "main"});
    requested["stackEntry"] = json!({"position": 2});

    let mut duplicate = requested.clone();
    duplicate["title"] = json!("broad duplicate must lose");

    let mut available = base(11);
    available["author"] = json!({"login": "bob"});
    available["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    available["labels"] = json!({"nodes": [{"name": "frontend"}]});
    available["stack"] = json!({"number": 70, "size": 3, "baseRefName": "main"});
    available["stackEntry"] = json!({"position": 3});

    let mut completed = base(12);
    completed["author"] = json!({"login": "carol"});
    completed["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    completed["reviews"]["nodes"] = json!([{
        "author": {"login": "me"}, "state": "APPROVED",
        "submittedAt": "2026-07-21T10:00:00Z"
    }]);

    let mut draft = base(13);
    draft["author"] = json!({"login": "dave"});
    draft["isDraft"] = json!(true);
    draft["reviewRequests"] = json!({"totalCount": 0, "nodes": []});

    let mut own = base(14);
    own["reviewRequests"] = json!({"totalCount": 0, "nodes": []});

    let mut assigned_other = base(15);
    assigned_other["author"] = json!({"login": "eve"});
    assigned_other["reviewRequests"] = json!({
        "totalCount": 1,
        "nodes": [{"requestedReviewer": {"__typename": "User", "login": "other"}}]
    });

    let mut team_requested = base(16);
    team_requested["author"] = json!({"login": "frank"});
    team_requested["reviewRequests"] = json!({
        "totalCount": 1,
        "nodes": [{"requestedReviewer": {"__typename": "Team", "slug": "platform"}}]
    });

    let body = json!({
        "data": {
            "requested": {"pageInfo": {"hasNextPage": false}, "nodes": [requested]},
            "available": {"pageInfo": {"hasNextPage": false}, "nodes": [
                duplicate, available, completed, draft, own, assigned_other, team_requested
            ]},
            "rateLimit": null
        }
    });
    let fetched = fetch_board(
        &FakeTransport(body),
        Mode::Review,
        "acme/widgets",
        "me",
        &cfg(),
    )
    .unwrap();

    assert_eq!(
        fetched.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
        vec![10, 11, 12, 13]
    );
    assert_eq!(fetched.rows[0].category, Category::Todo);
    assert_eq!(
        fetched.rows[0].queue_provenance,
        Some(QueueProvenance::Requested)
    );
    assert_eq!(fetched.rows[0].requested, vec!["me"]);
    assert_eq!(fetched.rows[0].reviews.len(), 1);
    assert_eq!(fetched.rows[0].reviews[0].login.as_deref(), Some("bob"));
    assert_eq!(fetched.rows[0].reviews[0].state, ReviewVerdict::Commented);
    assert_eq!(fetched.rows[0].labels, vec!["bug", "backend"]);
    assert!(fetched.rows[0].bug);
    assert_eq!(fetched.rows[0].stack.as_ref().unwrap().position, Some(2));
    assert_eq!(fetched.rows[1].category, Category::Available);
    assert_eq!(fetched.rows[1].labels, vec!["frontend"]);
    assert!(!fetched.rows[1].bug);
    assert_eq!(fetched.rows[1].stack.as_ref().unwrap().number, 70);
    assert_eq!(fetched.rows[1].stack.as_ref().unwrap().position, Some(3));
    assert_eq!(fetched.rows[2].category, Category::Done);
    assert_eq!(fetched.rows[3].category, Category::Draft);
    assert!(!fetched.truncated);
}

#[test]
fn expanded_review_queue_surfaces_alias_truncation() {
    let body = json!({"data": {
        "requested": {"pageInfo": {"hasNextPage": true}, "nodes": []},
        "available": {"pageInfo": {"hasNextPage": false}, "nodes": []},
        "rateLimit": null
    }});
    let fetched = fetch_board(
        &FakeTransport(body),
        Mode::Review,
        "acme/widgets",
        "me",
        &cfg(),
    )
    .unwrap();
    assert!(fetched.truncated);
}

#[test]
fn global_review_keeps_available_candidates_involvement_scoped() {
    let transport = GlobalReviewTransport(Mutex::new(Vec::new()));
    let fetched = fetch_board_scoped(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .unwrap();
    assert!(fetched.rows.is_empty());
    assert!(!fetched.truncated);
    assert_eq!(
        transport.0.lock().unwrap().len(),
        2,
        "the requested search, then the available one"
    );
}

#[test]
fn paginated_review_deduplicates_with_requested_priority_and_skips_exhausted_alias() {
    let mut available_duplicate = base(20);
    available_duplicate["author"] = json!({"login": "alice"});
    available_duplicate["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let first = json!({"data": {
        "requested": {"pageInfo": {"hasNextPage": false, "endCursor": "r1"}, "nodes": []},
        "available": {"pageInfo": {"hasNextPage": true, "endCursor": "a1"}, "nodes": [available_duplicate]},
        "rateLimit": null
    }});
    let mut requested_duplicate = base(20);
    requested_duplicate["author"] = json!({"login": "alice"});
    requested_duplicate["reviewRequests"] = json!({"totalCount": 1, "nodes": []});
    // The only live alias is available; a requested-looking result there is
    // filtered, proving an exhausted requested alias was not refetched.
    let second = json!({"data": {
        "available": {"pageInfo": {"hasNextPage": false, "endCursor": "a2"}, "nodes": [requested_duplicate]},
        "rateLimit": null
    }});
    let transport = SequenceTransport::new(vec![Ok(first), Ok(second)]);
    let initial = fetch_board(&transport, Mode::Review, "acme/widgets", "me", &cfg()).unwrap();
    let fetched = fetch_more_board(
        &transport,
        Mode::Review,
        "acme/widgets",
        "me",
        &cfg(),
        &initial,
    )
    .unwrap();
    assert_eq!(fetched.rows.len(), 1);
    assert_eq!(
        fetched.rows[0].queue_provenance,
        Some(QueueProvenance::Available)
    );
    assert!(!fetched.pagination.can_load_more(Mode::Review));
}

#[test]
fn requested_page_replaces_an_available_duplicate() {
    let mut broad = base(30);
    broad["author"] = json!({"login": "alice"});
    broad["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let first = json!({"data": {
        "requested": {"pageInfo": {"hasNextPage": true, "endCursor": "r1"}, "nodes": []},
        "available": {"pageInfo": {"hasNextPage": false, "endCursor": "a1"}, "nodes": [broad]},
        "rateLimit": null
    }});
    let mut requested = base(30);
    requested["author"] = json!({"login": "alice"});
    requested["reviewRequests"] = json!({"totalCount": 1, "nodes": []});
    let second = json!({"data": {
        "requested": {"pageInfo": {"hasNextPage": false, "endCursor": "r2"}, "nodes": [requested]},
        "rateLimit": null
    }});
    let transport = SequenceTransport::new(vec![Ok(first), Ok(second)]);
    let initial = fetch_board(&transport, Mode::Review, "acme/widgets", "me", &cfg()).unwrap();
    let fetched = fetch_more_board(
        &transport,
        Mode::Review,
        "acme/widgets",
        "me",
        &cfg(),
        &initial,
    )
    .unwrap();
    assert_eq!(fetched.rows.len(), 1);
    assert_eq!(
        fetched.rows[0].queue_provenance,
        Some(QueueProvenance::Requested)
    );
}

#[test]
fn authored_pagination_advances_and_missing_cursor_is_terminal() {
    let first = json!({"data": {
        "search": {"pageInfo": {"hasNextPage": true, "endCursor": "p1"}, "nodes": [base(2)]},
        "rateLimit": null
    }});
    let second = json!({"data": {
        "search": {"pageInfo": {"hasNextPage": true, "endCursor": null}, "nodes": [base(1)]},
        "rateLimit": null
    }});
    let transport = SequenceTransport::new(vec![Ok(first), Ok(second)]);
    let initial = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    let fetched = fetch_more_board(
        &transport,
        Mode::Authored,
        "acme/widgets",
        "me",
        &cfg(),
        &initial,
    )
    .unwrap();
    assert_eq!(
        fetched.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
        vec![2, 1]
    );
    assert!(!fetched.pagination.can_load_more(Mode::Authored));
}

#[test]
fn pagination_stops_at_five_pages_and_errors_do_not_mutate_input() {
    let page = |cursor: &str| {
        json!({"data": {
            "search": {"pageInfo": {"hasNextPage": true, "endCursor": cursor}, "nodes": []},
            "rateLimit": null
        }})
    };
    let transport = SequenceTransport::new(vec![
        Ok(page("p1")),
        Ok(page("p2")),
        Ok(page("p3")),
        Ok(page("p4")),
        Ok(page("p5")),
    ]);
    let mut fetched =
        fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    for _ in 0..4 {
        fetched = fetch_more_board(
            &transport,
            Mode::Authored,
            "acme/widgets",
            "me",
            &cfg(),
            &fetched,
        )
        .unwrap();
    }
    assert!(!fetched.pagination.can_load_more(Mode::Authored));
    assert!(fetched.pagination.page_limit_reached(Mode::Authored));

    let error_seed = SequenceTransport::new(vec![Ok(page("e1"))]);
    let before_error =
        fetch_board(&error_seed, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    let error_transport = SequenceTransport::new(vec![Err(GhError::Network("offline".into()))]);
    let before = before_error.rows.len();
    assert!(fetch_more_board(
        &error_transport,
        Mode::Authored,
        "acme/widgets",
        "me",
        &cfg(),
        &before_error
    )
    .is_err());
    assert_eq!(before_error.rows.len(), before);
}

#[test]
fn stack_metadata_is_native_and_labels_do_not_infer_it() {
    let mut stacked = base(40);
    stacked["stack"] = json!({"number": 7, "size": 3, "baseRefName": "main"});
    stacked["stackEntry"] = json!({"position": 2});
    let row = derive_one(stacked, Mode::Authored);
    assert_eq!(
        row.stack,
        Some(StackInfo {
            number: 7,
            size: 3,
            base_ref_name: "main".into(),
            position: Some(2),
            branch: None,
        })
    );

    let mut no_position = base(42);
    no_position["stack"] = json!({"number": 8, "size": 2, "baseRefName": "develop"});
    assert_eq!(
        derive_one(no_position, Mode::Authored)
            .stack
            .unwrap()
            .position,
        None
    );

    let mut label_only = base(41);
    label_only["labels"]["nodes"] = json!([{"name": "stack"}]);
    assert!(derive_one(label_only, Mode::Authored).stack.is_none());
}

fn branch_pr(number: u64, base_ref: &str, head_ref: &str) -> serde_json::Value {
    let mut node = base(number);
    node["repository"] = json!({"nameWithOwner": "acme/widgets"});
    node["headRepository"] = node["repository"].clone();
    node["baseRefName"] = json!(base_ref);
    node["headRefName"] = json!(head_ref);
    node["author"] = json!({"login": "other"});
    node["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": "me"}}
    ]});
    node
}

#[test]
fn branch_trees_keep_siblings_and_native_stacks_distinct_in_every_view() {
    use crate::layout::{layout, LayoutItem, SectionKind, Sort};
    let mut native = branch_pr(700, "main", "native");
    // A native stack number may coincide with an inferred tree's root PR.
    native["stack"] = json!({"number": 90, "size": 1, "baseRefName": "main"});
    native["stackEntry"] = json!({"position": 1});
    let nodes = vec![
        branch_pr(5, "ui", "detail"),
        branch_pr(20, "foundation", "ui"),
        branch_pr(90, "main", "foundation"),
        branch_pr(10, "foundation", "api"),
        branch_pr(100, "main", "unrelated"),
        native,
    ];
    for mode in [Mode::Authored, Mode::Review, Mode::AllOpen] {
        let transport = SequenceTransport::new(vec![Ok(json!({"data": {
            "search": {"nodes": nodes},
            "requested": {"nodes": nodes},
            "available": {"nodes": []}
        }}))]);
        let fetched = fetch_board(&transport, mode, "acme/widgets", "me", &cfg()).unwrap();
        let rows = &fetched.rows;
        let items = layout(rows, mode, false, &HashSet::new(), false, Sort::Wait);
        let tree: Vec<_> = items
            .iter()
            .filter_map(|item| {
                let LayoutItem::Row(i) = item else {
                    return None;
                };
                let row = &rows[*i];
                let stack = row.stack.as_ref()?;
                let layer = stack.branch?;
                assert_eq!((stack.number, stack.size), (90, 4));
                Some((row.number, layer.parent, layer.depth))
            })
            .collect();
        assert_eq!(
            tree,
            vec![
                (90, None, 0),
                (10, Some(90), 1),
                (20, Some(90), 1),
                (5, Some(20), 2)
            ]
        );
        let headers: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                LayoutItem::Header {
                    kind: SectionKind::Stack,
                    label,
                    detail,
                    ..
                } => Some((label.as_str(), detail.as_deref())),
                _ => None,
            })
            .collect();
        assert!(headers.contains(&("Branch tree #90", Some("4 loaded PRs"))));
        assert!(headers.contains(&("Stack #90", Some("1 layers"))));
        assert!(rows
            .iter()
            .find(|r| r.number == 100)
            .unwrap()
            .stack
            .is_none());

        // A filtered view keeps the parent identity and truthful coverage.
        let child = rows.iter().find(|r| r.number == 5).unwrap().clone();
        let stack = child.stack.as_ref().unwrap();
        assert_eq!(crate::cells::stack_prefix(stack, true), "└─ 4/4");
        assert!(crate::cells::stack_hover(stack).contains("4/4 · based on #20"));
        assert!(crate::cells::stack_hover(stack).contains("Only loaded PRs"));
        let filtered = layout(&[child], mode, false, &HashSet::new(), false, Sort::Wait);
        assert!(filtered.iter().any(|item| matches!(item,
            LayoutItem::Header { detail: Some(detail), .. } if detail == "1 of 4 loaded PRs shown"
        )));
    }
}

#[test]
fn mixed_native_and_branch_dependencies_preserve_githubs_stack_metadata() {
    let mut native = branch_pr(90, "main", "foundation");
    native["stack"] = json!({"number": 7, "size": 6, "baseRefName": "main"});
    native["stackEntry"] = json!({"position": 4});
    let page = |nodes| Ok(json!({"data": {"search": {"nodes": nodes}}}));
    let transport = SequenceTransport::new(vec![
        page(vec![
            native.clone(),
            branch_pr(20, "foundation", "ui"),
            branch_pr(5, "ui", "detail"),
        ]),
        page(vec![native, branch_pr(20, "main", "ui")]),
        page(vec![branch_pr(20, "foundation", "ui")]),
    ]);
    let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    let native = &fetched.rows[0];
    assert_eq!(native.base_pr, None);
    let stack = native.stack.as_ref().unwrap();
    assert_eq!(
        (stack.number, stack.size, stack.position, stack.branch),
        (7, 6, Some(4), None)
    );
    let child = &fetched.rows[1];
    assert_eq!(child.base_pr, Some(90));
    let stack = child.stack.as_ref().unwrap();
    assert_eq!(
        (stack.number, stack.size, stack.branch.unwrap().parent),
        (20, 2, None)
    );
    assert_eq!(fetched.rows[2].base_pr, Some(20));
    let now = chrono::DateTime::from_timestamp(1_785_067_200, 0).unwrap();
    let lines = crate::detail::detail_lines(child, Mode::Authored, now, 0);
    assert!(lines.iter().any(|line| line == "Based on #90"), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.starts_with("Branch tree #20")),
        "{lines:?}"
    );
    // Re-targeting or losing the loaded parent must not retain an old link.
    for _ in 0..2 {
        let refreshed =
            fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
        assert!(refreshed.rows.iter().all(|row| row.base_pr.is_none()));
    }
}

#[test]
fn branch_trees_reject_ambiguous_fork_cross_repo_missing_and_cyclic_links() {
    let parent = branch_pr(90, "main", "foundation");
    let child = branch_pr(20, "foundation", "ui");
    let mut fork = parent.clone();
    fork["headRepository"] = json!({"nameWithOwner": "someone/widgets"});
    let mut elsewhere = parent.clone();
    elsewhere["repository"] = json!({"nameWithOwner": "acme/other"});
    elsewhere["headRepository"] = elsewhere["repository"].clone();
    let mut deleted = parent.clone();
    deleted["headRepository"] = serde_json::Value::Null;
    let mut native_cycle = branch_pr(90, "ui", "foundation");
    native_cycle["stack"] = json!({"number": 7, "size": 6, "baseRefName": "main"});
    for nodes in [
        vec![fork, child.clone()],
        vec![elsewhere, child.clone()],
        vec![deleted, child.clone()],
        vec![
            parent.clone(),
            branch_pr(91, "develop", "foundation"),
            child.clone(),
        ],
        vec![
            branch_pr(90, "ui", "foundation"),
            child.clone(),
            branch_pr(5, "ui", "detail"),
        ],
        vec![native_cycle, child.clone(), branch_pr(5, "ui", "detail")],
        vec![branch_pr(90, "foundation", "foundation"), child.clone()],
        vec![branch_pr(90, "main", "Foundation"), child.clone()], // branch names are case-sensitive
        vec![parent, branch_pr(20, "main", "ui")], // sharing a base is not a dependency
        vec![child],
    ] {
        let rows = derive_rows(
            &nodes.into_iter().map(pr).collect::<Vec<_>>(),
            Mode::Authored,
            "acme/widgets",
            "me",
            &cfg(),
        );
        assert!(rows
            .iter()
            .all(|row| row.stack.as_ref().is_none_or(|s| s.branch.is_none())));
        assert!(rows.iter().all(|row| row.base_pr.is_none()));
    }
}

/// R48: a mention is not a branch. A PR whose title or body names another
/// ("depends on #90", "after #90") but whose base is not that PR's head
/// joins no tree; only head and base branches make an edge.
#[test]
fn branch_trees_ignore_mentions() {
    let parent = branch_pr(90, "main", "foundation");
    let mut mention = branch_pr(20, "main", "ui");
    mention["title"] = json!("UI on top of #90 (depends on #90)");
    mention["body"] = json!("Stacked after #90, see acme/widgets#90.");
    let rows = derive_rows(
        &[parent, mention].into_iter().map(pr).collect::<Vec<_>>(),
        Mode::Authored,
        "acme/widgets",
        "me",
        &cfg(),
    );
    assert!(rows.iter().all(|row| row.base_pr.is_none()));
    assert!(rows
        .iter()
        .all(|row| row.stack.as_ref().is_none_or(|s| s.branch.is_none())));
}

#[test]
fn branch_trees_rebuild_after_load_more_retarget_and_refresh() {
    let page = |cursor: &str, nodes: Vec<serde_json::Value>| {
        Ok(json!({"data": {"search": {
            "nodes": nodes, "pageInfo": {"hasNextPage": true, "endCursor": cursor}
        }}}))
    };
    let transport = SequenceTransport::new(vec![
        page("page1", vec![branch_pr(20, "foundation", "ui")]),
        page(
            "page2",
            vec![
                branch_pr(90, "main", "foundation"),
                branch_pr(5, "ui", "detail"),
            ],
        ),
        page("page3", vec![branch_pr(20, "main", "ui")]),
        page("page1", vec![branch_pr(5, "ui", "detail")]),
    ]);
    let cfg = cfg();
    let first = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg).unwrap();
    assert!(first.rows[0].stack.is_none());
    let more = fetch_more_board(
        &transport,
        Mode::Authored,
        "acme/widgets",
        "me",
        &cfg,
        &first,
    )
    .unwrap();
    assert!(more.rows.iter().all(|r| r
        .stack
        .as_ref()
        .is_some_and(|s| s.number == 90 && s.size == 3)));
    let retargeted = fetch_more_board(
        &transport,
        Mode::Authored,
        "acme/widgets",
        "me",
        &cfg,
        &more,
    )
    .unwrap();
    assert!(retargeted
        .rows
        .iter()
        .find(|r| r.number == 90)
        .unwrap()
        .stack
        .is_none());
    assert!(retargeted.rows.iter().filter(|r| r.number != 90).all(|r| r
        .stack
        .as_ref()
        .is_some_and(|s| s.number == 20 && s.size == 2)));
    let refreshed = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg).unwrap();
    assert!(refreshed.rows[0].stack.is_none());
}

#[test]
fn available_review_keeps_health_warning() {
    let mut pr: RawPr = serde_json::from_value(base(99)).unwrap();
    pr.mergeable = Some("CONFLICTING".into());
    let row = derive_review_row(
        &pr,
        "acme/widgets",
        "reviewer",
        &cfg(),
        QueueProvenance::Available,
    );
    assert_eq!(row.category, Category::Available);
    assert_eq!(row.note, "⚠️ has conflicts");
}

#[test]
fn semantic_observation_is_stable_across_scope_and_queue_derivations() {
    let mut value = base(120);
    value["id"] = json!("PR_shared");
    value["url"] = json!("https://github.com/acme/widgets/pull/120");
    value["repository"] = json!({"nameWithOwner": "acme/widgets"});
    value["author"] = json!({"login": "alice"});
    value["updatedAt"] = json!("2026-09-11T10:00:00Z");
    value["headRefOid"] = json!("head-2");
    value["reviewRequests"] = json!({
        "totalCount": 1,
        "nodes": [{"requestedReviewer": {"__typename": "User", "login": "me"}}]
    });
    value["reviews"]["nodes"] = json!([
        {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z"},
        {"author": {"login": "bob"}, "state": "COMMENTED", "submittedAt": "2026-09-09T10:00:00Z"}
    ]);
    value["latestReview"] = json!({"nodes": [{
        "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z", "commit": {"oid": "head-1"}
    }]});
    let raw: RawPr = serde_json::from_value(value).unwrap();
    let involving = derive_involving_row(&raw, "", "me", &cfg());
    let review = derive_review_row(
        &raw,
        "acme/widgets",
        "me",
        &cfg(),
        QueueProvenance::Requested,
    );
    assert_ne!(involving.category, review.category);
    assert_eq!(
        crate::attention::Observation::from_row(&involving),
        crate::attention::Observation::from_row(&review)
    );
}

#[test]
fn the_review_note_counts_the_commits_since_your_review_from_the_commit_list() {
    let with_history = |oids: &[&str], total: usize, reviewed: &str| {
        let mut value = base(122);
        value["author"] = json!({"login": "alice"});
        value["headRefOid"] = json!(oids[oids.len() - 1]);
        value["history"] = json!({
            "totalCount": total,
            "nodes": oids.iter().map(|oid| json!({"commit": {"oid": oid}})).collect::<Vec<_>>()
        });
        value["latestReview"] = json!({"nodes": [{
            "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z", "commit": {"oid": reviewed}
        }]});
        value["reviews"]["nodes"] = json!([
            {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z"}
        ]);
        derive_one(value, Mode::Review)
    };
    // Three commits after the one you reviewed.
    let row = with_history(&["a", "b", "c", "d", "e"], 5, "b");
    assert_eq!(
        row.commits_since_review,
        Some(CommitsSinceReview {
            count: 3,
            lower_bound: false
        })
    );
    assert_eq!(
        row.note,
        "3 new commits since your review · ✅ you approved"
    );
    assert_eq!(
        with_history(&["a", "b"], 2, "a").note,
        "1 new commit since your review · ✅ you approved"
    );
    // The reviewed commit is older than the window: a lower bound.
    let row = with_history(&["c", "d", "e"], 9, "a");
    assert_eq!(
        row.commits_since_review,
        Some(CommitsSinceReview {
            count: 3,
            lower_bound: true
        })
    );
    assert_eq!(
        row.note,
        "3+ new commits since your review · ✅ you approved"
    );
    // Rewritten by a rebase: every commit in the list is new, exactly.
    assert_eq!(
        with_history(&["x", "y"], 2, "a").commits_since_review,
        Some(CommitsSinceReview {
            count: 2,
            lower_bound: false
        })
    );
    // Reviewed at the head: nothing since, and no re-review wording.
    let row = with_history(&["a", "b"], 2, "b");
    assert_eq!(row.commits_since_review, None);
    assert_eq!(row.note, "✅ you approved");
}

#[test]
fn review_note_reports_new_head_without_fabricating_commit_count() {
    let mut value = base(121);
    value["author"] = json!({"login": "alice"});
    value["headRefOid"] = json!("current-head");
    value["latestReview"] = json!({"nodes": [{
        "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z", "commit": {"oid": "reviewed-head"}
    }]});
    value["reviews"]["nodes"] = json!([
        {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-09-10T10:00:00Z"}
    ]);
    let row = derive_one(value, Mode::Review);
    assert_eq!(row.note, "new commits since your review · ✅ you approved");
    assert!(!row.note.chars().any(|character| character.is_ascii_digit()));
}

#[test]
fn a_missing_repository_is_an_error_and_a_missing_tracked_pr_is_inaccessible() {
    struct Scoped;
    impl GithubTransport for Scoped {
        fn graphql(
            &self,
            _query: &str,
            _variables: &[(&str, &str)],
        ) -> Result<serde_json::Value, GhError> {
            unreachable!("tracked ids are always requested here")
        }
        fn graphql_with_ids(
            &self,
            query: &str,
            variables: &[(&str, &str)],
            ids: &[String],
        ) -> Result<serde_json::Value, GhError> {
            assert!(query.contains("scopeRepository: repository("));
            assert_eq!(ids, ["PR_gone"]);
            let found = variables.contains(&("scopeName", "widgets"));
            assert!(variables.contains(&("scopeOwner", "acme")));
            let mut errors = vec![json!({"type": "NOT_FOUND", "path": ["tracked", 0],
                    "message": "Could not resolve to a node with the global id of 'PR_gone'."})];
            if !found {
                errors.push(json!({"type": "NOT_FOUND", "path": ["scopeRepository"],
                        "message": "Could not resolve to a Repository with the name 'acme/nope'."}));
            }
            Ok(json!({
                "data": {
                    "scopeRepository": if found { json!({"nameWithOwner": "acme/widgets"}) } else { json!(null) },
                    "search": {"pageInfo": {"hasNextPage": false}, "nodes": []},
                    "tracked": [null],
                    "rateLimit": null
                },
                "errors": errors
            }))
        }
    }
    let tracked = ["PR_gone".to_owned()];
    let scope = BoardScope::Repository("acme/widgets".into());
    let fetched = fetch_board_scoped_with_tracked(
        &Scoped,
        Mode::Authored,
        &scope,
        "me",
        &cfg(),
        Tracked::rows(&tracked),
        false,
    )
    .unwrap();
    assert_eq!(fetched.tracked.len(), 1);
    assert_eq!(fetched.tracked[0].status, TrackedPrStatus::Inaccessible);

    let scope = BoardScope::Repository("acme/nope".into());
    let error = fetch_board_scoped_with_tracked(
        &Scoped,
        Mode::Review,
        &scope,
        "me",
        &cfg(),
        Tracked::rows(&tracked),
        false,
    )
    .unwrap_err();
    assert_eq!(error, GhError::RepositoryNotFound("acme/nope".into()));
    assert_eq!(
        error.to_string(),
        "repository acme/nope not found, or the gh account can't access it"
    );
}

#[test]
fn repository_identity_survives_alias_dedup_and_page_merges() {
    let make = |repo: &str, id: &str| {
        let mut v = base(42);
        v["id"] = json!(id);
        v["repository"] = json!({"nameWithOwner": repo});
        v["url"] = json!(format!("https://github.com/{repo}/pull/42"));
        v["author"] = json!({"login": "alice"});
        v["reviewRequests"] = json!({"totalCount":0,"nodes":[]});
        v
    };
    let a = make("acme/one", "PR_a");
    let b = make("acme/two", "PR_b");
    let body = json!({"data": {
        "requested": {"nodes": [a.clone()]},
        "available": {"nodes": [a.clone(), b.clone()]}
    }});
    let fetched = fetch_board(
        &FakeTransport(body),
        Mode::Review,
        "ignored/repo",
        "me",
        &cfg(),
    )
    .unwrap();
    assert_eq!(fetched.rows.len(), 2);
    assert_eq!(fetched.rows[0].repo, "acme/one");
    assert_eq!(fetched.rows[1].url, "https://github.com/acme/two/pull/42");
    let a: RawPr = serde_json::from_value(a).unwrap();
    let mut b: RawPr = serde_json::from_value(b).unwrap();
    let mut authored = derive_rows(
        std::slice::from_ref(&a),
        Mode::Authored,
        "ignored/repo",
        "me",
        &cfg(),
    );
    merge_authored(&mut authored, &[b.clone()], "ignored/repo", "me", &cfg());
    assert_eq!(authored.len(), 2);
    b.title = "changed title".into();
    merge_authored(&mut authored, &[b.clone()], "ignored/repo", "me", &cfg());
    assert_eq!(authored.len(), 2);
    assert_eq!(
        authored.iter().find(|r| r.id == "PR_b").unwrap().title,
        "changed title"
    );
    let mut review = fetched.rows;
    merge_review(&mut review, &[b], &[a], "ignored/repo", "me", &cfg());
    assert_eq!(review.len(), 2);
    assert!(review
        .iter()
        .all(|r| r.queue_provenance == Some(QueueProvenance::Requested)));
}

#[test]
fn observation_fields_use_canonical_data_and_latest_review_alias() {
    let mut v = base(42);
    v["id"] = json!("PR_42");
    v["repository"] = json!({"nameWithOwner": "acme/actual"});
    v["updatedAt"] = json!("2026-09-11T10:00:00Z");
    v["headRefOid"] = json!("new-head");
    v["latestReview"] = json!({"nodes": [{"state":"APPROVED", "submittedAt":"2026-09-10T10:00:00Z", "commit":{"oid":"reviewed-head"}}]});
    // Your reply in a thread on your own PR is a review to GitHub, not a
    // commit you reviewed: the observation never reports "You reviewed".
    let own = derive_one(v.clone(), Mode::Authored);
    assert_eq!(own.reviewed_oid, None);
    assert_eq!(own.reviewed_at, None);
    assert_eq!(
        crate::attention::Observation::from_row(&own)
            .semantic
            .reviewed_at,
        None
    );
    v["author"] = json!({"login": "alice"});
    let row = derive_one(v.clone(), Mode::Review);
    assert_eq!(row.repo, "acme/actual");
    assert_eq!(row.url, "https://github.com/acme/actual/pull/42");
    assert_eq!(row.updated_at.as_deref(), Some("2026-09-11T10:00:00Z"));
    assert_eq!(row.head_oid.as_deref(), Some("new-head"));
    assert_eq!(row.reviewed_oid.as_deref(), Some("reviewed-head"));
    assert_eq!(row.reviewed_at.as_deref(), Some("2026-09-10T10:00:00Z"));
    v["latestReview"]["nodes"][0]["commit"] = json!(null);
    assert_eq!(derive_one(v.clone(), Mode::Review).reviewed_oid, None);
    v["latestReview"]["nodes"][0]["commit"] = json!({"oid":"dismissed-head"});
    v["latestReview"]["nodes"][0]["state"] = json!("DISMISSED");
    assert_eq!(derive_one(v, Mode::Review).reviewed_oid, None);
}

#[test]
fn authored_only_narrows_the_all_repositories_search_to_your_prs() {
    struct Searches(Mutex<Vec<String>>);
    impl GithubTransport for Searches {
        fn graphql(
            &self,
            _query: &str,
            variables: &[(&str, &str)],
        ) -> Result<serde_json::Value, GhError> {
            let q = variables.iter().find(|(key, _)| *key == "q").unwrap().1;
            self.0.lock().unwrap().push(q.to_owned());
            Ok(json!({"data": {
                "search": {"pageInfo": {"hasNextPage": false}, "nodes": []},
                "rateLimit": null
            }}))
        }
    }
    let searches = Searches(Mutex::new(Vec::new()));
    let all = BoardScope::AllRepositories;
    let mut config = cfg();
    fetch_board_scoped(&searches, Mode::Authored, &all, "me", &config).unwrap();
    config.authored_only = true;
    fetch_board_scoped(&searches, Mode::Authored, &all, "me", &config).unwrap();
    let repo = BoardScope::Repository("acme/widgets".into());
    fetch_board_scoped(&searches, Mode::Authored, &repo, "me", &config).unwrap();
    assert_eq!(
        *searches.0.lock().unwrap(),
        [
            "is:pr is:open involves:me sort:updated-desc",
            "is:pr is:open author:me sort:updated-desc",
            "repo:acme/widgets is:pr is:open author:me",
        ]
    );
}

/// Records every search string and answers with `pages` in turn.
struct AllOpenSearches {
    seen: Mutex<Vec<(String, Option<String>)>>,
    requested: Mutex<Vec<String>>,
    pages: Mutex<VecDeque<serde_json::Value>>,
}

impl AllOpenSearches {
    fn new(pages: Vec<serde_json::Value>) -> Self {
        Self {
            seen: Mutex::new(Vec::new()),
            requested: Mutex::new(Vec::new()),
            pages: Mutex::new(pages.into()),
        }
    }

    fn answer(&self, variables: &[(&str, &str)]) -> serde_json::Value {
        let get = |name: &str| {
            variables
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        if let Some(requested) = get("requested") {
            self.requested.lock().unwrap().push(requested);
        }
        self.seen
            .lock()
            .unwrap()
            .push((get("q").unwrap(), get("after")));
        self.pages.lock().unwrap().pop_front().unwrap()
    }
}

impl GithubTransport for AllOpenSearches {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        assert!(
            query.contains("issueCount"),
            "the count comes with the page"
        );
        Ok(self.answer(variables))
    }
}

fn all_open_page(
    nodes: Vec<serde_json::Value>,
    count: u64,
    next: Option<&str>,
) -> serde_json::Value {
    json!({"data": {
        "scopeRepository": {"nameWithOwner": "acme/widgets"},
        "search": {
            "issueCount": count,
            "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
            "nodes": nodes
        },
        "rateLimit": null
    }})
}

fn someone_elses(number: u64, author: &str, updated: &str) -> serde_json::Value {
    let mut v = base(number);
    v["id"] = json!(format!("PR_{number}"));
    v["author"] = json!({"login": author});
    v["updatedAt"] = json!(updated);
    v
}

#[test]
fn all_open_searches_one_repository_by_last_update_and_counts_what_is_not_loaded() {
    let transport = AllOpenSearches::new(vec![
        all_open_page(
            vec![someone_elses(7, "alice", "2026-09-20T10:00:00Z")],
            412,
            Some("c1"),
        ),
        all_open_page(
            vec![someone_elses(5, "bob", "2026-09-19T10:00:00Z")],
            412,
            None,
        ),
    ]);
    let first = fetch_all_open(
        &transport,
        "acme/widgets",
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap();
    assert_eq!(first.total, Some(412));
    assert!(first.truncated);
    assert!(first.pagination.can_load_more(Mode::AllOpen));

    let more = fetch_more_board(
        &transport,
        Mode::AllOpen,
        "acme/widgets",
        "me",
        &cfg(),
        &first,
    )
    .unwrap();
    assert_eq!(
        more.rows.iter().map(|row| row.number).collect::<Vec<_>>(),
        [7, 5],
        "a later page lands below the rows already shown"
    );
    assert!(!more.truncated);
    assert!(!more.pagination.can_load_more(Mode::AllOpen));
    let search = "repo:acme/widgets is:pr is:open sort:updated-desc";
    assert_eq!(
        *transport.seen.lock().unwrap(),
        [
            (search.to_owned(), None),
            (search.to_owned(), Some("c1".to_owned())),
        ]
    );
}

#[test]
fn all_open_sends_label_and_author_chips_to_github_and_pages_the_same_search() {
    use crate::search::{FilterChip, Qualifier};
    let filter = RemoteFilter::from_chips(&[
        FilterChip::new(Qualifier::Label, "Needs Review"),
        FilterChip::new(Qualifier::Author, "Alice"),
    ]);
    let transport = AllOpenSearches::new(vec![
        all_open_page(Vec::new(), 90, Some("c1")),
        all_open_page(Vec::new(), 90, None),
    ]);
    let first = fetch_all_open(
        &transport,
        "acme/widgets",
        "me",
        &cfg(),
        &filter,
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap();
    // A filter change is a new search; the cursor it hands out belongs to
    // this one, so Load more repeats it word for word.
    fetch_more_board(
        &transport,
        Mode::AllOpen,
        "acme/widgets",
        "me",
        &cfg(),
        &first,
    )
    .unwrap();
    let search = "repo:acme/widgets is:pr is:open sort:updated-desc \
                      label:\"needs review\" author:alice author:app/alice";
    let seen = transport.seen.lock().unwrap();
    assert_eq!(seen[0].0, search);
    assert_eq!(seen[1], (search.to_owned(), Some("c1".to_owned())));
    assert_eq!(
        *transport.requested.lock().unwrap(),
        [search_string(Mode::Review, "acme/widgets", "me")],
        "page one asks the review queue's own question, unfiltered; Load more does not"
    );
}

#[test]
fn a_later_page_reads_review_requests_from_page_one() {
    let mut first = all_open_page(
        vec![someone_elses(7, "alice", "2026-09-20T10:00:00Z")],
        2,
        Some("c1"),
    );
    first["data"]["requested"] = json!({"nodes": [{"id": "PR_5"}]});
    let transport = AllOpenSearches::new(vec![
        first,
        all_open_page(
            vec![someone_elses(5, "bob", "2026-09-19T10:00:00Z")],
            2,
            None,
        ),
    ]);
    let page = fetch_all_open(
        &transport,
        "acme/widgets",
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap();
    let more = fetch_more_board(
        &transport,
        Mode::AllOpen,
        "acme/widgets",
        "me",
        &cfg(),
        &page,
    )
    .unwrap();
    let bobs = more.rows.iter().find(|row| row.number == 5).unwrap();
    assert_eq!(bobs.category, Category::Todo);
}

#[test]
fn all_open_asks_for_a_repository_rather_than_searching_everything() {
    let error = fetch_board_scoped(
        &SequenceTransport::new(Vec::new()),
        Mode::AllOpen,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .unwrap_err();
    assert_eq!(error, GhError::NeedsRepository);
    assert_eq!(
        error.to_string(),
        "Pick a repository to see all of its open PRs."
    );
}

#[test]
fn all_open_rows_read_as_yours_as_asked_of_you_or_in_the_authors_name() {
    let mut mine = base(1);
    mine["id"] = json!("mine");
    mine["updatedAt"] = json!("2026-09-18T10:00:00Z");
    let mut asks_me = someone_elses(2, "alice", "2026-09-19T10:00:00Z");
    asks_me["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": "Me"}}
    ]});
    let mut asks_a_team = someone_elses(3, "bob", "2026-09-20T10:00:00Z");
    asks_a_team["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "Team", "slug": "platform"}}
    ]});
    asks_a_team["mergeable"] = json!("CONFLICTING");
    let mut draft = someone_elses(4, "carol", "2026-09-21T10:00:00Z");
    draft["isDraft"] = json!(true);
    draft["reviewRequests"] = asks_me["reviewRequests"].clone();

    let prs = [pr(mine), pr(asks_me), pr(asks_a_team), pr(draft)];
    let rows = derive_rows(&prs, Mode::AllOpen, "acme/widgets", "me", &cfg());
    assert_eq!(
        rows.iter().map(|row| row.number).collect::<Vec<_>>(),
        [4, 3, 2, 1],
        "most recently updated first, as GitHub sorted them"
    );
    let by_number = |n: u64| rows.iter().find(|row| row.number == n).unwrap();
    assert_eq!(by_number(1).note, "⚠️ no reviewers — assign alice + bob");
    assert_eq!(by_number(2).category, Category::Todo);
    assert_eq!(by_number(2).note, "🔵 needs your review");
    let team = by_number(3);
    assert_ne!(
        team.category,
        Category::Todo,
        "unless the review queue's search says a team of yours was asked"
    );
    assert_eq!(
        team.note, "merge conflict — waits on its author",
        "the Author column already says whose it is"
    );
    assert_eq!(
        team.category,
        Category::Await,
        "someone else's conflict is theirs to fix, not yours to act on"
    );
    assert!(
        team.blockers.is_empty(),
        "someone else's conflict is not your blocker"
    );
    assert_eq!(by_number(4).category, Category::Draft);
    let need_you = |rows: &[BoardRow]| {
        rows.iter()
            .filter(|row| crate::status::row_needs_you(row))
            .count()
    };
    assert_eq!(
        need_you(&rows),
        2,
        "your own PR with no reviewers and the review asked of you; bob's conflict is his"
    );

    // The review queue's `review-requested:` search counts your teams;
    // what it returns is "Requested from you" in All open too.
    let rows = derive_all_open_rows(&prs, "acme/widgets", "me", &cfg(), &["PR_3".into()]);
    let team = rows.iter().find(|row| row.number == 3).unwrap();
    assert_eq!(team.category, Category::Todo);
    assert_eq!(team.queue_provenance, Some(QueueProvenance::Requested));
    assert_eq!(
        need_you(&rows),
        3,
        "your own PR, the review asked of you by name, and your team's"
    );
}

/// Your own review is not in `review_state`, and GitHub drops your
/// request once you review, so a teammate's PR that only you reviewed
/// reads as nobody asked and nobody reviewed. It stays under Awaiting
/// review rather than Available to review ("no review yet").
#[test]
fn a_teammates_pr_you_reviewed_is_not_available_to_review() {
    let unasked = someone_elses(1, "alice", "2026-09-19T10:00:00Z");
    let mut reviewed = someone_elses(2, "alice", "2026-09-20T10:00:00Z");
    reviewed["reviews"]["nodes"] = json!([
        {"author": {"login": "me"}, "state": "APPROVED", "submittedAt": "2026-09-20T09:00:00Z"}
    ]);
    let prs = [pr(unasked), pr(reviewed)];
    for (mode, rows) in [
        (
            Mode::AllOpen,
            derive_all_open_rows(&prs, "acme/widgets", "me", &cfg(), &[]),
        ),
        (
            Mode::Authored,
            derive_involving_rows(&prs, "acme/widgets", "me", &cfg()),
        ),
    ] {
        let by_number = |n: u64| rows.iter().find(|row| row.number == n).unwrap();
        let reviewed = by_number(2);
        assert_eq!(
            (reviewed.review_state, reviewed.my_review.clone()),
            (ReviewState::None, Some(ReviewVerdict::Approved)),
            "{mode:?}"
        );
        assert!(
            !crate::layout::is_available_section(mode, reviewed),
            "{mode:?}"
        );
        assert!(
            crate::layout::is_available_section(mode, by_number(1)),
            "{mode:?}"
        );
    }
}

#[test]
fn global_involving_rows_keep_own_notes_and_describe_other_authors() {
    let mut mine = base(1);
    mine["id"] = json!("mine");
    mine["repository"] = json!({"nameWithOwner":"acme/one"});
    let mut theirs = base(2);
    theirs["id"] = json!("theirs");
    theirs["repository"] = json!({"nameWithOwner":"acme/two"});
    theirs["author"] = json!({"login":"alice"});
    theirs["mergeable"] = json!("CONFLICTING");
    theirs["commits"]["nodes"] = json!([{"commit":{"statusCheckRollup":{"state":"FAILURE"}}}]);

    let rows = derive_involving_rows(&[pr(mine), pr(theirs)], "", "me", &BoardConfig::default());
    let mine = rows.iter().find(|row| row.id == "mine").unwrap();
    assert_eq!(mine.note, "⚠️ no reviewers");
    let theirs = rows.iter().find(|row| row.id == "theirs").unwrap();
    assert_eq!(theirs.repo, "acme/two");
    assert_eq!(theirs.note, "alice's PR · merge conflict · CI failing");
    assert!(!theirs.note.contains("rebase"));
    assert!(theirs.blockers.is_empty());
}

#[test]
fn unknown_mergeability_keeps_the_last_known_conflict_and_rederives() {
    let mut known = base(1);
    known["id"] = json!("mine");
    known["mergeable"] = json!("CONFLICTING");
    let conflicted = derive_one(known.clone(), Mode::Authored);
    assert!(conflicted.conflict && !conflicted.mergeable_unknown);

    let mut recomputing = known.clone();
    recomputing["mergeable"] = json!("UNKNOWN");
    let derive = |v: &serde_json::Value| {
        derive_rows(
            &[pr(v.clone())],
            Mode::Authored,
            "acme/widgets",
            "me",
            &cfg(),
        )
    };
    let mut rows = derive(&recomputing);
    assert!(rows[0].mergeable_unknown && !rows[0].conflict);
    let last = |id: &str| (id == "mine").then_some(true);
    assert_eq!(
        carry_forward_conflicts(&mut rows, last, Mode::Authored, "me", &cfg()),
        1
    );
    assert!(rows[0].conflict);
    assert_eq!(rows[0].category, conflicted.category);
    assert_eq!(rows[0].blockers, conflicted.blockers);
    assert_eq!(rows[0].note, conflicted.note);

    // Last known mergeable, no memory, or a value GitHub did report: untouched.
    let mut rows = derive(&recomputing);
    assert_eq!(
        carry_forward_conflicts(&mut rows, |_| Some(false), Mode::Authored, "me", &cfg()),
        0
    );
    assert_eq!(
        carry_forward_conflicts(&mut rows, |_| None, Mode::Authored, "me", &cfg()),
        0
    );
    let mut clean = known.clone();
    clean["mergeable"] = json!("MERGEABLE");
    let mut rows = derive(&clean);
    assert_eq!(
        carry_forward_conflicts(&mut rows, last, Mode::Authored, "me", &cfg()),
        0
    );
    assert!(!rows[0].conflict);
    let mut absent = known.clone();
    absent["mergeable"] = serde_json::Value::Null;
    assert!(derive(&absent)[0].mergeable_unknown);

    // Someone else's PR in the involving view keeps its status Note.
    let mut theirs = known.clone();
    theirs["author"] = json!({"login": "alice"});
    let expected = derive_involving_rows(&[pr(theirs.clone())], "acme/widgets", "me", &cfg());
    theirs["mergeable"] = json!("UNKNOWN");
    let mut rows = derive_involving_rows(&[pr(theirs)], "acme/widgets", "me", &cfg());
    carry_forward_conflicts(&mut rows, last, Mode::Authored, "me", &cfg());
    assert_eq!(rows[0].note, expected[0].note);
    assert_eq!(rows[0].category, expected[0].category);
    assert!(rows[0].blockers.is_empty());

    // Review queue Notes mention the conflict again.
    let mut review = known.clone();
    review["author"] = json!({"login": "alice"});
    let expected = derive_one(review.clone(), Mode::Review);
    review["mergeable"] = json!("UNKNOWN");
    let mut rows = derive_rows(&[pr(review)], Mode::Review, "acme/widgets", "me", &cfg());
    carry_forward_conflicts(&mut rows, last, Mode::Review, "me", &cfg());
    assert_eq!(rows[0].note, expected.note);
}

#[test]
fn settings_comparison_tracks_reviewers_and_issue_rule_content() {
    let mut first = BoardConfig::default();
    let mut second = first.clone();
    assert_eq!(first, second);
    second.default_reviewers.push("alex".into());
    assert_ne!(first, second);
    first = second.clone();
    first.issue_link = Some(IssueLinkRule::new("DEMO-[0-9]+", "https://example.com/{id}").unwrap());
    second.issue_link =
        Some(IssueLinkRule::new("DEMO-[0-9]+", "https://example.com/{id}").unwrap());
    assert_eq!(first, second);
    second.issue_link =
        Some(IssueLinkRule::new("TASK-[0-9]+", "https://example.com/{id}").unwrap());
    assert_ne!(first, second);
    second.issue_link =
        Some(IssueLinkRule::new("DEMO-[0-9]+", "https://other.example/{id}").unwrap());
    assert_ne!(first, second);
}

/// Answers only searches of [`SMALL_PAGE_SIZE`] rows, the way GitHub
/// answered "Involving me" on 2026-09-29: a full page timed out.
struct GivesUpOnFullPages(Mutex<Vec<String>>);

impl GithubTransport for GivesUpOnFullPages {
    fn graphql(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.0.lock().unwrap().push(query.to_owned());
        if query.contains(&format!("first:{PAGE_SIZE}")) {
            return Err(GhError::Http {
                status: 502,
                message: "gh: HTTP 502".into(),
            });
        }
        Ok(json!({"data": {
            "search": {
                "issueCount": 101,
                "pageInfo": {"hasNextPage": true, "endCursor": "c1"},
                "nodes": [base(1)]
            },
            "rateLimit": null
        }}))
    }
}

#[test]
fn a_page_github_gives_up_on_is_asked_again_with_fewer_rows_and_the_view_remembers() {
    let transport = GivesUpOnFullPages(Mutex::new(Vec::new()));
    let all = BoardScope::AllRepositories;
    let first = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Authored,
        &all,
        "me",
        &cfg(),
        Tracked::default(),
        false,
    )
    .unwrap();
    assert!(first.pagination.small_pages());
    assert_eq!(first.rows.len(), 1);
    let asked = std::mem::take(&mut *transport.0.lock().unwrap());
    assert_eq!(asked.len(), 2, "one full page, then one small page");
    assert!(asked[0].contains("first:60") && asked[1].contains("first:30"));

    // The next refresh of the same view asks for the small page at once,
    // and so does Load more.
    let again = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Authored,
        &all,
        "me",
        &cfg(),
        Tracked::default(),
        true,
    )
    .unwrap();
    assert!(again.pagination.small_pages());
    let more =
        fetch_more_board_scoped(&transport, Mode::Authored, &all, "me", &cfg(), &again).unwrap();
    assert!(more.pagination.small_pages());
    let asked = std::mem::take(&mut *transport.0.lock().unwrap());
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|query| query.contains("first:30")));
}

/// Records each request's tracked ids and query; gives up on full pages.
struct FollowsPrs(Mutex<Vec<(String, Vec<String>)>>);

impl GithubTransport for FollowsPrs {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        self.0
            .lock()
            .unwrap()
            .push((query.to_owned(), ids.to_vec()));
        if query.contains(&format!("first:{PAGE_SIZE}")) {
            return Err(GhError::Http {
                status: 502,
                message: "gh: HTTP 502".into(),
            });
        }
        let status_count = query.matches("\"PR_").count();
        let mut followed = base(7);
        followed["id"] = json!(ids.first().cloned().unwrap_or_default());
        Ok(json!({"data": {
            "search": {"pageInfo": {"hasNextPage": false}, "nodes": [base(1)]},
            "tracked": ids.iter().map(|_| followed.clone()).collect::<Vec<_>>(),
            "trackedStatus": (0..status_count).map(|index| match index {
                0 => json!({"id": "PR_s0", "state": "MERGED", "merged": true}),
                1 => json!({"id": "PR_s1", "state": "CLOSED", "merged": false}),
                2 => json!(null),
                _ => json!({"id": "PR_sn", "state": "OPEN", "merged": false}),
            }).collect::<Vec<_>>(),
            "rateLimit": null
        }}))
    }
}

#[test]
fn followed_prs_on_the_board_are_asked_for_their_state_only() {
    let rows: Vec<String> = (0..20).map(|n| format!("PR_r{n}")).collect();
    let status: Vec<String> = ["PR_s0", "PR_s1", "PR_s2"].map(String::from).to_vec();
    let transport = FollowsPrs(Mutex::new(Vec::new()));
    let fetched = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        Tracked {
            rows: &rows,
            status: &status,
        },
        false,
    )
    .unwrap();
    let asked = std::mem::take(&mut *transport.0.lock().unwrap());
    assert_eq!(asked.len(), 2, "a full page, then the 30-row retry");
    let (full_query, full_ids) = &asked[0];
    assert_eq!(full_ids, &rows, "the full page follows every row");
    assert!(full_query.contains("trackedStatus: nodes(ids:[\"PR_s0\",\"PR_s1\",\"PR_s2\"])"));
    assert!(full_query.contains("...TrackedPr"));

    // The retry keeps the first rows in full and asks the rest for their
    // state, after the ones that were state-only already.
    let (small_query, small_ids) = &asked[1];
    assert_eq!(small_ids, &rows[..SMALL_PAGE_TRACKED_ROWS]);
    let mut expected = status.clone();
    expected.extend_from_slice(&rows[SMALL_PAGE_TRACKED_ROWS..]);
    let listed = expected
        .iter()
        .map(|id| format!("\"{id}\""))
        .collect::<Vec<_>>()
        .join(",");
    assert!(small_query.contains(&format!("trackedStatus: nodes(ids:[{listed}])")));

    // Full rows first, then the states in request order; a node GitHub
    // did not return reads as inaccessible.
    assert_eq!(fetched.tracked.len(), rows.len() + status.len());
    assert!(fetched.tracked[..SMALL_PAGE_TRACKED_ROWS]
        .iter()
        .all(|tracked| tracked.row.is_some()));
    let states: Vec<_> = fetched.tracked[SMALL_PAGE_TRACKED_ROWS..]
        .iter()
        .map(|tracked| {
            (
                tracked.pr_id.as_str(),
                tracked.status,
                tracked.row.is_some(),
            )
        })
        .collect();
    assert_eq!(states[0], ("PR_s0", TrackedPrStatus::Merged, false));
    assert_eq!(states[1], ("PR_s1", TrackedPrStatus::Closed, false));
    assert_eq!(states[2], ("PR_s2", TrackedPrStatus::Inaccessible, false));
    assert_eq!(states[3].1, TrackedPrStatus::Open);
}

#[test]
fn a_followed_id_that_is_not_a_node_id_is_refused_before_any_request() {
    let transport = FollowsPrs(Mutex::new(Vec::new()));
    let bad = ["PR_ok".to_owned(), "x\"]){ viewer { login } }".to_owned()];
    let error = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        Tracked {
            rows: &[],
            status: &bad,
        },
        true,
    )
    .unwrap_err();
    assert!(matches!(error, GhError::Parse(_)), "{error:?}");
    assert!(transport.0.lock().unwrap().is_empty());
}

#[test]
fn only_github_giving_up_asks_again() {
    // Refused, signed out, or a network failure: one request, same error.
    for error in [
        GhError::NotAuthenticated,
        GhError::Network("could not resolve host".into()),
        GhError::Timeout("gh timed out after 60s — killed".into()),
    ] {
        let transport = SequenceTransport::new(vec![Err(error.clone())]);
        let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg());
        assert!(fetched.is_err(), "{error:?}");
        assert!(transport.0.lock().unwrap().is_empty());
    }
    // A small page that also fails is sent once more unchanged, then once
    // at 15 rows (Oliver, 2026-12-10); that refusal is the failure, with
    // core's sentence. No fifth try.
    let transport = SequenceTransport::new(vec![
        Err(GhError::Http {
            status: 502,
            message: "gh: HTTP 502".into(),
        }),
        Err(GhError::GraphqlErrors(vec![
            "Something went wrong while executing your query. This may be the result of a timeout"
                .into(),
        ])),
        Err(GhError::Http {
            status: 504,
            message: "gh: HTTP 504".into(),
        }),
        Err(GhError::Http {
            status: 502,
            message: "gh: HTTP 502".into(),
        }),
    ]);
    let error = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap_err();
    assert!(error.is_query_timeout());
    assert_eq!(error.to_string(), crate::status::query_timeout_text());
    assert!(transport.0.lock().unwrap().is_empty());
}

/// The all-repositories Review queue: two requests in order, followed PRs on
/// the first, the second's rows deduplicated against the first's, and a
/// small page GitHub gives up on sent once more before the refresh fails.
struct SplitReviewQueue {
    asked: Mutex<Vec<(String, Vec<String>)>>,
    /// How many times the available request still fails before answering.
    available_failures: Mutex<u8>,
}

impl GithubTransport for SplitReviewQueue {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        self.asked
            .lock()
            .unwrap()
            .push((query.to_owned(), ids.to_vec()));
        if query.contains(&format!("first:{PAGE_SIZE}")) {
            return Err(GhError::Http {
                status: 502,
                message: "gh: HTTP 502".into(),
            });
        }
        if query.contains("available: search") {
            let mut failures = self.available_failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(GhError::Http {
                    status: 504,
                    message: "gh: HTTP 504".into(),
                });
            }
            // One PR the requested search returned too, and one nobody is
            // asked to review.
            let mut duplicate = base(1);
            duplicate["author"] = json!({"login": "alice"});
            duplicate["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
            let mut fresh = base(2);
            fresh["author"] = json!({"login": "alice"});
            fresh["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
            return Ok(json!({"data": {
                "available": {"pageInfo": {"hasNextPage": false}, "nodes": [duplicate, fresh]},
                "rateLimit": {"limit": 5000, "cost": 2, "remaining": 4990, "resetAt": "2026-10-07T13:00:00Z"}
            }}));
        }
        assert!(query.contains("requested: search"));
        let mut requested = base(1);
        requested["author"] = json!({"login": "alice"});
        requested["reviewRequests"] =
            json!({"totalCount": 1, "nodes": [{"requestedReviewer": {"login": "me"}}]});
        let mut followed = base(7);
        followed["id"] = json!(ids.first().cloned().unwrap_or_default());
        Ok(json!({"data": {
            "requested": {"pageInfo": {"hasNextPage": false}, "nodes": [requested]},
            "tracked": ids.iter().map(|_| followed.clone()).collect::<Vec<_>>(),
            "rateLimit": {"limit": 5000, "cost": 3, "remaining": 4993, "resetAt": "2026-10-07T13:00:00Z"}
        }}))
    }
}

#[test]
fn the_all_repositories_review_queue_is_two_requests_and_a_small_one_is_resent_once() {
    let rows = vec!["PR_followed".to_owned()];
    let transport = SplitReviewQueue {
        asked: Mutex::new(Vec::new()),
        available_failures: Mutex::new(1),
    };
    let fetched = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        Tracked {
            rows: &rows,
            status: &[],
        },
        false,
    )
    .unwrap();
    let asked = std::mem::take(&mut *transport.asked.lock().unwrap());
    let shapes: Vec<(&str, usize)> = asked
        .iter()
        .map(|(query, ids)| {
            let alias = if query.contains("requested: search") {
                "requested"
            } else {
                "available"
            };
            let size = if query.contains("first:60") { 60 } else { 30 };
            assert!(query.contains("first:"));
            assert_eq!(
                ids.len(),
                usize::from(alias == "requested"),
                "followed PRs ride on the requested request only"
            );
            (alias, size)
        })
        .collect();
    assert_eq!(
        shapes,
        vec![
            ("requested", 60),
            ("requested", 30),
            ("available", 30),
            ("available", 30),
        ],
        "the full page fails, the small one answers; the available half fails once and is resent"
    );
    assert!(fetched.pagination.small_pages());
    let numbers: Vec<u64> = fetched.rows.iter().map(|row| row.number).collect();
    assert_eq!(numbers, vec![1, 2], "PR 1 once, from the requested search");
    assert!(matches!(
        fetched.rows[0].queue_provenance,
        Some(QueueProvenance::Requested)
    ));
    assert!(matches!(
        fetched.rows[1].queue_provenance,
        Some(QueueProvenance::Available)
    ));
    assert_eq!(fetched.tracked.len(), 1);
    assert_eq!(
        fetched.rate.map(|rate| rate.remaining),
        Some(4990),
        "the later request's budget"
    );
    assert!(!fetched.truncated);

    // Refused twice at 30 rows, the whole operation steps down to 15 rows
    // once (Oliver, 2026-12-10), both halves again, and the view keeps 15.
    let transport = SplitReviewQueue {
        asked: Mutex::new(Vec::new()),
        available_failures: Mutex::new(2),
    };
    let fetched = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        Tracked::default(),
        true,
    )
    .unwrap();
    let sizes: Vec<(bool, bool)> = transport
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|(query, _)| {
            (
                query.contains("requested: search"),
                query.contains(&format!("type:ISSUE, first:{TINY_PAGE_SIZE}")),
            )
        })
        .collect();
    assert_eq!(
        sizes,
        vec![
            (true, false),
            (false, false),
            (false, false),
            (true, true),
            (false, true),
        ]
    );
    assert_eq!(fetched.pagination.pages(), PageSize::Tiny);
    assert_eq!(fetched.rows.len(), 2);

    // Refused at 15 rows too, the available half fails the refresh with
    // core's sentence; the requested half's answer is not the result (a front
    // end may have shown it from `fetch_view_with_progress` meanwhile).
    let transport = SplitReviewQueue {
        asked: Mutex::new(Vec::new()),
        available_failures: Mutex::new(3),
    };
    let error = fetch_board_scoped_with_tracked(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        Tracked::default(),
        true,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), crate::status::query_timeout_text());
    assert_eq!(transport.asked.lock().unwrap().len(), 5);
}

#[test]
fn progress_names_each_request_and_hands_over_the_requested_half_first() {
    let transport = SplitReviewQueue {
        asked: Mutex::new(Vec::new()),
        available_failures: Mutex::new(0),
    };
    let mut events = Vec::new();
    let fetched = fetch_view_with_progress(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Small,
        &mut |event| {
            let asked = transport.asked.lock().unwrap().len();
            events.push((event, asked));
        },
    )
    .unwrap();
    let shape: Vec<String> = events
        .iter()
        .map(|(event, asked)| match event {
            FetchProgress::Step { step, retry } => format!("{step:?} retry={retry} after {asked}"),
            FetchProgress::Rows(board) => {
                let numbers: Vec<u64> = board.rows.iter().map(|row| row.number).collect();
                format!("rows {numbers:?} after {asked}")
            }
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            "ReviewRequested retry=false after 0",
            "rows [1] after 1",
            "ReviewAvailable retry=false after 1",
        ],
        "the requested rows arrive before the second search is sent"
    );
    let numbers: Vec<u64> = fetched.rows.iter().map(|row| row.number).collect();
    assert_eq!(numbers, vec![1, 2]);

    // A full page GitHub gives up on: the step is sent again as a retry.
    let transport = SplitReviewQueue {
        asked: Mutex::new(Vec::new()),
        available_failures: Mutex::new(0),
    };
    let mut steps = Vec::new();
    fetch_view_with_progress(
        &transport,
        Mode::Review,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
        &mut |event| {
            if let FetchProgress::Step { step, retry } = event {
                steps.push((step, retry));
            }
        },
    )
    .unwrap();
    assert_eq!(
        steps,
        vec![
            (FetchStep::ReviewRequested, false),
            (FetchStep::ReviewRequested, true),
            (FetchStep::ReviewAvailable, true),
        ]
    );
}

#[test]
fn a_bots_comment_does_not_answer_a_team_request() {
    let mut v = base(9);
    v["reviewRequests"] = json!({
        "totalCount": 1,
        "nodes": [{"requestedReviewer": {"__typename": "Team", "slug": "platform"}}]
    });
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "Bot", "login": "copilot-pull-request-reviewer"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    let row = derive_one(v.clone(), Mode::Authored);
    assert_eq!(row.review_state, ReviewState::Waiting);
    assert!(
        row.note.contains("team requested, nobody responded"),
        "{}",
        row.note
    );
    // A person's comment is a response.
    v["reviews"]["nodes"][0]["author"] = json!({"__typename": "User", "login": "bob"});
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.review_state, ReviewState::Commented);
    assert!(!row.note.contains("nobody responded"), "{}", row.note);
}

#[test]
fn more_threads_than_the_window_make_the_count_a_lower_bound() {
    let mut v = base(4);
    v["reviewThreads"] = json!({
        "totalCount": 130,
        "nodes": [{"isResolved": false}, {"isResolved": true}, {"isResolved": false}]
    });
    let row = derive_one(v.clone(), Mode::Authored);
    assert_eq!(row.unresolved, 2);
    assert!(row.unresolved_capped);
    assert!(row.note.contains("2+ unresolved comments"), "{}", row.note);
    // Every thread read: the plain count, singular where it is one.
    v["reviewThreads"] = json!({"totalCount": 1, "nodes": [{"isResolved": false}]});
    let row = derive_one(v, Mode::Authored);
    assert!(!row.unresolved_capped);
    assert!(row.note.contains("1 unresolved comment"), "{}", row.note);
    assert!(!row.note.contains("comments"), "{}", row.note);
}

#[test]
fn what_became_of_tracked_prs_is_one_request_without_rows() {
    struct Status;
    impl GithubTransport for Status {
        fn graphql(
            &self,
            _query: &str,
            _variables: &[(&str, &str)],
        ) -> Result<serde_json::Value, GhError> {
            unreachable!("ids go through graphql_with_ids")
        }
        fn graphql_with_ids(
            &self,
            query: &str,
            variables: &[(&str, &str)],
            ids: &[String],
        ) -> Result<serde_json::Value, GhError> {
            assert_eq!(query, TRACKED_STATUS_QUERY);
            assert!(variables.is_empty());
            assert_eq!(ids.len(), 4);
            Ok(json!({"data": {
                "tracked": [
                    {"id": "A", "state": "MERGED", "merged": true},
                    {"id": "B", "state": "CLOSED", "merged": false},
                    {"id": "C", "state": "OPEN", "merged": false},
                    null
                ],
                "rateLimit": {"limit": 5000, "cost": 1, "remaining": 4999, "resetAt": "2026-09-29T12:00:00Z"}
            }}))
        }
    }
    let ids: Vec<String> = ["A", "B", "C", "D"].map(String::from).to_vec();
    let fetched = fetch_tracked_status(&Status, &ids).unwrap();
    let statuses: Vec<_> = fetched
        .tracked
        .iter()
        .map(|tracked| (tracked.pr_id.as_str(), tracked.status))
        .collect();
    assert_eq!(
        statuses,
        [
            ("A", TrackedPrStatus::Merged),
            ("B", TrackedPrStatus::Closed),
            ("C", TrackedPrStatus::Open),
            ("D", TrackedPrStatus::Inaccessible),
        ]
    );
    assert!(fetched.tracked.iter().all(|tracked| tracked.row.is_none()));
    assert_eq!(fetched.rate.map(|rate| rate.cost), Some(1));
    assert!(fetch_tracked_status(&Status, &[])
        .unwrap()
        .tracked
        .is_empty());
}

// ---- whose turn the open threads are on -----------------------------------

fn own_pr_with_threads(number: u64, unresolved: usize) -> serde_json::Value {
    let mut v = base(number);
    v["id"] = json!(format!("PR_{number}"));
    v["reviewRequests"] =
        json!({"totalCount": 1, "nodes": [{"requestedReviewer": {"login": "bob"}}]});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "bob"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    v["reviewThreads"] = json!({
        "totalCount": unresolved,
        "nodes": (0..unresolved).map(|_| json!({"isResolved": false})).collect::<Vec<_>>()
    });
    v
}

#[test]
fn answering_every_open_comment_on_your_pr_hands_the_turn_back() {
    let mut row = derive_one(own_pr_with_threads(1, 2), Mode::Authored);
    assert_eq!(row.category, Category::Action);
    assert!(wants_turns(&row, Mode::Authored, "me"));
    apply_turns(
        &mut row,
        Turns {
            replied: 2,
            returned: 0,
            returned_at: None,
        },
        Mode::Authored,
        "me",
        &cfg(),
    );
    assert_eq!(row.category, Category::Await, "{}", row.note);
    assert_eq!(
        row.note,
        "✅ replied to 2 comments — waiting for the reviewer"
    );
    assert_eq!(row.awaiting_you(), 0);
    assert!(row.blockers.is_empty(), "{:?}", row.blockers);
    assert_eq!(row.unresolved, 2, "the GitHub count stays what it was");
    assert!(!wants_turns(&row, Mode::Authored, "me"), "asked once");
}

#[test]
fn answering_some_comments_leaves_the_rest_on_you() {
    let mut row = derive_one(own_pr_with_threads(2, 3), Mode::Authored);
    apply_turns(
        &mut row,
        Turns {
            replied: 1,
            returned: 0,
            returned_at: None,
        },
        Mode::Authored,
        "me",
        &cfg(),
    );
    assert_eq!(row.category, Category::Action);
    assert_eq!(row.awaiting_you(), 2);
    assert_eq!(row.blockers, vec![Blocker::UnresolvedComments(2)]);
    assert!(row.note.contains("2 unresolved comments"), "{}", row.note);
}

#[test]
fn the_authors_reply_returns_a_reviewed_pr_to_you() {
    let mut v = own_pr_with_threads(3, 1);
    v["author"] = json!({"login": "alice"});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "me"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    v["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let mut row = derive_one(v, Mode::Review);
    assert_eq!(row.category, Category::Done, "{}", row.note);
    assert!(wants_turns(&row, Mode::Review, "me"));
    // Nothing came back yet: the row stays where it was.
    let mut untouched = row.clone();
    apply_turns(&mut untouched, Turns::default(), Mode::Review, "me", &cfg());
    assert_eq!(untouched.category, Category::Done);
    apply_turns(
        &mut row,
        Turns {
            replied: 0,
            returned: 1,
            returned_at: None,
        },
        Mode::Review,
        "me",
        &cfg(),
    );
    assert_eq!(row.category, Category::Todo);
    assert_eq!(
        row.note,
        "🔵 the author replied to your comment — your turn"
    );
}

#[test]
fn the_returned_turn_leads_and_keeps_the_commits_since_your_review() {
    let mut v = own_pr_with_threads(3, 1);
    v["author"] = json!({"login": "alice"});
    v["headRefOid"] = json!("head-2");
    v["history"] = json!({"totalCount": 2, "nodes": [
        {"commit": {"oid": "head-1"}}, {"commit": {"oid": "head-2"}}
    ]});
    v["latestReview"] = json!({"nodes": [{
        "state": "COMMENTED", "submittedAt": "2026-10-07T08:00:00Z", "commit": {"oid": "head-1"}
    }]});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "me"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    v["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let mut row = derive_one(v, Mode::Review);
    assert_eq!(row.category, Category::Done, "{}", row.note);
    assert!(
        row.note.starts_with("1 new commit since your review"),
        "{}",
        row.note
    );
    apply_turns(
        &mut row,
        Turns {
            replied: 0,
            returned: 2,
            returned_at: None,
        },
        Mode::Review,
        "me",
        &cfg(),
    );
    assert_eq!(row.category, Category::Todo);
    let expected =
        "1 new commit since your review · 🔵 the author replied to 2 of your comments — your turn";
    assert_eq!(row.note, expected);
    // A conflict GitHub has not recomputed yet is carried forward without
    // the turn getting lost on the way.
    row.mergeable_unknown = true;
    row.conflict = false;
    let mut rows = vec![row];
    assert_eq!(
        carry_forward_conflicts(&mut rows, |_| Some(true), Mode::Review, "me", &cfg()),
        1
    );
    assert!(rows[0].conflict);
    assert_eq!(rows[0].note, format!("{expected} · ⚠️ has conflicts"));
}

#[test]
fn a_login_pattern_costs_pattern_times_login_at_most() {
    // Recursive matching took O(n^k) on a pattern with k stars; this must
    // return at once.
    let login = "a".repeat(60);
    assert!(!glob_matches("*a*a*a*a*a*a*a*a*a*a*a*a*a*a*b", &login));
    assert!(glob_matches("*a*a*a*a*a*a*a*a*a*a*a*a*a*a*", &login));
    assert!(glob_matches("copilot*", "copilot"));
    assert!(glob_matches("*", ""));
    assert!(glob_matches("", ""));
    assert!(!glob_matches("", "a"));
    assert!(glob_matches("a*b*c", "abc"));
    assert!(glob_matches("a*b*c", "axxbxxc"));
    assert!(!glob_matches("a*b*c", "ab"));
    assert!(!glob_matches("a*b", "ba"));
    assert!(glob_matches("**x", "x"));
    assert!(glob_matches("é*", "éa"));
    assert!(glob_matches("*[bot]", "claude[bot]"));
    assert!(!glob_matches("devin", "devin-fan"));
}

#[test]
fn a_check_or_pr_address_that_is_not_a_web_address_is_left_out() {
    let mut v = base(7);
    v["url"] = json!("javascript:alert(1)");
    v["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {
        "state": "FAILURE",
        "contexts": {
            "checkRunCountsByState": [{"state": "FAILURE", "count": 1}],
            "statusContextCountsByState": [{"state": "FAILURE", "count": 1}],
            "nodes": [
                {"__typename": "CheckRun", "name": "lint", "conclusion": "FAILURE", "detailsUrl": "file:///etc/passwd"},
                {"__typename": "StatusContext", "context": "deploy", "state": "FAILURE", "targetUrl": "https://ci.example.test/deploy/7"}
            ]
        }
    }}}]);
    let row = derive_one(v, Mode::Authored);
    assert_eq!(row.url, "https://github.com/acme/widgets/pull/7");
    let urls: Vec<Option<&str>> = row
        .failed_checks
        .iter()
        .map(|check| check.url.as_deref())
        .collect();
    assert_eq!(urls, vec![None, Some("https://ci.example.test/deploy/7")]);
}

#[test]
fn an_issue_link_opens_only_web_addresses() {
    for template in [
        "file:///tmp/{id}",
        "javascript:alert('{id}')",
        "tracker.test/{id}",
        "https://tracker.test/",
        "https://",
        "",
    ] {
        assert!(
            matches!(
                IssueLinkRule::new("X-[0-9]+", template),
                Err(IssueLinkError::Url(_))
            ),
            "{template:?}"
        );
    }
    assert!(IssueLinkRule::new("X-[0-9]+", "HTTPS://tracker.test/{id}").is_ok());
    assert!(IssueLinkRule::new("X-[0-9]+", "http://tracker.test/{id}").is_ok());
    assert!(matches!(
        IssueLinkRule::new("X-(", "https://tracker.test/{id}"),
        Err(IssueLinkError::Pattern(_))
    ));
    let error = IssueLinkRule::new("X-[0-9]+", "file:///tmp/{id}")
        .unwrap_err()
        .to_string();
    assert!(error.contains("http://"), "{error}");
    assert!(is_web_url("http://x"));
    assert!(!is_web_url("http://"));
    assert!(!is_web_url(
        "x-apple.systempreferences:com.apple.preference"
    ));
}

#[test]
fn an_issue_link_problem_names_the_field_in_one_line() {
    let problem = |pattern: &str, url: &str| issue_link_problem(pattern, url);
    assert_eq!(problem("", ""), None);
    assert_eq!(
        problem("", "https://x.test/{id}").map(|p| p.field),
        Some(IssueLinkField::Pattern)
    );
    assert_eq!(
        problem("X-[0-9]+", "").map(|p| p.field),
        Some(IssueLinkField::Url)
    );
    assert_eq!(
        problem("X-[0-9]+", "file:///x/{id}").map(|p| p.field),
        Some(IssueLinkField::Url)
    );
    let bad = problem("X-(", "https://x.test/{id}").unwrap();
    assert_eq!(bad.field, IssueLinkField::Pattern);
    assert!(
        bad.message.starts_with("Invalid issue pattern: "),
        "{}",
        bad.message
    );
    assert!(!bad.message.contains('\n'), "one line: {}", bad.message);
    assert_eq!(problem("X-[0-9]+", "HTTPS://x.test/{id}"), None);
    assert_eq!(pattern_reason("error: unclosed group\n"), "unclosed group");
    assert_eq!(
        pattern_reason("regex parse error:\n    (\n    ^\nerror: unclosed group"),
        "unclosed group"
    );
}

#[test]
fn a_scope_that_is_not_owner_slash_name_is_a_missing_repository() {
    let transport = TurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        refuse_turns: false,
        rows: 0,
        newest_waits: false,
    };
    for repo in ["acme", "acme/", "/widgets", "acme/widgets/extra"] {
        let error = fetch_board(&transport, Mode::Authored, repo, "me", &cfg()).unwrap_err();
        assert!(
            matches!(error, GhError::RepositoryNotFound(ref name) if name == repo),
            "{repo}: {error:?}"
        );
    }
    assert!(transport.turns_ids.lock().unwrap().is_empty());
}

/// Every alias on its own page, so a page is two requests across all
/// repositories, as page one is.
struct SerialPages {
    asked: Mutex<Vec<String>>,
}

impl GithubTransport for SerialPages {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
        _ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        let mut asked = self.asked.lock().unwrap();
        asked.push(query.to_owned());
        let page_one = asked.len() <= 2;
        let pr = |number: u64, requested: bool| {
            let mut pr = base(number);
            pr["author"] = json!({"login": "alice"});
            pr["reviewRequests"] = if requested {
                json!({"totalCount": 1, "nodes": [{"requestedReviewer": {"login": "me"}}]})
            } else {
                json!({"totalCount": 0, "nodes": []})
            };
            pr
        };
        let mut data = serde_json::Map::new();
        if query.contains("requested: search") {
            data.insert(
                "requested".into(),
                json!({"pageInfo": {"hasNextPage": page_one, "endCursor": "r"},
                       "nodes": [pr(if page_one { 1 } else { 3 }, true)]}),
            );
        }
        if query.contains("available: search") {
            data.insert(
                "available".into(),
                json!({"pageInfo": {"hasNextPage": page_one, "endCursor": "a"},
                       "nodes": [pr(if page_one { 2 } else { 4 }, false)]}),
            );
        }
        data.insert(
            "rateLimit".into(),
            json!({"limit": 5000, "cost": 1, "remaining": 4999, "resetAt": "2026-10-07T13:00:00Z"}),
        );
        Ok(json!({"data": data}))
    }
}

#[test]
fn all_repositories_review_load_more_is_two_requests_as_well() {
    let transport = SerialPages {
        asked: Mutex::new(Vec::new()),
    };
    let all = BoardScope::AllRepositories;
    let first = fetch_board_scoped(&transport, Mode::Review, &all, "me", &cfg()).unwrap();
    assert_eq!(transport.asked.lock().unwrap().len(), 2, "page one");
    assert_eq!(first.rows.len(), 2);
    assert!(first.pagination.can_load_more(Mode::Review));
    let more =
        fetch_more_board_scoped(&transport, Mode::Review, &all, "me", &cfg(), &first).unwrap();
    let asked = transport.asked.lock().unwrap();
    assert_eq!(asked.len(), 4, "a page is two requests too");
    for query in &asked[2..] {
        assert!(
            !(query.contains("requested: search") && query.contains("available: search")),
            "never both in one request: {query}"
        );
    }
    assert!(asked[2].contains("requested: search"));
    assert!(asked[3].contains("available: search"));
    assert_eq!(more.rows.len(), 4);
    assert!(!more.pagination.can_load_more(Mode::Review));
}

#[test]
fn a_teammates_conflict_waits_on_its_author_not_on_you() {
    let mut v = base(4);
    v["author"] = json!({"login": "alice"});
    v["mergeable"] = "CONFLICTING".into();
    v["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let row = derive_one(v.clone(), Mode::AllOpen);
    assert_eq!(row.category, Category::Await, "{}", row.note);
    assert_eq!(row.note, "merge conflict — waits on its author");
    // A fact a reviewer may be wanted on keeps it under Needs action, with
    // the conflict named first.
    v["commits"] = json!({"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]});
    let row = derive_one(v, Mode::AllOpen);
    assert_eq!(row.category, Category::Action, "{}", row.note);
    assert!(
        row.note.starts_with("merge conflict · CI failing"),
        "{}",
        row.note
    );
    // Your own conflict is still yours.
    let mut mine = base(5);
    mine["mergeable"] = "CONFLICTING".into();
    let row = derive_one(mine, Mode::AllOpen);
    assert_eq!(row.category, Category::Action, "{}", row.note);
}

/// Answers the board search, then the turns request: records the ids it was
/// asked about and marks the first PR's threads as answered by the viewer.
struct TurnsTransport {
    turns_ids: Mutex<Vec<Vec<String>>>,
    refuse_turns: bool,
    rows: usize,
    /// The newest PR has no open thread, so it is Await from the start and
    /// is never asked about.
    newest_waits: bool,
}

impl GithubTransport for TurnsTransport {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        if query.contains("turns: nodes(ids:") {
            self.turns_ids.lock().unwrap().push(ids.to_vec());
            if self.refuse_turns {
                return Err(GhError::Http {
                    status: 502,
                    message: "gh: HTTP 502".into(),
                });
            }
            let answered = |by: &str| {
                json!({"isResolved": false,
                       "opened": {"nodes": [{"author": {"login": "bob"}}]},
                       "latest": {"nodes": [{"author": {"login": by}}]}})
            };
            let turns: Vec<_> = ids
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    let threads = if i == 0 {
                        vec![answered("me"), answered("me")]
                    } else {
                        vec![answered("bob"), answered("me")]
                    };
                    json!({"id": id, "reviewThreads": {"nodes": threads}})
                })
                .collect();
            return Ok(json!({"data": {
                "turns": turns,
                "rateLimit": {"limit": 5000, "cost": ids.len(), "remaining": 4900, "resetAt": "2026-10-07T13:00:00Z"}
            }}));
        }
        assert!(ids.is_empty(), "the board search carries no turns ids");
        let nodes: Vec<_> = (1..=self.rows as u64)
            .map(|n| {
                let unresolved = if self.newest_waits && n == self.rows as u64 {
                    0
                } else {
                    2
                };
                own_pr_with_threads(n, unresolved)
            })
            .collect();
        Ok(json!({"data": {
            "search": {"pageInfo": {"hasNextPage": false}, "nodes": nodes},
            "rateLimit": {"limit": 5000, "cost": 1, "remaining": 4999, "resetAt": "2026-10-07T13:00:00Z"}
        }}))
    }
}

#[test]
fn a_returned_pr_with_red_ci_leads_with_the_turn_and_keeps_the_breakage() {
    let mut v = own_pr_with_threads(3, 1);
    v["author"] = json!({"login": "alice"});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "me"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    v["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let turns = Turns {
        replied: 0,
        returned: 1,
        returned_at: None,
    };
    let mut row = derive_one(v.clone(), Mode::Review);
    row.ci = Ci::Fail;
    row.failed_checks = vec![FailedCheck {
        name: "lint".into(),
        url: None,
    }];
    apply_turns(&mut row, turns.clone(), Mode::Review, "me", &cfg());
    assert_eq!(row.category, Category::Todo);
    assert_eq!(
        row.note,
        "🔵 the author replied to your comment — your turn · ⚠️ CI red: lint"
    );
    let mut row = derive_one(v, Mode::Review);
    row.conflict = true;
    apply_turns(&mut row, turns, Mode::Review, "me", &cfg());
    assert_eq!(
        row.note,
        "🔵 the author replied to your comment — your turn · ⚠️ has conflicts"
    );
}

#[test]
fn the_turns_request_follows_the_board_for_your_prs_with_open_threads() {
    let transport = TurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        refuse_turns: false,
        rows: MAX_TURN_IDS + 5,
        newest_waits: false,
    };
    let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    let asked = std::mem::take(&mut *transport.turns_ids.lock().unwrap());
    assert_eq!(asked.len(), 1, "one request, after the board");
    assert_eq!(asked[0].len(), MAX_TURN_IDS, "capped");
    // The board asked in its own order — newest first, every row Action
    // before the answer came.
    let mut by_number: Vec<&BoardRow> = fetched.rows.iter().collect();
    by_number.sort_by_key(|row| std::cmp::Reverse(row.number));
    let in_board_order: Vec<String> = by_number
        .iter()
        .map(|row| row.id.clone())
        .take(MAX_TURN_IDS)
        .collect();
    assert_eq!(asked[0], in_board_order, "the first rows of the board ask");
    // The answer moved the newest row to Await, and the board is in group
    // order again: that row below every Action row, the rest as they were.
    let moved = fetched
        .rows
        .iter()
        .find(|row| row.id == asked[0][0])
        .unwrap();
    assert_eq!(moved.category, Category::Await, "{}", moved.note);
    assert_eq!(moved.replied(), 2);
    assert!(
        fetched
            .rows
            .windows(2)
            .all(|pair| pair[0].category.rank() <= pair[1].category.rank()),
        "grouped again after the answer"
    );
    let first = fetched.rows.first().unwrap();
    assert_eq!(first.id, asked[0][1], "the next newest leads, still yours");
    assert_eq!(first.category, Category::Action);
    assert_eq!(first.awaiting_you(), 1);
    // The oldest rows were past the cap.
    let beyond = fetched.rows.iter().min_by_key(|row| row.number).unwrap();
    assert!(!asked[0].contains(&beyond.id));
    assert_eq!(
        beyond.turns, None,
        "past the cap: left as GitHub counted it"
    );
    assert_eq!(beyond.category, Category::Action);
    assert_eq!(
        fetched.rate.unwrap().cost as usize,
        MAX_TURN_IDS,
        "the budget shown is the latest request's"
    );
}

#[test]
fn a_row_the_answer_moves_takes_its_place_in_the_new_group() {
    let transport = TurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        refuse_turns: false,
        rows: 6,
        newest_waits: true,
    };
    let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    let asked = std::mem::take(&mut *transport.turns_ids.lock().unwrap());
    assert_eq!(asked[0].len(), 5, "the waiting PR has nothing to ask");
    // PR 6 waited from the start; the answer moved PR 5 (the first asked)
    // to Await too. Newest first within the group puts 6 ahead of 5 — a
    // sort by group alone would have left 5 in front, where it came from.
    let awaiting: Vec<u64> = fetched
        .rows
        .iter()
        .filter(|row| row.category == Category::Await)
        .map(|row| row.number)
        .collect();
    assert_eq!(awaiting, vec![6, 5]);
    let acting: Vec<u64> = fetched
        .rows
        .iter()
        .filter(|row| row.category == Category::Action)
        .map(|row| row.number)
        .collect();
    assert_eq!(acting, vec![4, 3, 2, 1]);
}

#[test]
fn a_refused_turns_request_leaves_the_board_as_github_counted_it() {
    let transport = TurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        refuse_turns: true,
        rows: 2,
        newest_waits: false,
    };
    let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    assert_eq!(transport.turns_ids.lock().unwrap().len(), 1);
    assert!(fetched.rows.iter().all(|row| row.turns.is_none()));
    assert!(fetched
        .rows
        .iter()
        .all(|row| row.category == Category::Action));
    assert_eq!(
        fetched.rate.unwrap().cost,
        1,
        "the board's own budget stays"
    );
}

#[test]
fn nothing_to_ask_sends_no_turns_request() {
    let transport = TurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        refuse_turns: false,
        rows: 0,
        newest_waits: false,
    };
    fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    assert!(transport.turns_ids.lock().unwrap().is_empty());
}

#[test]
fn someone_elses_open_threads_wait_on_its_author_unless_they_answered_you() {
    let mut v = own_pr_with_threads(7, 3);
    v["author"] = json!({"login": "alice"});
    let rows = derive_involving_rows(&[pr(v.clone())], "", "me", &cfg());
    let mut row = rows.into_iter().next().unwrap();
    // Until the turns answer, open threads are a fact a reviewer may be
    // wanted on, as before.
    assert_eq!(row.category, Category::Action);
    assert_eq!(row.note, "alice's PR · 3 unresolved comments");
    assert!(wants_turns(&row, Mode::Authored, "me"));
    assert!(!asks_first(&row, "me"), "someone else's asks after yours");
    // None of them is the author's answer to you: they are the author's.
    let nobodys = Turns::default();
    apply_turns(&mut row, nobodys.clone(), Mode::Authored, "me", &cfg());
    assert_eq!(row.category, Category::Await, "{}", row.note);
    assert_eq!(
        row.note,
        "alice's PR · 3 unresolved comments — waits on its author"
    );
    assert!(!wants_turns(&row, Mode::Authored, "me"), "asked once");
    // The author answered a thread of yours: your turn.
    let mut returned = derive_involving_rows(&[pr(v.clone())], "", "me", &cfg())
        .into_iter()
        .next()
        .unwrap();
    apply_turns(
        &mut returned,
        Turns {
            replied: 1,
            returned: 2,
            returned_at: Some("2026-10-10T09:00:00Z".into()),
        },
        Mode::Authored,
        "me",
        &cfg(),
    );
    assert_eq!(returned.category, Category::Action);
    assert_eq!(
        returned.note,
        "alice's PR · the author replied to 2 of your comments — your turn"
    );
    // Failing CI stays a fact a reviewer may be wanted on; the author's
    // threads trail it, and the conflict leads as before.
    let mut failing = derive_involving_rows(&[pr(v.clone())], "", "me", &cfg())
        .into_iter()
        .next()
        .unwrap();
    failing.ci = Ci::Fail;
    failing.conflict = true;
    apply_turns(&mut failing, nobodys.clone(), Mode::Authored, "me", &cfg());
    assert_eq!(failing.category, Category::Action);
    assert_eq!(
        failing.note,
        "alice's PR · merge conflict · CI failing · 3 unresolved comments"
    );
    // All open says the same without the author's name.
    let mut all_open = derive_rows(&[pr(v)], Mode::AllOpen, "acme/widgets", "me", &cfg())
        .into_iter()
        .next()
        .unwrap();
    assert!(wants_turns(&all_open, Mode::AllOpen, "me"));
    apply_turns(&mut all_open, nobodys, Mode::AllOpen, "me", &cfg());
    assert_eq!(all_open.category, Category::Await, "{}", all_open.note);
    assert_eq!(all_open.note, "3 unresolved comments — waits on its author");
}

#[test]
fn the_authors_reply_dates_the_wait_of_a_returned_pr() {
    let thread = |opened: &str, latest: &str, at: &str| {
        json!({"isResolved": false,
               "opened": {"nodes": [{"author": {"login": opened}}]},
               "latest": {"nodes": [{"author": {"login": latest}, "createdAt": at}]}})
    };
    let node = json!({"id": "PR_1", "reviewThreads": {"nodes": [
        thread("me", "alice", "2026-10-09T08:00:00Z"),
        thread("me", "alice", "2026-10-11T08:00:00Z"),
        thread("me", "me", "2026-10-12T08:00:00Z"),
        thread("bob", "alice", "2026-10-13T08:00:00Z"),
    ]}});
    let turns = fetch::turns_of(&node, "me");
    assert_eq!(
        turns,
        Turns {
            replied: 1,
            returned: 2,
            returned_at: Some("2026-10-11T08:00:00Z".into()),
        },
        "the newest of the author's answers to you, not your own reply or someone else's thread"
    );
    let mut v = own_pr_with_threads(3, 1);
    v["author"] = json!({"login": "alice"});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "User", "login": "me"},
        "state": "COMMENTED",
        "submittedAt": "2026-10-07T08:00:00Z"
    }]});
    v["reviewRequests"] = json!({"totalCount": 0, "nodes": []});
    let mut row = derive_one(v, Mode::Review);
    assert_eq!(row.category, Category::Done);
    assert_eq!(
        row.waiting_since, None,
        "a PR you reviewed waits for no one"
    );
    apply_turns(&mut row, turns, Mode::Review, "me", &cfg());
    assert_eq!(row.category, Category::Todo);
    assert_eq!(
        row.waiting_since.as_deref(),
        Some("2026-10-11T08:00:00Z"),
        "it has waited for you since the author answered"
    );
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-15T08:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert_eq!(crate::pickup::waiting_secs(&row, now), Some(4 * 86_400));
    assert!(crate::pickup::is_stale(&row, now, 3));
}

/// Answers the board search with one of your PRs and many of bob's, all
/// with open threads, then the turns request: yours was answered by you,
/// bob's first by nobody of yours, the next by bob.
struct MixedTurnsTransport {
    turns_ids: Mutex<Vec<Vec<String>>>,
    theirs: usize,
}

impl GithubTransport for MixedTurnsTransport {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        self.graphql_with_ids(query, variables, &[])
    }

    fn graphql_with_ids(
        &self,
        query: &str,
        _variables: &[(&str, &str)],
        ids: &[String],
    ) -> Result<serde_json::Value, GhError> {
        if query.contains("turns: nodes(ids:") {
            self.turns_ids.lock().unwrap().push(ids.to_vec());
            let thread = |opened: &str, latest: &str| {
                json!({"isResolved": false,
                       "opened": {"nodes": [{"author": {"login": opened}}]},
                       "latest": {"nodes": [{"author": {"login": latest}, "createdAt": "2026-10-10T09:00:00Z"}]}})
            };
            let turns: Vec<_> = ids
                .iter()
                .map(|id| {
                    let threads = match id.as_str() {
                        "PR_1" => vec![thread("bob", "me"), thread("bob", "me")],
                        "PR_2" => vec![thread("me", "bob"), thread("codex", "codex")],
                        _ => vec![thread("codex", "codex"), thread("codex", "codex")],
                    };
                    json!({"id": id, "reviewThreads": {"nodes": threads}})
                })
                .collect();
            return Ok(json!({"data": {
                "turns": turns,
                "rateLimit": {"limit": 5000, "cost": ids.len(), "remaining": 4900, "resetAt": "2026-10-07T13:00:00Z"}
            }}));
        }
        let nodes: Vec<_> = (1..=(self.theirs as u64 + 1))
            .map(|n| {
                let mut v = own_pr_with_threads(n, 2);
                if n > 1 {
                    v["author"] = json!({"login": "bob"});
                }
                v["repository"] = json!({"nameWithOwner": "acme/widgets"});
                // Involving me is most recently updated first: the highest
                // number is the newest, at the top.
                v["updatedAt"] = json!(format!("2026-09-01T00:{n:02}:00Z"));
                v
            })
            .collect();
        Ok(json!({"data": {
            "search": {"pageInfo": {"hasNextPage": false}, "nodes": nodes},
            "rateLimit": {"limit": 5000, "cost": 1, "remaining": 4999, "resetAt": "2026-10-07T13:00:00Z"}
        }}))
    }
}

#[test]
fn your_own_prs_ask_before_someone_elses_in_involving_me() {
    let transport = MixedTurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        theirs: MAX_TURN_IDS + 1,
    };
    let fetched = fetch_board_scoped(
        &transport,
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .unwrap();
    let asked = std::mem::take(&mut *transport.turns_ids.lock().unwrap());
    assert_eq!(asked.len(), 1, "one request, after the board");
    assert_eq!(asked[0].len(), MAX_TURN_IDS, "capped");
    // Your PR is the oldest, at the bottom of the board, and still asks
    // first; the cap falls on bob's oldest.
    assert_eq!(asked[0][0], "PR_1");
    let bobs: Vec<&String> = asked[0].iter().skip(1).collect();
    assert_eq!(bobs[0], "PR_32", "then bob's, nearest the top first");
    assert!(!asked[0].contains(&"PR_2".to_string()));
    assert!(!asked[0].contains(&"PR_3".to_string()));
    let row = |id: &str| fetched.rows.iter().find(|row| row.id == id).unwrap();
    assert_eq!(
        row("PR_1").category,
        Category::Await,
        "{}",
        row("PR_1").note
    );
    assert_eq!(
        row("PR_1").note,
        "✅ replied to 2 comments — waiting for the reviewer"
    );
    // Bob's threads are a bot's: his to answer, nothing for you.
    assert_eq!(
        row("PR_32").category,
        Category::Await,
        "{}",
        row("PR_32").note
    );
    assert_eq!(
        row("PR_32").note,
        "bob's PR · 2 unresolved comments — waits on its author"
    );
    // Past the cap: as GitHub counted it.
    assert_eq!(row("PR_2").turns, None);
    assert_eq!(row("PR_2").category, Category::Action);
    assert_eq!(row("PR_2").note, "bob's PR · 2 unresolved comments");
}

#[test]
fn the_author_answering_you_on_their_pr_is_your_turn_in_involving_me() {
    let transport = MixedTurnsTransport {
        turns_ids: Mutex::new(Vec::new()),
        theirs: 1,
    };
    let fetched = fetch_board_scoped(
        &transport,
        Mode::Authored,
        &BoardScope::AllRepositories,
        "me",
        &cfg(),
    )
    .unwrap();
    let bobs = fetched.rows.iter().find(|row| row.id == "PR_2").unwrap();
    assert_eq!(bobs.category, Category::Action, "{}", bobs.note);
    assert_eq!(
        bobs.note,
        "bob's PR · the author replied to your comment — your turn"
    );
    assert_eq!(bobs.returned(), 1);
    assert_eq!(
        bobs.waiting_since, None,
        "someone else's PR in Involving me shows no wait, as before"
    );
}

/// One page of the single search: `numbers` as PRs, `issueCount` 7, and a
/// next page when `next`.
fn search_page(numbers: std::ops::Range<u64>, cursor: &str, next: bool) -> serde_json::Value {
    json!({"data": {
        "search": {
            "issueCount": 7,
            "pageInfo": {"hasNextPage": next, "endCursor": cursor},
            "nodes": numbers.map(base).collect::<Vec<_>>()
        },
        "rateLimit": null
    }})
}

fn window_board(
    transport: &dyn GithubTransport,
    events: &mut Vec<FetchProgress>,
) -> Result<BoardFetch, GhError> {
    fetch_view_with_progress(
        transport,
        Mode::Authored,
        &BoardScope::Repository("acme/widgets".into()),
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
        &mut |event| events.push(event),
    )
}

#[test]
fn a_window_board_loads_every_page_by_itself_and_says_how_far_it_got() {
    let transport = SequenceTransport::new(vec![
        Ok(search_page(1..3, "p1", true)),
        Ok(search_page(3..5, "p2", true)),
        Ok(search_page(5..8, "p3", false)),
    ]);
    let mut events = Vec::new();
    let fetched = window_board(&transport, &mut events).unwrap();
    assert_eq!(fetched.rows.len(), 7, "every PR is in, nobody clicked");
    assert!(!fetched.truncated);
    assert!(!fetched.pagination.can_load_more(Mode::Authored));
    assert!(transport.0.lock().unwrap().is_empty(), "three requests");

    let steps: Vec<FetchStep> = events
        .iter()
        .filter_map(|event| match event {
            FetchProgress::Step { step, .. } => Some(*step),
            FetchProgress::Rows(_) => None,
        })
        .collect();
    assert_eq!(
        steps,
        vec![
            FetchStep::Search,
            FetchStep::MorePages {
                loaded: 2,
                total: Some(7)
            },
            FetchStep::MorePages {
                loaded: 4,
                total: Some(7)
            },
        ]
    );
    let handed: Vec<usize> = events
        .iter()
        .filter_map(|event| match event {
            FetchProgress::Rows(board) => Some(board.rows.len()),
            FetchProgress::Step { .. } => None,
        })
        .collect();
    assert_eq!(handed, vec![2, 4], "each page's rows before the next asks");
}

#[test]
fn a_window_board_stops_at_five_pages() {
    let transport = SequenceTransport::new(
        (1..=6)
            .map(|page| Ok(search_page(page..page + 1, &format!("p{page}"), true)))
            .collect(),
    );
    let fetched = window_board(&transport, &mut Vec::new()).unwrap();
    assert_eq!(fetched.rows.len(), MAX_PAGES_PER_ALIAS as usize);
    assert!(fetched.truncated);
    assert!(fetched.pagination.page_limit_reached(Mode::Authored));
    assert_eq!(
        transport.0.lock().unwrap().len(),
        1,
        "the sixth page is never asked"
    );
}

#[test]
fn a_refused_later_page_keeps_the_rows_in_and_leaves_load_more_to_retry() {
    let transport = SequenceTransport::new(vec![
        Ok(search_page(1..3, "p1", true)),
        Err(GhError::Network("offline".into())),
    ]);
    let fetched = window_board(&transport, &mut Vec::new()).unwrap();
    assert_eq!(fetched.rows.len(), 2);
    assert!(fetched.truncated);
    assert!(fetched.pagination.can_load_more(Mode::Authored));
}

#[test]
fn a_later_page_github_gives_up_on_is_asked_again_at_thirty_rows() {
    let transport = SequenceTransport::new(vec![
        Ok(search_page(1..3, "p1", true)),
        Err(GhError::Http {
            status: 502,
            message: "Bad gateway".into(),
        }),
        Ok(search_page(3..5, "p2", false)),
    ]);
    let mut events = Vec::new();
    let fetched = window_board(&transport, &mut events).unwrap();
    assert_eq!(fetched.rows.len(), 4);
    assert!(fetched.pagination.small_pages());
    assert!(events.iter().any(|event| matches!(
        event,
        FetchProgress::Step {
            step: FetchStep::MorePages { .. },
            retry: true
        }
    )));
}

#[test]
fn fetch_view_is_page_one_only_for_the_cli() {
    let transport = SequenceTransport::new(vec![
        Ok(search_page(1..3, "p1", true)),
        Ok(search_page(3..5, "p2", false)),
    ]);
    let fetched = fetch_board(&transport, Mode::Authored, "acme/widgets", "me", &cfg()).unwrap();
    assert_eq!(fetched.rows.len(), 2);
    assert!(fetched.pagination.can_load_more(Mode::Authored));
    assert_eq!(
        transport.0.lock().unwrap().len(),
        1,
        "--pages decides the rest"
    );
}

#[test]
fn small_pages_still_reach_three_hundred_rows() {
    let page = |page: u64| -> serde_json::Value {
        let first = 1 + (page - 1) * 30;
        search_page(first..first + 30, &format!("p{page}"), true)
    };
    let transport = SequenceTransport::new((1..=11).map(|n| Ok(page(n))).collect());
    let fetched = fetch_view_with_progress(
        &transport,
        Mode::Authored,
        &BoardScope::Repository("acme/widgets".into()),
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Small,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(fetched.rows.len(), 300, "ten pages of 30, not five");
    assert!(fetched.pagination.page_limit_reached(Mode::Authored));
    assert_eq!(
        transport.0.lock().unwrap().len(),
        1,
        "the eleventh is never asked"
    );
}

/// Oliver, 2026-12-09 ("yes for all"): someone else's PR that waits on its
/// author alone reads grey (Routine), not green, for each reason the
/// sentence is built from, alone or joined, in Involving me and All open.
/// Every other waiting row stays green; a row that waits on you is not
/// made grey.
#[test]
fn a_pr_that_waits_on_its_author_has_a_routine_dot() {
    use crate::cells::{note_presentation, Tone};
    let theirs = |v: serde_json::Value| {
        let mut v = v;
        v["author"] = json!({"login": "alice"});
        v
    };
    let involving = |v: serde_json::Value, turns: Option<Turns>| {
        let mut row = derive_involving_rows(&[pr(v)], "acme/widgets", "me", &cfg())
            .pop()
            .unwrap();
        if let Some(turns) = turns {
            apply_turns(&mut row, turns, Mode::Authored, "me", &cfg());
        }
        row
    };
    let grey = |row: &BoardRow, note: &str| {
        assert_eq!(row.category, Category::Await, "{}", row.note);
        assert_eq!(row.note, note);
        assert!(row.waits_on_its_author(), "{}", row.note);
        assert_eq!(note_presentation(row).tone, Tone::Routine, "{}", row.note);
    };
    let mut conflict = theirs(approved(3));
    conflict["mergeable"] = json!("CONFLICTING");
    let mut rebase = with_methods(theirs(approved(4)), false, false, true);
    rebase["canBeRebased"] = json!(false);
    let threads = theirs(own_pr_with_threads(5, 3));
    let mut conflict_threads = threads.clone();
    conflict_threads["mergeable"] = json!("CONFLICTING");
    let mut rebase_threads = with_methods(threads.clone(), false, false, true);
    rebase_threads["canBeRebased"] = json!(false);
    let nobodys = Some(Turns::default());

    // Each reason alone.
    grey(
        &involving(conflict.clone(), None),
        "alice's PR · merge conflict — waits on its author",
    );
    grey(
        &involving(rebase, None),
        "alice's PR · can't rebase — waits on its author",
    );
    grey(
        &involving(threads.clone(), nobodys.clone()),
        "alice's PR · 3 unresolved comments — waits on its author",
    );
    // Joined.
    grey(
        &involving(conflict_threads, nobodys.clone()),
        "alice's PR · merge conflict · 3 unresolved comments — waits on its author",
    );
    grey(
        &involving(rebase_threads, nobodys.clone()),
        "alice's PR · can't rebase · 3 unresolved comments — waits on its author",
    );
    // All open, which leaves the author's name out.
    grey(
        &derive_one(conflict.clone(), Mode::AllOpen),
        "merge conflict — waits on its author",
    );

    // Waiting rows without that sentence stay green.
    let green = |row: &BoardRow| {
        assert_eq!(row.category, Category::Await, "{}", row.note);
        assert!(!row.waits_on_its_author(), "{}", row.note);
        assert_eq!(note_presentation(row).tone, Tone::Success, "{}", row.note);
    };
    green(&involving(theirs(approved(6)), None));
    green(&derive_one(approved(7), Mode::Authored));
    let mut own_rebase = with_methods(approved(8), true, true, true);
    own_rebase["canBeRebased"] = json!(false);
    let own_rebase = derive_one(own_rebase, Mode::Authored);
    assert_eq!(own_rebase.note, "🟢 approved — mergeable · can't rebase");
    green(&own_rebase);
    // Your own PR whose open threads you all answered waits on the
    // reviewers, not on you: it stays as it was.
    let mut own_answered = derive_one(own_pr_with_threads(9, 2), Mode::Authored);
    apply_turns(
        &mut own_answered,
        Turns {
            replied: 2,
            returned: 0,
            returned_at: None,
        },
        Mode::Authored,
        "me",
        &cfg(),
    );
    assert_eq!(
        own_answered.category,
        Category::Await,
        "{}",
        own_answered.note
    );
    assert!(!own_answered.waits_on_its_author(), "{}", own_answered.note);
    assert_ne!(note_presentation(&own_answered).tone, Tone::Routine);

    // Where you are the one waited on, nothing turns grey: the author
    // answered you, or the queue asks for your review of a conflicted PR.
    let returned = involving(
        threads,
        Some(Turns {
            replied: 1,
            returned: 2,
            returned_at: Some("2026-10-10T09:00:00Z".into()),
        }),
    );
    assert_eq!(returned.category, Category::Action);
    assert!(!returned.waits_on_its_author());
    assert_ne!(note_presentation(&returned).tone, Tone::Routine);
    let queued = derive_one(conflict, Mode::Review);
    assert!(!queued.waits_on_its_author());
    assert_eq!(note_presentation(&queued).tone, Tone::Danger);
}

/// Review 8, finding 6 (hub 1401): a PR that names you as a reviewer reads
/// in Involving me as it does in All open, under Requested from you, and is
/// never someone else's grey "waits on its author". One that does not name
/// you keeps its conflict as its author's.
#[test]
fn involving_me_reads_a_review_asked_of_you_as_all_open_does() {
    use crate::cells::{note_presentation, Tone};
    let asks_me = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": "me"}}
    ]});
    let mut asked = someone_elses(8, "alice", "2026-12-09T10:00:00Z");
    asked["mergeable"] = json!("CONFLICTING");
    asked["reviewRequests"] = asks_me.clone();
    let mut unasked = someone_elses(9, "alice", "2026-12-09T11:00:00Z");
    unasked["mergeable"] = json!("CONFLICTING");
    let prs = [pr(asked.clone()), pr(unasked)];
    let involving = derive_involving_rows(&prs, "acme/widgets", "me", &cfg());
    let all_open = derive_all_open_rows(&prs, "acme/widgets", "me", &cfg(), &[]);
    let row = |rows: &[BoardRow], n: u64| rows.iter().find(|r| r.number == n).unwrap().clone();

    let (here, there) = (row(&involving, 8), row(&all_open, 8));
    assert_eq!(here.category, Category::Todo, "{}", here.note);
    assert_eq!(here.queue_provenance, Some(QueueProvenance::Requested));
    assert_eq!(
        (
            here.category,
            &here.note,
            here.queue_provenance,
            &here.blockers
        ),
        (
            there.category,
            &there.note,
            there.queue_provenance,
            &there.blockers
        )
    );
    assert!(!here.waits_on_its_author(), "{}", here.note);
    assert_eq!(
        note_presentation(&here).tone,
        note_presentation(&there).tone
    );
    assert!(crate::status::row_needs_you(&here));
    assert!(crate::status::needs_you_here(Mode::Authored, here.category));
    assert_eq!(
        crate::layout::group_label(Mode::Authored, Category::Todo, true),
        "Requested from you"
    );

    let theirs = row(&involving, 9);
    assert_eq!(theirs.category, Category::Await);
    assert_eq!(
        theirs.note,
        "alice's PR · merge conflict — waits on its author"
    );
    assert!(theirs.waits_on_its_author());
    assert_eq!(note_presentation(&theirs).tone, Tone::Routine);
    assert!(!crate::status::row_needs_you(&theirs));

    // A draft asks nothing of you yet, and a conflict GitHub is recomputing
    // is carried forward as the queue's, not as someone else's.
    let mut draft = asked.clone();
    draft["isDraft"] = json!(true);
    let draft = derive_involving_rows(&[pr(draft)], "acme/widgets", "me", &cfg()).remove(0);
    assert_eq!(draft.category, Category::Draft);
    let mut recomputing = asked;
    recomputing["mergeable"] = json!("UNKNOWN");
    let mut rows = derive_involving_rows(&[pr(recomputing)], "acme/widgets", "me", &cfg());
    assert_eq!(rows[0].category, Category::Todo);
    assert_eq!(
        carry_forward_conflicts(&mut rows, |_| Some(true), Mode::Authored, "me", &cfg()),
        1
    );
    assert_eq!(rows[0].category, Category::Todo);
    assert_eq!(
        rows[0].note, here.note,
        "carried forward as the queue reads it"
    );
}

/// Hub 1402, option B: someone else's agent PR that no person reviewed,
/// whose open threads the turns confirm are its author's to answer, waits on
/// its author (grey) and does not add "no human has looked yet". Threads of
/// unknown ownership read as before, and so does a PR with no threads.
#[test]
fn an_agent_pr_whose_threads_wait_on_its_author_says_so() {
    use crate::cells::{note_presentation, Tone};
    let mut v = base(6);
    v["id"] = json!("PR_6");
    v["author"] = json!({"login": "copilot", "__typename": "Bot"});
    v["reviews"] = json!({"nodes": [{
        "author": {"__typename": "Bot", "login": "copilot-pull-request-reviewer"},
        "state": "COMMENTED",
        "submittedAt": "2026-12-09T08:00:00Z"
    }]});
    v["reviewThreads"] = json!({
        "totalCount": 3,
        "nodes": (0..3).map(|_| json!({"isResolved": false})).collect::<Vec<_>>()
    });
    let involving = |v: &serde_json::Value, turns: Option<Turns>| {
        let mut row = derive_involving_rows(&[pr(v.clone())], "acme/widgets", "me", &cfg())
            .pop()
            .unwrap();
        if let Some(turns) = turns {
            apply_turns(&mut row, turns, Mode::Authored, "me", &cfg());
        }
        row
    };
    let all_open = |v: &serde_json::Value, turns: Option<Turns>| {
        let mut row = derive_all_open_rows(&[pr(v.clone())], "acme/widgets", "me", &cfg(), &[])
            .pop()
            .unwrap();
        if let Some(turns) = turns {
            apply_turns(&mut row, turns, Mode::AllOpen, "me", &cfg());
        }
        row
    };

    // Confirmed: every thread is the author's to answer.
    for (row, note) in [
        (
            involving(&v, Some(Turns::default())),
            "copilot's PR · 3 unresolved comments — waits on its author",
        ),
        (
            all_open(&v, Some(Turns::default())),
            "3 unresolved comments — waits on its author",
        ),
    ] {
        assert_eq!(row.note, note);
        assert_eq!(row.category, Category::Await);
        assert!(row.waits_on_its_author(), "{}", row.note);
        assert_eq!(note_presentation(&row).tone, Tone::Routine);
        assert!(!row.note.contains(NO_HUMAN_LOOKED_NOTE));
    }

    // Unknown ownership (no turns answer): today's fact, today's tone.
    let unknown = involving(&v, None);
    assert_eq!(unknown.note, "copilot's PR · 3 unresolved comments");
    assert_eq!(unknown.category, Category::Action);
    assert!(!unknown.waits_on_its_author());
    assert_ne!(note_presentation(&unknown).tone, Tone::Routine);

    // No threads: "no human has looked yet" as before.
    v["reviewThreads"] = json!({"totalCount": 0, "nodes": []});
    let none = involving(&v, Some(Turns::default()));
    assert_eq!(none.note, "copilot's PR · no human has looked yet");
    assert_eq!(none.category, Category::Await);
    assert_eq!(all_open(&v, None).note, NO_HUMAN_LOOKED_NOTE);
}

/// Hub 1402, commit Y (Amp): "no human has looked yet" as the whole status
/// of someone else's unblocked PR is routine grey, not green. After a review
/// asked of you ("needs your review · no human has looked yet") the request
/// decides the tone, as before; an approved PR stays green.
#[test]
fn no_human_has_looked_yet_alone_is_routine() {
    use crate::cells::{note_presentation, Tone};
    let mut v = base(7);
    v["id"] = json!("PR_7");
    v["author"] = json!({"login": "copilot", "__typename": "Bot"});
    let all_open = derive_all_open_rows(&[pr(v.clone())], "acme/widgets", "me", &cfg(), &[]);
    let involving = derive_involving_rows(&[pr(v.clone())], "acme/widgets", "me", &cfg());
    for row in [&all_open[0], &involving[0]] {
        assert!(row.note.ends_with(NO_HUMAN_LOOKED_NOTE), "{}", row.note);
        assert!(row.only_no_human_looked(), "{}", row.note);
        assert_eq!(note_presentation(row).tone, Tone::Routine, "{}", row.note);
    }

    // Requested of you: the review decides (Warning), in the queue and in
    // All open.
    let queue = derive_one(v.clone(), Mode::Review);
    assert_eq!(queue.note, "🔵 needs your review · no human has looked yet");
    assert!(!queue.only_no_human_looked());
    assert_eq!(note_presentation(&queue).tone, Tone::Warning);
    let mut asked = v.clone();
    asked["reviewRequests"] = json!({"totalCount": 1, "nodes": [
        {"requestedReviewer": {"__typename": "User", "login": "me"}}
    ]});
    let row = derive_all_open_rows(&[pr(asked)], "acme/widgets", "me", &cfg(), &[]).remove(0);
    assert_eq!(row.category, Category::Todo);
    assert_eq!(note_presentation(&row).tone, Tone::Warning);

    // A person's approval: "approved", green as before.
    let mut approved = v;
    approved["reviews"] = json!({"nodes": [{"author": {"login": "alice"}, "state": "APPROVED", "submittedAt": "2026-12-09T10:00:00Z"}]});
    let row = derive_all_open_rows(&[pr(approved)], "acme/widgets", "me", &cfg(), &[]).remove(0);
    assert_eq!(row.note, "approved");
    assert!(!row.only_no_human_looked());
    assert_eq!(note_presentation(&row).tone, Tone::Success);
}

/// Answers a single search with as many rows as it asks for, numbered on from
/// the last page, until `total` rows; refuses the requests whose positions
/// `refuse` names, the way GitHub gives up (504). Records each search's
/// page size; anything else (the turns follow-up) is refused unrecorded.
struct Ladder {
    asked: Mutex<Vec<u8>>,
    /// Searches sent so far, the position `refuse` counts in.
    sent: Mutex<usize>,
    refuse: Vec<usize>,
    total: u64,
    next: Mutex<u64>,
}

impl Ladder {
    fn new(total: u64, refuse: &[usize]) -> Self {
        Self {
            asked: Mutex::new(Vec::new()),
            sent: Mutex::new(0),
            refuse: refuse.to_vec(),
            total,
            next: Mutex::new(1),
        }
    }

    fn asked(&self) -> Vec<u8> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl GithubTransport for Ladder {
    fn graphql(
        &self,
        query: &str,
        variables: &[(&str, &str)],
    ) -> Result<serde_json::Value, GhError> {
        let Some(size) = [PAGE_SIZE, SMALL_PAGE_SIZE, TINY_PAGE_SIZE, 45]
            .into_iter()
            .find(|size| query.contains(&format!("type:ISSUE, first:{size}")))
        else {
            return Err(GhError::Parse("not a search".into()));
        };
        let mut next = self.next.lock().unwrap();
        if query.contains("$after") {
            let after = variables
                .iter()
                .find(|(name, _)| *name == "after")
                .unwrap()
                .1;
            assert_eq!(after, format!("c{next}").as_str());
        }
        self.asked.lock().unwrap().push(size);
        let mut sent = self.sent.lock().unwrap();
        let position = *sent;
        *sent += 1;
        if self.refuse.contains(&position) {
            return Err(GhError::Http {
                status: 504,
                message: "gh: HTTP 504".into(),
            });
        }
        let first = *next;
        let end = (first + u64::from(size)).min(self.total + 1);
        *next = end;
        let mut page = search_page(first..end, &format!("c{end}"), end <= self.total);
        page["data"]["search"]["issueCount"] = json!(self.total);
        Ok(page)
    }
}

fn cold_board(transport: &Ladder, pages: PageSize) -> Result<BoardFetch, GhError> {
    let mut first_preview = None;
    let board = fetch_cold_all_open(
        transport,
        &BoardScope::Repository("acme/widgets".into()),
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        pages,
        &mut |event| {
            if let FetchProgress::Rows(board) = event {
                first_preview.get_or_insert(board.rows.len());
            }
        },
    )?;
    assert_eq!(first_preview, Some(15));
    Ok(board)
}

#[test]
fn cold_all_open_loads_fifteen_then_full_pages_without_losing_rows_at_the_seam() {
    let transport = Ladder::new(301, &[]);
    let board = cold_board(&transport, PageSize::Full).unwrap();
    assert_eq!(transport.asked(), [15, 60, 60, 60, 60, 45]);
    let mut numbers: Vec<_> = board.rows.iter().map(|r| r.number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=300).collect::<Vec<_>>());
    assert_eq!(board.pagination.pages(), PageSize::Full);
    assert!(board.truncated && board.pagination.page_limit_reached(Mode::AllOpen));
    assert!(!board.pagination.can_load_more(Mode::AllOpen));

    let transport = Ladder::new(300, &[]);
    let board = cold_board(&transport, PageSize::Small).unwrap();
    assert_eq!(
        transport.asked(),
        [15, 30, 30, 30, 30, 30, 30, 30, 30, 30, 15]
    );
    assert_eq!(board.pagination.pages(), PageSize::Small);
    assert_eq!(board.rows.len(), 300);
    assert!(!board.truncated);
}

#[test]
fn cold_all_open_retries_a_short_last_page_only_at_smaller_sizes() {
    let transport = Ladder::new(301, &[5, 6, 7]);
    let board = cold_board(&transport, PageSize::Full).unwrap();
    assert_eq!(
        transport.asked(),
        [15, 60, 60, 60, 60, 45, 30, 30, 15, 15, 15]
    );
    assert_eq!(board.rows.len(), 300);
    assert_eq!(board.pagination.pages(), PageSize::Tiny);
    assert!(board.pagination.page_limit_reached(Mode::AllOpen));
}

#[test]
fn cold_all_open_refuses_once_at_fifteen_and_preserves_a_successful_first_page() {
    let transport = Ladder::new(80, &[0]);
    assert!(cold_board(&transport, PageSize::Full)
        .unwrap_err()
        .is_query_timeout());
    assert_eq!(transport.asked(), [15]);

    let transport = Ladder::new(80, &[1, 2, 3, 4]);
    let board = cold_board(&transport, PageSize::Full).unwrap();
    assert_eq!(transport.asked(), [15, 60, 30, 30, 15]);
    assert_eq!(board.rows.len(), 15);
    assert!(board.truncated && board.pagination.can_load_more(Mode::AllOpen));
    let more = fetch_more_board(
        &transport,
        Mode::AllOpen,
        "acme/widgets",
        "me",
        &cfg(),
        &board,
    )
    .unwrap();
    assert_eq!(more.rows.len(), 30);
    assert_eq!(transport.asked(), [15]);
}

#[test]
fn cli_and_warm_all_open_still_start_with_a_full_page() {
    let scope = BoardScope::Repository("acme/widgets".into());
    let transport = Ladder::new(85, &[]);
    let board = fetch_view(
        &transport,
        Mode::AllOpen,
        &scope,
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
    )
    .unwrap();
    assert_eq!(board.rows.len(), 60);
    assert_eq!(transport.asked(), [60]);
    let transport = Ladder::new(85, &[]);
    let board = fetch_view_with_progress(
        &transport,
        Mode::AllOpen,
        &scope,
        "me",
        &cfg(),
        &RemoteFilter::default(),
        Tracked::default(),
        PageSize::Full,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(board.rows.len(), 85);
    assert_eq!(transport.asked(), [60, 60]);
}

fn ladder_board(transport: &Ladder, pages: PageSize, window: bool) -> Result<BoardFetch, GhError> {
    let scope = BoardScope::Repository("acme/widgets".into());
    if window {
        fetch_view_with_progress(
            transport,
            Mode::Authored,
            &scope,
            "me",
            &cfg(),
            &RemoteFilter::default(),
            Tracked::default(),
            pages,
            &mut |_| {},
        )
    } else {
        fetch_view(
            transport,
            Mode::Authored,
            &scope,
            "me",
            &cfg(),
            &RemoteFilter::default(),
            Tracked::default(),
            pages,
        )
    }
}

/// Oliver, 2026-12-10: 60 rows, then 30, the same 30 once more, then 15
/// rows once; a view that needed 15 keeps 15, Load more included.
#[test]
fn a_resent_thirty_that_fails_is_asked_at_fifteen_and_the_view_keeps_fifteen() {
    let transport = Ladder::new(100, &[0, 1, 2]);
    let first = ladder_board(&transport, PageSize::Full, false).unwrap();
    assert_eq!(transport.asked(), vec![60, 30, 30, 15]);
    assert_eq!(first.pagination.pages(), PageSize::Tiny);
    assert!(first.pagination.small_pages());
    assert_eq!(first.rows.len(), 15);

    let again = ladder_board(&transport, first.pagination.pages(), false).unwrap();
    let scope = BoardScope::Repository("acme/widgets".into());
    let more =
        fetch_more_board_scoped(&transport, Mode::Authored, &scope, "me", &cfg(), &again).unwrap();
    assert_eq!(
        transport.asked(),
        vec![15, 15],
        "the next refresh and Load more ask for 15 at once"
    );
    assert_eq!(more.pagination.pages(), PageSize::Tiny);
    assert_eq!(more.rows.len(), 30);
}

#[test]
fn a_later_page_refused_at_thirty_goes_to_fifteen() {
    let transport = Ladder::new(50, &[1, 2]);
    let fetched = ladder_board(&transport, PageSize::Small, true).unwrap();
    assert_eq!(transport.asked(), vec![30, 30, 30, 15, 15]);
    assert_eq!(fetched.rows.len(), 50);
    assert_eq!(fetched.pagination.pages(), PageSize::Tiny);
}

/// A refresh does not grow in requests: at 15 rows it sends as many as at
/// 30 (ten a search), 150 rows; Load more goes on to the same 300.
#[test]
fn fifteen_row_pages_keep_a_refresh_to_ten_requests_and_load_more_goes_on() {
    let transport = Ladder::new(400, &[]);
    let mut fetched = ladder_board(&transport, PageSize::Tiny, true).unwrap();
    assert_eq!(transport.asked(), vec![15; 10]);
    assert_eq!(fetched.rows.len(), 150);
    assert!(fetched.truncated);
    assert!(fetched.pagination.can_load_more(Mode::Authored));
    assert!(!fetched.pagination.page_limit_reached(Mode::Authored));

    let scope = BoardScope::Repository("acme/widgets".into());
    while fetched.pagination.can_load_more(Mode::Authored) {
        fetched =
            fetch_more_board_scoped(&transport, Mode::Authored, &scope, "me", &cfg(), &fetched)
                .unwrap();
    }
    assert_eq!(transport.asked(), vec![15; 10]);
    assert_eq!(fetched.rows.len(), 300);
    assert!(fetched.pagination.page_limit_reached(Mode::Authored));
}

/// A later page GitHub gives up on even at 15 rows ends the refresh with
/// the rows already in; the view keeps 15 and nothing is asked again.
#[test]
fn a_later_page_refused_at_fifteen_keeps_the_rows_and_asks_nothing_more() {
    let transport = Ladder::new(200, &[1, 2, 3, 4]);
    let fetched = ladder_board(&transport, PageSize::Full, true).unwrap();
    assert_eq!(transport.asked(), vec![60, 60, 30, 30, 15]);
    assert_eq!(fetched.rows.len(), 60);
    assert_eq!(fetched.pagination.pages(), PageSize::Tiny);
    assert!(fetched.pagination.can_load_more(Mode::Authored));
}

#[test]
fn a_view_only_ever_steps_down() {
    let mut pagination = BoardPagination::default();
    pagination.mark_pages(PageSize::Tiny);
    pagination.mark_small_pages();
    assert_eq!(pagination.pages(), PageSize::Tiny);
    assert_eq!(pagination.restarted().pages(), PageSize::Tiny);
}
