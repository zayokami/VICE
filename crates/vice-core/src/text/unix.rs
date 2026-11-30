use super::invalid;
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::File,
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

pub(super) fn open(root: &Path, relative: &Path, write: bool) -> io::Result<File> {
    let path = root.join(relative);
    let mut dir = File::open("/")?;
    let mut parts = path.components().skip(1).peekable();
    let flags = OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(invalid("The path must be inside the project."));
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
    Err(invalid("Choose a regular file."))
}

pub(super) fn check_writable(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if meta.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The file is read-only.",
        ));
    }
    if meta.nlink() != 1 || meta.mode() & 0o6000 != 0 {
        return Err(invalid(
            "Cannot safely save a file with multiple hard links or special permission bits.",
        ));
    }
    #[cfg(target_os = "linux")]
    match rustix::fs::fgetxattr_query(file, "security.capability") {
        Err(rustix::io::Errno::NODATA | rustix::io::Errno::NOTSUP) => (),
        Err(e) => return Err(e.into()),
        Ok(_) => {
            return Err(invalid(
                "Cannot save this file because writing to it would clear its Linux capabilities.",
            ));
        }
    }
    Ok(())
}
