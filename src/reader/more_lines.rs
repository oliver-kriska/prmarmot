//! Load unchanged lines (Oliver, 2026-12-23): a file's header offers the
//! lines its patch leaves out. One read of the file at the comparison's head
//! commit, checked line by line against the patch, puts the whole file into
//! it as one hunk; from then on the widget's own fold rows open them, a few
//! at a time around each change or a whole gap at once, with no request.
//!
//! What is held, and its bounds: each shown file's patch that leaves lines
//! out (`more_lines::Held`, FIFO by count and bytes), and for the files whose
//! lines are in (at most `MAX_SPLICED_FILES`, FIFO: the oldest gives its lines
//! back) their own patch, to give back. The lines are charged to the reader's
//! budget like Load file, in place of the patch they replace.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{SharedString, Task};
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::admission::{self, Admission, Measure, Used, Withheld};
use prmarmot_core::reader::comparison::PullIdentity;
use prmarmot_core::reader::copy;
use prmarmot_core::reader::more_lines::{self as lines, Held, Spliced};
use prmarmot_core::reader::patch;

use super::load;

/// At most this many reads of unchanged lines in flight; an older one
/// gives way (its file goes back to its button).
pub(super) const MAX_LINE_READS: usize = 4;

/// What a shown file's header offers for its unchanged lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Offer {
    /// The button.
    Load,
    /// The read is on its way: the same button, disabled, its label
    /// saying so. Nothing moves while it waits.
    Loading,
    /// The read failed: its sentence and Try again.
    Failed(SharedString),
    /// Not offered again on this visit: its sentence, no button.
    Refused(SharedString),
    /// The lines are in and drew the file past the colouring bound: the
    /// reader's own sentence for a file shown without colours.
    Plain,
}

/// A file whose lines are in: the patch it gives back, and both charges.
struct Original {
    text: Arc<str>,
    cost: Used,
    spliced: Used,
}

/// What a file that gives its lines back is drawn with again.
pub(super) struct GiveBack {
    pub path: String,
    pub text: Arc<str>,
    pub cost: Used,
    pub spliced: Used,
}

#[derive(Default)]
pub(super) struct Lines {
    /// The provider can read a file's lines (GitHub).
    enabled: bool,
    held: Held,
    spliced: Spliced,
    /// Only the spliced files: at most `MAX_SPLICED_FILES`.
    originals: HashMap<String, Original>,
    /// Only held or spliced files, so as bounded as they are.
    offers: Rc<HashMap<String, Offer>>,
    reads: VecDeque<(String, Task<()>)>,
}

impl Lines {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    /// Hold the patches of files just shown that leave lines out.
    pub(super) fn hold(&mut self, patches: impl IntoIterator<Item = (String, Arc<str>)>) {
        if !self.enabled {
            return;
        }
        for (path, text) in patches {
            if self.spliced.contains(&path) || !lines::offered(&text) {
                continue;
            }
            let gone = self.held.hold(&path, text);
            let offers = Rc::make_mut(&mut self.offers);
            if self.held.get(&path).is_some() {
                offers.insert(path, Offer::Load);
            }
            for path in gone {
                offers.remove(&path);
            }
        }
    }

    /// Hold one file's patch, for Load file.
    pub(super) fn hold_one(&mut self, path: &str, text: &str) {
        if self.enabled && lines::offered(text) {
            self.hold([(path.to_owned(), Arc::from(text))]);
        }
    }

    /// Each file's offer, for the headers.
    pub(super) fn offers(&self) -> Rc<HashMap<String, Offer>> {
        self.offers.clone()
    }

    pub(super) fn offer(&self, path: &str) -> Option<&Offer> {
        self.offers.get(path)
    }

    /// Any read on its way: a page of files waits for it, since its charge
    /// is made against what this reader has used when it starts.
    pub(super) fn loading(&self) -> bool {
        self.offers.values().any(|offer| *offer == Offer::Loading)
    }

    /// The patch to read against, while the file offers its lines.
    pub(super) fn patch(&self, path: &str) -> Option<Arc<str>> {
        match self.offers.get(path) {
            Some(Offer::Load | Offer::Failed(_)) => self.held.get(path).cloned(),
            _ => None,
        }
    }

    pub(super) fn set(&mut self, path: &str, offer: Offer) {
        if self.offers.contains_key(path) {
            Rc::make_mut(&mut self.offers).insert(path.to_owned(), offer);
        }
    }

    /// Keep a read's task; past the bound the oldest gives way and its file
    /// goes back to its button.
    pub(super) fn keep_read(&mut self, path: String, task: Task<()>) {
        self.reads.retain(|(kept, _)| *kept != path);
        while self.reads.len() >= MAX_LINE_READS {
            if let Some((dropped, _)) = self.reads.pop_front() {
                self.set(&dropped, Offer::Load);
            }
        }
        self.reads.push_back((path, task));
    }

    fn read_done(&mut self, path: &str) {
        self.reads.retain(|(kept, _)| kept != path);
    }

    /// `path`'s lines are in. The file that gives its lines back for it, past
    /// `MAX_SPLICED_FILES`, is offered again and returned to be drawn with
    /// its own patch.
    pub(super) fn spliced(
        &mut self,
        path: &str,
        cost: Used,
        spliced: Used,
        plain: bool,
    ) -> Option<GiveBack> {
        self.read_done(path);
        let text = self.held.take(path)?;
        self.originals.insert(
            path.to_owned(),
            Original {
                text,
                cost,
                spliced,
            },
        );
        let offers = Rc::make_mut(&mut self.offers);
        if plain {
            offers.insert(path.to_owned(), Offer::Plain);
        } else {
            offers.remove(path);
        }
        let oldest = self.spliced.push(path)?;
        let original = self.originals.remove(&oldest)?;
        Rc::make_mut(&mut self.offers).remove(&oldest);
        self.hold([(oldest.clone(), original.text.clone())]);
        Some(GiveBack {
            path: oldest,
            text: original.text,
            cost: original.cost,
            spliced: original.spliced,
        })
    }

    /// A read ended without lines: its sentence, and whether Try again.
    pub(super) fn ended(&mut self, path: &str, offer: Offer) {
        self.read_done(path);
        self.set(path, offer);
    }

    #[cfg(test)]
    pub(super) fn spliced_count(&self) -> usize {
        self.spliced.len()
    }
}

/// What admission measured of a spliced patch, without its text.
pub(super) struct Size {
    bytes: usize,
    lines: usize,
    longest_line: usize,
}

impl Size {
    pub(super) fn measure<'a>(&self, path: &'a str) -> Measure<'a> {
        Measure {
            path,
            bytes: self.bytes,
            lines: self.lines,
            longest_line: self.longest_line,
            binary: false,
            patch_present: true,
        }
    }
}

/// A file read and spliced off the main thread, parsed and ready.
pub(super) struct Read {
    pub prepared: load::Prepared,
    pub original: Used,
    pub size: Size,
}

pub(super) enum Outcome {
    Read(Box<Read>),
    /// A read that can be tried again.
    Failed(SharedString),
    /// A read that would only fail the same way.
    Refused(SharedString),
}

/// The original patch's cost and whether one more line than it has would
/// still fit, before any request.
pub(super) fn room(original: &str, budget: &admission::Budget, used: Used) -> bool {
    patch::scan(original)
        .first()
        .is_some_and(|file| lines::has_room(&Measure::of(file), budget, used))
}

/// Read `path` at the head commit and splice it into `original`, off the
/// main thread. One request; nothing else is fetched.
pub(super) fn read(
    provider: &dyn Provider,
    pull: &PullIdentity,
    path: &str,
    original: &str,
) -> Outcome {
    let file = match provider.reader_file(pull, path, admission::MAX_FILE_BYTES) {
        Ok(file) => file,
        Err(error) => return Outcome::Failed(copy::unchanged_lines_failure(&error).into()),
    };
    splice_and_prepare(path, original, &file)
}

/// The rest of [`read`], given the file's text.
pub(super) fn splice_and_prepare(path: &str, original: &str, file: &str) -> Outcome {
    let refused = |text: &'static str| Outcome::Refused(text.into());
    let spliced = match lines::splice(original, file) {
        Ok(spliced) => spliced,
        Err(why) => return refused(copy::unchanged_lines_refused(why)),
    };
    let Some(before) = patch::scan(original)
        .first()
        .map(Measure::of)
        .map(|m| lines::cost(&m))
    else {
        return refused(copy::COULD_NOT_LOAD_UNCHANGED_LINES);
    };
    let Some(size) = patch::scan(&spliced).first().map(|file| {
        let measure = Measure::of(file);
        Size {
            bytes: measure.bytes,
            lines: measure.lines,
            longest_line: measure.longest_line,
        }
    }) else {
        return refused(copy::COULD_NOT_LOAD_UNCHANGED_LINES);
    };
    if size.lines <= before.lines {
        return refused(copy::NO_MORE_UNCHANGED_LINES);
    }
    match load::prepare_spliced(path.to_owned(), spliced) {
        Ok(prepared) if matches!(prepared.files.first(), Some((_, Ok(_)))) => {
            Outcome::Read(Box::new(Read {
                prepared,
                original: before,
                size,
            }))
        }
        _ => refused(copy::COULD_NOT_LOAD_UNCHANGED_LINES),
    }
}

/// The sentence for a spliced patch the budget refused.
pub(super) fn refusal(decision: Admission) -> &'static str {
    match decision {
        Admission::Withhold(Withheld::TooLarge | Withheld::LineTooLong) => {
            copy::UNCHANGED_LINES_TOO_LARGE
        }
        _ => copy::UNCHANGED_LINES_OVER_LIMIT,
    }
}

/// For the windowless screenshots.
#[cfg(all(test, feature = "shots"))]
impl super::ReaderView {
    /// The header's Load unchanged lines (or Try again) on `path`, as its
    /// button does.
    pub(crate) fn shots_more_lines(&mut self, path: &str, cx: &mut gpui::Context<Self>) {
        let at = match &self.body {
            super::Body::Ready(ready) => ready.entries.iter().position(|e| e.path == path),
            _ => None,
        };
        if let Some(at) = at {
            self.load_more_lines(at, cx);
        }
    }

    /// What `path`'s header offers for its unchanged lines, in words:
    /// `load`, `loading`, `failed: …`, `refused: …`, `plain`, or none.
    pub(crate) fn shots_more_offer(&self, path: &str) -> Option<String> {
        let super::Body::Ready(ready) = &self.body else {
            return None;
        };
        ready.more.offer(path).map(|offer| match offer {
            Offer::Load => "load".to_owned(),
            Offer::Loading => "loading".to_owned(),
            Offer::Failed(text) => format!("failed: {text}"),
            Offer::Refused(text) => format!("refused: {text}"),
            Offer::Plain => "plain".to_owned(),
        })
    }

    /// Whether the code holds this new line of `path`, shown or folded.
    pub(crate) fn shots_has_new_line(&self, path: &str, line: usize, cx: &gpui::App) -> bool {
        let super::Body::Ready(ready) = &self.body else {
            return false;
        };
        ready
            .state
            .read(cx)
            .has_line(&gpui_component::diff::DiffLinePosition::new(
                SharedString::from(path.to_owned()),
                gpui_component::diff::DiffSide::Modified,
                line,
            ))
    }

    /// The left, top, width and height of `path`'s header as last painted.
    pub(crate) fn shots_header_box(&self, path: &str) -> Option<(f32, f32, f32, f32)> {
        let super::Body::Ready(ready) = &self.body else {
            return None;
        };
        let at = ready.entries.iter().position(|e| e.path == path)?;
        let painted = self.painted.borrow();
        painted.headers.iter().find(|h| h.file == at).map(|h| {
            (
                f32::from(h.bounds.left()),
                f32::from(h.bounds.top()),
                f32::from(h.bounds.size.width),
                f32::from(h.bounds.size.height),
            )
        })
    }

    /// How many matches the find bar holds.
    pub(crate) fn shots_find_hits(&self) -> usize {
        self.find.as_ref().map_or(0, |bar| bar.hits.len())
    }

    /// Every fold of every file open, as the widget's own expand does.
    pub(crate) fn shots_open_folds(&mut self, cx: &mut gpui::Context<Self>) {
        if let super::Body::Ready(ready) = &self.body {
            ready
                .state
                .update(cx, |state, cx| state.expand_unchanged(cx));
        }
    }

    /// The review progress the toolbar draws, as text.
    pub(crate) fn shots_progress(&self) -> String {
        let super::Body::Ready(ready) = &self.body else {
            return String::new();
        };
        format!(
            "{:?}",
            prmarmot_core::reader::progress::Progress::of(
                &ready.entries,
                ready.pull.changed_files,
                ready.paged,
                &self.viewed,
                &self.viewed_changed,
            )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    /// `file(40)` with line 10 changed: one hunk, lines above and below.
    fn patch_of(path: &str) -> String {
        let mut text = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
        text.push_str("@@ -7,7 +7,7 @@\n line 7\n line 8\n line 9\n-old 10\n+line 10\n line 11\n line 12\n line 13\n");
        text
    }

    fn lines_holding(paths: &[&str]) -> Lines {
        let mut held = Lines::new(true);
        held.hold(
            paths
                .iter()
                .map(|p| (p.to_string(), Arc::from(patch_of(p).as_str()))),
        );
        held
    }

    #[test]
    fn only_a_provider_that_reads_files_holds_patches() {
        let mut off = Lines::new(false);
        off.hold_one("a.rs", &patch_of("a.rs"));
        assert!(off.offer("a.rs").is_none());
        let on = lines_holding(&["a.rs"]);
        assert_eq!(on.offer("a.rs"), Some(&Offer::Load));
        // A patch with nothing left out is not offered.
        let mut whole = Lines::new(true);
        whole.hold_one(
            "n.rs",
            "diff --git a/n.rs b/n.rs\n--- /dev/null\n+++ b/n.rs\n@@ -0,0 +1 @@\n+x\n",
        );
        assert!(whole.offer("n.rs").is_none());
    }

    #[test]
    fn a_read_splices_the_file_and_charges_its_lines() {
        let Outcome::Read(read) = splice_and_prepare("a.rs", &patch_of("a.rs"), &file(40)) else {
            panic!("spliced");
        };
        assert_eq!(
            read.size.lines, 41,
            "40 unchanged and changed rows, one removal"
        );
        assert_eq!(read.original.lines, 8);
        assert!(matches!(read.prepared.files[0], (ref p, Ok(_)) if p == "a.rs"));
        // Another file's text never goes in.
        assert!(matches!(
            splice_and_prepare("a.rs", &patch_of("a.rs"), &file(5)),
            Outcome::Refused(text) if text.as_ref() == copy::UNCHANGED_LINES_MISMATCH
        ));
    }

    #[test]
    fn the_seventeenth_file_takes_the_oldest_files_lines_back() {
        let paths: Vec<String> = (0..=lines::MAX_SPLICED_FILES)
            .map(|i| format!("f{i}.rs"))
            .collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let mut held = lines_holding(&refs);
        let cost = Used { bytes: 1, lines: 8 };
        let spliced = Used {
            bytes: 9,
            lines: 41,
        };
        for path in &paths[..lines::MAX_SPLICED_FILES] {
            assert!(held.spliced(path, cost, spliced, false).is_none());
            assert!(held.offer(path).is_none(), "its button goes");
        }
        let back = held.spliced(&paths[lines::MAX_SPLICED_FILES], cost, spliced, true);
        let back = back.expect("the oldest gives its lines back");
        assert_eq!(back.path, "f0.rs");
        assert_eq!((back.cost, back.spliced), (cost, spliced));
        assert_eq!(&*back.text, patch_of("f0.rs"));
        assert_eq!(
            held.offer("f0.rs"),
            Some(&Offer::Load),
            "and is offered again"
        );
        assert_eq!(held.offer(&paths[16]), Some(&Offer::Plain));
        assert_eq!(held.spliced_count(), lines::MAX_SPLICED_FILES);
    }

    #[test]
    fn a_failed_read_offers_try_again_and_a_refused_one_does_not() {
        let mut held = lines_holding(&["a.rs", "b.rs"]);
        held.set("a.rs", Offer::Loading);
        assert!(held.loading());
        assert!(
            held.patch("a.rs").is_none(),
            "no second read while one waits"
        );
        held.ended("a.rs", Offer::Failed(copy::TIMED_OUT.into()));
        assert!(held.patch("a.rs").is_some(), "Try again reads again");
        held.ended(
            "b.rs",
            Offer::Refused(copy::UNCHANGED_LINES_MISMATCH.into()),
        );
        assert!(held.patch("b.rs").is_none());
        assert!(!held.loading());
    }

    #[test]
    fn a_full_reader_sends_no_read() {
        let budget = admission::Budget::DEFAULT;
        let full = Used {
            bytes: 0,
            lines: budget.max_total_lines,
        };
        assert!(!room(&patch_of("a.rs"), &budget, full));
        assert!(room(
            &patch_of("a.rs"),
            &budget,
            Used { bytes: 0, lines: 8 }
        ));
    }
}
