use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) enum Feedback {
    #[default]
    Idle,
    Status(&'static str),
    Error {
        message: String,
        recovery: Recovery,
    },
}

pub(crate) enum Recovery {
    Dismiss,
    OpenProject { missing: Option<PathBuf> },
    CreateProject,
    RefreshAssets,
}

impl Feedback {
    pub(super) fn error(message: String) -> Self {
        Self::Error {
            message,
            recovery: Recovery::Dismiss,
        }
    }

    pub(super) fn project(path: &Path, creating: bool, err: &io::Error) -> Self {
        use io::ErrorKind::*;
        let reason = match (creating, err.kind()) {
            (false, NotFound | NotADirectory) => {
                "The project file could not be found. If it moved, choose its new location.".into()
            }
            (true, NotFound | NotADirectory) => {
                "The parent folder is unavailable. Choose an existing parent folder.".into()
            }
            (true, AlreadyExists) => {
                "The location already exists. Choose a new folder name.".into()
            }
            (true, PermissionDenied | ReadOnlyFilesystem) => {
                "VICE cannot write to this location. Choose a writable folder.".into()
            }
            (true, StorageFull) => {
                "The drive is full. Free up space or choose another drive.".into()
            }
            (_, _) => read_reason(err),
        };
        let recovery = if creating {
            Recovery::CreateProject
        } else {
            Recovery::OpenProject {
                missing: matches!(err.kind(), NotFound | NotADirectory).then(|| path.to_owned()),
            }
        };
        let operation = if creating { "create" } else { "open" };
        Self::Error {
            message: format!(
                "Could not {operation} project at {}. {reason}",
                path.display()
            ),
            recovery,
        }
    }
}

pub(super) fn read_reason(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            "The path could not be found. Check whether it was moved or deleted.".into()
        }
        io::ErrorKind::PermissionDenied => {
            "Access denied. Check the file or folder permissions and try again.".into()
        }
        #[cfg(windows)]
        _ if matches!(err.raw_os_error(), Some(32 | 33)) => {
            "Another application has locked this file. Close it there and try again.".into()
        }
        _ => err.to_string(),
    }
}

pub(super) fn storage_write_error(path: &Path, err: &io::Error) -> Feedback {
    let reason = match err.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            "Allow write access to the settings folder and try again.".into()
        }
        io::ErrorKind::StorageFull => "Free up space on the drive and try again.".into(),
        _ => read_reason(err),
    };
    Feedback::error(format!(
        "Could not save {}. {reason} Changes apply to this session only.",
        path.display()
    ))
}
