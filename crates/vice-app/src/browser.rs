use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
};
use vice_core::{Entry, EntryKind};

pub enum Directory {
    Loading,
    Ready(Vec<Entry>),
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

#[derive(Default)]
pub struct Browser {
    pub current: PathBuf,
    pub selected: Option<PathBuf>,
    selected_index: Option<usize>,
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

    pub fn set_directory(&mut self, path: PathBuf, directory: Directory) {
        if self.expanded.contains(&path) {
            self.tree_rows.take();
        }
        self.folders.insert(path, directory);
    }

    pub fn clear_directories(&mut self) {
        self.folders.clear();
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

    fn cached_index(&self, rows: &[Entry]) -> Option<usize> {
        let index = self.selected_index?;
        let entry = rows.get(index)?;
        (self.selected.as_ref() == Some(&entry.relative)).then_some(index)
    }

    pub fn selection(&self) -> Option<&Entry> {
        let rows = self.rows();
        rows.get(self.cached_index(rows)?)
    }

    pub fn select(&mut self, index: usize, path: PathBuf) {
        if self
            .rows()
            .get(index)
            .is_some_and(|entry| entry.relative == path)
        {
            self.selected = Some(path);
            self.selected_index = Some(index);
        }
    }

    pub fn restore_selection(&mut self) -> Option<usize> {
        if let Some(index) = self.cached_index(self.rows()) {
            return Some(index);
        }
        self.selected_index = None;
        let path = self.selected.as_ref()?;
        let Some(Directory::Ready(rows)) = self.folders.get(&self.current) else {
            return None;
        };
        self.selected_index = rows.iter().position(|entry| &entry.relative == path);
        if self.selected_index.is_none() {
            self.selected = None;
        }
        self.selected_index
    }

    pub fn navigate(&mut self, path: PathBuf) -> Option<usize> {
        if self.current == path {
            return self.cached_index(self.rows());
        }
        self.selected = self
            .current
            .strip_prefix(&path)
            .ok()
            .and_then(|suffix| suffix.components().next())
            .map(|component| path.join(component));
        for ancestor in path.ancestors() {
            self.set_expanded(ancestor, true);
        }
        self.current = path;
        self.restore_selection()
    }

    pub fn step(&mut self, down: bool) -> Option<usize> {
        let rows = self.rows();
        let last = rows.len().checked_sub(1)?;
        let next = match (self.cached_index(rows), down) {
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.select(next, rows[next].relative.clone());
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        browser.folders.insert(
            "assets".into(),
            Directory::Ready(vec![
                entry("assets/audio", EntryKind::Directory),
                entry("assets/models", EntryKind::Directory),
            ]),
        );
        browser.folders.insert(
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
        browser.folders.insert(
            "day".into(),
            Directory::Ready(vec![
                entry("day/intro.txt", EntryKind::File),
                entry("day/scene.txt", EntryKind::File),
            ]),
        );
        browser.folders.insert(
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
        browser.folders.insert(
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
            browser.folders.insert("assets".into(), directory);
            assert!(browser.rows().is_empty());
            assert!(browser.selection().is_none());
            assert_eq!(browser.restore_selection(), None);
            assert_eq!(browser.step(true), None);
            assert_eq!(browser.step(false), None);
        }

        browser.folders.insert(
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

        browser
            .folders
            .insert("assets".into(), Directory::Ready(vec![]));
        assert_eq!(browser.restore_selection(), None);
        assert!(browser.selected.is_none());
        assert_eq!(browser.step(true), None);
        assert_eq!(browser.step(false), None);
    }
}
