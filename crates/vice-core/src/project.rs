use crate::problem::{problem, problem_with};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub const MANIFEST: &str = "project.VICEPF";
const LEGACY_MANIFEST: &str = "vice.project.json";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
// V1: "VICEPF", version (u8), game (u8), UUID (16 bytes), UTF-8 name length (u16 LE), name.
const MAGIC: &[u8; 6] = b"VICEPF";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 26;

/// The discriminant is the VICEPF game byte. Never renumber or reuse a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Game {
    GtaIv = 2,
    Rdr = 3,
    MaxPayne3 = 4,
    GtaVLegacy = 5,
    GtaVEnhanced = 6,
    Rdr2 = 7,
    GtaVi = 1,
    Generic = 0,
}

impl Game {
    /// Every game in display order.
    pub const ALL: [Self; 8] = [
        Self::GtaIv,
        Self::GtaVLegacy,
        Self::GtaVEnhanced,
        Self::GtaVi,
        Self::Rdr,
        Self::Rdr2,
        Self::MaxPayne3,
        Self::Generic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::GtaIv => "Grand Theft Auto IV",
            Self::Rdr => "Red Dead Redemption",
            Self::MaxPayne3 => "Max Payne 3",
            Self::GtaVLegacy => "Grand Theft Auto V Legacy",
            Self::GtaVEnhanced => "Grand Theft Auto V Enhanced",
            Self::Rdr2 => "Red Dead Redemption 2",
            Self::GtaVi => "Grand Theft Auto VI",
            Self::Generic => "Other Game",
        }
    }

    /// The game series a Home group lists this game under, if any.
    pub fn series(self) -> Option<&'static str> {
        match self {
            Self::GtaIv | Self::GtaVLegacy | Self::GtaVEnhanced | Self::GtaVi => {
                Some("Grand Theft Auto")
            }
            Self::Rdr | Self::Rdr2 => Some("Red Dead Redemption"),
            Self::MaxPayne3 => Some("Max Payne"),
            Self::Generic => None,
        }
    }

    /// The label inside its series group. Numbered sequels drop the series name;
    /// Red Dead Redemption keeps its full title because the first game has no number.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::GtaIv => "IV",
            Self::GtaVLegacy => "V Legacy",
            Self::GtaVEnhanced => "V Enhanced",
            Self::GtaVi => "VI",
            Self::Rdr => "Red Dead Redemption",
            Self::Rdr2 => "Red Dead Redemption 2",
            Self::MaxPayne3 => "3",
            Self::Generic => "Other Game",
        }
    }

    /// Clarifies which release or content a label covers.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::GtaIv => Some("The Complete Edition"),
            Self::Rdr => Some("Includes Undead Nightmare"),
            Self::GtaVi => Some("Future release"),
            Self::Generic => Some("Any project folder"),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyManifest {
    schema_version: u32,
    project_id: Uuid,
    name: String,
}

impl LegacyManifest {
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Version {
            schema_version: u32,
        }

        let manifest = serde_json::from_slice::<Self>(bytes);
        let version = match &manifest {
            Ok(manifest) => Some(manifest.schema_version),
            // A later schema can omit or change any of the v1 project fields.
            Err(error) if error.is_data() => serde_json::from_slice::<Version>(bytes)
                .ok()
                .map(|header| header.schema_version),
            Err(_) => None,
        };
        if let Some(version) = version
            && version != 1
        {
            return Err(problem_with(
                io::ErrorKind::InvalidData,
                "core.legacy_version",
                format!("Unsupported legacy manifest version {version}."),
                vec![("version", version.to_string())],
            ));
        }
        manifest.map_err(Into::into)
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub root: PathBuf,
    pub game: Game,
    pub manifest_path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Directory,
    File,
    Link,
    Unavailable,
}

/// Every entry below a project root, gathered without following links.
#[derive(Debug, Default)]
pub struct ProjectWalk {
    /// Files, folders, and links, sorted by project-relative path ignoring case.
    pub entries: Vec<Entry>,
    /// Folders that could not be listed. Their contents are missing from `entries`.
    pub unreadable: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub relative: PathBuf,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub metadata_error: Option<String>,
}

/// Conservative link check for callers that only hold an open handle.
pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Whether one path component is a safe regular filename on this platform.
pub fn is_valid_entry_name(name: &std::ffi::OsStr) -> bool {
    crate::text::platform::check_name(name).is_ok()
}

/// A path-aware link check. Cloud placeholders and WOF-compressed files are
/// reparse points that carry data, not redirects, so they stay regular files.
pub fn is_link_path(path: &Path, metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 == 0 {
            return false;
        }
        use windows_sys::Win32::System::SystemServices::{
            IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK,
        };
        match reparse_tag(path) {
            Some(IO_REPARSE_TAG_MOUNT_POINT | IO_REPARSE_TAG_SYMLINK) => true,
            Some(_) => false,
            // Unknown tag: keep the previous conservative answer.
            None => true,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(windows)]
fn reparse_tag(path: &Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut data = WIN32_FIND_DATAW::default();
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    unsafe { FindClose(handle) };
    Some(data.dwReserved0)
}

fn invalid_manifest(code: &'static str, reason: &'static str) -> io::Error {
    problem(io::ErrorKind::InvalidData, code, reason)
}

fn open_manifest(path: &Path, mut options: fs::OpenOptions) -> io::Result<(fs::File, usize)> {
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        // Legacy JSON manifests get the same read-only sharing as VICEPF.
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
    }
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = match options.open(path) {
        // Some platforms reject a link during open, before we can inspect its handle.
        Err(_)
            if fs::symlink_metadata(path).is_ok_and(|metadata| is_link_path(path, &metadata)) =>
        {
            Err(problem(
                io::ErrorKind::InvalidInput,
                "core.manifest_link",
                "Select the manifest file directly. Links are not supported.",
            ))
        }
        result => result,
    }?;
    let metadata = file.metadata()?;
    if is_link_path(path, &metadata) || !metadata.is_file() {
        return Err(problem(
            io::ErrorKind::InvalidInput,
            "core.manifest_not_file",
            "The project manifest must be a regular file.",
        ));
    }
    if metadata.len() > MAX_MANIFEST_BYTES as u64 {
        return Err(invalid_manifest(
            "core.manifest_too_large",
            "The project manifest exceeds the 64 KiB limit.",
        ));
    }
    Ok((file, metadata.len() as usize))
}

fn read_manifest(path: &Path) -> io::Result<Vec<u8>> {
    let (file, len) = open_manifest(path, fs::File::options())?;
    let mut bytes = Vec::with_capacity(len);
    file.take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(invalid_manifest(
            "core.manifest_too_large",
            "The project manifest exceeds the 64 KiB limit.",
        ));
    }
    Ok(bytes)
}

/// A validated VICEPF record whose variable-length data and UUID borrow the input bytes.
#[derive(Clone, Copy, Debug)]
pub struct VicepfView<'a> {
    pub id: &'a Uuid,
    pub game: Game,
    pub name: &'a str,
}

impl<'a> VicepfView<'a> {
    /// Parses a complete v1 record from a byte slice, including a slice of a memory map.
    pub fn parse(bytes: &'a [u8]) -> io::Result<Self> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(invalid_manifest(
                "core.manifest_too_large",
                "The project manifest exceeds the 64 KiB limit.",
            ));
        }
        let (header, name) = bytes.split_first_chunk::<HEADER_LEN>().ok_or_else(|| {
            invalid_manifest("core.vicepf_incomplete", "Incomplete VICEPF header.")
        })?;
        if !header.starts_with(MAGIC) {
            return Err(invalid_manifest(
                "core.vicepf_signature",
                "Invalid VICEPF signature.",
            ));
        }
        if header[6] != VERSION {
            return Err(problem_with(
                io::ErrorKind::InvalidData,
                "core.vicepf_version",
                format!("Unsupported VICEPF version {}.", header[6]),
                vec![("version", header[6].to_string())],
            ));
        }
        let game = Game::ALL
            .into_iter()
            .find(|game| *game as u8 == header[7])
            .ok_or_else(|| {
                invalid_manifest("core.vicepf_game", "Unknown VICEPF game identifier.")
            })?;
        let id = Uuid::from_bytes_ref(header[8..24].try_into().unwrap());
        if id.is_nil() {
            return Err(invalid_manifest(
                "core.vicepf_id",
                "The project ID is empty.",
            ));
        }
        if name.len() != usize::from(u16::from_le_bytes([header[24], header[25]])) {
            return Err(invalid_manifest(
                "core.vicepf_name_length",
                "Incorrect VICEPF project name length.",
            ));
        }
        let name = std::str::from_utf8(name).map_err(|_| {
            invalid_manifest("core.name_not_utf8", "The project name is not valid UTF-8.")
        })?;
        if name.trim().is_empty() {
            return Err(invalid_manifest(
                "core.name_missing",
                "The project name is missing.",
            ));
        }
        Ok(Self { id, game, name })
    }
}

/// Inspects a binary project record. On Windows the view borrows read-only mapped pages.
/// Other platforms read a bounded snapshot so independent writers cannot invalidate the view.
pub fn with_vicepf<R>(path: &Path, inspect: impl FnOnce(VicepfView<'_>) -> R) -> io::Result<R> {
    #[cfg(windows)]
    let (file, len) = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

        let mut options = fs::File::options();
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        open_manifest(path, options)?
    };
    // SAFETY: The read handle denies competing writes and truncation. It stays open
    // until after the borrowed view and its mapping have both been dropped.
    #[cfg(windows)]
    let bytes = unsafe {
        memmap2::MmapOptions::new()
            .len(len)
            .no_probe_handle()
            .map(&file)?
    };
    #[cfg(not(windows))]
    let bytes = read_manifest(path)?;

    Ok(inspect(VicepfView::parse(&bytes)?))
}

impl Project {
    pub fn create(directory: &Path) -> io::Result<Self> {
        Self::create_for_game(directory, Game::Generic)
    }

    pub fn create_for_game(directory: &Path, game: Game) -> io::Result<Self> {
        let name = directory
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty() && name.len() <= MAX_MANIFEST_BYTES - HEADER_LEN)
            .ok_or_else(|| {
                problem(
                    io::ErrorKind::InvalidInput,
                    "core.folder_name",
                    "Choose a valid name for the project folder.",
                )
            })?;
        crate::text::platform::check_name(OsStr::new(name))?;
        fs::create_dir(directory)?;
        let id = Uuid::new_v4();
        let manifest_path = directory.join(MANIFEST);
        let result = (|| {
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(MAGIC)?;
            file.write_all(&[VERSION, game as u8])?;
            file.write_all(id.as_bytes())?;
            file.write_all(&(name.len() as u16).to_le_bytes())?;
            file.write_all(name.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&manifest_path)?;
            Ok(Self {
                id,
                name: name.to_owned(),
                root: directory.to_owned(),
                game,
                manifest_path,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir(directory);
        }
        result
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let legacy = path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(LEGACY_MANIFEST)));
        if !legacy
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("VICEPF"))
        {
            return Err(problem(
                io::ErrorKind::InvalidInput,
                "core.manifest_kind",
                "Select a .VICEPF file or a legacy vice.project.json file.",
            ));
        }
        let (id, game, name) = if legacy {
            let manifest = LegacyManifest::parse(&read_manifest(path)?)?;
            if manifest.name.trim().is_empty() {
                return Err(invalid_manifest(
                    "core.name_missing",
                    "The project name is missing.",
                ));
            }
            (manifest.project_id, Game::Generic, manifest.name)
        } else {
            with_vicepf(path, |view| (*view.id, view.game, view.name.to_owned()))?
        };
        Ok(Self {
            id,
            name,
            root: path.parent().unwrap().to_owned(),
            game,
            manifest_path: path.to_owned(),
        })
    }

    /// Lists the whole project for search. Only an unreadable root is an error;
    /// any other folder that fails is skipped and reported in `unreadable`.
    /// Cancellation returns `Interrupted`.
    pub fn walk(&self, cancelled: impl Fn() -> bool) -> io::Result<ProjectWalk> {
        self.walk_from(Path::new(""), cancelled)
    }

    /// Lists `root` and everything below it. The root's own entry is not
    /// included. An unreadable root is an error; any other folder that fails is
    /// skipped and reported in `unreadable`. Cancellation returns `Interrupted`.
    pub fn walk_from(&self, root: &Path, cancelled: impl Fn() -> bool) -> io::Result<ProjectWalk> {
        let mut walk = ProjectWalk::default();
        let mut pending = vec![root.to_owned()];
        while let Some(folder) = pending.pop() {
            if cancelled() {
                return Err(problem(
                    io::ErrorKind::Interrupted,
                    "core.walk_cancelled",
                    "Reading the project was cancelled.",
                ));
            }
            match self.entries(&folder) {
                Ok(entries) => {
                    pending.extend(
                        entries
                            .iter()
                            .filter(|entry| entry.kind == EntryKind::Directory)
                            .map(|entry| entry.relative.clone()),
                    );
                    walk.entries.extend(entries);
                }
                Err(error) if folder == root => return Err(error),
                Err(_) => walk.unreadable.push(folder),
            }
        }
        walk.entries
            .sort_by_cached_key(|entry| entry.relative.to_string_lossy().to_lowercase());
        walk.unreadable.sort();
        Ok(walk)
    }

    pub fn entries(&self, relative: &Path) -> io::Result<Vec<Entry>> {
        let mut directory = self.root.clone();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(problem(
                    io::ErrorKind::InvalidInput,
                    "core.outside_project",
                    "The path must be inside the project.",
                ));
            };
            directory.push(name);
            if is_link_path(&directory, &fs::symlink_metadata(&directory)?) {
                return Err(problem(
                    io::ErrorKind::InvalidInput,
                    "core.directory_link",
                    "Cannot follow directory links.",
                ));
            }
        }
        let mut entries = fs::read_dir(&directory)?
            .filter(|entry| {
                let hidden_store = relative.as_os_str().is_empty()
                    && entry
                        .as_ref()
                        .ok()
                        .is_some_and(|entry| entry.file_name().eq_ignore_ascii_case(".vice"));
                !hidden_store
            })
            .map(|entry| {
                let entry = entry?;
                let relative = relative.join(entry.file_name());
                let entry_path = entry.path();
                let metadata = match fs::symlink_metadata(&entry_path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        return Ok(Entry {
                            relative,
                            kind: EntryKind::Unavailable,
                            bytes: None,
                            modified: None,
                            metadata_error: Some(error.to_string()),
                        });
                    }
                };
                let kind = if is_link_path(&entry_path, &metadata) {
                    EntryKind::Link
                } else if metadata.is_dir() {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                };
                let modified = metadata.modified();
                Ok(Entry {
                    relative,
                    kind,
                    bytes: (kind == EntryKind::File).then_some(metadata.len()),
                    metadata_error: modified.as_ref().err().map(ToString::to_string),
                    modified: modified.ok(),
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_cached_key(|entry| {
            (
                entry.kind,
                entry.relative.to_string_lossy().to_lowercase(),
                entry.relative.clone(),
            )
        });
        Ok(entries)
    }
}
