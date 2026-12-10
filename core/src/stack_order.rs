//! Reading order inside a stack, and what a PR builds on, from the loaded
//! rows alone.
//!
//! Two facts, both presentation: neither changes a category, a blocker, the
//! Note, a count or the sort.
//!
//! - **Review first** (Review queue only): of the reviews requested from you
//!   in one stack or branch tree, the one the others build on. A row is
//!   marked when it waits on you, at least one other row waiting on you
//!   builds on it, and none it builds on waits on you. Order is proven only
//!   by unique valid layer positions within one native stack, or by actual
//!   parent links within an inferred tree: never by sibling order.
//! - **Builds on**: the nearest open loaded PR this one sits on — a lower
//!   layer of the same native stack, or the PR whose head branch is this
//!   one's base. Every loaded row is open (each board search is `is:open`),
//!   so a loaded row proves an open lower layer; a missing row proves
//!   nothing, and no request is made to find out more.
//!
//! [`stack_orders`] reads every loaded row, before any display filter, so a
//! filter never makes an upper layer look first; front ends call it again
//! after a refresh, Load more, the turns follow-up and a snooze change.

use std::collections::HashMap;

use crate::board::{BoardRow, Category, Mode, StackInfo};
use crate::layout::is_approved_section;
use crate::provider::RequestNoun;

/// The row's text after the title's layer prefix in the Review queue.
pub const REVIEW_FIRST: &str = "Review first";

/// The Details label of a lower native layer: "Lower layer: #41 · Open".
pub const LOWER_LAYER_LABEL: &str = "Lower layer";

/// The Details label of the PR whose branch this one targets: "Based on
/// #41 · Open. Merge target: feature/base."
pub const BASED_ON_LABEL: &str = "Based on";

/// How a PR builds on another loaded PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildsOnKind {
    /// A lower layer of the same native stack, proven by GitHub's positions.
    Native,
    /// The PR whose head branch is this PR's base branch.
    Branch,
}

impl BuildsOnKind {
    /// Stable machine key for JSON output.
    pub fn key(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Branch => "branch",
        }
    }
}

/// The nearest open loaded PR a PR builds on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildsOn {
    pub number: u64,
    pub kind: BuildsOnKind,
}

/// What the loaded rows prove about one row's place in its stack or tree.
/// Empty for most rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackOrder {
    /// The requested reviews that build on this one, ascending, when this is
    /// the one to read first ([`REVIEW_FIRST`]); empty otherwise. Review
    /// queue only.
    pub review_before: Vec<u64>,
    /// The nearest open loaded PR this one builds on.
    pub builds_on: Option<BuildsOn>,
    /// This PR's own base branch, where it builds on another PR's branch:
    /// what merging it would merge into.
    pub merge_target: Option<String>,
    /// A native layer's position directly below this one that no loaded PR
    /// claims, while every loaded layer of the stack has a known position.
    pub unloaded_below: Option<u64>,
}

impl StackOrder {
    /// The row shows [`REVIEW_FIRST`].
    pub fn review_first(&self) -> bool {
        !self.review_before.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Native stack identity: repository and GitHub's stack number.
type StackKey<'a> = (&'a str, u64);

/// A native layer's position when it proves something: within the stack's
/// size and claimed by no other loaded row.
fn proven_position(stack: &StackInfo, claims: &HashMap<u64, usize>) -> Option<u64> {
    stack
        .position
        .filter(|&at| at >= 1 && at <= stack.size && claims.get(&at) == Some(&1))
}

fn native(row: &BoardRow) -> Option<&StackInfo> {
    row.stack.as_ref().filter(|stack| stack.branch.is_none())
}

/// Every row's [`StackOrder`], index for index with `rows`. `rows` must be
/// every loaded row of the view, before display filters; `snoozed` says
/// which of them the person snoozed. Linear in the rows per stack; holds no
/// more than the rows given.
pub fn stack_orders(
    rows: &[BoardRow],
    mode: Mode,
    snoozed: impl Fn(&BoardRow) -> bool,
) -> Vec<StackOrder> {
    let mut orders = vec![StackOrder::default(); rows.len()];
    // Waits on you: a review requested from you (a returned thread
    // included), not snoozed. Available, Reviewed and Drafts never do, nor
    // does a provider's notification that is not a standing request.
    let eligible: Vec<bool> = rows
        .iter()
        .map(|row| {
            mode == Mode::Review
                && row.category == Category::Todo
                && row.capabilities.reviewer_requests
                && !snoozed(row)
        })
        .collect();

    // Native stacks: who claims which position.
    let mut natives: HashMap<StackKey, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        if let Some(stack) = native(row) {
            natives
                .entry((row.repo.as_str(), stack.number))
                .or_default()
                .push(i);
        }
    }
    for members in natives.values() {
        let mut claims: HashMap<u64, usize> = HashMap::new();
        for &i in members {
            if let Some(at) = native(&rows[i]).and_then(|s| s.position) {
                *claims.entry(at).or_default() += 1;
            }
        }
        let proven = |i: usize| native(&rows[i]).and_then(|s| proven_position(s, &claims));
        // A layer whose place is unknown could sit in any slot.
        let any_unplaced = members.iter().any(|&i| {
            native(&rows[i])
                .and_then(|s| s.position)
                .is_none_or(|at| at < 1 || at > native(&rows[i]).map_or(0, |s| s.size))
        });
        for &i in members {
            let Some(at) = proven(i) else { continue };
            // The nearest proven lower layer.
            let lower = members
                .iter()
                .filter_map(|&j| proven(j).filter(|&q| q < at).map(|q| (q, j)))
                .max_by_key(|&(q, _)| q);
            if let Some((_, j)) = lower {
                orders[i].builds_on = Some(BuildsOn {
                    number: rows[j].number,
                    kind: BuildsOnKind::Native,
                });
            }
            if at > 1 && !claims.contains_key(&(at - 1)) && !any_unplaced {
                orders[i].unloaded_below = Some(at - 1);
            }
            if !eligible[i] {
                continue;
            }
            // An eligible row below, proven or possibly (an unproven
            // position that could be lower), takes the first place.
            let preceded = members.iter().any(|&j| {
                j != i
                    && eligible[j]
                    && match proven(j) {
                        Some(q) => q < at,
                        None => native(&rows[j])
                            .and_then(|s| s.position)
                            .is_none_or(|q| q < at || q > native(&rows[j]).map_or(0, |s| s.size)),
                    }
            });
            if preceded {
                continue;
            }
            let mut before: Vec<u64> = members
                .iter()
                .filter(|&&j| eligible[j] && proven(j).is_some_and(|q| q > at))
                .map(|&j| rows[j].number)
                .collect();
            before.sort_unstable();
            orders[i].review_before = before;
        }
    }

    // Inferred trees: actual parent links only.
    let mut trees: HashMap<StackKey, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        if let Some(stack) = row.stack.as_ref().filter(|s| s.branch.is_some()) {
            trees
                .entry((row.repo.as_str(), stack.number))
                .or_default()
                .push(i);
        }
    }
    for members in trees.values() {
        let by_number: HashMap<u64, usize> = members.iter().map(|&i| (rows[i].number, i)).collect();
        let parent = |i: usize| -> Option<usize> {
            let number = rows[i].stack.as_ref()?.branch?.parent?;
            by_number.get(&number).copied()
        };
        // Bounded walk: a tree has no cycles, and never more steps than rows.
        let ancestors = |i: usize| -> Vec<usize> {
            let mut out = Vec::new();
            let mut at = i;
            while let Some(p) = parent(at) {
                if out.len() >= members.len() {
                    break;
                }
                out.push(p);
                at = p;
            }
            out
        };
        for &i in members {
            if !eligible[i] || ancestors(i).iter().any(|&a| eligible[a]) {
                continue;
            }
            let mut before: Vec<u64> = members
                .iter()
                .filter(|&&j| eligible[j] && ancestors(j).contains(&i))
                .map(|&j| rows[j].number)
                .collect();
            before.sort_unstable();
            orders[i].review_before = before;
        }
    }

    // Any other branch relation: a branch match into a native stack stays a
    // branch-target fact unless native positions proved more.
    for (i, row) in rows.iter().enumerate() {
        if orders[i].builds_on.is_none() {
            if let Some(number) = row.base_pr {
                orders[i].builds_on = Some(BuildsOn {
                    number,
                    kind: BuildsOnKind::Branch,
                });
            }
        }
        if orders[i]
            .builds_on
            .is_some_and(|on| on.kind == BuildsOnKind::Branch)
        {
            orders[i].merge_target = row.base_ref_name.clone().filter(|b| !b.is_empty());
        }
    }
    orders
}

impl RequestNoun {
    /// The Details sentence and accessible description behind
    /// [`REVIEW_FIRST`]: "Review this before #43." for one later review,
    /// "Other requested reviews build on this one." for several.
    pub fn review_first_detail(self, order: &StackOrder) -> Option<String> {
        match order.review_before.as_slice() {
            [] => None,
            [only] => Some(format!("Review this before {}{only}.", self.prefix())),
            _ => Some("Other requested reviews build on this one.".to_owned()),
        }
    }

    /// The neutral fact beside the Note of an approved PR that builds on an
    /// open loaded PR (My PRs, Involving me, All open): "Lower layer #41 is
    /// open" or "Targets #41’s branch". `None` anywhere else. Never a
    /// blocker: GitHub can land eligible lower layers together, and a PR
    /// merges into its own base branch.
    pub fn builds_on_fact(self, mode: Mode, row: &BoardRow, order: &StackOrder) -> Option<String> {
        if !is_approved_section(mode, row) {
            return None;
        }
        let on = order.builds_on?;
        let prefix = self.prefix();
        Some(match on.kind {
            BuildsOnKind::Native => format!("Lower layer {prefix}{} is open", on.number),
            BuildsOnKind::Branch => format!("Targets {prefix}{}’s branch", on.number),
        })
    }
}

/// [`RequestNoun::review_first_detail`] for pull requests.
pub fn review_first_detail(order: &StackOrder) -> Option<String> {
    RequestNoun::Pull.review_first_detail(order)
}

/// [`RequestNoun::builds_on_fact`] for pull requests.
pub fn builds_on_fact(mode: Mode, row: &BoardRow, order: &StackOrder) -> Option<String> {
    RequestNoun::Pull.builds_on_fact(mode, row, order)
}

#[cfg(test)]
mod tests;
