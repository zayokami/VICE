//! Project-wide search over a one-time listing of the project, optionally
//! including the entries of every readable RPF archive.
//! The listings are read in the background; typing only filters them in memory.

use gpui_kit::{
    Entity, FocusHandle, Subscription, UniformListScrollHandle, component::input::InputState,
};
use std::path::PathBuf;
use std::sync::Arc;
use vice_core::{Entry, ProjectWalk};

/// The listing the search filters. A new listing replaces it after Refresh.
pub enum SearchIndex {
    /// Reading the project. Dropping the ticket cancels the read.
    Loading(Arc<()>),
    Ready(Arc<ProjectWalk>),
    Failed(String),
}

/// What the search looks through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScope {
    Files,
    Archives,
    Everything,
}

impl SearchScope {
    pub fn includes_files(self) -> bool {
        matches!(self, Self::Files | Self::Everything)
    }

    pub fn includes_archives(self) -> bool {
        matches!(self, Self::Archives | Self::Everything)
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Files => "search.scope_files",
            Self::Archives => "search.scope_archives",
            Self::Everything => "search.scope_everything",
        }
    }
}

/// One row in the search results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchHit {
    /// Index into the project listing.
    File(usize),
    /// Indices into the archive listing and its entries.
    Archive { archive: usize, entry: usize },
}

pub struct ArchiveSearchEntry {
    pub name: String,
    /// Path inside the archive, with `/` separators and no leading slash.
    pub inner: PathBuf,
    /// The same path prefixed with `/`, for display.
    pub display: String,
    pub size: Option<u32>,
    pub is_dir: bool,
    pub(crate) lower_name: String,
    pub(crate) lower_path: String,
}

pub struct ArchiveSearch {
    /// Project-relative archive path.
    pub path: PathBuf,
    pub entries: Vec<ArchiveSearchEntry>,
}

pub struct ArchiveSearchIndex {
    pub archives: Vec<ArchiveSearch>,
    /// Archives that could not be read, were encrypted without a key, or were
    /// not an RPF at all.
    pub skipped: usize,
    /// The entry cap was reached; later archives are not indexed.
    pub truncated: bool,
}

pub enum ArchiveIndex {
    /// Reading the archives. Dropping the ticket cancels the read.
    Loading(Arc<()>),
    Ready(Arc<ArchiveSearchIndex>),
    Failed(String),
}

/// The open search surface. Closing it keeps the listings for the next search.
pub struct ProjectSearch {
    pub input: Entity<InputState>,
    pub _events: Subscription,
    pub scope: SearchScope,
    pub hits: Vec<SearchHit>,
    /// Index into `hits`.
    pub selected: Option<usize>,
    pub results_focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

/// Entries whose name contains the query, ignoring case. A query with `/` or `\`
/// matches against the whole project-relative path instead, so `textures/wall`
/// finds `stream\textures\wall.dds`.
pub fn matches(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase().replace('\\', "/");
    if query.is_empty() {
        return Vec::new();
    }
    let by_path = query.contains('/');
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let text = if by_path {
                entry.relative.to_string_lossy()
            } else {
                entry
                    .relative
                    .file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default()
            };
            text.to_lowercase().replace('\\', "/").contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Archive entries that match the same query rules as project files.
pub fn archive_matches(index: &ArchiveSearchIndex, query: &str) -> Vec<SearchHit> {
    let query = query.trim().to_lowercase().replace('\\', "/");
    if query.is_empty() {
        return Vec::new();
    }
    let by_path = query.contains('/');
    let mut hits = Vec::new();
    for (archive, listing) in index.archives.iter().enumerate() {
        for (entry, item) in listing.entries.iter().enumerate() {
            let text = if by_path {
                &item.lower_path
            } else {
                &item.lower_name
            };
            if text.contains(&query) {
                hits.push(SearchHit::Archive { archive, entry });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::matches;
    use std::path::PathBuf;
    use vice_core::{Entry, EntryKind};

    fn entries(paths: &[&str]) -> Vec<Entry> {
        paths
            .iter()
            .map(|path| Entry {
                relative: PathBuf::from(path),
                kind: EntryKind::File,
                bytes: Some(1),
                modified: None,
                metadata_error: None,
            })
            .collect()
    }

    #[test]
    fn each_scope_selects_its_own_sources_and_label() {
        use super::SearchScope;
        assert!(SearchScope::Files.includes_files());
        assert!(!SearchScope::Files.includes_archives());
        assert!(!SearchScope::Archives.includes_files());
        assert!(SearchScope::Archives.includes_archives());
        assert!(SearchScope::Everything.includes_files());
        assert!(SearchScope::Everything.includes_archives());
        assert_eq!(SearchScope::Files.label_key(), "search.scope_files");
        assert_eq!(SearchScope::Archives.label_key(), "search.scope_archives");
        assert_eq!(
            SearchScope::Everything.label_key(),
            "search.scope_everything"
        );
    }

    #[test]
    fn names_match_without_case_and_paths_match_with_either_separator() {
        let list = entries(&[
            "stream/textures/Harbor_Wall.dds",
            "stream/models/harbor.ydr",
            "meta/handling.meta",
            "港口/标志.dds",
        ]);
        assert_eq!(matches(&list, "HARBOR"), [0, 1]);
        assert_eq!(matches(&list, "  .dds "), [0, 3]);
        assert_eq!(matches(&list, "标志"), [3]);
        // A plain word does not match folder names on the way to a file.
        assert_eq!(matches(&list, "stream"), Vec::<usize>::new());
        assert_eq!(matches(&list, "textures/harbor"), [0]);
        assert_eq!(matches(&list, r"stream\models"), [1]);
        assert_eq!(matches(&list, ""), Vec::<usize>::new());
        assert_eq!(matches(&list, "   "), Vec::<usize>::new());
    }

    #[test]
    fn archives_match_names_and_inner_paths() {
        use super::{
            ArchiveSearch, ArchiveSearchEntry, ArchiveSearchIndex, SearchHit, archive_matches,
        };
        let entry = |name: &str, inner: &str, is_dir: bool| ArchiveSearchEntry {
            name: name.to_owned(),
            inner: PathBuf::from(inner),
            display: format!("/{inner}"),
            size: (!is_dir).then_some(1),
            is_dir,
            lower_name: name.to_lowercase(),
            lower_path: format!("/{inner}").to_lowercase(),
        };
        let index = ArchiveSearchIndex {
            archives: vec![ArchiveSearch {
                path: PathBuf::from("x64.rpf"),
                entries: vec![
                    entry("Harbor_Wall.dds", "stream/Harbor_Wall.dds", false),
                    entry("harbor.ydr", "stream/models/harbor.ydr", false),
                    entry("textures", "stream/textures", true),
                ],
            }],
            skipped: 0,
            truncated: false,
        };
        assert_eq!(
            archive_matches(&index, "HARBOR"),
            [
                SearchHit::Archive {
                    archive: 0,
                    entry: 0
                },
                SearchHit::Archive {
                    archive: 0,
                    entry: 1
                }
            ]
        );
        assert_eq!(
            archive_matches(&index, r"stream\models"),
            [SearchHit::Archive {
                archive: 0,
                entry: 1
            }]
        );
        assert_eq!(archive_matches(&index, "missing"), Vec::<SearchHit>::new());
        assert_eq!(archive_matches(&index, ""), Vec::<SearchHit>::new());
    }
}
