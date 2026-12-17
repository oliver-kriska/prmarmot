//! The Files list as a compact directory tree (hub 1238, Amp's ruling 1234).
//!
//! The tree is a map of the loaded files, nothing more: the code keeps its
//! manifest order, and nothing here touches the reading position. Folds,
//! the keyboard cursor and the reading mark are kept by real paths, never
//! by row numbers or joined labels, so a page that arrives, a filter or a
//! chain that splits leaves them where they belong.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use super::admission::MAX_MANIFEST_FILES;
use super::patch::ChangeKind;

/// Up to this many known files every folder starts open; above it only the
/// folders on the way to the file being read (a starting threshold, not a
/// measured limit).
pub const EXPAND_ALL_UP_TO: usize = 200;

/// Folds one visit remembers: at most one per folder of the largest
/// manifest, oldest first out.
pub const MAX_FOLDS: usize = MAX_MANIFEST_FILES;

/// How folders start, chosen once per visit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Every folder open.
    Open,
    /// Only the folders on the way to the entry file open.
    Compact,
}

impl Shape {
    /// From what is known when the first files arrive: GitHub's count when
    /// there is one, else the first batch, and compact whenever more pages
    /// are known to come.
    pub fn for_visit(total: Option<usize>, loaded: usize, more_pages: bool) -> Shape {
        let known = match total {
            Some(total) => total,
            None if more_pages => return Shape::Compact,
            None => loaded,
        };
        if known <= EXPAND_ALL_UP_TO {
            Shape::Open
        } else {
            Shape::Compact
        }
    }
}

/// One loaded file, as the tree needs it.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    pub path: &'a str,
    /// Kept by the filter, Unviewed only included.
    pub shown: bool,
}

/// One displayed row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Folder(Folder),
    Leaf(Leaf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The outermost real folder of the row: what its fold is kept by.
    pub key: String,
    /// The innermost real folder: its full path.
    pub path: String,
    /// What it shows: one folder, or a chain joined as `a/b/c`.
    pub label: String,
    /// Displayed depth, from 0.
    pub depth: usize,
    pub open: bool,
    /// Loaded files below it that the filter keeps, nested included.
    pub files: usize,
    /// Closed, with the file being read somewhere inside.
    pub reading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    /// The file's index in the manifest.
    pub entry: usize,
    pub path: String,
    pub depth: usize,
    /// The file being read.
    pub current: bool,
}

impl Row {
    /// The real path a row stands for: a leaf's file, a folder's innermost
    /// folder.
    pub fn path(&self) -> &str {
        match self {
            Row::Folder(folder) => &folder.path,
            Row::Leaf(leaf) => &leaf.path,
        }
    }

    pub fn depth(&self) -> usize {
        match self {
            Row::Folder(folder) => folder.depth,
            Row::Leaf(leaf) => leaf.depth,
        }
    }
}

/// Which folders are open, by their outer real path. Browsing folds last
/// the visit; folds made while a text query is in force last only as long
/// as the query.
#[derive(Debug, Clone)]
pub struct Folds {
    shape: Shape,
    browse: Bounded,
    search: Bounded,
    /// Folders the reading opened on its way ([`Folds::follow`]), to close
    /// once it has left them; at most [`MAX_FOLDS`], oldest first out.
    followed: VecDeque<String>,
    /// A folder the reader closed by hand while reading inside it: it stays
    /// closed while the reading moves within it.
    held: Option<String>,
    /// Counts every change, so a cached projection knows it is stale.
    generation: u64,
}

/// Just the row closed by a Viewed command, not a snapshot of the tree.
#[derive(Debug)]
pub struct ViewedFold {
    key: String,
    searching: bool,
    generation: u64,
    reopened: bool,
    followed: Vec<String>,
    held: Option<String>,
}

/// `path` lies inside the real folder `folder`.
fn within(path: &str, folder: &str) -> bool {
    path.len() > folder.len() && path.starts_with(folder) && path.as_bytes()[folder.len()] == b'/'
}

/// The real folders on the way to the file `path`, outermost first.
fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(move |(at, _)| &path[..at])
}

impl Folds {
    /// The visit's folds: for [`Shape::Compact`], the folders on the way to
    /// `entry` start open.
    pub fn new(shape: Shape, entry: Option<&str>) -> Folds {
        let mut folds = Folds {
            shape,
            browse: Bounded::default(),
            search: Bounded::default(),
            followed: VecDeque::new(),
            held: None,
            generation: 0,
        };
        if shape == Shape::Compact {
            if let Some((dir, _)) = entry.and_then(|path| path.rsplit_once('/')) {
                for (at, _) in dir.match_indices('/') {
                    folds.browse.set(&dir[..at], true);
                }
                folds.browse.set(dir, true);
            }
        }
        folds
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    /// How many changes these folds have seen.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the folder kept by `key` is open.
    pub fn is_open(&self, key: &str, searching: bool) -> bool {
        if searching {
            // A text query opens the way to its matches; only a fold made
            // during it closes one.
            return self.search.get(key).unwrap_or(true);
        }
        self.browse.get(key).unwrap_or(self.shape == Shape::Open)
    }

    fn store(&mut self, searching: bool) -> &mut Bounded {
        if searching {
            &mut self.search
        } else {
            &mut self.browse
        }
    }

    /// Open or close the folder kept by `key`. Opening one the reader
    /// held closed ends that hold.
    pub fn set(&mut self, key: &str, open: bool, searching: bool) {
        self.store(searching).set(key, open);
        if !searching && open && self.held.as_deref() == Some(key) {
            self.held = None;
        }
        self.generation += 1;
    }

    /// The reader opened or closed a folder row by hand: [`Folds::open_row`],
    /// and the folder is the reader's, no longer the reading's to close.
    /// Closed while `current` (the file being read) is inside, it stays
    /// closed while the reading moves within it ([`Folds::hold_closed`]).
    pub fn by_hand(&mut self, folder: &Folder, open: bool, searching: bool, current: Option<&str>) {
        self.open_row(folder, open, searching);
        if let Some(row) = self.store(searching).rows.get_mut(&folder.key) {
            row.intent = if open {
                Intent::Reopened
            } else {
                Intent::Default
            };
        }
        if searching {
            return;
        }
        let key = folder.key.as_str();
        if open {
            // The row's chain, from its outer folder to its inner one.
            let inner = folder.path.as_str();
            self.followed
                .retain(|k| !(k == key || (within(k, key) && (k == inner || within(inner, k)))));
            if self
                .held
                .as_deref()
                .is_some_and(|held| held == key || within(held, key))
            {
                self.held = None;
            }
        } else {
            self.followed.retain(|k| !(k == key || within(k, key)));
            self.hold_closed(key, current);
        }
    }

    /// Close one displayed row. An explicit folder command can override
    /// a hand-opened row; the last individual tick cannot. Use the same
    /// hold as a disclosure click, even around the file being read.
    pub fn close_viewed(
        &mut self,
        folder: &Folder,
        searching: bool,
        current: Option<&str>,
        explicit: bool,
    ) -> Option<ViewedFold> {
        let key = &folder.key;
        if !self.is_open(key, searching) {
            if explicit && !searching {
                self.hold_closed(key, current);
            }
            return None;
        }
        let reopened = self
            .store(searching)
            .rows
            .get(key)
            .is_some_and(|row| row.intent == Intent::Reopened);
        if reopened && !explicit {
            return None;
        }
        let followed = self
            .followed
            .iter()
            .filter(|k| !searching && (*k == key || within(k, key)))
            .cloned()
            .collect();
        let held = self.held.clone().filter(|k| !searching && within(k, key));
        self.by_hand(folder, false, searching, current);
        let generation = self.generation;
        self.store(searching).rows.get_mut(key)?.intent = Intent::Viewed(generation);
        Some(ViewedFold {
            key: key.clone(),
            searching,
            generation,
            reopened,
            followed,
            held,
        })
    }

    /// Undo only the mark's disclosure. A later click (even open then
    /// close), eviction or clearing the search supersedes that choice.
    pub fn undo_viewed(&mut self, undo: ViewedFold, current: Option<&str>) {
        let Some(row) = self.store(undo.searching).rows.get_mut(&undo.key) else {
            return;
        };
        if row.intent != Intent::Viewed(undo.generation) {
            return;
        }
        row.intent = if undo.reopened {
            Intent::Reopened
        } else {
            Intent::Default
        };
        // Leaving the folder or closing a different row ends this hold.
        // Do not reinstate that old reading path over a newer one.
        let still_held = !undo.searching && self.held.as_ref() == Some(&undo.key);
        self.set(&undo.key, true, undo.searching);
        if still_held {
            if let Some(held) = undo.held {
                self.hold_closed(&held, current);
            }
            for key in undo.followed {
                if current.is_some_and(|path| within(path, &key))
                    && !self.followed.contains(&key)
                    && self.followed.len() < MAX_FOLDS
                {
                    self.followed.push_back(key);
                }
            }
        }
    }

    /// The reading moved to the file `path` by itself (a passive scroll):
    /// the closed folders on its way open, and the folders it opened before
    /// and has now left close again ([`Folds::closes_on_leave`]). Only for
    /// browsing: the caller leaves the folds alone under a text query or
    /// when the filter hides the file. One update; true when anything
    /// opened or closed.
    pub fn follow(&mut self, path: &str) -> bool {
        if self.held.as_deref().is_some_and(|held| !within(path, held)) {
            self.held = None;
        }
        let left: Vec<String> = self
            .followed
            .iter()
            .filter(|key| !within(path, key))
            .cloned()
            .collect();
        let closing: Vec<String> = left
            .iter()
            .filter(|key| self.closes_on_leave(key))
            .cloned()
            .collect();
        self.followed.retain(|key| within(path, key));
        let mut changed = !closing.is_empty();
        for key in &closing {
            self.browse.set(key, false);
        }
        for dir in folders_of(path) {
            if self.held.as_deref() == Some(dir) {
                break;
            }
            if !self.is_open(dir, false) {
                self.browse.set(dir, true);
                self.followed.push_back(dir.to_owned());
                while self.followed.len() > MAX_FOLDS {
                    self.followed.pop_front();
                }
                changed = true;
            }
        }
        if changed {
            self.generation += 1;
        }
        changed
    }

    /// One place for the first rule: a folder the reading opened closes
    /// once the reading has left it, unless the reader opened a folder
    /// inside it by hand, which needs it open to stay in sight.
    fn closes_on_leave(&self, key: &str) -> bool {
        self.is_open(key, false)
            && !self
                .browse
                .rows
                .iter()
                .any(|(k, row)| row.open && within(k, key) && !self.followed.iter().any(|f| f == k))
    }

    /// One place for the second rule: a folder closed by hand around the
    /// file being read stays closed while the reading moves inside it;
    /// leaving it, or opening it, ends that.
    fn hold_closed(&mut self, key: &str, current: Option<&str>) {
        if current.is_some_and(|current| within(current, key)) {
            self.held = Some(key.to_owned());
        }
    }

    /// The folders the reading opened and still holds open, oldest first.
    pub fn opened_by_reading(&self) -> impl Iterator<Item = &str> {
        self.followed.iter().map(String::as_str)
    }

    /// Open or close a folder row. Opening a chain row `a/b/c` opens
    /// every real folder in it, so a later page that splits the chain
    /// leaves what the user opened open (review 0c5ed7a H1); closing
    /// closes the outer folder, which the row is kept by.
    pub fn open_row(&mut self, folder: &Folder, open: bool, searching: bool) {
        self.set(&folder.key, open, searching);
        if !open {
            return;
        }
        let inner = folder
            .path
            .strip_prefix(folder.key.as_str())
            .and_then(|rest| rest.strip_prefix('/'));
        if let Some(inner) = inner {
            let store = self.store(searching);
            for (at, _) in inner.match_indices('/') {
                store.set(&folder.path[..folder.key.len() + 1 + at], true);
            }
            store.set(&folder.path, true);
        }
    }

    /// The query was cleared: folds made during it go.
    pub fn end_search(&mut self) {
        self.search = Bounded::default();
        self.generation += 1;
    }
}

/// Scrolling or jumping to a file may show a row without changing the
/// reader's last choice about automatic folding and Undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Intent {
    Default,
    Reopened,
    Viewed(u64),
}

#[derive(Debug, Clone, Copy)]
struct Disclosure {
    open: bool,
    intent: Intent,
}

/// A bounded path → disclosure map, oldest entry evicted first.
#[derive(Debug, Clone, Default)]
struct Bounded {
    rows: HashMap<String, Disclosure>,
    order: VecDeque<String>,
}

impl Bounded {
    fn get(&self, key: &str) -> Option<bool> {
        self.rows.get(key).map(|row| row.open)
    }

    fn set(&mut self, key: &str, open: bool) {
        if let Some(row) = self.rows.get_mut(key) {
            row.open = open;
        } else {
            self.rows.insert(
                key.to_owned(),
                Disclosure {
                    open,
                    intent: Intent::Default,
                },
            );
            self.order.push_back(key.to_owned());
            while self.order.len() > MAX_FOLDS {
                if let Some(old) = self.order.pop_front() {
                    self.rows.remove(&old);
                }
            }
        }
    }
}

/// The displayed rows: folders first, then files, each group in natural
/// order of its name; chains of folders holding one folder and no file
/// joined (judged on every loaded path, before filtering); folders the
/// filter empties left out.
pub fn rows(items: &[Item], folds: &Folds, searching: bool, current: Option<usize>) -> Vec<Row> {
    let mut root = Dir::default();
    for (entry, item) in items.iter().enumerate() {
        let mut dir = &mut root;
        let mut parts = item.path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                dir.files.push(entry);
            } else {
                dir = dir.dirs.entry(part.to_owned()).or_default();
            }
        }
    }
    root.count(items);
    let mut out = Vec::new();
    let walk = Walk {
        items,
        folds,
        searching,
        current,
    };
    walk.children(&root, "", 0, &mut out);
    out
}

/// One folder of the loaded paths.
#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<usize>,
    /// Files below that the filter keeps, nested included.
    shown: usize,
}

impl Dir {
    fn count(&mut self, items: &[Item]) {
        self.shown = self.files.iter().filter(|&&f| items[f].shown).count();
        for dir in self.dirs.values_mut() {
            dir.count(items);
            self.shown += dir.shown;
        }
    }

    /// Joined into its one subfolder: no file of its own, one folder.
    fn joins(&self) -> Option<(&String, &Dir)> {
        if self.files.is_empty() && self.dirs.len() == 1 {
            self.dirs.iter().next()
        } else {
            None
        }
    }
}

struct Walk<'a, 'b> {
    items: &'a [Item<'b>],
    folds: &'a Folds,
    searching: bool,
    current: Option<usize>,
}

impl Walk<'_, '_> {
    fn children(&self, dir: &Dir, prefix: &str, depth: usize, out: &mut Vec<Row>) {
        let join = |name: &str| {
            if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            }
        };
        // Folders, each followed down its chain of lone subfolders.
        let mut folders: Vec<(String, String, String, &Dir)> = dir
            .dirs
            .iter()
            .filter(|(_, sub)| sub.shown > 0)
            .map(|(name, sub)| {
                let key = join(name);
                let mut label = name.clone();
                let mut path = key.clone();
                let mut inner = sub;
                while let Some((next, deeper)) = inner.joins() {
                    label = format!("{label}/{next}");
                    path = format!("{path}/{next}");
                    inner = deeper;
                }
                (label, key, path, inner)
            })
            .collect();
        folders.sort_by(|a, b| natural(&a.0, &b.0).then_with(|| a.2.cmp(&b.2)));
        for (label, key, path, inner) in folders {
            let open = self.folds.is_open(&key, self.searching);
            // The file being read, if the filter keeps it, is below.
            let holds_current = self
                .current
                .and_then(|c| self.items.get(c))
                .is_some_and(|item| {
                    item.shown
                        && item.path.starts_with(path.as_str())
                        && item.path.as_bytes().get(path.len()) == Some(&b'/')
                });
            out.push(Row::Folder(Folder {
                key,
                path: path.clone(),
                label,
                depth,
                open,
                files: inner.shown,
                reading: !open && holds_current,
            }));
            if open {
                self.children(inner, &path, depth + 1, out);
            }
        }
        let mut files: Vec<usize> = dir
            .files
            .iter()
            .copied()
            .filter(|&f| self.items[f].shown)
            .collect();
        files.sort_by(|&a, &b| {
            let (a, b) = (self.items[a].path, self.items[b].path);
            natural(name_of(a), name_of(b)).then_with(|| a.cmp(b))
        });
        out.extend(files.into_iter().map(|entry| {
            Row::Leaf(Leaf {
                entry,
                path: self.items[entry].path.to_owned(),
                depth,
                current: self.current == Some(entry),
            })
        }));
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Case-insensitive natural order: `f2` before `f10`; the exact text breaks
/// ties.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let digits = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut run = String::new();
                    while let Some(d) = it.peek().copied().filter(char::is_ascii_digit) {
                        run.push(d);
                        it.next();
                    }
                    run
                };
                let (m, n) = (digits(&mut x), digits(&mut y));
                let (m_trim, n_trim) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let by_value = m_trim
                    .len()
                    .cmp(&n_trim.len())
                    .then_with(|| m_trim.cmp(n_trim));
                if by_value != Ordering::Equal {
                    return by_value;
                }
            }
            (Some(p), Some(q)) => {
                let by_letter = p.to_lowercase().cmp(q.to_lowercase());
                if by_letter != Ordering::Equal {
                    return by_letter;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The row a real path is shown on: its own, the one a joined chain shows
/// it in, or else its nearest displayed ancestor.
pub fn locate(rows: &[Row], path: &str) -> Option<usize> {
    let within = |folder: &Folder| {
        folder.path == path
            || (path.starts_with(folder.key.as_str())
                && folder.path.starts_with(path)
                && folder.path.as_bytes().get(path.len()) == Some(&b'/')
                && (path.len() == folder.key.len()
                    || path.as_bytes().get(folder.key.len()) == Some(&b'/')))
    };
    let ancestor = |folder: &Folder| {
        path.starts_with(folder.path.as_str())
            && path.as_bytes().get(folder.path.len()) == Some(&b'/')
    };
    rows.iter()
        .position(|row| match row {
            Row::Leaf(leaf) => leaf.path == path,
            Row::Folder(folder) => within(folder),
        })
        .or_else(|| {
            rows.iter()
                .enumerate()
                .filter_map(|(at, row)| match row {
                    Row::Folder(folder) if ancestor(folder) => Some((folder.path.len(), at)),
                    _ => None,
                })
                .max()
                .map(|(_, at)| at)
        })
}

/// Where the row that was at the top of the list (`before[top]`) is now:
/// its real path's row, or its nearest displayed ancestor. A page that
/// arrives keeps the list's top on the same file or folder.
pub fn keep_top(before: &[Row], top: usize, after: &[Row]) -> Option<usize> {
    locate(after, before.get(top)?.path())
}

/// The first real row still present starting at `at`, or the last one
/// before it. Unlike `locate`, a surviving parent is not a substitute for
/// a removed row. Both indices let the list keep the same screen offset.
pub fn survivor(before: &[Row], at: usize, after: &[Row]) -> Option<(usize, usize)> {
    let path = before.get(at)?.path();
    if after.get(at).is_some_and(|row| row.path() == path) {
        return Some((at, at));
    }
    let kept: HashMap<&str, usize> = after
        .iter()
        .enumerate()
        .map(|(ix, row)| (row.path(), ix))
        .collect();
    (at..before.len())
        .chain((0..at).rev())
        .find_map(|was| kept.get(before[was].path()).map(|&now| (was, now)))
}

/// The keyboard cursor once the rows change: it stays on its own path while
/// that path, or a displayed ancestor, is shown; otherwise it moves to the
/// next row of `before` that survives, else the previous one, else the
/// first row. `None` only when the tree is empty. Moving never activates.
pub fn follow_cursor(before: &[Row], after: &[Row], cursor: &str) -> Option<String> {
    if after.is_empty() {
        return None;
    }
    if locate(after, cursor).is_some() {
        return Some(cursor.to_owned());
    }
    let next = before
        .iter()
        .position(|row| row.path() == cursor)
        .and_then(|at| survivor(before, at, after))
        .map_or(0, |(_, now)| now);
    Some(after[next].path().to_owned())
}

/// A key in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Home,
    End,
    Left,
    Right,
    Enter,
}

/// What a key does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Move the cursor to this row.
    Cursor(usize),
    /// Open or close the folder kept by this key.
    Fold {
        key: String,
        open: bool,
    },
    /// Read this file.
    Jump(usize),
    Nothing,
}

/// The tree's keys (one tab stop): Up/Down a row without wrapping, Home and
/// End, Right opens a folder or enters it, Left closes it or goes to the
/// parent, Enter toggles a folder or reads a file.
pub fn key(rows: &[Row], cursor: Option<usize>, key: Key) -> Act {
    let last = match rows.len() {
        0 => return Act::Nothing,
        len => len - 1,
    };
    let Some(at) = cursor.filter(|&at| at <= last) else {
        return match key {
            Key::End => Act::Cursor(last),
            Key::Up | Key::Down | Key::Home => Act::Cursor(0),
            _ => Act::Nothing,
        };
    };
    let parent = || {
        let depth = rows[at].depth();
        (depth > 0)
            .then(|| rows[..at].iter().rposition(|row| row.depth() < depth))
            .flatten()
    };
    let fold = |open| match &rows[at] {
        Row::Folder(folder) => Act::Fold {
            key: folder.key.clone(),
            open,
        },
        Row::Leaf(_) => Act::Nothing,
    };
    match (key, &rows[at]) {
        (Key::Up, _) if at == 0 => Act::Nothing,
        (Key::Up, _) => Act::Cursor(at - 1),
        (Key::Down, _) if at == last => Act::Nothing,
        (Key::Down, _) => Act::Cursor(at + 1),
        (Key::Home, _) => Act::Cursor(0),
        (Key::End, _) => Act::Cursor(last),
        (Key::Right, Row::Folder(folder)) if !folder.open => fold(true),
        (Key::Right, Row::Folder(_)) => match rows.get(at + 1) {
            Some(next) if next.depth() > rows[at].depth() => Act::Cursor(at + 1),
            _ => Act::Nothing,
        },
        (Key::Right, Row::Leaf(_)) => Act::Nothing,
        (Key::Left, Row::Folder(folder)) if folder.open => fold(false),
        (Key::Left, _) => parent().map_or(Act::Nothing, Act::Cursor),
        (Key::Enter, Row::Folder(folder)) => fold(!folder.open),
        (Key::Enter, Row::Leaf(leaf)) => Act::Jump(leaf.entry),
    }
}

/// The change-kind letter at the end of a leaf.
pub fn kind_letter(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "A",
        ChangeKind::Modified => "M",
        ChangeKind::Removed => "D",
        ChangeKind::Renamed => "R",
        ChangeKind::Copied => "C",
    }
}

/// The Viewed slot at the start of a leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Unviewed,
    Viewed,
    /// Viewed before, changed since: counts as unviewed.
    Changed,
}

/// What a collapsed folder counts: "8 files", or "2 matches" under a filter;
/// while pages remain, "loaded" says it is not the whole (ruling 1234:
/// never imply completion from a partial page).
pub fn folder_count(files: usize, filtered: bool, partial: bool) -> String {
    let count = match (filtered, files) {
        (false, 1) => "1 file".to_owned(),
        (false, n) => format!("{n} files"),
        (true, 1) => "1 match".to_owned(),
        (true, n) => format!("{n} matches"),
    };
    if partial {
        format!("{count} loaded")
    } else {
        count
    }
}

/// A closed folder's count beside its name: "3 files · 1 viewed" (every
/// listed file below it, and how many are viewed); "loaded" while pages
/// remain. Under a filter it counts its matches, as before, and never a
/// viewed share of files the filter hides.
pub fn folder_closed_count(files: usize, tally: Tally, filtered: bool, partial: bool) -> String {
    if filtered {
        folder_count(files, true, partial)
    } else {
        format!(
            "{} \u{b7} {} viewed",
            folder_count(tally.files, false, partial),
            tally.viewed
        )
    }
}

/// The same when the row's width runs out: the files alone, "3 files"
/// (the full counts stay in the row's spoken name and tooltip). Under a
/// filter, its matches as before.
pub fn folder_closed_count_files(
    files: usize,
    tally: Tally,
    filtered: bool,
    partial: bool,
) -> String {
    if filtered {
        folder_count(files, true, partial)
    } else {
        folder_count(tally.files, false, partial)
    }
}

/// Which of a closed folder's counts its row draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountFit {
    /// "3 files · 1 viewed".
    Long,
    /// "3 files".
    Files,
    /// No count: the name keeps the row.
    None,
}

/// What gives way on a tight row (design): first "· 1 viewed", then the
/// count, and only then the folder's name; "Reading" is never part of it.
/// `long` and `files` are the two counts' widths, `gap` the room between
/// the name and a count.
pub fn fit_folder_count(available: f32, name: f32, long: f32, files: f32, gap: f32) -> CountFit {
    if name + gap + long <= available {
        CountFit::Long
    } else if name + gap + files <= available {
        CountFit::Files
    } else {
        CountFit::None
    }
}

/// A folder's Viewed slot: none, some or all of its listed files viewed
/// (a file changed since it was viewed counts as not viewed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderMark {
    None,
    Some,
    All,
}

impl Tally {
    /// The folder's slot.
    pub fn mark(&self) -> FolderMark {
        if self.all_viewed() {
            FolderMark::All
        } else if self.viewed > 0 {
            FolderMark::Some
        } else {
            FolderMark::None
        }
    }
}

/// The Files filter beside the path field: viewed files leave the tree.
pub const UNVIEWED_ONLY: &str = "Unviewed only";
/// The quiet suffix of a closed folder holding the file being read.
pub const READING: &str = "Reading";

/// What the tree says when nothing is left to show, and the way out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Empty {
    pub text: String,
    pub action: &'static str,
}

/// The empty tree's sentence: every file viewed, nothing matching the
/// path, or nothing unviewed matching it. `None` with nothing filtered.
pub fn empty(query: &str, unviewed_only: bool) -> Option<Empty> {
    let query = query.trim();
    match (query.is_empty(), unviewed_only) {
        (true, false) => None,
        (true, true) => Some(Empty {
            text: "All listed files are viewed.".into(),
            action: "Show viewed files",
        }),
        (false, false) => Some(Empty {
            text: super::files::no_match_text(query),
            action: "Clear search",
        }),
        (false, true) => Some(Empty {
            text: format!("No unviewed files match \u{201c}{query}\u{201d}."),
            action: "Clear filters",
        }),
    }
}

/// The list's count: loaded files the filter keeps, out of those listed,
/// whatever is folded; while pages remain, the files are "loaded".
pub fn header_count(matching: usize, listed: usize, partial: bool) -> String {
    let noun = if listed == 1 { "file" } else { "files" };
    match (matching == listed, partial) {
        (true, false) => format!("{listed} {noun}"),
        (false, false) => format!("{matching} of {listed} {noun}"),
        (true, true) => format!("{listed} {noun} loaded"),
        (false, true) => format!("{matching} of {listed} loaded {noun}"),
    }
}

/// The Viewed slot's words.
pub fn mark_text(mark: Mark) -> &'static str {
    match mark {
        Mark::Unviewed => "Unviewed",
        Mark::Viewed => "Viewed",
        Mark::Changed => "Changed since you viewed it",
    }
}

/// What a leaf says to assistive technology: full path, full change kind,
/// Viewed state, unresolved threads, current, and the former path.
pub fn leaf_name(
    path: &str,
    kind: ChangeKind,
    mark: Mark,
    unresolved: Option<usize>,
    current: bool,
    former: Option<&str>,
) -> String {
    let mut parts = vec![
        path.to_owned(),
        super::files::kind_label(kind).to_owned(),
        mark_text(mark).to_owned(),
    ];
    if let Some(n) = unresolved.filter(|&n| n > 0) {
        parts.push(format!("{n} unresolved"));
    }
    if current {
        parts.push("current file".to_owned());
    }
    if let Some(former) = former {
        let how = if kind == ChangeKind::Copied {
            "copied"
        } else {
            "renamed"
        };
        parts.push(format!("{how} from {former}"));
    }
    parts.join(", ")
}

/// A folder's Viewed tally: every listed file below it, nested included,
/// whatever the Files filter shows, and how many of them are viewed or
/// were viewed and changed since.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub files: usize,
    pub viewed: usize,
    /// Marked viewed once, changed since: not viewed now.
    pub changed: usize,
}

impl Tally {
    /// Every listed file below is viewed.
    pub fn all_viewed(&self) -> bool {
        self.files > 0 && self.viewed == self.files
    }

    fn count(&mut self, path: &str, viewed: &HashSet<String>, changed: &HashSet<String>) {
        self.files += 1;
        if viewed.contains(path) {
            self.viewed += 1;
        } else if changed.contains(path) {
            self.changed += 1;
        }
    }
}

/// Whether `path` lies below the real folder `folder`.
fn below(path: &str, folder: &str) -> bool {
    path.len() > folder.len() && path.starts_with(folder) && path.as_bytes()[folder.len()] == b'/'
}

/// The tally of the real folder `folder` (a row's key or its path: a
/// joined chain holds the same files under either) over the listed paths.
pub fn tally<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    folder: &str,
    viewed: &HashSet<String>,
    changed: &HashSet<String>,
) -> Tally {
    let mut tally = Tally::default();
    for path in paths.into_iter().filter(|path| below(path, folder)) {
        tally.count(path, viewed, changed);
    }
    tally
}

/// Every folder row's tally, beside `rows` (`None` for a file), open and
/// closed alike, in one pass over the listed paths: each path counts
/// toward the folder rows on its way.
pub fn tallies(
    rows: &[Row],
    paths: &[&str],
    viewed: &HashSet<String>,
    changed: &HashSet<String>,
) -> Vec<Option<Tally>> {
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (ix, row) in rows.iter().enumerate() {
        if let Row::Folder(folder) = row {
            at.insert(folder.path.as_str(), ix);
        }
    }
    let mut out: Vec<Option<Tally>> = rows
        .iter()
        .map(|row| matches!(row, Row::Folder(_)).then(Tally::default))
        .collect();
    for path in paths {
        for (slash, _) in path.match_indices('/') {
            if let Some(tally) = at.get(&path[..slash]).and_then(|&ix| out[ix].as_mut()) {
                tally.count(path, viewed, changed);
            }
        }
    }
    out
}

/// What a folder says: full path, folder, open or closed, its count when
/// closed, and whether the file being read is inside.
pub fn folder_name(folder: &Folder, tally: Option<Tally>, filtered: bool, partial: bool) -> String {
    let mut parts = vec![folder.path.clone(), "folder".to_owned()];
    if folder.open {
        parts.push("expanded".to_owned());
    } else {
        parts.push("collapsed".to_owned());
        parts.push(folder_count(folder.files, filtered, partial));
    }
    // The fraction, never the glyph: "1 of 3 viewed".
    if let Some(tally) = tally.filter(|t| t.files > 0) {
        parts.push(format!("{} of {} viewed", tally.viewed, tally.files));
    }
    if folder.reading {
        parts.push("contains current file".to_owned());
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rust-lang/rust#164952's 17 files (hub 1238's fixture).
    const PR_164952: [&str; 17] = [
        "compiler/rustc_codegen_cranelift/src/intrinsics/simd.rs",
        "compiler/rustc_codegen_gcc/src/builder.rs",
        "compiler/rustc_codegen_gcc/src/intrinsic/simd.rs",
        "compiler/rustc_codegen_llvm/src/builder.rs",
        "compiler/rustc_codegen_llvm/src/intrinsic.rs",
        "compiler/rustc_const_eval/src/interpret/intrinsics/simd.rs",
        "compiler/rustc_const_eval/src/interpret/machine.rs",
        "compiler/rustc_hir_analysis/src/check/intrinsic.rs",
        "compiler/rustc_span/src/symbol.rs",
        "library/core/src/intrinsics/simd/mod.rs",
        "src/tools/miri/src/machine.rs",
        "src/tools/miri/tests/pass/float.rs",
        "src/tools/miri/tests/pass/intrinsics/portable-simd.rs",
        "src/tools/miri/tests/utils/float.rs",
        "src/tools/miri/tests/utils/mod.rs",
        "tests/ui/simd/intrinsic/generic-arithmetic-algebraic-pass.rs",
        "tests/ui/simd/intrinsic/generic-arithmetic-pass.rs",
    ];

    fn all(paths: &[&'static str]) -> Vec<Item<'static>> {
        paths
            .iter()
            .map(|path| Item { path, shown: true })
            .collect()
    }

    /// One line per row: indent, then `label/` (open), `label/ +n`
    /// (closed, n files), `> ` for reading, or a leaf's name, `*` current.
    fn outline(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                let pad = "  ".repeat(row.depth());
                match row {
                    Row::Folder(f) if f.open => format!("{pad}{}/", f.label),
                    Row::Folder(f) => format!(
                        "{pad}{}{}/ +{}",
                        if f.reading { "> " } else { "" },
                        f.label,
                        f.files
                    ),
                    Row::Leaf(l) => format!(
                        "{pad}{}{}",
                        l.path.rsplit('/').next().unwrap_or(&l.path),
                        if l.current { " *" } else { "" }
                    ),
                }
            })
            .collect()
    }

    const FOLLOW: [&str; 6] = [
        "docs/a.md",
        "lib/x.ex",
        "src/api/a.rs",
        "src/api/b.rs",
        "src/ui/b.rs",
        "src/ui/deep/c.rs",
    ];

    fn shown_rows(folds: &Folds, current: usize) -> Vec<String> {
        outline(&rows(&all(&FOLLOW), folds, false, Some(current)))
    }

    fn opened(folds: &Folds) -> Vec<&str> {
        let mut v: Vec<&str> = folds.opened_by_reading().collect();
        v.sort_unstable();
        v
    }

    /// The owner's ruling: scrolling into a closed folder opens it, so the
    /// file's own row carries the mark; leaving closes again only what the
    /// reading opened. src/api -> src/ui keeps src open and closes api.
    #[test]
    fn the_reading_opens_the_folders_it_enters_and_closes_them_behind_it() {
        let mut folds = Folds::new(Shape::Compact, Some("docs/a.md"));
        assert!(!folds.follow("docs/a.md"), "already open: nothing to do");
        assert!(folds.follow("src/api/a.rs"));
        assert_eq!(opened(&folds), ["src", "src/api"]);
        assert!(shown_rows(&folds, 2).contains(&"    a.rs *".to_owned()));
        assert!(!folds.follow("src/api/b.rs"), "same folder: nothing moves");
        assert!(folds.follow("src/ui/b.rs"));
        assert_eq!(opened(&folds), ["src", "src/ui"], "src stays, api closes");
        assert!(!folds.is_open("src/api", false));
        assert!(folds.is_open("src", false));
        folds.follow("lib/x.ex");
        assert_eq!(opened(&folds), ["lib"]);
        assert!(!folds.is_open("src", false) && !folds.is_open("src/ui", false));
        assert!(folds.is_open("docs", false), "open before: left alone");
        // In one update, the generation moves once.
        let at = folds.generation();
        folds.follow("src/ui/deep/c.rs");
        assert_eq!(folds.generation(), at + 1);
        assert_eq!(opened(&folds), ["src", "src/ui", "src/ui/deep"]);
    }

    /// A folder opened by hand stays open when the reading leaves it, and
    /// so do the folders the reading opened around it.
    #[test]
    fn hand_opened_folders_stay_open() {
        let mut folds = Folds::new(Shape::Compact, None);
        let rows_now = rows(&all(&FOLLOW), &folds, false, None);
        let lib = rows_now
            .iter()
            .find_map(|r| match r {
                Row::Folder(f) if f.key == "lib" => Some(f.clone()),
                _ => None,
            })
            .unwrap();
        folds.by_hand(&lib, true, false, None);
        folds.follow("lib/x.ex");
        folds.follow("src/api/a.rs");
        assert!(folds.is_open("lib", false), "opened by hand");
        // Inside a folder the reading opened, a branch opened by hand.
        folds.follow("src/ui/b.rs");
        let rows_now = rows(&all(&FOLLOW), &folds, false, None);
        let deep = rows_now
            .iter()
            .find_map(|r| match r {
                Row::Folder(f) if f.path == "src/ui/deep" => Some(f.clone()),
                _ => None,
            })
            .unwrap();
        folds.by_hand(&deep, true, false, None);
        folds.follow("docs/a.md");
        assert!(folds.is_open("src/ui/deep", false));
        assert!(
            folds.is_open("src/ui", false) && folds.is_open("src", false),
            "kept open so the hand-opened branch stays in sight"
        );
        assert!(opened(&folds).contains(&"docs"));
    }

    /// Closed by hand around the file being read: closed it stays, its row
    /// "Reading", while the reading moves inside it; leaving ends that,
    /// and coming back opens it again. Opening it by hand ends it sooner.
    #[test]
    fn a_folder_closed_by_hand_around_the_reading_stays_closed() {
        let mut folds = Folds::new(Shape::Compact, None);
        folds.follow("src/api/a.rs");
        let src = rows(&all(&FOLLOW), &folds, false, Some(2))
            .into_iter()
            .find_map(|r| match r {
                Row::Folder(f) if f.key == "src" => Some(f),
                _ => None,
            })
            .unwrap();
        folds.by_hand(&src, false, false, Some("src/api/a.rs"));
        assert!(!folds.follow("src/api/b.rs"));
        assert!(!folds.follow("src/ui/b.rs"));
        assert_eq!(
            shown_rows(&folds, 4)
                .iter()
                .filter(|r| r.starts_with("> "))
                .collect::<Vec<_>>(),
            ["> src/ +4"]
        );
        folds.follow("lib/x.ex");
        folds.follow("src/ui/b.rs");
        assert!(folds.is_open("src", false), "re-entered: revealed again");
        // Opening by hand sooner.
        let src = rows(&all(&FOLLOW), &folds, false, Some(4))
            .into_iter()
            .find_map(|r| match r {
                Row::Folder(f) if f.key == "src" => Some(f),
                _ => None,
            })
            .unwrap();
        folds.by_hand(&src, false, false, Some("src/ui/b.rs"));
        folds.by_hand(&src, true, false, Some("src/ui/b.rs"));
        folds.by_hand(&src, false, false, None);
        assert!(
            folds.follow("src/ui/deep/c.rs"),
            "no hold: the reading opens it"
        );
    }

    #[test]
    fn viewed_holds_the_reading_and_undo_restores_only_that_branch() {
        let mut folds = Folds::new(Shape::Compact, None);
        folds.follow("src/api/a.rs");
        let before = rows(&all(&FOLLOW), &folds, false, Some(2));
        let Row::Folder(src) = &before[locate(&before, "src").unwrap()] else {
            panic!()
        };
        let undo = folds
            .close_viewed(src, false, Some("src/api/a.rs"), true)
            .unwrap();
        assert!(!folds.follow("src/api/b.rs"));
        assert!(!folds.is_open("src", false));
        folds.set("lib", true, false);
        folds.undo_viewed(undo, Some("src/api/b.rs"));
        assert_eq!(opened(&folds), ["src", "src/api"]);
        assert!(folds.is_open("lib", false));
        folds.follow("lib/x.ex");
        assert!(!folds.is_open("src", false));
    }

    #[test]
    fn manual_disclosure_beats_the_last_tick_and_a_later_undo() {
        let mut folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&["lib/atlas/x.ex"]), &folds, false, Some(0));
        let Row::Folder(chain) = &before[0] else {
            panic!()
        };
        let current = Some("lib/atlas/x.ex");
        folds.close_viewed(chain, false, current, false).unwrap();
        assert!(!folds.is_open("lib", false));
        folds.by_hand(chain, true, false, current);
        assert!(folds.close_viewed(chain, false, current, false).is_none());
        assert!(folds.is_open("lib", false));
        let undo = folds.close_viewed(chain, false, current, true).unwrap();
        folds.by_hand(chain, true, false, current);
        folds.by_hand(chain, false, false, current);
        folds.undo_viewed(undo, current);
        assert!(!folds.is_open("lib", false));
        folds.follow("other/file");
        assert!(folds.follow("lib/atlas/x.ex"));
    }

    #[test]
    fn undo_does_not_reopen_a_folder_in_a_new_search() {
        let mut folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&["src/x.rs"]), &folds, true, None);
        let Row::Folder(src) = &before[0] else {
            panic!()
        };
        let undo = folds.close_viewed(src, true, None, true).unwrap();
        assert!(folds.is_open("src", false));
        assert!(!folds.is_open("src", true));
        folds.end_search();
        folds.by_hand(src, false, true, None);
        folds.undo_viewed(undo, None);
        assert!(!folds.is_open("src", true));
    }

    #[test]
    fn the_fixture_reads_as_a_compact_tree_folders_first() {
        let folds = Folds::new(Shape::Open, None);
        let rows = rows(&all(&PR_164952), &folds, false, None);
        assert_eq!(
            outline(&rows),
            [
                "compiler/",
                "  rustc_codegen_cranelift/src/intrinsics/",
                "    simd.rs",
                "  rustc_codegen_gcc/src/",
                "    intrinsic/",
                "      simd.rs",
                "    builder.rs",
                "  rustc_codegen_llvm/src/",
                "    builder.rs",
                "    intrinsic.rs",
                "  rustc_const_eval/src/interpret/",
                "    intrinsics/",
                "      simd.rs",
                "    machine.rs",
                "  rustc_hir_analysis/src/check/",
                "    intrinsic.rs",
                "  rustc_span/src/",
                "    symbol.rs",
                "library/core/src/intrinsics/simd/",
                "  mod.rs",
                "src/tools/miri/",
                "  src/",
                "    machine.rs",
                "  tests/",
                "    pass/",
                "      intrinsics/",
                "        portable-simd.rs",
                "      float.rs",
                "    utils/",
                "      float.rs",
                "      mod.rs",
                "tests/ui/simd/intrinsic/",
                "  generic-arithmetic-algebraic-pass.rs",
                "  generic-arithmetic-pass.rs",
            ]
        );
        // A compact row is kept by its outer folder, names its inner one.
        let Row::Folder(chain) = &rows[1] else {
            panic!("a folder")
        };
        assert_eq!(chain.key, "compiler/rustc_codegen_cranelift");
        assert_eq!(
            chain.path,
            "compiler/rustc_codegen_cranelift/src/intrinsics"
        );
    }

    #[test]
    fn a_path_filter_keeps_the_matches_and_opens_their_folders() {
        // "/simd.rs": the three simd.rs files, visibly Cranelift, GCC and
        // const-eval; the compaction is the unfiltered one.
        let mut folds = Folds::new(Shape::Open, None);
        folds.set("compiler", false, false);
        let items: Vec<Item> = PR_164952
            .iter()
            .map(|path| Item {
                path,
                shown: path.ends_with("/simd.rs"),
            })
            .collect();
        let rows = rows(&items, &folds, true, None);
        assert_eq!(
            outline(&rows),
            [
                "compiler/",
                "  rustc_codegen_cranelift/src/intrinsics/",
                "    simd.rs",
                "  rustc_codegen_gcc/src/",
                "    intrinsic/",
                "      simd.rs",
                "  rustc_const_eval/src/interpret/",
                "    intrinsics/",
                "      simd.rs",
            ]
        );
        // Clearing the query brings the browsing fold back.
        let browsing = super::rows(&all(&PR_164952), &folds, false, None);
        assert_eq!(outline(&browsing)[0], "compiler/ +9");
    }

    #[test]
    fn a_closed_folder_counts_its_files_and_carries_the_reading_mark() {
        let mut folds = Folds::new(Shape::Open, None);
        // The chain is kept by its outer folder.
        folds.set("src", false, false);
        let reading = PR_164952
            .iter()
            .position(|p| p.ends_with("portable-simd.rs"));
        let rows = rows(&all(&PR_164952), &folds, false, reading);
        assert!(outline(&rows).contains(&"> src/tools/miri/ +5".to_owned()));
        assert_eq!(folder_count(5, false, false), "5 files");
        assert_eq!(folder_count(1, false, false), "1 file");
        assert_eq!(folder_count(2, true, false), "2 matches");
        assert_eq!(folder_count(1, true, false), "1 match");
        // Review 0c5ed7a M3: a partial listing never reads as the whole.
        assert_eq!(folder_count(8, false, true), "8 files loaded");
        assert_eq!(folder_count(2, true, true), "2 matches loaded");
    }

    #[test]
    fn a_large_listing_opens_only_the_way_to_the_entry_file() {
        assert_eq!(Shape::for_visit(Some(17), 17, false), Shape::Open);
        assert_eq!(Shape::for_visit(Some(200), 100, true), Shape::Open);
        assert_eq!(Shape::for_visit(Some(571), 100, true), Shape::Compact);
        assert_eq!(Shape::for_visit(None, 100, true), Shape::Compact);
        assert_eq!(Shape::for_visit(None, 100, false), Shape::Open);
        let entry = "src/tools/miri/tests/utils/mod.rs";
        let folds = Folds::new(Shape::Compact, Some(entry));
        let at = PR_164952.iter().position(|p| *p == entry);
        let rows = rows(&all(&PR_164952), &folds, false, at);
        assert_eq!(
            outline(&rows),
            [
                "compiler/ +9",
                "library/core/src/intrinsics/simd/ +1",
                "src/tools/miri/",
                "  src/ +1",
                "  tests/",
                "    pass/ +2",
                "    utils/",
                "      float.rs",
                "      mod.rs *",
                "tests/ui/simd/intrinsic/ +2",
            ]
        );
    }

    #[test]
    fn a_fold_survives_a_sibling_that_splits_its_chain() {
        let mut folds = Folds::new(Shape::Open, None);
        folds.set("a", false, false);
        let before = rows(&all(&["a/b/c/x.rs"]), &folds, false, None);
        assert_eq!(outline(&before), ["a/b/c/ +1"]);
        let after = rows(&all(&["a/b/c/x.rs", "a/y.rs"]), &folds, false, None);
        assert_eq!(outline(&after), ["a/ +2"]);
        // The cursor on the inner folder finds the row that now shows it.
        assert_eq!(locate(&after, "a/b/c"), Some(0));
        let opened = {
            folds.set("a", true, false);
            rows(&all(&["a/b/c/x.rs", "a/y.rs"]), &folds, false, None)
        };
        assert_eq!(outline(&opened), ["a/", "  b/c/", "    x.rs", "  y.rs"]);
        assert_eq!(locate(&opened, "a/b/c"), Some(1));
        assert_eq!(locate(&opened, "a/b"), Some(1), "inside the chain");
        assert_eq!(locate(&opened, "a/y.rs"), Some(3));
    }

    /// Review 0c5ed7a H1: over 200 files everything starts closed; a chain
    /// row the user opens stays open, files and all, when a later page
    /// splits the chain.
    #[test]
    fn an_opened_chain_stays_open_when_a_page_splits_it() {
        let mut folds = Folds::new(Shape::Compact, None);
        let first = rows(&all(&["x/y/z/f.rs"]), &folds, false, None);
        assert_eq!(outline(&first), ["x/y/z/ +1"]);
        let Row::Folder(chain) = &first[0] else {
            panic!("a folder row")
        };
        folds.open_row(chain, true, false);
        let opened = rows(&all(&["x/y/z/f.rs"]), &folds, false, None);
        assert_eq!(outline(&opened), ["x/y/z/", "  f.rs"]);
        // Page 2 gives `x` a file of its own: the chain splits at `x`.
        let split = rows(&all(&["x/y/z/f.rs", "x/g.rs"]), &folds, false, None);
        assert_eq!(outline(&split), ["x/", "  y/z/", "    f.rs", "  g.rs"]);
        // And at `y`.
        let deeper = rows(
            &all(&["x/y/z/f.rs", "x/g.rs", "x/y/h.rs"]),
            &folds,
            false,
            None,
        );
        assert_eq!(
            outline(&deeper),
            ["x/", "  y/", "    z/", "      f.rs", "    h.rs", "  g.rs"]
        );
        // Closing the row closes its outer folder only, as ruled.
        let Row::Folder(outer) = &deeper[0] else {
            panic!("a folder row")
        };
        folds.open_row(outer, false, false);
        let closed = rows(
            &all(&["x/y/z/f.rs", "x/g.rs", "x/y/h.rs"]),
            &folds,
            false,
            None,
        );
        assert_eq!(outline(&closed), ["x/ +3"]);
    }

    /// Review 0c5ed7a, weak tests: a fold made during a search lasts as
    /// long as the search; the folds from before it come back after.
    #[test]
    fn folds_made_during_a_search_end_with_it() {
        let mut folds = Folds::new(Shape::Open, None);
        folds.set("b", false, false);
        let items = |query: &str| -> Vec<Item<'static>> {
            ["a/x.rs", "a/y.rs", "b/x.rs"]
                .iter()
                .map(|path| Item {
                    path,
                    shown: query.is_empty() || path.ends_with(query),
                })
                .collect()
        };
        // The search opens the way to its matches, `b` included.
        let found = rows(&items("x.rs"), &folds, true, None);
        assert_eq!(outline(&found), ["a/", "  x.rs", "b/", "  x.rs"]);
        // A fold during the search holds for it.
        let Row::Folder(a) = &found[0] else {
            panic!("a folder row")
        };
        folds.open_row(a, false, true);
        let folded = rows(&items("x.rs"), &folds, true, None);
        assert_eq!(outline(&folded), ["a/ +1", "b/", "  x.rs"]);
        // Cleared: `a` is open again, `b` closed as before the search.
        folds.end_search();
        let after = rows(&items(""), &folds, false, None);
        assert_eq!(outline(&after), ["a/", "  x.rs", "  y.rs", "b/ +1"]);
    }

    /// A file the filter hides is found at the nearest row that shows
    /// its way: its folder, or the chain row holding it.
    #[test]
    fn a_hidden_file_is_found_at_its_nearest_shown_folder() {
        let folds = Folds::new(Shape::Open, None);
        let mut folded = Folds::new(Shape::Open, None);
        folded.set("a", false, false);
        let shown = rows(&all(&["a/b/x.rs", "a/y.rs"]), &folded, false, None);
        assert_eq!(outline(&shown), ["a/ +2"]);
        assert_eq!(locate(&shown, "a/b/x.rs"), Some(0));
        let chain = rows(&all(&["a/b/c/x.rs"]), &folds, false, None);
        assert_eq!(outline(&chain), ["a/b/c/", "  x.rs"]);
        assert_eq!(locate(&chain, "a/b/c/x.rs"), Some(1));
        assert_eq!(locate(&chain, "a/b/c/gone.rs"), Some(0));
        assert_eq!(locate(&chain, "z/elsewhere.rs"), None);
    }

    /// `sort_by` may panic on a comparator that is not a total order
    /// (Rust 1.81+): `natural` is antisymmetric and transitive over every
    /// short mix of cases, digits and separators.
    #[test]
    fn natural_order_is_total() {
        let alphabet = ["", "a", "A", "b", "0", "1", "9", "10", "01", ".", "-", "_"];
        let mut names: Vec<String> = Vec::new();
        for x in alphabet {
            for y in alphabet {
                names.push(format!("{x}{y}"));
            }
        }
        names.sort();
        names.dedup();
        for a in &names {
            assert_eq!(natural(a, a), std::cmp::Ordering::Equal, "{a:?}");
            for b in &names {
                let ab = natural(a, b);
                assert_eq!(ab, natural(b, a).reverse(), "{a:?} {b:?}");
                if ab == std::cmp::Ordering::Equal {
                    assert_eq!(a, b, "only the same name is equal");
                }
                for c in &names {
                    if ab.is_le() && natural(b, c).is_le() {
                        assert!(natural(a, c).is_le(), "{a:?} {b:?} {c:?}");
                    }
                }
            }
        }
        let mut sorted = names.clone();
        sorted.sort_by(|a, b| natural(a, b));
    }

    #[test]
    fn names_sort_naturally_and_ignore_case() {
        let mut names = ["f10.rs", "F2.rs", "f1.rs", "a.rs", "B.rs"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a.rs", "B.rs", "f1.rs", "F2.rs", "f10.rs"]);
        assert_eq!(natural("a.rs", "A.rs"), "a.rs".cmp("A.rs"));
    }

    #[test]
    fn keys_move_without_wrapping_and_open_or_close_folders() {
        let folds = Folds::new(Shape::Open, None);
        let rows = rows(&all(&["a/x.rs", "a/y.rs", "z.rs"]), &folds, false, None);
        assert_eq!(outline(&rows), ["a/", "  x.rs", "  y.rs", "z.rs"]);
        assert_eq!(key(&rows, Some(0), Key::Up), Act::Nothing);
        assert_eq!(key(&rows, Some(3), Key::Down), Act::Nothing);
        assert_eq!(key(&rows, Some(1), Key::Down), Act::Cursor(2));
        assert_eq!(key(&rows, None, Key::Down), Act::Cursor(0));
        assert_eq!(key(&rows, Some(2), Key::Home), Act::Cursor(0));
        assert_eq!(key(&rows, Some(0), Key::End), Act::Cursor(3));
        // Right on an open folder enters it; Left on a file goes up.
        assert_eq!(key(&rows, Some(0), Key::Right), Act::Cursor(1));
        assert_eq!(key(&rows, Some(2), Key::Left), Act::Cursor(0));
        let fold = |open| Act::Fold {
            key: "a".into(),
            open,
        };
        assert_eq!(key(&rows, Some(0), Key::Left), fold(false));
        assert_eq!(key(&rows, Some(0), Key::Enter), fold(false));
        assert_eq!(key(&rows, Some(3), Key::Enter), Act::Jump(2));
        assert_eq!(key(&rows, Some(3), Key::Right), Act::Nothing);
        let mut closed = Folds::new(Shape::Open, None);
        closed.set("a", false, false);
        let rows = super::rows(&all(&["a/x.rs", "a/y.rs", "z.rs"]), &closed, false, None);
        assert_eq!(key(&rows, Some(0), Key::Right), fold(true));
        assert_eq!(key(&rows, Some(0), Key::Enter), fold(true));
        assert_eq!(key(&rows, Some(0), Key::Left), Act::Nothing);
    }

    #[test]
    fn each_change_kind_has_its_letter() {
        assert_eq!(kind_letter(ChangeKind::Added), "A");
        assert_eq!(kind_letter(ChangeKind::Modified), "M");
        assert_eq!(kind_letter(ChangeKind::Removed), "D");
        assert_eq!(kind_letter(ChangeKind::Renamed), "R");
        assert_eq!(kind_letter(ChangeKind::Copied), "C");
    }

    #[test]
    fn the_tree_speaks_its_rows_and_its_empty_states() {
        assert_eq!(
            leaf_name(
                "src/b.rs",
                ChangeKind::Renamed,
                Mark::Changed,
                Some(2),
                true,
                Some("src/a.rs")
            ),
            "src/b.rs, Renamed, Changed since you viewed it, 2 unresolved, current file, renamed from src/a.rs"
        );
        assert_eq!(
            leaf_name(
                "x.rs",
                ChangeKind::Added,
                Mark::Viewed,
                Some(0),
                false,
                None
            ),
            "x.rs, Added, Viewed"
        );
        assert_eq!(
            leaf_name(
                "y.rs",
                ChangeKind::Copied,
                Mark::Unviewed,
                None,
                false,
                Some("z.rs")
            ),
            "y.rs, Copied, Unviewed, copied from z.rs"
        );
        let mut folder = Folder {
            key: "src".into(),
            path: "src/tools/miri".into(),
            label: "src/tools/miri".into(),
            depth: 0,
            open: false,
            files: 5,
            reading: true,
        };
        assert_eq!(
            folder_name(&folder, None, false, false),
            "src/tools/miri, folder, collapsed, 5 files, contains current file"
        );
        assert_eq!(
            folder_name(&folder, None, false, true),
            "src/tools/miri, folder, collapsed, 5 files loaded, contains current file"
        );
        let tally = Tally {
            files: 5,
            viewed: 2,
            changed: 1,
        };
        assert_eq!(
            folder_name(&folder, Some(tally), false, false),
            "src/tools/miri, folder, collapsed, 5 files, 2 of 5 viewed, contains current file"
        );
        folder.open = true;
        folder.reading = false;
        assert_eq!(
            folder_name(&folder, None, true, true),
            "src/tools/miri, folder, expanded"
        );
        assert_eq!(
            folder_name(&folder, Some(tally), true, true),
            "src/tools/miri, folder, expanded, 2 of 5 viewed"
        );
        assert_eq!(empty("", false), None);
        assert_eq!(
            empty("", true),
            Some(Empty {
                text: "All listed files are viewed.".into(),
                action: "Show viewed files",
            })
        );
        assert_eq!(
            empty(" simd ", false),
            Some(Empty {
                text: "No loaded files match \u{201c}simd\u{201d}.".into(),
                action: "Clear search",
            })
        );
        assert_eq!(
            empty("simd", true),
            Some(Empty {
                text: "No unviewed files match \u{201c}simd\u{201d}.".into(),
                action: "Clear filters",
            })
        );
        assert_eq!(header_count(3, 17, false), "3 of 17 files");
        assert_eq!(header_count(17, 17, false), "17 files");
        assert_eq!(header_count(17, 17, true), "17 files loaded");
        assert_eq!(header_count(3, 17, true), "3 of 17 loaded files");
        assert_eq!(mark_text(Mark::Unviewed), "Unviewed");
    }

    #[test]
    fn folds_are_bounded() {
        let mut folds = Folds::new(Shape::Open, None);
        for n in 0..=MAX_FOLDS {
            folds.set(&format!("d{n}"), false, false);
        }
        assert!(folds.is_open("d0", false), "the oldest fold went first");
        assert!(!folds.is_open(&format!("d{MAX_FOLDS}"), false));
    }
    fn shown<'a>(paths: &[&'a str], keep: impl Fn(&str) -> bool) -> Vec<Item<'a>> {
        paths
            .iter()
            .map(|path| Item {
                path,
                shown: keep(path),
            })
            .collect()
    }

    /// Hub 1245 #1: a later page that sorts wholly above the top row moves
    /// that row down; the list keeps it on top.
    #[test]
    fn a_page_wholly_above_the_top_keeps_the_top_row() {
        let folds = Folds::new(Shape::Open, None);
        let late: Vec<&str> = PR_164952
            .iter()
            .copied()
            .filter(|p| !p.starts_with("compiler/") && !p.starts_with("library/"))
            .collect();
        let before = rows(&all(&late), &folds, false, None);
        let top = before
            .iter()
            .position(|r| r.path() == "src/tools/miri/tests/pass/float.rs")
            .unwrap();
        let after = rows(&all(&PR_164952), &folds, false, None);
        let now = keep_top(&before, top, &after).unwrap();
        assert!(now > top);
        assert_eq!(after[now].path(), "src/tools/miri/tests/pass/float.rs");
    }

    /// A page that splits a joined chain above the top: the top file stays,
    /// and a top on the chain itself stays on its inner part.
    #[test]
    fn a_page_that_splits_a_chain_above_keeps_the_top() {
        let folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&["lib/a/b/x.rs", "z/y.rs"]), &folds, false, None);
        assert_eq!(outline(&before), ["lib/a/b/", "  x.rs", "z/", "  y.rs"]);
        let after = rows(
            &all(&["lib/a/b/x.rs", "z/y.rs", "lib/c.rs"]),
            &folds,
            false,
            None,
        );
        assert_eq!(
            outline(&after),
            ["lib/", "  a/b/", "    x.rs", "  c.rs", "z/", "  y.rs"]
        );
        assert_eq!(keep_top(&before, 3, &after), Some(5));
        assert_eq!(keep_top(&before, 0, &after), Some(1));
    }

    /// A page into a folded branch above the top changes nothing above it.
    #[test]
    fn a_page_into_a_folded_branch_keeps_the_top() {
        let mut folds = Folds::new(Shape::Open, None);
        folds.set("lib", false, false);
        let before = rows(&all(&["lib/a/b/x.rs", "z/y.rs"]), &folds, false, None);
        assert_eq!(outline(&before), ["lib/a/b/ +1", "z/", "  y.rs"]);
        let after = rows(
            &all(&["lib/a/b/x.rs", "z/y.rs", "lib/c.rs"]),
            &folds,
            false,
            None,
        );
        assert_eq!(outline(&after), ["lib/ +2", "z/", "  y.rs"]);
        assert_eq!(keep_top(&before, 2, &after), Some(2));
        assert_eq!(keep_top(&before, 0, &after), Some(0));
        assert_eq!(keep_top(&before, 9, &after), None);
    }

    /// Hub 1245 #2 under a text query: the cursor's file and every folder
    /// above it leave; it moves to the next row that stays, else the
    /// previous one.
    #[test]
    fn a_cursor_that_leaves_a_query_moves_on_never_activating() {
        let paths = ["a/x.rs", "b/y.rs", "c/z.rs"];
        let folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&paths), &folds, true, None);
        let after = rows(&shown(&paths, |p| p != "b/y.rs"), &folds, true, None);
        assert_eq!(
            follow_cursor(&before, &after, "b/y.rs").as_deref(),
            Some("c")
        );
        let after = rows(&shown(&paths, |p| p == "a/x.rs"), &folds, true, None);
        assert_eq!(
            follow_cursor(&before, &after, "c/z.rs").as_deref(),
            Some("a/x.rs")
        );
        // A surviving cursor keeps its own path.
        assert_eq!(
            follow_cursor(&before, &after, "a/x.rs").as_deref(),
            Some("a/x.rs")
        );
        let none = rows(&shown(&paths, |_| false), &folds, true, None);
        assert_eq!(follow_cursor(&before, &none, "a/x.rs"), None);
    }

    #[test]
    fn a_mark_keeps_a_surviving_row_not_its_open_ancestor() {
        let paths = ["a/x.rs", "a/y.rs", "a/z.rs"];
        let folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&paths), &folds, false, None);
        let after = rows(&shown(&paths, |p| p != "a/y.rs"), &folds, false, None);
        assert_eq!(survivor(&before, 2, &after), Some((3, 2)));
        let after = rows(&shown(&paths, |p| p == "a/x.rs"), &folds, false, None);
        assert_eq!(survivor(&before, 3, &after), Some((1, 1)));
        assert_eq!(survivor(&before, 3, &[]), None);
    }

    /// Unviewed only, marking the cursor's own file viewed: with a sibling
    /// left, the folder shows and the cursor stays on it (its path kept);
    /// alone in its folder, the cursor moves to the next row.
    #[test]
    fn a_cursor_whose_file_is_marked_viewed_under_unviewed_only() {
        let paths = ["a/x.rs", "a/y.rs", "b/z.rs", "c/w.rs"];
        let folds = Folds::new(Shape::Open, None);
        let before = rows(&all(&paths), &folds, false, None);
        let after = rows(&shown(&paths, |p| p != "a/x.rs"), &folds, false, None);
        let kept = follow_cursor(&before, &after, "a/x.rs").unwrap();
        assert_eq!(kept, "a/x.rs");
        assert_eq!(after[locate(&after, &kept).unwrap()].path(), "a");
        let after = rows(&shown(&paths, |p| p != "b/z.rs"), &folds, false, None);
        assert_eq!(
            follow_cursor(&before, &after, "b/z.rs").as_deref(),
            Some("c")
        );
    }

    /// Both at once: a query and Unviewed only remove the cursor's branch
    /// and the next one; it moves to the previous survivor.
    #[test]
    fn a_cursor_under_a_query_and_unviewed_only() {
        let paths = ["a/x.rs", "b/y.rs", "c/z.rs"];
        let folds = Folds::new(Shape::Open, None);
        let before = rows(&shown(&paths, |p| p.ends_with(".rs")), &folds, true, None);
        // The query drops c, Unviewed only drops b (the cursor's, viewed).
        let after = rows(&shown(&paths, |p| p == "a/x.rs"), &folds, true, None);
        assert_eq!(
            follow_cursor(&before, &after, "b/y.rs").as_deref(),
            Some("a/x.rs")
        );
    }

    /// Hub 1245 #4: every fold change is counted, so a cached projection
    /// sees it.
    #[test]
    fn folds_count_their_changes() {
        let mut folds = Folds::new(Shape::Compact, Some("a/b/c.rs"));
        let start = folds.generation();
        folds.set("a", false, false);
        assert_eq!(folds.generation(), start + 1);
        folds.set("a", true, true);
        assert_eq!(folds.generation(), start + 2);
        folds.end_search();
        assert_eq!(folds.generation(), start + 3);
    }

    /// A folder's tally counts every listed file below it, nested
    /// included, open or closed, whatever the filter shows; a joined chain
    /// holds the same files under its outer and inner folder.
    #[test]
    fn a_closed_folder_counts_its_viewed_files() {
        let tally = Tally {
            files: 3,
            viewed: 1,
            changed: 1,
        };
        assert_eq!(
            folder_closed_count(3, tally, false, false),
            "3 files \u{b7} 1 viewed"
        );
        assert_eq!(
            folder_closed_count(3, tally, false, true),
            "3 files loaded \u{b7} 1 viewed"
        );
        // Under a filter: its matches, as before.
        assert_eq!(folder_closed_count(2, tally, true, false), "2 matches");
        assert_eq!(
            folder_closed_count_files(3, tally, false, true),
            "3 files loaded"
        );
        assert_eq!(folder_closed_count_files(3, tally, false, false), "3 files");
        assert_eq!(
            folder_closed_count_files(2, tally, true, false),
            "2 matches"
        );
        // Design: "· 1 viewed" goes first, then the count; the name last.
        assert_eq!(fit_folder_count(200., 60., 90., 40., 4.), CountFit::Long);
        assert_eq!(fit_folder_count(140., 60., 90., 40., 4.), CountFit::Files);
        assert_eq!(fit_folder_count(90., 60., 90., 40., 4.), CountFit::None);
        // One glyph family: none, some, all; changed is not viewed.
        assert_eq!(tally.mark(), FolderMark::Some);
        assert_eq!(
            Tally {
                files: 3,
                viewed: 0,
                changed: 3
            }
            .mark(),
            FolderMark::None
        );
        assert_eq!(
            Tally {
                files: 3,
                viewed: 3,
                changed: 0
            }
            .mark(),
            FolderMark::All
        );
        assert_eq!(Tally::default().mark(), FolderMark::None);
    }

    #[test]
    fn a_folder_tallies_every_listed_file_below_it() {
        let paths = [
            "lib/atlas/board/a.ex",
            "lib/atlas/board/b.ex",
            "lib/atlas/turns/c.ex",
            "src/x.rs",
            "src/deep/y.rs",
            "src2/z.rs",
            "top.md",
        ];
        let viewed: HashSet<String> = ["lib/atlas/board/a.ex", "src/deep/y.rs"]
            .map(String::from)
            .into();
        let changed: HashSet<String> = ["lib/atlas/turns/c.ex".to_owned()].into();
        let t = |folder| tally(paths, folder, &viewed, &changed);
        assert_eq!(t("lib"), t("lib/atlas"), "a joined chain, either end");
        assert_eq!(
            t("lib/atlas"),
            Tally {
                files: 3,
                viewed: 1,
                changed: 1
            }
        );
        assert_eq!(t("src").files, 2, "src2 is not below src");
        assert_eq!(
            t("src/deep"),
            Tally {
                files: 1,
                viewed: 1,
                changed: 0
            }
        );
        assert!(t("src/deep").all_viewed() && !t("src").all_viewed());
        assert!(
            !t("nowhere").all_viewed(),
            "an empty folder is not all viewed"
        );
        // The rows' tallies: the same numbers, folder rows only, whether
        // the folder is open or closed and whatever the filter keeps.
        let only: Vec<Item> = paths
            .iter()
            .map(|path| Item {
                path,
                shown: path.starts_with("src/x") || path.ends_with("c.ex"),
            })
            .collect();
        let mut folds = Folds::new(Shape::Open, None);
        folds.set("src", false, false);
        let rows = rows(&only, &folds, false, None);
        let got = tallies(&rows, &paths, &viewed, &changed);
        assert_eq!(got.len(), rows.len());
        for (row, tally) in rows.iter().zip(&got) {
            match row {
                Row::Folder(folder) => {
                    assert_eq!(*tally, Some(t(&folder.path)), "{}", folder.path);
                    assert_eq!(*tally, Some(t(&folder.key)), "{}", folder.key);
                }
                Row::Leaf(_) => assert_eq!(*tally, None),
            }
        }
        let labels: Vec<String> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Folder(f) => Some(format!("{}:{}", f.label, f.open)),
                Row::Leaf(_) => None,
            })
            .collect();
        assert_eq!(labels, ["lib/atlas:true", "turns:true", "src:false"]);
    }
}
