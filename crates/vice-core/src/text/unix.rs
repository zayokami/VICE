use super::invalid;
use crate::problem::problem;
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::File,
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

pub(crate) fn check_name(name: &std::ffi::OsStr) -> io::Result<()> {
    let name = name.to_string_lossy();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(problem(
            io::ErrorKind::InvalidInput,
            "core.device_name",
            "Choose a regular filename. Device names, aliases, and alternate data streams are unsupported.",
        ));
    }
    Ok(())
}

pub(super) fn open(root: &Path, relative: &Path, write: bool) -> io::Result<File> {
    let path = root.join(relative);
    let mut dir = File::open("/")?;
    let mut parts = path.components().skip(1).peekable();
    let flags = OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(invalid(
                "core.outside_project",
                "The path must be inside the project.",
            ));
        };
        if parts.peek().is_none() {
            let access = if write { OFlags::RDWR } else { OFlags::RDONLY };
            let file = File::from(openat(&dir, name, flags | access, Mode::empty())?);
            if write {
                file.try_lock()?;
            } else {
                file.try_lock_shared()?;
            }
            return Ok(file);
        }
        dir = File::from(openat(
            &dir,
            name,
            flags | OFlags::DIRECTORY,
            Mode::empty(),
        )?);
    }
    Err(invalid("core.not_regular_file", "Choose a regular file."))
}

pub(super) fn check_writable(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if meta.permissions().readonly() {
        return Err(problem(
            io::ErrorKind::PermissionDenied,
            "core.read_only",
            "The file is read-only.",
        ));
    }
    if meta.nlink() != 1 || meta.mode() & 0o6000 != 0 {
        return Err(invalid(
            "core.hard_links",
            "Cannot safely save a file with multiple hard links or special permission bits.",
        ));
    }
    #[cfg(target_os = "linux")]
    match rustix::fs::fgetxattr_query(file, "security.capability") {
        Err(rustix::io::Errno::NODATA | rustix::io::Errno::NOTSUP) => (),
        Err(e) => return Err(e.into()),
        Ok(_) => {
            return Err(invalid(
                "core.linux_capabilities",
                "Cannot save this file because writing to it would clear its Linux capabilities.",
            ));
        }
    }
    Ok(())
}
