//! Open MR…: a GitLab merge request named by a link or a reference, read
//! the same way as Open PR… on GitHub (`crate::reader::open`). Parsing only:
//! nothing here fetches.

use crate::reader::open::{PullRef, Refusal, MAX_INPUT_BYTES};

use super::valid_project_path;

/// Reads `input` as a merge request on `host` (the signed-in one):
///
/// - a merge request link, with or without its scheme, including a copied
///   `/diffs`, `/commits` or `/pipelines` page, a query or a fragment, and
///   the older form without `/-/`;
/// - `group/subgroup/project!123`;
/// - `!123` or `123`, meaning `here` (the board's one project, or the
///   project of the merge request the reader shows). `#123` names an issue
///   on GitLab, so it is refused.
pub fn parse(input: &str, host: &str, here: Option<&str>) -> Result<PullRef, Refusal> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Refusal::Empty);
    }
    if input.len() > MAX_INPUT_BYTES || input.chars().any(char::is_whitespace) {
        return Err(Refusal::NotAPullRequest);
    }
    if let Some(number) = input.strip_prefix('!').or(Some(input)).and_then(number) {
        return match here.filter(|project| valid_project_path(project)) {
            Some(project) => Ok(PullRef {
                repo: project.to_owned(),
                number,
            }),
            None => Err(Refusal::NeedsRepository),
        };
    }
    if let Some((project, num)) = input.rsplit_once('!') {
        if !project.contains("://") && valid_project_path(project) {
            return number(num)
                .map(|number| PullRef {
                    repo: project.to_owned(),
                    number,
                })
                .ok_or(Refusal::NotAPullRequest);
        }
    }
    link(input, host)
}

/// The sentence under the field: a `#` and digits names an issue on GitLab
/// and gets its own sentence, with the number as typed, and so does
/// `group/project#45` with the project as typed; anything else is the
/// refusal's own sentence.
pub fn refusal(input: &str, here: Option<&str>, refusal: &Refusal) -> Option<String> {
    let input = input.trim();
    if let (Refusal::NotAPullRequest, Some(digits)) = (
        refusal,
        input
            .strip_prefix('#')
            .filter(|digits| number(digits).is_some()),
    ) {
        return Some(issue_reference(digits, here));
    }
    match (refusal, project_issue_sentence(input)) {
        (Refusal::NotAPullRequest, Some(sentence)) => Some(sentence),
        _ => refusal.sentence_for(crate::provider::RequestNoun::Merge),
    }
}

/// "group/project#45 refers to an issue. To open a merge request, use
/// group/project!45." for a project's issue reference typed where a merge
/// request is meant (Open MR…, the CLI's `--pr`); `None` for anything else,
/// a link's fragment included.
pub fn project_issue_sentence(input: &str) -> Option<String> {
    let (project, digits) = project_issue(input.trim())?;
    Some(format!(
        "{project}#{digits} refers to an issue. To open a merge request, use {project}!{digits}."
    ))
}

/// `group/…/project#45`: a project path and an issue number, as typed. A
/// link's `#` is its fragment, never an issue: nothing with a scheme, and
/// nothing whose first segment reads as a host (has a dot).
fn project_issue(input: &str) -> Option<(&str, &str)> {
    if input.contains("://") {
        return None;
    }
    let (project, digits) = input.rsplit_once('#')?;
    let first = project.split('/').next().unwrap_or_default();
    (valid_project_path(project) && !first.contains('.') && number(digits).is_some())
        .then_some((project, digits))
}

/// "#123 refers to an issue. To open a merge request, use !123.", or
/// `group/project!123` where no project is on screen.
fn issue_reference(digits: &str, here: Option<&str>) -> String {
    let instead = match here.filter(|project| valid_project_path(project)) {
        Some(_) => format!("!{digits}"),
        None => format!("group/project!{digits}"),
    };
    format!("#{digits} refers to an issue. To open a merge request, use {instead}.")
}

/// `[scheme://]HOST/group/…/project/-/merge_requests/N[/…][?…][#…]`, or the
/// same without `-`.
fn link(input: &str, host: &str) -> Result<PullRef, Refusal> {
    let rest = match input.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") =>
        {
            rest
        }
        Some(_) => return Err(Refusal::NotAPullRequest),
        None => input,
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // Without a scheme, only something that looks like a host is one.
    if !input.contains("://") && !authority.contains('.') {
        return Err(Refusal::NotAPullRequest);
    }
    let segments: Vec<&str> = path.split('/').collect();
    let at = segments
        .iter()
        .position(|segment| *segment == "merge_requests")
        .ok_or(Refusal::NotAPullRequest)?;
    let project_end = match at.checked_sub(1).map(|i| segments[i]) {
        Some("-") => at - 1,
        _ => at,
    };
    let project = segments[..project_end].join("/");
    let number = segments
        .get(at + 1)
        .and_then(|num| number(num))
        .filter(|_| valid_project_path(&project))
        .ok_or(Refusal::NotAPullRequest)?;
    let authority = authority.to_ascii_lowercase();
    if authority != host.to_ascii_lowercase() {
        return Err(Refusal::OtherHost {
            host: authority,
            current: host.to_owned(),
        });
    }
    Ok(PullRef {
        repo: project,
        number,
    })
}

/// A merge request number (its iid): digits only, not zero.
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 19 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mr(project: &str, number: u64) -> Result<PullRef, Refusal> {
        Ok(PullRef {
            repo: project.into(),
            number,
        })
    }

    #[test]
    fn links_and_references_name_one_merge_request() {
        let host = "gitlab.example";
        for input in [
            "https://gitlab.example/team/sub/app/-/merge_requests/42",
            "https://gitlab.example/team/sub/app/-/merge_requests/42/diffs",
            "https://gitlab.example/team/sub/app/-/merge_requests/42/diffs#note_9",
            "https://gitlab.example/team/sub/app/-/merge_requests/42/commits?w=1",
            "http://GitLab.Example/team/sub/app/-/merge_requests/42",
            "gitlab.example/team/sub/app/-/merge_requests/42",
            "https://gitlab.example/team/sub/app/merge_requests/42",
            "  team/sub/app!42 ",
        ] {
            assert_eq!(parse(input, host, None), mr("team/sub/app", 42), "{input}");
        }
        assert_eq!(parse("team/app.js!7", host, None), mr("team/app.js", 7));
    }

    #[test]
    fn a_bare_number_means_the_named_project_and_a_hash_is_an_issue() {
        let host = "gitlab.example";
        assert_eq!(parse("!12", host, Some("team/app")), mr("team/app", 12));
        assert_eq!(parse("12", host, Some("team/app")), mr("team/app", 12));
        assert_eq!(parse("!12", host, None), Err(Refusal::NeedsRepository));
        assert_eq!(
            parse("#12", host, Some("team/app")),
            Err(Refusal::NotAPullRequest)
        );
    }

    #[test]
    fn other_hosts_and_other_links_are_refused() {
        let host = "gitlab.example";
        assert_eq!(
            parse("https://gitlab.com/team/app/-/merge_requests/3", host, None),
            Err(Refusal::OtherHost {
                host: "gitlab.com".into(),
                current: host.into()
            })
        );
        for input in [
            "https://gitlab.example/team/app/-/issues/3",
            "https://gitlab.example/team/app/-/merge_requests/0",
            "https://gitlab.example/team/app/-/merge_requests/",
            "https://gitlab.example/app/-/merge_requests/3",
            "https://gitlab.example/-/merge_requests/3",
            "https://gitlab.example/team/../app/-/merge_requests/3",
            "ftp://gitlab.example/team/app/-/merge_requests/3",
            "team/app#3",
            "team!3",
            "team/app!3x",
            "https://github.com/team/app/pull/3",
            "team/app !3",
        ] {
            assert_eq!(
                parse(input, host, None),
                Err(Refusal::NotAPullRequest),
                "{input}"
            );
        }
        let long = format!("team/app!{}", "1".repeat(MAX_INPUT_BYTES));
        assert_eq!(parse(&long, host, None), Err(Refusal::NotAPullRequest));
        assert_eq!(parse(" ", host, None), Err(Refusal::Empty));
    }

    struct Never;

    impl crate::github::GithubTransport for Never {
        fn graphql(
            &self,
            _: &str,
            _: &[(&str, &str)],
        ) -> Result<serde_json::Value, crate::github::GhError> {
            unreachable!("parsing never fetches")
        }
    }

    /// The provider reads its own links: GitLab's sheet takes a merge
    /// request link and refuses a pull request one, GitHub's the reverse.
    #[test]
    fn each_provider_reads_its_own_links() {
        use crate::provider::{Provider, RequestNoun};
        let gitlab = super::super::GitlabProvider::new(std::sync::Arc::new(Never));
        assert!(gitlab.opens_links());
        let link = "https://gitlab.example/team/app/-/merge_requests/7";
        let pulled = gitlab.open_reference(link, "gitlab.example", None).unwrap();
        assert_eq!(pulled.label_for(RequestNoun::Merge), "team/app!7");
        // Without `providers` no GitLab provider reaches a user, and the
        // URL would be built with GitHub's `pull` path: asserted only where
        // it can be opened.
        #[cfg(feature = "providers")]
        assert_eq!(pulled.url_for(RequestNoun::Merge, "gitlab.example"), link);
        assert_eq!(
            gitlab.open_reference(
                "https://gitlab.example/team/app/pull/7",
                "gitlab.example",
                None
            ),
            Err(Refusal::NotAPullRequest)
        );
        let github = crate::github::provider::GithubProvider::for_cli("github.com");
        assert_eq!(
            github.open_reference("https://github.com/team/app/pull/7", "github.com", None),
            crate::reader::open::parse("https://github.com/team/app/pull/7", "github.com", None)
        );
        assert_eq!(
            github.open_reference("team/app!7", "github.com", None),
            Err(Refusal::NotAPullRequest)
        );
        // A `#` reference names an issue on GitLab: its own sentence, with
        // the number as typed; with no project on screen, the full form.
        let said = |input: &str, here: Option<&str>| {
            let refused = gitlab
                .open_reference(input, "gitlab.example", here)
                .unwrap_err();
            gitlab.open_refusal(input, here, &refused)
        };
        assert_eq!(
            said("#45", Some("team/app")).as_deref(),
            Some("#45 refers to an issue. To open a merge request, use !45.")
        );
        assert_eq!(
            said(" #045 ", None).as_deref(),
            Some("#045 refers to an issue. To open a merge request, use group/project!045.")
        );
        // A project and `#` name that project's issue: the path as typed,
        // subgroups and all, whatever project is on screen.
        assert_eq!(
            said("team/app#45", None).as_deref(),
            Some("team/app#45 refers to an issue. To open a merge request, use team/app!45.")
        );
        assert_eq!(
            said(" team/sub/app#045 ", Some("other/project")).as_deref(),
            Some(
                "team/sub/app#045 refers to an issue. To open a merge request, use team/sub/app!045."
            )
        );
        // A merge request link keeps its fragment and opens.
        assert_eq!(
            gitlab
                .open_reference(
                    "https://gitlab.example/team/app/-/merge_requests/7#note_45",
                    "gitlab.example",
                    None
                )
                .map(|pull| pull.number),
            Ok(7)
        );
        // A link's fragment is not an issue, and neither is a bad path or
        // number.
        for input in [
            "https://gitlab.example/team/app#45",
            "gitlab.example/team/app#45",
            "app#45",
            "team/app#0",
            "team/app#4x",
            "team/app#",
        ] {
            assert!(
                !said(input, None).is_some_and(|s| s.contains("refers to an issue")),
                "{input}"
            );
        }
        assert_eq!(
            said("!45", None).as_deref(),
            Some(crate::provider::said(
                "Add the project, for example group/project!123.",
                "Add the repository, for example owner/repo#123."
            ))
        );
        // GitHub's sheet says what it always said.
        let refused = github.open_reference("#x", "github.com", None).unwrap_err();
        assert_eq!(
            github.open_refusal("#x", None, &refused),
            refused.sentence()
        );
        assert_eq!(
            Refusal::NeedsRepository
                .sentence_for(RequestNoun::Merge)
                .as_deref(),
            Some(crate::provider::said(
                "Add the project, for example group/project!123.",
                "Add the repository, for example owner/repo#123."
            ))
        );
        assert_eq!(
            Refusal::NotAPullRequest.sentence(),
            Refusal::NotAPullRequest.sentence_for(RequestNoun::Pull)
        );
    }
}

/// A real merge request link, parsed and then read by the reader's identity
/// request, through the signed-in `glab`: `cargo test -p prmarmot-core
/// --features http --lib gitlab::open::live -- --ignored --nocapture`.
#[cfg(all(test, feature = "http"))]
mod live {
    use crate::gitlab::http::GlabTransport;
    use crate::gitlab::GitlabProvider;
    use crate::provider::{Provider, RequestNoun};

    #[test]
    #[ignore = "live, read-only, needs a glab login for gitlab.com"]
    fn a_public_link_opens_its_merge_request() {
        let provider = GitlabProvider::new(std::sync::Arc::new(
            GlabTransport::new("gitlab.com").unwrap(),
        ));
        let link = "https://gitlab.com/gitlab-org/gitlab/-/merge_requests/272273/diffs";
        let named = provider.open_reference(link, "gitlab.com", None).unwrap();
        let pull = provider.reader_identity(&named.repo, named.number).unwrap();
        println!(
            "{} -> {} {:?} {} files, {}",
            named.label_for(RequestNoun::Merge),
            pull.reference_for(RequestNoun::Merge),
            pull.state,
            pull.changed_files,
            pull.html_url
        );
        assert_eq!(
            (pull.repo.as_str(), pull.number),
            ("gitlab-org/gitlab", 272273)
        );
    }
}
