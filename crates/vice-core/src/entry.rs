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
    #[cfg(windows)]
    let too_long = name.encode_utf16().count() > 255;
    #[cfg(not(windows))]
    let too_long = name.len() > 255;
    if too_long {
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

/// Renames without replacing a destination that appeared after the check.
#[cfg(windows)]
fn rename_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let source = wide(source);
    let destination = wide(destination);
    let ok = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn rename_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    if destination.symlink_metadata().is_ok() {
        return Err(problem(
            io::ErrorKind::AlreadyExists,
            "core.entry_exists",
            "An entry with that name already exists.",
        ));
    }
    std::fs::rename(source, destination)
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
        if crate::project::is_link_path(&path, &std::fs::symlink_metadata(&path)?) {
            return Err(entry_link());
        }
        for name in names {
            path.push(name);
            let metadata = std::fs::symlink_metadata(&path)?;
            if crate::project::is_link_path(&path, &metadata) {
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
            let same = match (destination.canonicalize(), source.canonicalize()) {
                (Ok(destination), Ok(source)) => destination == source,
                _ => false,
            };
            if !same {
                return Err(problem(
                    io::ErrorKind::AlreadyExists,
                    "core.entry_exists",
                    "An entry with that name already exists.",
                ));
            }
        }
        rename_no_replace(&source, &destination)?;
        Ok(relative.with_file_name(new_name))
    }

    /// Creates a project-relative directory one component at a time, refusing
    /// an existing link in any component. Used before extraction writes.
    pub fn ensure_directory(&self, relative: &Path) -> io::Result<PathBuf> {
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
        if crate::project::is_link_path(&path, &std::fs::symlink_metadata(&path)?) {
            return Err(entry_link());
        }
        for name in names {
            path.push(&name);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) => {
                    if crate::project::is_link_path(&path, &metadata) {
                        return Err(entry_link());
                    }
                    if !metadata.is_dir() {
                        return Err(io::Error::from(io::ErrorKind::NotADirectory));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    std::fs::create_dir(&path)?;
                    // Re-check the freshly created component before descending.
                    if crate::project::is_link_path(&path, &std::fs::symlink_metadata(&path)?) {
                        return Err(entry_link());
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(path)
    }

    /// Creates a new folder below `parent` (or the project root when empty).
    pub fn create_folder(&self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        checked_name(name)?;
        let parent_path = if parent.as_os_str().is_empty() {
            let root = self.text_root()?;
            if crate::project::is_link_path(&root, &std::fs::symlink_metadata(&root)?) {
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
