//! Open PR…: a pull request named by a link or a reference, read without
//! changing the board (hub 1411, Task 4; Amp's "Open a PR without changing
//! the board"). Parsing only: nothing here fetches, and nothing reads the
//! clipboard. The reader's own one-PR requests do the rest.

use crate::github::diff::valid_repo;

/// The longest input read; anything longer is refused unread.
pub const MAX_INPUT_BYTES: usize = 2048;

/// One pull request, named by repository and number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRef {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
}

impl PullRef {
    /// "owner/repo#123": what is shown while it loads and when it fails.
    pub fn label(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }

    /// The pull request's page on `host`.
    pub fn url(&self, host: &str) -> String {
        self.url_for(crate::provider::RequestNoun::Pull, host)
    }

    /// [`Self::label`] with the provider's sign: `group/app!12`.
    pub fn label_for(&self, noun: crate::provider::RequestNoun) -> String {
        format!("{}{}{}", self.repo, noun.prefix(), self.number)
    }

    /// [`Self::url`] in the provider's form (`/-/merge_requests/N`).
    pub fn url_for(&self, noun: crate::provider::RequestNoun, host: &str) -> String {
        let kind = noun.choose("pull", "-/merge_requests");
        format!("https://{host}/{}/{kind}/{}", self.repo, self.number)
    }
}

/// Why the input names no pull request this sign-in can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing typed: Open stays disabled and nothing is said.
    Empty,
    /// Neither a pull request link nor a reference.
    NotAPullRequest,
    /// A pull request link on another host than the signed-in one.
    OtherHost { host: String, current: String },
    /// A bare number where no repository is named (All repositories).
    NeedsRepository,
}

impl Refusal {
    /// The sentence under the field, if any ([`Refusal::Empty`] says none).
    pub fn sentence(&self) -> Option<String> {
        self.sentence_for(crate::provider::RequestNoun::Pull)
    }

    /// [`Self::sentence`] in the provider's noun.
    pub fn sentence_for(&self, noun: crate::provider::RequestNoun) -> Option<String> {
        match self {
            Self::Empty => None,
            Self::NotAPullRequest => Some(super::copy::not_a_request(noun).to_owned()),
            Self::OtherHost { host, current } => Some(super::copy::other_host(host, current)),
            Self::NeedsRepository => Some(super::copy::needs_project(noun).to_owned()),
        }
    }
}

/// Reads `input` as a pull request on `host` (the signed-in one):
///
/// - a pull request link, with or without its scheme, including a copied
///   `/files` or `/commits` page, a query or a fragment;
/// - `owner/repo#123`;
/// - `#123` or `123`, meaning `here`: the board's one repository, or the
///   repository of the PR the reader shows. Without one (All repositories)
///   it asks for the repository; it never guesses from a highlighted row.
pub fn parse(input: &str, host: &str, here: Option<&str>) -> Result<PullRef, Refusal> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Refusal::Empty);
    }
    if input.len() > MAX_INPUT_BYTES || input.chars().any(char::is_whitespace) {
        return Err(Refusal::NotAPullRequest);
    }
    if let Some(number) = input.strip_prefix('#').or(Some(input)).and_then(number) {
        return match here.filter(|repo| valid_repo(repo)) {
            Some(repo) => Ok(PullRef {
                repo: repo.to_owned(),
                number,
            }),
            None => Err(Refusal::NeedsRepository),
        };
    }
    if let Some((repo, num)) = input.split_once('#') {
        if !repo.contains("://") && valid_repo(repo) {
            return number(num)
                .map(|number| PullRef {
                    repo: repo.to_owned(),
                    number,
                })
                .ok_or(Refusal::NotAPullRequest);
        }
    }
    link(input, host)
}

/// The exact address an OS delivery may name. Inspect the original bytes:
/// URL normalization can erase dot segments or turn escapes into separators.
/// The caller must still check the signed-in host before opening it.
pub fn app_link(input: &str) -> Option<String> {
    let rest = input.strip_prefix("prmarmot://")?;
    if input.len() > MAX_INPUT_BYTES {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    if !authority.split('.').all(|part| {
        !part.is_empty()
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) || !plain_path(path)
    {
        return None;
    }
    Some(format!("https://{rest}"))
}

/// Unlike pasted references, clicked links must not lose a destination
/// such as a comment, a commit, a query or a line within a file.
pub fn reader_link(input: &str, host: &str) -> bool {
    if input.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((scheme, rest)) = input.split_once("://") else {
        return false;
    };
    let Some((authority, path)) = rest.split_once('/') else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && authority.eq_ignore_ascii_case(host)
        && plain_path(path.strip_suffix("/files").unwrap_or(path))
}

fn plain_path(path: &str) -> bool {
    path.rsplit_once("/pull/")
        .is_some_and(|(repo, n)| valid_repo(repo) && number(n).is_some())
}

/// A pull request link: `[scheme://]HOST/owner/repo/pull/N[/…][?…][#…]`.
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
    let mut segments = rest.split('/');
    let authority = segments.next().unwrap_or_default();
    // Without a scheme, only something that looks like a host is one: an
    // owner never holds a dot.
    if !input.contains("://") && !authority.contains('.') {
        return Err(Refusal::NotAPullRequest);
    }
    let (owner, name, pull, num) = (
        segments.next().unwrap_or_default(),
        segments.next().unwrap_or_default(),
        segments.next().unwrap_or_default(),
        segments.next().unwrap_or_default(),
    );
    let repo = format!("{owner}/{name}");
    let number = number(num).filter(|_| pull == "pull" && valid_repo(&repo));
    let Some(number) = number else {
        return Err(Refusal::NotAPullRequest);
    };
    let authority = authority.to_ascii_lowercase();
    let current = host.to_ascii_lowercase();
    let same = authority == current || authority == format!("www.{current}");
    if !same {
        return Err(Refusal::OtherHost {
            host: authority,
            current: host.to_owned(),
        });
    }
    Ok(PullRef { repo, number })
}

/// A pull request number: digits only, not zero.
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 19 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(repo: &str, number: u64) -> Result<PullRef, Refusal> {
        Ok(PullRef {
            repo: repo.into(),
            number,
        })
    }

    #[test]
    fn app_deliveries_name_only_a_single_pull_on_an_exact_host() {
        for bad in [
            "",
            "https://github.com/o/r/pull/1",
            "prmarmot:///o/r/pull/1",
            "prmarmot://github.com@other.org/o/r/pull/1",
            "prmarmot://user:pass@github.com/o/r/pull/1",
            "prmarmot://github.com:443/o/r/pull/1",
            "prmarmot://git..hub/o/r/pull/1",
            "prmarmot://github.com./o/r/pull/1",
            "prmarmot://github.com/o/r/pull/0",
            "prmarmot://github.com/./r/pull/1",
            "prmarmot://github.com/o/../pull/1",
            "prmarmot://github.com/o%2fr/r/pull/1",
            "prmarmot://github.com/o/r%5C/pull/1",
            "prmarmot://github.com/o/r/pull/1\n",
            "prmarmot://github.com/o/r/pull/1/",
            "prmarmot://github.com/o/r/pull/1/files",
            "prmarmot://github.com/o/r/pull/1?",
            "prmarmot://github.com/o/r/pull/1#",
            "prmarmot://github.com/o/r/pull/+1",
            "prmarmot://github.com/o/r/pull/18446744073709551616",
            "prmarmot://github.com/o/r\u{202e}/pull/1",
            "prmarmot://github.com/o/r/issues/1",
        ] {
            assert_eq!(app_link(bad), None, "{bad:?}");
        }
        let prefix = "prmarmot://git.example.com/o/";
        let repo = "r".repeat(MAX_INPUT_BYTES - prefix.len() - "/pull/1".len());
        assert!(app_link(&format!("{prefix}{repo}/pull/1")).is_some());
        assert!(app_link(&format!("{prefix}{repo}x/pull/1")).is_none());
        let url = app_link("prmarmot://Git.Example.com/my-org/r.v2/pull/42").unwrap();
        assert!(reader_link(&url, "git.example.com"));
        assert_eq!(parse(&url, "git.example.com", None), pr("my-org/r.v2", 42));
        assert!(!reader_link(&url, "example.com"));
    }

    #[test]
    fn clicks_preserve_destinations_that_paste_can_discard() {
        let url = "https://github.com/o/r/pull/3";
        for suffix in [
            "",
            "/files",
            "#comment",
            "/files#diff-a",
            "?w=1",
            "/commits",
            "/checks",
            "/files/",
        ] {
            let address = format!("{url}{suffix}");
            assert_eq!(parse(&address, "github.com", None), pr("o/r", 3));
            assert_eq!(
                reader_link(&address, "github.com"),
                matches!(suffix, "" | "/files")
            );
        }
        for other in [
            "https://www.github.com/o/r/pull/3",
            "https://example.com/o/r/pull/3",
            "prmarmot://github.com/o/r/pull/3",
            "o/r#3",
        ] {
            assert!(!reader_link(other, "github.com"));
        }
    }

    #[test]
    fn links_and_references_name_one_pull_request() {
        let host = "github.com";
        for input in [
            "https://github.com/rust-lang/rust/pull/166833",
            "https://github.com/rust-lang/rust/pull/166833/files",
            "https://github.com/rust-lang/rust/pull/166833/files#diff-abc123",
            "https://github.com/rust-lang/rust/pull/166833/commits?w=1",
            "http://www.github.com/rust-lang/rust/pull/166833",
            "github.com/rust-lang/rust/pull/166833",
            "  rust-lang/rust#166833 ",
        ] {
            assert_eq!(
                parse(input, host, None),
                pr("rust-lang/rust", 166_833),
                "{input}"
            );
        }
        assert_eq!(
            parse("cli/cli.github.io#7", host, None),
            pr("cli/cli.github.io", 7)
        );
    }

    #[test]
    fn a_bare_number_means_the_named_repository_and_never_a_guess() {
        let host = "github.com";
        assert_eq!(
            parse("#123", host, Some("acme/widgets")),
            pr("acme/widgets", 123)
        );
        assert_eq!(
            parse("123", host, Some("acme/widgets")),
            pr("acme/widgets", 123)
        );
        assert_eq!(parse("#123", host, None), Err(Refusal::NeedsRepository));
        assert_eq!(
            Refusal::NeedsRepository.sentence().as_deref(),
            Some("Add the repository, for example owner/repo#123.")
        );
    }

    #[test]
    fn other_hosts_and_other_text_are_refused_in_words() {
        let host = "github.com";
        assert_eq!(parse("   ", host, None), Err(Refusal::Empty));
        assert_eq!(Refusal::Empty.sentence(), None);
        for input in [
            "hello",
            "#0",
            "acme/widgets#",
            "acme/widgets#12a",
            "https://github.com/acme/widgets/issues/12",
            "https://github.com/acme/widgets",
            "https://github.com/acme/widgets/pull/",
            "ftp://github.com/acme/widgets/pull/1",
            "acme/widgets/pull/1",
            "rust-lang/rust #1",
        ] {
            assert_eq!(
                parse(input, host, Some("a/b")),
                Err(Refusal::NotAPullRequest),
                "{input}"
            );
        }
        assert_eq!(
            Refusal::NotAPullRequest.sentence().as_deref(),
            Some("That isn\u{2019}t a pull request link or number.")
        );
        let refused = parse("https://ghe.example.com/acme/widgets/pull/4", host, None);
        assert_eq!(
            refused,
            Err(Refusal::OtherHost {
                host: "ghe.example.com".into(),
                current: "github.com".into()
            })
        );
        assert_eq!(
            refused.unwrap_err().sentence().as_deref(),
            Some("This link is for ghe.example.com. You\u{2019}re signed in to github.com.")
        );
        let long = format!("acme/widgets#{}", "1".repeat(MAX_INPUT_BYTES));
        assert_eq!(parse(&long, host, None), Err(Refusal::NotAPullRequest));
    }

    #[test]
    fn a_reference_is_labelled_and_linked_on_the_signed_in_host() {
        let reference = PullRef {
            repo: "cli/cli".into(),
            number: 15302,
        };
        assert_eq!(reference.label(), "cli/cli#15302");
        assert_eq!(
            reference.url("github.com"),
            "https://github.com/cli/cli/pull/15302"
        );
    }
}
