//! Moving between the layers of a stack or the PRs of a branch tree from
//! inside the reader (spec R47-R49, §5 "Stack" and "Branch tree" rows).
//!
//! Built only from what the board has loaded: a native stack's own
//! position metadata, or a branch tree the board inferred from loaded PRs'
//! branch targets. Visited order never supplies a missing relation, a gap
//! is never jumped, nothing wraps and nothing is prefetched.

use crate::board::BoardRow;
use crate::provider::RequestNoun;

/// One PR the reader can switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub number: u64,
    pub title: String,
}

/// Where the current PR sits among the loaded PRs related to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layers {
    /// A native stack: the forge's own position metadata. Its own number
    /// keeps `#` on every forge (a stack, not a request).
    Native {
        /// Whose requests these are: `#` or `!` before their numbers.
        noun: RequestNoun,
        stack: u64,
        size: u64,
        /// `None`: GitHub gave no position for the current PR.
        position: Option<u64>,
        /// Loaded layers by position, one PR per position, sorted. A
        /// position two loaded PRs claim is left out: it proves neither.
        loaded: Vec<(u64, Layer)>,
    },
    /// A branch tree inferred from loaded PRs: no layer numbers.
    Tree {
        /// Whose requests these are: `#` or `!` before their numbers.
        noun: RequestNoun,
        /// The loaded PR whose head branch this one targets.
        parent: Option<Layer>,
        /// Loaded PRs that target this one's head branch.
        children: Vec<Layer>,
    },
}

/// What a step to the previous or next layer does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Open this PR.
    To(Layer),
    /// More than one child: the reader offers a chooser.
    Choose(Vec<Layer>),
    /// Nothing verified that way: the control is disabled.
    Unavailable,
}

/// One line of the layer menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub label: String,
    /// `None`: shown but not selectable (a missing layer).
    pub target: Option<Layer>,
    pub current: bool,
}

impl Layers {
    /// The layers around `current`, from the rows the board has loaded.
    /// `None` when it is in no stack or tree.
    pub fn of(current: &BoardRow, rows: &[BoardRow]) -> Option<Layers> {
        Self::of_for(RequestNoun::Pull, current, rows)
    }

    /// [`Layers::of`], named in `noun`'s numbers (`!12` on GitLab).
    pub fn of_for(noun: RequestNoun, current: &BoardRow, rows: &[BoardRow]) -> Option<Layers> {
        let stack = current.stack.as_ref()?;
        let same = |row: &&BoardRow| {
            row.repo == current.repo
                && row.number != current.number
                && row.stack.as_ref().is_some_and(|s| s.number == stack.number)
        };
        let layer = |row: &BoardRow| Layer {
            number: row.number,
            title: row.title.clone(),
        };
        match &stack.branch {
            None => {
                let mut claims: Vec<(u64, &BoardRow)> = rows
                    .iter()
                    .filter(same)
                    .filter(|row| row.stack.as_ref().is_some_and(|s| s.branch.is_none()))
                    .filter_map(|row| row.stack.as_ref()?.position.map(|p| (p, row)))
                    .collect();
                if let Some(at) = stack.position {
                    claims.push((at, current));
                }
                claims.sort_by_key(|(at, row)| (*at, row.number));
                let mut loaded = Vec::new();
                for (at, row) in &claims {
                    let twice = claims.iter().filter(|(p, _)| p == at).count() > 1;
                    if !twice && *at >= 1 && *at <= stack.size {
                        loaded.push((*at, layer(row)));
                    }
                }
                Some(Layers::Native {
                    noun,
                    stack: stack.number,
                    size: stack.size,
                    position: stack.position,
                    loaded,
                })
            }
            Some(branch) => {
                let parent = branch.parent.and_then(|number| {
                    let found: Vec<&BoardRow> = rows
                        .iter()
                        .filter(same)
                        .filter(|row| row.number == number)
                        .collect();
                    // One loaded PR by that number, or no edge.
                    (found.len() == 1).then(|| layer(found[0]))
                });
                let mut children: Vec<Layer> = rows
                    .iter()
                    .filter(same)
                    .filter(|row| {
                        row.stack
                            .as_ref()
                            .and_then(|s| s.branch)
                            .is_some_and(|b| b.parent == Some(current.number))
                    })
                    .map(layer)
                    .collect();
                children.sort_by_key(|c| c.number);
                children.dedup_by_key(|c| c.number);
                Some(Layers::Tree {
                    noun,
                    parent,
                    children,
                })
            }
        }
    }

    /// The current layer's own position when it is proven: in `loaded`.
    fn at(&self) -> Option<u64> {
        match self {
            Layers::Native {
                position, loaded, ..
            } => position.filter(|p| loaded.iter().any(|(at, _)| at == p)),
            Layers::Tree { .. } => None,
        }
    }

    fn loaded_at(&self, at: u64) -> Option<Layer> {
        match self {
            Layers::Native { loaded, .. } => loaded
                .iter()
                .find(|(p, _)| *p == at)
                .map(|(_, layer)| layer.clone()),
            Layers::Tree { .. } => None,
        }
    }

    /// Previous layer (a stack) or parent (a tree).
    pub fn previous(&self) -> Step {
        match self {
            Layers::Native { .. } => self
                .at()
                .and_then(|at| at.checked_sub(1))
                .filter(|&at| at >= 1)
                .and_then(|at| self.loaded_at(at))
                .map_or(Step::Unavailable, Step::To),
            Layers::Tree { parent, .. } => parent.clone().map_or(Step::Unavailable, Step::To),
        }
    }

    /// Next layer (a stack) or child (a tree; a chooser at a fork).
    pub fn next(&self) -> Step {
        match self {
            Layers::Native { size, .. } => self
                .at()
                .map(|at| at + 1)
                .filter(|at| at <= size)
                .and_then(|at| self.loaded_at(at))
                .map_or(Step::Unavailable, Step::To),
            Layers::Tree { children, .. } => match children.as_slice() {
                [] => Step::Unavailable,
                [only] => Step::To(only.clone()),
                many => Step::Choose(many.to_vec()),
            },
        }
    }

    /// The bar's label: "Stack #7 · Layer 2 of 4", "Stack #7 · 4 layers ·
    /// position unknown", or "Branch tree".
    /// The sign before every request number these layers name: `#`, or
    /// `!` on GitLab. A native stack's own number keeps `#`.
    pub fn sign(&self) -> char {
        match self {
            Layers::Native { noun, .. } | Layers::Tree { noun, .. } => noun.prefix(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Layers::Native {
                noun, stack, size, ..
            } => {
                let stack = noun.stack_name(*stack);
                match self.at() {
                    Some(at) => format!("{stack} \u{b7} Layer {at} of {size}"),
                    None => format!("{stack} \u{b7} {size} layers \u{b7} position unknown"),
                }
            }
            Layers::Tree { .. } => "Branch tree".into(),
        }
    }

    /// The narrow bar's label: "Layer 2 of 4", or the full one.
    pub fn short_label(&self) -> String {
        match (self, self.at()) {
            (Layers::Native { size, .. }, Some(at)) => format!("Layer {at} of {size}"),
            _ => self.label(),
        }
    }

    /// The menu's heading: "Stack #7 · 3 of 4 layers loaded", or for a
    /// tree "Parent #41" / "Root among loaded PRs".
    pub fn heading(&self) -> String {
        let sign = self.sign();
        match self {
            Layers::Native {
                noun,
                stack,
                size,
                loaded,
                ..
            } => format!(
                "{} \u{b7} {} of {size} layers loaded",
                noun.stack_name(*stack),
                loaded.len()
            ),
            Layers::Tree { noun, parent, .. } => match parent {
                Some(parent) => format!("Parent {sign}{}", parent.number),
                None => noun
                    .choose("Root among loaded PRs", "Root among loaded MRs")
                    .into(),
            },
        }
    }

    /// Every destination by name: a stack's positions in order with its
    /// missing ones disabled, or a tree's parent and children.
    pub fn menu(&self, current: u64) -> Vec<MenuEntry> {
        let sign = self.sign();
        match self {
            Layers::Native { size, loaded, .. } => {
                let mut entries = Vec::new();
                // A stack longer than this lists only what is loaded.
                let every = *size <= MAX_LISTED_POSITIONS;
                for at in 1..=(*size).min(MAX_LISTED_POSITIONS) {
                    match self.loaded_at(at) {
                        Some(layer) => entries.push(MenuEntry {
                            label: format!("{at}  {sign}{}  {}", layer.number, layer.title),
                            current: layer.number == current,
                            target: Some(layer),
                        }),
                        None if every => entries.push(MenuEntry {
                            label: format!("Layer {at} not loaded"),
                            target: None,
                            current: false,
                        }),
                        None => {}
                    }
                }
                if !every {
                    for (at, layer) in loaded.iter().filter(|(at, _)| *at > MAX_LISTED_POSITIONS) {
                        entries.push(MenuEntry {
                            label: format!("{at}  {sign}{}  {}", layer.number, layer.title),
                            current: layer.number == current,
                            target: Some(layer.clone()),
                        });
                    }
                }
                entries
            }
            Layers::Tree {
                parent, children, ..
            } => {
                let mut entries = Vec::new();
                if let Some(parent) = parent {
                    entries.push(MenuEntry {
                        label: format!("Parent {sign}{}  {}", parent.number, parent.title),
                        target: Some(parent.clone()),
                        current: false,
                    });
                }
                for child in children {
                    entries.push(MenuEntry {
                        label: format!("Child {sign}{}  {}", child.number, child.title),
                        target: Some(child.clone()),
                        current: false,
                    });
                }
                entries
            }
        }
    }

    /// Previous control's name: "Previous layer" or "Parent #41".
    pub fn previous_label(&self) -> String {
        let sign = self.sign();
        match (self, self.previous()) {
            (Layers::Tree { .. }, Step::To(parent)) => format!("Parent {sign}{}", parent.number),
            (Layers::Tree { .. }, _) => "Parent not loaded".into(),
            _ => "Previous layer".into(),
        }
    }

    /// Next control's name: "Next layer", "Child #44" or "Choose child (2)".
    pub fn next_label(&self) -> String {
        let sign = self.sign();
        match (self, self.next()) {
            (Layers::Tree { .. }, Step::To(child)) => format!("Child {sign}{}", child.number),
            (Layers::Tree { .. }, Step::Choose(many)) => format!("Choose child ({})", many.len()),
            (Layers::Tree { .. }, Step::Unavailable) => "No child loaded".into(),
            _ => "Next layer".into(),
        }
    }
}

/// A native stack longer than this lists its loaded layers only, not a
/// "not loaded" line for every position.
pub const MAX_LISTED_POSITIONS: u64 = 30;

/// The switch failure page's way back (R49).
pub fn return_to(number: u64) -> String {
    return_to_for(RequestNoun::Pull, number)
}

/// [`return_to`] in `noun`'s numbers.
pub fn return_to_for(noun: RequestNoun, number: u64) -> String {
    format!("Return to {}{number}", noun.prefix())
}

/// A switch that could not open its destination (R49).
pub fn could_not_open(number: u64) -> String {
    could_not_open_for(RequestNoun::Pull, number)
}

/// [`could_not_open`] in `noun`'s numbers.
pub fn could_not_open_for(noun: RequestNoun, number: u64) -> String {
    format!("Couldn\u{2019}t open {}{number}.", noun.prefix())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BranchLayer, StackInfo};

    fn row(number: u64, stack: u64, size: u64, position: Option<u64>) -> BoardRow {
        BoardRow {
            id: format!("PR_{number}"),
            repo: "tools/demo".into(),
            number,
            title: format!("Title {number}"),
            stack: Some(StackInfo {
                number: stack,
                size,
                base_ref_name: "main".into(),
                position,
                branch: None,
            }),
            ..Default::default()
        }
    }

    fn tree(number: u64, parent: Option<u64>) -> BoardRow {
        let mut row = row(number, 1, 4, None);
        row.stack.as_mut().unwrap().branch = Some(BranchLayer { parent, depth: 0 });
        row
    }

    #[test]
    fn a_stack_steps_only_between_loaded_adjacent_layers_and_never_wraps() {
        // Layers 1, 2 and 4 of 4 loaded; 3 is a gap.
        let rows = vec![
            row(41, 7, 4, Some(1)),
            row(42, 7, 4, Some(2)),
            row(44, 7, 4, Some(4)),
        ];
        let at = |n: u64| Layers::of(rows.iter().find(|r| r.number == n).unwrap(), &rows).unwrap();
        let two = at(42);
        assert_eq!(two.label(), "Stack #7 \u{b7} Layer 2 of 4");
        assert_eq!(two.short_label(), "Layer 2 of 4");
        assert_eq!(two.heading(), "Stack #7 \u{b7} 3 of 4 layers loaded");
        assert!(matches!(two.previous(), Step::To(Layer { number: 41, .. })));
        // The gap is never jumped.
        assert_eq!(two.next(), Step::Unavailable);
        // Bounds: no wrap either way.
        assert_eq!(at(41).previous(), Step::Unavailable);
        assert_eq!(at(44).next(), Step::Unavailable);
        assert_eq!(at(44).previous(), Step::Unavailable, "3 is not loaded");
        // The menu names every position; the missing one is disabled; a
        // known nonadjacent layer is selectable by name.
        let menu = two.menu(42);
        let labels: Vec<&str> = menu.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "1  #41  Title 41",
                "2  #42  Title 42",
                "Layer 3 not loaded",
                "4  #44  Title 44"
            ]
        );
        assert!(menu[1].current && menu[2].target.is_none());
        assert_eq!(menu[3].target.as_ref().unwrap().number, 44);
    }

    /// On GitLab every merge request these layers name is `!N`, a tree's
    /// root is among loaded MRs, and a native stack is named from its first
    /// merge request. GitHub's words are what `of` always gave.
    #[test]
    fn gitlab_layers_name_merge_requests_with_their_sign() {
        let rows = vec![row(41, 7, 3, Some(1)), row(42, 7, 3, Some(2))];
        let stack = Layers::of_for(RequestNoun::Merge, &rows[1], &rows).unwrap();
        assert_eq!(stack.sign(), '!');
        assert_eq!(
            stack.label(),
            crate::provider::said(
                "Stack from !7 \u{b7} Layer 2 of 3",
                "Stack !7 \u{b7} Layer 2 of 3"
            )
        );
        assert_eq!(
            Layers::of(&rows[1], &rows).unwrap().label(),
            "Stack #7 \u{b7} Layer 2 of 3"
        );
        let labels: Vec<String> = stack.menu(42).into_iter().map(|e| e.label).collect();
        assert_eq!(
            labels,
            ["1  !41  Title 41", "2  !42  Title 42", "Layer 3 not loaded"]
        );
        assert_eq!(
            Layers::of(&rows[1], &rows),
            Layers::of_for(RequestNoun::Pull, &rows[1], &rows)
        );

        let rows = vec![
            tree(40, None),
            tree(41, Some(40)),
            tree(42, Some(41)),
            tree(43, Some(41)),
        ];
        let middle = Layers::of_for(RequestNoun::Merge, &rows[1], &rows).unwrap();
        assert_eq!(middle.heading(), "Parent !40");
        assert_eq!(middle.previous_label(), "Parent !40");
        let labels: Vec<String> = middle.menu(41).into_iter().map(|e| e.label).collect();
        assert_eq!(
            labels,
            [
                "Parent !40  Title 40",
                "Child !42  Title 42",
                "Child !43  Title 43"
            ]
        );
        let root = Layers::of_for(RequestNoun::Merge, &rows[0], &rows).unwrap();
        assert_eq!(root.next_label(), "Child !41");
        #[cfg(feature = "providers")]
        assert_eq!(root.heading(), "Root among loaded MRs");
        assert_eq!(
            Layers::of(&rows[0], &rows).unwrap().heading(),
            "Root among loaded PRs"
        );
        assert_eq!(return_to_for(RequestNoun::Merge, 41), "Return to !41");
        assert_eq!(
            could_not_open_for(RequestNoun::Merge, 41),
            "Couldn\u{2019}t open !41."
        );
        assert_eq!(return_to(41), "Return to #41");
        assert_eq!(could_not_open(41), "Couldn\u{2019}t open #41.");
    }

    #[test]
    fn an_unknown_position_steps_nowhere_and_says_so() {
        let rows = vec![row(41, 7, 4, Some(1)), row(42, 7, 4, None)];
        let layers = Layers::of(&rows[1], &rows).unwrap();
        assert_eq!(
            layers.label(),
            "Stack #7 \u{b7} 4 layers \u{b7} position unknown"
        );
        assert_eq!(layers.previous(), Step::Unavailable);
        assert_eq!(layers.next(), Step::Unavailable);
        // Still reachable by name.
        assert_eq!(
            layers.menu(42)[0].target.as_ref().map(|l| l.number),
            Some(41)
        );
    }

    #[test]
    fn a_position_two_prs_claim_proves_neither() {
        let rows = vec![
            row(41, 7, 3, Some(1)),
            row(42, 7, 3, Some(2)),
            row(52, 7, 3, Some(2)),
        ];
        let layers = Layers::of(&rows[0], &rows).unwrap();
        assert_eq!(layers.next(), Step::Unavailable);
        assert_eq!(layers.menu(41)[1].label, "Layer 2 not loaded");
        // And from one of the claimants, its own position is not proven.
        assert!(Layers::of(&rows[1], &rows)
            .unwrap()
            .label()
            .contains("unknown"));
    }

    #[test]
    fn another_repository_or_stack_is_never_a_layer() {
        let mut other_repo = row(43, 7, 4, Some(3));
        other_repo.repo = "tools/other".into();
        let rows = vec![row(42, 7, 4, Some(2)), other_repo, row(41, 8, 4, Some(1))];
        let layers = Layers::of(&rows[0], &rows).unwrap();
        assert_eq!(layers.previous(), Step::Unavailable);
        assert_eq!(layers.next(), Step::Unavailable);
    }

    #[test]
    fn a_tree_has_a_parent_children_and_a_chooser_at_a_fork() {
        let rows = vec![
            tree(41, None),
            tree(42, Some(41)),
            tree(44, Some(42)),
            tree(45, Some(42)),
        ];
        let at = |n: u64| Layers::of(rows.iter().find(|r| r.number == n).unwrap(), &rows).unwrap();
        let mid = at(42);
        assert_eq!(mid.label(), "Branch tree");
        assert_eq!(mid.heading(), "Parent #41");
        assert_eq!(mid.previous_label(), "Parent #41");
        assert_eq!(mid.next_label(), "Choose child (2)");
        match mid.next() {
            Step::Choose(children) => {
                assert_eq!(
                    children.iter().map(|c| c.number).collect::<Vec<_>>(),
                    [44, 45]
                )
            }
            other => panic!("expected a chooser, got {other:?}"),
        }
        let root = at(41);
        assert_eq!(root.heading(), "Root among loaded PRs");
        assert_eq!(root.previous(), Step::Unavailable);
        assert_eq!(root.previous_label(), "Parent not loaded");
        assert_eq!(root.next_label(), "Child #42");
        // A leaf: no child, no invented number.
        assert_eq!(at(44).next(), Step::Unavailable);
        assert!(!at(44).label().contains("Layer"));
    }

    #[test]
    fn a_parent_number_no_loaded_pr_has_establishes_no_edge() {
        let rows = vec![tree(42, Some(41))];
        let layers = Layers::of(&rows[0], &rows).unwrap();
        assert_eq!(layers.previous(), Step::Unavailable);
        assert_eq!(layers.heading(), "Root among loaded PRs");
    }

    #[test]
    fn a_pr_outside_any_stack_has_no_layers() {
        let mut lone = row(9, 1, 1, None);
        lone.stack = None;
        assert_eq!(Layers::of(&lone, std::slice::from_ref(&lone)), None);
    }

    #[test]
    fn a_very_long_stack_lists_only_what_is_loaded() {
        let rows = vec![row(41, 7, 500, Some(1)), row(442, 7, 500, Some(402))];
        let menu = Layers::of(&rows[0], &rows).unwrap().menu(41);
        assert_eq!(menu.len(), 2);
        assert_eq!(menu[1].label, "402  #442  Title 442");
    }
}
