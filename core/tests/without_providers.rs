//! Core as the iPad builds it: without the `providers` feature. Nothing here
//! names another forge, and nothing a GitHub row does changes.
//!
//! Run with `cargo test -p prmarmot-core --no-default-features
//! --features small-regex --test without_providers` (`make test` does). With
//! the feature on, this file compiles to nothing; the suites that pin the
//! desktop's provider wording run then.
#![cfg(not(feature = "providers"))]

use chrono::{DateTime, Utc};
use prmarmot_core::board::{BoardRow, Mode};
use prmarmot_core::github::GhError;
use prmarmot_core::provider::RequestNoun;
use prmarmot_core::search::{matches_filter, Search, StaleRule};

const FORGES: [&str; 4] = ["gitlab", "pushin", "glab", "merge request"];

fn names_no_other_forge(text: &str) {
    let lower = text.to_lowercase();
    for word in FORGES {
        assert!(!lower.contains(word), "{word:?} in {text:?}");
    }
    assert!(!text.contains("PRMARMOT_"), "an env var name in {text:?}");
}

#[test]
fn the_other_forges_errors_read_without_their_names() {
    for error in [
        GhError::PushinTokenRejected,
        GhError::GitlabNotAuthenticated,
        GhError::GlabNotAuthenticated("gitlab.example.com".into()),
        GhError::GitlabScopeInaccessible("group:acme".into()),
    ] {
        let text = error.to_string();
        // The host or path the error carries is the caller's text, not ours.
        let ours = text
            .replace("gitlab.example.com", "")
            .replace("group:acme", "");
        names_no_other_forge(&ours);
        assert!(!text.is_empty());
    }
    assert_eq!(
        GhError::GitlabNotAuthenticated.to_string(),
        "not signed in to this host — sign in again"
    );
    // GitHub's own sentence is the desktop's, word for word.
    assert_eq!(
        GhError::NotAuthenticated.to_string(),
        "not signed in to GitHub — run `gh auth login`, or `prmarmot-cli auth login`"
    );
}

#[test]
fn message_for_has_no_gitlab_branch() {
    let error = GhError::NeedsRepository;
    assert_eq!(error.message_for("GitLab"), error.to_string());
}

#[test]
fn every_noun_reads_as_a_pull_request() {
    for noun in [RequestNoun::Pull, RequestNoun::Merge] {
        assert_eq!(noun.long(), "pull request");
        assert_eq!(noun.short(), "PR");
        assert_eq!(
            noun.choose("Watched PR merged", "Watched MR merged"),
            "Watched PR merged"
        );
        // GitLab's "Stack from !12" needs the feature: no "from" here.
        assert!(!noun.stack_name(12).contains("from"));
    }
    assert_eq!(RequestNoun::Pull.stack_name(12), "Stack #12");
}

/// The Note's author phrase is the one place the noun was chosen outside
/// `choose`: a GitLab row's "alice's PR · …" read "alice's MR · …".
#[test]
fn a_note_keeps_its_pull_request_author_phrase() {
    let row = BoardRow {
        author: Some("alice".into()),
        note: "alice's PR · waiting on bob".into(),
        ..Default::default()
    };
    let merge = RequestNoun::Merge.note_presentation(&row).tooltip;
    assert_eq!(merge, RequestNoun::Pull.note_presentation(&row).tooltip);
    assert_eq!(merge, "alice's PR · waiting on bob");
    names_no_other_forge(&merge);
}

fn rule() -> StaleRule {
    StaleRule {
        now: DateTime::parse_from_rfc3339("2026-09-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        after_days: 3,
    }
}

/// `is:conflict` on a GitHub row is the row's own flag, as on the desktop:
/// the GitLab-only "mergeability not worked out yet" exclusion never applies.
#[test]
fn is_conflict_on_a_github_row_is_unchanged() {
    let mut row = BoardRow {
        id: "PR_kwDOABCD".into(),
        conflict: true,
        mergeable_unknown: true,
        ..Default::default()
    };
    assert!(matches_filter(&row, "is:conflict", rule()));
    row.conflict = false;
    assert!(!matches_filter(&row, "is:conflict", rule()));

    let search = Search::new("is:conflict", &[]);
    row.conflict = true;
    assert_eq!(search.excluded_unknown_conflicts(&[row]), 0);
}

/// The search text keeps `#7` for every row, whatever its id: GitLab's
/// `!7` needs the feature.
#[test]
fn a_rows_number_is_searched_with_a_hash() {
    let row = BoardRow {
        id: "gid://gitlab/MergeRequest/700".into(),
        number: 7,
        title: "Group the board".into(),
        ..Default::default()
    };
    assert!(matches_filter(&row, "#7", rule()));
    assert!(!matches_filter(&row, "!7", rule()));
}

/// GitLab's "project" sentences need the feature: here every noun keeps
/// "repository", byte for byte.
#[test]
fn every_noun_says_repository() {
    use prmarmot_core::github::diff::ReaderError;
    use prmarmot_core::reader::copy::{failure_for, NO_ACCESS};
    use prmarmot_core::search::SEARCH_HELP;
    use prmarmot_core::status::EmptyAction;
    for noun in [RequestNoun::Pull, RequestNoun::Merge] {
        assert_eq!(
            noun.all_open_needs_repository(),
            "Pick a repository to see all of its open PRs."
        );
        assert_eq!(
            noun.queue_empty(Mode::AllOpen, false, false).text,
            "No open PRs in this repository"
        );
        assert_eq!(
            noun.all_open_no_match_text("label:x"),
            "No open PRs in this repository match label:x."
        );
        assert_eq!(
            EmptyAction::ShowAllRepositories.label_for(noun),
            "Show all repositories"
        );
        assert_eq!(noun.search_help(), SEARCH_HELP);
        let denied = ReaderError::Gh(GhError::Http {
            status: 403,
            message: "forbidden".into(),
        });
        assert_eq!(failure_for(&denied, noun), NO_ACCESS);
    }
    assert_eq!(SEARCH_HELP[0].0, "Search one label, author, or repo");
}
