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
    /// The disk text the draft was based on, so a file changed after the crash
    /// is never silently overwritten by Restore.
    #[serde(default)]
    pub baseline: String,
    #[serde(default)]
    pub active: bool,
}

/// The editor tabs that were open when the checkpoint was written, so a crash
/// restores the working context and not only the unsaved text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    pub open: Vec<PathBuf>,
    pub active: Option<PathBuf>,
    /// The project root at save time, so a copied project does not adopt the
    /// original's drafts.
    pub root: Option<PathBuf>,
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
    #[serde(default)]
    root: Option<PathBuf>,
}

fn directory(root: &Path) -> PathBuf {
    root.join("recovery")
}

fn path(root: &Path, project: Uuid) -> PathBuf {
    directory(root).join(format!("{project}.json"))
}

pub fn load(root: &Path, project: Uuid) -> Option<Snapshot> {
    let path = path(root, project);
    if std::fs::metadata(&path).ok()?.len() > MAX_RECOVERY_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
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
            root: file.root,
        },
    })
}

#[cfg(test)]
pub fn save(root: &Path, project: Uuid, drafts: &[Draft], workspace: &Workspace) -> io::Result<()> {
    save_cancellable(root, project, drafts, workspace, || false)
}

/// Saves a checkpoint unless the caller cancels it. Cancellation is checked
/// before the atomic persist so a clear operation cannot be overwritten.
pub fn save_cancellable(
    root: &Path,
    project: Uuid,
    drafts: &[Draft],
    workspace: &Workspace,
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    if cancelled() {
        return Ok(());
    }
    let mut total = 0usize;
    let mut selected = Vec::new();
    for draft in drafts.iter().take(MAX_DRAFTS) {
        let next = total.saturating_add(draft.text.len());
        if next > MAX_TEXT_BYTES {
            // Skip this draft instead of dropping every later, smaller draft.
            continue;
        }
        total = next;
        selected.push(draft.clone());
    }
    if selected.is_empty() {
        return clear(root, project);
    }
    let mut open = workspace.open.clone();
    open.truncate(MAX_OPEN_TABS);
    let mut file = File {
        version: VERSION,
        drafts: selected,
        open,
        active: workspace.active.clone(),
        root: workspace.root.clone(),
    };
    let bytes = loop {
        let bytes = serde_json::to_vec(&file)?;
        if bytes.len() as u64 <= MAX_RECOVERY_BYTES {
            break bytes;
        }
        // Escaped text can outgrow the loader's byte cap; drop the last draft
        // until the serialized checkpoint fits the same limit the reader uses.
        if file.drafts.pop().is_none() {
            return clear(root, project);
        }
    };
    if cancelled() {
        return Ok(());
    }
    let directory = directory(root);
    std::fs::create_dir_all(&directory)?;
    let mut temp = tempfile::NamedTempFile::new_in(&directory)?;
    use std::io::Write as _;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    if cancelled() {
        return Ok(());
    }
    temp.persist(path(root, project))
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
                baseline: String::new(),
            },
            Draft {
                relative: PathBuf::from("nested/b.txt"),
                text: "draft b".into(),
                active: true,
                baseline: String::new(),
            },
        ];
        let workspace = Workspace {
            open: vec![PathBuf::from("a.txt"), PathBuf::from("nested/b.txt")],
            active: Some(PathBuf::from("nested/b.txt")),
            root: None,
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
    fn drafts_between_the_text_and_file_limits_round_trip() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let draft = Draft {
            relative: PathBuf::from("big.txt"),
            text: "x".repeat(2 * 1024 * 1024),
            active: true,
            baseline: String::new(),
        };
        save(
            root.path(),
            project,
            std::slice::from_ref(&draft),
            &Workspace::default(),
        )
        .unwrap();
        assert_eq!(load(root.path(), project).unwrap().drafts, [draft]);
    }

    #[test]
    fn the_stored_file_limit_is_exclusive_above_eight_mib() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let draft = Draft {
            relative: PathBuf::from("a.txt"),
            text: "draft".into(),
            active: false,
            baseline: String::new(),
        };
        save(
            root.path(),
            project,
            std::slice::from_ref(&draft),
            &Workspace::default(),
        )
        .unwrap();
        let file = path(root.path(), project);
        let mut bytes = std::fs::read(&file).unwrap();
        bytes.resize(MAX_RECOVERY_BYTES as usize, b' ');
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(load(root.path(), project).unwrap().drafts, [draft]);
        bytes.push(b' ');
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(load(root.path(), project), None);
    }

    #[test]
    fn an_unknown_version_is_ignored_even_with_drafts() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let draft = Draft {
            relative: PathBuf::from("a.txt"),
            text: "draft".into(),
            active: false,
            baseline: String::new(),
        };
        save(
            root.path(),
            project,
            std::slice::from_ref(&draft),
            &Workspace::default(),
        )
        .unwrap();
        let file = path(root.path(), project);
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        value["version"] = 2.into();
        std::fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(load(root.path(), project), None);
    }

    #[test]
    fn the_text_budget_is_inclusive_at_exactly_six_mib() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let exact = Draft {
            relative: PathBuf::from("exact.txt"),
            text: "x".repeat(MAX_TEXT_BYTES),
            active: false,
            baseline: String::new(),
        };
        save(
            root.path(),
            project,
            std::slice::from_ref(&exact),
            &Workspace::default(),
        )
        .unwrap();
        assert_eq!(load(root.path(), project).unwrap().drafts, [exact]);
        let over = Draft {
            relative: PathBuf::from("over.txt"),
            text: "x".repeat(MAX_TEXT_BYTES + 1),
            active: false,
            baseline: String::new(),
        };
        save(
            root.path(),
            project,
            std::slice::from_ref(&over),
            &Workspace::default(),
        )
        .unwrap();
        assert_eq!(load(root.path(), project), None);
        assert!(!path(root.path(), project).exists());
    }

    #[test]
    fn clearing_ignores_only_a_missing_file() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        clear(root.path(), project).unwrap();
        clear(root.path(), project).unwrap();
        let directory = path(root.path(), project);
        std::fs::create_dir_all(&directory).unwrap();
        assert!(clear(root.path(), project).is_err());
    }

    #[test]
    fn the_text_budget_is_enforced() {
        let root = tempdir().unwrap();
        let project = Uuid::new_v4();
        let small = Draft {
            relative: PathBuf::from("small.txt"),
            text: "ok".into(),
            active: false,
            baseline: String::new(),
        };
        let huge = Draft {
            relative: PathBuf::from("huge.txt"),
            text: "x".repeat(MAX_TEXT_BYTES + 1),
            active: false,
            baseline: String::new(),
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
