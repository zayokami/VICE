use std::{
    cell::OnceCell,
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::SystemTime,
};
use vice_core::{Entry, EntryKind};

pub enum Directory {
    Loading,
    Ready(Vec<Entry>),
    Failed(String),
}

#[derive(Default)]
pub enum Checksum {
    #[default]
    Idle,
    Calculating(Arc<()>),
    Ready(String),
    Failed(String),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum TreeRowKind {
    Folder,
    Loading,
    Retry,
}

pub struct TreeRow {
    pub path: PathBuf,
    pub depth: usize,
    pub kind: TreeRowKind,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub enum SortColumn {
    #[default]
    Name,
    Type,
    Size,
    Modified,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

struct EntrySortKey {
    index: usize,
    kind: EntryKind,
    name: String,
    extension: String,
    bytes: Option<u64>,
    modified: Option<SystemTime>,
}

#[derive(Default)]
pub struct Browser {
    pub current: PathBuf,
    /// The lead row: the one whose Properties and previews are shown.
    pub selected: Option<PathBuf>,
    /// Every selected row, including the lead. Always empty or contains `selected`.
    selection_paths: Vec<PathBuf>,
    /// Where a Shift range starts.
    selection_anchor: Option<PathBuf>,
    pub checksum: Checksum,
    selected_index: Option<usize>,
    filter: String,
    pub sort_column: SortColumn,
    pub sort_direction: SortDirection,
    // Raw row indices in the current sort and filter order.
    visible_indices: Vec<usize>,
    pub folders: BTreeMap<PathBuf, Directory>,
    pub expanded: BTreeSet<PathBuf>,
    tree_rows: OnceCell<Rc<[TreeRow]>>,
}

impl Browser {
    pub fn tree_rows(&self) -> Rc<[TreeRow]> {
        self.tree_rows
            .get_or_init(|| {
                let mut rows = Vec::new();
                self.append_tree_rows(Path::new(""), 0, &mut rows);
                rows.into()
            })
            .clone()
    }

    fn append_tree_rows(&self, path: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
        rows.push(TreeRow {
            path: path.to_owned(),
            depth,
            kind: TreeRowKind::Folder,
        });
        if !self.expanded.contains(path) {
            return;
        }
        let kind = match self.folders.get(path) {
            Some(Directory::Ready(entries)) => {
                for entry in entries
                    .iter()
                    .filter(|entry| entry.kind == EntryKind::Directory)
                {
                    self.append_tree_rows(&entry.relative, depth + 1, rows);
                }
                return;
            }
            Some(Directory::Failed(_)) => TreeRowKind::Retry,
            Some(Directory::Loading) => TreeRowKind::Loading,
            None => return,
        };
        rows.push(TreeRow {
            path: path.to_owned(),
            depth: depth + 1,
            kind,
        });
    }

    pub fn set_directory(&mut self, path: PathBuf, directory: Directory) -> Option<usize> {
        if self.expanded.contains(&path) {
            self.tree_rows.take();
        }
        let is_current = path == self.current;
        self.folders.insert(path, directory);
        if is_current {
            self.rebuild_visible_indices();
            self.restore_selection()
        } else {
            None
        }
    }

    pub fn clear_directories(&mut self) {
        self.checksum = Checksum::Idle;
        self.folders.clear();
        self.visible_indices.clear();
        self.selected_index = None;
        self.selection_paths = self.selected.iter().cloned().collect();
        self.selection_anchor = self.selected.clone();
        self.tree_rows.take();
    }

    pub fn set_expanded(&mut self, path: &Path, expanded: bool) {
        let changed = if expanded {
            self.expanded.insert(path.to_owned())
        } else {
            self.expanded.remove(path)
        };
        if changed {
            self.tree_rows.take();
        }
    }

    pub fn rows(&self) -> &[Entry] {
        match self.folders.get(&self.current) {
            Some(Directory::Ready(rows)) => rows,
            _ => &[],
        }
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, query: &str) -> Option<usize> {
        if self.filter() != query {
            query.clone_into(&mut self.filter);
            self.rebuild_visible_indices();
        }
        self.restore_selection()
    }

    pub fn sort_by(&mut self, column: SortColumn) -> Option<usize> {
        if self.sort_column == column {
            self.sort_direction = match self.sort_direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            };
        } else {
            self.sort_column = column;
            self.sort_direction = SortDirection::Ascending;
        }
        self.rebuild_visible_indices();
        self.restore_selection()
    }

    fn rebuild_visible_indices(&mut self) {
        let query = self.filter.to_lowercase();
        let Some(Directory::Ready(rows)) = self.folders.get(&self.current) else {
            self.visible_indices.clear();
            if self
                .selected
                .as_deref()
                .is_some_and(|path| !matches_filter(path, &query))
            {
                self.set_selection(None, None);
            }
            return;
        };
        let sort_column = self.sort_column;
        let sort_direction = self.sort_direction;
        let mut keys: Vec<EntrySortKey> = rows
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches_filter(&entry.relative, &query))
            .map(|(index, entry)| EntrySortKey {
                index,
                kind: entry.kind,
                name: entry
                    .relative
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
                extension: entry
                    .relative
                    .extension()
                    .map(|extension| extension.to_string_lossy().to_lowercase())
                    .unwrap_or_else(|| "file".into()),
                bytes: entry.bytes,
                modified: entry.modified,
            })
            .collect();
        keys.sort_by(|left, right| {
            let kind = left.kind.cmp(&right.kind);
            if kind != Ordering::Equal {
                return kind;
            }

            let value = match sort_column {
                SortColumn::Name => left.name.cmp(&right.name),
                SortColumn::Type => left.extension.cmp(&right.extension),
                SortColumn::Size => compare_optional(left.bytes, right.bytes, sort_direction),
                SortColumn::Modified => {
                    compare_optional(left.modified, right.modified, sort_direction)
                }
            };
            let value = if matches!(sort_column, SortColumn::Size | SortColumn::Modified) {
                value
            } else if sort_direction == SortDirection::Descending {
                value.reverse()
            } else {
                value
            };
            value
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.index.cmp(&right.index))
        });
        self.visible_indices = keys.into_iter().map(|key| key.index).collect();
    }

    pub fn visible_len(&self) -> usize {
        self.visible_indices.len()
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    pub fn visible_row(&self, index: usize) -> Option<&Entry> {
        let raw_index = *self.visible_indices.get(index)?;
        self.rows().get(raw_index)
    }

    fn cached_index(&self) -> Option<usize> {
        self.selection()?;
        self.selected_index
    }

    pub fn selection(&self) -> Option<&Entry> {
        self.visible_row(self.selected_index?)
            .filter(|entry| self.selected.as_ref() == Some(&entry.relative))
    }

    pub fn select(&mut self, index: usize, path: PathBuf) {
        if self
            .visible_row(index)
            .is_some_and(|entry| entry.relative == path)
        {
            self.set_selection(Some(path), Some(index));
        }
    }

    fn set_selection(&mut self, path: Option<PathBuf>, index: Option<usize>) {
        self.selection_paths = path.iter().cloned().collect();
        self.selection_anchor = path.clone();
        self.set_lead(path, index);
    }

    /// Changes the lead row without collapsing the rest of the selection.
    fn set_lead(&mut self, path: Option<PathBuf>, index: Option<usize>) {
        if self.selected != path {
            self.checksum = Checksum::Idle;
        }
        self.selected = path;
        self.selected_index = index;
    }

    /// Selected rows in click order; empty when nothing is selected.
    pub fn selected_paths(&self) -> &[PathBuf] {
        &self.selection_paths
    }

    pub fn selected_count(&self) -> usize {
        self.selection_paths.len()
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selection_paths.iter().any(|item| item == path)
    }

    fn visible_index_of(&self, path: &Path) -> Option<usize> {
        (0..self.visible_len()).find(|&index| {
            self.visible_row(index)
                .is_some_and(|entry| entry.relative == path)
        })
    }

    /// Ctrl+click: adds or removes one row. The clicked row becomes the lead.
    pub fn toggle_selected(&mut self, index: usize, path: PathBuf) {
        if !self
            .visible_row(index)
            .is_some_and(|entry| entry.relative == path)
        {
            return;
        }
        if let Some(position) = self.selection_paths.iter().position(|item| item == &path) {
            if self.selection_paths.len() == 1 {
                return;
            }
            self.selection_paths.remove(position);
            if self.selected.as_ref() == Some(&path) {
                let lead = self.selection_paths.last().cloned();
                let lead_index = lead.as_deref().and_then(|lead| self.visible_index_of(lead));
                self.set_lead(lead, lead_index);
            }
        } else {
            self.selection_paths.push(path.clone());
            self.set_lead(Some(path.clone()), Some(index));
        }
        self.selection_anchor = Some(path);
    }

    /// Shift+click or Shift+Up/Down: selects the visible range from the anchor.
    pub fn extend_selected(&mut self, index: usize) {
        let Some(path) = self.visible_row(index).map(|entry| entry.relative.clone()) else {
            return;
        };
        let anchor = self
            .selection_anchor
            .clone()
            .or_else(|| self.selected.clone());
        let Some(anchor_index) = anchor
            .as_deref()
            .and_then(|anchor| self.visible_index_of(anchor))
        else {
            self.set_selection(Some(path), Some(index));
            return;
        };
        let (start, end) = if anchor_index <= index {
            (anchor_index, index)
        } else {
            (index, anchor_index)
        };
        self.selection_paths = (start..=end)
            .filter_map(|row| self.visible_row(row).map(|entry| entry.relative.clone()))
            .collect();
        self.set_lead(Some(path), Some(index));
    }

    /// Ctrl+A in the asset list: every visible row, keeping the lead if it stays visible.
    pub fn select_all_visible(&mut self) {
        let paths: Vec<PathBuf> = (0..self.visible_len())
            .filter_map(|index| self.visible_row(index).map(|entry| entry.relative.clone()))
            .collect();
        let Some(first) = paths.first().cloned() else {
            return;
        };
        if !self
            .selected
            .as_ref()
            .is_some_and(|selected| paths.contains(selected))
        {
            self.set_lead(Some(first), Some(0));
        }
        self.selection_paths = paths;
        self.selection_anchor = self.selected.clone();
    }

    fn restore_selection(&mut self) -> Option<usize> {
        if let Some(index) = self.cached_index() {
            self.prune_selection();
            return Some(index);
        }
        self.selected_index = None;
        let path = self.selected.as_ref()?;
        let Some(Directory::Ready(rows)) = self.folders.get(&self.current) else {
            return None;
        };
        self.selected_index = self
            .visible_indices
            .iter()
            .position(|&index| &rows[index].relative == path);
        if self.selected_index.is_none() {
            // The lead fell out of the filtered view. Keep the other selected
            // rows that are still visible and promote one of them to lead.
            let visible: Vec<PathBuf> = (0..self.visible_len())
                .filter_map(|index| self.visible_row(index).map(|entry| entry.relative.clone()))
                .collect();
            self.selection_paths.retain(|path| visible.contains(path));
            let lead = self.selection_paths.first().cloned();
            self.selected = lead.clone();
            self.selected_index = lead.as_ref().and_then(|lead| {
                self.visible_indices
                    .iter()
                    .position(|&index| rows.get(index).is_some_and(|entry| &entry.relative == lead))
            });
            self.selection_anchor = self.selected.clone();
        } else {
            self.prune_selection();
        }
        self.selected_index
    }

    /// Drops rows hidden by a filter or folder change from the multi-selection.
    fn prune_selection(&mut self) {
        let visible: Vec<PathBuf> = (0..self.visible_len())
            .filter_map(|index| self.visible_row(index).map(|entry| entry.relative.clone()))
            .collect();
        self.selection_paths.retain(|path| visible.contains(path));
        if let Some(selected) = self.selected.clone()
            && !self.selection_paths.contains(&selected)
        {
            self.selection_paths.push(selected);
        }
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|anchor| !visible.contains(anchor))
        {
            self.selection_anchor = self.selected.clone();
        }
    }

    /// Selects `path` in the current folder, or keeps it pending until the folder loads.
    pub fn select_path(&mut self, path: PathBuf) -> Option<usize> {
        self.set_selection(Some(path), None);
        self.restore_selection()
    }

    pub fn navigate(&mut self, path: PathBuf) -> Option<usize> {
        if self.current == path {
            return self.cached_index();
        }
        let child = self
            .current
            .strip_prefix(&path)
            .ok()
            .and_then(|suffix| suffix.components().next())
            .map(|component| path.join(component));
        self.set_selection(child, None);
        for ancestor in path.ancestors() {
            self.set_expanded(ancestor, true);
        }
        self.current = path;
        self.filter.clear();
        self.rebuild_visible_indices();
        self.restore_selection()
    }

    pub fn step(&mut self, down: bool) -> Option<usize> {
        let last = self.visible_len().checked_sub(1)?;
        let next = match (self.cached_index(), down) {
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        let path = self.visible_row(next)?.relative.clone();
        self.set_selection(Some(path), Some(next));
        Some(next)
    }
}

fn matches_filter(path: &Path, query: &str) -> bool {
    query.is_empty()
        || path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().to_lowercase().contains(query))
}

fn compare_optional<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => {
            let ordering = left.cmp(&right);
            if direction == SortDirection::Descending {
                ordering.reverse()
            } else {
                ordering
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;
    use vice_core::EntryKind;

    fn entry(path: &str, kind: EntryKind) -> Entry {
        Entry {
            relative: path.into(),
            kind,
            bytes: None,
            modified: None,
            metadata_error: None,
        }
    }

    fn file(path: &str, bytes: Option<u64>, modified: Option<u64>) -> Entry {
        Entry {
            relative: path.into(),
            kind: EntryKind::File,
            bytes,
            modified: modified.map(|seconds| UNIX_EPOCH + std::time::Duration::from_secs(seconds)),
            metadata_error: None,
        }
    }

    fn visible_names(browser: &Browser) -> Vec<String> {
        (0..browser.visible_len())
            .map(|index| {
                browser
                    .visible_row(index)
                    .unwrap()
                    .relative
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn filter_matches_unicode_basenames_and_leaves_tree_and_raw_rows_intact() {
        let mut browser = Browser::default();
        let folder = Path::new("über");
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![entry("über", EntryKind::Directory)]),
        );
        browser.navigate(folder.into());
        browser.set_directory(
            folder.into(),
            Directory::Ready(vec![
                entry("über/other", EntryKind::Directory),
                entry("über/GrÜBER", EntryKind::Directory),
                entry("über/notes.txt", EntryKind::File),
                entry("über/überblick.txt", EntryKind::File),
            ]),
        );
        let tree = browser.tree_rows();
        assert_eq!(tree.len(), 4);

        assert_eq!(browser.set_filter("ÜbE"), None);
        assert_eq!(browser.filter(), "ÜbE");
        assert_eq!(browser.rows().len(), 4);
        assert_eq!(browser.visible_len(), 2);
        assert!(std::ptr::eq(
            browser.visible_row(0).unwrap(),
            &browser.rows()[1]
        ));
        assert!(std::ptr::eq(
            browser.visible_row(1).unwrap(),
            &browser.rows()[3]
        ));
        assert!(browser.visible_row(2).is_none());
        assert!(Rc::ptr_eq(&tree, &browser.tree_rows()));
    }

    #[test]
    fn selection_uses_visible_indices_and_typing_never_picks_a_replacement() {
        let mut browser = Browser::default();
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![
                entry("intro.txt", EntryKind::File),
                entry("day.png", EntryKind::File),
                entry("notes.txt", EntryKind::File),
                entry("night.png", EntryKind::File),
            ]),
        );
        browser.select(2, "night.png".into());
        assert_eq!(browser.set_filter(".PNG"), Some(1));
        assert_eq!(browser.navigate(PathBuf::new()), Some(1));
        assert_eq!(browser.filter(), ".PNG");
        browser.select(0, "intro.txt".into());
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("night.png")
        );
        assert_eq!(browser.step(false), Some(0));
        assert_eq!(browser.selection().unwrap().relative, Path::new("day.png"));
        browser.select(1, "night.png".into());
        assert_eq!(browser.set_filter(""), Some(2));

        assert_eq!(browser.set_filter("txt"), None);
        assert!(browser.selected.is_none());
        assert!(browser.selection().is_none());
        assert_eq!(browser.set_filter(".png"), None);
        assert_eq!(browser.step(true), Some(0));
        assert_eq!(browser.step(true), Some(1));
        assert_eq!(browser.step(true), Some(1));
        assert_eq!(browser.set_filter("missing"), None);
        assert_eq!(browser.visible_len(), 0);
        assert_eq!(browser.step(false), None);
        assert_eq!(browser.set_filter("txt"), None);
        assert_eq!(browser.step(false), Some(1));
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("notes.txt")
        );
    }

    #[test]
    fn multi_selection_toggles_extends_and_prunes_with_the_filter() {
        let mut browser = Browser::default();
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![
                entry("a.txt", EntryKind::File),
                entry("b.txt", EntryKind::File),
                entry("c.txt", EntryKind::File),
                entry("d.txt", EntryKind::File),
            ]),
        );
        browser.select(0, "a.txt".into());
        assert_eq!(browser.selected_paths(), [PathBuf::from("a.txt")]);
        browser.toggle_selected(2, "c.txt".into());
        assert_eq!(
            browser.selected_paths(),
            [PathBuf::from("a.txt"), PathBuf::from("c.txt")]
        );
        assert_eq!(browser.selected.as_deref(), Some(Path::new("c.txt")));
        browser.extend_selected(3);
        assert_eq!(
            browser.selected_paths(),
            [PathBuf::from("c.txt"), PathBuf::from("d.txt")]
        );
        assert_eq!(browser.selected_count(), 2);
        browser.extend_selected(1);
        assert_eq!(
            browser.selected_paths(),
            [PathBuf::from("b.txt"), PathBuf::from("c.txt")]
        );
        browser.toggle_selected(1, "b.txt".into());
        assert_eq!(browser.selected.as_deref(), Some(Path::new("c.txt")));
        assert_eq!(browser.selected_paths(), [PathBuf::from("c.txt")]);
        browser.select_all_visible();
        assert_eq!(browser.selected_count(), 4);
        browser.set_filter("c");
        assert_eq!(browser.selected_paths(), [PathBuf::from("c.txt")]);
    }

    #[test]
    fn sorts_asset_properties_with_missing_values_last_and_preserves_selection() {
        let mut browser = Browser::default();
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![
                file("c.txt", Some(10), Some(20)),
                entry("folder", EntryKind::Directory),
                file("unknown.bin", None, None),
                file("b.dds", Some(1), Some(10)),
                file("a.dds", Some(5), Some(30)),
                file("README", Some(2), Some(15)),
            ]),
        );
        assert_eq!(
            visible_names(&browser),
            ["folder", "a.dds", "b.dds", "c.txt", "README", "unknown.bin"]
        );

        browser.select(1, "a.dds".into());
        assert_eq!(browser.sort_by(SortColumn::Type), Some(2));
        assert_eq!(
            visible_names(&browser),
            ["folder", "unknown.bin", "a.dds", "b.dds", "README", "c.txt"]
        );
        assert_eq!(browser.selection().unwrap().relative, Path::new("a.dds"));

        assert_eq!(browser.sort_by(SortColumn::Size), Some(3));
        assert_eq!(
            visible_names(&browser),
            ["folder", "b.dds", "README", "a.dds", "c.txt", "unknown.bin"]
        );
        assert_eq!(browser.selection().unwrap().relative, Path::new("a.dds"));

        assert_eq!(browser.sort_by(SortColumn::Size), Some(2));
        assert_eq!(
            visible_names(&browser),
            ["folder", "c.txt", "a.dds", "README", "b.dds", "unknown.bin"]
        );
        assert_eq!(browser.selection().unwrap().relative, Path::new("a.dds"));

        assert_eq!(browser.sort_by(SortColumn::Modified), Some(4));
        assert_eq!(
            visible_names(&browser),
            ["folder", "b.dds", "README", "c.txt", "a.dds", "unknown.bin"]
        );
        assert_eq!(browser.selection().unwrap().relative, Path::new("a.dds"));
    }

    #[test]
    fn sorting_is_applied_inside_the_filtered_listing() {
        let mut browser = Browser::default();
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![
                file("scene-3.dds", Some(3), None),
                file("scene-1.dds", Some(1), None),
                file("other.dds", Some(0), None),
                file("scene-2.dds", Some(2), None),
            ]),
        );
        browser.set_filter("SCENE");
        browser.select(1, "scene-2.dds".into());

        assert_eq!(browser.sort_by(SortColumn::Size), Some(1));
        assert_eq!(
            visible_names(&browser),
            ["scene-1.dds", "scene-2.dds", "scene-3.dds"]
        );
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("scene-2.dds")
        );
        assert_eq!(browser.sort_by(SortColumn::Size), Some(1));
        assert_eq!(
            visible_names(&browser),
            ["scene-3.dds", "scene-2.dds", "scene-1.dds"]
        );
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("scene-2.dds")
        );
    }

    #[test]
    fn refresh_restores_the_visible_index_and_changing_folder_resets_the_query() {
        let mut browser = Browser::default();
        let folder = Path::new("assets");
        browser.navigate(folder.into());
        browser.set_directory(
            folder.into(),
            Directory::Ready(vec![entry("assets/scene.txt", EntryKind::File)]),
        );
        browser.set_filter(".txt");
        browser.step(true);
        browser.clear_directories();
        browser.set_directory(folder.into(), Directory::Loading);
        assert_eq!(browser.visible_len(), 0);
        assert!(browser.visible_row(0).is_none());
        assert!(browser.selection().is_none());
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![entry("assets", EntryKind::Directory)]),
        );
        assert_eq!(browser.restore_selection(), None);
        browser.set_directory(
            folder.into(),
            Directory::Ready(vec![
                entry("assets/audio", EntryKind::Directory),
                entry("assets/intro.txt", EntryKind::File),
                entry("assets/scene.txt", EntryKind::File),
            ]),
        );
        assert_eq!(browser.filter(), ".txt");
        assert_eq!(browser.visible_len(), 2);
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("assets/scene.txt")
        );
        assert_eq!(browser.restore_selection(), Some(1));

        browser.set_directory(folder.into(), Directory::Loading);
        assert_eq!(browser.set_filter("audio"), None);
        assert!(browser.selected.is_none());
        assert_eq!(browser.navigate(PathBuf::new()), Some(0));
        assert!(browser.filter().is_empty());
        assert_eq!(browser.selection().unwrap().relative, folder);
    }

    #[test]
    fn moving_the_asset_selection_reuses_the_large_tree() {
        let mut browser = Browser::default();
        let folders = (0..10_000)
            .map(|index| entry(&format!("dir-{index:05}"), EntryKind::Directory))
            .collect();
        browser.set_directory(PathBuf::new(), Directory::Ready(folders));
        browser.set_expanded(Path::new(""), true);
        let tree = browser.tree_rows();
        assert_eq!(tree.len(), 10_001);
        assert_eq!(tree[10_000].path, Path::new("dir-09999"));

        assert_eq!(browser.step(true), Some(0));
        assert_eq!(browser.step(true), Some(1));
        assert_eq!(browser.step(false), Some(0));
        assert!(Rc::ptr_eq(&tree, &browser.tree_rows()));
    }

    #[test]
    fn tree_tracks_load_retry_collapse_navigation_and_refresh() {
        let mut browser = Browser::default();
        let root = Path::new("");
        let models = Path::new("models");
        browser.set_directory(
            root.into(),
            Directory::Ready(vec![
                entry("models", EntryKind::Directory),
                entry("textures", EntryKind::Directory),
                entry("scene.txt", EntryKind::File),
            ]),
        );
        browser.navigate(models.into());
        browser.set_directory(models.into(), Directory::Loading);
        let tree = browser.tree_rows();
        use TreeRowKind::{Folder, Loading, Retry};
        assert_eq!(
            tree.iter()
                .map(|row| (row.path.as_path(), row.depth, row.kind))
                .collect::<Vec<_>>(),
            [
                (root, 0, Folder),
                (models, 1, Folder),
                (models, 2, Loading),
                (Path::new("textures"), 1, Folder)
            ]
        );
        browser.set_directory(models.into(), Directory::Failed("access denied".into()));
        assert_eq!(browser.tree_rows()[2].kind, Retry);
        browser.set_directory(models.into(), Directory::Loading);
        assert_eq!(browser.tree_rows()[2].kind, Loading);

        browser.set_expanded(models, false);
        let collapsed = browser.tree_rows();
        assert_eq!(collapsed.len(), 3);
        browser.set_directory(
            models.into(),
            Directory::Ready(vec![entry("models/cars", EntryKind::Directory)]),
        );
        assert!(Rc::ptr_eq(&collapsed, &browser.tree_rows()));
        browser.set_expanded(models, true);
        let tree = browser.tree_rows();
        assert_eq!(tree[2].path, Path::new("models/cars"));
        assert_eq!(tree[2].depth, 2);
        assert_eq!(tree[2].kind, Folder);

        browser.clear_directories();
        let tree = browser.tree_rows();
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].path, root);
    }

    #[test]
    fn returning_to_an_ancestor_selects_its_immediate_child() {
        let mut browser = Browser::default();
        browser.set_directory(
            "assets".into(),
            Directory::Ready(vec![
                entry("assets/audio", EntryKind::Directory),
                entry("assets/models", EntryKind::Directory),
            ]),
        );
        browser.set_directory(
            PathBuf::new(),
            Directory::Ready(vec![entry("assets", EntryKind::Directory)]),
        );

        browser.navigate("assets/models".into());
        assert_eq!(browser.navigate("assets".into()), Some(1));
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("assets/models")
        );

        browser.navigate("assets/models".into());
        assert_eq!(browser.navigate(PathBuf::new()), Some(0));
        assert_eq!(browser.selection().unwrap().relative, Path::new("assets"));
    }

    #[test]
    fn keyboard_navigation_selects_the_same_filename_in_different_folders() {
        let mut browser = Browser::default();
        browser.set_directory(
            "day".into(),
            Directory::Ready(vec![
                entry("day/intro.txt", EntryKind::File),
                entry("day/scene.txt", EntryKind::File),
            ]),
        );
        browser.set_directory(
            "night".into(),
            Directory::Ready(vec![
                entry("night/scene.txt", EntryKind::File),
                entry("night/sky.txt", EntryKind::File),
            ]),
        );

        browser.navigate("day".into());
        assert_eq!(browser.step(true), Some(0));
        assert_eq!(browser.step(true), Some(1));
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("day/scene.txt")
        );
        assert_eq!(browser.step(true), Some(1));

        browser.navigate("night".into());
        assert!(browser.selected.is_none());
        browser.select(0, "day/scene.txt".into());
        assert!(browser.selected.is_none());
        assert_eq!(browser.step(false), Some(1));
        assert_eq!(browser.step(false), Some(0));
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("night/scene.txt")
        );
        assert_eq!(browser.step(false), Some(0));
    }

    #[test]
    fn empty_loading_and_failed_listings_have_no_selectable_rows() {
        let mut browser = Browser::default();
        browser.navigate("assets".into());
        browser.set_directory(
            "assets".into(),
            Directory::Ready(vec![entry("assets/scene.txt", EntryKind::File)]),
        );
        browser.select(0, "assets/scene.txt".into());
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("assets/scene.txt")
        );

        for directory in [
            Directory::Loading,
            Directory::Failed("access denied".into()),
        ] {
            browser.set_directory("assets".into(), directory);
            assert!(browser.rows().is_empty());
            assert!(browser.selection().is_none());
            assert_eq!(browser.restore_selection(), None);
            assert_eq!(browser.step(true), None);
            assert_eq!(browser.step(false), None);
        }

        browser.set_directory(
            "assets".into(),
            Directory::Ready(vec![
                entry("assets/intro.txt", EntryKind::File),
                entry("assets/scene.txt", EntryKind::File),
                entry("assets/sky.txt", EntryKind::File),
            ]),
        );
        assert_eq!(browser.restore_selection(), Some(1));
        assert_eq!(browser.step(true), Some(2));
        assert_eq!(
            browser.selection().unwrap().relative,
            Path::new("assets/sky.txt")
        );

        let Some(Directory::Ready(rows)) = browser.folders.get_mut(Path::new("assets")) else {
            unreachable!()
        };
        rows.swap(0, 2);
        assert!(browser.selection().is_none());
        assert_eq!(browser.restore_selection(), Some(0));

        browser.set_directory("assets".into(), Directory::Ready(vec![]));
        assert_eq!(browser.restore_selection(), None);
        assert!(browser.selected.is_none());
        assert_eq!(browser.step(true), None);
        assert_eq!(browser.step(false), None);
    }
}
