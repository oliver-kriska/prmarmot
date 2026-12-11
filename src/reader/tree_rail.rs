//! The Files list's rows as a tree (hub 1238, Amp's ruling 1234): one line
//! each, the whole row the target. The model is core's
//! (`prmarmot_core::reader::tree`); this draws it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
};
use gpui::{MouseButton, StatefulInteractiveElement, Styled, WeakEntity};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{h_flex, ActiveTheme as _, Icon, IconName, Sizable as _};
use prmarmot_core::reader::files::{FileEntry, FileState};
use prmarmot_core::reader::patch::ChangeKind;
use prmarmot_core::reader::tree::{self, Folder, FolderMark, Leaf, Mark, Tally};

use super::ReaderView;
use crate::code_colors::KindInks;

/// Every row's height: the list is uniform.
pub(crate) const TREE_ROW_HEIGHT: f32 = 24.;
/// The Viewed slot at the row's start.
const SLOT: f32 = 16.;
/// One displayed level: the stride, with its guide inside it.
const INDENT: f32 = 12.;
/// Where a level's guide sits inside its stride.
const GUIDE_AT: f32 = 5.;
/// The disclosure's width: a chevron on folders, kept empty on leaves so a
/// leaf's name lines up with the folder names at its own level.
const DISCLOSURE: f32 = 12.;
/// The Viewed and Changed glyphs fill the slot.
const MARK: f32 = 16.;
/// The change letter's fixed column at the row's end.
const LETTER: f32 = 14.;

/// The Viewed slot's shapes: a circled check for viewed, a return arrow
/// for changed since viewed; empty for unviewed (Lucide `circle-check` and
/// `undo-2`, ISC).
pub(crate) const VIEWED_ICON: &str = "icons/circle-check.svg";
pub(crate) const CHANGED_ICON: &str = "icons/undo-2.svg";
/// A folder with some of its files viewed: the same family, a dash
/// (Lucide `circle-minus`, ISC).
pub(crate) const SOME_VIEWED_ICON: &str = "icons/circle-minus.svg";

/// What one row needs besides its model.
pub(super) struct Context<'a> {
    pub view: &'a WeakEntity<ReaderView>,
    pub inks: KindInks,
    /// The keyboard cursor's row, drawn with a ring while the tree has
    /// focus; independent of the current file's tint.
    pub cursor: Option<usize>,
    /// The current file's stroke (`code_colors::current_stroke`).
    pub stroke: u32,
    /// A filter is in force: collapsed counts say "matches".
    pub filtered: bool,
    /// Pages remain: counts say "loaded".
    pub partial: bool,
    /// The real folder whose Viewed menu is open: its row stays raised
    /// and keeps its More button.
    pub menu_folder: Option<&'a str>,
    /// The real folder row under the pointer: it shows its More button.
    pub hover_folder: Option<&'a str>,
}

fn letter_ink(inks: &KindInks, kind: ChangeKind) -> u32 {
    match kind {
        ChangeKind::Added => inks.added,
        ChangeKind::Removed => inks.removed,
        ChangeKind::Modified => inks.modified,
        ChangeKind::Renamed | ChangeKind::Copied => inks.moved,
    }
}

/// The faint guides of the displayed levels above a row.
fn indent(depth: usize, cx: &App) -> impl IntoElement {
    let guide = cx.theme().border.opacity(0.6);
    h_flex()
        .flex_none()
        .h_full()
        .children((0..depth).map(move |_| {
            div().w(px(INDENT)).h_full().flex_none().child(
                div()
                    .ml(px(GUIDE_AT))
                    .h_full()
                    .border_l_1()
                    .border_color(guide),
            )
        }))
}

/// The row shell both kinds share: id, height, stroke, hover, ring, roles.
///
/// Hub 1318 (Amp's ruling d): three states that never stand in for each
/// other. The current file has a 2 pt stroke inset at the row's leading
/// edge; hover alone fills the row; the keyboard cursor alone has the ring.
/// Stroke and ring are overlays, so no state moves the row's content, and
/// hovering the current row keeps its stroke.
fn shell(
    ix: usize,
    current: bool,
    cursor: bool,
    stroke: u32,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    h_flex()
        .id(("reader-tree", ix))
        .role(gpui::Role::TreeItem)
        .relative()
        .h(px(TREE_ROW_HEIGHT))
        .w_full()
        .flex_none()
        .px_2()
        .gap_1()
        .text_sm()
        .cursor_pointer()
        // The current row keeps a quiet tint under its stroke, so the eye
        // pairs the stroke at the rail's edge with its name across the
        // guides (hub 1332, Amp); a hover's fill replaces the tint while
        // the stroke stays.
        .when(current, |row| row.bg(theme.accent))
        .hover(|row| row.bg(theme.list_hover))
        .when(current, |row| {
            row.child(
                div()
                    .absolute()
                    .top(px(CURRENT_INSET))
                    .bottom(px(CURRENT_INSET))
                    .left(px(CURRENT_INSET))
                    .w(px(CURRENT_STROKE))
                    .rounded(px(1.))
                    .bg(gpui::rgb(stroke)),
            )
        })
        .when(cursor, |row| {
            row.aria_active_descendant().child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme.ring),
            )
        })
}

/// The current file's stroke: its width and its inset from the row's edges.
const CURRENT_STROKE: f32 = 2.;
const CURRENT_INSET: f32 = 2.;

/// A file: Viewed slot, guides, name, unresolved count, change letter.
#[allow(clippy::too_many_arguments)]
pub(super) fn leaf_row(
    ix: usize,
    leaf: &Leaf,
    entry: &FileEntry,
    mark: Mark,
    unresolved: Option<usize>,
    look: &Context,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let name = prmarmot_core::reader::files::short_name(&entry.path).to_owned();
    let quiet = mark == Mark::Viewed || entry.state != FileState::Shown;
    let spoken = tree::leaf_name(
        &entry.path,
        entry.kind,
        mark,
        unresolved,
        leaf.current,
        entry.former_path.as_deref(),
    );
    let tip: SharedString = match &entry.former_path {
        Some(former) => format!("{}\n{}", entry.path, former).into(),
        None => entry.path.clone().into(),
    };
    let view = look.view.clone();
    let at = leaf.entry;
    let path = entry.path.clone();
    let slot = div()
        .w(px(SLOT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .children(match mark {
            Mark::Unviewed => None,
            Mark::Viewed => Some(
                Icon::empty()
                    .path(VIEWED_ICON)
                    .with_size(px(MARK))
                    .text_color(theme.muted_foreground),
            ),
            Mark::Changed => Some(
                Icon::empty()
                    .path(CHANGED_ICON)
                    .with_size(px(MARK))
                    .text_color(theme.muted_foreground),
            ),
        });
    shell(ix, leaf.current, look.cursor == Some(ix), look.stroke, cx)
        .aria_level(leaf.depth + 1)
        .aria_label(spoken)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.tree_cursor = Some(path.clone());
                this.go_to_file(at, window, cx);
            });
        })
        .child(slot)
        .child(indent(leaf.depth, cx))
        .child(div().w(px(DISCLOSURE)).flex_none())
        .child(name_cell(&name, quiet, cx))
        // "(1)": known unresolved threads on this file (R29).
        .children(unresolved.filter(|n| *n > 0).map(|n| {
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("({n})"))
        }))
        .child(
            div()
                .w(px(LETTER))
                .flex_none()
                .text_right()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(crate::design::opaque(letter_ink(&look.inks, entry.kind)))
                .child(tree::kind_letter(entry.kind)),
        )
        .into_any_element()
}

/// A leaf's name, cut in the middle by drawn width (hub 1302, Amp): core's
/// `fit_name` keeps the extension and the stem's last characters whole and
/// gives way at the front, measured here with the row's own font at the
/// width the cell gets at layout (the rail, or the full-width picker). So
/// `proc_macro_generated_packed.rs` and `.stderr` stay apart in a narrow
/// rail. The row's spoken name and its tooltip keep the whole path; the
/// filter matches the path, never this text.
fn name_cell(name: &str, quiet: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let name = SharedString::from(name.to_owned());
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .when(quiet, |cell| cell.text_color(theme.muted_foreground))
        .child(
            canvas(
                move |bounds, window, _| {
                    let style = window.text_style();
                    let size = style.font_size.to_pixels(window.rem_size());
                    let height = style.line_height_in_pixels(window.rem_size());
                    let shape = |text: &str| {
                        window.text_system().shape_line(
                            SharedString::from(text.to_owned()),
                            size,
                            &[style.to_run(text.len())],
                            None,
                        )
                    };
                    let text = prmarmot_core::reader::files::fit_name(
                        &name,
                        f32::from(bounds.size.width),
                        |text| f32::from(shape(text).width),
                    );
                    (shape(&text), height)
                },
                |bounds, (line, height), window, cx| {
                    let top = bounds.origin.y + (bounds.size.height - height) / 2.;
                    let _ = line.paint(
                        gpui::point(bounds.origin.x, top),
                        height,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                },
            )
            .size_full(),
        )
}

/// A folder: its Viewed slot (none, some or all of its listed files),
/// guides, chevron, quiet name; when closed its count, "3 files · 1
/// viewed", shortened to "1/3" before the name gives way; and "Reading"
/// when the file being read is inside.
pub(super) fn folder_row(
    ix: usize,
    folder: &Folder,
    tally: Option<Tally>,
    look: &Context,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let view = look.view.clone();
    let key = folder.key.clone();
    let path = folder.path.clone();
    let open = folder.open;
    let tally = tally.unwrap_or_default();
    let cursor = look.cursor == Some(ix);
    let raised = look.menu_folder == Some(folder.path.as_str());
    let hovered = look.hover_folder == Some(folder.path.as_str());
    let count = (!open).then(|| {
        (
            tree::folder_closed_count(folder.files, tally, look.filtered, look.partial),
            tree::folder_closed_count_files(folder.files, tally, look.filtered, look.partial),
        )
    });
    let tip: SharedString = match &count {
        Some((long, _)) => format!("{}\n{long}", folder.path).into(),
        None => folder.path.clone().into(),
    };
    let slot = div()
        .w(px(SLOT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .children(
            match tally.mark() {
                FolderMark::None => None,
                FolderMark::Some => Some(SOME_VIEWED_ICON),
                FolderMark::All => Some(VIEWED_ICON),
            }
            .map(|icon| {
                Icon::empty()
                    .path(icon)
                    .with_size(px(MARK))
                    .text_color(theme.muted_foreground)
            }),
        );
    let menu_view = look.view.clone();
    let menu_path = folder.path.clone();
    let more_view = look.view.clone();
    let more_path = folder.path.clone();
    let hover_view = look.view.clone();
    let hover_path = folder.path.clone();
    // The menu's way for the pointer: a trailing More button at the row's
    // end, on the row under the pointer, the keyboard cursor's row and the
    // row whose menu is open; the count gives way to it before the name
    // does. Never a tab stop of its own (the tree is one; Shift+F10 opens
    // the cursor folder's menu).
    let more = (cursor || raised || hovered).then(|| {
        Button::new(("reader-tree-more", ix))
            .xsmall()
            .ghost()
            .tab_stop(false)
            .icon(Icon::empty().path(MORE_ICON))
            .accessibility_label(prmarmot_core::reader::copy::folder_more(&folder.path))
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                let x = event.position().x;
                let _ = more_view.update(cx, |this, cx| {
                    this.tree_cursor = Some(more_path.clone());
                    // Below the row, its right edge at the button.
                    let at = gpui::point(x + px(8.), this.tree_row_bottom(ix));
                    this.open_tree_menu(&more_path, at, gpui::Anchor::TopRight, window, cx);
                });
            })
    });
    // Closed with the file being read inside: the current row's quiet tint
    // (only the nearest shown ancestor can be closed around it). The row
    // whose menu is open stays raised; the reading's mark stays put.
    shell(ix, folder.reading, cursor, look.stroke, cx)
        .when(raised, |row| row.bg(theme.list_hover))
        .on_hover(move |over, _, cx| {
            let _ = hover_view.update(cx, |this, cx| {
                this.hover_tree_folder(&hover_path, *over, cx)
            });
        })
        .aria_level(folder.depth + 1)
        .aria_expanded(open)
        .aria_label(tree::folder_name(
            folder,
            Some(tally),
            look.filtered,
            look.partial,
        ))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(move |_, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.tree_cursor = Some(path.clone());
                this.fold_folder(&key, !open, cx);
            });
        })
        // A right-click opens the folder's Viewed menu where it was pressed;
        // the reading's mark stays where it is.
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let _ = menu_view.update(cx, |this, cx| {
                this.tree_cursor = Some(menu_path.clone());
                this.open_tree_menu(
                    &menu_path,
                    event.position,
                    gpui::Anchor::TopLeft,
                    window,
                    cx,
                );
            });
        })
        .child(slot)
        .child(indent(folder.depth, cx))
        .child(
            div()
                .w(px(DISCLOSURE))
                .flex_none()
                .flex()
                .items_center()
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall()
                    .text_color(theme.muted_foreground),
                ),
        )
        .child(folder_cell(&folder.label, count, cx))
        .when(folder.reading, |row| {
            row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("\u{b7} {}", tree::READING)),
            )
        })
        .children(more)
        .into_any_element()
}

/// The More button's shape.
const MORE_ICON: &str = "icons/ellipsis.svg";

/// The gap between a closed folder's name and its count.
const COUNT_GAP: f32 = 6.;

/// A folder's name and, when closed, its count after it, measured with the
/// row's own fonts at the width the cell gets: "3 files · 1 viewed" while
/// both fit, else "3 files", else no count (`tree::fit_folder_count`), and
/// only then is the name cut, at its end (`files::fit_name`).
fn folder_cell(label: &str, count: Option<(String, String)>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let label = SharedString::from(label.to_owned());
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .text_color(theme.muted_foreground)
        .child(
            canvas(
                move |bounds, window, _| {
                    let style = window.text_style();
                    let rem = window.rem_size();
                    let size = style.font_size.to_pixels(rem);
                    let height = style.line_height_in_pixels(rem);
                    let small = gpui::rems(0.75).to_pixels(rem);
                    let shape = |text: &str, size: gpui::Pixels| {
                        window.text_system().shape_line(
                            SharedString::from(text.to_owned()),
                            size,
                            &[style.to_run(text.len())],
                            None,
                        )
                    };
                    let available = f32::from(bounds.size.width);
                    let count = count.as_ref().and_then(|(long, files)| {
                        let name = f32::from(shape(&label, size).width);
                        let long_line = shape(long, small);
                        let files_line = shape(files, small);
                        match tree::fit_folder_count(
                            available,
                            name,
                            f32::from(long_line.width),
                            f32::from(files_line.width),
                            COUNT_GAP,
                        ) {
                            tree::CountFit::Long => Some(long_line),
                            tree::CountFit::Files => Some(files_line),
                            tree::CountFit::None => None,
                        }
                    });
                    let room = available
                        - count
                            .as_ref()
                            .map_or(0., |line| f32::from(line.width) + COUNT_GAP);
                    let text = prmarmot_core::reader::files::fit_name(&label, room, |text| {
                        f32::from(shape(text, size).width)
                    });
                    (shape(&text, size), count, height)
                },
                |bounds, (name, count, height), window, cx| {
                    let top = bounds.origin.y + (bounds.size.height - height) / 2.;
                    let _ = name.paint(
                        gpui::point(bounds.origin.x, top),
                        height,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    if let Some(count) = count {
                        let left = bounds.origin.x + bounds.size.width - count.width;
                        let _ = count.paint(
                            gpui::point(left, top),
                            height,
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                },
            )
            .size_full(),
        )
}

/// What one projection of the tree depends on (hub 1245 #4). Scrolling the
/// code or the list touches none of it, so a scroll never rebuilds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TreeKey {
    /// The listing's identity: every page, load or reload makes a new one.
    pub listing: usize,
    pub query: String,
    pub unviewed_only: bool,
    /// Changes to the Viewed marks.
    pub viewed: u64,
    /// Changes to the folds (0 before the visit's folds exist).
    pub folds: u64,
    pub current: Option<usize>,
}

/// Everything one projection of the tree reads, and nothing else: the
/// projection is a function of these alone, and [`TreeInputs::key`] names
/// every field, so an input cannot reach the rows without reaching the key
/// (review 8, nit 8). Sets are keyed by the counter their owner bumps on
/// every change.
pub(super) struct TreeInputs<'a> {
    pub entries: &'a std::rc::Rc<Vec<FileEntry>>,
    pub query: &'a str,
    pub unviewed_only: bool,
    /// The Viewed marks and the changed-since-viewed ones, with the
    /// counter bumped whenever either changes.
    pub viewed: &'a std::collections::HashSet<String>,
    pub changed: &'a std::collections::HashSet<String>,
    pub viewed_gen: u64,
    /// The visit's folds, none before they exist (every folder open).
    pub folds: Option<&'a tree::Folds>,
    pub current: Option<usize>,
}

impl TreeInputs<'_> {
    /// The cache key. Every field is taken apart here: a new input left
    /// out of the key does not compile.
    pub fn key(&self) -> TreeKey {
        let TreeInputs {
            entries,
            query,
            unviewed_only,
            viewed: _,
            changed: _,
            viewed_gen,
            folds,
            current,
        } = self;
        TreeKey {
            listing: std::rc::Rc::as_ptr(entries) as usize,
            query: (*query).to_owned(),
            unviewed_only: *unviewed_only,
            viewed: *viewed_gen,
            folds: folds.map_or(0, |f| f.generation() + 1),
            current: *current,
        }
    }

    /// Which entries the Files filter keeps: the path query, and Unviewed
    /// only.
    pub fn shown(&self) -> Vec<bool> {
        let mut shown = vec![false; self.entries.len()];
        for at in prmarmot_core::reader::files::filter(self.entries, self.query) {
            shown[at] = !(self.unviewed_only && self.viewed.contains(&self.entries[at].path));
        }
        shown
    }

    /// The projection: rows, marks and the filter's count.
    pub fn project(&self) -> Projection {
        let shown = self.shown();
        let items: Vec<tree::Item> = self
            .entries
            .iter()
            .zip(&shown)
            .map(|(entry, &shown)| tree::Item {
                path: &entry.path,
                shown,
            })
            .collect();
        let open = tree::Folds::new(tree::Shape::Open, None);
        let folds = self.folds.unwrap_or(&open);
        let searching = !self.query.trim().is_empty();
        let rows = tree::rows(&items, folds, searching, self.current);
        let paths: Vec<&str> = self.entries.iter().map(|e| e.path.as_str()).collect();
        Projection {
            tallies: std::rc::Rc::new(tree::tallies(&rows, &paths, self.viewed, self.changed)),
            rows: std::rc::Rc::new(rows),
            marks: std::rc::Rc::new(
                self.entries
                    .iter()
                    .map(|entry| mark(self.viewed, self.changed, &entry.path))
                    .collect(),
            ),
            matching: shown.iter().filter(|&&s| s).count(),
            shown: std::rc::Rc::new(shown),
        }
    }
}

/// A file's Viewed slot in the tree.
pub(super) fn mark(
    viewed: &std::collections::HashSet<String>,
    changed: &std::collections::HashSet<String>,
    path: &str,
) -> Mark {
    if viewed.contains(path) {
        Mark::Viewed
    } else if changed.contains(path) {
        Mark::Changed
    } else {
        Mark::Unviewed
    }
}

/// One projection: the rows, each entry's Viewed slot and how many loaded
/// files the filters keep.
#[derive(Clone, Default)]
pub(super) struct Projection {
    pub rows: std::rc::Rc<Vec<tree::Row>>,
    pub marks: std::rc::Rc<Vec<Mark>>,
    pub matching: usize,
    /// Which entries the filters keep, by index.
    pub shown: std::rc::Rc<Vec<bool>>,
    /// Each folder row's Viewed tally, beside `rows`.
    pub tallies: std::rc::Rc<Vec<Option<Tally>>>,
}

/// The single cached projection, and the listing it was built from (held,
/// so its address is never reused while it is the key).
#[derive(Default)]
pub(super) struct TreeCache {
    built: Option<(TreeKey, std::rc::Rc<Vec<FileEntry>>, Projection)>,
    /// How many times a projection was built, for tests.
    pub builds: u64,
}

impl TreeCache {
    /// The projection for `key`: the cached one when nothing it depends on
    /// changed, otherwise a new one from `build`.
    pub fn get(
        &mut self,
        key: TreeKey,
        listing: &std::rc::Rc<Vec<FileEntry>>,
        build: impl FnOnce() -> Projection,
    ) -> Projection {
        if let Some((held, _, projection)) = &self.built {
            if *held == key {
                return projection.clone();
            }
        }
        let projection = build();
        self.builds += 1;
        self.built = Some((key, listing.clone(), projection.clone()));
        projection
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn key() -> TreeKey {
        TreeKey {
            listing: 1,
            query: String::new(),
            unviewed_only: false,
            viewed: 0,
            folds: 1,
            current: Some(0),
        }
    }

    /// Hub 1245 #4: the same key (a render after a scroll changes no part
    /// of it) reuses the projection; each part of the key rebuilds it.
    #[test]
    fn the_tree_is_rebuilt_only_when_what_it_shows_changes() {
        let listing = Rc::new(Vec::new());
        let mut cache = TreeCache::default();
        let first = cache.get(key(), &listing, Projection::default);
        let again = cache.get(key(), &listing, || unreachable!("a scroll rebuilt"));
        assert!(Rc::ptr_eq(&first.rows, &again.rows));
        assert_eq!(cache.builds, 1);
        let changes: [fn(&mut TreeKey); 6] = [
            |k| k.listing = 2,
            |k| k.query = "lib".into(),
            |k| k.unviewed_only = true,
            |k| k.viewed = 1,
            |k| k.folds = 2,
            |k| k.current = Some(1),
        ];
        for (at, change) in changes.iter().enumerate() {
            let mut changed = key();
            change(&mut changed);
            cache.get(changed, &listing, Projection::default);
            assert_eq!(cache.builds, 2 + 2 * at as u64, "part {at} rebuilds");
            cache.get(key(), &listing, Projection::default);
        }
    }

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            former_path: None,
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 1,
            state: FileState::Shown,
            metadata_only: false,
            mode_changed: false,
            version: None,
        }
    }

    /// Review 8, nit 8: every input the rows depend on reaches the key.
    /// Each change below alters what the tree shows; each must alter the
    /// key too, or the cache would keep stale rows.
    #[test]
    fn every_input_the_rows_read_is_in_the_key() {
        use std::collections::HashSet;
        let entries = Rc::new(vec![entry("src/a.rs"), entry("src/b/c.rs"), entry("d.rs")]);
        let other = Rc::new(vec![entry("src/a.rs"), entry("d.rs")]);
        let none = HashSet::new();
        let viewed: HashSet<String> = ["src/a.rs".to_owned()].into();
        let mut folds = tree::Folds::new(tree::Shape::Open, None);
        let base = TreeInputs {
            entries: &entries,
            query: "",
            unviewed_only: false,
            viewed: &none,
            changed: &none,
            viewed_gen: 0,
            folds: None,
            current: None,
        };
        let shows = |inputs: &TreeInputs| {
            let p = inputs.project();
            (
                format!("{:?}", p.rows),
                format!("{:?}", p.marks),
                p.matching,
            )
        };
        let before = (base.key(), shows(&base));
        let rows_before = before.1.clone();
        let mut cases: Vec<(&str, TreeInputs)> = vec![
            (
                "listing",
                TreeInputs {
                    entries: &other,
                    ..base
                },
            ),
            (
                "query",
                TreeInputs {
                    query: "b/",
                    ..base
                },
            ),
            (
                "unviewed only",
                TreeInputs {
                    unviewed_only: true,
                    viewed: &viewed,
                    viewed_gen: 1,
                    ..base
                },
            ),
            (
                "a Viewed mark",
                TreeInputs {
                    viewed: &viewed,
                    viewed_gen: 1,
                    ..base
                },
            ),
            (
                "a changed mark",
                TreeInputs {
                    changed: &viewed,
                    viewed_gen: 1,
                    ..base
                },
            ),
            (
                "current",
                TreeInputs {
                    current: Some(0),
                    ..base
                },
            ),
        ];
        folds.set("src", false, false);
        cases.push((
            "folds",
            TreeInputs {
                folds: Some(&folds),
                ..base
            },
        ));
        for (what, inputs) in &cases {
            let after = (inputs.key(), shows(inputs));
            assert_ne!(after.1, rows_before, "{what} changes what the tree shows");
            assert_ne!(after.0, before.0, "{what} reaches the key");
        }
    }
}
