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
/// The heading over the All row, the board's widest scope.
pub(crate) const BOARD_SCOPE: &str = "Board scope";
/// The heading over the actions until discovery has a count to show.
pub(crate) const ACTIONS: &str = "Actions";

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

/// The picker's words for what a provider calls the place its requests
/// live: "project" on GitLab, "repository" on GitHub and Pushin (design
/// ruling, hub 1690). Only the picker's own text changes; config keys, CLI
/// flags and JSON keys keep "repo".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PickerWords {
    pub one: &'static str,
    pub many: &'static str,
    /// The first row, and the picker's value for every repository.
    pub all: &'static str,
    pub finding: &'static str,
    pub search: &'static str,
    pub refresh: &'static str,
    pub retry: &'static str,
    /// The footer's failure line leads with it.
    pub failed: &'static str,
    /// The picker's accessible name.
    pub label: &'static str,
    pub pin_current: &'static str,
    pub unpin_current: &'static str,
    pub pin_this: &'static str,
    pub unpin_this: &'static str,
    pub unpin_first: &'static str,
    /// The pin bar's hint while nothing is pinned.
    pub frequent: &'static str,
    /// The picker's prompt, and the board's button, while a provider that
    /// shows one at a time waits for one to be chosen.
    pub choose: &'static str,
}

impl PickerWords {
    pub(crate) const REPOSITORY: Self = Self {
        one: "repository",
        many: "repositories",
        all: "All repositories",
        finding: "Finding accessible repositories…",
        search: "Search accessible repositories…",
        refresh: REFRESH_REPOS,
        retry: crate::app::chrome::RETRY_REPOS,
        failed: crate::app::chrome::REPO_DISCOVERY_FAILED,
        label: "Repository",
        pin_current: "Pin current repository",
        unpin_current: "Unpin current repository",
        pin_this: "Pin this repository",
        unpin_this: "Unpin this repository",
        unpin_first: "Unpin a repository first",
        frequent: "Pin your frequent repositories",
        choose: "Choose a repository",
    };

    pub(crate) const PROJECT: Self = Self {
        one: "project",
        many: "projects",
        all: "All projects",
        finding: "Finding accessible projects…",
        search: "Search accessible projects…",
        refresh: "Refresh projects",
        retry: "Retry projects",
        failed: "Project discovery failed",
        label: "Project",
        pin_current: "Pin current project",
        unpin_current: "Unpin current project",
        pin_this: "Pin this project",
        unpin_this: "Unpin this project",
        unpin_first: "Unpin a project first",
        frequent: "Pin your frequent projects",
        choose: "Choose a project",
    };

    pub(crate) fn for_provider(provider: prmarmot_local::config::ProviderKind) -> Self {
        if provider == prmarmot_local::config::ProviderKind::Gitlab {
            Self::PROJECT
        } else {
            Self::REPOSITORY
        }
    }

    /// "1 project", "3 repositories", "1000 projects · discovery limit
    /// reached": what the picker counts, not counting its All row.
    pub(crate) fn count(self, count: usize, truncated: bool) -> String {
        format!(
            "{count} {}{}",
            if count == 1 { self.one } else { self.many },
            if truncated {
                " · discovery limit reached"
            } else {
                ""
            }
        )
    }

    /// The heading over the names that are not pinned: "Repositories".
    pub(crate) fn group(self) -> String {
        let mut chars = self.many.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    }

    /// The pin action's label for the open repository or project.
    pub(crate) fn pin_label(self, pinned: bool) -> &'static str {
        if pinned {
            self.unpin_current
        } else {
            self.pin_current
        }
    }

    /// The Pin button's tooltip when every pin is taken.
    pub(crate) fn pin_limit(self) -> String {
        format!(
            "{} ({} pins maximum)",
            self.unpin_first,
            crate::config::MAX_PINNED_REPOS
        )
    }

    /// Whether `label` is the All row of either wording: a value the picker
    /// held before the words changed still means every repository, and no
    /// repository or project path is without a slash.
    pub(crate) fn is_all(label: &str) -> bool {
        label == Self::REPOSITORY.all || label == Self::PROJECT.all
    }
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

    /// In the headless shots, the title with its laid-out bounds recorded;
    /// the kit's default (the title alone) everywhere else.
    #[cfg(all(test, feature = "shots"))]
    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        shots_probed(self.title.clone(), format!("row:{}", self.title))
    }
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// Laid-out bounds of the picker's section titles ("title:…") and row
    /// titles ("row:…") from the last frame, for the headless shots.
    pub(crate) static SHOTS_PICKER: std::cell::RefCell<
        std::collections::HashMap<String, gpui::Bounds<gpui::Pixels>>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// `text` in a box whose laid-out bounds are recorded under `key`.
#[cfg(all(test, feature = "shots"))]
fn shots_probed(text: SharedString, key: String) -> AnyElement {
    use gpui::{ParentElement as _, Styled as _};
    gpui::div()
        .relative()
        .child(text)
        .child(
            gpui::canvas(
                move |bounds, _, _| {
                    SHOTS_PICKER.with(|map| map.borrow_mut().insert(key.clone(), bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

/// What the picker holds.
pub(crate) struct RepoListInput<'a> {
    pub words: PickerWords,
    /// The pinned repositories, in pin order.
    pub pinned: &'a [String],
    /// Every repository the picker knows: configured, discovered, current.
    pub repos: &'a [String],
    /// Whether the provider can show every repository at once: the All row.
    pub all: bool,
    /// "214 repositories · discovery limit reached", once discovery ran.
    pub count: &'a str,
    /// Whether this provider lists repositories (Refresh repositories).
    pub discovery: bool,
    /// The open repository and whether it is pinned; `None` in All
    /// repositories, where there is nothing to pin.
    pub current: Option<(&'a str, bool)>,
}

/// The picker's sections, each under its heading.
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
        // The list measures the first visible heading for every group.
        // A search can put any group first, so none can be untitled.
        let mut sections = Vec::new();
        if input.all {
            sections.push((
                Some(BOARD_SCOPE.into()),
                vec![RepoChoice::repo(input.words.all)],
            ));
        }
        let mut seen: Vec<&str> = vec![input.words.all];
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
            sections.push((Some(input.words.group().into()), rest));
        }
        let mut actions = Vec::new();
        if input.discovery {
            actions.push(RepoChoice::action(input.words.refresh, RepoAction::Refresh));
        }
        if let Some((_, pinned)) = input.current {
            actions.push(RepoChoice::action(
                input.words.pin_label(pinned),
                RepoAction::TogglePin,
            ));
        }
        if !actions.is_empty() {
            let title = if input.count.is_empty() {
                ACTIONS
            } else {
                input.count
            };
            sections.push((Some(title.to_owned().into()), actions));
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
        self.sections[*ix].0.clone().map(|title| {
            #[cfg(all(test, feature = "shots"))]
            {
                shots_probed(title.clone(), format!("title:{title}"))
            }
            #[cfg(not(all(test, feature = "shots")))]
            {
                title.into_any_element()
            }
        })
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

    /// Design ruling (hub 1690): on GitLab every word the picker owns says
    /// project, agreeing with its count; GitHub's and Pushin's stay as they
    /// were, word for word.
    #[test]
    fn gitlab_picker_words_say_project_and_the_others_keep_repository() {
        use prmarmot_local::config::ProviderKind;
        let gitlab = PickerWords::for_provider(ProviderKind::Gitlab);
        assert_eq!(gitlab, PickerWords::PROJECT);
        let all = |w: PickerWords| {
            [
                w.all,
                w.finding,
                w.search,
                w.refresh,
                w.retry,
                w.failed,
                w.label,
                w.pin_current,
                w.unpin_current,
                w.pin_this,
                w.unpin_this,
                w.unpin_first,
                w.frequent,
            ]
        };
        for word in all(gitlab) {
            assert!(word.to_lowercase().contains("project"), "{word}");
            assert!(!word.to_lowercase().contains("repo"), "{word}");
        }
        assert_eq!(
            (gitlab.all, gitlab.finding, gitlab.search, gitlab.label),
            (
                "All projects",
                "Finding accessible projects…",
                "Search accessible projects…",
                "Project"
            )
        );
        let max = crate::config::MAX_PINNED_REPOS;
        assert_eq!(
            gitlab.pin_limit(),
            format!("Unpin a project first ({max} pins maximum)")
        );
        for provider in [ProviderKind::Github, ProviderKind::Pushin] {
            let words = PickerWords::for_provider(provider);
            assert_eq!(
                all(words),
                [
                    "All repositories",
                    "Finding accessible repositories…",
                    "Search accessible repositories…",
                    "Refresh repositories",
                    "Retry repositories",
                    "Repo discovery failed",
                    "Repository",
                    "Pin current repository",
                    "Unpin current repository",
                    "Pin this repository",
                    "Unpin this repository",
                    "Unpin a repository first",
                    "Pin your frequent repositories",
                ]
            );
            assert_eq!(
                words.pin_limit(),
                format!("Unpin a repository first ({max} pins maximum)")
            );
        }
        assert!(PickerWords::is_all("All projects") && PickerWords::is_all("All repositories"));
        assert!(!PickerWords::is_all("group/All projects"));
    }

    /// Design ruling (2026-12-11): a provider that shows one repository at
    /// a time has no All row; its list starts with Pinned, if any, or the
    /// repositories.
    #[test]
    fn a_provider_without_all_repositories_has_no_all_row() {
        let repos = names(&["acme/api", "acme/web"]);
        let outline = |pinned: &[String], all| {
            RepoList::new(
                &RepoListInput {
                    words: PickerWords::REPOSITORY,
                    pinned,
                    repos: &repos,
                    all,
                    count: "2 repositories",
                    discovery: true,
                    current: None,
                },
                Rc::default(),
            )
            .outline()
        };
        assert_eq!(
            outline(&[], false),
            [
                (
                    Some("Repositories".into()),
                    names(&["acme/api", "acme/web"])
                ),
                (Some("2 repositories".into()), names(&[REFRESH_REPOS])),
            ]
        );
        assert_eq!(
            outline(&names(&["acme/web"]), false)[0],
            (Some(PINNED.into()), names(&["acme/web"]))
        );
        assert_eq!(
            outline(&[], true)[0],
            (Some(BOARD_SCOPE.into()), names(&["All repositories"]))
        );
    }

    /// The GitLab list: All projects first, then Refresh projects and the
    /// pin action under the project count.
    #[test]
    fn the_gitlab_list_says_project() {
        let repos = names(&["acme/api", "acme/web"]);
        let list = |pinned| {
            RepoList::new(
                &RepoListInput {
                    words: PickerWords::PROJECT,
                    pinned: &[],
                    repos: &repos,
                    all: true,
                    count: "2 projects",
                    discovery: true,
                    current: Some(("acme/api", pinned)),
                },
                Rc::default(),
            )
            .outline()
        };
        for (pinned, pin) in [
            (false, "Pin current project"),
            (true, "Unpin current project"),
        ] {
            let outline = list(pinned);
            assert_eq!(
                outline[0],
                (Some(BOARD_SCOPE.into()), names(&["All projects"]))
            );
            assert_eq!(
                outline[1],
                (Some("Projects".into()), names(&["acme/api", "acme/web"]))
            );
            assert_eq!(
                outline.last(),
                Some(&(Some("2 projects".into()), names(&["Refresh projects", pin])))
            );
        }
    }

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
                words: PickerWords::REPOSITORY,
                pinned: &[],
                repos,
                all: true,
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
                    words: PickerWords::REPOSITORY,
                    pinned: &pinned,
                    repos: &repos,
                    all: true,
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
                (Some(BOARD_SCOPE.into()), names(&["All repositories"])),
                (Some(PINNED.into()), names(&["acme/web", "acme/api"])),
                (Some("Repositories".into()), names(&["acme/docs"])),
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
                words: PickerWords::REPOSITORY,
                pinned: &pinned,
                repos: &repos,
                all: true,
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
                (Some(BOARD_SCOPE.into()), names(&["All repositories"])),
                (
                    Some("Repositories".into()),
                    names(&["acme/api", "acme/web"])
                ),
                (Some("2 repositories".into()), names(&[REFRESH_REPOS])),
            ]
        );
        // Before discovery has counted anything the action sits under
        // Actions; a provider that cannot list repositories has no action.
        assert_eq!(
            list(&repos, "", true).outline().pop(),
            Some((Some(ACTIONS.into()), names(&[REFRESH_REPOS])))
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
        assert_eq!(
            list.outline(),
            [(Some("Repositories".into()), names(&["acme/web"]))]
        );
    }
}
