//! Saved filters: up to [`MAX_SAVED_FILTERS`] searches kept under a name and
//! drawn as buttons beside the quick filters. A saved filter stores the
//! search grammar's own text ([`crate::search`]), nothing of its own: a
//! click puts that text in the search box, as if typed and finished with
//! Enter, in place of whatever the box held.
//!
//! Core owns what both front ends must agree on: the stored shape, the cap,
//! the name rules, the default name, when a search *is* a saved filter (the
//! button's pressed state), whether the provider can answer it, and every
//! sentence. The front ends draw.

use crate::provider::Capabilities;
use crate::search::{filter_terms, take_filter_chips, with_filter, FilterChip, Qualifier, Search};

/// Saved filters kept, in total, across every tab and repository.
pub const MAX_SAVED_FILTERS: usize = 3;
/// A name's length, in characters, after spaces are collapsed.
pub const MAX_NAME_CHARS: usize = 60;
/// A stored query's length, in characters.
pub const MAX_QUERY_CHARS: usize = 400;
/// Finished qualifier terms one query may hold: the search box's own cap.
pub const MAX_QUERY_CHIPS: usize = 8;

/// One saved filter: the name on its button and the query it applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedFilter {
    pub name: String,
    pub query: String,
}

/// A search reduced to what it filters by: the finished qualifier terms in
/// order, then the remaining words and quoted phrases in order, every value
/// lowercased (the board matches without case). Spacing, and whether a term
/// is a chip or still typed, do not count; quotes do, since `"needs
/// review"` is one phrase and `needs review` two words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchKey {
    terms: Vec<(Option<Qualifier>, String)>,
}

impl SearchKey {
    /// A query as stored or typed.
    pub fn of_query(query: &str) -> Self {
        let (chips, rest) = take_filter_chips(query, true);
        Self::of_search(&chips, &rest)
    }

    /// The search box: its chips and the text still typed, which may hold
    /// finished terms Enter has not turned into chips yet.
    pub fn of_search(chips: &[FilterChip], text: &str) -> Self {
        let (more, rest) = take_filter_chips(text, true);
        let terms = chips
            .iter()
            .chain(more.iter())
            .map(|chip| (Some(chip.qualifier), chip.value.to_lowercase()))
            .chain(
                filter_terms(&rest)
                    .into_iter()
                    .map(|term| (term.qualifier, term.value.to_lowercase())),
            )
            .filter(|(_, value)| !value.is_empty())
            .collect();
        Self { terms }
    }

    /// True when it filters nothing (`label:` alone, or blank).
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    fn chips(&self) -> usize {
        self.terms.iter().filter(|(q, _)| q.is_some()).count()
    }
}

/// The search box as one query: its chips as typed, then its text. What the
/// save dialog shows and what is stored.
pub fn query_text(chips: &[FilterChip], text: &str) -> String {
    let query = chips
        .iter()
        .fold(String::new(), |query, chip| with_filter(&query, chip));
    match (query.is_empty(), text.trim()) {
        (_, "") => query,
        (true, text) => text.to_owned(),
        (false, text) => format!("{query} {text}"),
    }
}

/// Spaces collapsed and trimmed: the name as kept.
pub fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name the save dialog offers: one `state:` term's word ("Requested"),
/// one `label:`, `author:` or `repo:` value as spelled, otherwise the query.
pub fn default_name(query: &str) -> String {
    let (chips, rest) = take_filter_chips(query, true);
    let name = match chips.as_slice() {
        [chip] if filter_terms(&rest).iter().all(|term| term.value.is_empty()) => {
            match chip.qualifier {
                Qualifier::Label | Qualifier::Author | Qualifier::Repo => chip.value.clone(),
                Qualifier::State => capitalized(&chip.value),
                Qualifier::Is | Qualifier::Ci => query.to_owned(),
            }
        }
        _ => query.to_owned(),
    };
    clean_name(&name).chars().take(MAX_NAME_CHARS).collect()
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

impl SavedFilter {
    /// Whether the search box holds exactly this filter: the button is
    /// pressed, and a click clears the search.
    pub fn is_applied(&self, chips: &[FilterChip], text: &str) -> bool {
        SearchKey::of_query(&self.query) == SearchKey::of_search(chips, text)
    }

    /// The chips and text a click puts in the search box: the query as if
    /// typed and finished with Enter.
    pub fn search(&self) -> (Vec<FilterChip>, String) {
        take_filter_chips(&self.query, true)
    }

    /// Terms this provider cannot answer. Any one makes the whole filter
    /// unavailable: nothing of it is applied.
    pub fn unavailable_terms(
        &self,
        capabilities: Capabilities,
        agent_patterns: bool,
    ) -> Vec<&'static str> {
        Search::query(&self.query).unavailable_terms_for(capabilities, agent_patterns)
    }
}

/// Why a name or a search cannot be saved as asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The search filters nothing.
    EmptySearch,
    /// This search is already saved, under this name.
    SameSearch(String),
    /// [`MAX_SAVED_FILTERS`] are saved.
    Full,
    /// Longer than [`MAX_QUERY_CHARS`], or more chips than the box holds.
    QueryTooLong,
    BlankName,
    NameTooLong,
    /// Another saved filter has this name.
    DuplicateName(String),
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Self::EmptySearch => "Type a search to save.".to_owned(),
            Self::SameSearch(name) => format!("This search is already saved as \u{201c}{name}\u{201d}."),
            Self::Full => full_text(),
            Self::QueryTooLong => format!(
                "This search is too long to save: at most {MAX_QUERY_CHARS} characters and {MAX_QUERY_CHIPS} filters."
            ),
            Self::BlankName => "Give the filter a name.".to_owned(),
            Self::NameTooLong => format!("Use a name of at most {MAX_NAME_CHARS} characters."),
            Self::DuplicateName(name) => {
                format!("A saved filter is already named \u{201c}{name}\u{201d}.")
            }
        }
    }
}

fn same_name(a: &str, b: &str) -> bool {
    clean_name(a).to_lowercase() == clean_name(b).to_lowercase()
}

fn check_name<'a>(
    name: &str,
    others: impl IntoIterator<Item = &'a SavedFilter>,
) -> Result<String, Refusal> {
    let name = clean_name(name);
    if name.is_empty() {
        return Err(Refusal::BlankName);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Refusal::NameTooLong);
    }
    match others
        .into_iter()
        .find(|other| same_name(&other.name, &name))
    {
        Some(other) => Err(Refusal::DuplicateName(other.name.clone())),
        None => Ok(name),
    }
}

/// Whether `query` can be saved at all beside `saved`, before a name is
/// chosen: the save dialog says why not as soon as it opens.
pub fn check_search(saved: &[SavedFilter], query: &str) -> Result<(), Refusal> {
    let key = SearchKey::of_query(query);
    if key.is_empty() {
        return Err(Refusal::EmptySearch);
    }
    if let Some(same) = saved
        .iter()
        .find(|filter| SearchKey::of_query(&filter.query) == key)
    {
        return Err(Refusal::SameSearch(same.name.clone()));
    }
    if saved.len() >= MAX_SAVED_FILTERS {
        return Err(Refusal::Full);
    }
    if query.chars().count() > MAX_QUERY_CHARS || key.chips() > MAX_QUERY_CHIPS {
        return Err(Refusal::QueryTooLong);
    }
    Ok(())
}

/// The filter to append to `saved`, or why not.
pub fn check_save(saved: &[SavedFilter], name: &str, query: &str) -> Result<SavedFilter, Refusal> {
    check_search(saved, query)?;
    let name = check_name(name, saved)?;
    Ok(SavedFilter {
        name,
        query: query.trim().to_owned(),
    })
}

/// The name for filter `index` renamed to `name`, or why not.
pub fn check_rename(saved: &[SavedFilter], index: usize, name: &str) -> Result<String, Refusal> {
    check_name(
        name,
        saved
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix != index)
            .map(|(_, filter)| filter),
    )
}

/// One `[[saved_filters]]` entry as the config file holds it: `None` when
/// it is not a table; a missing or non-text field is `None`.
pub type Entry = Option<(Option<String>, Option<String>)>;

/// The saved filters a config file's entries make, in order, and a line
/// for each entry left out. Nothing here fails: a bad entry is skipped and
/// said, the rest are kept.
pub fn from_entries(entries: Vec<Entry>) -> (Vec<SavedFilter>, Vec<String>) {
    let mut kept: Vec<SavedFilter> = Vec::new();
    let mut warnings = Vec::new();
    for (ix, entry) in entries.into_iter().enumerate() {
        let n = ix + 1;
        let ignore = |why: String| format!("ignoring saved_filters entry {n}: {why}");
        let Some((Some(name), Some(query))) = entry else {
            warnings.push(ignore(
                "write it as a [[saved_filters]] table with a name and a query".to_owned(),
            ));
            continue;
        };
        if kept.len() >= MAX_SAVED_FILTERS {
            warnings.push(ignore(format!("at most {MAX_SAVED_FILTERS} are kept")));
            continue;
        }
        let refusal = check_search(&kept, &query)
            .and_then(|()| check_name(&name, &kept))
            .map(|name| SavedFilter {
                name,
                query: query.trim().to_owned(),
            });
        match refusal {
            Ok(filter) => kept.push(filter),
            Err(refusal) => warnings.push(ignore(match refusal {
                Refusal::EmptySearch => "its query filters nothing".to_owned(),
                Refusal::SameSearch(other) => format!("the same search as \u{201c}{other}\u{201d}"),
                Refusal::Full => format!("at most {MAX_SAVED_FILTERS} are kept"),
                Refusal::QueryTooLong => format!(
                    "its query is longer than {MAX_QUERY_CHARS} characters or {MAX_QUERY_CHIPS} filters"
                ),
                Refusal::BlankName => "its name is blank".to_owned(),
                Refusal::NameTooLong => {
                    format!("its name is longer than {MAX_NAME_CHARS} characters")
                }
                Refusal::DuplicateName(other) => {
                    format!("\u{201c}{other}\u{201d} is already a saved filter's name")
                }
            })),
        }
    }
    (kept, warnings)
}

/// `saved_filters` holds something other than `[[saved_filters]]` tables.
pub const NOT_A_LIST_WARNING: &str =
    "ignoring saved_filters: write each filter as a [[saved_filters]] table with a name and a query";

// Wording. Neutral about the provider: the iPad build carries it.

/// The open search's trailing button.
pub const SAVE_BUTTON: &str = "Save filter\u{2026}";
/// Its accessible name.
pub const SAVE_BUTTON_NAME: &str = "Save current search as a filter";
pub const DIALOG_TITLE: &str = "Save filter";
pub const SEARCH_FIELD: &str = "Search";
pub const NAME_FIELD: &str = "Name";
pub const SAVE: &str = "Save";
pub const CANCEL: &str = "Cancel";
pub const MANAGE: &str = "Manage saved filters\u{2026}";
pub const SETTINGS_HEADING: &str = "Saved filters";
pub const SETTINGS_CAPTION: &str =
    "Searches kept as buttons after Approved, in this order. Save one from the search box.";
pub const SETTINGS_EMPTY: &str =
    "No saved filters yet. Type a search, then choose Save filter\u{2026} in the search box.";
pub const REMOVE: &str = "Remove";
/// The compact Filters menu's group.
pub const MENU_GROUP: &str = "Saved filters";

/// "3 of 3 filters saved".
pub fn full_text() -> String {
    format!("{MAX_SAVED_FILTERS} of {MAX_SAVED_FILTERS} filters saved")
}

/// What a click does, from whether the search holds this filter now.
pub const fn effect_text(applied: bool) -> &'static str {
    if applied {
        "Clears current search"
    } else {
        "Replaces current search"
    }
}

/// A saved filter in the compact Filters menu; one the provider cannot
/// answer says so (its reason is announced when chosen).
pub fn menu_item_text(label: &str, unavailable: bool) -> String {
    if unavailable {
        format!("{label} (unavailable)")
    } else {
        label.to_owned()
    }
}

/// The button's accessible name; its pressed state is the control's own.
pub fn button_name(name: &str) -> String {
    format!("{name}, saved filter")
}

/// The button's tooltip and accessible description: the full name, the
/// exact query, and what a click does or why it cannot.
pub fn button_description(filter: &SavedFilter, applied: bool, unavailable: &[&str]) -> String {
    let last = match unavailable_text(unavailable) {
        Some(why) => why,
        None => effect_text(applied).to_owned(),
    };
    format!("{}\n{}\n{last}", filter.name, filter.query)
}

/// Why a saved filter cannot be applied here, or `None` when it can.
pub fn unavailable_text(terms: &[&str]) -> Option<String> {
    crate::status::unavailable_filter_text(terms).map(|why| format!("Unavailable. {why}"))
}

/// Settings' accessible names for one row's controls.
pub fn rename_field_name(name: &str) -> String {
    format!("Name of saved filter {name}")
}

pub fn move_up_name(name: &str) -> String {
    format!("Move {name} up")
}

pub fn move_down_name(name: &str) -> String {
    format!("Move {name} down")
}

pub fn remove_name(name: &str) -> String {
    format!("Remove {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(name: &str, query: &str) -> SavedFilter {
        SavedFilter {
            name: name.to_owned(),
            query: query.to_owned(),
        }
    }

    fn chip(qualifier: Qualifier, value: &str) -> FilterChip {
        FilterChip::new(qualifier, value)
    }

    #[test]
    fn a_search_is_the_saved_filter_whatever_its_spacing_and_chips() {
        let saved = filter("Review", "label:\"needs review\"  author:Kai fix");
        // As applied: the chips Enter makes and the word left.
        let (chips, text) = saved.search();
        assert!(saved.is_applied(&chips, &text));
        // Typed, not yet chips, other spacing and case.
        assert!(saved.is_applied(&[], " LABEL:\"Needs Review\" author:kai   fix "));
        // Chips the person clicked, then the word.
        assert!(saved.is_applied(
            &[
                chip(Qualifier::Label, "needs review"),
                chip(Qualifier::Author, "kai")
            ],
            "fix"
        ));
        // A word typed before a chip is still after the chips.
        assert!(saved.is_applied(&[chip(Qualifier::Label, "needs review")], "fix author:kai"));
    }

    #[test]
    fn quotes_order_and_extra_terms_count() {
        let saved = filter("Review", "label:\"needs review\"");
        assert!(!saved.is_applied(&[], "label:needs review"), "quotes");
        assert!(!saved.is_applied(&[chip(Qualifier::Label, "needs review")], "x"));
        assert!(!saved.is_applied(&[], ""), "empty");
        let two = filter("Two", "author:kai label:bug");
        assert!(!two.is_applied(&[], "label:bug author:kai"), "chip order");
        let phrase = filter("Phrase", "\"fix crash\"");
        assert!(phrase.is_applied(&[], "\"Fix crash\""));
        assert!(
            !phrase.is_applied(&[], "fix crash"),
            "a phrase is not two words"
        );
    }

    #[test]
    fn a_click_applies_the_query_as_if_typed_and_entered() {
        let (chips, text) = filter("R", "fix state:requested").search();
        assert_eq!(chips, [chip(Qualifier::State, "requested")]);
        assert_eq!(text, "fix");
    }

    #[test]
    fn the_default_name_is_the_word_the_value_or_the_query() {
        assert_eq!(default_name("state:requested"), "Requested");
        assert_eq!(default_name("label:\"needs review\""), "needs review");
        assert_eq!(default_name("author:Kai-Lane"), "Kai-Lane");
        assert_eq!(default_name("is:stale"), "is:stale");
        assert_eq!(
            default_name("state:requested label:bug"),
            "state:requested label:bug"
        );
        assert_eq!(default_name("label:bug fix"), "label:bug fix");
        let long = format!("label:{}", "x".repeat(100));
        assert_eq!(default_name(&long).chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn the_query_shown_is_the_chips_then_the_text() {
        let chips = [
            chip(Qualifier::Label, "needs review"),
            chip(Qualifier::State, "requested"),
        ];
        assert_eq!(
            query_text(&chips, "  fix "),
            "label:\"needs review\" state:requested fix"
        );
        assert_eq!(query_text(&[], " fix "), "fix");
        assert_eq!(query_text(&chips[1..], ""), "state:requested");
    }

    #[test]
    fn a_save_is_refused_for_the_cap_a_name_or_the_same_search() {
        let saved = vec![
            filter("Requested", "state:requested"),
            filter("Bugs", "label:bug"),
        ];
        assert_eq!(
            check_save(&saved, "  My  stale ", "is:stale"),
            Ok(filter("My stale", "is:stale"))
        );
        assert_eq!(check_save(&saved, "x", "  "), Err(Refusal::EmptySearch));
        assert_eq!(check_save(&saved, "x", "label:"), Err(Refusal::EmptySearch));
        assert_eq!(
            check_save(&saved, "Other", "STATE:Requested"),
            Err(Refusal::SameSearch("Requested".into()))
        );
        assert_eq!(
            check_save(&saved, "  ", "is:stale"),
            Err(Refusal::BlankName)
        );
        assert_eq!(
            check_save(&saved, "bugs", "is:stale"),
            Err(Refusal::DuplicateName("Bugs".into()))
        );
        assert_eq!(
            check_save(&saved, &"n".repeat(MAX_NAME_CHARS + 1), "is:stale"),
            Err(Refusal::NameTooLong)
        );
        let full = [saved.clone(), vec![filter("Stale", "is:stale")]].concat();
        assert_eq!(check_save(&full, "x", "ci:fail"), Err(Refusal::Full));
        assert_eq!(Refusal::Full.text(), "3 of 3 filters saved");
        // The same search is named even when full: it points at the one kept.
        assert_eq!(
            check_save(&full, "x", "is:stale"),
            Err(Refusal::SameSearch("Stale".into()))
        );
        let nine = (0..9)
            .map(|i| format!("label:l{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(check_save(&saved, "x", &nine), Err(Refusal::QueryTooLong));
        let long = format!("\"{}\"", "w".repeat(MAX_QUERY_CHARS));
        assert_eq!(check_save(&saved, "x", &long), Err(Refusal::QueryTooLong));
    }

    #[test]
    fn a_rename_keeps_its_own_name_free() {
        let saved = vec![
            filter("Requested", "state:requested"),
            filter("Bugs", "label:bug"),
        ];
        assert_eq!(check_rename(&saved, 0, "requested"), Ok("requested".into()));
        assert_eq!(
            check_rename(&saved, 0, "BUGS"),
            Err(Refusal::DuplicateName("Bugs".into()))
        );
        assert_eq!(check_rename(&saved, 1, " "), Err(Refusal::BlankName));
    }

    #[test]
    fn a_filter_the_provider_cannot_answer_names_its_terms() {
        let stale = filter("Stale", "is:stale label:bug");
        assert!(stale
            .unavailable_terms(Capabilities::GITHUB, false)
            .is_empty());
        let terms = stale.unavailable_terms(Capabilities::PUSHIN, false);
        assert_eq!(terms, ["is:stale"]);
        assert_eq!(
            unavailable_text(&terms).as_deref(),
            Some("Unavailable. This provider cannot determine matches for is:stale.")
        );
        assert_eq!(unavailable_text(&[]), None);
        assert_eq!(
            button_description(&stale, false, &terms),
            "Stale\nis:stale label:bug\nUnavailable. This provider cannot determine matches for is:stale."
        );
        assert_eq!(
            button_description(&stale, true, &[]),
            "Stale\nis:stale label:bug\nClears current search"
        );
        assert_eq!(button_name("Requested"), "Requested, saved filter");
    }

    #[test]
    fn a_long_name_keeps_its_whole_accessible_name() {
        let long = "Waiting on design review from the platform team";
        assert_eq!(button_name(long), format!("{long}, saved filter"));
    }

    #[test]
    fn config_entries_keep_the_good_ones_and_say_why_others_are_left_out() {
        let entry = |name: Option<&str>, query: Option<&str>| {
            Some((name.map(str::to_owned), query.map(str::to_owned)))
        };
        let (kept, warnings) = from_entries(vec![
            entry(Some("Requested"), Some("state:requested")),
            None,
            entry(Some("No query"), None),
            entry(Some(" "), Some("label:bug")),
            entry(Some("requested"), Some("label:bug")),
            entry(Some("Again"), Some("state:REQUESTED")),
            entry(Some("Nothing"), Some("label:")),
            entry(Some("Bugs"), Some("label:bug")),
            entry(Some("Stale"), Some("is:stale")),
            entry(Some("Fourth"), Some("ci:fail")),
        ]);
        assert_eq!(
            kept,
            [
                filter("Requested", "state:requested"),
                filter("Bugs", "label:bug"),
                filter("Stale", "is:stale"),
            ]
        );
        assert_eq!(
            warnings,
            [
                "ignoring saved_filters entry 2: write it as a [[saved_filters]] table with a name and a query",
                "ignoring saved_filters entry 3: write it as a [[saved_filters]] table with a name and a query",
                "ignoring saved_filters entry 4: its name is blank",
                "ignoring saved_filters entry 5: \u{201c}Requested\u{201d} is already a saved filter's name",
                "ignoring saved_filters entry 6: the same search as \u{201c}Requested\u{201d}",
                "ignoring saved_filters entry 7: its query filters nothing",
                "ignoring saved_filters entry 10: at most 3 are kept",
            ]
        );
    }
}
