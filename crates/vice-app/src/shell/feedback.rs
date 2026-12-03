use crate::i18n::{problem_text, tf};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) enum Feedback {
    #[default]
    Idle,
    /// A translation key; the status line words it in the current language.
    Status(&'static str),
    /// Already-localized text for messages that carry counts or paths.
    Text(String),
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
            (false, NotFound | NotADirectory) => tf("error.project_missing", &[]),
            (true, NotFound | NotADirectory) => tf("error.parent_missing", &[]),
            (true, AlreadyExists) => tf("error.location_exists", &[]),
            (true, PermissionDenied | ReadOnlyFilesystem) => tf("error.location_read_only", &[]),
            (true, StorageFull) => tf("error.drive_full_choose", &[]),
            (_, _) => read_reason(err),
        };
        let recovery = if creating {
            Recovery::CreateProject
        } else {
            Recovery::OpenProject {
                missing: matches!(err.kind(), NotFound | NotADirectory).then(|| path.to_owned()),
            }
        };
        let key = if creating {
            "error.project_create"
        } else {
            "error.project_open"
        };
        Self::Error {
            message: tf(
                key,
                &[("path", &path.display().to_string()), ("reason", &reason)],
            ),
            recovery,
        }
    }
}

pub(crate) fn read_reason(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            if vice_core::Problem::of(err).is_none() =>
        {
            tf("error.path_missing", &[])
        }
        io::ErrorKind::PermissionDenied if vice_core::Problem::of(err).is_none() => {
            tf("error.access_denied", &[])
        }
        #[cfg(windows)]
        _ if matches!(err.raw_os_error(), Some(32 | 33)) => tf("error.locked", &[]),
        _ => problem_text(err).into_owned(),
    }
}

pub(super) fn storage_write_error(path: &Path, err: &io::Error) -> Feedback {
    let reason = match err.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            tf("error.storage_denied", &[])
        }
        io::ErrorKind::StorageFull => tf("error.storage_full", &[]),
        _ => read_reason(err),
    };
    Feedback::error(tf(
        "error.storage_write",
        &[("path", &path.display().to_string()), ("reason", &reason)],
    ))
}
