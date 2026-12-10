//! Which files of a comparison may reach the diff widget, decided from cheap
//! facts before any of them is parsed or prepared.
//!
//! OPEN QUESTION: every number below is a starting point for the slice-1
//! measurement, not a measured ceiling. The spec (§7) sets soft limits below
//! the first visible stall and hard limits below loss of responsiveness or
//! memory recovery on the actual build; until those runs exist these values
//! only make the policy testable. Change them here, in one place.
//!
//! Syntax colouring has its own per-file bound: a file over
//! [`MAX_SYNTAX_FILE_LINES`] lines or [`MAX_SYNTAX_FILE_BYTES`] bytes of patch
//! is drawn without colouring (decided 2026-12-09, hub 1160). It sits at the
//! automatic admission size, so every file that arrives by itself is
//! coloured and only a file loaded by hand beyond it is plain.

/// A file whose hunks fit every `AUTO_*` ceiling is shown without asking.
pub const AUTO_FILE_BYTES: usize = 256 * 1024;
pub const AUTO_FILE_LINES: usize = 2_000;
/// The widget's own default for inline emphasis and syntax spans.
pub const AUTO_LINE_BYTES: usize = 1_000;
pub const AUTO_TOTAL_BYTES: usize = 2 * 1024 * 1024;
pub const AUTO_TOTAL_LINES: usize = 20_000;

/// Above any `MAX_*` ceiling a file is never prepared here, even on request.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_FILE_LINES: usize = 50_000;
pub const MAX_LINE_BYTES: usize = 64 * 1024;
pub const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_TOTAL_LINES: usize = 100_000;

/// The largest file, in patch lines and bytes, given syntax colouring.
pub const MAX_SYNTAX_FILE_LINES: usize = AUTO_FILE_LINES;
pub const MAX_SYNTAX_FILE_BYTES: usize = AUTO_FILE_BYTES;
/// One response, decoded, before it is scanned: the transports' own cap.
pub const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// GitHub lists at most 3,000 files of a pull request.
pub const MAX_MANIFEST_FILES: usize = 3_000;
pub const MAX_FIND_HITS: usize = 1_000;
pub const MAX_FIND_QUERY_BYTES: usize = 256;
pub const MAX_REVIEW_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// GitHub stores at most 65,536 characters per comment body.
pub const MAX_COMMENT_BYTES: usize = 256 * 1024;
pub const MAX_REVIEW_BYTES: usize = 8 * 1024 * 1024;
/// Patch text a paged open holds in all before admission: what admission
/// could ever keep, admitted plus retained (each at most `MAX_TOTAL_BYTES`).
/// A proposal for Oliver (N15).
pub const PAGED_PATCH_HOLD_BYTES: usize = 2 * MAX_TOTAL_BYTES;

/// The ceilings one reader applies. [`Budget::DEFAULT`] is the constants
/// above; a measurement build may substitute its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub auto_file_bytes: usize,
    pub auto_file_lines: usize,
    pub auto_line_bytes: usize,
    pub auto_total_bytes: usize,
    pub auto_total_lines: usize,
    pub max_file_bytes: usize,
    pub max_file_lines: usize,
    pub max_line_bytes: usize,
    pub max_total_bytes: usize,
    pub max_total_lines: usize,
}

impl Budget {
    pub const DEFAULT: Budget = Budget {
        auto_file_bytes: AUTO_FILE_BYTES,
        auto_file_lines: AUTO_FILE_LINES,
        auto_line_bytes: AUTO_LINE_BYTES,
        auto_total_bytes: AUTO_TOTAL_BYTES,
        auto_total_lines: AUTO_TOTAL_LINES,
        max_file_bytes: MAX_FILE_BYTES,
        max_file_lines: MAX_FILE_LINES,
        max_line_bytes: MAX_LINE_BYTES,
        max_total_bytes: MAX_TOTAL_BYTES,
        max_total_lines: MAX_TOTAL_LINES,
    };

    /// Every file up to the hard ceilings, none deferred: the measurement's
    /// "admission off" arm.
    pub const fn hard_only(self) -> Budget {
        Budget {
            auto_file_bytes: self.max_file_bytes,
            auto_file_lines: self.max_file_lines,
            auto_line_bytes: self.max_line_bytes,
            auto_total_bytes: self.max_total_bytes,
            auto_total_lines: self.max_total_lines,
            ..self
        }
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What admission needs to know about one file, from either source: a
/// whole diff measured by [`super::patch::scan`] or one manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measure<'a> {
    pub path: &'a str,
    /// Bytes of patch text this file would hand the widget.
    pub bytes: usize,
    /// Lines inside its hunks.
    pub lines: usize,
    pub longest_line: usize,
    pub binary: bool,
    /// The source supplied text for it (a header-only change has text).
    pub patch_present: bool,
}

/// Whether a file is small enough for syntax colouring (see the module
/// header).
pub fn coloured(measure: &Measure) -> bool {
    measure.lines <= MAX_SYNTAX_FILE_LINES && measure.bytes <= MAX_SYNTAX_FILE_BYTES
}

impl<'a> Measure<'a> {
    pub fn of(file: &'a super::patch::FilePatch) -> Self {
        Self {
            path: &file.path,
            bytes: file.bytes(),
            lines: file.hunk_lines,
            longest_line: file.longest_line,
            binary: file.binary,
            patch_present: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Prepared and shown.
    Admit,
    /// A header with its counts and Load file.
    Defer(Deferred),
    /// A header with its reason and the browser route; never prepared.
    Withhold(Withheld),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deferred {
    Generated,
    Lockfile,
    Minified,
    /// Over an automatic ceiling, or over what is left of the automatic total.
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    /// Over a per-file hard ceiling.
    TooLarge,
    /// It fits by itself but not in what this reader has left.
    OverReaderLimit,
    LineTooLong,
    Binary,
    NoPatch,
}

impl Deferred {
    pub fn text(self) -> &'static str {
        match self {
            Deferred::Generated => "Generated file. Changes are hidden.",
            Deferred::Lockfile => "Lockfile. Changes are hidden.",
            Deferred::Minified => "Minified file. Changes are hidden.",
            Deferred::Large => "Large file. Changes are hidden.",
        }
    }
}

impl Withheld {
    pub fn text(self) -> &'static str {
        match self {
            Withheld::TooLarge => "This file is too large to show here.",
            Withheld::OverReaderLimit => "Loading this file would exceed this reader’s limit.",
            Withheld::LineTooLong => "A line in this file is too long to display.",
            Withheld::Binary => "Binary file. No text diff.",
            Withheld::NoPatch => "No patch was supplied for this file.",
        }
    }
}

/// What a reader has admitted so far, charged against the totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Used {
    pub bytes: usize,
    pub lines: usize,
}

impl Used {
    fn add(&mut self, file: &Measure<'_>) {
        self.bytes += file.bytes;
        self.lines += file.lines;
    }
}

/// Decide every file in manifest order, charging admitted ones to `used`.
/// Deferred and withheld files cost nothing until loaded.
pub fn admit_all(files: &[Measure<'_>], budget: &Budget, used: &mut Used) -> Vec<Admission> {
    files
        .iter()
        .map(|file| {
            let decision = decide(file, budget, *used, false);
            if decision == Admission::Admit {
                used.add(file);
            }
            decision
        })
        .collect()
}

/// An explicit Load file: the automatic ceilings and name patterns no longer
/// apply, the hard ones still do. Charges `used` when it admits.
pub fn admit_on_request(file: &Measure<'_>, budget: &Budget, used: &mut Used) -> Admission {
    let decision = decide(file, budget, *used, true);
    if decision == Admission::Admit {
        used.add(file);
    }
    decision
}

/// Load remaining files (Amp's review, "Load only what the reader can
/// show"): the files kept for Load file, in diff order, each admitted on
/// request against what this reader has left. One that no longer fits is
/// refused and later, smaller ones are still tried; nothing is fetched and
/// no ceiling is raised. Charges `used` for what it admits.
pub fn admit_remaining(files: &[Measure<'_>], budget: &Budget, used: &mut Used) -> Vec<Admission> {
    files
        .iter()
        .map(|file| admit_on_request(file, budget, used))
        .collect()
}

/// How many of `files` one Load remaining files would admit now: the N in
/// "Load remaining files (N)", never the files left over.
pub fn remaining_that_fit(files: &[Measure<'_>], budget: &Budget, used: Used) -> usize {
    let mut used = used;
    admit_remaining(files, budget, &mut used)
        .into_iter()
        .filter(|decision| *decision == Admission::Admit)
        .count()
}

fn decide(file: &Measure<'_>, budget: &Budget, used: Used, requested: bool) -> Admission {
    if file.binary {
        return Admission::Withhold(Withheld::Binary);
    }
    if !file.patch_present {
        return Admission::Withhold(Withheld::NoPatch);
    }
    // Equality fits; above trips.
    if file.longest_line > budget.max_line_bytes {
        return Admission::Withhold(Withheld::LineTooLong);
    }
    if file.bytes > budget.max_file_bytes || file.lines > budget.max_file_lines {
        return Admission::Withhold(Withheld::TooLarge);
    }
    if used.bytes + file.bytes > budget.max_total_bytes
        || used.lines + file.lines > budget.max_total_lines
    {
        return Admission::Withhold(Withheld::OverReaderLimit);
    }
    if requested {
        return Admission::Admit;
    }
    if let Some(kind) = kind_by_name(file.path) {
        return Admission::Defer(kind);
    }
    let over_auto = file.bytes > budget.auto_file_bytes
        || file.lines > budget.auto_file_lines
        || file.longest_line > budget.auto_line_bytes
        || used.bytes + file.bytes > budget.auto_total_bytes
        || used.lines + file.lines > budget.auto_total_lines;
    if over_auto {
        return Admission::Defer(Deferred::Large);
    }
    Admission::Admit
}

/// Lockfiles and minified or generated files recognised by name alone. Only
/// names that say so; anything else large is just "Large".
pub fn kind_by_name(path: &str) -> Option<Deferred> {
    let name = path.rsplit('/').next().unwrap_or(path);
    const LOCKFILES: &[&str] = &[
        "Cargo.lock",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "Gemfile.lock",
        "Podfile.lock",
        "Package.resolved",
        "composer.lock",
        "poetry.lock",
        "uv.lock",
        "Pipfile.lock",
        "go.sum",
        "mix.lock",
        "flake.lock",
        "pubspec.lock",
        "packages.lock.json",
    ];
    if LOCKFILES.contains(&name) {
        return Some(Deferred::Lockfile);
    }
    let lower = name.to_ascii_lowercase();
    if [
        ".min.js", ".min.css", ".min.mjs", ".min.map", ".js.map", ".css.map",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
    {
        return Some(Deferred::Minified);
    }
    if [
        ".pb.go",
        "_pb2.py",
        "_pb2.pyi",
        ".pb.swift",
        ".generated.ts",
        ".g.dart",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
    {
        return Some(Deferred::Generated);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colouring_stops_at_the_automatic_file_size() {
        let at = |lines, bytes| Measure {
            path: "a.rs",
            bytes,
            lines,
            longest_line: 80,
            binary: false,
            patch_present: true,
        };
        assert!(coloured(&at(MAX_SYNTAX_FILE_LINES, MAX_SYNTAX_FILE_BYTES)));
        assert!(!coloured(&at(MAX_SYNTAX_FILE_LINES + 1, 10)));
        assert!(!coloured(&at(10, MAX_SYNTAX_FILE_BYTES + 1)));
    }

    fn file(path: &str, bytes: usize, lines: usize, longest: usize) -> Measure<'_> {
        Measure {
            path,
            bytes,
            lines,
            longest_line: longest,
            binary: false,
            patch_present: true,
        }
    }

    const SMALL: Budget = Budget {
        auto_file_bytes: 100,
        auto_file_lines: 10,
        auto_line_bytes: 20,
        auto_total_bytes: 150,
        auto_total_lines: 15,
        max_file_bytes: 1_000,
        max_file_lines: 100,
        max_line_bytes: 200,
        max_total_bytes: 1_500,
        max_total_lines: 150,
    };

    #[test]
    fn equality_fits_and_one_more_trips_every_ceiling() {
        let mut used = Used::default();
        let at = admit_on_request(&file("a", 1_000, 100, 200), &SMALL, &mut used);
        assert_eq!(at, Admission::Admit);
        for (above, reason) in [
            (file("a", 1_001, 1, 1), Withheld::TooLarge),
            (file("a", 1, 101, 1), Withheld::TooLarge),
            (file("a", 1, 1, 201), Withheld::LineTooLong),
        ] {
            let mut used = Used::default();
            assert_eq!(
                admit_on_request(&above, &SMALL, &mut used),
                Admission::Withhold(reason)
            );
            assert_eq!(used, Used::default(), "a refusal charges nothing");
        }
        let auto: Vec<_> = [
            file("a", 100, 10, 20),
            file("b", 101, 1, 1),
            file("c", 1, 11, 1),
            file("d", 1, 1, 21),
        ]
        .to_vec();
        let mut used = Used::default();
        assert_eq!(
            admit_all(&auto, &SMALL, &mut used),
            vec![
                Admission::Admit,
                Admission::Defer(Deferred::Large),
                Admission::Defer(Deferred::Large),
                Admission::Defer(Deferred::Large),
            ]
        );
        assert_eq!(
            used,
            Used {
                bytes: 100,
                lines: 10
            }
        );
    }

    #[test]
    fn the_automatic_total_defers_what_comes_after_it() {
        let files = [file("a", 80, 5, 1), file("b", 70, 5, 1), file("c", 1, 6, 1)];
        let mut used = Used::default();
        let decided = admit_all(&files, &SMALL, &mut used);
        assert_eq!(
            decided,
            vec![
                Admission::Admit,
                Admission::Admit,
                Admission::Defer(Deferred::Large)
            ]
        );
        // Load file on the deferred one: past the automatic total, within the hard one.
        assert_eq!(
            admit_on_request(&files[2], &SMALL, &mut used),
            Admission::Admit
        );
        assert_eq!(
            used,
            Used {
                bytes: 151,
                lines: 16
            }
        );
    }

    #[test]
    fn the_hard_total_withholds_even_on_request() {
        let mut used = Used {
            bytes: 1_400,
            lines: 0,
        };
        assert_eq!(
            admit_on_request(&file("a", 101, 1, 1), &SMALL, &mut used),
            Admission::Withhold(Withheld::OverReaderLimit)
        );
        assert_eq!(
            admit_on_request(&file("a", 100, 1, 1), &SMALL, &mut used),
            Admission::Admit
        );
    }

    #[test]
    fn binary_and_missing_patches_are_withheld_before_sizes_count() {
        let mut binary = file("logo.png", 0, 0, 0);
        binary.binary = true;
        let mut absent = file("huge.json", 0, 0, 0);
        absent.patch_present = false;
        let mut used = Used::default();
        assert_eq!(
            admit_all(&[binary, absent], &Budget::DEFAULT, &mut used),
            vec![
                Admission::Withhold(Withheld::Binary),
                Admission::Withhold(Withheld::NoPatch)
            ]
        );
    }

    #[test]
    fn names_defer_only_when_they_say_what_the_file_is() {
        assert_eq!(kind_by_name("Cargo.lock"), Some(Deferred::Lockfile));
        assert_eq!(kind_by_name("web/yarn.lock"), Some(Deferred::Lockfile));
        assert_eq!(kind_by_name("dist/app.MIN.js"), Some(Deferred::Minified));
        assert_eq!(kind_by_name("api/v1/user.pb.go"), Some(Deferred::Generated));
        assert_eq!(kind_by_name("src/lock.rs"), None);
        assert_eq!(kind_by_name("Cargo.lock.md"), None);
        let mut used = Used::default();
        assert_eq!(
            admit_all(&[file("Cargo.lock", 1, 1, 1)], &SMALL, &mut used),
            vec![Admission::Defer(Deferred::Lockfile)]
        );
        assert_eq!(
            admit_on_request(&file("Cargo.lock", 1, 1, 1), &SMALL, &mut used),
            Admission::Admit
        );
    }

    #[test]
    fn hard_only_admits_up_to_the_hard_ceilings() {
        let open = SMALL.hard_only();
        let mut used = Used::default();
        assert_eq!(
            admit_all(&[file("a", 1_000, 100, 200)], &open, &mut used),
            vec![Admission::Admit]
        );
    }

    #[test]
    fn a_scanned_file_measures_its_own_text() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
        let files = super::super::patch::scan(diff);
        let measure = Measure::of(&files[0]);
        assert_eq!(measure.bytes, diff.len());
        assert_eq!(measure.lines, 2);
        assert_eq!(measure.path, "x");
    }

    #[test]
    fn load_remaining_takes_what_fits_in_order_and_skips_what_does_not() {
        // 1,500 bytes and 150 lines in all; 1,000 bytes already used.
        let start = Used {
            bytes: 1_000,
            lines: 10,
        };
        let kept = [
            file("a", 300, 10, 20),
            file("b", 400, 10, 20),
            file("c", 150, 10, 20),
            file("d", 100, 10, 20),
        ];
        assert_eq!(remaining_that_fit(&kept, &SMALL, start), 2);
        let mut used = start;
        assert_eq!(
            admit_remaining(&kept, &SMALL, &mut used),
            vec![
                Admission::Admit,
                Admission::Withhold(Withheld::OverReaderLimit),
                Admission::Admit,
                Admission::Withhold(Withheld::OverReaderLimit),
            ]
        );
        assert_eq!(
            used,
            Used {
                bytes: 1_450,
                lines: 30
            }
        );
        // Counting does not charge: the same files fit again.
        assert_eq!(remaining_that_fit(&kept, &SMALL, start), 2);
    }

    #[test]
    fn load_remaining_counts_lines_as_well_as_bytes() {
        let start = Used {
            bytes: 0,
            lines: 140,
        };
        let kept = [file("a", 10, 20, 20), file("b", 10, 10, 20)];
        assert_eq!(remaining_that_fit(&kept, &SMALL, start), 1);
        assert_eq!(remaining_that_fit(&[], &SMALL, start), 0);
    }

    #[test]
    fn load_remaining_never_raises_the_readers_ceilings() {
        let full = Used {
            bytes: MAX_TOTAL_BYTES,
            lines: 0,
        };
        let kept = [file("Cargo.lock", 1, 1, 1)];
        assert_eq!(remaining_that_fit(&kept, &Budget::DEFAULT, full), 0);
    }
}
