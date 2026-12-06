//! Finds asset names that appear in more than one place in the project.
//! Two mods that contain the same file name usually override the same game
//! asset, so the inspector groups them by case-insensitive file name and
//! shows every container: project folders and entries inside RPF archives.
//! This is a read-only report; nothing in the project is modified.

use crate::search::ArchiveSearchIndex;
use gpui_kit::{FocusHandle, UniformListScrollHandle};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use vice_core::{EntryKind, ProjectWalk};

/// Reports stop at this many conflicting names.
pub const MAX_CONFLICT_GROUPS: usize = 2_000;
/// One name lists at most this many locations.
pub const MAX_LOCATIONS_PER_GROUP: usize = 50;

pub enum ConflictState {
    /// Waiting for the project and archive listings.
    Loading(Arc<()>),
    /// The listings are ready and grouping runs in the background.
    Computing(Arc<()>),
    Ready(Arc<ConflictReport>),
    Failed(String),
}

/// The open conflict inspector.
pub struct ConflictView {
    pub state: ConflictState,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

pub struct ConflictReport {
    pub groups: Vec<ConflictGroup>,
    /// Flattened for a uniform list: one header per group, then its locations.
    pub rows: Vec<ConflictRow>,
    pub files: usize,
    pub archive_entries: usize,
    pub skipped_archives: usize,
    /// A cap dropped groups, locations, or archive entries.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictRow {
    Group(usize),
    Location { group: usize, location: usize },
}

pub struct ConflictGroup {
    pub name: String,
    pub locations: Vec<ConflictLocation>,
}

#[derive(Clone)]
pub struct ConflictLocation {
    /// The project-relative archive path, or `None` for a project file.
    pub archive: Option<PathBuf>,
    /// Nested `.rpf` entry paths, outermost first. Empty for project files and
    /// entries of the top-level archive.
    pub levels: Vec<PathBuf>,
    /// The project-relative file path or the archive's inner path.
    pub path: PathBuf,
    /// Display text for the inner path, with `/` separators.
    pub display: String,
    pub size: Option<u64>,
}

/// Groups every file and archive entry by case-insensitive file name.
pub fn scan(walk: &ProjectWalk, archives: &ArchiveSearchIndex) -> ConflictReport {
    let mut by_name: HashMap<String, ConflictGroup> = HashMap::new();
    let mut files = 0usize;
    let mut archive_entries = 0usize;
    let mut truncated = archives.truncated;
    for entry in &walk.entries {
        if entry.kind != EntryKind::File {
            continue;
        }
        let Some(name) = entry.relative.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        files += 1;
        let location = ConflictLocation {
            archive: None,
            levels: Vec::new(),
            path: entry.relative.clone(),
            display: entry.relative.display().to_string(),
            size: entry.bytes,
        };
        insert(&mut by_name, name, location, &mut truncated);
    }
    for archive in &archives.archives {
        for item in &archive.entries {
            if item.is_dir || item.name.is_empty() {
                continue;
            }
            archive_entries += 1;
            let location = ConflictLocation {
                archive: Some(archive.path.clone()),
                levels: item.levels.clone(),
                path: item.inner.clone(),
                display: item.display.clone(),
                size: item.size.map(u64::from),
            };
            insert(&mut by_name, &item.name, location, &mut truncated);
        }
    }
    let mut groups: Vec<ConflictGroup> = by_name
        .into_values()
        .filter(|group| group.locations.len() > 1)
        .collect();
    groups.sort_by(|left, right| {
        right
            .locations
            .len()
            .cmp(&left.locations.len())
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    if groups.len() > MAX_CONFLICT_GROUPS {
        groups.truncate(MAX_CONFLICT_GROUPS);
        truncated = true;
    }
    let mut rows = Vec::new();
    for (group, entry) in groups.iter().enumerate() {
        rows.push(ConflictRow::Group(group));
        for location in 0..entry.locations.len() {
            rows.push(ConflictRow::Location { group, location });
        }
    }
    ConflictReport {
        rows,
        groups,
        files,
        archive_entries,
        skipped_archives: archives.skipped,
        truncated,
    }
}

fn insert(
    by_name: &mut HashMap<String, ConflictGroup>,
    name: &str,
    location: ConflictLocation,
    truncated: &mut bool,
) {
    let key = name.to_lowercase();
    let group = by_name.entry(key).or_insert_with(|| ConflictGroup {
        name: name.to_owned(),
        locations: Vec::new(),
    });
    if group.locations.len() >= MAX_LOCATIONS_PER_GROUP {
        *truncated = true;
        return;
    }
    group.locations.push(location);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{ArchiveSearch, ArchiveSearchEntry};
    use std::time::UNIX_EPOCH;
    use vice_core::Entry;

    fn file(path: &str, bytes: u64) -> Entry {
        Entry {
            relative: PathBuf::from(path),
            kind: EntryKind::File,
            bytes: Some(bytes),
            modified: Some(UNIX_EPOCH),
            metadata_error: None,
        }
    }

    fn archive_entry(name: &str, display: &str, size: u32) -> ArchiveSearchEntry {
        ArchiveSearchEntry {
            name: name.to_owned(),
            inner: PathBuf::from(display.trim_start_matches('/')),
            levels: Vec::new(),
            display: display.to_owned(),
            size: Some(size),
            is_dir: false,
            lower_name: name.to_lowercase(),
            lower_path: display.to_lowercase(),
        }
    }

    fn empty_archives() -> ArchiveSearchIndex {
        ArchiveSearchIndex {
            archives: Vec::new(),
            skipped: 0,
            truncated: false,
        }
    }

    #[test]
    fn groups_duplicate_names_across_folders_and_archives() {
        let walk = ProjectWalk {
            entries: vec![
                file("mods/a/vehicles.meta", 10),
                file("mods/b/VEHICLES.META", 20),
                file("unique.txt", 5),
            ],
            unreadable: Vec::new(),
        };
        let archives = ArchiveSearchIndex {
            archives: vec![ArchiveSearch {
                path: PathBuf::from("mods/a/update.rpf"),
                entries: vec![
                    archive_entry("vehicles.meta", "/common/data/vehicles.meta", 30),
                    archive_entry("handling.meta", "/common/data/handling.meta", 40),
                ],
            }],
            skipped: 1,
            truncated: false,
        };
        let report = scan(&walk, &archives);
        assert_eq!(report.files, 3);
        assert_eq!(report.archive_entries, 2);
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.skipped_archives, 1);
        let group = report
            .rows
            .iter()
            .find_map(|row| match row {
                ConflictRow::Group(index) => Some(*index),
                ConflictRow::Location { .. } => None,
            })
            .expect("one group row");
        assert_eq!(group, 0);
        // Headers and all three locations are flattened in order.
        assert_eq!(report.rows.len(), 4);
        assert!(matches!(
            report.rows[1],
            ConflictRow::Location { group: 0, .. }
        ));
        assert!(matches!(
            report.rows[3],
            ConflictRow::Location { group: 0, .. }
        ));
    }

    #[test]
    fn groups_sort_by_location_count_then_name() {
        let walk = ProjectWalk {
            entries: vec![
                file("a/shared.bin", 1),
                file("b/shared.bin", 1),
                file("c/shared.bin", 1),
                file("a/other.bin", 1),
                file("b/other.bin", 1),
            ],
            unreadable: Vec::new(),
        };
        let report = scan(&walk, &empty_archives());
        assert_eq!(report.groups.len(), 2);
        match report.rows[0] {
            ConflictRow::Group(0) => {}
            _ => panic!("the first row is the worst group"),
        }
        // shared.bin (3) leads other.bin (2).
        assert_eq!(report.rows.len(), 5 + 2);
    }

    #[test]
    fn a_single_location_is_not_a_conflict() {
        let walk = ProjectWalk {
            entries: vec![file("only.txt", 1)],
            unreadable: Vec::new(),
        };
        let report = scan(&walk, &empty_archives());
        assert_eq!(report.groups.len(), 0);
        assert!(report.rows.is_empty());
        assert_eq!(report.files, 1);
    }
}
