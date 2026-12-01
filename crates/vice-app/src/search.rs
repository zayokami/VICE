//! Project-wide search over a one-time listing of the project.
//! The listing is read once in the background; typing only filters it in memory.

use gpui_kit::{
    Entity, FocusHandle, Subscription, UniformListScrollHandle, component::input::InputState,
};
use std::sync::Arc;
use vice_core::{Entry, ProjectWalk};

/// The listing the search filters. A new listing replaces it after Refresh.
pub enum SearchIndex {
    /// Reading the project. Dropping the ticket cancels the read.
    Loading(Arc<()>),
    Ready(Arc<ProjectWalk>),
    Failed(String),
}

/// The open search surface. Closing it keeps the listing for the next search.
pub struct ProjectSearch {
    pub input: Entity<InputState>,
    pub _events: Subscription,
    /// Indices into the listing's entries, in listing order.
    pub matches: Vec<usize>,
    /// Index into `matches`.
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
}
