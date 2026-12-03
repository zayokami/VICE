//! Crash recovery for unsaved editor drafts. Drafts are written atomically
//! under the settings folder and offered for restoration the next time the
//! same project opens.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const VERSION: u32 = 1;
/// Recovery snapshots are small and bounded; a damaged or hostile file is
/// ignored rather than loaded into the editor.
const MAX_RECOVERY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DRAFTS: usize = 16;
const MAX_TEXT_BYTES: usize = 6 * 1024 * 1024;
const MAX_OPEN_TABS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub relative: PathBuf,
    pub text: String,
    #[serde(default)]
    pub active: bool,
}

/// The editor tabs that were open when the checkpoint was written, so a crash
/// restores the working context and not only the unsaved text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    pub open: Vec<PathBuf>,
    pub active: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub drafts: Vec<Draft>,
    pub workspace: Workspace,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    drafts: Vec<Draft>,
    #[serde(default)]
    open: Vec<PathBuf>,
    #[serde(default)]
    active: Option<PathBuf>,
}

fn directory(root: &Path) -> PathBuf {
    root.join("recovery")
}

fn path(root: &Path, project: Uuid) -> PathBuf {
    directory(root).join(format!("{project}.json"))
}

pub fn load(root: &Path, project: Uuid) -> Option<Snapshot> {
    let bytes = std::fs::read(path(root, project)).ok()?;
    if bytes.len() as u64 > MAX_RECOVERY_BYTES {
        return None;
    }
    let file: File = serde_json::from_slice(&bytes).ok()?;
    if file.version != VERSION || file.drafts.is_empty() {
        return None;
    }
    let mut total = 0usize;
    let drafts = file
        .drafts
        .into_iter()
        .take(MAX_DRAFTS)
        .take_while(|draft| {
            total = total.saturating_add(draft.text.len());
            total <= MAX_TEXT_BYTES
        })
        .collect::<Vec<_>>();
    if drafts.is_empty() {
        return None;
    }
    let mut open = file.open;
    open.truncate(MAX_OPEN_TABS);
    Some(Snapshot {
        drafts,
        workspace: Workspace {
            open,
            active: file.active,
        },
    })
}

pub fn save(root: &Path, project: Uuid, drafts: &[Draft], workspace: &Workspace) -> io::Result<()> {
    let mut total = 0usize;
    let mut selected = Vec::new();
    for draft in drafts.iter().take(MAX_DRAFTS) {
        let next = total.saturating_add(draft.text.len());
        if next > MAX_TEXT_BYTES {
            break;
        }
        total = next;
        selected.push(draft.clone());
    }
    if selected.is_empty() {
        return clear(root, project);
    }
    let directory = directory(root);
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    let mut open = workspace.open.clone();
    open.truncate(MAX_OPEN_TABS);
    serde_json::to_writer(
        &mut file,
        &File {
            version: VERSION,
            drafts: selected,
            open,
            active: workspace.active.clone(),
        },
    )?;
    file.as_file().sync_all()?;
    file.persist(path(root, project))
        .map_err(|error| error.error)?;
    Ok(())
}

pub fn clear(root: &Path, project: Uuid) -> io::Result<()> {
    match std::fs::remove_file(path(root, project)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn drafts_round_trip_and_clear() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let drafts = vec![
            Draft {
                relative: PathBuf::from("a.txt"),
                text: "draft a".into(),
                active: false,
            },
            Draft {
                relative: PathBuf::from("nested/b.txt"),
                text: "draft b".into(),
                active: true,
            },
        ];
        let workspace = Workspace {
            open: vec![PathBuf::from("a.txt"), PathBuf::from("nested/b.txt")],
            active: Some(PathBuf::from("nested/b.txt")),
        };
        save(root.path(), project, &drafts, &workspace).unwrap();
        let loaded = load(root.path(), project).unwrap();
        assert_eq!(loaded.drafts, drafts);
        assert_eq!(loaded.workspace, workspace);
        clear(root.path(), project).unwrap();
        assert_eq!(load(root.path(), project), None);
    }

    #[test]
    fn corrupt_or_empty_files_are_ignored() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        std::fs::create_dir_all(directory(root.path())).unwrap();
        std::fs::write(path(root.path(), project), b"{not json").unwrap();
        assert_eq!(load(root.path(), project), None);
        save(root.path(), project, &[], &Workspace::default()).unwrap();
        assert_eq!(load(root.path(), project), None);
    }

    #[test]
    fn the_text_budget_is_enforced() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let small = Draft {
            relative: PathBuf::from("small.txt"),
            text: "ok".into(),
            active: false,
        };
        let huge = Draft {
            relative: PathBuf::from("huge.txt"),
            text: "x".repeat(MAX_TEXT_BYTES + 1),
            active: false,
        };
        save(
            root.path(),
            project,
            &[small.clone(), huge],
            &Workspace::default(),
        )
        .unwrap();
        let loaded = load(root.path(), project).unwrap();
        assert_eq!(loaded.drafts, [small]);
    }
}
