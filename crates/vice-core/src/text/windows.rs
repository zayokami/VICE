use super::invalid;
use crate::problem::problem;
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, Prefix},
    ptr,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT, NtOpenFile},
    },
    Win32::{
        Foundation::{
            OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError,
            STATUS_REPARSE_POINT_ENCOUNTERED, UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_SHARE_READ, FILE_TRAVERSE, FILE_WRITE_DATA,
            GetFileInformationByHandle,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

// A native, volume-relative name has no DOS device/parent aliases. Exclude
// Win32 aliases as well, so the editor and the explorer agree on each name.
pub(crate) fn check_name(name: &OsStr) -> io::Result<()> {
    let name = name.to_string_lossy();
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if name.ends_with([' ', '.'])
        || name.contains([':', '/', '\\', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(|c| c < ' ')
        || matches!(
            stem.as_str(),
            "NUL" | "CON" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
        )
        || port.is_some_and(|n| {
            n.len() == 1 && n.as_bytes()[0].is_ascii_digit() || matches!(n, "¹" | "²" | "³")
        })
    {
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
    let volume = root.ancestors().last().unwrap();
    let allowed_volume = matches!(volume.components().next(), Some(Component::Prefix(p)) if {
        match p.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => true,
            // Volume GUID paths are valid disk volumes too.
            Prefix::Verbatim(name) => name
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with(r"\\?\volume{"),
            _ => false,
        }
    });
    if !allowed_volume {
        return Err(invalid(
            "core.volume_kind",
            "The project must be on a regular disk volume.",
        ));
    }
    let mut units = Vec::new();
    for part in path
        .strip_prefix(volume)
        .map_err(io::Error::other)?
        .components()
    {
        let Component::Normal(name) = part else {
            return Err(invalid(
                "core.outside_project",
                "The path must be inside the project.",
            ));
        };
        check_name(name)?;
        if !units.is_empty() {
            units.push(b'\\' as u16);
        }
        units.extend(name.encode_wide());
    }
    let len = u16::try_from(units.len() * 2)
        .map_err(|_| invalid("core.path_too_long", "The file path is too long."))?;
    let volume = OpenOptions::new()
        .access_mode(FILE_TRAVERSE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(volume)?;
    if crate::project::is_link(&volume.metadata()?) {
        return Err(invalid(
            "core.volume_reparse",
            "The volume root is a reparse point.",
        ));
    }
    let name = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: units.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: volume.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_DONT_REPARSE | OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    // SAFETY: volume, UTF-16 storage and both typed buffers outlive this synchronous open.
    let status = unsafe {
        NtOpenFile(
            &mut handle,
            FILE_GENERIC_READ | if write { FILE_WRITE_DATA } else { 0 },
            &attributes,
            &mut IO_STATUS_BLOCK::default(),
            FILE_SHARE_READ,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if status == STATUS_REPARSE_POINT_ENCOUNTERED {
        return Err(invalid(
            "core.path_link",
            "The project path contains a link or reparse point.",
        ));
    }
    if status < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    // SAFETY: a successful NtOpenFile transfers one owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(super) fn check_writable(file: &File) -> io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: both the file handle and the typed output buffer live through the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1 {
        return Err(invalid(
            "core.hard_links",
            "Cannot safely save a file with multiple hard links.",
        ));
    }
    Ok(())
}
