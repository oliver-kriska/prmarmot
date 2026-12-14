//! One lean search per request. All user input goes through string variables;
//! only fixed selections, generated variable names and bounded counts enter the query.

use crate::board::BoardScope;
use crate::github::{GhError, GithubTransport};
use crate::search::RemoteFilter;
use serde_json::Value;

pub(super) const VIEWER: &str =
    "query GitlabViewer { currentUser { username } metadata { version enterprise } }";
pub(super) const VERSION: &str = "query GitlabVersion { metadata { version enterprise } }";
pub(super) const RESOLVE: &str = "query GitlabResolve($path: ID!, $iid: String!) {
    project(fullPath: $path) { mergeRequest(iid: $iid) { id } }
}";

#[derive(Clone, Copy, Debug)]
pub(super) struct Fields {
    pub stack: bool,
    pub counts: bool,
    pub change_requesters: bool,
    pub approval_rules: bool,
    pub review_time: bool,
    /// `mergeTrainCar { index status }`: Premium and up, an Experiment
    /// since 17.2.
    pub merge_train: bool,
}

impl Fields {
    pub fn for_metadata(metadata: &Value) -> Self {
        let version = metadata["version"].as_str().and_then(|s| {
            let mut parts = s.split('.');
            Some((
                parts.next()?.parse::<u32>().ok()?,
                parts.next()?.parse::<u32>().ok()?,
            ))
        });
        // Anonymous metadata is null, including on gitlab.com. Let query
        // validation probe the optional fields; never guess facts from version.
        let since = |v| version.is_none_or(|known| known >= v);
        let ee = metadata["enterprise"].as_bool() != Some(false);
        Self {
            stack: since((19, 1)),
            counts: since((17, 11)),
            change_requesters: ee && since((17, 11)),
            approval_rules: ee,
            review_time: since((19, 3)),
            merge_train: ee && since((17, 2)),
        }
    }

    /// The same selection without `stack`. Search pages always ask this:
    /// on a large project `stack` is what runs past GitLab's limit (one
    /// merge request's walk alone took over 15 s), so it is asked after the
    /// page by [`stacks`], where one slow row cannot cost the page.
    pub fn lighter(self, lighter: bool) -> Self {
        Self {
            stack: self.stack && !lighter,
            ..self
        }
    }

    /// Only validation failures naming known optional fields may reduce the
    /// selection. A missing project or a refused search is not an empty board.
    pub fn downgrade(&mut self, errors: &[Value]) -> bool {
        if errors.is_empty() {
            return false;
        }
        let mut next = *self;
        for e in errors {
            let ext = &e["extensions"];
            if ext["code"] != "undefinedField" {
                return false;
            }
            match (ext["typeName"].as_str(), ext["fieldName"].as_str()) {
                (Some("MergeRequest"), Some("stack")) if self.stack => next.stack = false,
                (
                    Some("MergeRequest"),
                    Some("resolvableDiscussionsCount" | "resolvedDiscussionsCount"),
                ) if self.counts => next.counts = false,
                (Some("MergeRequest"), Some("approvalsRequired" | "approvalsLeft"))
                    if self.approval_rules =>
                {
                    next.approval_rules = false
                }
                (Some("MergeRequest"), Some("changeRequesters")) if self.change_requesters => {
                    next.change_requesters = false
                }
                (Some("UserMergeRequestInteraction"), Some("updatedAt")) if self.review_time => {
                    next.review_time = false
                }
                (Some("MergeRequest"), Some("mergeTrainCar")) if self.merge_train => {
                    next.merge_train = false
                }
                _ => return false,
            }
        }
        *self = next;
        true
    }

    pub fn fragment(self) -> String {
        let mut fields = String::from(
            "fragment Facts on MergeRequest {
            id iid state title webUrl draft createdAt updatedAt
            project { fullPath } sourceProject { fullPath } sourceBranch targetBranch diffHeadSha
            author { username bot } detailedMergeStatus conflicts approved
            approvedBy(first: 100) { nodes { username bot } }
            labels(first: 20) { nodes { title } }
            headPipeline { status jobs(statuses: [FAILED], retried: false, first: 10) {
                nodes { name webPath allowFailure }
            } }
            reviewers(first: 100) { nodes { username bot mergeRequestInteraction { reviewState",
        );
        if self.review_time {
            fields.push_str(" updatedAt");
        }
        fields.push_str(" } } }");
        if self.stack {
            fields.push_str(" stack { iid targetBranch }");
        }
        if self.counts {
            fields.push_str(" resolvableDiscussionsCount resolvedDiscussionsCount");
        }
        if self.approval_rules {
            fields.push_str(" approvalsRequired approvalsLeft");
        }
        if self.change_requesters {
            fields.push_str(" changeRequesters(first: 100) { nodes { username bot } }");
        }
        if self.merge_train {
            fields.push_str(" mergeTrainCar { index status }");
        }
        fields.push_str(" }");
        fields
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Search {
    Authored,
    Requested,
    Available,
    AllOpen,
}

pub(super) struct Request {
    text: String,
    vars: Vec<(String, String)>,
}

impl Request {
    pub fn send(&self, transport: &dyn GithubTransport) -> Result<Value, GhError> {
        transport.graphql(
            &self.text,
            &self
                .vars
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>(),
        )
    }
}

impl Search {
    pub fn page(
        self,
        scope: &BoardScope,
        me: &str,
        first: usize,
        after: Option<&str>,
        filter: &RemoteFilter,
        fields: Fields,
    ) -> Request {
        let mut vars = Vec::new();
        let mut defs = Vec::new();
        let mut bind = |name: &str, ty: &str, value: &str| {
            vars.push((name.to_owned(), value.to_owned()));
            defs.push(format!("${name}: {ty}!"));
        };
        let mut args = format!("state: opened, sort: UPDATED_DESC, first: {first}");
        if let Some(after) = after {
            bind("after", "String", after);
            args.push_str(", after: $after");
        }
        let (root, connection) = if let Some(path) = scope.repository() {
            let root = if let Some(path) = path.strip_prefix("group:") {
                bind("path", "ID", path);
                args.push_str(", includeSubgroups: true");
                "group(fullPath: $path)"
            } else {
                bind("path", "ID", path);
                "project(fullPath: $path)"
            };
            if self != Self::AllOpen {
                bind("me", "String", me);
            }
            args.push_str(match self {
                Self::Authored => ", authorUsername: $me",
                Self::Requested => ", reviewerUsername: $me",
                Self::Available => {
                    ", draft: false, reviewerWildcardId: NONE, not: { authorUsername: $me }"
                }
                Self::AllOpen => "",
            });
            if self == Self::AllOpen {
                if let Some(author) = filter.authors().first() {
                    bind("author", "String", author);
                    args.push_str(", authorUsername: $author");
                }
                if !filter.labels().is_empty() {
                    let mut labels = Vec::new();
                    for (i, label) in filter.labels().iter().enumerate() {
                        bind(&format!("label{i}"), "String", label);
                        labels.push(format!("$label{i}"));
                    }
                    args.push_str(&format!(", labelName: [{}]", labels.join(", ")));
                }
            }
            (root, "mergeRequests")
        } else {
            (
                "currentUser",
                match self {
                    Self::Authored => "authoredMergeRequests",
                    Self::Requested => "reviewRequestedMergeRequests",
                    _ => unreachable!("project/group only"),
                },
            )
        };
        let defs = if defs.is_empty() {
            String::new()
        } else {
            format!("({})", defs.join(", "))
        };
        Request {
            text: format!(
                "query Gitlab{self:?}{defs} {{ scope: {root} {{ prs: {connection}({args}) {{
                count pageInfo {{ hasNextPage endCursor }} nodes {{ ...Facts }}
            }} }} }} {}",
                fields.fragment()
            ),
            vars,
        }
    }
}

pub(super) fn size(path: &str, iids: &[u64]) -> Request {
    let mut defs = vec!["$path: ID!".to_owned()];
    let mut vars = vec![("path".to_owned(), path.to_owned())];
    let mut args = Vec::new();
    for (i, iid) in iids.iter().enumerate() {
        defs.push(format!("$iid{i}: String!"));
        vars.push((format!("iid{i}"), iid.to_string()));
        args.push(format!("$iid{i}"));
    }
    Request {
        text: format!("query GitlabSize({}) {{ project(fullPath: $path) {{ mergeRequests(iids: [{}], first: {}) {{
            nodes {{ id diffStatsSummary {{ additions deletions fileCount }} }}
        }} }} }}", defs.join(", "), args.join(", "), iids.len()),
        vars,
    }
}

/// Projects in one [`stacks`] request. GitLab scores about 8 complexity
/// points a project and a third of one a row (measured with
/// `queryComplexity`, 2026-12-11; the limit is 250): 20 projects of a
/// 60-row page score about 184.
pub(super) const MAX_STACK_PROJECTS: usize = 20;

/// `stack` for rows of one page, by project and iid, the way [`size`] asks
/// for sizes: one aliased `project` per path, at most
/// [`MAX_STACK_PROJECTS`]. Paths and iids go through variables.
pub(super) fn stacks(groups: &[(String, Vec<u64>)]) -> Request {
    let mut defs = Vec::new();
    let mut vars = Vec::new();
    let mut aliases = Vec::new();
    for (p, (path, iids)) in groups.iter().take(MAX_STACK_PROJECTS).enumerate() {
        defs.push(format!("$path{p}: ID!"));
        vars.push((format!("path{p}"), path.clone()));
        let mut args = Vec::new();
        for (i, iid) in iids.iter().enumerate() {
            defs.push(format!("$iid{p}_{i}: String!"));
            vars.push((format!("iid{p}_{i}"), iid.to_string()));
            args.push(format!("$iid{p}_{i}"));
        }
        aliases.push(format!(
            "p{p}: project(fullPath: $path{p}) {{ mergeRequests(iids: [{}], first: {}) {{
            nodes {{ iid stack {{ iid targetBranch }} }}
        }} }}",
            args.join(", "),
            iids.len()
        ));
    }
    Request {
        text: format!(
            "query GitlabStack({}) {{ {} }}",
            defs.join(", "),
            aliases.join(" ")
        ),
        vars,
    }
}

/// Unlike GitHub's `nodes(ids:)`, GitLab takes one MergeRequestID per root
/// field. Small alias batches share a fragment and work across projects.
pub(super) fn by_id(name: &str, ids: &[&str], selection: &str, fragment: &str) -> Request {
    let mut defs = Vec::new();
    let mut vars = Vec::new();
    let mut aliases = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        defs.push(format!("$id{i}: MergeRequestID!"));
        vars.push((format!("id{i}"), (*id).to_owned()));
        aliases.push(format!("mr{i}: mergeRequest(id: $id{i}) {{ {selection} }}"));
    }
    Request {
        text: format!(
            "query Gitlab{name}({}) {{ {} }} {fragment}",
            defs.join(", "),
            aliases.join(" ")
        ),
        vars,
    }
}

pub(super) const TURNS: &str = "id notes(filter: ONLY_COMMENTS, last: 30) { nodes {
    createdAt author { username } position { filePath }
    discussion { id resolved resolvable notes(first: 1) { nodes { author { username } } } }
} }";
