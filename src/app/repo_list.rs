//! The repository picker's list (Amp, hub 1562 3e and 4b): All
//! repositories first, then the pinned ones in pin order, then the other
//! repositories without duplicates, then the list's own actions under the
//! repository count: Refresh repositories, which looks them up again now
//! that the footer has no Repos button, and Pin or Unpin current
//! repository.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, SharedString, Task, Window};
use gpui_component::searchable_list::{
    SearchableListChange, SearchableListDelegate, SearchableListItem,
};
use gpui_component::IndexPath;

/// The action that looks the repositories up again.
pub(crate) const REFRESH_REPOS: &str = "Refresh repositories";
/// The heading over the pinned repositories.
pub(crate) const PINNED: &str = "Pinned";

/// The pin action's label for the open repository.
pub(crate) fn pin_label(pinned: bool) -> &'static str {
    if pinned {
        "Unpin current repository"
    } else {
        "Pin current repository"
    }
}

/// Whether the picker may look the account's repositories up now:
/// `signed_in` is how this run connected, `None` until a board is ready.
/// A GitLab session nobody is signed in to (the sign-in screen, or a public
/// project read without an account) waits quietly: listing projects needs an
/// account, so asking would only bring back a failure with nothing to retry.
/// It runs once someone signs in. GitHub and Pushin always may, as before.
pub(crate) fn discovery_can_run(
    provider: prmarmot_local::config::ProviderKind,
    signed_in: Option<prmarmot_local::session::Connection>,
) -> bool {
    use prmarmot_local::session::Connection;
    provider != prmarmot_local::config::ProviderKind::Gitlab
        || signed_in.is_some_and(|via| via != Connection::Anonymous)
}

/// What a picker row does when chosen, if it is not a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepoAction {
    Refresh,
    /// Pin the open repository, or unpin it when it is pinned.
    TogglePin,
}

/// One row of the picker: a repository or All repositories (its label is
/// its value), or one of the list's actions.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RepoChoice {
    title: SharedString,
    value: String,
    action: Option<RepoAction>,
}

impl RepoChoice {
    fn repo(name: &str) -> Self {
        Self {
            title: name.to_owned().into(),
            value: name.to_owned(),
            action: None,
        }
    }

    fn action(title: &str, action: RepoAction) -> Self {
        Self {
            title: title.to_owned().into(),
            // Never a repository name: no name holds a NUL.
            value: format!("\u{0}{title}"),
            action: Some(action),
        }
    }
}

impl SearchableListItem for RepoChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }
}

/// What the picker holds.
pub(crate) struct RepoListInput<'a> {
    pub all_label: &'a str,
    /// The pinned repositories, in pin order.
    pub pinned: &'a [String],
    /// Every repository the picker knows: configured, discovered, current.
    pub repos: &'a [String],
    /// "214 repositories · discovery limit reached", once discovery ran.
    pub count: &'a str,
    /// Whether this provider lists repositories (Refresh repositories).
    pub discovery: bool,
    /// The open repository and whether it is pinned; `None` in All
    /// repositories, where there is nothing to pin.
    pub current: Option<(&'a str, bool)>,
}

/// The picker's sections; a section's title is drawn over it when it has one.
#[derive(Debug, Clone, Default)]
pub(crate) struct RepoList {
    sections: Vec<(Option<SharedString>, Vec<RepoChoice>)>,
    /// Per shown section: its index and the rows the search kept.
    matched: Vec<(usize, Vec<usize>)>,
    /// The action chosen from the list, taken by the picker's owner when the
    /// picker confirms. An action never becomes the picker's value.
    chosen: Rc<Cell<Option<RepoAction>>>,
}

impl RepoList {
    pub(crate) fn new<'a>(input: &RepoListInput<'a>, chosen: Rc<Cell<Option<RepoAction>>>) -> Self {
        let mut sections = vec![(None, vec![RepoChoice::repo(input.all_label)])];
        let mut seen: Vec<&str> = vec![input.all_label];
        // Each repository once, in the first group that has it.
        let mut group = |names: &'a [String]| -> Vec<RepoChoice> {
            let mut rows = Vec::new();
            for repo in names {
                if seen.iter().any(|s| s.eq_ignore_ascii_case(repo)) {
                    continue;
                }
                seen.push(repo);
                rows.push(RepoChoice::repo(repo));
            }
            rows
        };
        let pinned = group(input.pinned);
        let rest = group(input.repos);
        if !pinned.is_empty() {
            sections.push((Some(PINNED.into()), pinned));
        }
        if !rest.is_empty() {
            sections.push((None, rest));
        }
        let mut actions = Vec::new();
        if input.discovery {
            actions.push(RepoChoice::action(REFRESH_REPOS, RepoAction::Refresh));
        }
        if let Some((_, pinned)) = input.current {
            actions.push(RepoChoice::action(pin_label(pinned), RepoAction::TogglePin));
        }
        if !actions.is_empty() {
            let title = (!input.count.is_empty()).then(|| input.count.to_owned().into());
            sections.push((title, actions));
        }
        let mut list = Self {
            sections,
            matched: Vec::new(),
            chosen,
        };
        list.search("");
        list
    }

    fn search(&mut self, query: &str) {
        let query = query.to_lowercase();
        self.matched = self
            .sections
            .iter()
            .enumerate()
            .filter_map(|(ix, (_, rows))| {
                let kept: Vec<usize> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row.title.to_lowercase().contains(&query))
                    .map(|(row, _)| row)
                    .collect();
                (!kept.is_empty()).then_some((ix, kept))
            })
            .collect();
    }

    /// The shown rows, by section title, for tests.
    #[cfg(test)]
    pub(crate) fn outline(&self) -> Vec<(Option<String>, Vec<String>)> {
        self.matched
            .iter()
            .map(|(ix, rows)| {
                let (title, items) = &self.sections[*ix];
                (
                    title.as_ref().map(|t| t.to_string()),
                    rows.iter()
                        .map(|row| items[*row].title.to_string())
                        .collect(),
                )
            })
            .collect()
    }
}

impl SearchableListDelegate for RepoList {
    type Item = RepoChoice;

    fn sections_count(&self, _: &App) -> usize {
        self.matched.len()
    }

    #[allow(deprecated)]
    fn section(&self, section: usize) -> Option<AnyElement> {
        let (ix, _) = self.matched.get(section)?;
        self.sections[*ix]
            .0
            .clone()
            .map(|title| title.into_any_element())
    }

    fn items_count(&self, section: usize) -> usize {
        self.matched.get(section).map_or(0, |(_, rows)| rows.len())
    }

    fn item(&self, ix: IndexPath) -> Option<&RepoChoice> {
        let (section, rows) = self.matched.get(ix.section)?;
        self.sections[*section].1.get(*rows.get(ix.row)?)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        RepoChoice: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        for (shown, (section, rows)) in self.matched.iter().enumerate() {
            for (row_ix, row) in rows.iter().enumerate() {
                if self.sections[*section].1[*row].value() == value {
                    return Some(IndexPath::default().section(shown).row(row_ix));
                }
            }
        }
        None
    }

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut App) -> Task<()> {
        self.search(query);
        Task::ready(())
    }

    /// Choosing an action leaves the selection as it was (the trigger keeps
    /// naming the board's scope) and records the action; anything else is
    /// the default single choice.
    fn on_will_change(
        &mut self,
        selection: &mut Vec<(IndexPath, RepoChoice)>,
        changes: &[SearchableListChange],
    ) {
        let action = changes.iter().find_map(|change| match change {
            SearchableListChange::Select { index } => self.item(*index)?.action,
            SearchableListChange::Deselect { .. } => None,
        });
        if let Some(action) = action {
            self.chosen.set(Some(action));
            return;
        }
        for change in changes {
            match change {
                SearchableListChange::Select { index } => {
                    let Some(item) = self.item(*index) else {
                        continue;
                    };
                    if !selection
                        .iter()
                        .any(|(_, kept)| kept.value() == item.value())
                    {
                        selection.push((*index, item.clone()));
                    }
                }
                SearchableListChange::Deselect { index } => {
                    if let Some(item) = self.item(*index) {
                        if selection
                            .iter()
                            .any(|(_, kept)| kept.value() == item.value())
                        {
                            selection.retain(|(_, kept)| kept.value() != item.value());
                            continue;
                        }
                    }
                    selection.retain(|(kept_ix, _)| kept_ix != index);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GitLab session with nobody signed in sends no discovery and so
    /// shows no failure; signed in through glab or a token it lists the
    /// projects; GitHub and Pushin are not gated.
    #[test]
    fn gitlab_lists_projects_only_once_someone_is_signed_in() {
        use prmarmot_local::config::ProviderKind;
        use prmarmot_local::session::Connection;
        assert!(!discovery_can_run(ProviderKind::Gitlab, None));
        assert!(!discovery_can_run(
            ProviderKind::Gitlab,
            Some(Connection::Anonymous)
        ));
        for via in [Connection::Glab, Connection::Token] {
            assert!(discovery_can_run(ProviderKind::Gitlab, Some(via)));
        }
        for provider in [ProviderKind::Github, ProviderKind::Pushin] {
            assert!(discovery_can_run(provider, None));
            assert!(discovery_can_run(provider, Some(Connection::Token)));
        }
        assert!(discovery_can_run(
            ProviderKind::Github,
            Some(Connection::GhCli)
        ));
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn list(repos: &[String], count: &str, discovery: bool) -> RepoList {
        RepoList::new(
            &RepoListInput {
                all_label: "All repositories",
                pinned: &[],
                repos,
                count,
                discovery,
                current: None,
            },
            Rc::default(),
        )
    }

    /// Amp, hub 1562 3e: All repositories, then the pins in pin order, then
    /// the rest once each; one Pin or Unpin action for the open repository,
    /// none in All repositories.
    #[test]
    fn pinned_come_after_all_in_pin_order_with_one_pin_action() {
        let pinned = names(&["acme/web", "acme/api"]);
        let repos = names(&["acme/api", "acme/web", "acme/docs", "ACME/WEB"]);
        let with = |current| {
            RepoList::new(
                &RepoListInput {
                    all_label: "All repositories",
                    pinned: &pinned,
                    repos: &repos,
                    count: "3 repositories",
                    discovery: true,
                    current,
                },
                Rc::default(),
            )
            .outline()
        };
        assert_eq!(
            with(Some(("acme/docs", false))),
            [
                (None, names(&["All repositories"])),
                (Some(PINNED.into()), names(&["acme/web", "acme/api"])),
                (None, names(&["acme/docs"])),
                (
                    Some("3 repositories".into()),
                    names(&[REFRESH_REPOS, "Pin current repository"])
                ),
            ]
        );
        assert_eq!(
            with(Some(("acme/web", true))).pop().unwrap().1,
            names(&[REFRESH_REPOS, "Unpin current repository"])
        );
        assert_eq!(with(None).pop().unwrap().1, names(&[REFRESH_REPOS]));
        // The action is chosen, not selected.
        let mut list = RepoList::new(
            &RepoListInput {
                all_label: "All repositories",
                pinned: &pinned,
                repos: &repos,
                count: "",
                discovery: false,
                current: Some(("acme/docs", false)),
            },
            Rc::default(),
        );
        let at = |section: usize, row: usize| IndexPath::default().section(section).row(row);
        let mut selection = vec![(at(2, 0), list.item(at(2, 0)).cloned().unwrap())];
        list.on_will_change(
            &mut selection,
            &[SearchableListChange::Select { index: at(3, 0) }],
        );
        assert_eq!(list.chosen.take(), Some(RepoAction::TogglePin));
        assert_eq!(selection[0].1.value(), "acme/docs");
    }

    #[test]
    fn all_first_then_each_repository_once_then_refresh_under_the_count() {
        let repos = names(&["acme/api", "acme/web", "Acme/Api", "All repositories"]);
        assert_eq!(
            list(&repos, "2 repositories", true).outline(),
            [
                (None, names(&["All repositories"])),
                (None, names(&["acme/api", "acme/web"])),
                (Some("2 repositories".into()), names(&[REFRESH_REPOS])),
            ]
        );
        // Before discovery has counted anything the action has no heading;
        // a provider that cannot list repositories has no action.
        assert_eq!(
            list(&repos, "", true).outline().pop(),
            Some((None, names(&[REFRESH_REPOS])))
        );
        assert_eq!(list(&repos, "", false).outline().len(), 2);
    }

    #[test]
    fn choosing_refresh_keeps_the_selection_and_records_the_action() {
        let repos = names(&["acme/api"]);
        let mut list = list(&repos, "1 repository", true);
        let at = |section: usize| IndexPath::default().section(section);
        let current = list.item(at(1)).cloned().unwrap();
        let mut selection = vec![(at(1), current.clone())];
        list.on_will_change(
            &mut selection,
            &[
                SearchableListChange::Deselect { index: at(1) },
                SearchableListChange::Select { index: at(2) },
            ],
        );
        assert_eq!(list.chosen.take(), Some(RepoAction::Refresh));
        assert_eq!(selection, [(at(1), current)]);
        // A repository is an ordinary choice.
        list.on_will_change(
            &mut selection,
            &[
                SearchableListChange::Deselect { index: at(1) },
                SearchableListChange::Select { index: at(0) },
            ],
        );
        assert_eq!(list.chosen.take(), None);
        assert_eq!(selection.len(), 1);
        assert_eq!(selection[0].1.value(), "All repositories");
    }

    #[test]
    fn search_keeps_matching_rows_in_their_sections() {
        let repos = names(&["acme/api", "acme/web"]);
        let mut list = list(&repos, "2 repositories", true);
        list.search("WEB");
        assert_eq!(list.outline(), [(None, names(&["acme/web"]))]);
    }
}
