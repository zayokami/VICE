//! Project-scoped mod registry and transactional installer for OpenIV `.oiv`
//! packages.
//!
//! State and rollback copies live under `<project>/.vice/mods`. A pending
//! transaction is written before any project file is changed; the commit point
//! is the atomic state replacement, so a crash either leaves the old state
//! (rolled back from backups) or the new state (staging cleaned up).

use crate::{
    oiv::{self, OivOperationKind, OivPackage},
    scheduler::CancelToken,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read as _, Write as _},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use vice_core::{Game, Project};

/// Project or standalone folder that mods are installed into.
pub(crate) trait ModTarget {
    fn root(&self) -> &Path;
    fn protects_manifest(&self, relative: &Path, name: &std::ffi::OsStr) -> bool;
    fn game(&self) -> Option<Game>;
    fn check_no_links(&self, relative_prefix: &Path, absolute: &Path) -> Result<(), String>;
}

impl ModTarget for Project {
    fn root(&self) -> &Path {
        &self.root
    }

    fn protects_manifest(&self, relative: &Path, name: &std::ffi::OsStr) -> bool {
        relative
            .parent()
            .is_none_or(|parent| parent.as_os_str().is_empty())
            && self
                .manifest_path
                .file_name()
                .is_some_and(|manifest| manifest.eq_ignore_ascii_case(name))
    }

    fn game(&self) -> Option<Game> {
        Some(self.game)
    }

    fn check_no_links(&self, prefix: &Path, _absolute: &Path) -> Result<(), String> {
        self.entry_path(prefix)
            .map(|_| ())
            .map_err(|error| format!("unsafe destination path: {error}"))
    }
}

/// A game folder chosen on the MOD tab without an open VICE project.
pub(crate) struct ModFolder {
    root: PathBuf,
}

impl ModFolder {
    pub(crate) fn new(root: PathBuf) -> Result<Self, String> {
        let metadata = fs::metadata(&root)
            .map_err(|error| format!("could not open the target folder: {error}"))?;
        if !metadata.is_dir() {
            return Err("the target is not a folder".to_owned());
        }
        let root = std::path::absolute(&root)
            .map_err(|error| format!("could not resolve the target folder: {error}"))?;
        Ok(Self { root })
    }
}

impl ModTarget for ModFolder {
    fn root(&self) -> &Path {
        &self.root
    }

    fn protects_manifest(&self, relative: &Path, name: &std::ffi::OsStr) -> bool {
        relative
            .parent()
            .is_none_or(|parent| parent.as_os_str().is_empty())
            && name
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".vicepf")
    }

    fn game(&self) -> Option<Game> {
        None
    }

    fn check_no_links(&self, _prefix: &Path, absolute: &Path) -> Result<(), String> {
        let metadata = fs::symlink_metadata(absolute).map_err(|error| error.to_string())?;
        if vice_core::is_link_path(absolute, &metadata) {
            Err("unsafe destination path: links cannot be used".to_owned())
        } else {
            Ok(())
        }
    }
}

const STATE_VERSION: u32 = 1;
const PENDING_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ModsState {
    version: u32,
    pub(crate) mods: Vec<InstalledMod>,
}

impl Default for ModsState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            mods: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct InstalledMod {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) author: String,
    pub(crate) description: String,
    pub(crate) source_name: String,
    pub(crate) source_sha256: String,
    pub(crate) target: String,
    pub(crate) installed_unix: u64,
    pub(crate) operations: Vec<InstalledOperation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InstalledKind {
    Added,
    Replaced,
    Deleted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct InstalledOperation {
    pub(crate) kind: InstalledKind,
    pub(crate) path: String,
    pub(crate) bytes: u64,
    pub(crate) sha256: Option<String>,
    pub(crate) previous_sha256: Option<String>,
    pub(crate) backup: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewKind {
    Added,
    Replaced,
    Deleted,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewOperation {
    pub(crate) kind: PreviewKind,
    pub(crate) path: String,
    pub(crate) bytes: u64,
    pub(crate) conflict: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ModPreview {
    pub(crate) package: OivPackage,
    pub(crate) operations: Vec<PreviewOperation>,
    pub(crate) added: usize,
    pub(crate) replaced: usize,
    pub(crate) deleted: usize,
    pub(crate) conflicts: usize,
    pub(crate) total_bytes: u64,
}

impl ModPreview {
    pub(crate) fn has_changes(&self) -> bool {
        self.added + self.replaced + self.deleted > 0
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LoadedMods {
    pub(crate) mods: Vec<InstalledMod>,
    /// A pending transaction was resolved during this load.
    pub(crate) recovered: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PendingTransaction {
    version: u32,
    kind: TransactionKind,
    mod_id: String,
    mod_name: String,
    ops: Vec<PendingOp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TransactionKind {
    Install,
    Remove,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PendingOp {
    destination: String,
    /// Relative to `.vice/mods`, moved into place at `destination`.
    place_from: Option<String>,
    /// Relative to `.vice/mods`, where the current file is moved before a
    /// placement/removal.
    displace_to: Option<String>,
    place_sha256: Option<String>,
    place_bytes: Option<u64>,
    previous_sha256: Option<String>,
    previous_bytes: Option<u64>,
}

fn mods_root(project: &dyn ModTarget) -> PathBuf {
    project.root().join(".vice").join("mods")
}

fn state_path(project: &dyn ModTarget) -> PathBuf {
    mods_root(project).join("state.json")
}

fn state_backup_path(project: &dyn ModTarget) -> PathBuf {
    mods_root(project).join("state.json.bak")
}

fn pending_path(project: &dyn ModTarget) -> PathBuf {
    mods_root(project).join("pending.json")
}

fn relative_from_slash(value: &str) -> PathBuf {
    value.split('/').collect()
}

fn slash_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

fn matches_sha256(path: &Path, expected: Option<&String>) -> bool {
    expected.is_some_and(|expected| {
        sha256_file(path)
            .map(|actual| actual.eq_ignore_ascii_case(expected))
            .unwrap_or(false)
    })
}

/// Ensures a project folder exists without following links. Used for the
/// hidden `.vice` store and for destination parents.
fn ensure_folder(project: &dyn ModTarget, relative: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("the folder path is invalid".to_owned());
        };
        current.push(name);
        let absolute = project.root().join(&current);
        match fs::symlink_metadata(&absolute) {
            Ok(meta) => {
                project.check_no_links(&current, &absolute)?;
                if !meta.is_dir() {
                    return Err(format!("not a folder: {}", slash_path(&current)));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&absolute).map_err(|error| error.to_string())?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn ensure_mods_dirs(project: &dyn ModTarget, extra: Option<&str>) -> Result<(), String> {
    ensure_folder(project, Path::new(".vice"))?;
    ensure_folder(project, Path::new(".vice/mods"))?;
    ensure_folder(project, Path::new(".vice/mods/backups"))?;
    ensure_folder(project, Path::new(".vice/mods/staging"))?;
    ensure_folder(project, Path::new(".vice/mods/transactions"))?;
    if let Some(extra) = extra {
        ensure_folder(
            project,
            &Path::new(".vice/mods").join(relative_from_slash(extra)),
        )?;
    }
    Ok(())
}

/// Validates the relative destination and returns its metadata when it is an
/// existing regular file. Missing files return `None`; directories, links, and
/// unsafe ancestors are refused.
fn existing_destination(
    project: &dyn ModTarget,
    relative: &Path,
) -> Result<Option<fs::Metadata>, String> {
    if relative.as_os_str().is_empty() {
        return Err("the destination path is empty".to_owned());
    }
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("the destination path is invalid".to_owned());
        };
        if !vice_core::is_valid_entry_name(name) || name.to_string_lossy().contains('\\') {
            return Err(format!(
                "the destination path is invalid: {}",
                slash_path(relative)
            ));
        }
        parts.push(name.to_owned());
    }
    if parts.is_empty() {
        return Err("the destination path is invalid".to_owned());
    }
    if parts[0].to_string_lossy().eq_ignore_ascii_case(".vice") {
        return Err("the .vice folder is reserved for VICE".to_owned());
    }
    if project.protects_manifest(relative, &parts[0]) {
        return Err("a project manifest cannot be changed by a mod".to_owned());
    }
    let mut prefix = PathBuf::new();
    for (index, part) in parts.iter().enumerate() {
        prefix.push(part);
        let absolute = project.root().join(&prefix);
        match fs::symlink_metadata(&absolute) {
            Ok(meta) => {
                project.check_no_links(&prefix, &absolute)?;
                if index + 1 == parts.len() {
                    if !meta.is_file() || meta.file_type().is_symlink() {
                        return Err(format!(
                            "the destination is not a regular file: {}",
                            slash_path(relative)
                        ));
                    }
                    return Ok(Some(meta));
                }
                if !meta.is_dir() {
                    return Err(format!(
                        "a parent of {} is not a folder",
                        slash_path(relative)
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(None)
}

fn validate_destination_path(project: &dyn ModTarget, relative: &Path) -> Result<(), String> {
    existing_destination(project, relative).map(|_| ())
}

fn safe_mods_path(relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty() {
        return Err("the mod store path is empty".to_owned());
    }
    if relative.contains(['\\', ':']) {
        return Err("the mod store path is invalid".to_owned());
    }
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.len() < 2
        || !matches!(parts[0], "staging" | "backups" | "transactions")
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains('\0'))
    {
        return Err("the mod store path is invalid".to_owned());
    }
    let mut out = PathBuf::new();
    for part in parts {
        out.push(part);
    }
    Ok(out)
}

fn mods_file(project: &dyn ModTarget, relative: &str) -> Result<PathBuf, String> {
    Ok(mods_root(project).join(safe_mods_path(relative)?))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("could not read {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
    backup: Option<&Path>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "the state file has no parent folder".to_owned())?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix(".vice-mods-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    if let Some(backup) = backup
        && path.is_file()
        && fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some()
    {
        let _ = fs::copy(path, backup);
    }
    file.persist(path)
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

fn load_state_raw(project: &dyn ModTarget) -> Result<ModsState, String> {
    let primary = state_path(project);
    match read_json::<ModsState>(&primary) {
        Ok(Some(state)) => {
            if state.version != STATE_VERSION {
                return Err(format!("unsupported mods state version: {}", state.version));
            }
            Ok(state)
        }
        Ok(None) => Ok(ModsState::default()),
        Err(primary_error) => match read_json::<ModsState>(&state_backup_path(project)) {
            Ok(Some(state)) if state.version == STATE_VERSION => Ok(state),
            _ => Err(primary_error),
        },
    }
}

fn save_state(project: &dyn ModTarget, state: &ModsState) -> Result<(), String> {
    write_json_atomic(
        &state_path(project),
        state,
        Some(&state_backup_path(project)),
    )
}

fn write_pending(project: &dyn ModTarget, pending: &PendingTransaction) -> Result<(), String> {
    write_json_atomic(&pending_path(project), pending, None)
}

fn remove_pending(project: &dyn ModTarget) -> Result<(), String> {
    match fs::remove_file(pending_path(project)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn remove_regular_file(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || vice_core::is_link_path(path, &metadata) {
        return Err(format!("not a regular file: {}", path.display()));
    }
    fs::remove_file(path).map_err(|error| error.to_string())
}

fn remove_store_dir(project: &dyn ModTarget, relative: &str) -> Result<(), String> {
    let path = mods_file(project, relative)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.is_dir() || vice_core::is_link_path(&path, &meta) {
                return Err(format!("invalid mod store folder: {}", path.display()));
            }
            fs::remove_dir_all(&path).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn verify_package_unchanged(package: &OivPackage) -> Result<(), String> {
    if oiv::sha256_file(&package.path)? != package.sha256 {
        return Err("the package changed since it was reviewed; drop it again".to_owned());
    }
    Ok(())
}

fn validate_package_target(project: &dyn ModTarget, package: &OivPackage) -> Result<(), String> {
    match project.game() {
        Some(game) if package.target.matches(game) => Ok(()),
        Some(game) => Err(format!(
            "the package targets {}, but this project is {}",
            package.target.label(),
            game.label()
        )),
        None => Ok(()),
    }
}

/// Validates a package against the current project and installed mods.
pub(crate) fn preview(
    project: &dyn ModTarget,
    package: &OivPackage,
    mods: &[InstalledMod],
) -> Result<ModPreview, String> {
    validate_package_target(project, package)?;
    let mut operations = Vec::with_capacity(package.operations.len());
    let mut added = 0usize;
    let mut replaced = 0usize;
    let mut deleted = 0usize;
    let mut conflicts = 0usize;
    let mut total_bytes = 0u64;
    for operation in &package.operations {
        let relative = operation.destination_path();
        validate_destination_path(project, &relative)?;
        let existing = existing_destination(project, &relative)?;
        let (kind, bytes) = match operation.kind {
            OivOperationKind::Add => {
                let bytes = operation.source.as_ref().map_or(0, |source| source.size);
                if existing.is_some() {
                    (PreviewKind::Replaced, bytes)
                } else {
                    (PreviewKind::Added, bytes)
                }
            }
            OivOperationKind::Replace => {
                if existing.is_none() {
                    return Err(format!(
                        "cannot replace a missing file: {}",
                        operation.destination
                    ));
                }
                (
                    PreviewKind::Replaced,
                    operation.source.as_ref().map_or(0, |source| source.size),
                )
            }
            OivOperationKind::Delete => {
                let Some(meta) = existing else {
                    return Err(format!(
                        "cannot delete a missing file: {}",
                        operation.destination
                    ));
                };
                (PreviewKind::Deleted, meta.len())
            }
        };
        let conflict = mods
            .iter()
            .rev()
            .find(|installed| {
                installed.operations.iter().any(|installed_operation| {
                    installed_operation
                        .path
                        .eq_ignore_ascii_case(&operation.destination)
                })
            })
            .map(|installed| installed.name.clone());
        if conflict.is_some() {
            conflicts += 1;
        }
        match kind {
            PreviewKind::Added => added += 1,
            PreviewKind::Replaced => replaced += 1,
            PreviewKind::Deleted => deleted += 1,
        }
        total_bytes += bytes;
        operations.push(PreviewOperation {
            kind,
            path: operation.destination.clone(),
            bytes,
            conflict,
        });
    }
    Ok(ModPreview {
        package: package.clone(),
        operations,
        added,
        replaced,
        deleted,
        conflicts,
        total_bytes,
    })
}

fn staging_rel(mod_id: &str, index: usize) -> String {
    format!("staging/{mod_id}/{index}")
}

fn backup_rel(mod_id: &str, index: usize) -> String {
    format!("backups/{mod_id}/{index}")
}

fn transaction_rel(mod_id: &str, index: usize) -> String {
    format!("transactions/{mod_id}/{index}")
}

fn check_cancel(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("cancelled".to_owned())
    } else {
        Ok(())
    }
}

fn cleanup_install_store(
    project: &dyn ModTarget,
    mod_id: &str,
    remove_backups: bool,
) -> Result<(), String> {
    remove_store_dir(project, &format!("staging/{mod_id}"))?;
    if remove_backups {
        remove_store_dir(project, &format!("backups/{mod_id}"))?;
    }
    Ok(())
}

pub(crate) fn install(
    project: &dyn ModTarget,
    package: &OivPackage,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<InstalledMod, String> {
    check_cancel(cancel)?;
    let loaded = load_mods(project)?;
    let preview = preview(project, package, &loaded.mods)?;
    if !preview.has_changes() {
        return Err("the package contains no file changes".to_owned());
    }
    verify_package_unchanged(package)?;
    let mod_id = uuid::Uuid::new_v4().to_string();
    ensure_mods_dirs(project, Some(&format!("staging/{mod_id}")))?;
    ensure_mods_dirs(project, Some(&format!("backups/{mod_id}")))?;
    let cleanup = |project: &dyn ModTarget| {
        let _ = cleanup_install_store(project, &mod_id, true);
    };

    let mut pending_ops = Vec::with_capacity(preview.operations.len());
    let total = preview.operations.len();
    for (index, (operation, reviewed)) in package
        .operations
        .iter()
        .zip(preview.operations.iter())
        .enumerate()
    {
        if let Err(error) = check_cancel(cancel) {
            cleanup(project);
            return Err(error);
        }
        let relative = operation.destination_path();
        let existing = match existing_destination(project, &relative) {
            Ok(existing) => existing,
            Err(error) => {
                cleanup(project);
                return Err(error);
            }
        };
        let has_source = operation.source.is_some();
        if (reviewed.kind == PreviewKind::Added && existing.is_some())
            || (reviewed.kind != PreviewKind::Added && existing.is_none())
        {
            cleanup(project);
            return Err("the project changed while installing; try again".to_owned());
        }
        let previous_sha256 = match &existing {
            Some(_) => match sha256_file(&project.root().join(&relative)) {
                Ok(hash) => Some(hash),
                Err(error) => {
                    cleanup(project);
                    return Err(error);
                }
            },
            None => None,
        };
        let previous_bytes = existing.as_ref().map(fs::Metadata::len);
        let (place_from, place_sha256, place_bytes) = if has_source {
            let source = operation.source.as_ref().expect("source checked above");
            let stage = staging_rel(&mod_id, index);
            let stage_abs = match mods_file(project, &stage) {
                Ok(path) => path,
                Err(error) => {
                    cleanup(project);
                    return Err(error);
                }
            };
            let mut file = match File::create(&stage_abs) {
                Ok(file) => file,
                Err(error) => {
                    cleanup(project);
                    return Err(error.to_string());
                }
            };
            let digest = match oiv::extract_source(package, source, &mut file, cancel) {
                Ok(digest) => digest,
                Err(error) => {
                    cleanup(project);
                    return Err(error);
                }
            };
            if let Err(error) = file.sync_all() {
                cleanup(project);
                return Err(error.to_string());
            }
            drop(file);
            (Some(stage), Some(digest), Some(source.size))
        } else {
            (None, None, None)
        };
        let displace_to = match reviewed.kind {
            PreviewKind::Added => None,
            PreviewKind::Replaced | PreviewKind::Deleted => Some(backup_rel(&mod_id, index)),
        };
        pending_ops.push(PendingOp {
            destination: operation.destination.clone(),
            place_from,
            displace_to,
            place_sha256,
            place_bytes,
            previous_sha256,
            previous_bytes,
        });
        progress(index + 1, total);
    }

    if let Err(error) = verify_package_unchanged(package) {
        cleanup(project);
        return Err(error);
    }
    let pending = PendingTransaction {
        version: PENDING_VERSION,
        kind: TransactionKind::Install,
        mod_id: mod_id.clone(),
        mod_name: package.metadata.name.clone(),
        ops: pending_ops,
    };
    if let Err(error) = write_pending(project, &pending) {
        cleanup(project);
        return Err(error);
    }
    if let Err(error) = apply_pending_ops(project, &pending.ops, cancel, progress) {
        let rollback = rollback_install(project, &mod_id, &pending.ops);
        if rollback.is_ok() {
            cleanup(project);
            let _ = remove_pending(project);
        }
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback_error) => format!("{error}; rollback failed: {rollback_error}"),
        });
    }

    let installed_operations = pending
        .ops
        .iter()
        .map(|op| {
            let kind = if op.displace_to.is_none() {
                InstalledKind::Added
            } else if op.place_from.is_some() {
                InstalledKind::Replaced
            } else {
                InstalledKind::Deleted
            };
            InstalledOperation {
                kind,
                path: op.destination.clone(),
                bytes: op.place_bytes.or(op.previous_bytes).unwrap_or(0),
                sha256: op.place_sha256.clone(),
                previous_sha256: op.previous_sha256.clone(),
                backup: op.displace_to.clone(),
            }
        })
        .collect();
    let installed = InstalledMod {
        id: mod_id.clone(),
        name: package.metadata.name.clone(),
        version: package.metadata.version.clone(),
        author: package.metadata.author.clone(),
        description: package.metadata.description.clone(),
        source_name: package.file_name.clone(),
        source_sha256: package.sha256.clone(),
        target: package.target.label().to_owned(),
        installed_unix: now_unix(),
        operations: installed_operations,
    };
    let mut state = loaded;
    state.mods.push(installed.clone());
    let state_to_save = ModsState {
        version: STATE_VERSION,
        mods: state.mods.clone(),
    };
    if let Err(error) = save_state(project, &state_to_save) {
        let rollback = rollback_install(project, &mod_id, &pending.ops);
        if rollback.is_ok() {
            cleanup(project);
            let _ = remove_pending(project);
        }
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback_error) => format!("{error}; rollback failed: {rollback_error}"),
        });
    }
    let _ = remove_pending(project);
    let _ = remove_store_dir(project, &format!("staging/{mod_id}"));
    Ok(installed)
}

fn apply_pending_ops(
    project: &dyn ModTarget,
    ops: &[PendingOp],
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), String> {
    let total = ops.len();
    for (index, op) in ops.iter().enumerate() {
        check_cancel(cancel)?;
        let relative = relative_from_slash(&op.destination);
        let existing = existing_destination(project, &relative)?;
        let dest = project.root().join(&relative);
        if let Some(parent) = relative
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            ensure_folder(project, parent)?;
        }
        match (&existing, &op.displace_to) {
            (Some(_), Some(displace)) => {
                let backup = mods_file(project, displace)?;
                if let Some(parent) = backup.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                if fs::symlink_metadata(&backup).is_ok() {
                    return Err("a mod backup path already exists".to_owned());
                }
                fs::rename(&dest, &backup).map_err(|error| error.to_string())?;
            }
            (Some(_), None) => {
                return Err(format!("destination already exists: {}", op.destination));
            }
            (None, Some(_)) => {
                return Err(format!("source file disappeared: {}", op.destination));
            }
            (None, None) => {}
        }
        if let Some(place) = &op.place_from {
            let staged = mods_file(project, place)?;
            if fs::symlink_metadata(&staged).is_err() {
                return Err("the staged mod file is missing".to_owned());
            }
            fs::rename(&staged, &dest).map_err(|error| error.to_string())?;
        }
        progress(index + 1, total);
    }
    Ok(())
}

fn rollback_install(
    project: &dyn ModTarget,
    mod_id: &str,
    ops: &[PendingOp],
) -> Result<(), String> {
    let mut errors = Vec::new();
    for op in ops.iter().rev() {
        let relative = relative_from_slash(&op.destination);
        let dest = project.root().join(&relative);
        if let Some(displace) = &op.displace_to {
            let backup = match mods_file(project, displace) {
                Ok(path) => path,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            if fs::symlink_metadata(&backup).is_ok() {
                if fs::symlink_metadata(&dest).is_ok() {
                    let ours =
                        op.place_from.is_some() && matches_sha256(&dest, op.place_sha256.as_ref());
                    if !ours {
                        errors.push(format!(
                            "refusing to overwrite a file changed during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if let Err(error) = remove_regular_file(&dest) {
                        errors.push(error);
                        continue;
                    }
                }
                if let Err(error) = ensure_folder(
                    project,
                    relative
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .unwrap_or(Path::new("")),
                ) {
                    errors.push(error);
                    continue;
                }
                if let Err(error) = fs::rename(&backup, &dest) {
                    errors.push(format!("{}: {error}", dest.display()));
                }
            }
        } else if let Some(place) = &op.place_from {
            let staged = match mods_file(project, place) {
                Ok(path) => path,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            if fs::symlink_metadata(&staged).is_err() && fs::symlink_metadata(&dest).is_ok() {
                if matches_sha256(&dest, op.place_sha256.as_ref()) {
                    if let Err(error) = remove_regular_file(&dest) {
                        errors.push(error);
                    }
                } else {
                    errors.push(format!(
                        "refusing to remove a file changed during rollback: {}",
                        slash_path(&relative)
                    ));
                }
            }
        }
    }
    if errors.is_empty()
        && let Err(error) = cleanup_install_store(project, mod_id, true)
    {
        errors.push(error);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn rollback_remove(project: &dyn ModTarget, mod_id: &str, ops: &[PendingOp]) -> Result<(), String> {
    let mut errors = Vec::new();
    for op in ops.iter().rev() {
        let relative = relative_from_slash(&op.destination);
        let dest = project.root().join(&relative);
        let backup = match op
            .place_from
            .as_deref()
            .map(|path| mods_file(project, path))
        {
            Some(Ok(path)) => Some(path),
            Some(Err(error)) => {
                errors.push(error);
                continue;
            }
            None => None,
        };
        let txn = match op
            .displace_to
            .as_deref()
            .map(|path| mods_file(project, path))
        {
            Some(Ok(path)) => Some(path),
            Some(Err(error)) => {
                errors.push(error);
                continue;
            }
            None => None,
        };
        match (&backup, &txn) {
            (None, Some(txn)) => {
                if fs::symlink_metadata(txn).is_ok() {
                    if fs::symlink_metadata(&dest).is_ok() {
                        errors.push(format!(
                            "refusing to overwrite a file created during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if let Err(error) = fs::rename(txn, &dest) {
                        errors.push(format!("{}: {error}", dest.display()));
                    }
                }
            }
            (Some(backup), Some(txn)) => {
                if fs::symlink_metadata(backup).is_ok() && fs::symlink_metadata(txn).is_ok() {
                    if fs::symlink_metadata(&dest).is_ok() {
                        errors.push(format!(
                            "refusing to overwrite a file created during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if let Err(error) = fs::rename(txn, &dest) {
                        errors.push(format!("{}: {error}", dest.display()));
                    }
                } else if fs::symlink_metadata(backup).is_err() && fs::symlink_metadata(txn).is_ok()
                {
                    if fs::symlink_metadata(&dest).is_err() {
                        errors.push(format!(
                            "restored file is missing during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if !matches_sha256(&dest, op.place_sha256.as_ref()) {
                        errors.push(format!(
                            "refusing to overwrite a file changed during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if let Some(parent) = backup.parent()
                        && let Err(error) = fs::create_dir_all(parent)
                    {
                        errors.push(error.to_string());
                        continue;
                    }
                    if let Err(error) = fs::rename(&dest, backup) {
                        errors.push(format!("{}: {error}", backup.display()));
                        continue;
                    }
                    if let Err(error) = fs::rename(txn, &dest) {
                        errors.push(format!("{}: {error}", dest.display()));
                    }
                }
            }
            (Some(backup), None) => {
                if fs::symlink_metadata(backup).is_err() && fs::symlink_metadata(&dest).is_ok() {
                    if !matches_sha256(&dest, op.place_sha256.as_ref()) {
                        errors.push(format!(
                            "refusing to overwrite a file changed during rollback: {}",
                            slash_path(&relative)
                        ));
                        continue;
                    }
                    if let Some(parent) = backup.parent()
                        && let Err(error) = fs::create_dir_all(parent)
                    {
                        errors.push(error.to_string());
                        continue;
                    }
                    if let Err(error) = fs::rename(&dest, backup) {
                        errors.push(format!("{}: {error}", backup.display()));
                    }
                }
            }
            (None, None) => {}
        }
    }
    if errors.is_empty()
        && let Err(error) = remove_store_dir(project, &format!("transactions/{mod_id}"))
    {
        errors.push(error);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Removes an installed mod by restoring every pre-install file from its
/// backup. Refuses when a later mod or manual edit touched the same files.
pub(crate) fn remove(project: &dyn ModTarget, mod_id: &str) -> Result<InstalledMod, String> {
    let loaded = load_mods(project)?;
    let index = loaded
        .mods
        .iter()
        .position(|installed| installed.id == mod_id)
        .ok_or_else(|| "the mod is no longer installed".to_owned())?;
    let installed = loaded.mods[index].clone();
    for later in &loaded.mods[index + 1..] {
        for op in &installed.operations {
            if let Some(other) = later
                .operations
                .iter()
                .find(|other| other.path.eq_ignore_ascii_case(&op.path))
            {
                return Err(format!(
                    "{} also changes {}; remove it first",
                    later.name, other.path
                ));
            }
        }
    }
    let mut pending_ops = Vec::with_capacity(installed.operations.len());
    for (op_index, operation) in installed.operations.iter().enumerate() {
        let relative = relative_from_slash(&operation.path);
        validate_destination_path(project, &relative)?;
        let current = existing_destination(project, &relative)?;
        match operation.kind {
            InstalledKind::Added => {
                let meta = current
                    .ok_or_else(|| format!("the file is already missing: {}", operation.path))?;
                if meta.len() != operation.bytes
                    || !operation.sha256.as_ref().is_some_and(|expected| {
                        sha256_file(&project.root().join(&relative))
                            .map(|actual| actual.eq_ignore_ascii_case(expected))
                            .unwrap_or(false)
                    })
                {
                    return Err(format!(
                        "the file changed after install: {}",
                        operation.path
                    ));
                }
                pending_ops.push(PendingOp {
                    destination: operation.path.clone(),
                    place_from: None,
                    displace_to: Some(transaction_rel(mod_id, op_index)),
                    place_sha256: None,
                    place_bytes: None,
                    previous_sha256: operation.sha256.clone(),
                    previous_bytes: Some(meta.len()),
                });
            }
            InstalledKind::Replaced => {
                let backup_rel = operation
                    .backup
                    .clone()
                    .ok_or_else(|| "the recorded backup path is missing".to_owned())?;
                let backup_abs = mods_file(project, &backup_rel)?;
                let meta = current
                    .ok_or_else(|| format!("the file is already missing: {}", operation.path))?;
                if meta.len() != operation.bytes
                    || !operation.sha256.as_ref().is_some_and(|expected| {
                        sha256_file(&project.root().join(&relative))
                            .map(|actual| actual.eq_ignore_ascii_case(expected))
                            .unwrap_or(false)
                    })
                {
                    return Err(format!(
                        "the file changed after install: {}",
                        operation.path
                    ));
                }
                let backup_meta = fs::symlink_metadata(&backup_abs)
                    .map_err(|_| format!("the backup is missing: {}", operation.path))?;
                if !backup_meta.is_file() {
                    return Err(format!("the backup is not a file: {}", operation.path));
                }
                if let Some(expected) = &operation.previous_sha256
                    && !sha256_file(&backup_abs)
                        .map(|actual| actual.eq_ignore_ascii_case(expected))
                        .unwrap_or(false)
                {
                    return Err(format!("the backup is damaged: {}", operation.path));
                }
                pending_ops.push(PendingOp {
                    destination: operation.path.clone(),
                    place_from: Some(backup_rel),
                    displace_to: Some(transaction_rel(mod_id, op_index)),
                    place_sha256: operation.previous_sha256.clone(),
                    place_bytes: Some(backup_meta.len()),
                    previous_sha256: operation.sha256.clone(),
                    previous_bytes: Some(meta.len()),
                });
            }
            InstalledKind::Deleted => {
                let backup_rel = operation
                    .backup
                    .clone()
                    .ok_or_else(|| "the recorded backup path is missing".to_owned())?;
                let backup_abs = mods_file(project, &backup_rel)?;
                if current.is_some() {
                    return Err(format!(
                        "the file was recreated after the mod was installed: {}",
                        operation.path
                    ));
                }
                let backup_meta = fs::symlink_metadata(&backup_abs)
                    .map_err(|_| format!("the backup is missing: {}", operation.path))?;
                if !backup_meta.is_file() {
                    return Err(format!("the backup is not a file: {}", operation.path));
                }
                if let Some(expected) = &operation.previous_sha256
                    && !sha256_file(&backup_abs)
                        .map(|actual| actual.eq_ignore_ascii_case(expected))
                        .unwrap_or(false)
                {
                    return Err(format!("the backup is damaged: {}", operation.path));
                }
                pending_ops.push(PendingOp {
                    destination: operation.path.clone(),
                    place_from: Some(backup_rel),
                    displace_to: None,
                    place_sha256: operation.previous_sha256.clone(),
                    place_bytes: Some(backup_meta.len()),
                    previous_sha256: None,
                    previous_bytes: None,
                });
            }
        }
    }
    ensure_mods_dirs(project, None)?;
    let pending = PendingTransaction {
        version: PENDING_VERSION,
        kind: TransactionKind::Remove,
        mod_id: mod_id.to_owned(),
        mod_name: installed.name.clone(),
        ops: pending_ops,
    };
    write_pending(project, &pending)?;
    let cancel = CancelToken::default();
    let mut no_progress = |_done: usize, _total: usize| {};
    if let Err(error) = apply_pending_ops(project, &pending.ops, &cancel, &mut no_progress) {
        let rollback = rollback_remove(project, mod_id, &pending.ops);
        if rollback.is_ok() {
            let _ = remove_pending(project);
        }
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback_error) => format!("{error}; rollback failed: {rollback_error}"),
        });
    }
    let mut state = loaded;
    state.mods.remove(index);
    let state_to_save = ModsState {
        version: STATE_VERSION,
        mods: state.mods,
    };
    if let Err(error) = save_state(project, &state_to_save) {
        let rollback = rollback_remove(project, mod_id, &pending.ops);
        if rollback.is_ok() {
            let _ = remove_pending(project);
        }
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback_error) => format!("{error}; rollback failed: {rollback_error}"),
        });
    }
    let _ = remove_pending(project);
    let _ = remove_store_dir(project, &format!("backups/{mod_id}"));
    let _ = remove_store_dir(project, &format!("transactions/{mod_id}"));
    Ok(installed)
}

/// Resolves an interrupted transaction before exposing state to the UI.
fn recover_pending(project: &dyn ModTarget) -> Result<bool, String> {
    let pending: Option<PendingTransaction> = read_json(&pending_path(project))?;
    let Some(pending) = pending else {
        return Ok(false);
    };
    if pending.version != PENDING_VERSION {
        return Err(format!(
            "unsupported pending mods transaction version: {}",
            pending.version
        ));
    }
    let state = load_state_raw(project)?;
    let present = state
        .mods
        .iter()
        .any(|installed| installed.id == pending.mod_id);
    let committed = match pending.kind {
        TransactionKind::Install => present,
        TransactionKind::Remove => !present,
    };
    if committed {
        match pending.kind {
            TransactionKind::Install => {
                remove_store_dir(project, &format!("staging/{}", pending.mod_id))?;
            }
            TransactionKind::Remove => {
                remove_store_dir(project, &format!("backups/{}", pending.mod_id))?;
                remove_store_dir(project, &format!("transactions/{}", pending.mod_id))?;
            }
        }
    } else {
        match pending.kind {
            TransactionKind::Install => {
                rollback_install(project, &pending.mod_id, &pending.ops)?;
            }
            TransactionKind::Remove => {
                rollback_remove(project, &pending.mod_id, &pending.ops)?;
            }
        }
    }
    remove_pending(project)?;
    Ok(true)
}

fn cleanup_orphan_stores(project: &dyn ModTarget) {
    for folder in ["staging", "transactions"] {
        let directory = mods_root(project).join(folder);
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let _ = remove_store_dir(project, &format!("{folder}/{name}"));
        }
    }
}

/// Loads installed mods and resolves any interrupted transaction first.
pub(crate) fn load_mods(project: &dyn ModTarget) -> Result<LoadedMods, String> {
    let recovered = recover_pending(project)?;
    cleanup_orphan_stores(project);
    let state = load_state_raw(project)?;
    Ok(LoadedMods {
        mods: state.mods,
        recovered,
    })
}

/// Returns the first later mod that touched any of this mod's files.
pub(crate) fn later_conflict(mods: &[InstalledMod], index: usize) -> Option<(String, String)> {
    let installed = mods.get(index)?;
    for later in &mods[index + 1..] {
        for op in &installed.operations {
            if let Some(other) = later
                .operations
                .iter()
                .find(|other| other.path.eq_ignore_ascii_case(&op.path))
            {
                return Some((later.name.clone(), other.path.clone()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tempfile::tempdir;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package_file(dir: &Path, name: &str, files: &[(&str, &[u8])], assembly: &str) -> PathBuf {
        let path = dir.join(name);
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (entry, bytes) in files {
            writer.start_file(*entry, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("assembly.xml", options).unwrap();
        writer.write_all(assembly.as_bytes()).unwrap();
        fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
        path
    }

    fn assembly(ops: &str) -> String {
        format!(
            r#"<package version="4.0" target="GTAIV">
  <metadata><name>Test Mod</name><version>1.0</version><author>tester</author></metadata>
  <content>{ops}</content>
</package>"#
        )
    }

    fn test_project() -> (tempfile::TempDir, Project) {
        let temp = tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        fs::create_dir_all(project.root.join("common/data")).unwrap();
        fs::write(project.root.join("common/data/replaced.bin"), b"old").unwrap();
        fs::write(project.root.join("common/old.bin"), b"remove me").unwrap();
        (temp, project)
    }

    #[test]
    fn install_and_remove_round_trip_adds_replaces_and_deletes() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[
                ("content/new.dat", b"new file"),
                ("content/replaced.bin", b"new replacement"),
            ],
            &assembly(
                r#"<add source="content/new.dat" destination="common/new.dat"/>
                   <replace source="content/replaced.bin" destination="common/data/replaced.bin"/>
                   <delete destination="common/old.bin"/>"#,
            ),
        );
        let package = oiv::read_package(&path).unwrap();
        let preview = preview(&project, &package, &[]).unwrap();
        assert_eq!(
            (preview.added, preview.replaced, preview.deleted),
            (1, 1, 1)
        );
        let mut progress = |_done: usize, _total: usize| {};
        let installed =
            install(&project, &package, &CancelToken::default(), &mut progress).unwrap();
        assert_eq!(installed.operations.len(), 3);
        assert_eq!(
            fs::read(project.root.join("common/new.dat")).unwrap(),
            b"new file"
        );
        assert_eq!(
            fs::read(project.root.join("common/data/replaced.bin")).unwrap(),
            b"new replacement"
        );
        assert!(!project.root.join("common/old.bin").exists());
        let loaded = load_mods(&project).unwrap();
        assert_eq!(loaded.mods.len(), 1);
        let backup = mods_file(&project, installed.operations[1].backup.as_ref().unwrap()).unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"old");

        let removed = remove(&project, &installed.id).unwrap();
        assert_eq!(removed.id, installed.id);
        assert_eq!(
            fs::read(project.root.join("common/data/replaced.bin")).unwrap(),
            b"old"
        );
        assert_eq!(
            fs::read(project.root.join("common/old.bin")).unwrap(),
            b"remove me"
        );
        assert!(!project.root.join("common/new.dat").exists());
        assert!(load_mods(&project).unwrap().mods.is_empty());
    }

    #[test]
    fn remove_refuses_manual_changes_and_later_mod_conflicts() {
        let (temp, project) = test_project();
        let first = package_file(
            temp.path(),
            "first.oiv",
            &[("content/new.dat", b"one")],
            &assembly(r#"<add source="content/new.dat" destination="common/new.dat"/>"#),
        );
        let first = oiv::read_package(&first).unwrap();
        let mut progress = |_done: usize, _total: usize| {};
        let installed = install(&project, &first, &CancelToken::default(), &mut progress).unwrap();
        fs::write(project.root.join("common/new.dat"), b"manual").unwrap();
        assert!(
            remove(&project, &installed.id)
                .unwrap_err()
                .contains("changed after install")
        );
        assert!(
            !mods_root(&project)
                .join(format!("transactions/{}", installed.id))
                .exists()
        );
        assert!(!pending_path(&project).exists());
        fs::write(project.root.join("common/new.dat"), b"one").unwrap();

        let second = package_file(
            temp.path(),
            "second.oiv",
            &[("content/replaced.bin", b"two")],
            &assembly(r#"<replace source="content/replaced.bin" destination="common/new.dat"/>"#),
        );
        let second = oiv::read_package(&second).unwrap();
        let preview = preview(&project, &second, std::slice::from_ref(&installed)).unwrap();
        assert_eq!(preview.conflicts, 1);
        let second = install(&project, &second, &CancelToken::default(), &mut progress).unwrap();
        let loaded = load_mods(&project).unwrap();
        assert!(later_conflict(&loaded.mods, 0).is_some());
        assert!(
            remove(&project, &installed.id)
                .unwrap_err()
                .contains("also changes")
        );
        remove(&project, &second.id).unwrap();
        remove(&project, &installed.id).unwrap();
        assert!(!project.root.join("common/new.dat").exists());
    }

    #[test]
    fn refuses_reserved_destinations_and_wrong_game_targets() {
        let (temp, project) = test_project();
        let unsafe_package = package_file(
            temp.path(),
            "bad.oiv",
            &[("s", b"x")],
            &assembly(r#"<add source="s" destination=".vice/mods/state.json"/>"#),
        );
        let package = oiv::read_package(&unsafe_package).unwrap();
        assert!(
            preview(&project, &package, &[])
                .unwrap_err()
                .contains("reserved")
        );
        let wrong_target = package_file(
            temp.path(),
            "wrong.oiv",
            &[("s", b"x")],
            r#"<package version="4.0" target="Five"><content>
                <add source="s" destination="common/new.dat"/>
            </content></package>"#,
        );
        let package = oiv::read_package(&wrong_target).unwrap();
        assert!(
            preview(&project, &package, &[])
                .unwrap_err()
                .contains("targets GTA V")
        );
    }

    #[test]
    fn folder_target_installs_and_removes_without_a_project() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("game");
        fs::create_dir_all(root.join("common")).unwrap();
        fs::write(root.join("common/replaced.bin"), b"old").unwrap();
        fs::write(root.join("common/old.bin"), b"remove me").unwrap();
        let folder = ModFolder::new(root.clone()).unwrap();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[
                ("content/new.dat", b"new file"),
                ("content/replaced.bin", b"new replacement"),
            ],
            &assembly(
                r#"<add source="content/new.dat" destination="common/new.dat"/>
                   <replace source="content/replaced.bin" destination="common/replaced.bin"/>
                   <delete destination="common/old.bin"/>"#,
            ),
        );
        let package = oiv::read_package(&path).unwrap();
        let summary = preview(&folder, &package, &[]).unwrap();
        assert_eq!(
            (summary.added, summary.replaced, summary.deleted),
            (1, 1, 1)
        );
        let mut progress = |_done: usize, _total: usize| {};
        let installed = install(&folder, &package, &CancelToken::default(), &mut progress).unwrap();
        assert_eq!(fs::read(root.join("common/new.dat")).unwrap(), b"new file");
        assert_eq!(
            fs::read(root.join("common/replaced.bin")).unwrap(),
            b"new replacement"
        );
        assert!(!root.join("common/old.bin").exists());
        assert_eq!(load_mods(&folder).unwrap().mods.len(), 1);

        let manifest = package_file(
            temp.path(),
            "manifest.oiv",
            &[("s", b"x")],
            &assembly(r#"<add source="s" destination="fake.vicepf"/>"#),
        );
        let manifest = oiv::read_package(&manifest).unwrap();
        assert!(
            preview(&folder, &manifest, &[])
                .unwrap_err()
                .contains("manifest")
        );

        remove(&folder, &installed.id).unwrap();
        assert_eq!(fs::read(root.join("common/replaced.bin")).unwrap(), b"old");
        assert_eq!(fs::read(root.join("common/old.bin")).unwrap(), b"remove me");
        assert!(!root.join("common/new.dat").exists());
        assert!(load_mods(&folder).unwrap().mods.is_empty());
    }

    #[test]
    fn recovery_rolls_back_an_uncommitted_install() {
        let (_temp, project) = test_project();
        let original = project.root.join("common/data/replaced.bin");
        let backup = mods_root(&project).join("backups/mod-1/0");
        let staging = mods_root(&project).join("staging/mod-1/0");
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::create_dir_all(staging.parent().unwrap()).unwrap();
        fs::rename(&original, &backup).unwrap();
        fs::write(&original, b"partial").unwrap();
        fs::write(&staging, b"unused").unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Install,
                mod_id: "mod-1".into(),
                mod_name: "Test Mod".into(),
                ops: vec![PendingOp {
                    destination: "common/data/replaced.bin".into(),
                    place_from: Some("staging/mod-1/0".into()),
                    displace_to: Some("backups/mod-1/0".into()),
                    place_sha256: Some(hex(&Sha256::digest(b"partial"))),
                    place_bytes: Some(7),
                    previous_sha256: None,
                    previous_bytes: None,
                }],
            },
            None,
        )
        .unwrap();
        let loaded = load_mods(&project).unwrap();
        assert!(loaded.recovered);
        assert_eq!(fs::read(&original).unwrap(), b"old");
        assert!(!pending_path(&project).exists());
        assert!(!backup.exists());
    }

    #[test]
    fn recovery_cleans_a_committed_install() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("s", b"x")],
            &assembly(r#"<add source="s" destination="common/new.dat"/>"#),
        );
        let package = oiv::read_package(&path).unwrap();
        let mut progress = |_done: usize, _total: usize| {};
        let installed =
            install(&project, &package, &CancelToken::default(), &mut progress).unwrap();
        let staging = mods_root(&project).join(format!("staging/{}", installed.id));
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("leftover"), b"x").unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Install,
                mod_id: installed.id.clone(),
                mod_name: "Test Mod".into(),
                ops: vec![],
            },
            None,
        )
        .unwrap();
        let loaded = load_mods(&project).unwrap();
        assert!(loaded.recovered);
        assert_eq!(loaded.mods.len(), 1);
        assert!(!staging.exists());
        assert!(!pending_path(&project).exists());
    }

    #[test]
    fn recovery_rolls_back_an_uncommitted_remove() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("content/replaced.bin", b"new")],
            &assembly(
                r#"<replace source="content/replaced.bin" destination="common/data/replaced.bin"/>"#,
            ),
        );
        let package = oiv::read_package(&path).unwrap();
        let mut progress = |_done: usize, _total: usize| {};
        let installed =
            install(&project, &package, &CancelToken::default(), &mut progress).unwrap();
        let dest = project.root.join("common/data/replaced.bin");
        let backup = mods_file(&project, installed.operations[0].backup.as_ref().unwrap()).unwrap();
        let txn = mods_root(&project).join(format!("transactions/{}/0", installed.id));
        fs::create_dir_all(txn.parent().unwrap()).unwrap();
        fs::rename(&dest, &txn).unwrap();
        fs::rename(&backup, &dest).unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Remove,
                mod_id: installed.id.clone(),
                mod_name: "Test Mod".into(),
                ops: vec![PendingOp {
                    destination: "common/data/replaced.bin".into(),
                    place_from: Some(installed.operations[0].backup.clone().unwrap()),
                    displace_to: Some(format!("transactions/{}/0", installed.id)),
                    place_sha256: Some(hex(&Sha256::digest(b"old"))),
                    place_bytes: Some(3),
                    previous_sha256: None,
                    previous_bytes: None,
                }],
            },
            None,
        )
        .unwrap();
        let loaded = load_mods(&project).unwrap();
        assert!(loaded.recovered);
        assert_eq!(loaded.mods.len(), 1);
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        assert!(!txn.exists());
    }

    #[test]
    fn failed_staging_cleans_stores_and_leaves_no_transaction_folder() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("s", b"payload")],
            &assembly(r#"<add source="s" destination="common/new.dat"/>"#),
        );
        let mut package = oiv::read_package(&path).unwrap();
        package.operations[0].source.as_mut().unwrap().size = 999;
        let error =
            install(&project, &package, &CancelToken::default(), &mut |_, _| {}).unwrap_err();
        assert!(error.contains("changed while installing"), "{error}");
        assert!(!project.root.join("common/new.dat").exists());
        for folder in ["staging", "backups", "transactions"] {
            let directory = mods_root(&project).join(folder);
            if directory.exists() {
                assert_eq!(
                    fs::read_dir(&directory).unwrap().count(),
                    0,
                    "{folder} should be empty after cleanup"
                );
            }
        }
    }

    #[test]
    fn install_refuses_a_package_changed_after_review() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("s", b"payload")],
            &assembly(r#"<add source="s" destination="common/new.dat"/>"#),
        );
        let package = oiv::read_package(&path).unwrap();
        fs::write(&path, b"replaced after review").unwrap();
        let error =
            install(&project, &package, &CancelToken::default(), &mut |_, _| {}).unwrap_err();
        assert!(error.contains("changed since it was reviewed"), "{error}");
        assert!(!project.root.join("common/new.dat").exists());
        assert!(!mods_root(&project).exists());
    }

    #[test]
    fn corrupt_primary_state_does_not_destroy_the_valid_backup() {
        let (temp, project) = test_project();
        let first = package_file(
            temp.path(),
            "first.oiv",
            &[("a", b"one")],
            &assembly(r#"<add source="a" destination="common/first.dat"/>"#),
        );
        let second = package_file(
            temp.path(),
            "second.oiv",
            &[("b", b"two")],
            &assembly(r#"<add source="b" destination="common/second.dat"/>"#),
        );
        let third = package_file(
            temp.path(),
            "third.oiv",
            &[("c", b"three")],
            &assembly(r#"<add source="c" destination="common/third.dat"/>"#),
        );
        let mut progress = |_done: usize, _total: usize| {};
        install(
            &project,
            &oiv::read_package(&first).unwrap(),
            &CancelToken::default(),
            &mut progress,
        )
        .unwrap();
        install(
            &project,
            &oiv::read_package(&second).unwrap(),
            &CancelToken::default(),
            &mut progress,
        )
        .unwrap();
        fs::write(state_path(&project), b"{not json").unwrap();
        let loaded = load_mods(&project).unwrap();
        assert_eq!(loaded.mods.len(), 1);
        assert_eq!(loaded.mods[0].operations[0].path, "common/first.dat");

        install(
            &project,
            &oiv::read_package(&third).unwrap(),
            &CancelToken::default(),
            &mut progress,
        )
        .unwrap();
        let backup = read_json::<ModsState>(&state_backup_path(&project))
            .unwrap()
            .expect("the previous valid state backup");
        assert_eq!(backup.mods.len(), 1);
        assert_eq!(backup.mods[0].operations[0].path, "common/first.dat");
        fs::write(state_path(&project), b"{still broken").unwrap();
        let loaded = load_mods(&project).unwrap();
        assert_eq!(loaded.mods.len(), 1);
        assert_eq!(loaded.mods[0].operations[0].path, "common/first.dat");
    }

    #[test]
    fn load_cleans_orphan_staging_and_transaction_folders() {
        let (_temp, project) = test_project();
        let staging = mods_root(&project).join("staging/orphan/crash.bin");
        let transaction = mods_root(&project).join("transactions/orphan/0");
        fs::create_dir_all(staging.parent().unwrap()).unwrap();
        fs::create_dir_all(transaction.parent().unwrap()).unwrap();
        fs::write(&staging, b"partial").unwrap();
        fs::write(&transaction, b"partial").unwrap();
        let loaded = load_mods(&project).unwrap();
        assert!(loaded.mods.is_empty());
        assert!(!staging.parent().unwrap().exists());
        assert!(!transaction.parent().unwrap().exists());
    }

    #[test]
    fn tampered_store_paths_cannot_escape_the_mod_folder() {
        let (temp, project) = test_project();
        assert!(safe_mods_path("..\\outside").is_err());
        assert!(safe_mods_path("C:/outside").is_err());
        assert!(safe_mods_path("staging/../outside").is_err());
        assert!(safe_mods_path("state.json").is_err());
        assert!(safe_mods_path("backups").is_err());
        assert!(safe_mods_path("pending.json").is_err());
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("s", b"new")],
            &assembly(r#"<replace source="s" destination="common/data/replaced.bin"/>"#),
        );
        let mut progress = |_done: usize, _total: usize| {};
        let installed = install(
            &project,
            &oiv::read_package(&path).unwrap(),
            &CancelToken::default(),
            &mut progress,
        )
        .unwrap();
        let outside = project.root.join("outside.bin");
        fs::write(&outside, b"outside").unwrap();
        for tampered in ["..\\..\\outside.bin", "state.json", "backups"] {
            let mut state = read_json::<ModsState>(&state_path(&project))
                .unwrap()
                .unwrap();
            state.mods[0].operations[0].backup = Some(tampered.into());
            write_json_atomic(&state_path(&project), &state, None).unwrap();
            let error = remove(&project, &installed.id).unwrap_err();
            assert!(error.contains("mod store path is invalid"), "{error}");
        }
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        assert_eq!(
            fs::read(project.root.join("common/data/replaced.bin")).unwrap(),
            b"new"
        );
        assert!(!pending_path(&project).exists());
    }

    #[test]
    fn recovery_refuses_to_overwrite_a_file_changed_after_a_crash() {
        let (_temp, project) = test_project();
        let original = project.root.join("common/data/replaced.bin");
        let backup = mods_root(&project).join("backups/mod-1/0");
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::rename(&original, &backup).unwrap();
        fs::write(&original, b"manual edit").unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Install,
                mod_id: "mod-1".into(),
                mod_name: "Test Mod".into(),
                ops: vec![PendingOp {
                    destination: "common/data/replaced.bin".into(),
                    place_from: Some("staging/mod-1/0".into()),
                    displace_to: Some("backups/mod-1/0".into()),
                    place_sha256: Some(hex(&Sha256::digest(b"staged"))),
                    place_bytes: Some(6),
                    previous_sha256: Some(hex(&Sha256::digest(b"old"))),
                    previous_bytes: Some(3),
                }],
            },
            None,
        )
        .unwrap();
        let error = load_mods(&project).unwrap_err();
        assert!(error.contains("changed during rollback"), "{error}");
        assert_eq!(fs::read(&original).unwrap(), b"manual edit");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        assert!(pending_path(&project).exists());
    }

    #[test]
    fn recovery_refuses_to_remove_a_recreated_deleted_file() {
        let (_temp, project) = test_project();
        let original = project.root.join("common/old.bin");
        let backup = mods_root(&project).join("backups/mod-1/1");
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::rename(&original, &backup).unwrap();
        fs::write(&original, b"recreated").unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Install,
                mod_id: "mod-1".into(),
                mod_name: "Test Mod".into(),
                ops: vec![PendingOp {
                    destination: "common/old.bin".into(),
                    place_from: None,
                    displace_to: Some("backups/mod-1/1".into()),
                    place_sha256: None,
                    place_bytes: None,
                    previous_sha256: Some(hex(&Sha256::digest(b"remove me"))),
                    previous_bytes: Some(9),
                }],
            },
            None,
        )
        .unwrap();
        let error = load_mods(&project).unwrap_err();
        assert!(error.contains("changed during rollback"), "{error}");
        assert_eq!(fs::read(&original).unwrap(), b"recreated");
        assert_eq!(fs::read(&backup).unwrap(), b"remove me");
        assert!(pending_path(&project).exists());
    }

    #[test]
    fn recovery_of_remove_refuses_a_file_changed_after_a_crash() {
        let (temp, project) = test_project();
        let path = package_file(
            temp.path(),
            "mod.oiv",
            &[("s", b"new")],
            &assembly(r#"<replace source="s" destination="common/data/replaced.bin"/>"#),
        );
        let mut progress = |_done: usize, _total: usize| {};
        let installed = install(
            &project,
            &oiv::read_package(&path).unwrap(),
            &CancelToken::default(),
            &mut progress,
        )
        .unwrap();
        let dest = project.root.join("common/data/replaced.bin");
        let backup_rel = installed.operations[0].backup.clone().unwrap();
        let backup = mods_file(&project, &backup_rel).unwrap();
        let txn_rel = format!("transactions/{}/0", installed.id);
        let txn = mods_root(&project).join(&txn_rel);
        fs::create_dir_all(txn.parent().unwrap()).unwrap();
        fs::rename(&dest, &txn).unwrap();
        fs::rename(&backup, &dest).unwrap();
        fs::write(&dest, b"manual edit").unwrap();
        write_json_atomic(
            &pending_path(&project),
            &PendingTransaction {
                version: PENDING_VERSION,
                kind: TransactionKind::Remove,
                mod_id: installed.id.clone(),
                mod_name: "Test Mod".into(),
                ops: vec![PendingOp {
                    destination: "common/data/replaced.bin".into(),
                    place_from: Some(backup_rel),
                    displace_to: Some(txn_rel),
                    place_sha256: Some(hex(&Sha256::digest(b"old"))),
                    place_bytes: Some(3),
                    previous_sha256: Some(hex(&Sha256::digest(b"new"))),
                    previous_bytes: Some(3),
                }],
            },
            None,
        )
        .unwrap();
        let error = load_mods(&project).unwrap_err();
        assert!(error.contains("changed during rollback"), "{error}");
        assert_eq!(fs::read(&dest).unwrap(), b"manual edit");
        assert_eq!(fs::read(&txn).unwrap(), b"new");
        assert!(pending_path(&project).exists());
    }
}
