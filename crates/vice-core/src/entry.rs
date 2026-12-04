//! Safe rename, folder creation, and path checks for entries inside a project.

use crate::{Project, problem::problem};
use std::{
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

fn checked_name(name: &str) -> io::Result<()> {
    if name.is_empty() {
        return Err(problem(
            io::ErrorKind::InvalidInput,
            "core.name_empty",
            "Enter a name.",
        ));
    }
    if name.encode_utf16().count() > 255 {
        return Err(problem(
            io::ErrorKind::InvalidInput,
            "core.name_too_long",
            "The name is too long.",
        ));
    }
    crate::text::platform::check_name(OsStr::new(name))
}

fn entry_link() -> io::Error {
    problem(
        io::ErrorKind::InvalidInput,
        "core.entry_link",
        "Links cannot be renamed, deleted, or created through here.",
    )
}

fn outside_project() -> io::Error {
    problem(
        io::ErrorKind::InvalidInput,
        "core.outside_project",
        "The path must be inside the project.",
    )
}

impl Project {
    /// Resolves a project-relative entry for a filesystem operation. Every
    /// component must be a regular name, and no component may be a link.
    pub fn entry_path(&self, relative: &Path) -> io::Result<PathBuf> {
        if relative.as_os_str().is_empty() {
            return Err(outside_project());
        }
        let mut names = Vec::new();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(outside_project());
            };
            crate::text::platform::check_name(name)?;
            names.push(name.to_owned());
        }
        let mut path = self.text_root()?;
        if crate::project::is_link(&std::fs::symlink_metadata(&path)?) {
            return Err(entry_link());
        }
        for name in names {
            path.push(name);
            let metadata = std::fs::symlink_metadata(&path)?;
            if crate::project::is_link(&metadata) {
                return Err(entry_link());
            }
        }
        Ok(path)
    }

    /// Renames one entry in place and returns its new project-relative path.
    /// A name that differs only by case is allowed.
    pub fn rename_entry(&self, relative: &Path, new_name: &str) -> io::Result<PathBuf> {
        let source = self.entry_path(relative)?;
        checked_name(new_name)?;
        let destination = source.with_file_name(new_name);
        if destination.symlink_metadata().is_ok() {
            let same = destination.canonicalize().ok() == source.canonicalize().ok();
            if !same {
                return Err(problem(
                    io::ErrorKind::AlreadyExists,
                    "core.entry_exists",
                    "An entry with that name already exists.",
                ));
            }
        }
        std::fs::rename(&source, &destination)?;
        Ok(relative.with_file_name(new_name))
    }

    /// Creates a new folder below `parent` (or the project root when empty).
    pub fn create_folder(&self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        checked_name(name)?;
        let parent_path = if parent.as_os_str().is_empty() {
            let root = self.text_root()?;
            if crate::project::is_link(&std::fs::symlink_metadata(&root)?) {
                return Err(entry_link());
            }
            root
        } else {
            self.entry_path(parent)?
        };
        let path = parent_path.join(name);
        if path.symlink_metadata().is_ok() {
            return Err(problem(
                io::ErrorKind::AlreadyExists,
                "core.entry_exists",
                "An entry with that name already exists.",
            ));
        }
        std::fs::create_dir(&path)?;
        Ok(parent.join(name))
    }
}
