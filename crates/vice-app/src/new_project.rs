//! The in-app New Project picker: a folder browser and project name field.

use gpui_kit::{
    Entity, FocusHandle, Subscription, UniformListScrollHandle, component::input::InputState,
};
use std::path::{Path, PathBuf};
use vice_core::Game;

pub struct NewProjectDialog {
    pub game: Game,
    /// `None` shows the drive list.
    pub folder: Option<PathBuf>,
    pub rows: Vec<NewProjectRow>,
    pub loading: bool,
    pub error: Option<String>,
    /// The chosen folder does not contain the selected game's executable.
    pub missing_game: bool,
    pub path_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub name_error: Option<String>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    pub _path_events: Subscription,
    pub _name_events: Subscription,
}

pub enum NewProjectRow {
    Up,
    Folder(PathBuf),
    Drive(PathBuf),
}

impl NewProjectRow {
    pub fn label(&self) -> String {
        match self {
            Self::Up => "..".into(),
            Self::Folder(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Self::Drive(path) => path.display().to_string(),
        }
    }
}

pub fn read_folders(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() && !file_type.is_symlink() {
            folders.push(entry.path());
        }
    }
    folders.sort_by_cached_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    Ok(folders)
}

pub fn drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .filter_map(|letter| {
                let path = PathBuf::from(format!("{}:\\", char::from(letter)));
                path.is_dir().then_some(path)
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/")]
    }
}

pub fn parent(folder: &Path) -> Option<PathBuf> {
    folder
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}
