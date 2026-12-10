//! The board's way into the reader (hub 1241): the words every front end
//! draws for it, so the iPad can say the same sentences later.

use super::copy::Platform;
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
        super::copy::CONTINUE_READING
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

/// [`footer_none`] where the footer has no room for the sentence: its
/// beginning, "Select one PR", cut from the sentence itself. The sentence
/// stays its accessible description and its tooltip.
pub fn footer_none_short(noun: RequestNoun) -> &'static str {
    let sentence = footer_none(noun);
    sentence
        .strip_suffix(" to read its changes.")
        .unwrap_or(sentence)
}

/// The tooltip of both controls on the desktop, which names its key.
pub fn tooltip(saved: bool, noun: RequestNoun) -> &'static str {
    tooltip_on(saved, noun, Platform::Desktop)
}

/// The tooltip of both controls for `platform`: the iPad's names no key
/// (Amp's iPad reader rulings, 2026-12-10).
pub fn tooltip_on(saved: bool, noun: RequestNoun, platform: Platform) -> &'static str {
    match (platform, saved) {
        (Platform::Desktop, true) => noun.choose(
            "Continue reading this PR (d)",
            "Continue reading this MR (d)",
        ),
        (Platform::Desktop, false) => "Read changes in PR Marmot (d)",
        (Platform::Touch, true) => {
            noun.choose("Continue reading this PR", "Continue reading this MR")
        }
        (Platform::Touch, false) => "Read changes in PR Marmot",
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

    /// The footer's "Continue reading" is copy's, the one the iPad gets
    /// through ReaderEntryWords: no second copy here.
    #[test]
    fn continue_reading_is_copys() {
        assert_eq!(footer_action(true), super::super::copy::CONTINUE_READING);
        let code = include_str!("entry.rs")
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .expect("code");
        let quoted = format!("\"{}\"", super::super::copy::CONTINUE_READING);
        assert!(!code.contains(&quoted), "{quoted} is a second copy");
    }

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

    #[test]
    fn the_short_footer_line_begins_the_sentence() {
        assert_eq!(footer_none_short(RequestNoun::Pull), "Select one PR");
        for noun in [RequestNoun::Pull, RequestNoun::Merge] {
            let short = footer_none_short(noun);
            assert_ne!(short, footer_none(noun));
            assert!(footer_none(noun).starts_with(&format!("{short} ")));
        }
    }

    #[test]
    fn on_the_ipad_no_control_names_a_key() {
        for saved in [false, true] {
            let touch = tooltip_on(saved, RequestNoun::Pull, Platform::Touch);
            let desktop = tooltip_on(saved, RequestNoun::Pull, Platform::Desktop);
            assert!(!touch.contains('('), "{touch}");
            assert_eq!(desktop, tooltip(saved, RequestNoun::Pull));
            assert_eq!(desktop, format!("{touch} (d)"));
        }
        assert_eq!(
            tooltip_on(true, RequestNoun::Pull, Platform::Touch),
            "Continue reading this PR"
        );
        let back = super::super::copy::back_tooltip(Platform::Touch);
        assert_eq!(back, "Back to board");
        assert_eq!(
            super::super::copy::back_tooltip(Platform::Desktop),
            super::super::copy::BACK_TOOLTIP
        );
    }
}
