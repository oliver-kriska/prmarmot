use gpui::{App, FontWeight, Window};
use prmarmot_core::reader::{copy, description::DESCRIPTION};

pub(super) const LATEST: &str = "Load latest changes";

#[derive(Clone, Copy)]
pub(crate) struct Fit {
    pub back: &'static str,
    pub short: bool,
    pub reference: f32,
    pub title: f32,
    pub branches: f32,
    pub layout_menu: bool,
    pub description: bool,
    pub reload: bool,
    pub latest_in_footer: bool,
    pub browser: bool,
    pub recent: bool,
}

impl Fit {
    pub fn measure(reader: &super::ReaderView, window: &Window, cx: &App) -> Self {
        let pull = reader.pull();
        let target = &reader.target;
        let noun = reader.provider.noun();
        let short = format!(
            "{}{}",
            noun.prefix(),
            pull.map_or(target.number, |p| p.number)
        );
        let reference = format!("{}{short}", pull.map_or(&target.repo, |p| &p.repo));
        let title = pull.map_or(&target.title, |p| &p.title);
        let state = pull.and_then(|p| p.state.label());
        let description = reader.provider.reads_descriptions();
        let changed = reader.changed;
        let recent = reader
            .recent
            .as_ref()
            .is_some_and(|recent| (recent.any)(cx));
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
        let full = text(&reference, 1.) + super::identity::BUTTON_EXTRA;
        let compact = text(&short, 1.) + super::identity::BUTTON_EXTRA;
        // Let long branches shrink for Description and Load latest, but keep
        // a typical short pair legible before bringing actions out of More.
        let title = text(title, 1.).min(230.);
        let mut add = |width, pair| {
            let branches = if pull.is_some() { pair + 24. } else { 0. };
            if room < full + title + branches + width {
                return false;
            }
            room -= width;
            true
        };
        let minimum = super::identity::MIN_BRANCH_PAIR;
        let latest = changed && add(button(LATEST) + 14., minimum);
        let show_description = description && add(button(DESCRIPTION) + 24., minimum);
        let readable = 170.;
        let reload = latest
            || (!changed
                && (!description || show_description)
                && add(button(copy::RELOAD_CHANGES), readable));
        let browser = reload && add(button(copy::OPEN_IN_BROWSER), readable);
        let recent = browser && recent && add(button(copy::RECENT_READS) + 20., readable);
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
        let branches = room - reference - title - 24.;
        Self {
            back,
            short,
            reference,
            title,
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
