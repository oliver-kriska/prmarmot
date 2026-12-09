//! The board's way into the reader (hub 1241): the words every front end
//! draws for it, so the iPad can say the same sentences later.

use crate::provider::RequestNoun;

/// The row's inline action at the end of its title: Resume when that pull
/// request has a saved reading place.
pub fn row_action(saved: bool) -> &'static str {
    if saved {
        "Resume"
    } else {
        "Diff"
    }
}

/// The footer's control for the one selected row.
pub fn footer_action(saved: bool) -> &'static str {
    if saved {
        "Continue reading"
    } else {
        "Read changes"
    }
}

/// The footer's control with nothing selected.
pub fn footer_none(noun: RequestNoun) -> &'static str {
    noun.choose(
        "Select one PR to read its changes.",
        "Select one MR to read its changes.",
    )
}

/// The tooltip of both controls.
pub fn tooltip(saved: bool, noun: RequestNoun) -> &'static str {
    if saved {
        noun.choose(
            "Continue reading this PR (d)",
            "Continue reading this MR (d)",
        )
    } else {
        "Read changes in PR Marmot (d)"
    }
}

/// What VoiceOver says for both controls: `Read changes for owner/name
/// #12`, in the provider's own reference style.
pub fn accessible_name(saved: bool, repo: &str, noun: RequestNoun, number: u64) -> String {
    let reference = format!("{repo} {}{number}", noun.prefix());
    if saved {
        format!("Continue reading {reference}")
    } else {
        format!("Read changes for {reference}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_follow_the_saved_place() {
        assert_eq!(row_action(false), "Diff");
        assert_eq!(row_action(true), "Resume");
        assert_eq!(footer_action(false), "Read changes");
        assert_eq!(footer_action(true), "Continue reading");
        assert_eq!(
            footer_none(RequestNoun::Pull),
            "Select one PR to read its changes."
        );
        assert_eq!(
            tooltip(false, RequestNoun::Pull),
            "Read changes in PR Marmot (d)"
        );
        assert_eq!(
            tooltip(true, RequestNoun::Pull),
            "Continue reading this PR (d)"
        );
        assert_eq!(
            accessible_name(false, "o/r", RequestNoun::Pull, 12),
            "Read changes for o/r #12"
        );
        assert_eq!(
            accessible_name(true, "o/r", RequestNoun::Pull, 12),
            "Continue reading o/r #12"
        );
    }
}
