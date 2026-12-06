//! Project-wide search over a one-time listing of the project, optionally
//! including the entries of every readable RPF archive.
//! The listings are read in the background; typing only filters them in memory.

use gpui_kit::{
    Entity, FocusHandle, Subscription, UniformListScrollHandle, component::input::InputState,
};
use std::path::PathBuf;
use std::sync::Arc;
use vice_core::{Entry, EntryKind, ProjectWalk};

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
    Contents,
    Everything,
}

impl SearchScope {
    pub fn includes_files(self) -> bool {
        matches!(self, Self::Files | Self::Everything)
    }

    pub fn includes_archives(self) -> bool {
        matches!(self, Self::Archives | Self::Everything)
    }

    /// Text content search runs on its own because it reads file bodies.
    pub fn includes_contents(self) -> bool {
        matches!(self, Self::Contents)
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Files => "search.scope_files",
            Self::Archives => "search.scope_archives",
            Self::Contents => "search.scope_contents",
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
    /// One matching line inside a text file.
    Content {
        path: PathBuf,
        /// Zero-based line and UTF-16 column for the editor.
        line: usize,
        column: usize,
        /// The matching line, trimmed for display.
        preview: String,
    },
}

/// Text files larger than this are not searched; this matches the editor's
/// open limit so every content hit can actually be opened.
pub const MAX_CONTENT_BYTES: u64 = 1024 * 1024;
/// A single search stops at this many lines.
pub const MAX_CONTENT_HITS: usize = 1_000;
/// Name and archive searches stop at this many rows to keep typing responsive.
pub const MAX_NAME_HITS: usize = 1_000;
/// Lines shown in a result row are cut to this many characters.
const PREVIEW_CHARS: usize = 180;

/// Whether a project file is eligible for text content search.
pub fn is_text_extension(path: &std::path::Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        // Extensionless files such as README are searched when they decode as UTF-8.
        return true;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "lua"
            | "txt"
            | "json"
            | "xml"
            | "meta"
            | "toml"
            | "yaml"
            | "yml"
            | "ini"
            | "cfg"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "cs"
            | "c"
            | "cpp"
            | "h"
            | "hpp"
            | "md"
            | "sql"
            | "sh"
            | "bat"
            | "ps1"
    )
}

/// Finds the first matching line in each text file below the project listing.
/// Matching ignores ASCII case. Large, binary, and unreadable files are skipped.
/// The second value is true when the hit cap stopped the search early.
pub fn content_matches(
    project: &vice_core::Project,
    entries: &[Entry],
    query: &str,
    cancelled: impl Fn() -> bool,
) -> (Vec<SearchHit>, bool) {
    let query = query.trim();
    if query.is_empty() {
        return (Vec::new(), false);
    }
    let needle = query.to_ascii_lowercase();
    let mut hits = Vec::new();
    for entry in entries {
        if cancelled() {
            break;
        }
        if entry.kind != EntryKind::File
            || !is_text_extension(&entry.relative)
            || entry.bytes.is_some_and(|bytes| bytes > MAX_CONTENT_BYTES)
        {
            continue;
        }
        let Ok(range) = project.read_asset_range(&entry.relative, 0, MAX_CONTENT_BYTES as usize)
        else {
            continue;
        };
        if range.len > MAX_CONTENT_BYTES {
            continue;
        }
        let Some(text) = editable_text(&range.bytes) else {
            continue;
        };
        for (line_index, line) in text.lines().enumerate() {
            let haystack = line.to_ascii_lowercase();
            let Some(byte) = haystack.find(&needle) else {
                continue;
            };
            let column = line[..byte].encode_utf16().count();
            hits.push(SearchHit::Content {
                path: entry.relative.clone(),
                line: line_index,
                column,
                preview: preview(line),
            });
            if hits.len() >= MAX_CONTENT_HITS {
                return (hits, true);
            }
        }
    }
    (hits, false)
}

/// Text that the editor would also accept: UTF-8, no binary control bytes,
/// and no mixed or lone line endings.
fn editable_text(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lf = false;
    let mut crlf = false;
    let mut iter = bytes.iter().copied().peekable();
    while let Some(byte) = iter.next() {
        match byte {
            b'\r' if iter.peek() == Some(&b'\n') => {
                iter.next();
                crlf = true;
            }
            b'\r' | 0..=8 | 11..=31 | 127 => return None,
            b'\n' => lf = true,
            _ => {}
        }
    }
    (!(lf && crlf)).then_some(text)
}

fn preview(line: &str) -> String {
    let trimmed = line.trim();
    let mut preview: String = trimmed.chars().take(PREVIEW_CHARS).collect();
    if preview.len() < trimmed.len() {
        preview.push('…');
    }
    preview
}

pub struct ArchiveSearchEntry {
    pub name: String,
    /// Path inside the archive, with `/` separators and no leading slash.
    pub inner: PathBuf,
    /// Nested `.rpf` entry paths, outermost first, from the top-level archive
    /// to the archive that holds `inner`. Empty for direct entries.
    pub levels: Vec<PathBuf>,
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
    /// Reading text files for a content search.
    pub content_searching: bool,
    /// The content search stopped at the hit cap.
    pub content_truncated: bool,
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
        .take(MAX_NAME_HITS)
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
                if hits.len() >= MAX_NAME_HITS {
                    return hits;
                }
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::{SearchHit, matches};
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
    fn content_search_finds_matching_lines_in_text_files_only() {
        let temp = tempfile::tempdir().unwrap();
        let project = vice_core::Project::create(&temp.path().join("demo")).unwrap();
        std::fs::write(
            project.root.join("script.lua"),
            "-- Harbor wall\nlocal harbor = 1\nharbor\n",
        )
        .unwrap();
        std::fs::write(project.root.join("data.bin"), b"harbor\0").unwrap();
        std::fs::write(project.root.join("notes.txt"), [0xff, 0xfe, b'h']).unwrap();
        std::fs::write(project.root.join("README"), "Harbor notes\n").unwrap();
        let entries = project.walk(|| false).unwrap().entries;
        let (hits, truncated) = super::content_matches(&project, &entries, "HARBOR", || false);
        assert!(!truncated);
        let lines: Vec<_> = hits
            .into_iter()
            .map(|hit| match hit {
                SearchHit::Content {
                    path,
                    line,
                    column,
                    preview,
                } => (path, line, column, preview),
                _ => panic!("content search only returns line hits"),
            })
            .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            (PathBuf::from("README"), 0, 0, "Harbor notes".to_owned())
        );
        assert_eq!(lines[1].0, PathBuf::from("script.lua"));
        assert_eq!(lines[1].1, 0);
        assert_eq!(lines[1].2, 3);
        assert_eq!(lines[2].1, 1);
        assert_eq!(lines[2].2, 6);
        assert_eq!(lines[3].1, 2);
        assert_eq!(lines[3].2, 0);
    }

    #[test]
    fn content_search_stops_at_the_hit_cap_and_honours_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let project = vice_core::Project::create(&temp.path().join("demo")).unwrap();
        std::fs::write(
            project.root.join("many.txt"),
            "hit\n".repeat(super::MAX_CONTENT_HITS + 5),
        )
        .unwrap();
        let entries = project.walk(|| false).unwrap().entries;
        let (hits, truncated) = super::content_matches(&project, &entries, "hit", || false);
        assert!(truncated);
        assert_eq!(hits.len(), super::MAX_CONTENT_HITS);
        assert!(
            super::content_matches(&project, &entries, "hit", || true)
                .0
                .is_empty()
        );
        assert!(
            super::content_matches(&project, &entries, "  ", || false)
                .0
                .is_empty()
        );
    }

    #[test]
    fn archives_match_names_and_inner_paths() {
        use super::{
            ArchiveSearch, ArchiveSearchEntry, ArchiveSearchIndex, SearchHit, archive_matches,
        };
        let entry = |name: &str, inner: &str, is_dir: bool| ArchiveSearchEntry {
            name: name.to_owned(),
            inner: PathBuf::from(inner),
            levels: Vec::new(),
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
