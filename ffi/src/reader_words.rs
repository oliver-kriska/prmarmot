//! The reader's stateless parts for the iPad (hub 1517, Job 1 (c), first
//! step; (d) for the sentences that name a key): Open PR…, the board's way
//! into the reader, what a file is coloured as, and moving between stack
//! layers. Every sentence is core's; the iPad's are core's
//! [`Platform::Touch`] wording, which never names a desktop key.

use prmarmot_core::provider::RequestNoun;
use prmarmot_core::reader::admission::{MAX_SYNTAX_FILE_BYTES, MAX_SYNTAX_FILE_LINES};
use prmarmot_core::reader::copy::{self, Platform};
use prmarmot_core::reader::layers::{self, Layer, Layers, Step};
use prmarmot_core::reader::open::{self, Refusal};
use prmarmot_core::reader::{entry, syntax};

use crate::types::{into_rows, PullRequest};

/// The iPad is GitHub only: every request noun is a pull request's.
const NOUN: RequestNoun = RequestNoun::Pull;

// ---- Open PR… -------------------------------------------------------------

/// Why the typed text names no pull request this sign-in can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OpenPrRefusal {
    /// Nothing typed: Open stays disabled and nothing is said.
    Empty,
    NotAPullRequest,
    /// A link on another host than the signed-in one.
    OtherHost,
    /// A bare number where no repository is named (All repositories).
    NeedsRepository,
}

/// What Open PR… reads in the field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum OpenPrInput {
    /// A pull request: `label` is "owner/repo#123", `url` its page.
    Pull {
        repo: String,
        number: u64,
        label: String,
        url: String,
    },
    /// Not one: `sentence` goes under the field (`None` for empty).
    Refused {
        reason: OpenPrRefusal,
        sentence: Option<String>,
    },
}

/// Read `input` as a pull request on `host` (the signed-in one): a link
/// (also a copied `/files` page, with a query or fragment), `owner/repo#123`,
/// or `#123` / `123` meaning `here` (the board's one repository, or the
/// repository of the PR the reader shows; `None` in All repositories).
/// Nothing is fetched and the clipboard is not read.
#[uniffi::export]
pub fn open_pr_parse(input: String, host: String, here: Option<String>) -> OpenPrInput {
    match open::parse(&input, &host, here.as_deref()) {
        Ok(pull) => OpenPrInput::Pull {
            label: pull.label(),
            url: pull.url(&host),
            repo: pull.repo,
            number: pull.number,
        },
        Err(refusal) => OpenPrInput::Refused {
            sentence: refusal.sentence(),
            reason: match refusal {
                Refusal::Empty => OpenPrRefusal::Empty,
                Refusal::NotAPullRequest => OpenPrRefusal::NotAPullRequest,
                Refusal::OtherHost { .. } => OpenPrRefusal::OtherHost,
                Refusal::NeedsRepository => OpenPrRefusal::NeedsRepository,
            },
        },
    }
}

/// Open PR…'s fixed words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenPrWords {
    /// "Open PR…": the menu item.
    pub title: String,
    /// "Open a PR by link or number…": the route at the bottom of Search.
    pub route: String,
    /// "PR link or number": the field.
    pub field: String,
    /// "Open": the action.
    pub open: String,
    /// "Edit link": back to the field after a failed open.
    pub edit_link: String,
    /// The help under the field, naming what a bare #123 means here.
    pub help: String,
    /// "This pull request has no file changes."
    pub no_changes: String,
}

#[uniffi::export]
pub fn open_pr_words(here: Option<String>) -> OpenPrWords {
    OpenPrWords {
        title: copy::OPEN_PR.into(),
        route: copy::OPEN_PR_ROUTE.into(),
        field: copy::OPEN_PR_FIELD.into(),
        open: copy::OPEN.into(),
        edit_link: copy::EDIT_LINK.into(),
        help: copy::open_pr_help(here.as_deref()),
        no_changes: copy::NO_PULL_REQUEST_CHANGES.into(),
    }
}

/// "Loading owner/repo#123…", for the `label` of [`OpenPrInput::Pull`].
#[uniffi::export]
pub fn open_pr_opening(label: String) -> String {
    copy::opening(&label)
}

/// "Couldn't read owner/repo#123. Check the link or your access." It never
/// says the PR exists: a private one and a missing one answer alike.
#[uniffi::export]
pub fn open_pr_could_not_read(label: String) -> String {
    copy::could_not_read(&label)
}

// ---- The way into the reader ------------------------------------------------

/// The words of Read changes / Continue reading for one row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderEntryWords {
    /// "Diff", or "Resume" with a saved place: the row's inline action.
    pub row_action: String,
    /// "Read changes", or "Continue reading": the Details control.
    pub action: String,
    /// "Select one PR to read its changes.": nothing selected.
    pub none_selected: String,
    /// "Read changes in PR Marmot" / "Continue reading this PR": no key named.
    pub help: String,
    /// VoiceOver: "Read changes for owner/name #12".
    pub accessible_name: String,
}

/// `saved`: the PR has a reading place ([`crate::ReadingPlaces::get`]).
#[uniffi::export]
pub fn reader_entry_words(saved: bool, repo: String, number: u64) -> ReaderEntryWords {
    ReaderEntryWords {
        row_action: entry::row_action(saved).into(),
        action: entry::footer_action(saved).into(),
        none_selected: entry::footer_none(NOUN).into(),
        help: entry::tooltip_on(saved, NOUN, Platform::Touch).into(),
        accessible_name: entry::accessible_name(saved, &repo, NOUN, number),
    }
}

/// "Back to board": the reader's way out, without the desktop's "(Esc)".
#[uniffi::export]
pub fn reader_back_to_board() -> String {
    copy::back_tooltip(Platform::Touch).into()
}

// ---- What a file is coloured as -------------------------------------------

/// The grammar name for a file the renderer's own detection by extension
/// leaves plain ("Cargo.lock" → "toml", ".zshrc" → "bash", "x.vue" →
/// "html"); `None` leaves it to the renderer's own detection.
#[uniffi::export]
pub fn reader_language(path: String) -> Option<String> {
    syntax::reader_language(&path).map(str::to_owned)
}

/// A grammar's name as people say it: "rust" → "Rust", "tsx" → "TSX".
#[uniffi::export]
pub fn reader_language_name(language: String) -> String {
    copy::language_display_name(&language).to_owned()
}

/// The one sentence in a file header's description about its colouring:
/// "Syntax: Rust", or why it is plain. `on`: the Settings switch; `built`:
/// whether this build colours at all; `over_bound`: the file is past
/// [`reader_syntax_bound`]; `language`: the grammar it is (or would be)
/// coloured as, "text" for none; `has_grammar`: that grammar is built in.
#[uniffi::export]
pub fn reader_syntax_note(
    on: bool,
    built: bool,
    over_bound: bool,
    language: String,
    has_grammar: bool,
) -> String {
    copy::syntax_note(syntax::colouring(
        on,
        built,
        over_bound,
        &language,
        has_grammar,
    ))
}

/// A file is coloured only within both bounds (the desktop's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ReaderSyntaxBound {
    pub max_lines: u64,
    pub max_bytes: u64,
}

#[uniffi::export]
pub fn reader_syntax_bound() -> ReaderSyntaxBound {
    ReaderSyntaxBound {
        max_lines: MAX_SYNTAX_FILE_LINES as u64,
        max_bytes: MAX_SYNTAX_FILE_BYTES as u64,
    }
}

// ---- Stack layers and branch trees ----------------------------------------

/// A PR the reader can switch to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLayer {
    pub number: u64,
    pub title: String,
}

impl From<Layer> for ReaderLayer {
    fn from(layer: Layer) -> Self {
        Self {
            number: layer.number,
            title: layer.title,
        }
    }
}

/// What the previous or next control does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderLayerStep {
    /// Open this PR.
    To { layer: ReaderLayer },
    /// Several children: offer a chooser.
    Choose { layers: Vec<ReaderLayer> },
    /// Nothing verified that way: the control is disabled.
    Unavailable,
}

impl From<Step> for ReaderLayerStep {
    fn from(step: Step) -> Self {
        match step {
            Step::To(layer) => Self::To {
                layer: layer.into(),
            },
            Step::Choose(many) => Self::Choose {
                layers: many.into_iter().map(Into::into).collect(),
            },
            Step::Unavailable => Self::Unavailable,
        }
    }
}

/// One line of the layer menu; `layer` is `None` for a layer not loaded
/// (shown, not selectable).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLayerEntry {
    pub label: String,
    pub layer: Option<ReaderLayer>,
    pub current: bool,
}

/// Where the reader's PR sits among the loaded PRs related to it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderLayers {
    /// True for GitHub's own stack, false for a branch tree inferred from
    /// loaded PRs' targets.
    pub native: bool,
    /// "Stack #7 · Layer 2 of 4", or "Branch tree".
    pub label: String,
    /// "Layer 2 of 4" for a narrow bar, else the label.
    pub short_label: String,
    /// The menu's heading: "Stack #7 · 3 of 4 layers loaded", "Parent #41".
    pub heading: String,
    pub menu: Vec<ReaderLayerEntry>,
    pub previous: ReaderLayerStep,
    pub next: ReaderLayerStep,
    /// "Previous layer" / "Parent #41" / "Parent not loaded".
    pub previous_label: String,
    /// "Next layer" / "Child #44" / "Choose child (2)" / "No child loaded".
    pub next_label: String,
}

/// The layers of `current` among the board's loaded `rows`, or `None` when
/// it is in no stack or tree. Built only from what the board loaded: no gap
/// is jumped, nothing wraps and nothing is fetched.
#[uniffi::export]
pub fn reader_layers(current: PullRequest, rows: Vec<PullRequest>) -> Option<ReaderLayers> {
    let mut current = into_rows(vec![current]);
    let current = current.pop()?;
    let rows = into_rows(rows);
    let layers = Layers::of(&current, &rows)?;
    Some(ReaderLayers {
        native: matches!(layers, Layers::Native { .. }),
        label: layers.label(),
        short_label: layers.short_label(),
        heading: layers.heading(),
        menu: layers
            .menu(current.number)
            .into_iter()
            .map(|entry| ReaderLayerEntry {
                label: entry.label,
                layer: entry.target.map(Into::into),
                current: entry.current,
            })
            .collect(),
        previous: layers.previous().into(),
        next: layers.next().into(),
        previous_label: layers.previous_label(),
        next_label: layers.next_label(),
    })
}

/// "Return to #41": the way back from a switch that failed.
#[uniffi::export]
pub fn reader_layer_return_to(number: u64) -> String {
    layers::return_to(number)
}

/// "Couldn't open #44.": a switch that could not open its destination.
#[uniffi::export]
pub fn reader_layer_could_not_open(number: u64) -> String {
    layers::could_not_open(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prmarmot_core::board::{BoardRow, StackInfo};

    fn pull(number: u64, stack: u64, size: u64, position: Option<u64>) -> PullRequest {
        let row = BoardRow {
            id: format!("PR_{number}"),
            repo: "demo-labs/atlas".into(),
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
        };
        PullRequest::from_row(&row, crate::types::instant(1_796_000_000).unwrap(), 14)
    }

    fn child(number: u64, parent: Option<u64>) -> PullRequest {
        let mut row = pull(number, 1, 4, None);
        row.stack.as_mut().unwrap().branch = Some(crate::types::BranchLayer { parent, depth: 0 });
        row
    }

    #[test]
    fn open_pr_reads_links_and_references_and_words_its_refusals() {
        let link = open_pr_parse(
            "https://github.com/demo-labs/atlas/pull/128/files?w=1".into(),
            "github.com".into(),
            None,
        );
        assert_eq!(
            link,
            OpenPrInput::Pull {
                repo: "demo-labs/atlas".into(),
                number: 128,
                label: "demo-labs/atlas#128".into(),
                url: "https://github.com/demo-labs/atlas/pull/128".into(),
            }
        );
        let here = open_pr_parse(
            "#7".into(),
            "github.com".into(),
            Some("demo-labs/atlas".into()),
        );
        assert!(matches!(here, OpenPrInput::Pull { number: 7, .. }));
        assert_eq!(
            open_pr_parse("#7".into(), "github.com".into(), None),
            OpenPrInput::Refused {
                reason: OpenPrRefusal::NeedsRepository,
                sentence: Some("Add the repository, for example owner/repo#123.".into()),
            }
        );
        let other = open_pr_parse(
            "https://ghe.example.com/a/b/pull/1".into(),
            "github.com".into(),
            None,
        );
        assert_eq!(
            other,
            OpenPrInput::Refused {
                reason: OpenPrRefusal::OtherHost,
                sentence: Some(
                    "This link is for ghe.example.com. You\u{2019}re signed in to github.com."
                        .into()
                ),
            }
        );
        assert_eq!(
            open_pr_parse("  ".into(), "github.com".into(), None),
            OpenPrInput::Refused {
                reason: OpenPrRefusal::Empty,
                sentence: None,
            }
        );
        let words = open_pr_words(Some("demo-labs/atlas".into()));
        assert_eq!(words.title, "Open PR\u{2026}");
        assert!(words
            .help
            .ends_with("Here, #123 means demo-labs/atlas#123."));
        assert_eq!(open_pr_opening("o/r#1".into()), "Loading o/r#1\u{2026}");
    }

    #[test]
    fn the_ipad_entry_and_back_name_no_key() {
        let fresh = reader_entry_words(false, "demo-labs/atlas".into(), 12);
        assert_eq!(fresh.row_action, "Diff");
        assert_eq!(fresh.action, "Read changes");
        assert_eq!(fresh.help, "Read changes in PR Marmot");
        assert_eq!(
            fresh.accessible_name,
            "Read changes for demo-labs/atlas #12"
        );
        assert_eq!(fresh.none_selected, "Select one PR to read its changes.");
        let saved = reader_entry_words(true, "demo-labs/atlas".into(), 12);
        assert_eq!(saved.action, "Continue reading");
        assert_eq!(saved.help, "Continue reading this PR");
        assert_eq!(reader_back_to_board(), "Back to board");
    }

    #[test]
    fn a_file_says_what_it_is_coloured_as() {
        assert_eq!(
            reader_language("crates/x/Cargo.lock".into()).as_deref(),
            Some("toml")
        );
        assert_eq!(reader_language("src/main.rs".into()), None);
        assert_eq!(reader_language_name("tsx".into()), "TSX");
        assert_eq!(
            reader_syntax_note(true, true, false, "rust".into(), true),
            "Syntax: Rust"
        );
        assert_eq!(
            reader_syntax_note(true, true, true, "rust".into(), true),
            "Plain text: file exceeds the syntax colouring limit"
        );
        assert_eq!(
            reader_syntax_note(false, true, false, "rust".into(), true),
            "Syntax colouring is off"
        );
        assert_eq!(
            reader_syntax_bound(),
            ReaderSyntaxBound {
                max_lines: MAX_SYNTAX_FILE_LINES as u64,
                max_bytes: MAX_SYNTAX_FILE_BYTES as u64,
            }
        );
    }

    #[test]
    fn layers_come_from_the_loaded_rows_only() {
        let rows = vec![
            pull(41, 7, 4, Some(1)),
            pull(42, 7, 4, Some(2)),
            pull(44, 7, 4, Some(4)),
        ];
        let layers = reader_layers(rows[1].clone(), rows.clone()).expect("in a stack");
        assert!(layers.native);
        assert_eq!(layers.label, "Stack #7 \u{b7} Layer 2 of 4");
        assert_eq!(layers.short_label, "Layer 2 of 4");
        assert_eq!(layers.heading, "Stack #7 \u{b7} 3 of 4 layers loaded");
        assert_eq!(
            layers.previous,
            ReaderLayerStep::To {
                layer: ReaderLayer {
                    number: 41,
                    title: "Title 41".into(),
                }
            }
        );
        // Layer 3 is not loaded: no jump over the gap to 44.
        assert_eq!(layers.next, ReaderLayerStep::Unavailable);
        assert_eq!(layers.menu.len(), 4);
        assert!(layers.menu[1].current);
        assert_eq!(layers.menu[2].label, "Layer 3 not loaded");
        assert_eq!(layers.menu[2].layer, None);

        let tree = vec![child(10, None), child(11, Some(10)), child(12, Some(10))];
        let fork = reader_layers(tree[0].clone(), tree.clone()).expect("in a tree");
        assert!(!fork.native);
        assert_eq!(fork.label, "Branch tree");
        assert!(matches!(fork.next, ReaderLayerStep::Choose { ref layers } if layers.len() == 2));
        assert_eq!(fork.next_label, "Choose child (2)");

        let mut alone = pull(5, 0, 0, None);
        alone.stack = None;
        assert_eq!(reader_layers(alone.clone(), vec![alone]), None);
        assert_eq!(reader_layer_return_to(41), "Return to #41");
    }
}
