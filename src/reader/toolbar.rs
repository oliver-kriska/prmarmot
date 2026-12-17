use gpui::{FontWeight, Window};
use prmarmot_core::reader::{copy, description::DESCRIPTION};

pub(super) const LATEST: &str = "Load latest changes";

#[derive(Clone, Copy)]
pub(crate) struct Fit {
    pub back: &'static str,
    pub short: bool,
    pub reference: f32,
    pub branches: f32,
    pub layout_menu: bool,
    pub description: bool,
    pub reload: bool,
    pub latest_in_footer: bool,
    pub browser: bool,
    pub recent: bool,
}

impl Fit {
    pub fn measure(
        window: &Window,
        reference: &str,
        short: &str,
        state: Option<&str>,
        recent: bool,
        description: bool,
        changed: bool,
    ) -> Self {
        let text =
            |label, size| super::progress::measure(window, label, size, FontWeight::NORMAL).ceil();
        // Each small button has 18 points of padding and border, plus
        // the following gap. Allow for the chevron, carets and key hint.
        let button = |label| text(label, 0.875) + 26.;
        let mut room = f32::from(window.viewport_size().width)
            - 32.
            - button("Back to board")
            - 20.
            - button(copy::DONE_READING)
            - button(copy::MORE)
            - 20.
            - button(copy::LAYOUT_UNIFIED)
            - button(copy::LAYOUT_SPLIT)
            - state.map_or(0., |s| text(s, 0.875) + 22.);
        let full = (text(reference, 1.) + super::identity::BUTTON_EXTRA).min(240.);
        let compact = text(short, 1.) + super::identity::BUTTON_EXTRA;
        // Reserve a readable pair of branch names before adding optional
        // controls. Never skip over a higher priority action that lost out.
        let mut add = |width| {
            if room < full + 170. + width {
                return false;
            }
            room -= width;
            true
        };
        let latest = changed && add(button(LATEST) + 14.);
        let show_description = description && add(button(DESCRIPTION) + 24.);
        let reload = latest
            || (!changed
                && (!description || show_description)
                && add(button(copy::RELOAD_CHANGES)));
        let browser = reload && add(button(copy::OPEN_IN_BROWSER));
        let recent = browser && recent && add(button(copy::RECENT_READS) + 20.);
        let back = if room < full + 80. {
            room += button("Back to board") - button("Back");
            "Back"
        } else {
            "Back to board"
        };
        let short = room < full + 40.;
        let reference = if short { compact } else { full };
        let layout_menu = room < reference + 40.;
        if layout_menu {
            room += button(copy::LAYOUT_SPLIT) - 20.;
        }
        let branches = (room - reference - 24.).min(280.);
        Self {
            back,
            short,
            reference,
            branches,
            layout_menu,
            description: show_description,
            reload,
            latest_in_footer: changed && !latest,
            browser,
            recent,
        }
    }
}
