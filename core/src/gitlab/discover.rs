//! The projects the signed-in person is a member of, for the repository
//! picker: directly or through a group, newest activity first, by full path
//! (nested groups kept). Bounded as GitHub's discovery is: 1,000 projects
//! over at most ten requests.

use std::collections::HashSet;

use serde_json::Value;

use super::{checked, invalid, valid_project_path};
use crate::github::gh_cli::{RepoDiscovery, MAX_DISCOVERED_REPOS};
use crate::github::{GhError, GithubTransport};

/// GitLab's largest page for a connection.
const PER_PAGE: usize = 100;
/// Requests one discovery may send.
pub(super) const MAX_PAGES: usize = MAX_DISCOVERED_REPOS.div_ceil(PER_PAGE);

/// Membership includes projects reached through a group. Only the cursor is
/// a variable; the page size and order are fixed.
pub(super) const PROJECTS: &str = "query GitlabProjects($after: String) {
    currentUser { username }
    projects(membership: true, first: 100, after: $after, sort: \"latest_activity_desc\") {
        pageInfo { hasNextPage endCursor }
        nodes { fullPath }
    }
}";

/// Every page in order until there is no next one, 1,000 projects are
/// listed, or ten requests are spent. A page GitLab refuses fails the whole
/// discovery: a partial list would read as all of them.
pub(super) fn projects(
    transport: &dyn GithubTransport,
    signed_out: &GhError,
) -> Result<RepoDiscovery, GhError> {
    let mut repos = Vec::new();
    let mut seen = HashSet::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let vars: Vec<(&str, &str)> = after.as_deref().map(|a| ("after", a)).into_iter().collect();
        let body = checked(transport.graphql(PROJECTS, &vars)?)?;
        if body.pointer("/data/currentUser") == Some(&Value::Null) {
            return Err(signed_out.clone());
        }
        let projects = &body["data"]["projects"];
        let nodes = projects["nodes"]
            .as_array()
            .ok_or_else(|| invalid("missing project nodes"))?;
        let more = projects["pageInfo"]["hasNextPage"]
            .as_bool()
            .ok_or_else(|| invalid("missing pageInfo"))?;
        for (i, node) in nodes.iter().take(PER_PAGE).enumerate() {
            // A node GitLab could not resolve is left out, not a failure.
            let Some(path) = node["fullPath"].as_str() else {
                continue;
            };
            if !valid_project_path(path) {
                return Err(invalid("invalid project fullPath"));
            }
            if seen.insert(path.to_lowercase()) {
                repos.push(path.to_owned());
                if repos.len() == MAX_DISCOVERED_REPOS {
                    return Ok(RepoDiscovery {
                        repos,
                        truncated: more || i + 1 < nodes.len(),
                    });
                }
            }
        }
        let next = projects["pageInfo"]["endCursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if !more {
            return Ok(RepoDiscovery {
                repos,
                truncated: false,
            });
        }
        // A next page without a new cursor would read the same page again.
        if next.is_none() || next == after {
            return Ok(RepoDiscovery {
                repos,
                truncated: true,
            });
        }
        after = next;
    }
    Ok(RepoDiscovery {
        repos,
        truncated: true,
    })
}
