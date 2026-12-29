mod feedback;
use crate::battle_eye::{self, BattlEyeState};
use crate::browser::{Browser, Checksum, Directory};
use crate::conflicts::{self, ConflictState, ConflictView};
use crate::dead_hand;
use crate::editor::Editor;
use crate::game_keys;
use crate::hashgen::{Algorithm as HashAlgorithm, Format as HashFormat, HashGenerator};
use crate::heat;
use crate::hex::{self, CHUNK_BYTES, Chunk, HexView, LOOKAHEAD_ROWS, ROW_BYTES};
use crate::i18n::{self, Language, t, tf};
use crate::model_view::ModelPreview;
use crate::new_project::{self, NewProjectDialog, NewProjectRow};
use crate::rdr::{self, RdrBody};
use crate::recovery;
use crate::report::{ChecksumReport, MAX_MANIFEST_BYTES, ReportRow, compare, parse_manifest};
use crate::rpf::{self, RpfError, RpfHeader, RpfSurface};
use crate::scheduler::{CancelToken, Priority, Scheduler, SchedulerConfig, auto_max_running};
use crate::search::{self, ProjectSearch, SearchHit, SearchIndex, SearchScope};
use crate::texture::{self, DdsHeader, PreviewFailure, TexturePreview};
use crate::wdr::{self, WddMetadata, WdrMetadata};
use crate::worker_pool::WorkerPool;
use crate::wtd::{self, WtdError, WtdHeader, WtdSurface};
use crate::ytd::{self, YtdDictionary, YtdError, YtdSurface};
pub(crate) use feedback::read_reason;
use feedback::storage_write_error;
pub(crate) use feedback::{Feedback, Recovery};
use gpui_kit::{
    component::input::{InputEvent, InputState, TextareaState},
    *,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use vice_core::{
    EntryKind, Game, MAX_BACKGROUND_JOBS, Preferences, Project, Recent, ResourceHeader,
    SettingsStore, parse_resource_header,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Home,
    Workspace,
    Mods,
    Projects,
    Settings,
}

/// A UI surface the debug menu can jump to or preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugTarget {
    Home,
    Projects,
    Settings,
    Assets,
    Search,
    HashGen,
    Report,
    Editor,
    Hex,
    Archive,
    Ytd,
    Wtd,
    Texture,
    NewProject,
    About,
    Sponsor,
    Unlock,
    ErrorBanner,
    ErrorOpenProject,
    ErrorCreateProject,
    ErrorRefreshAssets,
    StatusMessage,
    BattlEye,
    Recovery,
    GameGuard,
    BustedNotice,
    CrimeReport,
    ToggleFrame,
}

impl DebugTarget {
    pub const ALL: [Self; 28] = [
        Self::Home,
        Self::Projects,
        Self::Settings,
        Self::Assets,
        Self::Search,
        Self::HashGen,
        Self::Report,
        Self::Editor,
        Self::Hex,
        Self::Archive,
        Self::Ytd,
        Self::Wtd,
        Self::Texture,
        Self::NewProject,
        Self::About,
        Self::Sponsor,
        Self::Unlock,
        Self::ErrorBanner,
        Self::ErrorOpenProject,
        Self::ErrorCreateProject,
        Self::ErrorRefreshAssets,
        Self::StatusMessage,
        Self::BattlEye,
        Self::Recovery,
        Self::GameGuard,
        Self::BustedNotice,
        Self::CrimeReport,
        Self::ToggleFrame,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Home => "nav.home",
            Self::Projects => "nav.projects",
            Self::Settings => "nav.settings",
            Self::Assets => "nav.workspace",
            Self::Search => "debug.search",
            Self::HashGen => "hashgen.title",
            Self::Report => "report.open",
            Self::Editor => "debug.editor",
            Self::Hex => "debug.hex",
            Self::Archive => "rpf.title",
            Self::Ytd => "debug.ytd",
            Self::Wtd => "debug.wtd",
            Self::Texture => "debug.texture",
            Self::NewProject => "debug.new_project",
            Self::About => "about.title",
            Self::Sponsor => "sponsor.title",
            Self::Unlock => "debug.unlock",
            Self::ErrorBanner => "debug.error",
            Self::ErrorOpenProject => "debug.error_open",
            Self::ErrorCreateProject => "debug.error_create",
            Self::ErrorRefreshAssets => "debug.error_refresh",
            Self::StatusMessage => "debug.status_message",
            Self::BattlEye => "debug.battleye",
            Self::Recovery => "debug.recovery",
            Self::GameGuard => "debug.game_guard",
            Self::BustedNotice => "debug.busted",
            Self::CrimeReport => "debug.crime_report",
            Self::ToggleFrame => "debug.frame",
        }
    }

    /// Why a disabled row is disabled. Enabled rows show no hint.
    pub fn hint_key(self) -> Option<&'static str> {
        match self {
            Self::Home
            | Self::Projects
            | Self::Settings
            | Self::NewProject
            | Self::About
            | Self::Sponsor
            | Self::Unlock
            | Self::ErrorBanner
            | Self::ErrorOpenProject
            | Self::ErrorCreateProject
            | Self::ErrorRefreshAssets
            | Self::StatusMessage
            | Self::GameGuard
            | Self::BustedNotice
            | Self::CrimeReport
            | Self::ToggleFrame => None,
            Self::Assets
            | Self::Search
            | Self::HashGen
            | Self::Report
            | Self::BattlEye
            | Self::Recovery => Some("debug.needs_project"),
            Self::Editor => Some("debug.needs_tabs"),
            Self::Hex => Some("debug.needs_file"),
            Self::Archive | Self::Ytd | Self::Wtd | Self::Texture => {
                Some("debug.needs_matching_file")
            }
        }
    }

    pub fn enabled(self, shell: &Shell, cx: &App) -> bool {
        let project = shell.project.is_some();
        match self {
            Self::Assets
            | Self::Search
            | Self::HashGen
            | Self::Report
            | Self::BattlEye
            | Self::Recovery => project,
            Self::Editor => shell
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).has_tabs()),
            Self::Hex => project && selected_file(shell).is_some(),
            Self::Archive => project && selected_extension(shell, "rpf"),
            Self::Ytd => project && selected_extension(shell, "ytd"),
            Self::Wtd => project && selected_extension(shell, "wtd"),
            Self::Texture => project && selected_extension(shell, "dds"),
            _ => true,
        }
    }

    pub fn is_current(self, shell: &Shell, cx: &App) -> bool {
        match self {
            Self::Home => shell.page == Page::Home,
            Self::Projects => shell.page == Page::Projects,
            Self::Settings => shell.page == Page::Settings,
            Self::Assets => {
                shell.page == Page::Workspace
                    && shell.project.is_some()
                    && !shell.show_editor
                    && shell.search.is_none()
                    && shell.report.is_none()
                    && shell.hex.is_none()
                    && shell.rpf.is_none()
                    && shell.ytd.is_none()
                    && shell.wtd.is_none()
                    && shell.texture_preview.is_none()
                    && shell.hashgen.is_none()
            }
            Self::Search => shell.search.is_some(),
            Self::HashGen => shell.hashgen.is_some(),
            Self::Report => shell.report.is_some(),
            Self::Editor => {
                shell.show_editor
                    && shell
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.read(cx).has_tabs())
            }
            Self::Hex => shell.hex.is_some(),
            Self::Archive => shell.rpf.is_some(),
            Self::Ytd => shell.ytd.is_some(),
            Self::Wtd => shell.wtd.is_some(),
            Self::Texture => shell.texture_preview.is_some(),
            Self::BattlEye => shell.debug_battleye,
            Self::Recovery => shell.debug_recovery,
            Self::GameGuard => shell.debug_game_block,
            Self::BustedNotice => shell.debug_busted,
            Self::CrimeReport => shell.crime_reported,
            Self::ToggleFrame => shell.ui_debug,
            _ => false,
        }
    }

    pub fn activate(self, shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
        match self {
            Self::Home => {
                shell.page = Page::Home;
                shell.show_editor = false;
            }
            Self::Projects => shell.page = Page::Projects,
            Self::Settings => shell.page = Page::Settings,
            Self::Assets => shell.show_assets(window, cx),
            Self::Search => shell.open_search(window, cx),
            Self::HashGen => shell.open_hash_generator(window, cx),
            Self::Report => shell.report_folder(shell.browser.current.clone(), window, cx),
            Self::Editor => {
                shell.page = Page::Workspace;
                if let Some(editor) = &shell.editor
                    && editor.read(cx).has_tabs()
                {
                    shell.show_editor = true;
                    shell.compact_pane = CompactPane::Content;
                    editor.update(cx, |editor, cx| editor.focus_active(window, cx));
                }
            }
            Self::Hex => {
                if let Some(entry) = selected_file(shell) {
                    let path = entry.relative.clone();
                    shell.open_hex(path, window, cx);
                }
            }
            Self::Archive => shell.open_archive(window, cx),
            Self::Ytd => shell.open_ytd(window, cx),
            Self::Wtd => shell.open_wtd(window, cx),
            Self::Texture => shell.open_texture_preview(window, cx),
            Self::NewProject => shell.pick(true, window, cx),
            Self::About => shell.open_about(window, cx),
            Self::Sponsor => shell.open_sponsor(window, cx),
            Self::Unlock => {
                shell.unlock_prompt = true;
                shell.unlock_prompt_dont_ask = false;
                shell.unlock_focus_pending = true;
            }
            Self::ErrorBanner => {
                shell.feedback = Feedback::Error {
                    message: t("debug.error_sample"),
                    recovery: Recovery::Dismiss,
                }
            }
            Self::ErrorOpenProject => {
                shell.feedback = Feedback::Error {
                    message: t("debug.error_sample"),
                    recovery: Recovery::OpenProject { missing: None },
                }
            }
            Self::ErrorCreateProject => {
                shell.feedback = Feedback::Error {
                    message: t("debug.error_sample"),
                    recovery: Recovery::CreateProject,
                }
            }
            Self::ErrorRefreshAssets => {
                shell.feedback = Feedback::Error {
                    message: t("debug.error_sample"),
                    recovery: Recovery::RefreshAssets,
                }
            }
            Self::StatusMessage => shell.feedback = Feedback::Status("debug.status_sample"),
            Self::BattlEye => {
                shell.page = Page::Workspace;
                shell.debug_battleye = true;
                shell.battle_eye_dismissed = false;
            }
            Self::Recovery => {
                shell.page = Page::Workspace;
                shell.debug_recovery = true;
            }
            Self::GameGuard => shell.debug_game_block = true,
            Self::BustedNotice => shell.debug_busted = true,
            Self::CrimeReport => {
                shell.debug_busted = true;
                shell.crime_reported = true;
                shell.crime_stars = 6;
            }
            Self::ToggleFrame => shell.toggle_ui_debug(cx),
        }
        cx.notify();
    }
}

fn selected_file(shell: &Shell) -> Option<&vice_core::Entry> {
    shell
        .browser
        .selection()
        .filter(|entry| entry.kind == EntryKind::File)
}

fn selected_extension(shell: &Shell, extension: &str) -> bool {
    selected_file(shell)
        .and_then(|entry| entry.relative.extension())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompactPane {
    Content,
    Tree,
    Inspector,
}

/// The rename, new-folder, or dictionary-texture name prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilePromptKind {
    Rename,
    NewFolder,
    TextureName,
    TextureRename,
}

pub(crate) struct FilePrompt {
    pub kind: FilePromptKind,
    /// The entry being renamed, if any.
    pub target: Option<PathBuf>,
    /// Folder that receives a new folder.
    pub parent: PathBuf,
    pub input: Entity<InputState>,
    pub error: Option<String>,
    texture: Option<PendingTextureAdd>,
    texture_rename: Option<PendingTextureRename>,
    _events: Subscription,
}

/// A DDS waiting for the user to confirm its dictionary name.
#[derive(Clone)]
struct PendingTextureAdd {
    path: PathBuf,
    id: u64,
    kind: DictionaryKind,
    dds: PathBuf,
}

/// A WTD texture waiting for a new name.
#[derive(Clone)]
struct PendingTextureRename {
    path: PathBuf,
    id: u64,
    index: usize,
    old_name: String,
}

pub(crate) enum DeleteTarget {
    Project(PathBuf),
    Archive {
        archive: PathBuf,
        entry: usize,
    },
    Texture {
        path: PathBuf,
        id: u64,
        index: usize,
        name: String,
    },
}

/// A delete confirmation for one project entry or archive entry.
pub(crate) struct DeleteEntryPrompt {
    pub target: DeleteTarget,
    pub name: String,
    pub is_dir: bool,
}

pub struct AssetFilterInput {
    pub input: Entity<InputState>,
    _events: Subscription,
}

/// The pasted reference SHA-256. It stays while the user checks several files.
pub struct ReferenceInput {
    pub input: Entity<InputState>,
    _events: Subscription,
}

/// Headers parsed from the selected file's first bytes.
pub struct FileHeaders {
    pub resource: Option<ResourceHeader>,
    pub dds: Option<DdsHeader>,
    pub rpf: Option<RpfHeader>,
    pub wtd: Option<WtdHeader>,
    /// Metadata parsed from a GTA IV `.wdr`; `None` for other files.
    pub model: Option<Result<WdrMetadata, String>>,
    /// Metadata parsed from a GTA IV `.wdd`; `None` for other files.
    pub dictionary: Option<Result<WddMetadata, String>>,
    /// Header and decompressed body info for an RDR resource.
    pub rdr: Option<Result<RdrBody, String>>,
}

/// The selected file's headers, read when the selection changes. `result` is
/// `None` while the first bytes are being read.
pub struct HeaderState {
    pub path: PathBuf,
    pub result: Option<Result<FileHeaders, String>>,
}

enum ManifestLoad {
    TooLarge,
    NotUtf8,
    Read(std::io::Error),
}

enum YtdLoadError {
    TooLarge,
    Read(std::io::Error),
    Parse(YtdError),
}

pub(crate) enum RpfLoadError {
    Read(std::io::Error),
    TooLarge,
    NoKey,
    Parse(RpfError),
}

enum ArchiveIndexError {
    Cancelled,
    Walk(std::io::Error),
}

/// Bound the archive search index so a pathological project cannot exhaust
/// memory. The search view says when the cap was reached.
const MAX_ARCHIVE_SEARCH_ENTRIES: usize = 500_000;
/// A nested archive is read completely into memory.
const MAX_NESTED_BYTES: u64 = 256 * 1024 * 1024;
/// Prevent pathological chains of archives inside archives.
const MAX_NESTED_LEVELS: usize = 8;

/// Parses an archive stored inside another archive.
fn parse_archive_bytes(bytes: &[u8]) -> Result<rpf::RpfArchive, String> {
    let head = bytes
        .get(..20)
        .ok_or_else(|| "the nested archive is incomplete".to_owned())?;
    let header =
        rpf::parse_header(head).ok_or_else(|| "the nested archive is not an RPF".to_owned())?;
    if !rpf::is_readable(&header) {
        return Err("the nested archive is encrypted".into());
    }
    let length = rpf::toc_length(&header)
        .filter(|length| *length <= rpf::MAX_TOC_BYTES)
        .ok_or_else(|| "the nested archive is too large".to_owned())?;
    let length =
        usize::try_from(length).map_err(|_| "the nested archive is too large".to_owned())?;
    let toc = bytes
        .get(..length)
        .ok_or_else(|| "the nested archive is incomplete".to_owned())?;
    let debug = if header.version == rpf::RPF6_MAGIC && header.debug_offset != 0 {
        let start = usize::try_from(header.debug_offset)
            .map_err(|_| "the nested archive is too large".to_owned())?;
        bytes.get(start..).map(|debug| {
            let len = debug.len().min(rpf::MAX_RPF6_NAMES as usize);
            &debug[..len]
        })
    } else {
        None
    };
    rpf::parse_with_debug(toc, debug).map_err(|error| error.to_string())
}

enum ExtractError {
    Read(std::io::Error),
    Write(std::io::Error),
    Exists,
    TooLarge,
    Failed(String),
}

fn extract_error_text(error: ExtractError) -> String {
    tf("rpf.extract_failed", &[("reason", &extract_reason(error))])
}

/// A localized reason for a failed archive read, without a prefix.
fn extract_reason(error: ExtractError) -> String {
    match error {
        ExtractError::Read(error) | ExtractError::Write(error) => read_reason(&error),
        ExtractError::Exists => t("rpf.extract_exists"),
        ExtractError::TooLarge => t("rpf.extract_too_large"),
        ExtractError::Failed(reason) => reason_text(&reason),
    }
}

struct DecodedArchiveTexture {
    image: texture::DecodedTexture,
    textures: Vec<rpf::ArchiveTextureInfo>,
}

/// Decodes archive entry bytes as a texture. Entries without a telling
/// extension are recognised by their content header.
fn decode_archive_texture(
    extension: Option<&str>,
    bytes: &[u8],
    texture_index: usize,
) -> Result<DecodedArchiveTexture, String> {
    let kind = match extension {
        Some("dds") => "dds",
        Some("ytd") => "ytd",
        Some("wtd") => "wtd",
        Some(_) => return Err("unsupported texture".to_owned()),
        None if bytes.starts_with(b"DDS ") => "dds",
        None if bytes
            .get(..4)
            .is_some_and(|magic| u32::from_le_bytes(magic.try_into().unwrap()) == 0x0543_5352) =>
        {
            "wtd"
        }
        None if bytes.starts_with(b"RSC7") => "ytd",
        None => return Err("the entry is not a texture".to_owned()),
    };
    if kind == "dds" {
        return Ok(DecodedArchiveTexture {
            image: texture::decode_dds(bytes, 0)?,
            textures: Vec::new(),
        });
    }
    if kind == "ytd" {
        let dictionary = ytd::parse(bytes).map_err(|error| error.to_string())?;
        let textures = dictionary
            .textures
            .iter()
            .map(|texture| rpf::ArchiveTextureInfo {
                name: texture.name.clone(),
                width: texture.width,
                height: texture.height,
            })
            .collect();
        let image = ytd::decode_texture(&dictionary, texture_index)?;
        return Ok(DecodedArchiveTexture { image, textures });
    }
    let dictionary = wtd::parse(bytes).map_err(|error| error.to_string())?;
    let textures = dictionary
        .textures
        .iter()
        .map(|texture| rpf::ArchiveTextureInfo {
            name: texture.name.clone(),
            width: texture.width,
            height: texture.height,
        })
        .collect();
    let image = wtd::decode_texture(&dictionary, texture_index)?;
    Ok(DecodedArchiveTexture { image, textures })
}

/// Localizes the fixed reasons produced inside archive jobs. Unknown reasons
/// are format details and stay in their original wording.
pub(crate) fn reason_text(reason: &str) -> String {
    match reason {
        "cancelled" | "the extraction was cancelled" => t("error.cancelled"),
        "the entry data is incomplete" => t("rpf.reason_incomplete"),
        "the replacement file is too large" | "the file is too large" => t("rpf.reason_too_large"),
        "the archive changed while replacing" => t("rpf.reason_changed_replace"),
        "the archive changed while deleting" => t("rpf.reason_changed_delete"),
        "the rewritten archive did not verify" => t("rpf.reason_unverified"),
        "the resource data is too short"
        | "the resource data has an unexpected size"
        | "the stored resource size is too small" => t("rpf.reason_resource_size"),
        "the replacement is not an RSC7 resource file" => t("rpf.reason_resource_file"),
        "the resource body size does not match its header" => t("rpf.reason_resource_body"),
        "the resource version does not match its flags" => t("rpf.reason_resource_version"),
        "the resource is too large to replace yet" => t("rpf.reason_resource_too_large"),
        "the resource is too large to add yet" => t("rpf.reason_resource_add_too_large"),
        "a file with this name already exists" => t("texture.convert_exists"),
        "the file is not a DDS texture" => t("texture.reason_not_dds"),
        "the DDS header is invalid" => t("texture.reason_dds_header"),
        "this DDS format is not supported yet" => t("texture.reason_dds_format"),
        "cubemaps and volume textures cannot be converted yet" => t("texture.reason_dds_shape"),
        "the DDS mip data does not match its header" => t("texture.reason_dds_data"),
        "the DDS is too large" => t("texture.reason_dds_large"),
        "the texture name is too long" => t("texture.reason_name"),
        "the texture name is invalid" => t("texture.name_invalid"),
        "a texture with that name already exists" => t("texture.name_exists"),
        "a dictionary must keep at least one texture" => t("texture.last_texture"),
        "the texture is too large" => t("texture.reason_too_large"),
        "this DDS format is not supported in a WTD" => t("texture.reason_wtd_format"),
        "cube and volume textures cannot be replaced yet" => t("texture.reason_shape_replace"),
        "the dictionary changed while replacing" => t("texture.reason_changed"),
        "the backup file is not a VICE dictionary backup" => t("texture.reason_backup"),
        "the dictionary is too large" => t("texture.reason_dict_too_large"),
        "no matching textures" => t("texture.batch_no_match"),
        "the file is not a drawable" => t("props.model_not_drawable"),
        "the drawable is incomplete" => t("props.model_incomplete"),
        "this drawable uses LZX compression" => t("props.model_lzx"),
        "this drawable uses an unsupported compression codec" => t("props.model_unsupported_codec"),
        "the drawable is too large" => t("props.model_too_large"),
        "the drawable could not be decompressed" => t("props.model_deflate"),
        "local game keys are disabled" => t("rpf.key_disabled"),
        "the archive key was not found in a local game executable" => t("rpf.key_missing"),
        "this archive cannot be edited" => t("rpf.edit_unsupported"),
        "encrypted file data is not supported" => t("rpf.reason_encrypted_data"),
        "only .ytd resources can be rebuilt from a DDS" => t("rpf.reason_resource_dds"),
        "only .wtd resources can be rebuilt from a DDS" => t("rpf.reason_resource_wtd_dds"),
        "the nested archive is encrypted" => t("rpf.nested_encrypted"),
        "the nested archive is too large" => t("rpf.nested_too_large"),
        "the replacement is not an RSC5 resource file" => t("rpf.reason_resource_rsc5"),
        "this entry cannot be replaced" => t("rpf.reason_entry_type"),
        "the entry type does not match the replacement" => t("rpf.reason_entry_type"),
        "the conversion failed" => t("texture.reason_failed"),
        "the destination must differ from the source archive" => t("rpf.reason_same_path"),
        other if other.starts_with("too many files") || other.starts_with("too many folders") => {
            t("rpf.reason_too_many")
        }
        other
            if other.starts_with("cannot replace a file with a folder")
                || other.starts_with("cannot replace a folder with a file") =>
        {
            t("rpf.reason_import_type")
        }
        "the archive changed while importing" => t("rpf.reason_import_changed"),
        "the archive changed while editing" => t("rpf.reason_changed_nested"),
        "the selected file changed; try again" => t("rpf.reason_import_file_changed"),
        other if other.starts_with("links cannot be imported") => t("rpf.reason_import_links"),
        other
            if other.starts_with("choose a valid entry path")
                || other.starts_with("the entry name is not valid UTF-8")
                || other.starts_with("unsupported local file type") =>
        {
            t("rpf.reason_import_invalid")
        }
        "IMG3 archives cannot contain folders" => t("rpf.reason_import_img3_folders"),
        other if other.starts_with("the selection contains duplicate entry") => {
            t("rpf.reason_import_duplicate")
        }
        "the selection is too large" => t("rpf.reason_import_large"),
        "the folder tree is too deep" => t("rpf.reason_import_too_deep"),
        other => other.to_owned(),
    }
}

struct ArchiveImportScan {
    folders: Vec<String>,
    files: Vec<ArchiveImportFileInfo>,
    conflicts: usize,
    total_bytes: u64,
}

fn archive_import_file_conflict(
    archive: &rpf::RpfArchive,
    base_dir: usize,
    relative: &str,
) -> Result<Option<(bool, String)>, String> {
    let components: Vec<&str> = relative.split('/').collect();
    let mut parent = base_dir;
    for component in &components[..components.len().saturating_sub(1)] {
        let Some(index) = archive.entries.iter().position(|entry| {
            entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(component)
        }) else {
            return Ok(None);
        };
        if !archive.entries[index].is_dir() {
            return Err(format!("cannot replace a file with a folder: {relative}"));
        }
        parent = index;
    }
    let Some(name) = components.last() else {
        return Err("choose a valid entry path".into());
    };
    let Some(index) = archive
        .entries
        .iter()
        .position(|entry| entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(name))
    else {
        return Ok(None);
    };
    if archive.entries[index].is_dir() {
        return Err(format!("cannot replace a folder with a file: {relative}"));
    }
    Ok(Some((
        matches!(
            archive.entries[index].kind,
            rpf::RpfEntryKind::Resource { .. }
        ),
        archive.entries[index].name.clone(),
    )))
}

fn validate_archive_import_folder(
    archive: &rpf::RpfArchive,
    base_dir: usize,
    relative: &str,
) -> Result<(), String> {
    let mut parent = base_dir;
    for component in relative.split('/') {
        let Some(index) = archive.entries.iter().position(|entry| {
            entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(component)
        }) else {
            return Ok(());
        };
        if !archive.entries[index].is_dir() {
            return Err(format!("cannot replace a file with a folder: {relative}"));
        }
        parent = index;
    }
    Ok(())
}

fn collect_archive_import_file(
    source: &Path,
    relative: String,
    size: u64,
    archive: &rpf::RpfArchive,
    base_dir: usize,
    scan: &mut ArchiveImportScan,
    seen: &mut HashSet<String>,
) -> Result<(), String> {
    if scan.files.len() >= MAX_ARCHIVE_IMPORT_FILES {
        return Err("too many files to import".into());
    }
    if size > rpf::MAX_EXTRACT_BYTES {
        return Err("the file is too large".into());
    }
    if scan
        .total_bytes
        .checked_add(size)
        .is_none_or(|total| total > MAX_ARCHIVE_IMPORT_BYTES)
    {
        return Err("the selection is too large".into());
    }
    if !seen.insert(relative.to_ascii_lowercase()) {
        return Err(format!(
            "the selection contains duplicate entry: {relative}"
        ));
    }
    let conflict = archive_import_file_conflict(archive, base_dir, &relative)?;
    let (existing_resource, existing_name) = match conflict {
        Some((resource, name)) => {
            scan.conflicts += 1;
            (Some(resource), Some(name))
        }
        None => (None, None),
    };
    scan.total_bytes += size;
    scan.files.push(ArchiveImportFileInfo {
        source: source.to_owned(),
        relative,
        size,
        existing_resource,
        existing_name,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_archive_import_folder(
    source: &Path,
    relative: String,
    archive: &rpf::RpfArchive,
    base_dir: usize,
    scan: &mut ArchiveImportScan,
    seen: &mut HashSet<String>,
    depth: usize,
) -> Result<(), String> {
    if depth > 128 {
        return Err("the folder tree is too deep".into());
    }
    if scan.folders.len() >= MAX_ARCHIVE_IMPORT_FOLDERS {
        return Err("too many folders to import".into());
    }
    if !seen.insert(relative.to_ascii_lowercase()) {
        return Err(format!(
            "the selection contains duplicate entry: {relative}"
        ));
    }
    validate_archive_import_folder(archive, base_dir, &relative)?;
    scan.folders.push(relative.clone());
    let mut children = Vec::new();
    for entry in
        std::fs::read_dir(source).map_err(|error| format!("{}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| format!("{}: {error}", source.display()))?;
        children.push(entry.path());
    }
    children.sort_by_cached_key(|child| {
        child
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    });
    for child in children {
        let metadata = std::fs::symlink_metadata(&child)
            .map_err(|error| format!("{}: {error}", child.display()))?;
        if vice_core::is_link_path(&child, &metadata) {
            return Err(format!("links cannot be imported: {}", child.display()));
        }
        let Some(name) = child.file_name().and_then(|name| name.to_str()) else {
            return Err(format!(
                "the entry name is not valid UTF-8: {}",
                child.display()
            ));
        };
        if !rpf::valid_entry_name(name) {
            return Err(format!("choose a valid entry path: {relative}/{name}"));
        }
        let child_relative = format!("{relative}/{name}");
        if metadata.is_dir() {
            collect_archive_import_folder(
                &child,
                child_relative,
                archive,
                base_dir,
                scan,
                seen,
                depth + 1,
            )?;
        } else if metadata.is_file() {
            collect_archive_import_file(
                &child,
                child_relative,
                metadata.len(),
                archive,
                base_dir,
                scan,
                seen,
            )?;
        } else {
            return Err(format!("unsupported local file type: {}", child.display()));
        }
    }
    Ok(())
}

fn scan_archive_import(
    archive: &rpf::RpfArchive,
    base_dir: usize,
    paths: &[PathBuf],
) -> Result<ArchiveImportScan, String> {
    let mut scan = ArchiveImportScan {
        folders: Vec::new(),
        files: Vec::new(),
        conflicts: 0,
        total_bytes: 0,
    };
    let mut seen = HashSet::new();
    for path in paths {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if vice_core::is_link_path(path, &metadata) {
            return Err(format!("links cannot be imported: {}", path.display()));
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(format!(
                "the entry name is not valid UTF-8: {}",
                path.display()
            ));
        };
        if !rpf::valid_entry_name(name) {
            return Err(format!("choose a valid entry path: {name}"));
        }
        if metadata.is_dir() {
            if archive.header.version == rpf::IMG3_MAGIC {
                return Err("IMG3 archives cannot contain folders".into());
            }
            collect_archive_import_folder(
                path,
                name.to_owned(),
                archive,
                base_dir,
                &mut scan,
                &mut seen,
                0,
            )?;
        } else if metadata.is_file() {
            collect_archive_import_file(
                path,
                name.to_owned(),
                metadata.len(),
                archive,
                base_dir,
                &mut scan,
                &mut seen,
            )?;
        } else {
            return Err(format!("unsupported local file type: {}", path.display()));
        }
    }
    let file_paths: HashSet<String> = scan
        .files
        .iter()
        .map(|file| file.relative.to_ascii_lowercase())
        .collect();
    for file in &scan.files {
        let mut prefix = file.relative.to_ascii_lowercase();
        while let Some(index) = prefix.rfind('/') {
            prefix.truncate(index);
            if file_paths.contains(&prefix) {
                return Err(format!(
                    "cannot replace a file with a folder: {}",
                    file.relative
                ));
            }
        }
    }
    Ok(scan)
}

fn prepare_archive_resource_bytes(
    version: u32,
    target_name: &str,
    bytes: Vec<u8>,
) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(b"DDS ") {
        return Ok(bytes);
    }
    let extension = Path::new(target_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    let name = Path::new(target_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("texture");
    let dds = texture::parse_dds_texture(&bytes)?;
    if version == rpf::RPF7_MAGIC {
        if !extension.eq_ignore_ascii_case("ytd") {
            return Err("only .ytd resources can be rebuilt from a DDS".into());
        }
        ytd::build_from_dds(&dds, name)
    } else {
        if !extension.eq_ignore_ascii_case("wtd") {
            return Err("only .wtd resources can be rebuilt from a DDS".into());
        }
        wtd::build_from_dds(&dds, name)
    }
}

fn build_archive_import_items(
    version: u32,
    folders: Vec<String>,
    files: Vec<ArchiveImportFileInfo>,
    policy: rpf::ImportPolicy,
    cancel: &CancelToken,
) -> Result<Vec<rpf::ImportItem>, String> {
    let mut items = Vec::with_capacity(folders.len() + files.len());
    for folder in folders {
        items.push(rpf::ImportItem {
            path: folder,
            bytes: None,
            resource: false,
        });
    }
    for file in files {
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let item_path = file.relative.clone();
        if policy == rpf::ImportPolicy::Skip && file.existing_resource.is_some() {
            items.push(rpf::ImportItem {
                path: item_path,
                bytes: Some(Vec::new()),
                resource: false,
            });
            continue;
        }
        let metadata = std::fs::symlink_metadata(&file.source)
            .map_err(|error| format!("{}: {error}", file.source.display()))?;
        if !metadata.is_file() || vice_core::is_link_path(&file.source, &metadata) {
            return Err(format!("not a regular file: {}", file.source.display()));
        }
        if metadata.len() != file.size {
            return Err("the selected file changed; try again".into());
        }
        let mut bytes = std::fs::read(&file.source).map_err(|error| error.to_string())?;
        let resource = if let Some(existing_resource) = file.existing_resource {
            if existing_resource {
                if policy == rpf::ImportPolicy::Replace {
                    bytes = prepare_archive_resource_bytes(
                        version,
                        file.existing_name.as_deref().unwrap_or(&file.relative),
                        bytes,
                    )?;
                }
                true
            } else {
                false
            }
        } else if version == rpf::RPF7_MAGIC {
            bytes.starts_with(b"RSC7")
        } else {
            rpf::rsc5_parts(&bytes).is_ok()
        };
        items.push(rpf::ImportItem {
            path: item_path,
            bytes: Some(bytes),
            resource,
        });
    }
    Ok(items)
}

fn run_archive_import(
    source: &Path,
    destination: &Path,
    archive: &rpf::RpfArchive,
    base_dir: usize,
    items: Vec<rpf::ImportItem>,
    policy: rpf::ImportPolicy,
) -> Result<rpf::ImportSummary, String> {
    if archive.header.version == rpf::IMG3_MAGIC {
        rpf::import_img3_items(source, destination, archive, items, policy)
    } else if archive.header.version == rpf::RPF7_MAGIC {
        rpf::import_rpf7_items(source, destination, archive, base_dir, items, policy)
    } else {
        rpf::import_legacy_items(source, destination, archive, base_dir, items, policy)
    }
}

#[derive(Clone)]
struct ArchiveChainSnapshot {
    /// Outer archives from the outermost to the immediate parent, with their
    /// in-memory source bytes for nested levels.
    levels: Vec<(rpf::RpfArchive, Option<Arc<Vec<u8>>>)>,
    /// Entry paths of each nested archive, aligned with `levels`.
    nested_paths: Vec<PathBuf>,
    child: rpf::RpfArchive,
    child_bytes: Arc<Vec<u8>>,
}

#[derive(Clone)]
enum ArchiveReopen {
    Root(Option<(PathBuf, bool)>),
    Nested(ArchiveReveal),
}

fn archive_chain_snapshot(surface: &RpfSurface) -> Result<Option<ArchiveChainSnapshot>, String> {
    let Some(child_bytes) = surface.source_bytes.clone() else {
        return Ok(None);
    };
    let child = surface
        .archive
        .clone()
        .ok_or_else(|| "the nested archive is incomplete".to_owned())?;
    if surface.levels.is_empty() || surface.levels.len() != surface.nested_paths.len() {
        return Err("the nested archive is incomplete".into());
    }
    let levels = surface
        .levels
        .iter()
        .map(|level| (level.archive.clone(), level.source_bytes.clone()))
        .collect();
    Ok(Some(ArchiveChainSnapshot {
        levels,
        nested_paths: surface.nested_paths.clone(),
        child,
        child_bytes,
    }))
}

fn archive_reopen_for(surface: &RpfSurface) -> ArchiveReopen {
    if let Some(archive) = surface.archive.as_ref()
        && surface.source_bytes.is_some()
    {
        let inner = if surface.current == 0 {
            PathBuf::new()
        } else {
            archive_entry_path(archive, surface.current).unwrap_or_default()
        };
        ArchiveReopen::Nested(ArchiveReveal {
            levels: surface.nested_paths.clone(),
            inner,
            is_dir: true,
        })
    } else {
        let target = if surface.current == 0 {
            None
        } else {
            surface
                .archive
                .as_ref()
                .and_then(|archive| archive_entry_path(archive, surface.current))
                .map(|inner| (inner, true))
        };
        ArchiveReopen::Root(target)
    }
}

fn rewrite_nested_bytes(
    directory: &Path,
    source_bytes: &[u8],
    edit: impl FnOnce(&Path, &Path) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let workspace = tempfile::Builder::new()
        .prefix(".vice-nested-")
        .tempdir_in(directory)
        .map_err(|error| error.to_string())?;
    let source = workspace.path().join("source.rpf");
    let destination = workspace.path().join("result.rpf");
    std::fs::write(&source, source_bytes).map_err(|error| error.to_string())?;
    edit(&source, &destination)?;
    std::fs::read(&destination).map_err(|error| error.to_string())
}

fn replace_nested_entry(
    source: &Path,
    destination: &Path,
    archive: &rpf::RpfArchive,
    target: &Path,
    bytes: &[u8],
) -> Result<usize, String> {
    let index = find_archive_entry(archive, target)
        .ok_or_else(|| "the archive changed while editing".to_owned())?;
    let entry = archive
        .entries
        .get(index)
        .ok_or_else(|| "the archive changed while editing".to_owned())?;
    if entry.is_dir()
        || !matches!(
            entry.kind,
            rpf::RpfEntryKind::Binary {
                encrypted: false,
                ..
            }
        )
    {
        return Err("the archive changed while editing".into());
    }
    if archive.header.version == rpf::IMG3_MAGIC {
        rpf::edit_img3(
            source,
            destination,
            archive,
            rpf::Img3Edit::Replace {
                index,
                bytes: bytes.to_vec(),
                resource: false,
            },
        )?;
    } else if archive.header.version == rpf::RPF7_MAGIC {
        rpf::replace_rpf7_entry(source, destination, archive, index, bytes)?;
    } else {
        rpf::replace_legacy_entry(
            source,
            destination,
            archive,
            index,
            rpf::LegacyNew::Binary(bytes.to_vec()),
        )?;
    }
    Ok(index)
}

/// Rewrites the deepest nested archive, then embeds the new bytes through each
/// outer nested archive into the outermost project file. The outer archive is
/// committed with the usual `.vice.bak` backup.
fn rewrite_nested_edit<T>(
    project: &Project,
    disk_path: &Path,
    last_game: Option<&Path>,
    allow_keys: bool,
    chain: &ArchiveChainSnapshot,
    cancel: &CancelToken,
    edit: impl FnOnce(&Path, &Path, &rpf::RpfArchive) -> Result<(T, bool), String>,
) -> Result<T, String> {
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let directory = disk_path.parent().unwrap_or_else(|| Path::new("."));
    let workspace = tempfile::Builder::new()
        .prefix(".vice-nested-")
        .tempdir_in(directory)
        .map_err(|error| error.to_string())?;
    let source = workspace.path().join("source.rpf");
    let destination = workspace.path().join("result.rpf");
    std::fs::write(&source, chain.child_bytes.as_slice()).map_err(|error| error.to_string())?;
    let (value, changed) = edit(&source, &destination, &chain.child)?;
    let mut child_bytes = std::fs::read(&destination).map_err(|error| error.to_string())?;
    drop(workspace);
    if !changed {
        return Ok(value);
    }
    parse_archive_bytes(&child_bytes)?;
    for level_index in (1..chain.levels.len()).rev() {
        if cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let (parent_archive, parent_source) = &chain.levels[level_index];
        let parent_source = parent_source
            .as_ref()
            .ok_or_else(|| "the nested archive is incomplete".to_owned())?;
        let nested_path = &chain.nested_paths[level_index];
        let child = child_bytes;
        child_bytes = rewrite_nested_bytes(directory, parent_source, |source, destination| {
            replace_nested_entry(source, destination, parent_archive, nested_path, &child)?;
            let verified = rpf::parse_any_file(destination)?;
            rpf::validate_data_ranges(destination, &verified)?;
            let index = find_archive_entry(&verified, nested_path)
                .ok_or_else(|| "the archive changed while editing".to_owned())?;
            if verified.entries[index].size() != u32::try_from(child.len()).ok() {
                return Err("the rewritten archive did not verify".into());
            }
            Ok(())
        })?;
        parse_archive_bytes(&child_bytes)?;
    }
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let source = prepare_write_source(project, disk_path, last_game, allow_keys, cancel)?;
    let archive = &source.archive;
    let nested_path = &chain.nested_paths[0];
    let folder = disk_path.parent().unwrap_or_else(|| Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".vice-rpf-")
        .suffix(&archive_temp_suffix(disk_path))
        .tempfile_in(folder)
        .map_err(|error| error.to_string())?;
    replace_nested_entry(
        &source.source,
        temp.path(),
        archive,
        nested_path,
        &child_bytes,
    )?;
    if let Some(key) = &source.key {
        encrypt_written_archive(temp.path(), key, source.encryption)?;
    }
    let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
    rpf::validate_data_ranges(temp.path(), &verified)?;
    let index = find_archive_entry(&verified, nested_path)
        .ok_or_else(|| "the archive changed while editing".to_owned())?;
    let entry = &verified.entries[index];
    if entry.is_dir()
        || matches!(entry.kind, rpf::RpfEntryKind::Resource { .. })
        || entry.size() != u32::try_from(child_bytes.len()).ok()
    {
        return Err("the rewritten archive did not verify".into());
    }
    commit_archive(temp, disk_path, &verified)?;
    Ok(value)
}

struct ExtractAllSummary {
    written: usize,
    skipped: usize,
    failed: usize,
    cancelled: bool,
}

/// Which dictionary surface a texture replacement targets.
#[derive(Clone, Copy)]
enum DictionaryKind {
    Ytd,
    Wtd,
}

/// One add job: the dictionary, the DDS files, and an optional fixed name.
struct DictionaryAdd {
    project: Project,
    path: PathBuf,
    id: u64,
    kind: DictionaryKind,
    chosen: Vec<PathBuf>,
    explicit_name: Option<String>,
}

/// Where archive entry data comes from: a project file or a nested archive.
struct ArchiveSource {
    path: PathBuf,
    bytes: Option<Arc<Vec<u8>>>,
    version: u32,
}

/// A location inside nested archives that must be revealed after each archive
/// level finishes loading.
#[derive(Clone)]
struct ArchiveReveal {
    /// Remaining `.rpf` entry paths, outermost first.
    levels: Vec<PathBuf>,
    /// Path inside the deepest archive.
    inner: PathBuf,
    is_dir: bool,
}

/// Resolves a resource's extended stored size from its 16-byte prefix.
fn resolve_extract_spec(
    project: &Project,
    source: &Path,
    source_bytes: Option<&Arc<Vec<u8>>>,
    mut spec: rpf::RpfExtractSpec,
) -> Result<rpf::RpfExtractSpec, ExtractError> {
    if spec.extended_size {
        let prefix = read_archive_range(project, source, source_bytes, spec.offset, 16)
            .map_err(ExtractError::Read)?;
        if prefix.len() < 16 {
            return Err(ExtractError::Failed("the entry data is incomplete".into()));
        }
        spec.stored_size = rpf::resource_extended_size(&prefix).map_err(ExtractError::Failed)?;
        if u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES {
            return Err(ExtractError::TooLarge);
        }
    }
    Ok(spec)
}

/// Reads a byte range from the project file or from an in-memory nested
/// archive. Short ranges come back short, matching the project reader.
fn read_archive_range(
    project: &Project,
    source: &Path,
    source_bytes: Option<&Arc<Vec<u8>>>,
    offset: u64,
    len: usize,
) -> std::io::Result<Vec<u8>> {
    if let Some(bytes) = source_bytes {
        let start = usize::try_from(offset).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "offset too large")
        })?;
        if start >= bytes.len() {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(len).min(bytes.len());
        return Ok(bytes[start..end].to_vec());
    }
    project
        .read_asset_range(source, offset, len)
        .map(|range| range.bytes)
}

/// Reads, prepares, and atomically writes one archive entry. The temporary file
/// lives beside the target so a crash never leaves a truncated final file.
fn write_archive_entry(
    project: &Project,
    source: &Path,
    source_bytes: Option<&Arc<Vec<u8>>>,
    target: &Path,
    version: u32,
    spec: &rpf::RpfExtractSpec,
    cancel: &CancelToken,
) -> Result<(), ExtractError> {
    // The existence probe lives in the background job so a large folder does
    // not perform one metadata call per entry on the UI thread.
    if target.symlink_metadata().is_ok() {
        return Err(ExtractError::Exists);
    }
    let spec = resolve_extract_spec(project, source, source_bytes, *spec)?;
    let range = read_archive_range(
        project,
        source,
        source_bytes,
        spec.offset,
        spec.stored_size as usize,
    )
    .map_err(ExtractError::Read)?;
    if range.len() < spec.stored_size as usize {
        return Err(ExtractError::Failed("the entry data is incomplete".into()));
    }
    if cancel.is_cancelled() {
        return Err(ExtractError::Failed("the extraction was cancelled".into()));
    }
    let data = rpf::prepare_extracted(&spec, &range, version).map_err(ExtractError::Failed)?;
    if cancel.is_cancelled() {
        return Err(ExtractError::Failed("the extraction was cancelled".into()));
    }
    let relative = target.strip_prefix(&project.root).map_err(|_| {
        ExtractError::Write(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the target escaped the project",
        ))
    })?;
    let parent = match relative.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => project
            .ensure_directory(parent)
            .map_err(ExtractError::Write)?,
        _ => project.root.clone(),
    };
    let mut file = tempfile::Builder::new()
        .prefix(".vice-extract-")
        .tempfile_in(&parent)
        .map_err(ExtractError::Write)?;
    file.write_all(&data).map_err(ExtractError::Write)?;
    file.as_file().sync_all().map_err(ExtractError::Write)?;
    match file.persist_noclobber(target) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ExtractError::Exists)
        }
        Err(error) => Err(ExtractError::Write(error.error)),
    }
}

enum WtdLoadError {
    Read(std::io::Error),
    TooLarge,
    Parse(WtdError),
}

fn wtd_error_text(error: WtdLoadError) -> String {
    match error {
        WtdLoadError::Read(error) => read_reason(&error),
        WtdLoadError::TooLarge => t("wtd.too_large"),
        WtdLoadError::Parse(WtdError::NotWtd) => t("wtd.not_wtd"),
        WtdLoadError::Parse(WtdError::Incomplete) => t("wtd.incomplete"),
        WtdLoadError::Parse(WtdError::UnsupportedType(resource_type)) => tf(
            "wtd.unsupported_type",
            &[("type", &resource_type.to_string())],
        ),
        WtdLoadError::Parse(WtdError::UnsupportedCodec(codec)) => tf(
            "wtd.unsupported_codec",
            &[("codec", &format!("0x{codec:04X}"))],
        ),
        WtdLoadError::Parse(WtdError::TooLarge) => t("wtd.too_large"),
        WtdLoadError::Parse(WtdError::Deflate(reason)) => {
            tf("wtd.failed", &[("reason", reason.as_str())])
        }
        WtdLoadError::Parse(WtdError::Malformed(reason)) => tf("wtd.failed", &[("reason", reason)]),
    }
}

fn rpf_error_text(error: RpfLoadError) -> String {
    match error {
        RpfLoadError::Read(error) => read_reason(&error),
        RpfLoadError::TooLarge => t("rpf.too_large"),
        RpfLoadError::NoKey => t("rpf.key_missing"),
        RpfLoadError::Parse(RpfError::NotRpf7) => t("rpf.not_rpf"),
        RpfLoadError::Parse(RpfError::Incomplete) => t("rpf.incomplete"),
        RpfLoadError::Parse(RpfError::Encrypted(encryption)) => {
            let name = rpf::encryption_name(encryption);
            tf("rpf.encrypted", &[("encryption", name.as_str())])
        }
        RpfLoadError::Parse(RpfError::Unsupported(_)) => t("rpf.unsupported"),
        RpfLoadError::Parse(RpfError::Malformed(reason)) => tf("rpf.failed", &[("reason", reason)]),
    }
}

/// Encrypted RPF files keep their key in a game executable. Reading a local
/// executable is the only source VICE accepts; no key is stored or shipped.
const MAX_GAME_EXE_BYTES: u64 = 256 * 1024 * 1024;

fn archive_key_from_local_game(
    project: &Project,
    last_game: Option<&Path>,
    header: &RpfHeader,
    toc: &[u8],
    cancel: &CancelToken,
) -> Result<[u8; game_keys::KEY_BYTES], RpfLoadError> {
    let (executables, layout, probe_start) = match header.version {
        rpf::IMG3_MAGIC => (
            &["gtaiv.exe", "eflc.exe"][..],
            game_keys::KeyLayout::Img3,
            0,
        ),
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC => (
            &["gtaiv.exe", "eflc.exe"][..],
            game_keys::KeyLayout::Rpf2,
            0x800,
        ),
        rpf::RPF4_MAGIC => (&["maxpayne3.exe"][..], game_keys::KeyLayout::Rpf4, 0x800),
        rpf::RPF6_MAGIC => (&["rdr.exe"][..], game_keys::KeyLayout::Rpf6, 16),
        rpf::RPF7_MAGIC if header.encryption == rpf::ENCRYPTION_AES => {
            (&["gta5.exe"][..], game_keys::KeyLayout::Rpf7Aes, 16)
        }
        _ => return Err(RpfLoadError::Parse(RpfError::Encrypted(header.encryption))),
    };
    let probe = toc
        .get(probe_start..)
        .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
    if probe.len() < 32 {
        return Err(RpfLoadError::Parse(RpfError::Incomplete));
    }
    for path in game_executable_candidates(project, last_game, executables) {
        if cancel.is_cancelled() {
            return Err(RpfLoadError::NoKey);
        }
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_GAME_EXE_BYTES {
            continue;
        }
        let Some(exe) = read_game_executable(&path, cancel) else {
            continue;
        };
        if let Some(key) = game_keys::find_key(&exe, probe, header.entries, layout, || {
            cancel.is_cancelled()
        }) {
            return Ok(key);
        }
    }
    Err(RpfLoadError::NoKey)
}

/// Keys found during one scan, shared by every archive of the same layout so a
/// large project does not rescan the game executable for each archive. Dropping
/// the cache wipes the keys from memory.
#[derive(Default)]
pub(crate) struct KeyCache {
    keys: Vec<(u32, [u8; game_keys::KEY_BYTES])>,
    /// Layouts whose local executable yielded no key; do not rescan for every
    /// archive of the same layout.
    missing: Vec<u32>,
}

impl Drop for KeyCache {
    fn drop(&mut self) {
        for (_, key) in &mut self.keys {
            key.fill(0);
        }
    }
}

/// Reads and, when needed, decrypts one archive. The same path feeds both the
/// archive surface and the cross-archive search index.
/// Reads and, when needed, decrypts a GTA IV IMG3 image. The first sixteen
/// header bytes and the row table are AES-encrypted in retail images.
fn read_img3(
    project: &Project,
    path: &Path,
    last_game: Option<&Path>,
    allow_keys: bool,
    cache: &mut KeyCache,
    cancel: &CancelToken,
) -> Result<rpf::RpfArchive, RpfLoadError> {
    let head = project
        .read_asset_range(path, 0, 64)
        .map_err(RpfLoadError::Read)?;
    let header = rpf::img3_header(&head.bytes).ok_or(RpfLoadError::Parse(RpfError::Malformed(
        "not an IMG3 archive",
    )))?;
    if header.encryption == 0 {
        let table_len =
            usize::try_from(header.size).map_err(|_| RpfLoadError::Parse(RpfError::Incomplete))?;
        if table_len as u64 > rpf::MAX_TOC_BYTES {
            return Err(RpfLoadError::TooLarge);
        }
        let end = rpf::IMG3_HEADER_BYTES + table_len;
        let toc = project
            .read_asset_range(path, 0, end)
            .map_err(RpfLoadError::Read)?;
        return rpf::parse_img3(&toc.bytes).map_err(RpfLoadError::Parse);
    }
    if !allow_keys {
        return Err(RpfLoadError::NoKey);
    }
    if cache.missing.contains(&rpf::IMG3_MAGIC) {
        return Err(RpfLoadError::NoKey);
    }
    let key = if let Some((_, key)) = cache
        .keys
        .iter()
        .find(|(version, _)| *version == rpf::IMG3_MAGIC)
    {
        *key
    } else {
        let key = archive_key_from_local_game(project, last_game, &header, &head.bytes, cancel)?;
        cache.keys.push((rpf::IMG3_MAGIC, key));
        key
    };
    if cancel.is_cancelled() {
        return Err(RpfLoadError::NoKey);
    }
    let mut header_words = head.bytes[..16].to_vec();
    game_keys::decrypt_archive(&mut header_words, &key, game_keys::KeyLayout::Img3);
    let table_len = usize::try_from(u32::from_le_bytes(header_words[12..16].try_into().unwrap()))
        .map_err(|_| RpfLoadError::Parse(RpfError::Incomplete))?;
    let end = rpf::IMG3_HEADER_BYTES + table_len;
    if end as u64 > rpf::MAX_TOC_BYTES {
        return Err(RpfLoadError::TooLarge);
    }
    let mut toc = project
        .read_asset_range(path, 0, end)
        .map_err(RpfLoadError::Read)?
        .bytes;
    if toc.len() < end {
        return Err(RpfLoadError::Parse(RpfError::Incomplete));
    }
    toc[..16].copy_from_slice(&header_words);
    game_keys::decrypt_archive(
        &mut toc[rpf::IMG3_HEADER_BYTES..end],
        &key,
        game_keys::KeyLayout::Img3,
    );
    rpf::parse_img3(&toc).map_err(RpfLoadError::Parse)
}

pub(crate) fn read_archive(
    project: &Project,
    path: &Path,
    last_game: Option<&Path>,
    allow_keys: bool,
    cache: &mut KeyCache,
    cancel: &CancelToken,
) -> Result<rpf::RpfArchive, RpfLoadError> {
    let head = project
        .read_asset_range(path, 0, 64)
        .map_err(RpfLoadError::Read)?;
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
        && rpf::img3_header(&head.bytes).is_some()
    {
        return read_img3(project, path, last_game, allow_keys, cache, cancel);
    }
    let header =
        rpf::parse_header(&head.bytes).ok_or(RpfLoadError::Parse(if head.bytes.len() < 16 {
            RpfError::Incomplete
        } else {
            RpfError::NotRpf7
        }))?;
    let need = rpf::toc_length(&header)
        .ok_or(RpfLoadError::Parse(RpfError::Unsupported(header.version)))?;
    if need > rpf::MAX_TOC_BYTES {
        return Err(RpfLoadError::TooLarge);
    }
    let toc = project
        .read_asset_range(path, 0, need as usize)
        .map_err(RpfLoadError::Read)?;
    if rpf::is_decryptable(&header) {
        if !allow_keys {
            return Err(RpfLoadError::NoKey);
        }
        if cache.missing.contains(&header.version) {
            return Err(RpfLoadError::NoKey);
        }
        if let Some((_, key)) = cache
            .keys
            .iter()
            .find(|(version, _)| *version == header.version)
            && let Ok(archive) = decrypt_rpf(project, path, &header, &toc.bytes, key, cancel)
        {
            return Ok(archive);
        }
        let key = match archive_key_from_local_game(project, last_game, &header, &toc.bytes, cancel)
        {
            Ok(key) => key,
            Err(error) => {
                if matches!(error, RpfLoadError::NoKey) {
                    cache.missing.push(header.version);
                }
                return Err(error);
            }
        };
        match decrypt_rpf(project, path, &header, &toc.bytes, &key, cancel) {
            Ok(archive) => {
                cache.keys.push((header.version, key));
                Ok(archive)
            }
            Err(error) => {
                let mut key = key;
                key.fill(0);
                Err(error)
            }
        }
    } else if header.version == rpf::RPF6_MAGIC && header.debug_offset != 0 {
        let debug = project
            .read_asset_range(path, header.debug_offset, rpf::MAX_RPF6_NAMES as usize)
            .map_err(RpfLoadError::Read)?;
        rpf::parse_with_debug(&toc.bytes, Some(&debug.bytes)).map_err(RpfLoadError::Parse)
    } else {
        rpf::parse(&toc.bytes).map_err(RpfLoadError::Parse)
    }
}

/// Collects archive entries for search, following readable nested `.rpf` files.
struct ArchiveSearchCollector<'a> {
    project: &'a Project,
    cancel: &'a CancelToken,
    items: Vec<search::ArchiveSearchEntry>,
    total: usize,
    truncated: bool,
}

impl ArchiveSearchCollector<'_> {
    fn collect(
        &mut self,
        archive_path: &Path,
        archive: &rpf::RpfArchive,
        source_bytes: Option<&Arc<Vec<u8>>>,
        prefix: &str,
        levels: &[PathBuf],
        depth: usize,
    ) {
        for index in 1..archive.entries.len() {
            if self.total >= MAX_ARCHIVE_SEARCH_ENTRIES {
                self.truncated = true;
                return;
            }
            if self.cancel.is_cancelled() {
                return;
            }
            let source = &archive.entries[index];
            let local = rpf::inner_path(archive, index);
            let local = local.trim_start_matches('/');
            let display = format!("/{prefix}{local}");
            let next_prefix = format!("{}/", display.trim_start_matches('/'));
            let inner = PathBuf::from(local);
            self.items.push(search::ArchiveSearchEntry {
                lower_name: source.name.to_lowercase(),
                lower_path: display.to_lowercase(),
                name: source.name.clone(),
                levels: levels.to_vec(),
                inner: inner.clone(),
                display,
                size: source.size(),
                is_dir: source.is_dir(),
            });
            self.total += 1;
            if depth >= MAX_NESTED_LEVELS
                || source.is_dir()
                || !source.name.to_ascii_lowercase().ends_with(".rpf")
            {
                continue;
            }
            let Some(spec) = source.extract_spec() else {
                continue;
            };
            if spec.encrypted
                || spec.resource
                || u64::from(spec.stored_size) > MAX_NESTED_BYTES
                || u64::from(spec.output_size) > MAX_NESTED_BYTES
            {
                continue;
            }
            let Ok(raw) = read_archive_range(
                self.project,
                archive_path,
                source_bytes,
                spec.offset,
                spec.stored_size as usize,
            ) else {
                continue;
            };
            if raw.len() < spec.stored_size as usize {
                continue;
            }
            let Ok(bytes) = rpf::prepare_extracted(&spec, &raw, archive.header.version) else {
                continue;
            };
            if bytes.len() as u64 > MAX_NESTED_BYTES {
                continue;
            }
            let Ok(nested) = parse_archive_bytes(&bytes) else {
                continue;
            };
            let bytes = Arc::new(bytes);
            let mut next_levels = levels.to_vec();
            next_levels.push(inner);
            self.collect(
                archive_path,
                &nested,
                Some(&bytes),
                &next_prefix,
                &next_levels,
                depth + 1,
            );
            if self.truncated {
                return;
            }
        }
    }
}

fn decrypt_rpf(
    project: &Project,
    path: &Path,
    header: &RpfHeader,
    toc_bytes: &[u8],
    key: &[u8; game_keys::KEY_BYTES],
    cancel: &CancelToken,
) -> Result<rpf::RpfArchive, RpfLoadError> {
    let mut toc = toc_bytes.to_vec();
    let debug = match header.version {
        rpf::RPF6_MAGIC => {
            let body = toc
                .get_mut(16..)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf6);
            if header.debug_offset != 0 {
                let mut debug = project
                    .read_asset_range(path, header.debug_offset, rpf::MAX_RPF6_NAMES as usize)
                    .map_err(RpfLoadError::Read)?
                    .bytes;
                game_keys::decrypt_archive(&mut debug, key, game_keys::KeyLayout::Rpf6);
                Some(debug)
            } else {
                None
            }
        }
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf2);
            None
        }
        rpf::RPF4_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf4);
            None
        }
        rpf::RPF7_MAGIC => {
            let entries_start = 16usize;
            let entries_size = (header.entries as usize)
                .checked_mul(16)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            let names_start = entries_start
                .checked_add(entries_size)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            let names_end = names_start
                .checked_add(header.size as usize)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            let entry_bytes = toc
                .get_mut(entries_start..names_start)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            game_keys::decrypt_archive(entry_bytes, key, game_keys::KeyLayout::Rpf7Aes);
            let name_bytes = toc
                .get_mut(names_start..names_end)
                .ok_or(RpfLoadError::Parse(RpfError::Incomplete))?;
            game_keys::decrypt_archive(name_bytes, key, game_keys::KeyLayout::Rpf7Aes);
            None
        }
        _ => {
            return Err(RpfLoadError::Parse(RpfError::Encrypted(header.encryption)));
        }
    };
    if cancel.is_cancelled() {
        return Err(RpfLoadError::NoKey);
    }
    rpf::parse_decrypted(&toc, debug.as_deref()).map_err(RpfLoadError::Parse)
}

fn read_game_executable(path: &Path, cancel: &CancelToken) -> Option<Vec<u8>> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_GAME_EXE_BYTES {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if bytes.len() as u64 > MAX_GAME_EXE_BYTES {
            return None;
        }
    }
    Some(bytes)
}

fn game_root_with_marker(
    project: &Project,
    last_game: Option<&Path>,
    markers: &[&str],
) -> Option<PathBuf> {
    let mut current = Some(project.root.as_path());
    for _ in 0..4 {
        let Some(dir) = current else {
            break;
        };
        if dir_has_marker(dir, markers) {
            return Some(dir.to_owned());
        }
        current = dir.parent();
    }
    last_game
        .filter(|dir| dir_has_marker(dir, markers))
        .map(Path::to_path_buf)
}

fn dir_has_marker(dir: &Path, markers: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && entry.file_name().to_str().is_some_and(|name| {
                markers
                    .iter()
                    .any(|marker| name.eq_ignore_ascii_case(marker))
            })
    })
}

/// Windows silently strips trailing spaces and dots and reserves device names,
/// so a component that would normalize to a different path is refused.
fn safe_archive_component(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(' ')
        || name.ends_with('.')
        || name.chars().any(|ch| {
            ch == '/'
                || ch == '\\'
                || ch == ':'
                || ch.is_control()
                || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let stem = name
        .split(['.', ':'])
        .next()
        .unwrap_or(name)
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !(stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit()
        && stem.as_bytes()[3] != b'0')
}

fn find_archive_entry_path(archive: &rpf::RpfArchive, target: &Path) -> Option<usize> {
    let mut current = 0usize;
    for component in target.components() {
        let std::path::Component::Normal(name) = component else {
            return None;
        };
        let name = name.to_string_lossy();
        current = rpf::sorted_children(archive, current)
            .into_iter()
            .find(|&index| archive.entries[index].name.eq_ignore_ascii_case(&name))?;
    }
    Some(current)
}

fn archive_entry_path(archive: &rpf::RpfArchive, index: usize) -> Option<PathBuf> {
    let mut parts = Vec::new();
    let mut current = Some(index);
    while let Some(entry_index) = current {
        let entry = archive.entries.get(entry_index)?;
        if !entry.name.is_empty() {
            if !safe_archive_component(&entry.name) {
                return None;
            }
            parts.push(entry.name.clone());
        }
        current = entry.parent;
    }
    parts.reverse();
    if parts.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for part in parts {
        path.push(part);
    }
    Some(path)
}

/// Resolves a project search hit inside an archive to a folder to show. Files
/// open inside their parent folder with the file selected; folders open
/// directly.
fn resolve_archive_location(
    archive: &rpf::RpfArchive,
    target: &Path,
    is_dir: bool,
) -> (usize, Vec<usize>, Option<usize>) {
    let mut current = 0usize;
    for component in target.components() {
        let name = component.as_os_str().to_string_lossy();
        if name.is_empty() {
            continue;
        }
        let Some(next) = rpf::sorted_children(archive, current)
            .into_iter()
            .find(|index| archive.entries[*index].name == name)
        else {
            return (0, rpf::sorted_children(archive, 0), None);
        };
        current = next;
    }
    if is_dir || archive.entries[current].is_dir() {
        (current, rpf::sorted_children(archive, current), None)
    } else {
        let parent = archive.entries[current].parent.unwrap_or(0);
        let children = rpf::sorted_children(archive, parent);
        let selected = children.iter().position(|index| *index == current);
        (parent, children, selected)
    }
}

/// Finds the entry at a full path inside one archive, including nested folders.
fn find_archive_entry(archive: &rpf::RpfArchive, target: &Path) -> Option<usize> {
    let mut current = 0usize;
    for component in target.components() {
        let name = component.as_os_str().to_string_lossy();
        if name.is_empty() {
            continue;
        }
        current = rpf::sorted_children(archive, current)
            .into_iter()
            .find(|index| archive.entries[*index].name == name)?;
    }
    (current != 0).then_some(current)
}

fn game_executable_candidates(
    project: &Project,
    last_game: Option<&Path>,
    names: &[&str],
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(last) = last_game {
        dirs.push(last.to_owned());
    }
    let mut current = Some(project.root.as_path());
    for _ in 0..4 {
        let Some(dir) = current else {
            break;
        };
        dirs.push(dir.to_owned());
        current = dir.parent();
    }
    dirs.sort();
    dirs.dedup();

    let mut executables = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let file_name = file_name.to_string_lossy();
            if names
                .iter()
                .any(|name| file_name.eq_ignore_ascii_case(name))
                && entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                let path = entry.path();
                if !executables.contains(&path) {
                    executables.push(path);
                }
            }
        }
    }
    executables
}

/// Whether the selected folder contains the executable of the chosen game.
/// GTA VI is unreleased and Other Game has no expected files, so both pass.
fn game_dir_looks_like(dir: &Path, game: Game) -> bool {
    let markers: &[&str] = match game {
        Game::GtaIv => &["gtaiv.exe", "eflc.exe"],
        Game::Rdr => &["rdr.exe", "playrdr.exe"],
        Game::MaxPayne3 => &["maxpayne3.exe"],
        Game::GtaVLegacy => &["gta5.exe", "playgtav.exe", "gtavlauncher.exe"],
        Game::GtaVEnhanced => &["gta5_enhanced.exe", "playgtav_enhanced.exe"],
        Game::Rdr2 => &["rdr2.exe", "playrdr2.exe"],
        Game::GtaVi | Game::Generic => return true,
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && entry.file_name().to_str().is_some_and(|name| {
                markers
                    .iter()
                    .any(|marker| name.eq_ignore_ascii_case(marker))
            })
    })
}

fn ytd_error_text(error: YtdLoadError) -> String {
    match error {
        YtdLoadError::TooLarge => t("ytd.too_large"),
        YtdLoadError::Read(error) => read_reason(&error),
        YtdLoadError::Parse(YtdError::NotResource) => t("ytd.not_resource"),
        YtdLoadError::Parse(YtdError::Incomplete) => t("ytd.incomplete"),
        YtdLoadError::Parse(YtdError::UnsupportedVersion(version)) => tf(
            "ytd.unsupported_version",
            &[("version", &version.to_string())],
        ),
        YtdLoadError::Parse(YtdError::TooLarge) => t("ytd.too_large"),
        YtdLoadError::Parse(YtdError::Deflate(reason)) => {
            tf("ytd.failed", &[("reason", reason.as_str())])
        }
        YtdLoadError::Parse(YtdError::Malformed(reason)) => tf("ytd.failed", &[("reason", reason)]),
    }
}

/// The keyboard-driven command palette overlay.
pub struct CommandPalette {
    pub input: Entity<InputState>,
    pub selected: usize,
    pub scroll: UniformListScrollHandle,
    _events: Subscription,
}

/// One action offered by the command palette in the current context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandId {
    NewProject,
    OpenProject,
    CloseProject,
    GoHome,
    GoWorkspace,
    GoProjects,
    GoSettings,
    GoMods,
    SearchProject,
    FindConflicts,
    HashGenerator,
    ToggleEditMode,
    ToggleTheme,
    ToggleFolders,
    ToggleProperties,
    Refresh,
    OpenText,
    OpenHex,
    Rename,
    Delete,
    PreviewModel,
    PreviewTexture,
}

impl CommandId {
    const ALL: [Self; 22] = [
        Self::NewProject,
        Self::OpenProject,
        Self::CloseProject,
        Self::GoHome,
        Self::GoWorkspace,
        Self::GoProjects,
        Self::GoSettings,
        Self::GoMods,
        Self::SearchProject,
        Self::FindConflicts,
        Self::HashGenerator,
        Self::ToggleEditMode,
        Self::ToggleTheme,
        Self::ToggleFolders,
        Self::ToggleProperties,
        Self::Refresh,
        Self::OpenText,
        Self::OpenHex,
        Self::Rename,
        Self::Delete,
        Self::PreviewModel,
        Self::PreviewTexture,
    ];

    fn enabled(self, shell: &Shell) -> bool {
        let project = shell.project.is_some();
        match self {
            Self::NewProject
            | Self::OpenProject
            | Self::GoHome
            | Self::GoProjects
            | Self::GoSettings
            | Self::GoMods
            | Self::ToggleTheme => true,
            Self::GoWorkspace
            | Self::CloseProject
            | Self::SearchProject
            | Self::FindConflicts
            | Self::HashGenerator
            | Self::ToggleEditMode
            | Self::Refresh => project,
            Self::ToggleFolders | Self::ToggleProperties => {
                project && shell.page == Page::Workspace
            }
            Self::OpenText | Self::OpenHex => {
                project && shell.page == Page::Workspace && selected_file(shell).is_some()
            }
            Self::Rename | Self::Delete => {
                project
                    && shell.page == Page::Workspace
                    && shell.browser.selection().is_some()
                    && shell.browser.selected_count() == 1
            }
            Self::PreviewModel => {
                project && shell.page == Page::Workspace && selected_extension(shell, "wdr")
            }
            Self::PreviewTexture => {
                project && shell.page == Page::Workspace && selected_extension(shell, "dds")
            }
        }
    }

    pub(crate) fn label(self, shell: &Shell) -> String {
        match self {
            Self::NewProject => t("project.new"),
            Self::OpenProject => t("project.open"),
            Self::CloseProject => t("nav.close_project"),
            Self::GoHome => t("nav.home"),
            Self::GoWorkspace => t("nav.workspace"),
            Self::GoProjects => t("nav.projects"),
            Self::GoSettings => t("nav.settings"),
            Self::GoMods => t("nav.mods"),
            Self::SearchProject => t("command.search"),
            Self::FindConflicts => t("conflicts.open"),
            Self::HashGenerator => t("hashgen.title"),
            Self::ToggleEditMode => t(if shell.prefs.edit_locked {
                "editmode.unlock"
            } else {
                "editmode.lock"
            }),
            Self::ToggleTheme => t(if shell.prefs.dark {
                "command.theme_light"
            } else {
                "command.theme_dark"
            }),
            Self::ToggleFolders => t(if shell.hide_tree {
                "command.show_folders"
            } else {
                "pane.hide_folders"
            }),
            Self::ToggleProperties => t(if shell.hide_inspector {
                "command.show_properties"
            } else {
                "pane.hide_properties"
            }),
            Self::Refresh => t("assets.refresh"),
            Self::OpenText => t("assets.open_text"),
            Self::OpenHex => t("hex.open"),
            Self::Rename => t("fileops.rename"),
            Self::Delete => t("fileops.delete"),
            Self::PreviewModel => t("rpf.preview_model"),
            Self::PreviewTexture => t("props.texture_preview"),
        }
    }

    pub(crate) fn shortcut(self) -> Option<&'static str> {
        match self {
            Self::NewProject => Some("Ctrl+Shift+N"),
            Self::OpenProject => Some("Ctrl+O"),
            Self::SearchProject => Some("Ctrl+Shift+F"),
            Self::HashGenerator => Some("Ctrl+Shift+H"),
            Self::Rename => Some("F2"),
            Self::Delete => Some("Delete"),
            _ => None,
        }
    }
}

/// The install confirmation panel for one reviewed `.oiv` package.
pub struct ModReview {
    pub preview: crate::mods::ModPreview,
    pub scroll: UniformListScrollHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModsBusyKind {
    Reading,
    Installing,
    Removing,
}

#[derive(Clone, Debug)]
pub struct ModsBusy {
    pub action: ModsBusyKind,
    pub name: String,
}

const MAX_ARCHIVE_IMPORT_FILES: usize = 4096;
const MAX_ARCHIVE_IMPORT_FOLDERS: usize = 4096;
const MAX_ARCHIVE_IMPORT_BYTES: u64 = rpf::MAX_EXTRACT_BYTES;

#[derive(Clone, Debug)]
pub(crate) struct ArchiveImportFileInfo {
    pub(crate) source: PathBuf,
    pub(crate) relative: String,
    pub(crate) size: u64,
    /// `Some` when this file replaces an existing entry; the bool is whether
    /// that entry is a resource.
    pub(crate) existing_resource: Option<bool>,
    /// Existing entry name, used when converting a DDS replacement.
    pub(crate) existing_name: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ArchiveImportPlan {
    pub(crate) archive: PathBuf,
    pub(crate) surface_id: u64,
    pub(crate) base_dir: usize,
    pub(crate) version: u32,
    pub(crate) base_path: String,
    pub(crate) folders: Vec<String>,
    pub(crate) files: Vec<ArchiveImportFileInfo>,
    pub(crate) conflicts: usize,
    pub(crate) total_bytes: u64,
}

pub(crate) struct ArchiveImportPrompt {
    pub(crate) files: usize,
    pub(crate) folders: usize,
    pub(crate) conflicts: usize,
    pub(crate) conflict_names: Vec<String>,
    pub(crate) total_bytes: u64,
    pub(crate) base_path: String,
    pub(crate) focus: FocusHandle,
    plan: ArchiveImportPlan,
}

#[derive(Clone)]
enum ModTargetSource {
    Project(Project),
    Folder(PathBuf),
}

impl ModTargetSource {
    fn root(&self) -> PathBuf {
        match self {
            Self::Project(project) => project.root.clone(),
            Self::Folder(root) => root.clone(),
        }
    }

    fn load_mods(&self) -> Result<crate::mods::LoadedMods, String> {
        match self {
            Self::Project(project) => crate::mods::load_mods(project),
            Self::Folder(root) => {
                let folder = crate::mods::ModFolder::new(root.clone())?;
                crate::mods::load_mods(&folder)
            }
        }
    }

    fn preview(
        &self,
        package: &crate::oiv::OivPackage,
        mods: &[crate::mods::InstalledMod],
    ) -> Result<crate::mods::ModPreview, String> {
        match self {
            Self::Project(project) => crate::mods::preview(project, package, mods),
            Self::Folder(root) => {
                let folder = crate::mods::ModFolder::new(root.clone())?;
                crate::mods::preview(&folder, package, mods)
            }
        }
    }

    fn install(
        &self,
        package: &crate::oiv::OivPackage,
        cancel: &CancelToken,
    ) -> Result<(crate::mods::InstalledMod, Vec<crate::mods::InstalledMod>), String> {
        let mut no_progress = |_done: usize, _total: usize| {};
        match self {
            Self::Project(project) => {
                let installed = crate::mods::install(project, package, cancel, &mut no_progress)?;
                let loaded = crate::mods::load_mods(project)?;
                Ok((installed, loaded.mods))
            }
            Self::Folder(root) => {
                let folder = crate::mods::ModFolder::new(root.clone())?;
                let installed = crate::mods::install(&folder, package, cancel, &mut no_progress)?;
                let loaded = crate::mods::load_mods(&folder)?;
                Ok((installed, loaded.mods))
            }
        }
    }

    fn remove(
        &self,
        mod_id: &str,
    ) -> Result<(crate::mods::InstalledMod, Vec<crate::mods::InstalledMod>), String> {
        match self {
            Self::Project(project) => {
                let removed = crate::mods::remove(project, mod_id)?;
                let loaded = crate::mods::load_mods(project)?;
                Ok((removed, loaded.mods))
            }
            Self::Folder(root) => {
                let folder = crate::mods::ModFolder::new(root.clone())?;
                let removed = crate::mods::remove(&folder, mod_id)?;
                let loaded = crate::mods::load_mods(&folder)?;
                Ok((removed, loaded.mods))
            }
        }
    }
}

pub struct Shell {
    pub page: Page,
    pub command_palette: Option<CommandPalette>,
    pub mods: Vec<crate::mods::InstalledMod>,
    pub mods_error: Option<String>,
    pub mod_selected: Option<String>,
    pub mod_review: Option<ModReview>,
    pub mod_queue: VecDeque<PathBuf>,
    pub mod_reading: bool,
    pub mods_busy: Option<ModsBusy>,
    pub mod_drop_active: bool,
    mods_job: u64,
    pub(crate) mod_review_focus: FocusHandle,
    /// Draw the red debug frame and label over the whole window.
    pub ui_debug: bool,
    pub debug_battleye: bool,
    pub debug_recovery: bool,
    pub debug_game_block: bool,
    pub debug_busted: bool,
    /// Last pointer position in window coordinates, shown by the debug HUD.
    pub mouse: Option<Point<Pixels>>,
    pub debug_menu: bool,
    pub(crate) debug_menu_selected: usize,
    pub debug_menu_focus: FocusHandle,
    pub debug_menu_scroll: UniformListScrollHandle,
    pub focus: FocusHandle,
    pub selected_game: Option<Game>,
    pub project: Option<Project>,
    pub browser: Browser,
    pub asset_filter: Option<AssetFilterInput>,
    pub archive_filter: Option<AssetFilterInput>,
    pub sha_reference: Option<ReferenceInput>,
    pub search: Option<ProjectSearch>,
    pub search_index: Option<SearchIndex>,
    pub(crate) file_prompt: Option<FilePrompt>,
    pub(crate) delete_prompt: Option<DeleteEntryPrompt>,
    pub archive_index: Option<search::ArchiveIndex>,
    pub hashgen: Option<HashGenerator>,
    pub hex: Option<HexView>,
    hex_id: u64,
    pub report: Option<ChecksumReport>,
    report_request: u64,
    pub conflicts: Option<ConflictView>,
    pub headers: Option<HeaderState>,
    pub texture_preview: Option<TexturePreview>,
    texture_request: u64,
    /// The software-rendered WDR viewport.
    pub model_preview: Option<ModelPreview>,
    model_preview_request: u64,
    pub ytd: Option<YtdSurface>,
    ytd_request: u64,
    pub new_project: Option<NewProjectDialog>,
    new_project_request: u64,
    pub rpf: Option<RpfSurface>,
    rpf_request: u64,
    /// Distinguishes archive texture previews so a replaced job cannot post
    /// its result over the newer one.
    archive_preview_request: u64,
    /// A large overlay showing the current archive texture preview.
    pub archive_texture_large: bool,
    /// Remaining nested levels to open before revealing a search or conflict hit.
    archive_reveal: Option<ArchiveReveal>,
    pub(crate) archive_texture_focus: FocusHandle,
    /// Archives with a rewrite job in flight; one write per archive at a time.
    pub(crate) archive_writes: Arc<Mutex<HashSet<PathBuf>>>,
    pub(crate) archive_import: Option<ArchiveImportPrompt>,
    pub(crate) archive_drop_active: bool,
    pub(crate) extract_all_running: bool,
    pub wtd: Option<WtdSurface>,
    wtd_request: u64,
    pub sponsor_open: bool,
    pub sponsor_focus: FocusHandle,
    /// The game or multiplayer client that made VICE close itself.
    pub game_block: Option<String>,
    /// The About window is open.
    pub about_open: bool,
    /// Which open-source groups are expanded in the About window.
    pub about_groups: [bool; 4],
    /// The license box scrolls only after a click, and the click locks it.
    pub about_license_scroll: bool,
    pub about_focus: FocusHandle,
    pub delete_focus: FocusHandle,
    pub delete_focus_pending: bool,
    pub unlock_focus: FocusHandle,
    pub unlock_focus_pending: bool,
    pub focus_list_pending: bool,
    /// The hidden Magic 8-Ball window is open.
    pub eight_ball_open: bool,
    /// The reply shown by the Magic 8-Ball, as an index into its answer keys.
    pub eight_ball_answer: usize,
    pub eight_ball_focus: FocusHandle,
    pub(crate) eight_ball_sequence: crate::eight_ball::Sequence,
    eight_ball_last_key: Option<std::time::Instant>,
    eight_ball_fortune: crate::eight_ball::Fortune,
    /// The Edit Mode unlock prompt is open.
    pub unlock_prompt: bool,
    /// The prompt's "don't show this again" choice for this opening.
    pub unlock_prompt_dont_ask: bool,
    pub editor: Option<Entity<Editor>>,
    pub show_editor: bool,
    close_prompt_pending: bool,
    text_request: u64,
    pub list_focus: FocusHandle,
    pub inspector_focus: FocusHandle,
    pub list_scroll: UniformListScrollHandle,
    pub compact_pane: CompactPane,
    pub hide_inspector: bool,
    pub hide_tree: bool,
    pub prefs: Preferences,
    /// The IJM loopback MCP server, when the user has enabled it.
    pub ijm: Option<crate::ijm::IjmHost>,
    pub ijm_error: Option<String>,
    pub(crate) pending_ijm_reveal: Option<crate::ijm::IjmReveal>,
    pub history: Vec<Recent>,
    pub feedback: Feedback,
    pub scheduler: Scheduler,
    /// Long-lived threads the scheduler starts jobs on.
    background_pool: WorkerPool,
    /// Whether GTA V Enhanced was last launched with BattlEye.
    pub battle_eye: BattlEyeState,
    pub battle_eye_dismissed: bool,
    battle_eye_request: u64,
    /// A CyberLeek file was found; VICE warns and closes itself.
    pub wanted_level: Option<dead_hand::WantedFile>,
    pub busted_seconds: u32,
    /// Ten leak detections raise the hidden six-star easter egg.
    pub crime_reported: bool,
    pub crime_stars: usize,
    apb_serial: u64,
    /// Independent, non-resettable tripwire for the watchdog.
    six_stars: Arc<AtomicBool>,
    /// Unsaved drafts found after an unexpected close, waiting for a choice.
    pub recovery: Option<recovery::Snapshot>,
    /// Set after a checkpoint write fails; the next success clears it.
    recovery_write_failed: bool,
    pub store: SettingsStore,
    pub prefs_writable: bool,
    /// A failed load may be retried unless the file is actually corrupt.
    prefs_retryable: bool,
    history_writable: bool,
    generation: u64,
    open_request: u64,
    pub navigation_epoch: u64,
}

/// Why an export stopped before writing its destination file.
enum ExportFailure {
    TooLarge,
    Read(io::Error),
    /// A format detail such as an unknown texture layout.
    Message(String),
}

/// Writes through a temporary file in the destination folder, then replaces
/// the chosen path in one step.
fn write_export_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

/// Reads a DDS file's exact bytes for export, applying the preview size limit.
fn read_dds_export(project: &Project, path: &Path) -> Result<Vec<u8>, ExportFailure> {
    let range = project
        .read_asset_range(path, 0, texture::MAX_TEXTURE_BYTES as usize)
        .map_err(ExportFailure::Read)?;
    if range.len > texture::MAX_TEXTURE_BYTES {
        return Err(ExportFailure::TooLarge);
    }
    if range.bytes.len() as u64 != range.len {
        return Err(ExportFailure::Read(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "the asset changed while exporting",
        )));
    }
    Ok(range.bytes)
}

/// A safe suggested file name for a DDS export.
fn dds_export_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let name = cleaned.trim();
    let name = if name.is_empty() { fallback } else { name };
    if name.to_ascii_lowercase().ends_with(".dds") {
        name.to_owned()
    } else {
        format!("{name}.dds")
    }
}

/// Canonicalizes an archive's path so the GUI and IJM cannot take two locks on
/// one file through different spellings, junctions, or Windows short names.
pub(crate) fn archive_lock_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The one-step backup kept beside an archive that VICE rewrote.
fn archive_backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".vice.bak");
    path.with_file_name(name)
}

pub(crate) fn archive_has_backup(path: &Path) -> bool {
    archive_backup_path(path).is_file()
}

/// Removes the previous backup, refusing to delete an unrelated file that
/// happens to share the reserved name.
/// Recognises a backup even when its table of contents is encrypted; the key
/// is only needed to read it, not to keep it.
fn backup_is_archive(path: &Path) -> Result<(), String> {
    if rpf::parse_any_file(path).is_ok() {
        return Ok(());
    }
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut head = [0u8; 20];
    let read = file.read(&mut head).map_err(|error| error.to_string())?;
    if rpf::img3_header(&head[..read]).is_some() {
        return Ok(());
    }
    let header = rpf::parse_header(&head[..read]).ok_or_else(|| "not an RPF archive".to_owned())?;
    if rpf::is_writable(&header) {
        Ok(())
    } else {
        Err("not a readable or encrypted RPF archive".into())
    }
}

fn remove_old_backup(backup: &Path) -> Result<(), String> {
    if !backup.is_file() {
        return Ok(());
    }
    backup_is_archive(backup).map_err(|reason| {
        format!(
            "{} already exists and is not a VICE backup ({reason})",
            backup.display()
        )
    })?;
    std::fs::remove_file(backup).map_err(|error| error.to_string())
}

/// An archive prepared for rewriting: unencrypted archives use the file
/// directly; encrypted archives are opened through a decrypted working copy.
struct WriteSource {
    archive: rpf::RpfArchive,
    source: PathBuf,
    key: Option<[u8; game_keys::KEY_BYTES]>,
    encryption: u32,
    _working: Option<tempfile::NamedTempFile>,
}

impl Drop for WriteSource {
    fn drop(&mut self) {
        if let Some(key) = &mut self.key {
            key.fill(0);
        }
    }
}

fn decrypt_archive_ranges(
    version: u32,
    header: &RpfHeader,
    toc: &mut [u8],
    key: &[u8; game_keys::KEY_BYTES],
) -> Result<(), String> {
    match version {
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf2);
        }
        rpf::RPF4_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf4);
        }
        rpf::RPF6_MAGIC => {
            let body = toc
                .get_mut(16..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::decrypt_archive(body, key, game_keys::KeyLayout::Rpf6);
        }
        rpf::RPF7_MAGIC => {
            let entries_start = 16usize;
            let entries_size = (header.entries as usize)
                .checked_mul(16)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let names_start = entries_start
                .checked_add(entries_size)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let names_end = names_start
                .checked_add(header.size as usize)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let entry_bytes = toc
                .get_mut(entries_start..names_start)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::decrypt_archive(entry_bytes, key, game_keys::KeyLayout::Rpf7Aes);
            let name_bytes = toc
                .get_mut(names_start..names_end)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::decrypt_archive(name_bytes, key, game_keys::KeyLayout::Rpf7Aes);
        }
        _ => return Err("this archive version cannot be edited".into()),
    }
    Ok(())
}

fn encrypt_archive_ranges(
    version: u32,
    header: &RpfHeader,
    toc: &mut [u8],
    key: &[u8; game_keys::KEY_BYTES],
) -> Result<(), String> {
    match version {
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::encrypt_archive(body, key, game_keys::KeyLayout::Rpf2);
        }
        rpf::RPF4_MAGIC => {
            let body = toc
                .get_mut(0x800..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::encrypt_archive(body, key, game_keys::KeyLayout::Rpf4);
        }
        rpf::RPF6_MAGIC => {
            let body = toc
                .get_mut(16..)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::encrypt_archive(body, key, game_keys::KeyLayout::Rpf6);
        }
        rpf::RPF7_MAGIC => {
            let entries_start = 16usize;
            let entries_size = (header.entries as usize)
                .checked_mul(16)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let names_start = entries_start
                .checked_add(entries_size)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let names_end = names_start
                .checked_add(header.size as usize)
                .ok_or_else(|| "the table of contents is too large".to_owned())?;
            let entry_bytes = toc
                .get_mut(entries_start..names_start)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::encrypt_archive(entry_bytes, key, game_keys::KeyLayout::Rpf7Aes);
            let name_bytes = toc
                .get_mut(names_start..names_end)
                .ok_or_else(|| "the table of contents is incomplete".to_owned())?;
            game_keys::encrypt_archive(name_bytes, key, game_keys::KeyLayout::Rpf7Aes);
        }
        _ => return Err("this archive version cannot be edited".into()),
    }
    Ok(())
}

/// Finds the key and produces a working copy whose table of contents is
/// plaintext, so the existing writers can plan and rewrite it.
fn prepare_write_source(
    project: &Project,
    path: &Path,
    last_game: Option<&Path>,
    allow_keys: bool,
    cancel: &CancelToken,
) -> Result<WriteSource, String> {
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut head = [0u8; 20];
    let read = file.read(&mut head).map_err(|error| error.to_string())?;
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
        && rpf::img3_header(&head[..read]).is_some()
    {
        return prepare_img3_write(project, path, last_game, allow_keys, cancel);
    }
    let header = rpf::parse_header(&head[..read]).ok_or_else(|| "not an RPF archive".to_owned())?;
    if rpf::is_readable(&header) {
        let archive = rpf::parse_any_file(path)?;
        return Ok(WriteSource {
            archive,
            source: path.to_path_buf(),
            key: None,
            encryption: header.encryption,
            _working: None,
        });
    }
    if !rpf::is_decryptable(&header) {
        return Err("this archive cannot be edited".into());
    }
    if !allow_keys {
        return Err("local game keys are disabled".into());
    }
    let need = rpf::toc_length(&header)
        .filter(|need| *need <= rpf::MAX_TOC_BYTES)
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let need =
        usize::try_from(need).map_err(|_| "the table of contents is too large".to_owned())?;
    let mut toc = vec![0u8; need];
    file.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    let key = archive_key_from_local_game(project, last_game, &header, &toc, cancel)
        .map_err(|_| "the archive key was not found in a local game executable".to_owned())?;
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    decrypt_archive_ranges(header.version, &header, &mut toc, &key)?;
    let debug = if header.version == rpf::RPF6_MAGIC && header.debug_offset != 0 {
        file.seek(SeekFrom::Start(header.debug_offset))
            .map_err(|error| error.to_string())?;
        let mut debug = Vec::new();
        file.take(rpf::MAX_RPF6_NAMES + 1)
            .read_to_end(&mut debug)
            .map_err(|error| error.to_string())?;
        if debug.len() as u64 > rpf::MAX_RPF6_NAMES {
            return Err("the debug names are too large".into());
        }
        game_keys::decrypt_archive(&mut debug, &key, game_keys::KeyLayout::Rpf6);
        Some(debug)
    } else {
        None
    };
    match header.version {
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC | rpf::RPF4_MAGIC => {
            toc[16..20].copy_from_slice(&0u32.to_le_bytes())
        }
        rpf::RPF6_MAGIC => toc[12..16].copy_from_slice(&0u32.to_be_bytes()),
        _ => toc[12..16].copy_from_slice(&0u32.to_le_bytes()),
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let working = tempfile::Builder::new()
        .prefix(".vice-dec-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    std::fs::copy(path, working.path()).map_err(|error| error.to_string())?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .open(working.path())
        .map_err(|error| error.to_string())?;
    out.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    out.write_all(&toc).map_err(|error| error.to_string())?;
    if let Some(debug) = debug {
        out.seek(SeekFrom::Start(header.debug_offset))
            .map_err(|error| error.to_string())?;
        out.write_all(&debug).map_err(|error| error.to_string())?;
    }
    out.sync_all().map_err(|error| error.to_string())?;
    drop(out);
    let archive = rpf::parse_any_file(working.path())?;
    Ok(WriteSource {
        archive,
        source: working.path().to_path_buf(),
        key: Some(key),
        encryption: header.encryption,
        _working: Some(working),
    })
}

/// Re-encrypts a rewritten archive's table of contents and restores its
/// encryption marker.
fn prepare_img3_write(
    project: &Project,
    path: &Path,
    last_game: Option<&Path>,
    allow_keys: bool,
    cancel: &CancelToken,
) -> Result<WriteSource, String> {
    let head = read_file_range(path, 0, 64)?;
    let header = rpf::img3_header(&head).ok_or_else(|| "not an IMG3 archive".to_owned())?;
    if header.encryption == 0 {
        let end = rpf::IMG3_HEADER_BYTES + usize::try_from(header.size).unwrap_or(usize::MAX);
        if end as u64 > rpf::MAX_TOC_BYTES {
            return Err("the IMG3 table is too large".into());
        }
        let toc = read_file_range(path, 0, end)?;
        let archive = rpf::parse_img3(&toc).map_err(|error| error.to_string())?;
        return Ok(WriteSource {
            archive,
            source: path.to_path_buf(),
            key: None,
            encryption: 0,
            _working: None,
        });
    }
    if !allow_keys {
        return Err("local game keys are disabled".into());
    }
    let key = archive_key_from_local_game(project, last_game, &header, &head, cancel)
        .map_err(|_| "the archive key was not found in a local game executable".to_owned())?;
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let mut header_words = head[..16].to_vec();
    game_keys::decrypt_archive(&mut header_words, &key, game_keys::KeyLayout::Img3);
    let table_len = usize::try_from(u32::from_le_bytes(header_words[12..16].try_into().unwrap()))
        .map_err(|_| "the IMG3 table is too large".to_owned())?;
    let end = rpf::IMG3_HEADER_BYTES + table_len;
    if end as u64 > rpf::MAX_TOC_BYTES {
        return Err("the IMG3 table is too large".into());
    }
    let mut toc = read_file_range(path, 0, end)?;
    toc[..16].copy_from_slice(&header_words);
    game_keys::decrypt_archive(
        &mut toc[rpf::IMG3_HEADER_BYTES..end],
        &key,
        game_keys::KeyLayout::Img3,
    );
    let archive = rpf::parse_img3(&toc).map_err(|error| error.to_string())?;
    Ok(WriteSource {
        archive,
        source: path.to_path_buf(),
        key: Some(key),
        encryption: 0xFFFF_FFFF,
        _working: None,
    })
}

fn encrypt_written_archive(
    path: &Path,
    key: &[u8; game_keys::KEY_BYTES],
    encryption: u32,
) -> Result<(), String> {
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    let mut head = [0u8; 20];
    let read = file.read(&mut head).map_err(|error| error.to_string())?;
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
        && let Some(header) = rpf::img3_header(&head[..read])
    {
        if header.encryption != 0 {
            return Err("the IMG3 is already encrypted".into());
        }
        let end = rpf::IMG3_HEADER_BYTES + usize::try_from(header.size).unwrap_or(usize::MAX);
        if end as u64 > rpf::MAX_TOC_BYTES {
            return Err("the IMG3 table is too large".into());
        }
        let mut toc = vec![0u8; end];
        file.seek(SeekFrom::Start(0))
            .map_err(|error| error.to_string())?;
        file.read_exact(&mut toc)
            .map_err(|error| error.to_string())?;
        let mut header_words = toc[..16].to_vec();
        game_keys::encrypt_archive(&mut header_words, key, game_keys::KeyLayout::Img3);
        toc[..16].copy_from_slice(&header_words);
        game_keys::encrypt_archive(
            &mut toc[rpf::IMG3_HEADER_BYTES..end],
            key,
            game_keys::KeyLayout::Img3,
        );
        file.seek(SeekFrom::Start(0))
            .map_err(|error| error.to_string())?;
        file.write_all(&toc).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let header = rpf::parse_header(&head[..read]).ok_or_else(|| "not an RPF archive".to_owned())?;
    let need = rpf::toc_length(&header)
        .filter(|need| *need <= rpf::MAX_TOC_BYTES)
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let need =
        usize::try_from(need).map_err(|_| "the table of contents is too large".to_owned())?;
    let mut toc = vec![0u8; need];
    file.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    encrypt_archive_ranges(header.version, &header, &mut toc, key)?;
    match header.version {
        rpf::RPF2_MAGIC | rpf::RPF3_MAGIC | rpf::RPF4_MAGIC => {
            toc[16..20].copy_from_slice(&encryption.to_le_bytes())
        }
        rpf::RPF6_MAGIC => toc[12..16].copy_from_slice(&encryption.to_be_bytes()),
        _ => toc[12..16].copy_from_slice(&encryption.to_le_bytes()),
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    file.write_all(&toc).map_err(|error| error.to_string())?;
    if header.version == rpf::RPF6_MAGIC && header.debug_offset != 0 {
        let start = header.debug_offset;
        file.seek(SeekFrom::Start(start))
            .map_err(|error| error.to_string())?;
        let mut debug = Vec::new();
        file.read_to_end(&mut debug)
            .map_err(|error| error.to_string())?;
        game_keys::encrypt_archive(&mut debug, key, game_keys::KeyLayout::Rpf6);
        file.seek(SeekFrom::Start(start))
            .map_err(|error| error.to_string())?;
        file.write_all(&debug).map_err(|error| error.to_string())?;
    }
    file.sync_all().map_err(|error| error.to_string())
}

fn parse_written_img3(
    path: &Path,
    key: Option<&[u8; game_keys::KEY_BYTES]>,
) -> Result<rpf::RpfArchive, String> {
    let head = read_file_range(path, 0, 64)?;
    let header = rpf::img3_header(&head).ok_or_else(|| "not an IMG3 archive".to_owned())?;
    if header.encryption == 0 {
        let end = rpf::IMG3_HEADER_BYTES
            + usize::try_from(header.size).map_err(|_| "the IMG3 table is too large")?;
        let toc = read_file_range(path, 0, end)?;
        return rpf::parse_img3(&toc).map_err(|error| error.to_string());
    }
    let key = key.ok_or_else(|| "the IMG3 key is missing".to_owned())?;
    let mut header_words = head[..16].to_vec();
    game_keys::decrypt_archive(&mut header_words, key, game_keys::KeyLayout::Img3);
    let table_len = usize::try_from(u32::from_le_bytes(header_words[12..16].try_into().unwrap()))
        .map_err(|_| "the IMG3 table is too large")?;
    let end = rpf::IMG3_HEADER_BYTES + table_len;
    let mut toc = read_file_range(path, 0, end)?;
    toc[..16].copy_from_slice(&header_words);
    game_keys::decrypt_archive(
        &mut toc[rpf::IMG3_HEADER_BYTES..end],
        key,
        game_keys::KeyLayout::Img3,
    );
    rpf::parse_img3(&toc).map_err(|error| error.to_string())
}

/// Parses a rewritten archive, decrypting its table of contents when the
/// source was encrypted.
fn parse_written_archive(
    path: &Path,
    key: Option<&[u8; game_keys::KEY_BYTES]>,
) -> Result<rpf::RpfArchive, String> {
    let head = read_file_range(path, 0, 64)?;
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("img"))
        && rpf::img3_header(&head).is_some()
    {
        return parse_written_img3(path, key);
    }
    let Some(key) = key else {
        return rpf::parse_any_file(path);
    };
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut head = [0u8; 20];
    let read = file.read(&mut head).map_err(|error| error.to_string())?;
    let header = rpf::parse_header(&head[..read]).ok_or_else(|| "not an RPF archive".to_owned())?;
    let need = rpf::toc_length(&header)
        .filter(|need| *need <= rpf::MAX_TOC_BYTES)
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let need =
        usize::try_from(need).map_err(|_| "the table of contents is too large".to_owned())?;
    let mut toc = vec![0u8; need];
    file.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    decrypt_archive_ranges(header.version, &header, &mut toc, key)?;
    let debug = if header.version == rpf::RPF6_MAGIC && header.debug_offset != 0 {
        file.seek(SeekFrom::Start(header.debug_offset))
            .map_err(|error| error.to_string())?;
        let mut debug = Vec::new();
        file.take(rpf::MAX_RPF6_NAMES + 1)
            .read_to_end(&mut debug)
            .map_err(|error| error.to_string())?;
        if debug.len() as u64 > rpf::MAX_RPF6_NAMES {
            return Err("the debug names are too large".into());
        }
        game_keys::decrypt_archive(&mut debug, key, game_keys::KeyLayout::Rpf6);
        Some(debug)
    } else {
        None
    };
    rpf::parse_decrypted(&toc, debug.as_deref()).map_err(|error| error.to_string())
}

fn verify_replaced_entry(
    path: &Path,
    version: u32,
    entry_index: usize,
    expected_name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let verified = if version == rpf::IMG3_MAGIC {
        parse_written_img3(path, None)?
    } else {
        rpf::parse_any_file(path)?
    };
    rpf::validate_data_ranges(path, &verified)?;
    let check = verified
        .entries
        .get(entry_index)
        .ok_or_else(|| "the rewritten entry is missing".to_owned())?;
    if check.name != expected_name {
        return Err("the rewritten archive did not verify".into());
    }
    match check.kind {
        rpf::RpfEntryKind::Binary { .. } => {
            if check.size() != u32::try_from(bytes.len()).ok() {
                return Err("the rewritten archive did not verify".into());
            }
        }
        rpf::RpfEntryKind::Resource { .. } => {
            let spec = check
                .extract_spec()
                .ok_or_else(|| "the rewritten entry is missing".to_owned())?;
            let stored = read_file_range(path, spec.offset, spec.stored_size as usize)?;
            let extracted = rpf::prepare_extracted(&spec, &stored, verified.header.version)?;
            if extracted != bytes {
                return Err("the rewritten archive did not verify".into());
            }
        }
        rpf::RpfEntryKind::Directory { .. } => {
            return Err("the rewritten entry is not a file".into());
        }
    }
    Ok(())
}

struct ReplaceRequest<'a> {
    project: &'a Project,
    last_game: Option<&'a Path>,
    allow_keys: bool,
    path: &'a Path,
    entry_index: usize,
    expected_name: &'a str,
    replacement: &'a Path,
    cancel: &'a CancelToken,
}

/// Replaces one archive entry from a project file. Used by IJM's guarded write
/// tools; the replacement is read from disk by the same verified writer as the
/// archive surface.
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_archive_from_project_file(
    project: &Project,
    last_game: Option<&Path>,
    allow_keys: bool,
    path: &Path,
    entry_index: usize,
    expected_name: &str,
    replacement: &Path,
    cancel: &CancelToken,
) -> Result<(), String> {
    let source = project.root.join(path);
    let replacement = project.root.join(replacement);
    replace_archive_on_disk(ReplaceRequest {
        project,
        last_game,
        allow_keys,
        path: &source,
        entry_index,
        expected_name,
        replacement: &replacement,
        cancel,
    })
}

/// Deletes one archive entry from IJM. The same verified temporary/backup path
/// as the archive surface is used.
pub(crate) fn delete_archive_from_project(
    project: &Project,
    last_game: Option<&Path>,
    allow_keys: bool,
    path: &Path,
    entry: usize,
    expected_name: &str,
    cancel: &CancelToken,
) -> Result<(), String> {
    let disk_path = project.root.join(path);
    let source = prepare_write_source(project, &disk_path, last_game, allow_keys, cancel)?;
    let parsed = &source.archive;
    let current = parsed
        .entries
        .get(entry)
        .ok_or_else(|| "the entry index is out of range".to_owned())?;
    if current.name != expected_name {
        return Err("the archive changed while deleting".into());
    }
    let parent = disk_path.parent().unwrap_or_else(|| Path::new("."));
    let temp = tempfile::Builder::new()
        .prefix(".vice-rpf-")
        .suffix(&archive_temp_suffix(&disk_path))
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    if parsed.header.version == rpf::IMG3_MAGIC {
        rpf::edit_img3(
            &source.source,
            temp.path(),
            parsed,
            rpf::Img3Edit::Delete { index: entry },
        )?;
    } else if parsed.header.version == rpf::RPF7_MAGIC {
        rpf::delete_rpf7_entry(&source.source, temp.path(), parsed, entry)?;
    } else {
        rpf::delete_legacy_entry(&source.source, temp.path(), parsed, entry)?;
    }
    if let Some(key) = &source.key {
        encrypt_written_archive(temp.path(), key, source.encryption)?;
    }
    let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
    if verified.entries.len() >= parsed.entries.len() {
        return Err("the rewritten archive did not verify".into());
    }
    commit_archive(temp, &disk_path, &verified)
}

/// Adds a project file to an archive folder from IJM.
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_archive_from_project_file(
    project: &Project,
    last_game: Option<&Path>,
    allow_keys: bool,
    path: &Path,
    parent: usize,
    name: &str,
    source_path: &Path,
    resource: bool,
    cancel: &CancelToken,
) -> Result<(), String> {
    let bytes = std::fs::read(project.root.join(source_path)).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > rpf::MAX_EXTRACT_BYTES {
        return Err("the file is too large".into());
    }
    let disk_path = project.root.join(path);
    let source = prepare_write_source(project, &disk_path, last_game, allow_keys, cancel)?;
    let parsed = &source.archive;
    let parent_entry = parsed
        .entries
        .get(parent)
        .ok_or_else(|| "the destination folder is out of range".to_owned())?;
    if !parent_entry.is_dir() {
        return Err("the destination is not an archive folder".into());
    }
    let temp = tempfile::Builder::new()
        .prefix(".vice-rpf-")
        .suffix(&archive_temp_suffix(&disk_path))
        .tempfile_in(disk_path.parent().unwrap_or_else(|| Path::new(".")))
        .map_err(|error| error.to_string())?;
    if parsed.header.version == rpf::IMG3_MAGIC {
        rpf::edit_img3(
            &source.source,
            temp.path(),
            parsed,
            rpf::Img3Edit::Add {
                name: name.to_owned(),
                bytes,
                resource,
            },
        )?;
    } else if parsed.header.version == rpf::RPF7_MAGIC {
        if resource {
            rpf::add_rpf7_resource(&source.source, temp.path(), parsed, parent, name, bytes)?;
        } else {
            rpf::add_rpf7_file(&source.source, temp.path(), parsed, parent, name, bytes)?;
        }
    } else {
        let entry = if resource {
            rpf::LegacyNew::Resource(bytes)
        } else {
            rpf::LegacyNew::Binary(bytes)
        };
        rpf::add_legacy_entry(&source.source, temp.path(), parsed, parent, name, entry)?;
    }
    if let Some(key) = &source.key {
        encrypt_written_archive(temp.path(), key, source.encryption)?;
    }
    let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
    if !verified
        .entries
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case(name))
    {
        return Err("the added archive entry did not verify".into());
    }
    commit_archive(temp, &disk_path, &verified)
}

/// Rewrites the archive beside itself, verifies the result, and swaps it in
/// after keeping the original as `<archive>.vice.bak`.
fn replace_archive_on_disk(request: ReplaceRequest<'_>) -> Result<(), String> {
    let ReplaceRequest {
        project,
        last_game,
        allow_keys,
        path,
        entry_index,
        expected_name,
        replacement,
        cancel,
    } = request;
    let metadata = std::fs::metadata(replacement).map_err(|error| error.to_string())?;
    if metadata.len() > rpf::MAX_EXTRACT_BYTES {
        return Err("the replacement file is too large".into());
    }
    let bytes = std::fs::read(replacement).map_err(|error| error.to_string())?;
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let source = prepare_write_source(project, path, last_game, allow_keys, cancel)?;
    let archive = &source.archive;
    let entry = archive
        .entries
        .get(entry_index)
        .ok_or_else(|| "the entry index is out of range".to_owned())?;
    if entry.name != expected_name {
        return Err("the archive changed while replacing".into());
    }
    if source.key.is_some()
        && archive.header.version == rpf::RPF7_MAGIC
        && source.encryption == rpf::ENCRYPTION_AES
        && matches!(entry.kind, rpf::RpfEntryKind::Resource { .. })
        && entry.name.to_ascii_lowercase().ends_with(".ysc")
    {
        return Err("encrypted file data is not supported".into());
    }
    // A DDS chosen for a resource is converted before the rewrite; other
    // entry types still take the chosen file's bytes verbatim.
    let bytes = if matches!(entry.kind, rpf::RpfEntryKind::Resource { .. }) {
        prepare_archive_resource_bytes(archive.header.version, expected_name, bytes)?
    } else {
        bytes
    };
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let suffix = archive_temp_suffix(path);
    let temp = tempfile::Builder::new()
        .prefix(".vice-rpf-")
        .suffix(&suffix)
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    if archive.header.version == rpf::IMG3_MAGIC {
        rpf::edit_img3(
            &source.source,
            temp.path(),
            archive,
            rpf::Img3Edit::Replace {
                index: entry_index,
                bytes: bytes.clone(),
                resource: matches!(entry.kind, rpf::RpfEntryKind::Resource { .. }),
            },
        )?;
    } else if archive.header.version == rpf::RPF7_MAGIC {
        match entry.kind {
            rpf::RpfEntryKind::Binary {
                encrypted: false, ..
            } => {
                rpf::replace_rpf7_entry(&source.source, temp.path(), archive, entry_index, &bytes)?
            }
            rpf::RpfEntryKind::Resource { .. } => rpf::replace_rpf7_resource(
                &source.source,
                temp.path(),
                archive,
                entry_index,
                &bytes,
            )?,
            _ => return Err("this entry cannot be replaced".into()),
        }
    } else {
        let replacement = match entry.kind {
            rpf::RpfEntryKind::Binary { .. } => rpf::LegacyNew::Binary(bytes.clone()),
            rpf::RpfEntryKind::Resource { .. } => rpf::LegacyNew::Resource(bytes.clone()),
            _ => return Err("this entry cannot be replaced".into()),
        };
        rpf::replace_legacy_entry(
            &source.source,
            temp.path(),
            archive,
            entry_index,
            replacement,
        )?;
    }
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    if let Some(key) = &source.key {
        encrypt_written_archive(temp.path(), key, source.encryption)?;
    }
    let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
    rpf::validate_data_ranges(temp.path(), &verified)?;
    let check = verified
        .entries
        .get(entry_index)
        .ok_or_else(|| "the rewritten entry is missing".to_owned())?;
    if check.name != expected_name {
        return Err("the rewritten archive did not verify".into());
    }
    match check.kind {
        rpf::RpfEntryKind::Binary { .. } => {
            if check.size() != Some(bytes.len() as u32) {
                return Err("the rewritten archive did not verify".into());
            }
        }
        rpf::RpfEntryKind::Resource { .. } => {
            let spec = check
                .extract_spec()
                .ok_or_else(|| "the rewritten entry is missing".to_owned())?;
            let stored = read_file_range(temp.path(), spec.offset, spec.stored_size as usize)?;
            let extracted = rpf::prepare_extracted(&spec, &stored, verified.header.version)?;
            if extracted != bytes {
                return Err("the rewritten archive did not verify".into());
            }
        }
        rpf::RpfEntryKind::Directory { .. } => {
            return Err("the rewritten entry is not a file".to_owned());
        }
    }
    commit_archive(temp, path, &verified)
}

/// Reads an exact byte range from an archive or file.
fn read_file_range(path: &Path, offset: u64, len: usize) -> Result<Vec<u8>, String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// Reads one project DDS and writes its single-texture dictionary beside it.
fn convert_one_dds(
    project: &Project,
    source: &Path,
    target: &Path,
    extension: &str,
    cancel: &CancelToken,
) -> Result<(), String> {
    let probe = project
        .read_asset_range(source, 0, 0)
        .map_err(|error| error.to_string())?;
    let len = probe.len;
    if len == 0 {
        return Err("the file is not a DDS texture".into());
    }
    if len > texture::MAX_TEXTURE_BYTES {
        return Err("the DDS is too large".into());
    }
    let range = project
        .read_asset_range(source, 0, len as usize)
        .map_err(|error| error.to_string())?;
    if range.bytes.len() as u64 != len {
        return Err("the DDS mip data does not match its header".into());
    }
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let dds = texture::parse_dds_texture(&range.bytes)?;
    let name = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "texture".into());
    let file = if extension == "ytd" {
        ytd::build_from_dds(&dds, &name)?
    } else {
        wtd::build_from_dds(&dds, &name)?
    };
    write_new_project_file(project, target, &file)
}

/// Writes a new file beside existing project files without replacing one.
pub(crate) fn write_new_project_file(
    project: &Project,
    relative: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    let target = project.root.join(relative);
    if target.symlink_metadata().is_ok() {
        return Err("a file with this name already exists".into());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "the target escaped the project".to_owned())?;
    let mut file = tempfile::Builder::new()
        .prefix(".vice-convert-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    match file.persist_noclobber(&target) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err("a file with this name already exists".into())
        }
        Err(error) => Err(error.error.to_string()),
    }
}

/// Reads DDS files chosen for a dictionary import and derives unique names.
fn collect_texture_additions(
    chosen: &[PathBuf],
    used: &mut HashSet<String>,
    cancel: &CancelToken,
) -> Result<Vec<(String, texture::DdsTexture)>, String> {
    let mut additions = Vec::with_capacity(chosen.len());
    for dds_path in chosen {
        let dds = read_dds_texture(dds_path, cancel)?;
        let stem = dds_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "texture".into());
        additions.push((unique_texture_name(&stem, used), dds));
    }
    Ok(additions)
}

/// Reads and parses one DDS texture with the same limits as conversion.
fn read_dds_texture(path: &Path, cancel: &CancelToken) -> Result<texture::DdsTexture, String> {
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > texture::MAX_TEXTURE_BYTES {
        return Err("the DDS is too large".into());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    texture::parse_dds_texture(&bytes)
}

/// Builds a dictionary-safe texture name from a DDS file stem, adding a numeric
/// suffix when the dictionary already uses that name.
fn unique_texture_name(stem: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = stem
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    base = base.trim().to_owned();
    if base.is_empty() {
        base = "texture".to_owned();
    }
    truncate_texture_name(&mut base, 255);
    let mut name = base.clone();
    let mut suffix = 2;
    while used.contains(&name.to_lowercase()) {
        let suffix_text = format!("_{suffix}");
        let mut candidate = base.clone();
        truncate_texture_name(&mut candidate, 255 - suffix_text.len());
        candidate.push_str(&suffix_text);
        name = candidate;
        suffix += 1;
    }
    used.insert(name.to_lowercase());
    name
}

fn truncate_texture_name(name: &mut String, limit: usize) {
    if name.len() <= limit {
        return;
    }
    let mut end = limit;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name.truncate(end);
}

/// Writes a rebuilt texture dictionary over its project file. The previous
/// file is kept as `<file>.vice.bak` after checking that an existing backup
/// really is a dictionary.
pub(crate) fn write_dictionary_file(
    project: &Project,
    relative: &Path,
    bytes: &[u8],
    is_wtd: bool,
) -> Result<(), String> {
    let target = project.root.join(relative);
    let metadata = target
        .symlink_metadata()
        .map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("the target is not a regular file".into());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "the target escaped the project".to_owned())?;
    let name = target
        .file_name()
        .ok_or_else(|| "the target has no name".to_owned())?
        .to_string_lossy();
    let backup = target.with_file_name(format!("{name}.vice.bak"));
    if backup.symlink_metadata().is_ok() {
        let old = std::fs::read(&backup).map_err(|error| error.to_string())?;
        let valid = if is_wtd {
            wtd::parse(&old).is_ok()
        } else {
            ytd::parse(&old).is_ok()
        };
        if !valid {
            return Err("the backup file is not a VICE dictionary backup".into());
        }
        std::fs::remove_file(&backup).map_err(|error| error.to_string())?;
    }
    let mut file = tempfile::Builder::new()
        .prefix(".vice-dict-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    std::fs::copy(&target, &backup).map_err(|error| error.to_string())?;
    file.persist(&target)
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

fn texture_import_extension(game: Game) -> Option<&'static str> {
    match game {
        Game::GtaVLegacy => Some("ytd"),
        Game::GtaIv => Some("wtd"),
        _ => None,
    }
}

/// Verifies a rewritten archive and swaps it into place after keeping the
/// previous archive as `<archive>.vice.bak`.
fn archive_temp_suffix(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| format!(".{extension}"))
        .unwrap_or_default()
}

#[cfg(windows)]
fn commit_archive(
    temp: tempfile::NamedTempFile,
    path: &Path,
    verified: &rpf::RpfArchive,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};

    rpf::validate_data_ranges(temp.path(), verified)?;
    let backup = archive_backup_path(path);
    remove_old_backup(&backup)?;
    let wide = |value: &Path| {
        value
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let replaced = wide(path);
    let replacement = temp.into_temp_path();
    let replacement_wide = wide(replacement.as_ref());
    let backup_wide = wide(&backup);
    let ok = unsafe {
        ReplaceFileW(
            replaced.as_ptr(),
            replacement_wide.as_ptr(),
            backup_wide.as_ptr(),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn commit_archive(
    temp: tempfile::NamedTempFile,
    path: &Path,
    verified: &rpf::RpfArchive,
) -> Result<(), String> {
    rpf::validate_data_ranges(temp.path(), verified)?;
    let backup = archive_backup_path(path);
    remove_old_backup(&backup)?;
    std::fs::rename(path, &backup).map_err(|error| error.to_string())?;
    match temp.persist(path) {
        Ok(_) => Ok(()),
        Err(error) => {
            let rollback = std::fs::rename(&backup, path);
            match rollback {
                Ok(()) => Err(error.error.to_string()),
                Err(rollback) => Err(format!(
                    "{} (the archive was moved to {} but restoring it failed: {})",
                    error.error,
                    backup.display(),
                    rollback
                )),
            }
        }
    }
}

/// Moves one file or folder to the Windows Recycle Bin.
#[cfg(windows)]
pub(crate) fn recycle_entry(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };

    let mut from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_mut_ptr() as *const u16,
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16,
        ..Default::default()
    };
    // SAFETY: the operation and its path buffer live through this synchronous call.
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    if operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::other("The Recycle Bin operation was cancelled."));
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn recycle_entry(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Merges the current editor drafts with crash drafts still waiting in the
/// recovery banner. The editor's version wins when both cover the same file.
fn recovery_drafts_for_autosave(
    mut drafts: Vec<recovery::Draft>,
    pending: Option<&recovery::Snapshot>,
) -> Vec<recovery::Draft> {
    if let Some(pending) = pending {
        for pending_draft in &pending.drafts {
            if !drafts
                .iter()
                .any(|draft| draft.relative == pending_draft.relative)
            {
                drafts.push(pending_draft.clone());
            }
        }
    }
    drafts
}

impl Shell {
    /// Cancels work that belongs to a centre surface being replaced.
    fn cancel_surface_jobs(&mut self) {
        self.scheduler.cancel_prefix("ytd-");
        self.scheduler.cancel_prefix("wtd-");
        self.scheduler.cancel_prefix("texture-decode:");
        self.scheduler.cancel_prefix("model-preview:");
        self.model_preview = None;
        self.scheduler.cancel_prefix("report-");
        self.scheduler.cancel_prefix("hex:");
        self.scheduler.cancel_prefix("text-open:");
        // Invalidate the request id as well, so a cancelled read cannot post
        // a stale "cancelled" error over the surface that just opened.
        self.text_request += 1;
        self.scheduler.cancel_key("archive-read");
        self.scheduler.cancel_key("extract-all");
        self.scheduler.cancel_prefix("extract:");
        self.scheduler.cancel_prefix("rpf-preview:");
        self.scheduler.cancel_prefix("rpf-sniff:");
        self.scheduler.cancel_prefix("nested-read:");
        self.scheduler.cancel_key("conflict-scan");
        self.scheduler.cancel_prefix("dictionary-");
        self.hashgen = None;
    }

    pub fn forget(&mut self, index: usize, cx: &mut Context<Self>) {
        self.history.remove(index);
        self.feedback = self.persist_history(Feedback::Status("status.recent_removed"));
        cx.notify();
    }

    fn persist_history(&self, success: Feedback) -> Feedback {
        if !self.history_writable {
            return Feedback::error(tf(
                "error.history_session_only",
                &[(
                    "path",
                    &self.store.0.join("history.json").display().to_string(),
                )],
            ));
        }
        match self.store.save_history(&self.history) {
            Ok(()) => success,
            Err(err) => storage_write_error(&self.store.0.join("history.json"), &err),
        }
    }

    pub fn new(store: SettingsStore, cx: &mut Context<Self>) -> Self {
        let prefs = store.preferences_recovering();
        let history = store.history_recovering();
        let crash_report = crate::crash::take_pending(&store.0);
        // Words the startup messages below in the saved or system language.
        let language = prefs
            .as_ref()
            .ok()
            .map(|(prefs, _)| prefs)
            .and_then(|prefs| prefs.language.as_deref())
            .and_then(Language::from_code)
            .unwrap_or_else(Language::system);
        let locale_error = i18n::set_language(language, i18n::locale_dir().as_deref())
            .err()
            .map(|reason| {
                tf(
                    "error.locale_file",
                    &[("language", language.native_name()), ("reason", &reason)],
                )
            });
        let errors = [
            ("settings.json", prefs.as_ref().err()),
            ("history.json", history.as_ref().err()),
        ]
        .into_iter()
        .filter_map(|(file, error)| {
            error.map(|err| {
                tf(
                    "error.load_storage",
                    &[
                        ("path", &store.0.join(file).display().to_string()),
                        ("reason", &read_reason(err)),
                    ],
                )
            })
        })
        .chain(
            [
                (
                    "settings.json",
                    prefs.as_ref().is_ok_and(|(_, recovered)| *recovered),
                ),
                (
                    "history.json",
                    history.as_ref().is_ok_and(|(_, recovered)| *recovered),
                ),
            ]
            .into_iter()
            .filter(|(_, recovered)| *recovered)
            .map(|(file, _)| {
                tf(
                    "error.storage_recovered",
                    &[
                        ("path", &store.0.join(file).display().to_string()),
                        (
                            "backup",
                            &store.0.join(format!("{file}.bak")).display().to_string(),
                        ),
                    ],
                )
            }),
        )
        .chain(crash_report.map(|path| {
            tf(
                "error.crash_report",
                &[("path", &path.display().to_string())],
            )
        }))
        .chain(locale_error)
        .collect::<Vec<_>>();
        let background_jobs = prefs
            .as_ref()
            .ok()
            .and_then(|(prefs, _)| prefs.background_jobs);
        let mut scheduler_config = SchedulerConfig::default();
        if let Some(jobs) = background_jobs {
            scheduler_config.max_running = jobs.clamp(2, MAX_BACKGROUND_JOBS);
        }
        let background_pool = WorkerPool::new(scheduler_config.max_running);
        // GPUI's test context can only wait for tasks on its own executor;
        // production jobs use VICE's fixed worker threads instead.
        #[cfg(test)]
        let scheduler = {
            let executor = cx.background_executor().clone();
            Scheduler::new(
                move |job, _priority| {
                    executor.spawn(async move { job() }).detach();
                },
                scheduler_config,
            )
        };
        #[cfg(not(test))]
        let scheduler = Scheduler::new(background_pool.spawner(), scheduler_config);
        let mut shell = Self {
            page: Page::Home,
            command_palette: None,
            mods: Vec::new(),
            mods_error: None,
            mod_selected: None,
            mod_review: None,
            mod_queue: VecDeque::new(),
            mod_reading: false,
            mods_busy: None,
            mod_drop_active: false,
            mods_job: 0,
            mod_review_focus: cx.focus_handle().tab_stop(true),
            ui_debug: false,
            debug_battleye: false,
            debug_recovery: false,
            debug_game_block: false,
            debug_busted: false,
            mouse: None,
            debug_menu: false,
            debug_menu_selected: 0,
            debug_menu_focus: cx.focus_handle().tab_stop(true),
            debug_menu_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            selected_game: None,
            project: None,
            browser: Browser::default(),
            asset_filter: None,
            archive_filter: None,
            sha_reference: None,
            search: None,
            search_index: None,
            file_prompt: None,
            delete_prompt: None,
            archive_index: None,
            hashgen: None,
            hex: None,
            hex_id: 0,
            report: None,
            conflicts: None,
            report_request: 0,
            headers: None,
            texture_preview: None,
            texture_request: 0,
            model_preview: None,
            model_preview_request: 0,
            ytd: None,
            ytd_request: 0,
            new_project: None,
            new_project_request: 0,
            rpf: None,
            rpf_request: 0,
            archive_preview_request: 0,
            archive_texture_large: false,
            archive_reveal: None,
            archive_texture_focus: cx.focus_handle().tab_stop(true),
            archive_writes: Arc::new(Mutex::new(HashSet::new())),
            archive_import: None,
            archive_drop_active: false,
            extract_all_running: false,
            wtd: None,
            wtd_request: 0,
            sponsor_open: false,
            sponsor_focus: cx.focus_handle().tab_stop(true),
            game_block: None,
            about_open: false,
            about_groups: [true; 4],
            about_license_scroll: false,
            about_focus: cx.focus_handle().tab_stop(true),
            delete_focus: cx.focus_handle().tab_stop(true),
            delete_focus_pending: false,
            unlock_focus: cx.focus_handle().tab_stop(true),
            unlock_focus_pending: false,
            focus_list_pending: false,
            eight_ball_open: false,
            eight_ball_answer: 0,
            eight_ball_focus: cx.focus_handle().tab_stop(true),
            eight_ball_sequence: crate::eight_ball::Sequence::default(),
            eight_ball_last_key: None,
            eight_ball_fortune: crate::eight_ball::Fortune::new(),
            unlock_prompt: false,
            unlock_prompt_dont_ask: false,
            editor: None,
            show_editor: false,
            close_prompt_pending: false,
            text_request: 0,
            list_focus: cx.focus_handle().tab_stop(true),
            inspector_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            compact_pane: CompactPane::Content,
            hide_inspector: false,
            hide_tree: false,
            prefs_writable: prefs.is_ok(),
            prefs_retryable: prefs.as_ref().err().is_some_and(|error| {
                !matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                )
            }),
            history_writable: history.is_ok(),
            prefs: prefs.map(|(prefs, _)| prefs).unwrap_or_default(),
            ijm: None,
            ijm_error: None,
            pending_ijm_reveal: None,
            history: history.map(|(history, _)| history).unwrap_or_default(),
            store,
            feedback: if errors.is_empty() {
                Feedback::Idle
            } else {
                Feedback::error(errors.join("\n"))
            },
            scheduler,
            background_pool,
            battle_eye: BattlEyeState::Unknown,
            battle_eye_dismissed: false,
            battle_eye_request: 0,
            wanted_level: None,
            busted_seconds: 0,
            crime_reported: false,
            crime_stars: 0,
            apb_serial: 0,
            six_stars: Arc::new(AtomicBool::new(false)),
            recovery: None,
            recovery_write_failed: false,
            generation: 0,
            open_request: 0,
            navigation_epoch: 0,
        };
        if shell.prefs.reopen_last_project
            && let Some(recent) = shell.history.first()
            && recent.path.is_file()
        {
            let path = recent.path.clone();
            shell.load(path, None, cx);
        }
        shell.start_recovery_autosave(cx);
        shell.start_ijm_refresh_loop(cx);
        shell
    }

    fn start_ijm_refresh_loop(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let result = this.update(cx, |shell, cx| {
                    let Some(host) = &shell.ijm else {
                        return;
                    };
                    let dirty = host.take_dirty();
                    let activity = host.take_activity_dirty();
                    let reveal = host.take_reveal();
                    if dirty {
                        shell.refresh(cx);
                    }
                    if activity {
                        cx.notify();
                    }
                    if let Some(reveal) = reveal {
                        shell.pending_ijm_reveal = Some(reveal);
                        cx.notify();
                    }
                });
                if result.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn start_recovery_autosave(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                let prepared = this.update(cx, |shell, cx| {
                    let project = shell.project.clone()?;
                    let (editor_drafts, mut workspace) = shell
                        .editor
                        .as_ref()
                        .map(|editor| {
                            let editor = editor.read(cx);
                            (editor.drafts(cx), editor.workspace())
                        })
                        .unwrap_or_default();
                    let drafts =
                        recovery_drafts_for_autosave(editor_drafts, shell.recovery.as_ref());
                    if let Some(pending) = &shell.recovery
                        && workspace.open.is_empty()
                    {
                        workspace = pending.workspace.clone();
                    }
                    workspace.root = Some(project.root.clone());
                    Some((
                        project.id,
                        shell.store.0.clone(),
                        shell.scheduler.clone(),
                        drafts,
                        workspace,
                    ))
                });
                let Ok(prepared) = prepared else {
                    return;
                };
                let Some((project, store, scheduler, drafts, workspace)) = prepared else {
                    continue;
                };
                let checkpoint_folder = store.join("recovery");
                let write = scheduler.submit(
                    Priority::Low,
                    Some(format!("recovery:{project}")),
                    move |cancel| {
                        if drafts.is_empty() {
                            recovery::clear(&store, project)
                        } else {
                            recovery::save_cancellable(&store, project, &drafts, &workspace, || {
                                cancel.is_cancelled()
                            })
                        }
                    },
                );
                match write.await {
                    // Preemption or cancellation is retried on the next tick.
                    Err(_) => {}
                    Ok(Ok(())) => {
                        let _ = this.update(cx, |shell, _| shell.recovery_write_failed = false);
                    }
                    Ok(Err(error)) => {
                        let _ = this.update(cx, |shell, cx| {
                            if !shell.recovery_write_failed {
                                shell.recovery_write_failed = true;
                                shell.feedback = Feedback::Error {
                                    message: tf(
                                        "error.recovery_write",
                                        &[
                                            ("path", &checkpoint_folder.display().to_string()),
                                            ("reason", &read_reason(&error)),
                                        ],
                                    ),
                                    recovery: Recovery::Dismiss,
                                };
                                cx.notify();
                            }
                        });
                    }
                }
            }
        })
        .detach();
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        if !self.prefs_writable && !self.prefs_retryable {
            self.feedback = Feedback::error(tf(
                "error.prefs_session_only",
                &[(
                    "path",
                    &self.store.0.join("settings.json").display().to_string(),
                )],
            ));
            cx.notify();
            return;
        }
        // Retry after a transient lock; a corrupt file stays protected.
        self.feedback = match self.store.save_preferences(&self.prefs) {
            Ok(()) => {
                self.prefs_writable = true;
                self.prefs_retryable = false;
                Feedback::Status("status.prefs_saved")
            }
            Err(err) => {
                self.prefs_writable = false;
                self.prefs_retryable = true;
                storage_write_error(&self.store.0.join("settings.json"), &err)
            }
        };
        cx.notify();
    }

    fn apply_editor_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            let options = crate::editor::ViewOptions {
                soft_wrap: self.prefs.editor_soft_wrap,
                whitespace: self.prefs.editor_whitespace,
            };
            editor.update(cx, |editor, cx| editor.apply_options(options, window, cx));
        }
    }

    pub fn set_editor_soft_wrap(
        &mut self,
        soft_wrap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.editor_soft_wrap = soft_wrap;
        self.apply_editor_options(window, cx);
        self.save_prefs(cx);
    }

    pub fn set_editor_whitespace(
        &mut self,
        whitespace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.editor_whitespace = whitespace;
        self.apply_editor_options(window, cx);
        self.save_prefs(cx);
    }

    pub fn set_edit_lock_prompt(&mut self, prompt: bool, cx: &mut Context<Self>) {
        self.prefs.edit_lock_prompt = prompt;
        self.save_prefs(cx);
    }

    pub fn set_show_background_activity(&mut self, show: bool, cx: &mut Context<Self>) {
        self.prefs.show_background_activity = show;
        self.save_prefs(cx);
    }

    pub fn set_reopen_last_project(&mut self, reopen: bool, cx: &mut Context<Self>) {
        self.prefs.reopen_last_project = reopen;
        self.save_prefs(cx);
    }

    pub fn set_use_local_archive_keys(&mut self, use_keys: bool, cx: &mut Context<Self>) {
        self.prefs.use_local_archive_keys = use_keys;
        if let Some(host) = &self.ijm {
            host.set_archive_policy(use_keys, self.prefs.last_game_directory.clone());
        }
        self.save_prefs(cx);
    }

    pub fn set_ijm_enabled(&mut self, enabled: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if enabled {
            if self.ijm.is_none() {
                self.start_ijm(cx);
            }
            if self.ijm.is_some() {
                self.feedback = Feedback::Status("settings.ijm_running");
            }
        } else {
            self.ijm = None;
            self.ijm_error = None;
            self.feedback = Feedback::Status("settings.ijm_stopped");
        }
        cx.notify();
    }

    fn start_ijm(&mut self, cx: &mut Context<Self>) {
        match crate::ijm::IjmHost::start_with_locks(
            self.prefs.ijm_port,
            self.project.clone(),
            self.archive_writes.clone(),
            Some(crate::ijm::load_or_create_token(&self.store.0)),
        ) {
            Ok(host) => {
                host.set_archive_policy(
                    self.prefs.use_local_archive_keys,
                    self.prefs.last_game_directory.clone(),
                );
                self.ijm = Some(host);
                self.ijm_error = None;
            }
            Err(error) => {
                self.ijm = None;
                self.ijm_error = Some(error.clone());
                self.feedback =
                    Feedback::error(tf("settings.ijm_start_failed", &[("reason", &error)]));
            }
        }
        cx.notify();
    }

    pub fn set_ijm_writes(&mut self, enabled: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = &self.ijm {
            host.set_writes_enabled(enabled);
        }
        cx.notify();
    }

    pub fn copy_ijm_endpoint(&mut self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.ijm.as_ref().map(|host| host.endpoint().to_owned()) else {
            self.feedback = Feedback::error(t("settings.ijm_off"));
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(endpoint));
        self.feedback = Feedback::Status("settings.ijm_copied_value");
        cx.notify();
    }

    pub fn copy_ijm_token(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.ijm.as_ref().map(|host| host.token().to_owned()) else {
            self.feedback = Feedback::error(t("settings.ijm_off"));
            cx.notify();
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(token));
        self.feedback = Feedback::Status("settings.ijm_copied_value");
        cx.notify();
    }

    pub fn rotate_ijm_token(&mut self, cx: &mut Context<Self>) {
        if self.ijm.is_none() {
            self.feedback = Feedback::error(t("settings.ijm_off"));
            cx.notify();
            return;
        }
        match crate::ijm::rotate_token(&self.store.0) {
            Ok(token) => {
                if let Some(host) = &mut self.ijm {
                    host.set_token(token);
                }
                self.feedback = Feedback::Status("settings.ijm_token_rotated");
            }
            Err(error) => {
                self.feedback =
                    Feedback::error(tf("settings.ijm_token_failed", &[("reason", &error)]));
            }
        }
        cx.notify();
    }

    pub fn restore_ijm_change(&mut self, backup: String, cx: &mut Context<Self>) {
        let result = match self.ijm.as_ref() {
            Some(host) => host.restore_change(&backup),
            None => Err(t("settings.ijm_off")),
        };
        match result {
            Ok(()) => {
                self.feedback = Feedback::Status("settings.ijm_restored");
                self.refresh(cx);
            }
            Err(reason) => {
                self.feedback =
                    Feedback::error(tf("settings.ijm_restore_failed", &[("reason", &reason)]));
            }
        }
        cx.notify();
    }

    pub fn copy_ijm_config(&mut self, cx: &mut Context<Self>) {
        let Some(host) = &self.ijm else {
            self.feedback = Feedback::error(t("settings.ijm_off"));
            cx.notify();
            return;
        };
        let config = serde_json::json!({
            "mcpServers": {
                "ijm": {
                    "type": "http",
                    "url": host.endpoint(),
                    "headers": {
                        "Authorization": format!("Bearer {}", host.token()),
                    }
                }
            }
        });
        let text = serde_json::to_string_pretty(&config).unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.feedback = Feedback::Status("settings.ijm_copied");
        cx.notify();
    }

    pub fn open_repository(&mut self, cx: &mut Context<Self>) {
        cx.open_url("https://github.com/zayokami/VICE");
    }

    pub fn set_background_jobs(&mut self, jobs: Option<usize>, cx: &mut Context<Self>) {
        let jobs = jobs.map(|jobs| jobs.clamp(2, MAX_BACKGROUND_JOBS));
        self.prefs.background_jobs = jobs;
        let max = jobs.unwrap_or_else(auto_max_running);
        self.scheduler.set_max_running(max);
        self.background_pool.resize(max);
        self.save_prefs(cx);
    }

    /// Switches the interface language, saves the choice, and reports a missing translation.
    pub fn set_language(
        &mut self,
        language: Language,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = i18n::set_language(language, i18n::locale_dir().as_deref());
        self.prefs.language = Some(language.code().to_owned());
        self.save_prefs(cx);
        if let Err(reason) = result {
            self.feedback = Feedback::error(tf(
                "error.locale_file",
                &[("language", language.native_name()), ("reason", &reason)],
            ));
        }
        // Open inputs keep their text; only their placeholders change language.
        if let Some(filter) = &self.asset_filter {
            filter.input.update(cx, |input, cx| {
                input.set_placeholder(t("assets.filter_placeholder"), window, cx)
            });
        }
        if let Some(reference) = &self.sha_reference {
            reference.input.update(cx, |input, cx| {
                input.set_placeholder(t("sha.reference_placeholder"), window, cx)
            });
        }
        if let Some(search) = &self.search {
            search.input.update(cx, |input, cx| {
                input.set_placeholder(t("search.placeholder"), window, cx)
            });
        }
        if let Some(view) = &self.hex {
            view.goto.update(cx, |input, cx| {
                input.set_placeholder(t("hex.goto_placeholder"), window, cx)
            });
        }
        window.refresh();
        cx.notify();
    }

    pub fn select_game(&mut self, game: Game, cx: &mut Context<Self>) {
        if self.selected_game != Some(game) {
            if self.keep_unsaved_project(cx) {
                return;
            }
            self.reset_browser();
            self.project = None;
            if let Some(host) = &self.ijm {
                host.set_project(None);
            }
            self.selected_game = Some(game);
        }
        self.scheduler.cancel_key("project-open");
        self.open_request += 1;
        self.navigation_epoch += 1;
        self.page = Page::Workspace;
        self.feedback = Feedback::Idle;
        cx.notify();
    }

    pub fn pick(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        if !create {
            self.pick_existing(false, cx);
            return;
        }
        let Some(game) = self.selected_game else {
            self.page = Page::Home;
            self.navigation_epoch += 1;
            self.feedback = Feedback::Status("status.select_game_first");
            cx.notify();
            return;
        };
        self.open_new_project(game, window, cx);
    }

    fn open_new_project(&mut self, game: Game, window: &mut Window, cx: &mut Context<Self>) {
        let path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("newproject.path_placeholder")));
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("newproject.name_placeholder")));
        name_input.update(cx, |input, cx| {
            input.set_value(t("project.default_name"), window, cx)
        });
        let path_events = cx.subscribe_in(&path_input, window, |shell, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                shell.new_project_go(window, cx);
            }
        });
        let name_events =
            cx.subscribe_in(
                &name_input,
                window,
                |shell, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => shell.create_new_project(window, cx),
                    InputEvent::Change => {
                        if let Some(dialog) = &mut shell.new_project {
                            dialog.name_error = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let start = match game {
            Game::Generic => self.prefs.default_directory.clone(),
            _ => self.prefs.last_game_directory.clone(),
        }
        .filter(|path| path.is_dir())
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
        });
        let focus = cx.focus_handle().tab_stop(true);
        self.new_project = Some(NewProjectDialog {
            game,
            folder: None,
            rows: Vec::new(),
            loading: false,
            error: None,
            missing_game: false,
            path_input: path_input.clone(),
            name_input,
            name_error: None,
            focus,
            scroll: UniformListScrollHandle::new(),
            _path_events: path_events,
            _name_events: name_events,
        });
        let handle = path_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.new_project_load(start, window, cx);
    }

    fn new_project_load(
        &mut self,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scheduler = self.scheduler.clone();
        self.new_project_request += 1;
        let request = self.new_project_request;
        let Some(dialog) = self.new_project.as_mut() else {
            return;
        };
        dialog.folder = folder.clone();
        dialog.rows.clear();
        dialog.error = None;
        dialog.name_error = None;
        dialog.missing_game = false;
        match folder {
            Some(folder) => {
                dialog.loading = true;
                dialog.path_input.update(cx, |input, cx| {
                    input.set_value(folder.display().to_string(), window, cx)
                });
                if !matches!(dialog.game, Game::Generic | Game::GtaVi) {
                    dialog.missing_game = !game_dir_looks_like(&folder, dialog.game);
                }
                let read_folder = folder.clone();
                let read = scheduler.submit(
                    Priority::Normal,
                    Some(format!("new-project:{}", folder.display())),
                    move |_cancel| new_project::read_folders(&read_folder),
                );
                cx.spawn(async move |this, cx| {
                    let result = match read.await {
                        Ok(result) => result,
                        Err(_) => {
                            let _ = this.update(cx, |shell, cx| {
                                if shell.new_project_request == request
                                    && let Some(dialog) = shell.new_project.as_mut()
                                {
                                    dialog.loading = false;
                                    dialog.error = Some(t("error.cancelled"));
                                    cx.notify();
                                }
                            });
                            return;
                        }
                    };
                    let _ = this.update(cx, |shell, cx| {
                        if shell.new_project_request != request {
                            return;
                        }
                        let Some(dialog) = shell.new_project.as_mut() else {
                            return;
                        };
                        dialog.loading = false;
                        match result {
                            Ok(folders) => {
                                let mut rows = Vec::with_capacity(folders.len() + 1);
                                rows.push(NewProjectRow::Up);
                                rows.extend(folders.into_iter().map(NewProjectRow::Folder));
                                dialog.rows = rows;
                            }
                            Err(error) => {
                                dialog.error = Some(tf(
                                    "newproject.read_failed",
                                    &[("reason", &read_reason(&error))],
                                ));
                                dialog.rows = vec![NewProjectRow::Up];
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            None => {
                dialog.loading = true;
                dialog.rows.clear();
                dialog.path_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
                let drives =
                    scheduler.submit(Priority::Low, Some("new-project:drives".into()), |_| {
                        new_project::drives()
                    });
                cx.spawn(async move |this, cx| {
                    let drives = drives.await.ok();
                    let _ = this.update(cx, |shell, cx| {
                        if shell.new_project_request != request {
                            return;
                        }
                        let Some(dialog) = shell.new_project.as_mut() else {
                            return;
                        };
                        dialog.loading = false;
                        dialog.rows = drives
                            .unwrap_or_default()
                            .into_iter()
                            .map(NewProjectRow::Drive)
                            .collect();
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn new_project_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.new_project else {
            return;
        };
        let value = dialog.path_input.read(cx).value().trim().to_owned();
        if value.is_empty() {
            self.new_project_load(None, window, cx);
            return;
        }
        if value.ends_with(':') {
            if let Some(dialog) = &mut self.new_project {
                dialog.error = Some(t("newproject.invalid_path"));
            }
            cx.notify();
            return;
        }
        let path = PathBuf::from(value);
        if path.is_dir() {
            self.new_project_load(Some(path), window, cx);
        } else {
            if let Some(dialog) = &mut self.new_project {
                dialog.error = Some(t("newproject.invalid_path"));
            }
            cx.notify();
        }
    }

    pub fn new_project_select_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &self.new_project else {
            return;
        };
        let Some(row) = dialog.rows.get(index) else {
            return;
        };
        let target = match row {
            NewProjectRow::Up => dialog
                .folder
                .as_ref()
                .and_then(|folder| new_project::parent(folder)),
            NewProjectRow::Folder(path) | NewProjectRow::Drive(path) => Some(path.clone()),
        };
        self.new_project_load(target, window, cx);
    }

    pub fn new_project_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.new_project.as_ref().and_then(|dialog| {
            dialog
                .folder
                .as_ref()
                .and_then(|folder| new_project::parent(folder))
        });
        self.new_project_load(target, window, cx);
    }

    pub fn new_project_drives(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_project_load(None, window, cx);
    }

    pub fn create_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.new_project else {
            return;
        };
        if dialog.loading || dialog.error.is_some() {
            return;
        }
        let typed = dialog.path_input.read(cx).value().trim().to_owned();
        let folder = if typed.is_empty() {
            dialog.folder.clone()
        } else {
            let path = PathBuf::from(&typed);
            path.is_dir().then_some(path)
        };
        let Some(folder) = folder else {
            if let Some(dialog) = &mut self.new_project {
                dialog.error = Some(t("newproject.invalid_path"));
            }
            cx.notify();
            return;
        };
        let name = dialog.name_input.read(cx).value().trim().to_owned();
        if name.is_empty() || !safe_archive_component(&name) {
            if let Some(dialog) = &mut self.new_project {
                dialog.name_error = Some(t("newproject.invalid_name"));
            }
            cx.notify();
            return;
        }
        let path = folder.join(&name);
        if path.exists() {
            if let Some(dialog) = &mut self.new_project {
                dialog.name_error = Some(t("newproject.exists"));
            }
            cx.notify();
            return;
        }
        let game = dialog.game;
        // Keep the dialog until load succeeds; reset_browser clears it.
        if game == Game::Generic {
            self.prefs.default_directory = Some(folder);
        } else {
            self.prefs.last_game_directory = Some(folder);
            if let Some(host) = &self.ijm {
                host.set_archive_policy(
                    self.prefs.use_local_archive_keys,
                    self.prefs.last_game_directory.clone(),
                );
            }
        }
        self.save_prefs(cx);
        self.load(path, Some(game), cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_project = None;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    pub fn pick_existing(&mut self, directory: bool, cx: &mut Context<Self>) {
        if !directory {
            self.open_request += 1;
        }
        let request = self.open_request;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(
                t(if directory {
                    "dialog.choose_default_folder"
                } else {
                    "dialog.open_vicepf"
                })
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |this, cx| match result {
                _ if !directory && request != this.open_request => (),
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        if directory {
                            this.prefs.default_directory = Some(path);
                            this.save_prefs(cx);
                        } else {
                            this.load(path, None, cx);
                        }
                    }
                }
                Ok(Ok(None)) => (),
                Ok(Err(err)) => {
                    this.feedback =
                        Feedback::error(tf("error.open_picker", &[("reason", &err.to_string())]));
                    cx.notify();
                }
                Err(_) => {
                    this.feedback = Feedback::error(t("error.picker_closed_open"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load(&mut self, path: PathBuf, new_game: Option<Game>, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        self.scheduler.cancel_key("project-open");
        self.open_request += 1;
        let request = self.open_request;
        let navigation_epoch = self.navigation_epoch;
        let scheduler = self.scheduler.clone();
        let task = scheduler.submit(Priority::High, Some("project-open".into()), move |cancel| {
            if cancel.is_cancelled() {
                return Err((path, io::Error::from(io::ErrorKind::Interrupted)));
            }
            let result = match new_game {
                Some(game) => Project::create_for_game(&path, game),
                None => Project::open(&path),
            };
            result.map_err(|err| (path, err))
        });
        cx.spawn(async move |this, cx| {
            let result = match task.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.open_request == request {
                            this.feedback = Feedback::error(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.open_request != request {
                    return;
                }
                match result {
                    Ok(project) => {
                        if this.keep_unsaved_project(cx) {
                            return;
                        }
                        let same_epoch = this.navigation_epoch == navigation_epoch;
                        this.clear_recovery_checkpoint(cx);
                        Recent::record(&mut this.history, &project, new_game.is_some());
                        this.feedback = this.persist_history(Feedback::Idle);
                        let recovered =
                            recovery::load(&this.store.0, project.id).filter(|snapshot| {
                                snapshot
                                    .workspace
                                    .root
                                    .as_ref()
                                    .is_none_or(|root| root == &project.root)
                            });
                        this.selected_game = Some(project.game);
                        this.project = Some(project);
                        if let Some(host) = &this.ijm {
                            host.set_project(this.project.clone());
                        }
                        this.navigation_epoch += 1;
                        this.reset_browser();
                        this.reload_mods(cx);
                        this.focus_list_pending = true;
                        this.recovery = recovered;
                        this.browser.set_expanded(Path::new(""), true);
                        if same_epoch {
                            this.page = Page::Workspace;
                        }
                        this.expand(PathBuf::new(), cx);
                        this.check_battle_eye(cx);
                        this.run_plate_check(cx);
                    }
                    Err((path, err)) => {
                        this.feedback = Feedback::project(&path, new_game.is_some(), &err)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn expand(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        if self.browser.folders.contains_key(&path) {
            return;
        }
        self.browser.set_directory(path.clone(), Directory::Loading);
        cx.notify();
        let generation = self.generation;
        let folder = path.clone();
        let scheduler = self.scheduler.clone();
        let task = scheduler.submit(
            Priority::High,
            Some(format!("directory:{}", folder.display())),
            move |_cancel| {
                project
                    .entries(&folder)
                    .map_err(|err| (project.root.join(&folder), err))
            },
        );
        let cancelled_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = match task.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        if generation == this.generation {
                            this.browser.set_directory(
                                cancelled_path,
                                Directory::Failed(t("error.cancelled")),
                            );
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let listing = match result {
                    Ok(entries) => Directory::Ready(entries),
                    Err((path, err)) => Directory::Failed(tf(
                        "error.read_folder",
                        &[
                            ("path", &path.display().to_string()),
                            ("reason", &read_reason(&err)),
                        ],
                    )),
                };
                if let Some(index) = this.browser.set_directory(path, listing) {
                    this.list_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                this.read_file_headers(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.clear_asset_error();
        self.scheduler.cancel_key("headers");
        self.scheduler.cancel_prefix("directory:");
        self.generation += 1;
        self.headers = None;
        // The next search reads the project again; an open search starts now.
        self.search_index = None;
        self.scheduler.cancel_key("archive-search-index");
        self.archive_index = None;
        if let Some(scope) = self.search.as_ref().map(|search| search.scope) {
            if scope.includes_files() {
                self.ensure_search_index(cx);
            }
            if scope.includes_archives() {
                self.ensure_archive_index(cx);
            }
            if scope.includes_contents() {
                self.ensure_search_index(cx);
            }
        }
        self.browser.clear_directories();
        let mut paths = self.browser.expanded.clone();
        paths.insert(self.browser.current.clone());
        for path in paths {
            self.expand(path, cx);
        }
        if self
            .project
            .as_ref()
            .is_some_and(|project| project.game == Game::GtaVi)
        {
            self.run_plate_check(cx);
        }
        cx.notify();
    }

    pub fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.browser.current {
            // Re-clicking the current folder should not discard the selected
            // file's headers; it only leaves any centre surface.
            self.search = None;
            self.compact_pane = CompactPane::Content;
            window.focus(&self.list_focus, cx);
            cx.notify();
            return;
        }
        self.cancel_surface_jobs();
        self.clear_asset_error();
        self.show_editor = false;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.headers = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.search = None;
        self.text_request += 1;
        if self.browser.current != path {
            self.asset_filter = None;
        }
        let selected_index = self.browser.navigate(path.clone());
        self.list_scroll = UniformListScrollHandle::new();
        self.expand(path, cx);
        if let Some(index) = selected_index {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.compact_pane = CompactPane::Content;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn reset_battle_eye(&mut self) {
        self.battle_eye_request += 1;
        self.battle_eye = BattlEyeState::Unknown;
        self.battle_eye_dismissed = false;
        self.scheduler.cancel_key("battle-eye");
    }

    /// Reads the Rockstar Games Launcher log for the current Enhanced project.
    pub fn check_battle_eye(&mut self, cx: &mut Context<Self>) {
        self.battle_eye_request += 1;
        let request = self.battle_eye_request;
        self.battle_eye_dismissed = false;
        let Some(project) = self.project.clone() else {
            self.battle_eye = BattlEyeState::Unknown;
            cx.notify();
            return;
        };
        if project.game != Game::GtaVEnhanced {
            self.battle_eye = BattlEyeState::Unknown;
            cx.notify();
            return;
        }
        let Some(root) = game_root_with_marker(
            &project,
            self.prefs.last_game_directory.as_deref(),
            &["gta5_enhanced.exe", "playgtav_enhanced.exe"],
        ) else {
            self.battle_eye = BattlEyeState::Unknown;
            cx.notify();
            return;
        };
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let root = root.clone();
                let check = scheduler.submit(
                    Priority::Normal,
                    Some("battle-eye".into()),
                    move |_cancel| battle_eye::check(&root),
                );
                match check.await {
                    Err(error) if error.panicked => return,
                    Ok(state) => {
                        let _ = this.update(cx, |shell, cx| {
                            if shell.battle_eye_request != request
                                || !shell
                                    .project
                                    .as_ref()
                                    .is_some_and(|project| project.game == Game::GtaVEnhanced)
                            {
                                return;
                            }
                            shell.battle_eye = state;
                            if state == BattlEyeState::Enabled {
                                shell.battle_eye_dismissed = false;
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(_) => {
                        let still_wanted = this
                            .update(cx, |shell, _| shell.battle_eye_request == request)
                            .unwrap_or(false);
                        if !still_wanted {
                            return;
                        }
                        // A preempted check is retried rather than leaving the
                        // warning permanently unknown for this session.
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(500))
                            .await;
                    }
                }
            }
        })
        .detach();
    }

    pub fn dismiss_battle_eye(&mut self, cx: &mut Context<Self>) {
        self.battle_eye_dismissed = true;
        cx.notify();
    }

    fn clear_warrant(&mut self) {
        self.apb_serial += 1;
        self.scheduler.cancel_key("apb");
        // A confirmed hit is not dismissible by switching projects.
        if self.wanted_level.is_none() {
            self.busted_seconds = 0;
        }
    }

    /// Runs the plate check for a GTA VI project against the most-wanted list.
    pub fn run_plate_check(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        if project.game != Game::GtaVi || self.wanted_level.is_some() {
            return;
        }
        self.apb_serial += 1;
        let apb_ticket = self.apb_serial;
        let jurisdiction_id = project.id;
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let jurisdiction = project.clone();
                let patrol = scheduler.submit(Priority::High, Some("apb".into()), move |cancel| {
                    dead_hand::run_plates_check(&jurisdiction, || cancel.is_cancelled())
                });
                match patrol.await {
                    Ok(Ok(None)) => return,
                    Ok(Ok(Some(suspect))) => {
                        let _ = this.update(cx, |shell, cx| {
                            if shell.apb_serial == apb_ticket
                                && shell
                                    .project
                                    .as_ref()
                                    .is_some_and(|project| project.id == jurisdiction_id)
                            {
                                shell.call_busted(suspect, cx);
                            }
                        });
                        return;
                    }
                    Err(error) if error.panicked => return,
                    Err(_) | Ok(Err(())) => {
                        let still_on_patrol = this
                            .update(cx, |shell, _| {
                                shell.apb_serial == apb_ticket
                                    && shell
                                        .project
                                        .as_ref()
                                        .is_some_and(|project| project.id == jurisdiction_id)
                            })
                            .unwrap_or(false);
                        if !still_on_patrol {
                            return;
                        }
                        // An unreadable project is retried, not reported clean.
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(2))
                            .await;
                    }
                }
            }
        })
        .detach();
    }

    fn call_busted(&mut self, suspect: dead_hand::WantedFile, cx: &mut Context<Self>) {
        if self.wanted_level.is_some() {
            return;
        }
        if heat::record_attempt(&self.store.0) {
            self.show_crime_report(cx);
        }
        self.wanted_level = Some(suspect);
        self.six_stars.store(true, Ordering::Relaxed);
        self.busted_seconds = 10;
        cx.notify();
        let six_stars = self.six_stars.clone();
        cx.spawn(async move |this, cx| {
            // Countdown display.
            for seconds_left in (0..10).rev() {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let quit = this
                    .update(cx, |shell, cx| {
                        if shell.wanted_level.is_none() {
                            return false;
                        }
                        shell.busted_seconds = seconds_left;
                        cx.notify();
                        seconds_left == 0
                    })
                    .unwrap_or(false);
                if quit {
                    let _ = this.update(cx, |_, cx| cx.quit());
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            // Independent watchdog: the process leaves even if the countdown,
            // its UI, or the project state is interfered with.
            cx.background_executor()
                .timer(std::time::Duration::from_secs(10))
                .await;
            if six_stars.load(Ordering::Relaxed) {
                let _ = this.update(cx, |_, cx| cx.quit());
            }
        })
        .detach();
    }

    /// The hidden ten-hit easter egg: six wanted stars climb in, then the
    /// regular ten-second leak countdown still ends the session.
    fn show_crime_report(&mut self, cx: &mut Context<Self>) {
        self.crime_reported = true;
        self.crime_stars = 0;
        cx.notify();
        cx.spawn(async move |this, cx| {
            for star in 1..=6 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(120))
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if shell.crime_reported {
                        shell.crime_stars = star;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn reset_browser(&mut self) {
        self.cancel_surface_jobs();
        self.reset_battle_eye();
        self.mods.clear();
        self.mods_error = None;
        self.mod_selected = None;
        self.mod_review = None;
        self.mod_queue.clear();
        self.mod_reading = false;
        self.mods_busy = None;
        self.mod_drop_active = false;
        self.mods_job = self.mods_job.wrapping_add(1);
        self.scheduler.cancel_key("mods-parse");
        self.scheduler.cancel_key("mods-install");
        self.scheduler.cancel_key("mods-remove");
        self.clear_warrant();
        self.recovery = None;
        self.text_request += 1;
        self.editor = None;
        self.show_editor = false;
        self.generation += 1;
        self.browser = Browser::default();
        self.asset_filter = None;
        self.archive_filter = None;
        self.search = None;
        self.search_index = None;
        self.scheduler.cancel_key("archive-search-index");
        self.scheduler.cancel_key("texture-convert");
        self.archive_index = None;
        self.hashgen = None;
        self.debug_menu = false;
        self.command_palette = None;
        self.debug_battleye = false;
        self.debug_recovery = false;
        self.debug_game_block = false;
        self.debug_busted = false;
        self.crime_reported = false;
        self.crime_stars = 0;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.headers = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.archive_import = None;
        self.archive_drop_active = false;
        self.wtd = None;
        self.new_project = None;
        self.file_prompt = None;
        self.delete_prompt = None;
        self.list_scroll = UniformListScrollHandle::new();
        self.compact_pane = CompactPane::Content;
    }

    pub fn focus_asset_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_pane = CompactPane::Content;
        let filter = self.asset_filter.get_or_insert_with(|| {
            let input = cx
                .new(|cx| InputState::new(window, cx).placeholder(t("assets.filter_placeholder")));
            let events =
                cx.subscribe_in(
                    &input,
                    window,
                    |shell, input, event, window, cx| match event {
                        InputEvent::Change => shell.apply_asset_filter(&input.read(cx).value(), cx),
                        InputEvent::PressEnter { .. } => window.focus(&shell.list_focus, cx),
                        _ => {}
                    },
                );
            AssetFilterInput {
                input,
                _events: events,
            }
        });
        window.focus(&filter.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens project search in the centre pane and reads the project if needed.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        self.cancel_surface_jobs();
        self.text_request += 1;
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.hashgen = None;
        self.compact_pane = CompactPane::Content;
        let search = self.search.get_or_insert_with(|| {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(t("search.placeholder")));
            let events =
                cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
                    InputEvent::Change => shell.run_search(cx),
                    InputEvent::PressEnter { .. } => shell.focus_search_results(window, cx),
                    _ => {}
                });
            ProjectSearch {
                input,
                _events: events,
                scope: SearchScope::Files,
                hits: Vec::new(),
                content_searching: false,
                content_truncated: false,
                selected: None,
                results_focus: cx.focus_handle().tab_stop(true),
                scroll: UniformListScrollHandle::new(),
            }
        });
        window.focus(&search.input.focus_handle(cx), cx);
        self.ensure_search_index(cx);
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Opens the Joaat hash generator in the centre pane.
    pub fn open_hash_generator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.search = None;
        self.archive_filter = None;
        self.compact_pane = CompactPane::Content;
        let generator = self.hashgen.get_or_insert_with(|| {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(t("hashgen.placeholder")));
            let events = cx.subscribe_in(&input, window, |shell, _, event, _, cx| match event {
                InputEvent::Change => {
                    shell.refresh_hashgen(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => shell.copy_hashgen(cx),
                _ => {}
            });
            HashGenerator {
                input,
                _events: events,
                algorithm: HashAlgorithm::Default,
                format: HashFormat::Hex,
                result: None,
            }
        });
        window.focus(&generator.input.focus_handle(cx), cx);
        self.refresh_hashgen(cx);
        cx.notify();
    }

    fn refresh_hashgen(&mut self, cx: &App) {
        let Some(generator) = &mut self.hashgen else {
            return;
        };
        let text = generator.input.read(cx).value().to_string();
        generator.result =
            (!text.is_empty()).then(|| generator.format.format(generator.algorithm.hash(&text)));
    }

    pub fn set_hashgen_algorithm(&mut self, algorithm: HashAlgorithm, cx: &mut Context<Self>) {
        if let Some(generator) = &mut self.hashgen {
            generator.algorithm = algorithm;
        }
        self.refresh_hashgen(cx);
        cx.notify();
    }

    pub fn set_hashgen_format(&mut self, format: HashFormat, cx: &mut Context<Self>) {
        if let Some(generator) = &mut self.hashgen {
            generator.format = format;
        }
        self.refresh_hashgen(cx);
        cx.notify();
    }

    pub fn copy_hashgen(&mut self, cx: &mut Context<Self>) {
        let Some(result) = self
            .hashgen
            .as_ref()
            .and_then(|generator| generator.result.clone())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(result));
        self.feedback = Feedback::Status("hashgen.copied");
        cx.notify();
    }

    pub fn close_hashgen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hashgen = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Reads the whole project in the background, once per refresh.
    pub fn ensure_search_index(&mut self, cx: &mut Context<Self>) {
        if self.search_index.is_some() {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let ticket = Arc::new(());
        let current = Arc::downgrade(&ticket);
        let worker = current.clone();
        self.search_index = Some(SearchIndex::Loading(ticket));
        let scheduler = self.scheduler.clone();
        let read = scheduler.submit(Priority::Low, Some("search-index".into()), move |cancel| {
            project.walk(|| worker.strong_count() == 0 || cancel.is_cancelled())
        });
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(error) => {
                    let _ = this.update(cx, |shell, cx| {
                        let still_wanted = matches!(
                            &shell.search_index,
                            Some(SearchIndex::Loading(ticket))
                                if Arc::as_ptr(ticket) == current.as_ptr()
                        );
                        if still_wanted {
                            if error.panicked {
                                shell.search_index =
                                    Some(SearchIndex::Failed(t("search.failed_panic")));
                            } else {
                                shell.search_index = None;
                                shell.ensure_search_index(cx);
                            }
                            shell.maybe_compute_conflicts(cx);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let still_wanted = matches!(
                    &shell.search_index,
                    Some(SearchIndex::Loading(ticket)) if Arc::as_ptr(ticket) == current.as_ptr()
                );
                if !still_wanted {
                    return;
                }
                shell.search_index = Some(match result {
                    Ok(walk) => SearchIndex::Ready(Arc::new(walk)),
                    Err(err) => {
                        SearchIndex::Failed(tf("search.failed", &[("reason", &read_reason(&err))]))
                    }
                });
                shell.maybe_compute_conflicts(cx);
                shell.run_search(cx);
            });
        })
        .detach();
    }

    pub fn retry_search_index(&mut self, cx: &mut Context<Self>) {
        self.search_index = None;
        self.ensure_search_index(cx);
        cx.notify();
    }

    /// Reads every readable `.rpf`/IMG3 `.img` in the project in the background
    /// and keeps the entries that cross-archive search filters.
    pub fn ensure_archive_index(&mut self, cx: &mut Context<Self>) {
        if self.archive_index.is_some() {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let ticket = Arc::new(());
        let current = Arc::downgrade(&ticket);
        let worker = current.clone();
        self.archive_index = Some(search::ArchiveIndex::Loading(ticket));
        let scheduler = self.scheduler.clone();
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        let job = scheduler.submit(
            Priority::Low,
            Some("archive-search-index".into()),
            move |cancel| {
                let walk = project
                    .walk(|| worker.strong_count() == 0 || cancel.is_cancelled())
                    .map_err(ArchiveIndexError::Walk)?;
                let mut cache = KeyCache::default();
                let mut archives = Vec::new();
                let mut skipped = 0usize;
                let mut collector = ArchiveSearchCollector {
                    project: &project,
                    cancel: &cancel,
                    items: Vec::new(),
                    total: 0,
                    truncated: false,
                };
                for entry in walk.entries {
                    if entry.kind != EntryKind::File {
                        continue;
                    }
                    if !entry.relative.extension().is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("rpf")
                            || extension.eq_ignore_ascii_case("img")
                    }) {
                        continue;
                    }
                    if cancel.is_cancelled() {
                        return Err(ArchiveIndexError::Cancelled);
                    }
                    let archive = match read_archive(
                        &project,
                        &entry.relative,
                        last_game.as_deref(),
                        allow_keys,
                        &mut cache,
                        &cancel,
                    ) {
                        Ok(archive) => archive,
                        Err(_) => {
                            skipped += 1;
                            continue;
                        }
                    };
                    collector.collect(&entry.relative, &archive, None, "", &[], 0);
                    if cancel.is_cancelled() {
                        return Err(ArchiveIndexError::Cancelled);
                    }
                    let items = std::mem::take(&mut collector.items);
                    if !items.is_empty() {
                        archives.push(search::ArchiveSearch {
                            path: entry.relative,
                            entries: items,
                        });
                    }
                    if collector.truncated {
                        break;
                    }
                }
                Ok(search::ArchiveSearchIndex {
                    archives,
                    skipped,
                    truncated: collector.truncated,
                })
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(error) => {
                    let _ = this.update(cx, |shell, cx| {
                        let still_wanted = matches!(
                            &shell.archive_index,
                            Some(search::ArchiveIndex::Loading(ticket))
                                if Arc::as_ptr(ticket) == current.as_ptr()
                        );
                        if still_wanted {
                            if error.panicked {
                                shell.archive_index =
                                    Some(search::ArchiveIndex::Failed(t("search.failed_panic")));
                            } else {
                                shell.archive_index = None;
                                if shell.conflicts.is_some()
                                    || shell
                                        .search
                                        .as_ref()
                                        .is_some_and(|search| search.scope.includes_archives())
                                {
                                    shell.ensure_archive_index(cx);
                                }
                            }
                            shell.maybe_compute_conflicts(cx);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let still_wanted = matches!(
                    &shell.archive_index,
                    Some(search::ArchiveIndex::Loading(ticket)) if Arc::as_ptr(ticket) == current.as_ptr()
                );
                if !still_wanted {
                    return;
                }
                match result {
                    Ok(index) => {
                        shell.archive_index =
                            Some(search::ArchiveIndex::Ready(Arc::new(index)));
                        shell.maybe_compute_conflicts(cx);
                        shell.run_search(cx);
                    }
                    Err(ArchiveIndexError::Cancelled) => {
                        shell.archive_index = None;
                        if shell.conflicts.is_some()
                            || shell
                                .search
                                .as_ref()
                                .is_some_and(|search| search.scope.includes_archives())
                        {
                            shell.ensure_archive_index(cx);
                        }
                    }
                    Err(ArchiveIndexError::Walk(error)) => {
                        shell.archive_index = Some(search::ArchiveIndex::Failed(tf(
                            "search.archives_failed",
                            &[("reason", &read_reason(&error))],
                        )));
                        shell.maybe_compute_conflicts(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn retry_archive_index(&mut self, cx: &mut Context<Self>) {
        self.scheduler.cancel_key("archive-search-index");
        self.archive_index = None;
        self.ensure_archive_index(cx);
        cx.notify();
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &self.search else {
            return;
        };
        let query = search.input.read(cx).value().to_string();
        let scope = search.scope;
        let mut hits = Vec::new();
        if scope.includes_files()
            && let Some(SearchIndex::Ready(walk)) = &self.search_index
        {
            hits.extend(
                crate::search::matches(&walk.entries, &query)
                    .into_iter()
                    .map(SearchHit::File),
            );
        }
        if scope.includes_archives()
            && let Some(search::ArchiveIndex::Ready(index)) = &self.archive_index
        {
            hits.extend(crate::search::archive_matches(index, &query));
        }
        let content = scope.includes_contents() && !query.trim().is_empty();
        if content {
            self.ensure_search_index(cx);
        }
        let entries = if content {
            match &self.search_index {
                Some(SearchIndex::Ready(walk)) => Some(walk.entries.clone()),
                _ => None,
            }
        } else {
            None
        };
        let project = self.project.clone();
        let epoch = self.navigation_epoch;
        let search = self.search.as_mut().expect("checked above");
        search.hits = hits;
        search.content_searching = content && entries.is_some();
        search.content_truncated = false;
        search.selected = (!search.hits.is_empty()).then_some(0);
        search.scroll.scroll_to_item(0, ScrollStrategy::Top);
        if let (Some(entries), Some(project)) = (entries, project) {
            let query_key = query.trim().to_owned();
            let task = self.scheduler.submit(
                Priority::Low,
                Some("content-search".into()),
                move |cancel| {
                    crate::search::content_matches(&project, &entries, &query, || {
                        cancel.is_cancelled()
                    })
                },
            );
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |shell, cx| {
                    let Some(search) = shell.search.as_mut() else {
                        return;
                    };
                    if search.scope != SearchScope::Contents
                        || search.input.read(cx).value().trim() != query_key
                    {
                        return;
                    }
                    let Ok((hits, truncated)) = result else {
                        // A preempted search must not leave the panel saying
                        // "searching"; the next keystroke will submit again.
                        search.content_searching = false;
                        search.content_truncated = false;
                        cx.notify();
                        return;
                    };
                    if shell.navigation_epoch != epoch {
                        search.content_searching = false;
                        cx.notify();
                        return;
                    }
                    search.hits = hits;
                    search.content_truncated = truncated;
                    search.content_searching = false;
                    search.selected = (!search.hits.is_empty()).then_some(0);
                    search.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn set_search_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.scope = scope;
        }
        if scope.includes_files() || scope.includes_contents() {
            self.ensure_search_index(cx);
        }
        if scope.includes_archives() {
            self.ensure_archive_index(cx);
        }
        self.run_search(cx);
        cx.notify();
    }

    fn focus_search_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            if search.selected.is_none() && !search.hits.is_empty() {
                search.selected = Some(0);
            }
            window.focus(&search.results_focus, cx);
            cx.notify();
        }
    }

    /// Moves the search selection by one row.
    pub fn step_search(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let Some(last) = search.hits.len().checked_sub(1) else {
            return;
        };
        let next = match (search.selected, down) {
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        search.selected = Some(next);
        search.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The selected search result.
    pub fn search_hit(&self) -> Option<SearchHit> {
        let search = self.search.as_ref()?;
        search.hits.get(search.selected?).cloned()
    }

    /// Opens the selected result: a project file is revealed in its folder, an
    /// archive entry opens its archive at the right inner folder.
    pub fn open_search_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.search_hit() else {
            return;
        };
        match hit {
            SearchHit::File(index) => {
                let Some(SearchIndex::Ready(walk)) = &self.search_index else {
                    return;
                };
                let Some(entry) = walk.entries.get(index) else {
                    return;
                };
                let path = entry.relative.clone();
                self.reveal(path, window, cx);
            }
            SearchHit::Archive { archive, entry } => {
                let Some(search::ArchiveIndex::Ready(index)) = &self.archive_index else {
                    return;
                };
                let Some(listing) = index.archives.get(archive) else {
                    return;
                };
                let Some(item) = listing.entries.get(entry) else {
                    return;
                };
                let target = (
                    listing.path.clone(),
                    item.levels.clone(),
                    item.inner.clone(),
                    item.is_dir,
                );
                self.reveal_archive_entry(target.0, target.1, target.2, target.3, window, cx);
            }
            SearchHit::Content {
                path, line, column, ..
            } => {
                self.search = None;
                self.open_text_at(path, Some((line, column)), window, cx);
            }
        }
    }

    fn reveal_archive_entry(
        &mut self,
        path: PathBuf,
        levels: Vec<PathBuf>,
        inner: PathBuf,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        self.search = None;
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.wtd = None;
        self.hashgen = None;
        self.archive_filter = None;
        self.compact_pane = CompactPane::Content;
        let nested = !levels.is_empty();
        let target = (!nested).then_some((inner.clone(), is_dir));
        self.start_archive(project, path, target, window, cx);
        if nested {
            self.archive_reveal = Some(ArchiveReveal {
                levels,
                inner,
                is_dir,
            });
        }
    }

    /// Closes search, opens the folder that holds `path`, and selects it there.
    pub fn reveal(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.navigate(folder, window, cx);
        // A filter left over in this folder could hide the file.
        self.asset_filter = None;
        self.browser.set_filter("");
        if let Some(index) = self.browser.select_path(path) {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        } else {
            self.feedback = Feedback::Status("status.search_hit_missing");
        }
        self.read_file_headers(cx);
        cx.notify();
    }

    /// Handles an IJM reveal request on the UI thread.
    pub(crate) fn apply_ijm_reveal(
        &mut self,
        reveal: crate::ijm::IjmReveal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::ijm::IjmReveal {
            path,
            inner,
            is_dir,
            preview,
            texture_info,
        } = reveal;
        if let Some(preview) = preview {
            match (preview, inner) {
                (crate::ijm::IjmPreviewKind::Texture, None) => {
                    self.preview_project_texture(path, window, cx)
                }
                (crate::ijm::IjmPreviewKind::Model, None) => {
                    self.preview_project_model(path, window, cx)
                }
                (crate::ijm::IjmPreviewKind::Model, Some(inner)) => {
                    self.preview_archive_model_inner(path, inner, window, cx)
                }
                (crate::ijm::IjmPreviewKind::Texture, Some(inner)) => {
                    if let Some(info) = texture_info {
                        self.preview_archive_texture_inner(path, inner, info, window, cx);
                    }
                }
            }
            return;
        }
        match inner {
            Some(inner) => self.reveal_archive_entry(
                path,
                Vec::new(),
                PathBuf::from(inner),
                is_dir,
                window,
                cx,
            ),
            None => self.reveal(path, window, cx),
        }
    }

    /// Applies and saves the theme.
    pub fn set_dark(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.dark != dark {
            self.prefs.dark = dark;
            crate::style::apply_theme(dark, window, cx);
            self.save_prefs(cx);
        }
    }

    /// Toggles the red UI debug frame. This is session-only; `--ui-debug`
    /// starts with it on.
    pub fn toggle_ui_debug(&mut self, cx: &mut Context<Self>) {
        self.ui_debug = !self.ui_debug;
        cx.notify();
    }

    /// Opens the list of UI surfaces to preview. Opening it also turns the red
    /// frame on so the mode is visible behind the menu.
    pub fn toggle_debug_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug_menu {
            self.close_debug_menu(window, cx);
            return;
        }
        self.debug_menu = true;
        self.ui_debug = true;
        self.debug_menu_selected = 0;
        self.debug_menu_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        window.focus(&self.debug_menu_focus, cx);
        cx.notify();
    }

    pub(crate) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("command.placeholder")));
        let events = cx.subscribe_in(&input, window, |shell, _, event, _, cx| {
            if let InputEvent::Change = event {
                if let Some(palette) = shell.command_palette.as_mut() {
                    palette.selected = 0;
                    palette.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                cx.notify();
            }
        });
        self.command_palette = Some(CommandPalette {
            input: input.clone(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _events: events,
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.take().is_none() {
            return;
        }
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    pub(crate) fn command_palette_actions(&self, cx: &Context<Self>) -> Vec<CommandId> {
        let query = self
            .command_palette
            .as_ref()
            .map(|palette| palette.input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        CommandId::ALL
            .into_iter()
            .filter(|action| action.enabled(self))
            .filter(|action| query.is_empty() || action.label(self).to_lowercase().contains(&query))
            .collect()
    }

    pub(crate) fn step_command(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.command_palette_actions(cx).len();
        let Some(palette) = self.command_palette.as_mut() else {
            return;
        };
        if count == 0 {
            return;
        }
        palette.selected = if down {
            (palette.selected + 1) % count
        } else {
            (palette.selected + count - 1) % count
        };
        let selected = palette.selected;
        palette
            .scroll
            .scroll_to_item(selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(crate) fn run_selected_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.command_palette_actions(cx);
        if actions.is_empty() {
            return;
        }
        let selected = self
            .command_palette
            .as_ref()
            .map(|palette| palette.selected)
            .unwrap_or(0)
            .min(actions.len() - 1);
        self.run_command(actions[selected], window, cx);
    }

    pub(crate) fn run_command(
        &mut self,
        action: CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_palette = None;
        match action {
            CommandId::NewProject => self.pick(true, window, cx),
            CommandId::OpenProject => self.pick(false, window, cx),
            CommandId::CloseProject => self.close(cx),
            CommandId::GoHome => self.navigate_to(Page::Home, window, cx),
            CommandId::GoWorkspace => self.show_assets(window, cx),
            CommandId::GoProjects => self.navigate_to(Page::Projects, window, cx),
            CommandId::GoSettings => self.navigate_to(Page::Settings, window, cx),
            CommandId::GoMods => self.navigate_to(Page::Mods, window, cx),
            CommandId::SearchProject => self.open_search(window, cx),
            CommandId::FindConflicts => self.open_conflicts(window, cx),
            CommandId::HashGenerator => self.open_hash_generator(window, cx),
            CommandId::ToggleEditMode => self.toggle_edit_lock(cx),
            CommandId::ToggleTheme => {
                let dark = !self.prefs.dark;
                self.set_dark(dark, window, cx);
            }
            CommandId::ToggleFolders => {
                self.hide_tree = !self.hide_tree;
                self.compact_pane = CompactPane::Content;
                self.focus_main_surface(window, cx);
            }
            CommandId::ToggleProperties => {
                self.hide_inspector = !self.hide_inspector;
                self.compact_pane = CompactPane::Content;
                self.focus_main_surface(window, cx);
            }
            CommandId::Refresh => self.refresh(cx),
            CommandId::OpenText => self.open_selected_text(window, cx),
            CommandId::OpenHex => self.open_selected_hex(window, cx),
            CommandId::Rename => self.open_rename_prompt(window, cx),
            CommandId::Delete => self.open_delete_prompt(cx),
            CommandId::PreviewModel => self.open_model_preview(window, cx),
            CommandId::PreviewTexture => self.open_texture_preview(window, cx),
        }
        cx.notify();
    }

    pub(crate) fn mods_target_root(&self) -> Option<PathBuf> {
        if let Some(project) = &self.project {
            Some(project.root.clone())
        } else {
            self.prefs
                .mods_directory
                .clone()
                .filter(|path| path.is_dir())
                .map(|path| std::path::absolute(&path).unwrap_or(path))
        }
    }

    fn mod_target_source(&self) -> Result<ModTargetSource, String> {
        if let Some(project) = &self.project {
            return Ok(ModTargetSource::Project(project.clone()));
        }
        let Some(directory) = self.prefs.mods_directory.clone() else {
            return Err(t("mods.no_target"));
        };
        if !directory.is_dir() {
            return Err(t("mods.no_target"));
        }
        Ok(ModTargetSource::Folder(directory))
    }

    pub fn reload_mods(&mut self, cx: &mut Context<Self>) {
        if self.mods_busy.is_some() {
            return;
        }
        let target = match self.mod_target_source() {
            Ok(target) => target,
            Err(_) => {
                self.mods.clear();
                self.mods_error = None;
                self.mod_selected = None;
                cx.notify();
                return;
            }
        };
        match target.load_mods() {
            Ok(loaded) => {
                let recovered = loaded.recovered;
                self.mods = loaded.mods;
                self.mods_error = None;
                if self.mod_selected.as_ref().is_none_or(|selected| {
                    !self.mods.iter().any(|installed| &installed.id == selected)
                }) {
                    self.mod_selected = self.mods.last().map(|installed| installed.id.clone());
                }
                if recovered {
                    self.feedback = Feedback::Status("mods.recovered");
                }
            }
            Err(error) => {
                self.mods.clear();
                self.mods_error = Some(error);
                self.mod_selected = None;
            }
        }
        cx.notify();
    }

    pub fn pick_mod_package(&mut self, cx: &mut Context<Self>) {
        if self.mods_busy.is_some() {
            self.feedback = Feedback::error(t("mods.busy"));
            cx.notify();
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("mods.pick_prompt").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |shell, cx| match result {
                Ok(Ok(Some(paths))) => shell.queue_mod_packages(paths, cx),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    shell.feedback =
                        Feedback::error(tf("error.open_picker", &[("reason", &error.to_string())]));
                    cx.notify();
                }
                Err(_) => {
                    shell.feedback = Feedback::error(t("error.picker_closed_open"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn pick_mods_folder(&mut self, cx: &mut Context<Self>) {
        if self.mods_busy.is_some() {
            self.feedback = Feedback::error(t("mods.busy"));
            cx.notify();
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("mods.pick_folder").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next().filter(|path| path.is_dir()) {
                            shell.prefs.mods_directory = Some(path);
                            shell.save_prefs(cx);
                            shell.reload_mods(cx);
                            shell.start_next_mod_parse(cx);
                        } else {
                            shell.mod_queue.clear();
                        }
                    }
                    Ok(Ok(None)) => {
                        shell.mod_queue.clear();
                    }
                    Ok(Err(error)) => {
                        shell.mod_queue.clear();
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                    }
                    Err(_) => {
                        shell.mod_queue.clear();
                        shell.feedback = Feedback::error(t("error.picker_closed_open"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn queue_mod_packages(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if self.mods_busy.is_some() {
            self.feedback = Feedback::error(t("mods.busy"));
            cx.notify();
            return;
        }
        let mut packages = Vec::with_capacity(paths.len());
        for path in paths {
            let is_package = path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("oiv"));
            if !is_package {
                self.feedback = Feedback::error(t("mods.only_oiv"));
                cx.notify();
                return;
            }
            packages.push(path);
        }
        self.mod_queue.extend(packages);
        if self.mod_target_source().is_err() {
            self.pick_mods_folder(cx);
        } else {
            self.start_next_mod_parse(cx);
        }
    }

    pub(crate) fn accept_mod_drop(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.mod_drop_active = false;
        self.queue_mod_packages(paths.to_vec(), cx);
    }

    pub(crate) fn mod_drag_hover(&mut self, hover: bool, cx: &mut Context<Self>) {
        if self.page == Page::Mods && self.mod_drop_active != hover {
            self.mod_drop_active = hover;
            cx.notify();
        }
    }

    fn start_next_mod_parse(&mut self, cx: &mut Context<Self>) {
        if self.mods_busy.is_some() || self.mod_reading || self.mod_review.is_some() {
            return;
        }
        let Some(path) = self.mod_queue.pop_front() else {
            return;
        };
        let target = match self.mod_target_source() {
            Ok(target) => target,
            Err(error) => {
                self.mod_queue.clear();
                self.feedback = Feedback::error(error);
                cx.notify();
                return;
            }
        };
        let mods = self.mods.clone();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.mod_reading = true;
        self.mods_busy = Some(ModsBusy {
            action: ModsBusyKind::Reading,
            name,
        });
        self.mods_job = self.mods_job.wrapping_add(1);
        let request = self.mods_job;
        let scheduler = self.scheduler.clone();
        let job_path = path.clone();
        cx.spawn(async move |this, cx| {
            let task = scheduler.submit(
                Priority::Normal,
                Some("mods-parse".into()),
                move |_cancel| {
                    let package = crate::oiv::read_package(&job_path)?;
                    target.preview(&package, &mods)
                },
            );
            let result = task.await.unwrap_or_else(|_| Err("cancelled".to_owned()));
            let _ = this.update_in(cx, |shell, window, cx| {
                if shell.mods_job != request {
                    return;
                }
                shell.mod_reading = false;
                shell.mods_busy = None;
                match result {
                    Ok(preview) => {
                        shell.mod_review = Some(ModReview {
                            preview,
                            scroll: UniformListScrollHandle::new(),
                        });
                        window.focus(&shell.mod_review_focus, cx);
                    }
                    Err(error) => {
                        shell.mod_queue.clear();
                        shell.feedback =
                            Feedback::error(tf("mods.package_failed", &[("reason", &error)]));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn cancel_mod_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mod_review.take().is_some() {
            self.focus_main_surface(window, cx);
            cx.notify();
            self.start_next_mod_parse(cx);
        }
    }

    pub fn start_mod_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.edit_locked {
            self.feedback = Feedback::error(t("mods.edit_locked"));
            cx.notify();
            return;
        }
        if self.mods_busy.is_some() {
            self.feedback = Feedback::error(t("mods.busy"));
            cx.notify();
            return;
        }
        let target = match self.mod_target_source() {
            Ok(target) => target,
            Err(error) => {
                self.feedback = Feedback::error(error);
                cx.notify();
                return;
            }
        };
        let Some(review) = self.mod_review.take() else {
            return;
        };
        let package = review.preview.package;
        let name = package.metadata.name.clone();
        let target_root = target.root();
        self.mods_job = self.mods_job.wrapping_add(1);
        let job = self.mods_job;
        self.mods_busy = Some(ModsBusy {
            action: ModsBusyKind::Installing,
            name: name.clone(),
        });
        self.focus_main_surface(window, cx);
        cx.notify();
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            let task =
                scheduler.submit(Priority::High, Some("mods-install".into()), move |cancel| {
                    target.install(&package, &cancel)
                });
            let result = task.await.unwrap_or_else(|_| Err("cancelled".to_owned()));
            let _ = this.update_in(cx, |shell, window, cx| {
                if shell.mods_target_root().as_deref() != Some(target_root.as_path())
                    || shell.mods_job != job
                {
                    if shell.mods_job == job {
                        shell.mods_busy = None;
                    }
                    cx.notify();
                    return;
                }
                shell.mods_busy = None;
                match result {
                    Ok((installed, mods)) => {
                        let count = installed.operations.len();
                        shell.mods = mods;
                        shell.mods_error = None;
                        shell.mod_selected = Some(installed.id.clone());
                        shell.feedback = Feedback::Text(tf(
                            "mods.installed",
                            &[("name", &installed.name), ("count", &count.to_string())],
                        ));
                        shell.focus_main_surface(window, cx);
                        shell.start_next_mod_parse(cx);
                    }
                    Err(error) => {
                        shell.mod_queue.clear();
                        shell.feedback = Feedback::error(tf(
                            "mods.install_failed",
                            &[("name", &name), ("reason", &error)],
                        ));
                        shell.focus_main_surface(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_mod_remove(&mut self, mod_id: String, cx: &mut Context<Self>) {
        if self.prefs.edit_locked {
            self.feedback = Feedback::error(t("mods.edit_locked"));
            cx.notify();
            return;
        }
        if self.mods_busy.is_some() {
            self.feedback = Feedback::error(t("mods.busy"));
            cx.notify();
            return;
        }
        let target = match self.mod_target_source() {
            Ok(target) => target,
            Err(error) => {
                self.feedback = Feedback::error(error);
                cx.notify();
                return;
            }
        };
        let Some(index) = self
            .mods
            .iter()
            .position(|installed| installed.id == mod_id)
        else {
            return;
        };
        if let Some((blocking, path)) = crate::mods::later_conflict(&self.mods, index) {
            self.feedback = Feedback::error(tf(
                "mods.remove_blocked",
                &[("name", &blocking), ("path", &path)],
            ));
            cx.notify();
            return;
        }
        let name = self.mods[index].name.clone();
        let target_root = target.root();
        self.mods_job = self.mods_job.wrapping_add(1);
        let job = self.mods_job;
        self.mods_busy = Some(ModsBusy {
            action: ModsBusyKind::Removing,
            name: name.clone(),
        });
        cx.notify();
        let scheduler = self.scheduler.clone();
        let job_id = mod_id.clone();
        cx.spawn(async move |this, cx| {
            let task =
                scheduler.submit(Priority::High, Some("mods-remove".into()), move |_cancel| {
                    target.remove(&job_id)
                });
            let result = task.await.unwrap_or_else(|_| Err("cancelled".to_owned()));
            let _ = this.update_in(cx, |shell, _window, cx| {
                if shell.mods_target_root().as_deref() != Some(target_root.as_path())
                    || shell.mods_job != job
                {
                    if shell.mods_job == job {
                        shell.mods_busy = None;
                    }
                    cx.notify();
                    return;
                }
                shell.mods_busy = None;
                match result {
                    Ok((removed, mods)) => {
                        shell.mods = mods;
                        shell.mods_error = None;
                        if shell.mod_selected.as_deref() == Some(removed.id.as_str()) {
                            shell.mod_selected =
                                shell.mods.last().map(|installed| installed.id.clone());
                        }
                        shell.feedback =
                            Feedback::Text(tf("mods.removed", &[("name", &removed.name)]));
                    }
                    Err(error) => {
                        shell.feedback = Feedback::error(tf(
                            "mods.remove_failed",
                            &[("name", &name), ("reason", &error)],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_debug_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_menu = false;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    pub fn step_debug_menu(&mut self, down: bool, cx: &mut Context<Self>) {
        let last = DebugTarget::ALL.len().saturating_sub(1);
        self.debug_menu_selected = if down {
            (self.debug_menu_selected + 1).min(last)
        } else {
            self.debug_menu_selected.saturating_sub(1)
        };
        self.debug_menu_scroll
            .scroll_to_item(self.debug_menu_selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Activates a debug row, closing the menu first unless the row is the
    /// frame toggle (which should stay visible while it changes).
    pub fn activate_debug_target(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = DebugTarget::ALL.get(index).copied() else {
            return;
        };
        if !target.enabled(self, cx) {
            return;
        }
        if target == DebugTarget::ToggleFrame {
            target.activate(self, window, cx);
            cx.notify();
            return;
        }
        self.debug_menu = false;
        target.activate(self, window, cx);
        cx.notify();
    }

    /// Returns to the workspace asset list from any centre surface.
    pub fn show_assets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.search = None;
        self.archive_filter = None;
        self.compact_pane = CompactPane::Content;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn sync_editor_lock(&mut self, cx: &mut Context<Self>) {
        let locked = self.prefs.edit_locked;
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_read_only(locked, cx));
        }
    }

    pub fn set_edit_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.prefs.edit_locked != locked {
            self.prefs.edit_locked = locked;
            self.sync_editor_lock(cx);
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// Title-bar lock: locking is immediate, unlocking may ask first.
    pub fn toggle_edit_lock(&mut self, cx: &mut Context<Self>) {
        if self.prefs.edit_locked {
            if self.prefs.edit_lock_prompt {
                self.unlock_prompt = true;
                self.unlock_prompt_dont_ask = false;
                self.unlock_focus_pending = true;
            } else {
                self.set_edit_locked(false, cx);
            }
        } else {
            if self.has_unsaved(cx) {
                self.feedback = Feedback::Status("status.save_before_lock");
                cx.notify();
                return;
            }
            self.set_edit_locked(true, cx);
        }
        cx.notify();
    }

    pub fn confirm_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.unlock_prompt_dont_ask {
            self.prefs.edit_lock_prompt = false;
        }
        self.unlock_prompt = false;
        self.set_edit_locked(false, cx);
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    pub fn cancel_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unlock_prompt = false;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    pub fn open_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.about_open = true;
        window.focus(&self.about_focus, cx);
        cx.notify();
    }

    /// Returns focus to whatever surface was underneath a modal.
    fn focus_main_surface(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Workspace {
            if self.show_editor
                && let Some(editor) = &self.editor
                && editor.read(cx).has_tabs()
            {
                editor.update(cx, |editor, cx| editor.focus_active(window, cx));
                return;
            }
            window.focus(&self.list_focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub fn close_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.about_open = false;
        self.about_license_scroll = false;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    /// Opens the hidden Magic 8-Ball with a fresh reply.
    pub fn open_eight_ball(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.eight_ball_answer = self.eight_ball_fortune.roll();
        self.eight_ball_open = true;
        window.focus(&self.eight_ball_focus, cx);
        cx.notify();
    }

    pub fn close_eight_ball(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.eight_ball_open = false;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    /// Rolls a new reply while the window stays open.
    pub fn shake_eight_ball(&mut self, cx: &mut Context<Self>) {
        self.eight_ball_answer = self.eight_ball_fortune.roll();
        cx.notify();
    }

    /// Feeds the hidden Shift + HOWSMYLUCK word on Home.
    pub(crate) fn eight_ball_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.eight_ball_ready() {
            self.eight_ball_sequence.reset();
            self.eight_ball_last_key = None;
            return;
        }
        // A window that lost focus while Shift was held may miss the key-up;
        // a short idle window keeps that progress from surviving a return.
        if self
            .eight_ball_last_key
            .is_some_and(|last| last.elapsed() > std::time::Duration::from_secs(3))
        {
            self.eight_ball_sequence.reset();
        }
        let modifiers = event.keystroke.modifiers;
        let other_modifiers = modifiers.control || modifiers.alt || modifiers.platform;
        if self
            .eight_ball_sequence
            .press(&event.keystroke.key, modifiers.shift, other_modifiers)
        {
            self.eight_ball_last_key = None;
            self.open_eight_ball(window, cx);
        } else {
            self.eight_ball_last_key = Some(std::time::Instant::now());
        }
    }

    /// Releasing Shift breaks the word even when no other key was pressed.
    pub(crate) fn eight_ball_key_up(&mut self, event: &KeyUpEvent) {
        if event.keystroke.key == "shift" {
            self.eight_ball_sequence.reset();
            self.eight_ball_last_key = None;
        }
    }

    /// A modal surface currently owns the window. Global shortcuts stay inert
    /// while one is visible so they cannot steal its focus or stack another.
    pub(crate) fn overlay_open(&self) -> bool {
        self.command_palette.is_some()
            || self.mod_review.is_some()
            || self.archive_import.is_some()
            || self.about_open
            || self.sponsor_open
            || self.eight_ball_open
            || self.archive_texture_large
            || self.debug_menu
            || self.unlock_prompt
            || self.new_project.is_some()
            || self.file_prompt.is_some()
            || self.delete_prompt.is_some()
            || self.game_block.is_some()
            || self.wanted_level.is_some()
    }

    /// The easter egg belongs to Home and never fires over another surface.
    fn eight_ball_ready(&self) -> bool {
        self.page == Page::Home
            && !self.eight_ball_open
            && !self.about_open
            && !self.sponsor_open
            && !self.debug_menu
            && !self.unlock_prompt
            && !self.crime_reported
            && !self.debug_busted
            && !self.debug_game_block
            && self.new_project.is_none()
            && self.file_prompt.is_none()
            && self.delete_prompt.is_none()
            && self.game_block.is_none()
            && self.wanted_level.is_none()
            && self.recovery.is_none()
    }

    /// Shows the closing notice without leaving; tests use this.
    pub fn show_game_block(&mut self, exe: String, cx: &mut Context<Self>) {
        self.game_block = Some(exe);
        cx.notify();
    }

    /// A monitored game or multiplayer client was found: VICE ends itself after a
    /// short notice so unsaved edits can be read, and never touches the game.
    pub fn block_for_game(&mut self, exe: String, cx: &mut Context<Self>) {
        if self.game_block.is_some() {
            return;
        }
        self.show_game_block(exe, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }

    /// Opens the sponsor window over the current page.
    pub fn open_sponsor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sponsor_open = true;
        window.focus(&self.sponsor_focus, cx);
        cx.notify();
    }

    pub fn close_sponsor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sponsor_open = false;
        self.focus_main_surface(window, cx);
        cx.notify();
    }

    /// Opens `path` in the read-only hex view in the centre pane.
    pub fn open_hex(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.hex_id += 1;
        let goto = cx.new(|cx| InputState::new(window, cx).placeholder(t("hex.goto_placeholder")));
        let events = cx.subscribe_in(&goto, window, |shell, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                shell.hex_goto(window, cx);
            }
        });
        let view = HexView {
            path,
            id: self.hex_id,
            len: None,
            signature: None,
            chunks: hex::ChunkCache::default(),
            scroll: UniformListScrollHandle::new(),
            mark: None,
            changed: false,
            error: None,
            focus: cx.focus_handle().tab_stop(true),
            goto,
            goto_error: None,
            _goto_events: events,
        };
        window.focus(&view.focus, cx);
        self.hex = Some(view);
        self.ensure_hex_rows(0, 40, cx);
        cx.notify();
    }

    pub fn open_selected_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.browser.selection() else {
            return;
        };
        if entry.kind == vice_core::EntryKind::File {
            self.open_hex(entry.relative.clone(), window, cx);
        }
    }

    pub fn close_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = &self.hex {
            self.scheduler.cancel_prefix(&format!("hex:{}:", view.id));
        }
        self.hex = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Opens a checksum report for the current folder and everything below it.
    pub fn open_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.browser.current.clone();
        self.report_folder(root, window, cx);
    }

    /// Opens a checksum report for one project-relative folder.
    pub fn report_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_report(project, root, None, window, cx);
    }

    /// Hashes only the selected files and shows them in the checksum report.
    pub fn report_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let rows = self
            .browser
            .selected_paths()
            .iter()
            .filter_map(|path| {
                self.browser
                    .rows()
                    .iter()
                    .find(|entry| &entry.relative == path && entry.kind == EntryKind::File)
                    .map(|entry| ReportRow {
                        path: entry.relative.clone(),
                        bytes: entry.bytes,
                        digest: None,
                    })
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return;
        }
        let root = self.browser.current.clone();
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_report(project, root, Some(rows), window, cx);
    }

    /// Opens the conflict inspector for the whole project.
    pub fn open_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.is_none() {
            return;
        }
        self.cancel_surface_jobs();
        self.page = Page::Workspace;
        self.show_editor = false;
        self.search = None;
        self.report = None;
        self.hex = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.hashgen = None;
        self.archive_filter = None;
        self.compact_pane = CompactPane::Content;
        let focus = cx.focus_handle().tab_stop(true);
        self.conflicts = Some(ConflictView {
            state: ConflictState::Loading(Arc::new(())),
            focus: focus.clone(),
            scroll: UniformListScrollHandle::new(),
        });
        window.focus(&focus, cx);
        self.ensure_search_index(cx);
        self.ensure_archive_index(cx);
        self.maybe_compute_conflicts(cx);
        cx.notify();
    }

    pub fn close_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_key("conflict-scan");
        self.conflicts = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Reveals a conflict location in the file list or opens its archive entry.
    pub fn open_conflict_location(
        &mut self,
        group: usize,
        location: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.conflicts.as_ref().and_then(|view| {
            let ConflictState::Ready(report) = &view.state else {
                return None;
            };
            let location = report.groups.get(group)?.locations.get(location)?;
            Some((
                location.archive.clone(),
                location.levels.clone(),
                location.path.clone(),
            ))
        }) else {
            return;
        };
        self.conflicts = None;
        match location.0 {
            Some(archive) => {
                self.reveal_archive_entry(archive, location.1, location.2, false, window, cx)
            }
            None => self.reveal(location.2, window, cx),
        }
    }

    pub fn retry_conflicts(&mut self, cx: &mut Context<Self>) {
        if self.conflicts.is_none() {
            return;
        }
        if matches!(&self.search_index, None | Some(SearchIndex::Failed(_))) {
            self.search_index = None;
            self.ensure_search_index(cx);
        }
        if matches!(
            &self.archive_index,
            None | Some(search::ArchiveIndex::Failed(_))
        ) {
            self.scheduler.cancel_key("archive-search-index");
            self.archive_index = None;
            self.ensure_archive_index(cx);
        }
        if let Some(view) = self.conflicts.as_mut() {
            view.state = ConflictState::Loading(Arc::new(()));
        }
        self.maybe_compute_conflicts(cx);
        cx.notify();
    }

    /// Starts the grouping job once both listings are ready.
    fn maybe_compute_conflicts(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.conflicts.as_mut() else {
            return;
        };
        let ConflictState::Loading(ticket) = &view.state else {
            return;
        };
        if let Some(SearchIndex::Failed(reason)) = &self.search_index {
            view.state = ConflictState::Failed(reason.clone());
            return;
        }
        if let Some(search::ArchiveIndex::Failed(reason)) = &self.archive_index {
            view.state = ConflictState::Failed(reason.clone());
            return;
        }
        let (Some(SearchIndex::Ready(walk)), Some(search::ArchiveIndex::Ready(archives))) =
            (&self.search_index, &self.archive_index)
        else {
            return;
        };
        let walk = Arc::clone(walk);
        let archives = Arc::clone(archives);
        let ticket = Arc::clone(ticket);
        let current = Arc::downgrade(&ticket);
        view.state = ConflictState::Computing(Arc::clone(&ticket));
        let job = self.scheduler.submit(
            Priority::Low,
            Some("conflict-scan".into()),
            move |_cancel| conflicts::scan(&walk, &archives),
        );
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |shell, cx| {
                let retry = {
                    let Some(view) = shell.conflicts.as_mut() else {
                        return;
                    };
                    let still_wanted = matches!(
                        &view.state,
                        ConflictState::Computing(state) if Arc::as_ptr(state) == current.as_ptr()
                    );
                    if !still_wanted {
                        return;
                    }
                    match result {
                        Ok(report) => {
                            view.state = ConflictState::Ready(Arc::new(report));
                            false
                        }
                        Err(error) if error.panicked => {
                            view.state = ConflictState::Failed(t("search.failed_panic"));
                            false
                        }
                        Err(_) => {
                            view.state = ConflictState::Loading(Arc::new(()));
                            true
                        }
                    }
                };
                if retry {
                    shell.maybe_compute_conflicts(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_report(
        &mut self,
        project: Project,
        root: PathBuf,
        only: Option<Vec<ReportRow>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.report_request += 1;
        self.conflicts = None;
        let id = self.report_request;
        let selected_only = only.is_some();
        let request = Arc::new(());
        let ticket = Arc::downgrade(&request);
        let scheduler = self.scheduler.clone();
        let focus = cx.focus_handle().tab_stop(true);
        self.report = Some(ChecksumReport {
            id,
            root: root.clone(),
            rows: Vec::new(),
            total_bytes: 0,
            unreadable: 0,
            done: 0,
            failed: 0,
            error: None,
            running: Some(request),
            focus: focus.clone(),
            scroll: UniformListScrollHandle::new(),
            comparison: None,
            selected_only,
            compare_open: false,
            manifest_input: None,
            manifest_error: None,
        });
        window.focus(&focus, cx);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (rows, unreadable) = match only {
                Some(rows) => (rows, 0),
                None => {
                    let mut walk_priority = Priority::Low;
                    let walked = loop {
                        let walk_project = project.clone();
                        let worker = ticket.clone();
                        let walk_root = root.clone();
                        let walk = scheduler.submit(
                            walk_priority,
                            Some(format!("report-walk:{id}")),
                            move |cancel| {
                                walk_project.walk_from(&walk_root, || {
                                    worker.strong_count() == 0 || cancel.is_cancelled()
                                })
                            },
                        );
                        match walk.await {
                            Ok(walked) => break walked,
                            Err(error) if error.panicked => return,
                            Err(_) if ticket.strong_count() > 0 => {
                                // Retry above Low work so a stream of
                                // preemptions cannot restart this walk forever.
                                walk_priority = Priority::Normal;
                                continue;
                            }
                            Err(_) => return,
                        }
                    };
                    match walked {
                        Ok(walk) => (
                            walk.entries
                                .into_iter()
                                .filter(|entry| entry.kind == EntryKind::File)
                                .map(|entry| ReportRow {
                                    path: entry.relative,
                                    bytes: entry.bytes,
                                    digest: None,
                                })
                                .collect(),
                            walk.unreadable.len(),
                        ),
                        Err(error) => {
                            let _ = this.update(cx, |shell, cx| {
                                if let Some(report) =
                                    shell.report.as_mut().filter(|report| report.id == id)
                                {
                                    report.error = Some(read_reason(&error));
                                    report.running = None;
                                    cx.notify();
                                }
                            });
                            return;
                        }
                    }
                }
            };
            let mut files = Vec::new();
            let mut wanted = true;
            let applied = this.update(cx, |shell, cx| {
                let Some(report) = shell.report.as_mut().filter(|report| report.id == id) else {
                    wanted = false;
                    return;
                };
                report.unreadable = unreadable;
                report.rows = rows;
                report.total_bytes = report.rows.iter().filter_map(|row| row.bytes).sum();
                files = report.rows.iter().map(|row| row.path.clone()).collect();
                cx.notify();
            });
            if applied.is_err() || !wanted {
                return;
            }
            if files.is_empty() {
                let _ = this.update(cx, |shell, cx| {
                    if let Some(report) = shell.report.as_mut().filter(|report| report.id == id) {
                        report.running = None;
                        cx.notify();
                    }
                });
                return;
            }
            for (index, path) in files.into_iter().enumerate() {
                if ticket.strong_count() == 0 {
                    break;
                }
                let mut hash_priority = Priority::Low;
                let result = loop {
                    let hash_project = project.clone();
                    let hash_path = path.clone();
                    let worker = ticket.clone();
                    let read = scheduler.submit(
                        hash_priority,
                        Some(format!("report-hash:{id}:{index}")),
                        move |cancel| {
                            hash_project.asset_sha256(&hash_path, || {
                                worker.strong_count() == 0 || cancel.is_cancelled()
                            })
                        },
                    );
                    match read.await {
                        Ok(result) => break result,
                        Err(error) if error.panicked => return,
                        Err(_) if ticket.strong_count() > 0 => {
                            hash_priority = Priority::Normal;
                            continue;
                        }
                        Err(_) => return,
                    }
                };
                let interrupted = matches!(
                    &result,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted
                );
                let mut alive = false;
                let updated = this.update(cx, |shell, cx| {
                    let Some(report) = shell.report.as_mut().filter(|report| report.id == id)
                    else {
                        return;
                    };
                    let Some(row) = report.rows.get_mut(index) else {
                        return;
                    };
                    match result {
                        Ok(digest) => {
                            row.digest = Some(Ok(digest));
                            report.done += 1;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(error) => {
                            row.digest = Some(Err(read_reason(&error)));
                            report.done += 1;
                            report.failed += 1;
                        }
                    }
                    alive = true;
                    cx.notify();
                });
                if updated.is_err() || !alive || interrupted {
                    break;
                }
            }
            let _ = this.update(cx, |shell, cx| {
                if let Some(report) = shell.report.as_mut().filter(|report| report.id == id) {
                    report.running = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn copy_report(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.report else {
            return;
        };
        let text = report.copy_text();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.feedback = Feedback::Status("status.report_copied");
        cx.notify();
    }

    pub fn open_manifest_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = self.report.as_mut() else {
            return;
        };
        if report.running.is_some() {
            return;
        }
        if report.manifest_input.is_none() {
            report.manifest_input = Some(cx.new(|cx| TextareaState::new(window, cx)));
        }
        report.compare_open = true;
        report.manifest_error = None;
        let input = report.manifest_input.as_ref().unwrap().clone();
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn cancel_manifest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = self.report.as_mut() else {
            return;
        };
        report.compare_open = false;
        report.manifest_error = None;
        window.focus(&report.focus, cx);
        cx.notify();
    }

    pub fn compare_manifest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = self.report.as_mut() else {
            return;
        };
        let Some(input) = report.manifest_input.as_ref() else {
            return;
        };
        let manifest = parse_manifest(input.read(cx).value().as_ref());
        if manifest.entries.is_empty() {
            report.manifest_error = Some(t("report.manifest_empty"));
            cx.notify();
            return;
        }
        report.comparison = Some(compare(&report.rows, &report.root, &manifest));
        report.compare_open = false;
        report.manifest_error = None;
        window.focus(&report.focus, cx);
        cx.notify();
    }

    pub fn clear_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = self.report.as_mut() else {
            return;
        };
        report.comparison = None;
        window.focus(&report.focus, cx);
        cx.notify();
    }

    pub fn browse_manifest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = self.report.as_ref() else {
            return;
        };
        let id = report.id;
        let scheduler = self.scheduler.clone();
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("report.choose_manifest").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let loaded = scheduler
                .submit(
                    Priority::High,
                    Some("manifest-load".into()),
                    move |_cancel| {
                        let metadata = std::fs::metadata(&path).map_err(ManifestLoad::Read)?;
                        if metadata.len() > MAX_MANIFEST_BYTES {
                            return Err(ManifestLoad::TooLarge);
                        }
                        let bytes = std::fs::read(&path).map_err(ManifestLoad::Read)?;
                        String::from_utf8(bytes).map_err(|_| ManifestLoad::NotUtf8)
                    },
                )
                .await;
            let loaded = match loaded {
                Ok(loaded) => loaded,
                Err(_) => {
                    let _ = this.update_in(cx, |shell, _window, cx| {
                        if let Some(report) = shell.report.as_mut().filter(|report| report.id == id)
                        {
                            report.manifest_error = Some(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |shell, window, cx| {
                let Some(report) = shell.report.as_mut().filter(|report| report.id == id) else {
                    return;
                };
                match loaded {
                    Ok(text) => {
                        if let Some(input) = report.manifest_input.clone() {
                            input.update(cx, |state, cx| state.set_value(text, window, cx));
                        }
                        report.manifest_error = None;
                        report.compare_open = true;
                    }
                    Err(ManifestLoad::TooLarge) => {
                        report.manifest_error = Some(t("report.manifest_too_large"))
                    }
                    Err(ManifestLoad::NotUtf8) => {
                        report.manifest_error = Some(t("report.manifest_not_utf8"))
                    }
                    Err(ManifestLoad::Read(error)) => {
                        report.manifest_error = Some(tf(
                            "report.manifest_unreadable",
                            &[("reason", &read_reason(&error))],
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_prefix("report-");
        self.report = None;
        self.conflicts = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub fn retry_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, only)) = self.report.as_ref().map(|report| {
            let only: Option<Vec<ReportRow>> = report.selected_only.then(|| {
                report
                    .rows
                    .iter()
                    .map(|row| ReportRow {
                        path: row.path.clone(),
                        bytes: row.bytes,
                        digest: None,
                    })
                    .collect()
            });
            (report.root.clone(), only)
        }) else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        self.start_report(project, root, only, window, cx);
    }

    /// Requests every chunk the view could show from its top row.
    /// Ensures every chunk covering rows `first..=last`, plus a little lookahead, is loaded.
    /// The uniform list calls this for its visible range as it renders.
    pub fn ensure_hex_rows(&mut self, first: u64, last: u64, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let scheduler = self.scheduler.clone();
        let Some(view) = &mut self.hex else {
            return;
        };
        let (first_byte, last_byte) = match view.len {
            Some(0) => return,
            Some(len) => (
                first.saturating_mul(ROW_BYTES),
                (last.saturating_add(LOOKAHEAD_ROWS))
                    .saturating_mul(ROW_BYTES)
                    .min(len - 1),
            ),
            // Until the first chunk reports the length, read only the start.
            None => (0, 0),
        };
        let first_chunk = first_byte / CHUNK_BYTES;
        let last_chunk = last_byte / CHUNK_BYTES;
        for index in first_chunk..=last_chunk {
            if view.chunks.get(index).is_some() {
                continue;
            }
            view.chunks.insert(index, Chunk::Loading);
            view.chunks.trim(index);
            let id = view.id;
            let path = view.path.clone();
            let project = project.clone();
            let read = scheduler.submit(
                Priority::High,
                Some(format!("hex:{id}:{index}")),
                move |cancel| {
                    if cancel.is_cancelled() {
                        return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
                    }
                    project.read_asset_range(&path, index * CHUNK_BYTES, CHUNK_BYTES as usize)
                },
            );
            cx.spawn(async move |this, cx| {
                let result = match read.await {
                    Ok(result) => result,
                    Err(_) => {
                        let _ = this.update(cx, |shell, cx| {
                            if let Some(view) = &mut shell.hex
                                && view.id == id
                                && matches!(view.chunks.get(index), Some(Chunk::Loading))
                            {
                                view.chunks.remove(index);
                                cx.notify();
                            }
                        });
                        return;
                    }
                };
                let _ = this.update(cx, |shell, cx| {
                    let Some(view) = &mut shell.hex else {
                        return;
                    };
                    if view.id != id || !matches!(view.chunks.get(index), Some(Chunk::Loading)) {
                        return;
                    }
                    match result {
                        Ok(range) => {
                            match view.len {
                                None => view.len = Some(range.len),
                                Some(len) if len != range.len => view.changed = true,
                                Some(_) => {}
                            }
                            if index == 0 {
                                view.signature = hex::signature(&range.bytes);
                            }
                            view.chunks
                                .insert(index, Chunk::Ready(Arc::from(range.bytes)));
                        }
                        Err(err) => {
                            view.chunks.insert(index, Chunk::Failed);
                            view.error = Some(tf(
                                "hex.failed",
                                &[
                                    ("path", &view.path.display().to_string()),
                                    ("reason", &read_reason(&err)),
                                ],
                            ));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The row the uniform list currently shows first.
    pub fn hex_top_row(&self) -> usize {
        self.hex.as_ref().map_or(0, |view| view.top_row())
    }

    /// Scrolls the list so `row` starts at the top.
    pub fn scroll_hex_to(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(view) = &self.hex {
            view.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Moves by `rows` from the current top row.
    pub fn scroll_hex_by(&mut self, rows: i64, cx: &mut Context<Self>) {
        let Some(view) = &self.hex else {
            return;
        };
        let top = view.top_row();
        let max = hex::row_count(view.len.unwrap_or(0)).saturating_sub(1) as usize;
        let target = if rows < 0 {
            top.saturating_sub(rows.unsigned_abs() as usize)
        } else {
            top.saturating_add(rows as usize)
        }
        .min(max);
        view.scroll.scroll_to_item(target, ScrollStrategy::Top);
        cx.notify();
    }

    /// Jumps to the offset typed in the Go to field and marks that byte.
    pub fn hex_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.hex else {
            return;
        };
        let Some(len) = view.len else {
            return;
        };
        let text = view.goto.read(cx).value().to_string();
        match hex::parse_offset(&text) {
            None => view.goto_error = Some(t("hex.goto_invalid")),
            Some(offset) if offset >= len => {
                view.goto_error = Some(tf("hex.goto_past_end", &[("size", &len.to_string())]))
            }
            Some(offset) => {
                view.goto_error = None;
                view.mark = Some(offset);
                window.focus(&view.focus, cx);
                // Keep two rows of context above the target.
                let row = (offset / ROW_BYTES).saturating_sub(2) as usize;
                self.scroll_hex_to(row, cx);
                return;
            }
        }
        cx.notify();
    }

    /// Reads the file again from the start of the current view.
    pub fn reload_hex(&mut self, cx: &mut Context<Self>) {
        self.hex_id += 1;
        let id = self.hex_id;
        if let Some(view) = &mut self.hex {
            view.id = id;
            view.chunks.clear();
            view.len = None;
            view.signature = None;
            view.changed = false;
            view.error = None;
            view.scroll = UniformListScrollHandle::new();
        }
        self.ensure_hex_rows(0, 40, cx);
        cx.notify();
    }

    pub fn retry_hex(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.hex {
            view.chunks.clear_failed();
            view.error = None;
        }
        self.ensure_hex_rows(self.hex_top_row() as u64, 40, cx);
        cx.notify();
    }

    /// Opens the reference field under the digest and focuses it.
    pub fn focus_sha_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reference = self.sha_reference.get_or_insert_with(|| {
            let input = cx
                .new(|cx| InputState::new(window, cx).placeholder(t("sha.reference_placeholder")));
            let events = cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            ReferenceInput {
                input,
                _events: events,
            }
        });
        window.focus(&reference.input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn clear_sha_reference(&mut self, cx: &mut Context<Self>) {
        self.sha_reference = None;
        cx.notify();
    }

    fn apply_asset_filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let selected = self.browser.set_filter(query);
        if self.browser.visible_len() > 0 {
            self.list_scroll
                .scroll_to_item(selected.unwrap_or(0), ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    pub fn close_asset_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asset_filter = None;
        self.apply_asset_filter("", cx);
        window.focus(&self.list_focus, cx);
    }

    pub fn focus_archive_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rpf.is_none() {
            return;
        }
        let filter = self.archive_filter.get_or_insert_with(|| {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(t("rpf.filter_placeholder")));
            let events =
                cx.subscribe_in(
                    &input,
                    window,
                    |shell, input, event, window, cx| match event {
                        InputEvent::Change => {
                            shell.apply_archive_filter(&input.read(cx).value(), cx)
                        }
                        InputEvent::PressEnter { .. } => {
                            if let Some(surface) = &shell.rpf {
                                window.focus(&surface.focus, cx);
                            }
                        }
                        _ => {}
                    },
                );
            AssetFilterInput {
                input,
                _events: events,
            }
        });
        window.focus(&filter.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn apply_archive_filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(surface) = self.rpf.as_mut() else {
            return;
        };
        // Keep the text even while the TOC is still loading; the completion
        // callback applies it to the first visible listing.
        surface.query = query.to_owned();
        let Some(archive) = &surface.archive else {
            cx.notify();
            return;
        };
        let previous = surface
            .selected
            .and_then(|index| surface.visible.get(index).copied());
        let visible = rpf::filtered_children(archive, surface.current, query);
        let selected = previous.and_then(|entry| visible.iter().position(|index| *index == entry));
        let surface = self.rpf.as_mut().expect("checked above");
        surface.query = query.to_owned();
        surface.visible = visible;
        surface.selected = selected;
        surface.preview = None;
        surface.prune_selection();
        surface.scroll = UniformListScrollHandle::new();
        cx.notify();
        self.probe_archive_texture(cx);
    }

    pub fn clear_archive_filter(&mut self, cx: &mut Context<Self>) {
        self.archive_filter = None;
        self.apply_archive_filter("", cx);
    }

    pub fn close_archive_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.archive_filter = None;
        self.apply_archive_filter("", cx);
        if let Some(surface) = &self.rpf {
            window.focus(&surface.focus, cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        self.clear_recovery_checkpoint(cx);
        self.scheduler.cancel_key("project-open");
        self.open_request += 1;
        self.navigation_epoch += 1;
        self.reset_browser();
        self.project = None;
        if let Some(host) = &self.ijm {
            host.set_project(None);
        }
        self.feedback = Feedback::Idle;
        self.reload_mods(cx);
        cx.notify();
    }

    fn has_unsaved(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).is_dirty(cx))
    }

    /// The manifest defines the project; renaming or deleting it loses the
    /// only entry point VICE can reopen.
    fn is_project_manifest(&self, relative: &Path) -> bool {
        self.project
            .as_ref()
            .is_some_and(|project| project.root.join(relative) == project.manifest_path)
    }

    /// Whether a file, or anything below a folder, has an unsaved editor tab.
    fn dirty_editor_covers(&self, cx: &App, target: &Path) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            editor
                .read(cx)
                .drafts(cx)
                .iter()
                .any(|draft| draft.relative == target || draft.relative.starts_with(target))
        })
    }

    fn keep_unsaved_project(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.has_unsaved(cx) {
            return false;
        }
        self.page = Page::Workspace;
        self.show_editor = true;
        self.compact_pane = CompactPane::Content;
        self.feedback = Feedback::Status("status.save_first");
        cx.notify();
        true
    }

    pub fn confirm_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.has_unsaved(cx) {
            self.clear_recovery_checkpoint(cx);
            return true;
        }
        if self.close_prompt_pending {
            return false;
        }
        self.close_prompt_pending = true;
        let title = t("dialog.discard_title");
        let detail = t("dialog.discard_detail");
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[
                PromptButton::cancel(t("dialog.return")),
                PromptButton::new(t("dialog.discard_quit")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |owner, cx| {
            let discard = matches!(answer.await, Ok(1));
            let _ = owner.update_in(cx, |shell, window, cx| {
                shell.close_prompt_pending = false;
                if discard {
                    shell.forget_recovery_checkpoint();
                    window.remove_window();
                } else {
                    shell.page = Page::Workspace;
                    shell.show_editor = true;
                    shell.compact_pane = CompactPane::Content;
                    if let Some(editor) = &shell.editor {
                        editor.update(cx, |editor, cx| editor.focus_active(window, cx));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        false
    }

    pub fn open_selected_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.browser.selection() else {
            return;
        };
        if entry.kind == vice_core::EntryKind::File {
            if entry
                .relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rpf"))
            {
                self.open_archive(window, cx);
            } else if entry
                .relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"))
            {
                self.open_wtd(window, cx);
            } else if entry
                .relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("ytd"))
            {
                self.open_ytd(window, cx);
            } else {
                self.open_text(entry.relative.clone(), window, cx);
            }
        }
    }

    /// Selects one asset row and reads its file headers if it is a file.
    pub fn select_asset(&mut self, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        self.browser.select(index, path);
        self.read_file_headers(cx);
    }

    /// Moves the asset selection and reads the new file's headers.
    pub fn step_asset(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let index = self.browser.step(down)?;
        self.read_file_headers(cx);
        Some(index)
    }

    /// Ctrl+click: adds or removes one row from the selection.
    pub fn toggle_asset(&mut self, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        self.browser.toggle_selected(index, path);
        self.read_file_headers(cx);
    }

    /// Shift+click: extends the selection from the anchor to this row.
    pub fn extend_asset(&mut self, index: usize, cx: &mut Context<Self>) -> Option<usize> {
        self.browser.extend_selected(index);
        self.read_file_headers(cx);
        self.browser.selected_index()
    }

    /// Shift+Up/Down: moves the lead while the range stays anchored.
    pub fn shift_asset(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let index = self.browser.selected_index()?;
        let last = self.browser.visible_len().checked_sub(1)?;
        let next = if down {
            (index + 1).min(last)
        } else {
            index.saturating_sub(1)
        };
        self.browser.extend_selected(next);
        self.read_file_headers(cx);
        Some(next)
    }

    /// Ctrl+A in the asset list: selects every visible row.
    pub fn select_all_assets(&mut self, cx: &mut Context<Self>) {
        self.browser.select_all_visible();
        self.read_file_headers(cx);
    }

    /// Opens the rename prompt for the selected asset row.
    pub fn open_rename_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser.selected_count() != 1 {
            return;
        }
        let Some((relative, kind)) = self
            .browser
            .selection()
            .map(|entry| (entry.relative.clone(), entry.kind))
        else {
            return;
        };
        self.open_rename_at(relative, kind, window, cx);
    }

    /// Opens the rename prompt for one explicit entry, used by tree rows too.
    pub fn open_rename_at(
        &mut self,
        relative: PathBuf,
        kind: EntryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(kind, EntryKind::File | EntryKind::Directory) {
            return;
        }
        if self.is_project_manifest(&relative) {
            self.feedback = Feedback::error(t("fileops.manifest_locked"));
            cx.notify();
            return;
        }
        if self.dirty_editor_covers(cx, &relative) {
            self.feedback = Feedback::Status("status.save_first");
            cx.notify();
            return;
        }
        let Some(name) = relative.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let name = name.to_owned();
        let parent = relative
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_owned();
        self.open_file_prompt(
            FilePromptKind::Rename,
            Some(relative),
            parent,
            &name,
            window,
            cx,
        );
    }

    /// Opens the new-folder prompt inside `parent` (empty for the project root).
    pub fn open_new_folder_prompt(
        &mut self,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_prompt(FilePromptKind::NewFolder, None, parent, "", window, cx);
    }

    fn open_file_prompt(
        &mut self,
        kind: FilePromptKind,
        target: Option<PathBuf>,
        parent: PathBuf,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("fileops.name_placeholder")));
        input.update(cx, |state, cx| state.set_value(initial, window, cx));
        let events = cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => shell.submit_file_prompt(window, cx),
            InputEvent::Change => {
                if let Some(prompt) = &mut shell.file_prompt {
                    prompt.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        self.file_prompt = Some(FilePrompt {
            kind,
            target,
            parent,
            input: input.clone(),
            error: None,
            texture: None,
            texture_rename: None,
            _events: events,
        });
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |state, cx| state.select_all(window, cx));
        cx.notify();
    }

    pub fn cancel_file_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_prompt.take().is_some() {
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    pub fn submit_file_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.file_prompt.as_ref() else {
            return;
        };
        let kind = prompt.kind;
        if kind == FilePromptKind::TextureName {
            self.submit_texture_name(window, cx);
            return;
        }
        if kind == FilePromptKind::TextureRename {
            self.submit_texture_rename(window, cx);
            return;
        }
        let name = prompt.input.read(cx).value().to_string();
        let target = prompt.target.clone();
        let old_target = target.clone();
        let parent = prompt.parent.clone();
        let Some(project) = self.project.clone() else {
            return;
        };
        let result = match (kind, target) {
            (FilePromptKind::Rename, Some(target)) => project.rename_entry(&target, &name),
            (FilePromptKind::Rename, None) => return,
            (FilePromptKind::NewFolder, _) => project.create_folder(&parent, &name),
            (FilePromptKind::TextureName, _) | (FilePromptKind::TextureRename, _) => return,
        };
        match result {
            Ok(relative) => {
                self.file_prompt = None;
                if kind == FilePromptKind::NewFolder && parent != self.browser.current {
                    self.navigate(parent.clone(), window, cx);
                }
                if kind == FilePromptKind::Rename
                    && let Some(old) = old_target.as_ref()
                    && let Some(editor) = &self.editor
                {
                    editor.update(cx, |editor, _| editor.retarget(old, &relative));
                }
                self.refresh(cx);
                if let Some(index) = self.browser.select_path(relative.clone()) {
                    self.list_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                    self.read_file_headers(cx);
                }
                self.feedback = Feedback::Text(tf(
                    if kind == FilePromptKind::Rename {
                        "status.renamed"
                    } else {
                        "status.folder_created"
                    },
                    &[("path", &relative.display().to_string())],
                ));
                window.focus(&self.list_focus, cx);
            }
            Err(error) => {
                if let Some(prompt) = &mut self.file_prompt {
                    prompt.error = Some(read_reason(&error));
                }
            }
        }
        cx.notify();
    }

    /// Asks for confirmation before moving the selected entry to the Recycle Bin.
    pub fn open_delete_prompt(&mut self, cx: &mut Context<Self>) {
        if self.browser.selected_count() != 1 {
            return;
        }
        let Some(entry) = self.browser.selection() else {
            return;
        };
        self.open_delete_at(entry.relative.clone(), entry.kind, cx);
    }

    /// Opens the delete confirmation for one explicit entry, used by tree rows.
    pub fn open_delete_at(&mut self, relative: PathBuf, kind: EntryKind, cx: &mut Context<Self>) {
        if !matches!(kind, EntryKind::File | EntryKind::Directory) {
            return;
        }
        if self.is_project_manifest(&relative) {
            self.feedback = Feedback::error(t("fileops.manifest_locked"));
            cx.notify();
            return;
        }
        if self.dirty_editor_covers(cx, &relative) {
            self.feedback = Feedback::Status("status.save_first");
            cx.notify();
            return;
        }
        let name = relative
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| relative.display().to_string());
        self.delete_prompt = Some(DeleteEntryPrompt {
            target: DeleteTarget::Project(relative),
            name,
            is_dir: kind == EntryKind::Directory,
        });
        self.delete_focus_pending = true;
        cx.notify();
    }

    /// Confirms deletion of the selected archive entry.
    pub fn open_archive_delete_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = &self.rpf else {
            return;
        };
        let Some(archive) = &surface.archive else {
            return;
        };
        if !rpf::is_writable(&archive.header) {
            self.feedback = Feedback::error(t("rpf.edit_unsupported"));
            cx.notify();
            return;
        }
        let Some(entry_index) = surface
            .selected
            .and_then(|index| surface.visible.get(index).copied())
        else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        self.delete_prompt = Some(DeleteEntryPrompt {
            target: DeleteTarget::Archive {
                archive: surface.path.clone(),
                entry: entry_index,
            },
            name: entry.name.clone(),
            is_dir: entry.is_dir(),
        });
        self.delete_focus_pending = true;
        cx.notify();
    }

    pub fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if self.delete_prompt.take().is_some() {
            cx.notify();
        }
    }

    pub fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = &self.delete_prompt
            && let DeleteTarget::Project(relative) = &prompt.target
            && self.dirty_editor_covers(cx, relative)
        {
            self.feedback = Feedback::Status("status.save_first");
            cx.notify();
            return;
        }
        let Some(prompt) = self.delete_prompt.take() else {
            return;
        };
        match prompt.target {
            DeleteTarget::Project(relative) => {
                let Some(project) = self.project.clone() else {
                    return;
                };
                let result = project
                    .entry_path(&relative)
                    .and_then(|path| recycle_entry(&path));
                match result {
                    Ok(()) => {
                        if let Some(editor) = &self.editor {
                            editor.update(cx, |editor, cx| {
                                editor.close_relative(&relative, window, cx)
                            });
                        }
                        self.feedback = Feedback::Text(tf(
                            "status.deleted",
                            &[("path", &relative.display().to_string())],
                        ));
                        self.refresh(cx);
                    }
                    Err(error) => {
                        self.feedback = Feedback::error(tf(
                            "error.delete_failed",
                            &[("reason", &read_reason(&error))],
                        ));
                    }
                }
                cx.notify();
            }
            DeleteTarget::Archive { archive, entry } => {
                self.delete_archive_entry(archive, entry, prompt.name, cx);
            }
            DeleteTarget::Texture {
                path,
                id,
                index,
                name,
            } => self.delete_texture_file(path, id, index, name, cx),
        }
    }

    /// Reserves an archive for rewriting. A second write is refused until the
    /// first one finishes, so two plans never race over the same backup.
    fn begin_archive_write(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let inserted = self
            .archive_writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(archive_lock_key(path));
        if !inserted {
            self.feedback = Feedback::error(t("rpf.write_busy"));
            cx.notify();
            return false;
        }
        true
    }

    fn end_archive_write(&mut self, path: &Path) {
        self.archive_writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&archive_lock_key(path));
    }

    /// Whether an archive at this project-relative path has a rewrite in flight.
    pub(crate) fn archive_is_writing(&self, path: &Path) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        let disk = project.root.join(path);
        self.archive_writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&archive_lock_key(&disk))
    }

    /// Whether a write completion still belongs to the open archive and project.
    fn archive_surface_is(&self, project_id: uuid::Uuid, surface: u64) -> bool {
        self.project
            .as_ref()
            .is_some_and(|project| project.id == project_id)
            && self.rpf.as_ref().is_some_and(|rpf| rpf.id == surface)
    }

    fn reopen_archive(
        &mut self,
        project: Project,
        path: PathBuf,
        reopen: ArchiveReopen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match reopen {
            ArchiveReopen::Root(target) => self.start_archive(project, path, target, window, cx),
            ArchiveReopen::Nested(reveal) => {
                self.start_archive(project, path, None, window, cx);
                self.archive_reveal = Some(reveal);
            }
        }
    }

    /// Rebuilds the archive without the chosen entry, or without a directory's
    /// whole subtree, and keeps the previous archive as a backup.
    fn delete_archive_entry(
        &mut self,
        archive: PathBuf,
        entry: usize,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let reopen = self
            .rpf
            .as_ref()
            .map(archive_reopen_for)
            .unwrap_or(ArchiveReopen::Root(None));
        let chain = match self.rpf.as_ref().map(archive_chain_snapshot) {
            Some(Ok(chain)) => chain,
            Some(Err(error)) => {
                self.feedback =
                    Feedback::error(tf("rpf.delete_failed", &[("reason", &reason_text(&error))]));
                cx.notify();
                return;
            }
            None => None,
        };
        let disk_path = project.root.join(&archive);
        let Some(surface_id) = self.rpf.as_ref().map(|surface| surface.id) else {
            return;
        };
        if !self.begin_archive_write(&disk_path, cx) {
            return;
        }
        let project_id = project.id;
        let done_path = disk_path.clone();
        let expected_name = name.clone();
        let scheduler = self.scheduler.clone();
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        let job_project = project.clone();
        let job = scheduler.submit(
            Priority::Critical,
            Some(format!("archive-write:{}", disk_path.display())),
            move |cancel| {
                if let Some(chain) = chain {
                    return rewrite_nested_edit(
                        &job_project,
                        &disk_path,
                        last_game.as_deref(),
                        allow_keys,
                        &chain,
                        &cancel,
                        |source, destination, archive| {
                            let current = archive
                                .entries
                                .get(entry)
                                .ok_or_else(|| "the entry index is out of range".to_owned())?;
                            if current.name != expected_name {
                                return Err("the archive changed while deleting".into());
                            }
                            if archive.header.version == rpf::RPF7_MAGIC {
                                rpf::delete_rpf7_entry(source, destination, archive, entry)?;
                            } else {
                                rpf::delete_legacy_entry(source, destination, archive, entry)?;
                            }
                            let verified = rpf::parse_any_file(destination)?;
                            rpf::validate_data_ranges(destination, &verified)?;
                            if verified.entries.len() >= archive.entries.len() {
                                return Err("the rewritten archive did not verify".into());
                            }
                            Ok(((), true))
                        },
                    )
                    .map(|_| ());
                }
                if cancel.is_cancelled() {
                    return Err("cancelled".into());
                }
                let source = prepare_write_source(
                    &job_project,
                    &disk_path,
                    last_game.as_deref(),
                    allow_keys,
                    &cancel,
                )?;
                let parsed = &source.archive;
                let current = parsed
                    .entries
                    .get(entry)
                    .ok_or_else(|| "the entry index is out of range".to_owned())?;
                if current.name != expected_name {
                    return Err("the archive changed while deleting".into());
                }
                let parent = disk_path.parent().unwrap_or_else(|| Path::new("."));
                let temp = tempfile::Builder::new()
                    .prefix(".vice-rpf-")
                    .suffix(&archive_temp_suffix(&disk_path))
                    .tempfile_in(parent)
                    .map_err(|error| error.to_string())?;
                if parsed.header.version == rpf::IMG3_MAGIC {
                    rpf::edit_img3(
                        &source.source,
                        temp.path(),
                        parsed,
                        rpf::Img3Edit::Delete { index: entry },
                    )?;
                } else if parsed.header.version == rpf::RPF7_MAGIC {
                    rpf::delete_rpf7_entry(&source.source, temp.path(), parsed, entry)?;
                } else {
                    rpf::delete_legacy_entry(&source.source, temp.path(), parsed, entry)?;
                }
                if let Some(key) = &source.key {
                    encrypt_written_archive(temp.path(), key, source.encryption)?;
                }
                let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
                if verified.entries.len() >= parsed.entries.len() {
                    return Err("the rewritten archive did not verify".into());
                }
                commit_archive(temp, &disk_path, &verified)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| {
                shell.end_archive_write(&done_path);
                match result {
                    Ok(()) => {
                        shell.feedback = Feedback::Text(tf("rpf.delete_done", &[("name", &name)]));
                        if shell.archive_surface_is(project_id, surface_id) {
                            shell.reopen_archive(project, archive, reopen, window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(reason) => {
                        shell.feedback = Feedback::error(tf(
                            "rpf.delete_failed",
                            &[("reason", &reason_text(&reason))],
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Copies every selected relative path, one per line.
    pub fn copy_selected_paths(&mut self, cx: &mut Context<Self>) {
        let paths = self.browser.selected_paths();
        if paths.is_empty() {
            return;
        }
        let text = paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.feedback = Feedback::Text(tf(
            "status.paths_copied",
            &[("count", &paths.len().to_string())],
        ));
        cx.notify();
    }

    /// Exports the selected files into a chosen folder, preserving their paths
    /// below the project root. Existing files are skipped, never overwritten.
    pub fn export_selected(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let files = self
            .browser
            .selected_paths()
            .iter()
            .filter(|path| {
                self.browser
                    .rows()
                    .iter()
                    .any(|entry| &entry.relative == *path && entry.kind == EntryKind::File)
            })
            .cloned()
            .collect::<Vec<_>>();
        if files.is_empty() {
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("dialog.export_folder").into()),
        });
        cx.spawn(async move |this, cx| {
            let base = match dialog.await {
                Ok(Ok(Some(mut paths))) => match paths.pop() {
                    Some(path) => path,
                    None => return,
                },
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let mut written = 0usize;
                    let mut skipped = 0usize;
                    let mut failed = 0usize;
                    let mut reason = None;
                    for relative in files {
                        match project.export_asset(&relative, &base.join(&relative)) {
                            Ok(_) => written += 1,
                            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                                skipped += 1
                            }
                            Err(error) => {
                                failed += 1;
                                reason.get_or_insert(error);
                            }
                        }
                    }
                    (written, skipped, failed, reason)
                })
                .await;
            let (written, skipped, failed, reason) = outcome;
            let _ = this.update(cx, |shell, cx| {
                shell.feedback = if let Some(error) = reason {
                    Feedback::error(tf(
                        "status.export_failed",
                        &[
                            ("written", &written.to_string()),
                            ("skipped", &skipped.to_string()),
                            ("failed", &failed.to_string()),
                            ("reason", &read_reason(&error)),
                        ],
                    ))
                } else {
                    Feedback::Text(tf(
                        "status.exported",
                        &[
                            ("written", &written.to_string()),
                            ("skipped", &skipped.to_string()),
                        ],
                    ))
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the selected file's first bytes and shows its RAGE resource or DDS
    /// texture header in Properties. A non-file selection clears the headers.
    pub fn read_file_headers(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            if self.headers.is_some() {
                self.headers = None;
                cx.notify();
            }
            return;
        };
        let path = entry.relative.clone();
        // A failed read retries when the file is selected again.
        let already_read = self
            .headers
            .as_ref()
            .is_some_and(|state| state.path == path && !matches!(&state.result, Some(Err(_))));
        if already_read {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.headers = Some(HeaderState {
            path: path.clone(),
            result: None,
        });
        cx.notify();
        let read_path = path.clone();
        let is_wdr = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wdr"));
        let is_wdd = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wdd"));
        let is_img = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("img"));
        let read = self
            .scheduler
            .submit(Priority::High, Some("headers".into()), move |_cancel| {
                if !is_wdr && !is_wdd {
                    let range =
                        project.read_asset_range(&read_path, 0, texture::DDS_HEADER_BYTES)?;
                    let probe = project.read_asset_range(&read_path, 0, 0)?;
                    let rdr: Option<Result<RdrBody, String>> = if matches!(
                        parse_resource_header(&range.bytes, range.len),
                        Some(ResourceHeader::Rdr5(_))
                    ) {
                        if probe.len > rdr::MAX_RDR_FILE_BYTES {
                            Some(Err("the resource is too large".to_owned()))
                        } else {
                            Some(rdr::parse_file(&project.root.join(&read_path)))
                        }
                    } else {
                        None
                    };
                    return Ok((range, None, None, rdr));
                }
                let probe = project.read_asset_range(&read_path, 0, 0)?;
                if probe.len > wdr::MAX_WDR_BYTES {
                    let range =
                        project.read_asset_range(&read_path, 0, texture::DDS_HEADER_BYTES)?;
                    let model: Option<Result<WdrMetadata, String>> =
                        is_wdr.then(|| Err("the drawable is too large".to_owned()));
                    let dictionary: Option<Result<WddMetadata, String>> =
                        is_wdd.then(|| Err("the drawable is too large".to_owned()));
                    return Ok((range, model, dictionary, None));
                }
                let range = project.read_asset_range(&read_path, 0, probe.len as usize)?;
                let model =
                    is_wdr.then(|| wdr::parse(&range.bytes).map_err(|error| error.to_string()));
                let dictionary = is_wdd.then(|| {
                    wdr::parse_dictionary(&range.bytes).map_err(|error| error.to_string())
                });
                Ok((range, model, dictionary, None))
            });
        let cancelled_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        if shell
                            .headers
                            .as_ref()
                            .is_some_and(|state| state.path == cancelled_path)
                        {
                            shell.headers = None;
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let still_selected = shell
                    .browser
                    .selection()
                    .is_some_and(|entry| entry.relative == path);
                let still_current = shell
                    .headers
                    .as_ref()
                    .is_some_and(|state| state.path == path);
                if !still_selected || !still_current {
                    return;
                }
                let result = match result {
                    Ok((range, model, dictionary, rdr)) => Ok(FileHeaders {
                        resource: parse_resource_header(&range.bytes, range.len),
                        dds: texture::parse_dds_header(&range.bytes),
                        rpf: rpf::parse_header(&range.bytes)
                            .or_else(|| is_img.then(|| rpf::img3_header(&range.bytes)).flatten()),
                        wtd: wtd::parse_header(&range.bytes),
                        model,
                        dictionary,
                        rdr,
                    }),
                    Err(error) => Err(read_reason(&error)),
                };
                shell.headers = Some(HeaderState {
                    path,
                    result: Some(result),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the explicit texture preview for the selected DDS file.
    pub fn open_texture_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        let Some(info) = self
            .headers
            .as_ref()
            .and_then(|state| state.result.as_ref())
            .and_then(|result| result.as_ref().ok())
            .and_then(|headers| headers.dds.as_ref())
            .and_then(|dds| match dds {
                DdsHeader::Info(info) => Some(info.clone()),
                _ => None,
            })
        else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_texture_preview(project, path, info, window, cx);
    }

    fn start_texture_preview(
        &mut self,
        project: Project,
        path: PathBuf,
        info: texture::DdsInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let load_path = path.clone();
        self.start_texture_preview_loader(
            path,
            info,
            move |_cancel| texture::decode_file(&project, &load_path),
            window,
            cx,
        );
    }

    fn start_texture_preview_loader(
        &mut self,
        path: PathBuf,
        info: texture::DdsInfo,
        loader: impl FnOnce(CancelToken) -> Result<texture::DecodedTexture, PreviewFailure>
        + Send
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_surface_jobs();
        self.texture_request += 1;
        let id = self.texture_request;
        let focus = cx.focus_handle().tab_stop(true);
        let too_large = self.browser.selection().is_some_and(|entry| {
            entry.relative == path
                && entry
                    .bytes
                    .is_some_and(|bytes| bytes > texture::MAX_TEXTURE_BYTES)
        });
        self.texture_preview = Some(TexturePreview {
            id,
            path: path.clone(),
            info,
            image: None,
            error: too_large.then(|| t("texture.too_large")),
            focus: focus.clone(),
        });
        window.focus(&focus, cx);
        cx.notify();
        if too_large {
            return;
        }
        let read = self.scheduler.submit(
            Priority::Normal,
            Some(format!("texture-decode:{id}")),
            loader,
        );
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(preview) = shell
                            .texture_preview
                            .as_mut()
                            .filter(|preview| preview.id == id)
                        {
                            preview.error = Some(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(preview) = shell
                    .texture_preview
                    .as_mut()
                    .filter(|preview| preview.id == id)
                else {
                    return;
                };
                match result {
                    Ok(decoded) => match texture::render_image(decoded) {
                        Some(image) => preview.image = Some(image),
                        None => preview.error = Some(t("texture.image_failed")),
                    },
                    Err(PreviewFailure::TooLarge) => preview.error = Some(t("texture.too_large")),
                    Err(PreviewFailure::Read(error)) => preview.error = Some(read_reason(&error)),
                    Err(PreviewFailure::Decode(reason)) => {
                        preview.error = Some(tf("texture.failed", &[("reason", &reason)]))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_texture_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_prefix("texture-decode:");
        self.texture_preview = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Opens the software-rendered model viewport for the selected `.wdr`.
    pub fn open_model_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            return;
        };
        if !entry
            .relative
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wdr"))
        {
            return;
        }
        let path = entry.relative.clone();
        self.preview_project_model(path, window, cx);
    }

    /// Opens the model viewport for a project-relative `.wdr`, regardless of
    /// what the browser currently selects.
    fn preview_project_model(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = path.display().to_string();
        let Some(project) = self.project.clone() else {
            return;
        };
        let too_large = project
            .read_asset_range(&path, 0, 0)
            .map(|range| range.len > wdr::MAX_WDR_BYTES)
            .unwrap_or(false);
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.texture_preview = None;
        self.compact_pane = CompactPane::Content;
        let load_path = path;
        self.start_model_preview(
            source,
            too_large.then(|| t("model.too_large")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let probe = project
                    .read_asset_range(&load_path, 0, 0)
                    .map_err(|error| read_reason(&error))?;
                if probe.len > wdr::MAX_WDR_BYTES {
                    return Err("the drawable is too large".to_owned());
                }
                let range = project
                    .read_asset_range(&load_path, 0, probe.len as usize)
                    .map_err(|error| read_reason(&error))?;
                wdr::parse_mesh(&range.bytes).map_err(|error| error.to_string())
            },
            window,
            cx,
        );
    }

    /// Opens the model viewport for a `.wdr` entry inside an archive without
    /// requiring the archive surface to be open first.
    fn preview_archive_model_inner(
        &mut self,
        archive_path: PathBuf,
        inner: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let source = format!("{} / {inner}", archive_path.display());
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.texture_preview = None;
        self.compact_pane = CompactPane::Content;
        self.start_model_preview(
            source,
            None,
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let mut cache = KeyCache::default();
                let archive = read_archive(
                    &project,
                    &archive_path,
                    last_game.as_deref(),
                    allow_keys,
                    &mut cache,
                    &cancel,
                )
                .map_err(rpf_error_text)?;
                let index = find_archive_entry_path(&archive, Path::new(&inner))
                    .ok_or_else(|| "archive path not found".to_owned())?;
                let entry = &archive.entries[index];
                if entry.is_dir() {
                    return Err("a folder cannot be previewed".to_owned());
                }
                let spec = entry
                    .extract_spec()
                    .ok_or_else(|| "the entry cannot be extracted".to_owned())?;
                if spec.encrypted {
                    return Err("encrypted archive entries cannot be previewed".to_owned());
                }
                if u64::from(spec.stored_size) > wdr::MAX_WDR_BYTES
                    || u64::from(spec.output_size) > wdr::MAX_WDR_BYTES
                {
                    return Err("the drawable is too large".to_owned());
                }
                let range = project
                    .read_asset_range(&archive_path, spec.offset, spec.stored_size as usize)
                    .map_err(|error| error.to_string())?;
                if range.bytes.len() < spec.stored_size as usize {
                    return Err("the entry data is incomplete".to_owned());
                }
                let bytes = rpf::prepare_extracted(&spec, &range.bytes, archive.header.version)?;
                wdr::parse_mesh(&bytes).map_err(|error| error.to_string())
            },
            window,
            cx,
        );
    }

    /// Opens the texture preview for a `.dds` entry inside an archive.
    fn preview_archive_texture_inner(
        &mut self,
        archive_path: PathBuf,
        inner: String,
        info: texture::DdsInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        let display = PathBuf::from(format!("{} / {inner}", archive_path.display()));
        self.start_texture_preview_loader(
            display,
            info,
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err(PreviewFailure::Decode("cancelled".to_owned()));
                }
                let mut cache = KeyCache::default();
                let archive = read_archive(
                    &project,
                    &archive_path,
                    last_game.as_deref(),
                    allow_keys,
                    &mut cache,
                    &cancel,
                )
                .map_err(|error| PreviewFailure::Decode(rpf_error_text(error)))?;
                let index = find_archive_entry_path(&archive, Path::new(&inner))
                    .ok_or_else(|| PreviewFailure::Decode("archive path not found".to_owned()))?;
                let entry = &archive.entries[index];
                if entry.is_dir() {
                    return Err(PreviewFailure::Decode(
                        "a folder cannot be previewed".to_owned(),
                    ));
                }
                let spec = entry.extract_spec().ok_or_else(|| {
                    PreviewFailure::Decode("the entry cannot be extracted".to_owned())
                })?;
                if spec.encrypted {
                    return Err(PreviewFailure::Decode(
                        "encrypted archive entries cannot be previewed".to_owned(),
                    ));
                }
                if u64::from(spec.stored_size) > texture::MAX_TEXTURE_BYTES
                    || u64::from(spec.output_size) > texture::MAX_TEXTURE_BYTES
                {
                    return Err(PreviewFailure::TooLarge);
                }
                let range = project
                    .read_asset_range(&archive_path, spec.offset, spec.stored_size as usize)
                    .map_err(PreviewFailure::Read)?;
                if range.bytes.len() < spec.stored_size as usize {
                    return Err(PreviewFailure::Decode(
                        "the entry data is incomplete".to_owned(),
                    ));
                }
                let bytes = rpf::prepare_extracted(&spec, &range.bytes, archive.header.version)
                    .map_err(PreviewFailure::Decode)?;
                texture::decode_dds(&bytes, 0).map_err(PreviewFailure::Decode)
            },
            window,
            cx,
        );
    }

    /// Opens the texture preview for a project-relative `.dds` file.
    fn preview_project_texture(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let header = match project.read_asset_range(&path, 0, 128) {
            Ok(range) => texture::parse_dds_header(&range.bytes),
            Err(error) => {
                self.feedback = Feedback::error(read_reason(&error));
                cx.notify();
                return;
            }
        };
        let Some(DdsHeader::Info(info)) = header else {
            self.feedback = Feedback::error(t("texture.reason_not_dds"));
            cx.notify();
            return;
        };
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_texture_preview(project, path, info, window, cx);
    }

    /// Opens the model viewport for a `.wdr` inside the archive surface. The
    /// archive stays loaded behind the viewport, so closing it returns there.
    pub fn preview_archive_model(
        &mut self,
        entry_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(surface) = self.rpf.as_ref() else {
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        if entry.is_dir() || !entry.name.to_ascii_lowercase().ends_with(".wdr") {
            return;
        }
        let source = format!("{} / {}", surface.path.display(), entry.name);
        let error = match entry.extract_spec() {
            None => Some(t("rpf.model_unsupported")),
            Some(spec) if spec.encrypted => Some(t("rpf.model_unsupported")),
            Some(spec)
                if u64::from(spec.stored_size) > wdr::MAX_WDR_BYTES
                    || u64::from(spec.output_size) > wdr::MAX_WDR_BYTES =>
            {
                Some(t("model.too_large"))
            }
            Some(_) => None,
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let source_path = surface.path.clone();
        let source_bytes = surface.source_bytes.clone();
        let version = archive.header.version;
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.ytd = None;
        self.wtd = None;
        self.texture_preview = None;
        self.compact_pane = CompactPane::Content;
        if let Some(error) = error {
            self.start_model_preview(source, Some(error), move |_| unreachable!(), window, cx);
            return;
        }
        let spec = entry.extract_spec().expect("the entry has an extract spec");
        self.start_model_preview(
            source,
            None,
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let spec =
                    resolve_extract_spec(&project, &source_path, source_bytes.as_ref(), spec)
                        .map_err(extract_reason)?;
                let raw = read_archive_range(
                    &project,
                    &source_path,
                    source_bytes.as_ref(),
                    spec.offset,
                    spec.stored_size as usize,
                )
                .map_err(|error| error.to_string())?;
                if raw.len() < spec.stored_size as usize {
                    return Err("the entry data is incomplete".to_owned());
                }
                let bytes = rpf::prepare_extracted(&spec, &raw, version)?;
                wdr::parse_mesh(&bytes).map_err(|error| error.to_string())
            },
            window,
            cx,
        );
    }

    fn start_model_preview(
        &mut self,
        source: String,
        error: Option<String>,
        loader: impl FnOnce(CancelToken) -> Result<wdr::WdrMesh, String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_surface_jobs();
        self.model_preview_request += 1;
        let id = self.model_preview_request;
        let focus = cx.focus_handle().tab_stop(true);
        let mut preview = ModelPreview::new(id, source, focus.clone());
        preview.error = error;
        let loading = preview.error.is_none();
        self.model_preview = Some(preview);
        window.focus(&focus, cx);
        cx.notify();
        if !loading {
            return;
        }
        let job = self.scheduler.submit(
            Priority::Normal,
            Some(format!("model-preview:{id}")),
            loader,
        );
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(preview) = shell
                    .model_preview
                    .as_mut()
                    .filter(|preview| preview.id == id)
                else {
                    return;
                };
                match result {
                    Ok(Ok(mesh)) => {
                        if !preview.install(mesh) && preview.mesh.is_none() {
                            preview.error = Some(t("model.empty"));
                        }
                    }
                    Ok(Err(reason)) => {
                        preview.error = Some(tf("model.failed", &[("reason", &reason)]));
                    }
                    Err(_) => preview.error = Some(t("error.cancelled")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_model_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_prefix("model-preview:");
        self.model_preview = None;
        if let Some(surface) = &self.rpf {
            window.focus(&surface.focus, cx);
        } else {
            window.focus(&self.list_focus, cx);
        }
        cx.notify();
    }

    pub fn reset_model_view(&mut self, cx: &mut Context<Self>) {
        if self
            .model_preview
            .as_mut()
            .is_some_and(ModelPreview::reset_view)
        {
            cx.notify();
        }
    }

    pub fn orbit_model(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        if self
            .model_preview
            .as_mut()
            .is_some_and(|preview| preview.orbit(dx, dy))
        {
            cx.notify();
        }
    }

    pub fn zoom_model(&mut self, steps: f32, cx: &mut Context<Self>) {
        if self
            .model_preview
            .as_mut()
            .is_some_and(|preview| preview.zoom_by(steps))
        {
            cx.notify();
        }
    }

    /// Converts the selected DDS into a YTD or WTD beside it, depending on the
    /// project's game.
    pub fn convert_dds_asset(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(extension) = texture_import_extension(project.game) else {
            self.feedback = Feedback::error(t("texture.convert_unsupported"));
            cx.notify();
            return;
        };
        let Some(source) = self.browser.selection().map(|entry| entry.relative.clone()) else {
            return;
        };
        if !source
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dds"))
        {
            self.feedback = Feedback::error(t("texture.convert_dds_only"));
            cx.notify();
            return;
        }
        let target = source.with_extension(extension);
        if project.root.join(&target).symlink_metadata().is_ok() {
            self.feedback = Feedback::error(t("texture.convert_exists"));
            cx.notify();
            return;
        }
        let job = self.scheduler.submit(
            Priority::Normal,
            Some("texture-convert".into()),
            move |cancel| {
                convert_one_dds(&project, &source, &target, extension, &cancel)?;
                Ok(target)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(error) if error.panicked => Err("the conversion failed".to_owned()),
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update(cx, |shell, cx| match result {
                Ok(target) => {
                    let name = target
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    shell.feedback = Feedback::Text(tf("texture.convert_done", &[("name", &name)]));
                    shell.refresh(cx);
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.convert_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Converts every selected DDS into its own dictionary beside it.
    pub fn convert_selected_dds(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(extension) = texture_import_extension(project.game) else {
            self.feedback = Feedback::error(t("texture.convert_unsupported"));
            cx.notify();
            return;
        };
        let sources: Vec<PathBuf> = self
            .browser
            .selected_paths()
            .iter()
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("dds"))
            })
            .cloned()
            .collect();
        if sources.is_empty() {
            self.feedback = Feedback::error(t("texture.convert_dds_only"));
            cx.notify();
            return;
        }
        let job = self.scheduler.submit(
            Priority::Normal,
            Some("texture-convert-batch".into()),
            move |cancel| {
                let mut converted = 0usize;
                let mut skipped = 0usize;
                let mut first_reason: Option<String> = None;
                for source in sources {
                    if cancel.is_cancelled() {
                        return Err("cancelled".into());
                    }
                    let target = source.with_extension(extension);
                    if project.root.join(&target).symlink_metadata().is_ok() {
                        skipped += 1;
                        first_reason
                            .get_or_insert_with(|| "a file with this name already exists".into());
                        continue;
                    }
                    let result = convert_one_dds(&project, &source, &target, extension, &cancel);
                    match result {
                        Ok(()) => converted += 1,
                        Err(reason) if reason == "cancelled" => return Err(reason),
                        Err(reason) => {
                            skipped += 1;
                            first_reason.get_or_insert(reason);
                        }
                    }
                }
                if converted == 0 {
                    return Err(first_reason.unwrap_or_else(|| "the conversion failed".into()));
                }
                Ok((converted, skipped, first_reason))
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(error) if error.panicked => Err("the conversion failed".to_owned()),
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update(cx, |shell, cx| match result {
                Ok((converted, skipped, reason)) => {
                    shell.feedback = Feedback::Text(if let Some(reason) = reason {
                        tf(
                            "texture.batch_convert_skipped",
                            &[
                                ("count", &converted.to_string()),
                                ("skipped", &skipped.to_string()),
                                ("reason", &reason_text(&reason)),
                            ],
                        )
                    } else {
                        tf(
                            if converted == 1 {
                                "texture.batch_convert_one"
                            } else {
                                "texture.batch_convert_many"
                            },
                            &[("count", &converted.to_string())],
                        )
                    });
                    shell.refresh(cx);
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.convert_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn retry_texture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, info)) = self
            .texture_preview
            .as_ref()
            .map(|preview| (preview.path.clone(), preview.info.clone()))
        else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        self.start_texture_preview(project, path, info, window, cx);
    }

    /// Asks for a destination and writes the prepared DDS without blocking the
    /// UI. Closing the dialog leaves everything unchanged.
    fn begin_export(
        &mut self,
        suggested_name: String,
        prepare: impl FnOnce() -> Result<Vec<u8>, ExportFailure> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let directory = self
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_default();
        let dialog = cx.prompt_for_new_path(&directory, Some(&suggested_name));
        cx.spawn(async move |this, cx| {
            let destination = match dialog.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let write_path = destination.clone();
            let written = cx
                .background_executor()
                .spawn(async move {
                    let bytes = prepare()?;
                    write_export_file(&write_path, &bytes).map_err(ExportFailure::Read)?;
                    Ok::<_, ExportFailure>(bytes.len())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.feedback = match written {
                    Ok(_) => Feedback::Text(tf(
                        "texture.exported",
                        &[("path", &destination.display().to_string())],
                    )),
                    Err(ExportFailure::TooLarge) => Feedback::error(t("texture.too_large")),
                    Err(ExportFailure::Read(error)) => Feedback::error(tf(
                        "texture.export_failed",
                        &[("reason", &read_reason(&error))],
                    )),
                    Err(ExportFailure::Message(reason)) => {
                        Feedback::error(tf("texture.export_failed", &[("reason", &reason)]))
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Exports the open DDS preview as the original file bytes.
    pub fn export_texture(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.texture_preview else {
            return;
        };
        let path = preview.path.clone();
        let Some(project) = self.project.clone() else {
            return;
        };
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("texture.dds");
        let suggested = dds_export_name(file_name, "texture");
        self.begin_export(suggested, move || read_dds_export(&project, &path), cx);
    }

    /// Exports the selected YTD texture as a DDS with its mip chain.
    pub fn export_ytd_texture(&mut self, cx: &mut Context<Self>) {
        let Some((dictionary, index)) = self
            .ytd
            .as_ref()
            .and_then(|surface| Some((surface.dictionary.clone()?, surface.selected?)))
        else {
            return;
        };
        let name = dictionary
            .textures
            .get(index)
            .map(|texture| texture.name.clone())
            .unwrap_or_default();
        self.begin_export(
            dds_export_name(&name, "texture"),
            move || dictionary.to_dds(index).map_err(ExportFailure::Message),
            cx,
        );
    }

    /// Exports the selected WTD texture as a DDS.
    pub fn export_wtd_texture(&mut self, cx: &mut Context<Self>) {
        let Some((dictionary, index)) = self
            .wtd
            .as_ref()
            .and_then(|surface| Some((surface.dictionary.clone()?, surface.selected?)))
        else {
            return;
        };
        let name = dictionary
            .textures
            .get(index)
            .map(|texture| texture.name.clone())
            .unwrap_or_default();
        self.begin_export(
            dds_export_name(&name, "texture"),
            move || dictionary.to_dds(index).map_err(ExportFailure::Message),
            cx,
        );
    }

    /// Opens the selected `.ytd` as a texture dictionary.
    pub fn open_ytd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ytd"))
        {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.rpf = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_ytd(project, path, window, cx);
    }

    fn start_ytd(
        &mut self,
        project: Project,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_surface_jobs();
        self.ytd_request += 1;
        let id = self.ytd_request;
        let focus = cx.focus_handle().tab_stop(true);
        let too_large = self.browser.selection().is_some_and(|entry| {
            entry.relative == path && entry.bytes.is_some_and(|bytes| bytes > ytd::MAX_YTD_BYTES)
        });
        self.ytd = Some(YtdSurface {
            id,
            path: path.clone(),
            dictionary: None,
            error: too_large.then(|| t("ytd.too_large")),
            selected: None,
            image: None,
            image_error: None,
            focus: focus.clone(),
            list_scroll: UniformListScrollHandle::new(),
        });
        window.focus(&focus, cx);
        cx.notify();
        if too_large {
            return;
        }
        let read = self.scheduler.submit(
            Priority::High,
            Some(format!("ytd-read:{id}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err(YtdLoadError::Read(std::io::Error::from(
                        std::io::ErrorKind::Interrupted,
                    )));
                }
                let range = project
                    .read_asset_range(&path, 0, ytd::MAX_YTD_BYTES as usize)
                    .map_err(YtdLoadError::Read)?;
                if range.len > ytd::MAX_YTD_BYTES {
                    return Err(YtdLoadError::TooLarge);
                }
                if cancel.is_cancelled() {
                    return Err(YtdLoadError::Read(std::io::Error::from(
                        std::io::ErrorKind::Interrupted,
                    )));
                }
                ytd::parse(&range.bytes)
                    .map(Arc::new)
                    .map_err(YtdLoadError::Parse)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(surface) = shell.ytd.as_mut().filter(|surface| surface.id == id)
                        {
                            surface.error = Some(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.ytd.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                match result {
                    Ok(dictionary) => {
                        let selected = (!dictionary.textures.is_empty()).then_some(0);
                        surface.dictionary = Some(dictionary.clone());
                        surface.selected = selected;
                        surface.error = None;
                        surface.image = None;
                        surface.image_error = None;
                        if let Some(index) = selected {
                            shell.start_ytd_decode(id, dictionary, index, cx);
                        }
                    }
                    Err(error) => surface.error = Some(ytd_error_text(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_ytd_decode(
        &mut self,
        id: u64,
        dictionary: Arc<YtdDictionary>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(surface) = self.ytd.as_mut().filter(|surface| surface.id == id) else {
            return;
        };
        if surface.selected != Some(index) {
            return;
        }
        surface.image = None;
        surface.image_error = None;
        cx.notify();
        let decode = self.scheduler.submit(
            Priority::Normal,
            Some(format!("ytd-decode:{id}")),
            move |_cancel| ytd::decode_texture(&dictionary, index),
        );
        cx.spawn(async move |this, cx| {
            let result = match decode.await {
                Ok(result) => result,
                Err(_) => {
                    let _ =
                        this.update(cx, |shell, cx| {
                            if let Some(surface) = shell.ytd.as_mut().filter(|surface| {
                                surface.id == id && surface.selected == Some(index)
                            }) {
                                surface.image_error = Some(t("error.cancelled"));
                                cx.notify();
                            }
                        });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell
                    .ytd
                    .as_mut()
                    .filter(|surface| surface.id == id && surface.selected == Some(index))
                else {
                    return;
                };
                match result {
                    Ok(decoded) => match crate::texture::render_image(decoded) {
                        Some(image) => surface.image = Some(image),
                        None => surface.image_error = Some(t("ytd.image_failed")),
                    },
                    Err(reason) => {
                        surface.image_error = Some(tf("ytd.decode_failed", &[("reason", &reason)]))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_ytd_texture(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(surface) = self.ytd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.clone() else {
            return;
        };
        let id = surface.id;
        if let Some(surface) = self.ytd.as_mut() {
            surface.selected = Some(index);
        }
        self.start_ytd_decode(id, dictionary, index, cx);
    }

    pub fn step_ytd(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let surface = self.ytd.as_ref()?;
        let count = surface.dictionary.as_ref()?.textures.len();
        if count == 0 {
            return None;
        }
        let current = surface.selected.unwrap_or(0);
        let next = if down {
            (current + 1).min(count - 1)
        } else {
            current.saturating_sub(1)
        };
        if surface.selected == Some(next) {
            return Some(next);
        }
        self.select_ytd_texture(next, cx);
        Some(next)
    }

    pub fn retry_ytd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.ytd.as_ref().map(|surface| surface.path.clone()) else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        self.start_ytd(project, path, window, cx);
    }

    pub fn replace_ytd_texture(&mut self, cx: &mut Context<Self>) {
        self.replace_dictionary_texture(DictionaryKind::Ytd, cx);
    }

    pub fn replace_wtd_texture(&mut self, cx: &mut Context<Self>) {
        self.replace_dictionary_texture(DictionaryKind::Wtd, cx);
    }

    pub fn add_ytd_textures(&mut self, cx: &mut Context<Self>) {
        self.add_dictionary_textures(DictionaryKind::Ytd, cx);
    }

    pub fn add_wtd_textures(&mut self, cx: &mut Context<Self>) {
        self.add_dictionary_textures(DictionaryKind::Wtd, cx);
    }

    pub fn rename_wtd_texture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(surface) = self.wtd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return;
        };
        let Some(index) = surface.selected else {
            return;
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return;
        };
        let path = surface.path.clone();
        let id = surface.id;
        let old_name = texture.name.clone();
        self.open_texture_rename_prompt(path, id, index, old_name, window, cx);
    }

    pub fn delete_wtd_texture(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = self.wtd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return;
        };
        let Some(index) = surface.selected else {
            return;
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return;
        };
        if dictionary.textures.len() <= 1 {
            self.feedback = Feedback::error(t("texture.last_texture"));
            cx.notify();
            return;
        }
        let target = DeleteTarget::Texture {
            path: surface.path.clone(),
            id: surface.id,
            index,
            name: texture.name.clone(),
        };
        self.delete_prompt = Some(DeleteEntryPrompt {
            target,
            name: texture.name.clone(),
            is_dir: false,
        });
        self.delete_focus_pending = true;
        cx.notify();
    }

    pub fn rename_ytd_texture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(surface) = self.ytd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return;
        };
        let Some(index) = surface.selected else {
            return;
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return;
        };
        let path = surface.path.clone();
        let id = surface.id;
        let old_name = texture.name.clone();
        self.open_texture_rename_prompt(path, id, index, old_name, window, cx);
    }

    pub fn delete_ytd_texture(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = self.ytd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return;
        };
        let Some(index) = surface.selected else {
            return;
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return;
        };
        if dictionary.textures.len() <= 1 {
            self.feedback = Feedback::error(t("texture.last_texture"));
            cx.notify();
            return;
        }
        let target = DeleteTarget::Texture {
            path: surface.path.clone(),
            id: surface.id,
            index,
            name: texture.name.clone(),
        };
        self.delete_prompt = Some(DeleteEntryPrompt {
            target,
            name: texture.name.clone(),
            is_dir: false,
        });
        self.delete_focus_pending = true;
        cx.notify();
    }

    fn open_texture_rename_prompt(
        &mut self,
        path: PathBuf,
        id: u64,
        index: usize,
        old_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("texture.name_placeholder")));
        input.update(cx, |state, cx| state.set_value(&old_name, window, cx));
        let events = cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => shell.submit_file_prompt(window, cx),
            InputEvent::Change => {
                if let Some(prompt) = &mut shell.file_prompt {
                    prompt.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        self.file_prompt = Some(FilePrompt {
            kind: FilePromptKind::TextureRename,
            target: Some(path.clone()),
            parent: PathBuf::new(),
            input: input.clone(),
            error: None,
            texture: None,
            texture_rename: Some(PendingTextureRename {
                path,
                id,
                index,
                old_name,
            }),
            _events: events,
        });
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |state, cx| state.select_all(window, cx));
        cx.notify();
    }

    fn submit_texture_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.file_prompt.as_ref() else {
            return;
        };
        let Some(pending) = prompt.texture_rename.clone() else {
            return;
        };
        let name = prompt.input.read(cx).value().trim().to_owned();
        if name.is_empty()
            || name.len() > 255
            || name
                .chars()
                .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
        {
            if let Some(prompt) = &mut self.file_prompt {
                prompt.error = Some(t("texture.name_invalid"));
            }
            cx.notify();
            return;
        }
        let duplicate = self
            .wtd
            .as_ref()
            .filter(|surface| surface.id == pending.id)
            .and_then(|surface| surface.dictionary.as_ref())
            .is_some_and(|dictionary| {
                dictionary
                    .textures
                    .iter()
                    .enumerate()
                    .any(|(index, texture)| {
                        index != pending.index && texture.name.eq_ignore_ascii_case(&name)
                    })
            })
            || self
                .ytd
                .as_ref()
                .filter(|surface| surface.id == pending.id)
                .and_then(|surface| surface.dictionary.as_ref())
                .is_some_and(|dictionary| {
                    dictionary
                        .textures
                        .iter()
                        .enumerate()
                        .any(|(index, texture)| {
                            index != pending.index && texture.name.eq_ignore_ascii_case(&name)
                        })
                });
        if duplicate {
            if let Some(prompt) = &mut self.file_prompt {
                prompt.error = Some(t("texture.name_exists"));
            }
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.file_prompt = None;
        if let Some(surface) = self.wtd.as_ref().filter(|surface| surface.id == pending.id) {
            window.focus(&surface.focus, cx);
        } else if let Some(surface) = self.ytd.as_ref().filter(|surface| surface.id == pending.id) {
            window.focus(&surface.focus, cx);
        } else {
            window.focus(&self.list_focus, cx);
        }
        let PendingTextureRename {
            path,
            id: prompt_id,
            index,
            old_name,
        } = pending;
        let scheduler = self.scheduler.clone();
        let job_path = path.clone();
        let job_project = project.clone();
        let job_name = name.clone();
        cx.spawn(async move |this, cx| {
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-rename".into()),
                move |_cancel| {
                    let probe = job_project
                        .read_asset_range(&job_path, 0, 0)
                        .map_err(|error| error.to_string())?;
                    if probe.len > ytd::MAX_YTD_BYTES.max(wtd::MAX_WTD_BYTES) {
                        return Err("the dictionary is too large".into());
                    }
                    let range = job_project
                        .read_asset_range(&job_path, 0, probe.len as usize)
                        .map_err(|error| error.to_string())?;
                    if range.bytes.len() as u64 != probe.len {
                        return Err("the dictionary changed while replacing".into());
                    }
                    let is_ytd = job_path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ytd"));
                    let (rebuilt, is_wtd) = if is_ytd {
                        let dictionary =
                            ytd::parse(&range.bytes).map_err(|error| error.to_string())?;
                        if dictionary
                            .textures
                            .get(index)
                            .map(|texture| texture.name.as_str())
                            != Some(old_name.as_str())
                        {
                            return Err("the dictionary changed while replacing".into());
                        }
                        let rebuilt = dictionary.rename_texture(index, &job_name)?;
                        ytd::parse(&rebuilt).map_err(|error| error.to_string())?;
                        (rebuilt, false)
                    } else {
                        let dictionary =
                            wtd::parse(&range.bytes).map_err(|error| error.to_string())?;
                        if dictionary
                            .textures
                            .get(index)
                            .map(|texture| texture.name.as_str())
                            != Some(old_name.as_str())
                        {
                            return Err("the dictionary changed while replacing".into());
                        }
                        let rebuilt = dictionary.rename_texture(index, &job_name)?;
                        wtd::parse(&rebuilt).map_err(|error| error.to_string())?;
                        (rebuilt, true)
                    };
                    write_dictionary_file(&job_project, &job_path, &rebuilt, is_wtd)?;
                    Ok(())
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(()) => {
                    shell.feedback = Feedback::Text(tf("texture.rename_done", &[("name", &name)]));
                    if shell
                        .wtd
                        .as_ref()
                        .is_some_and(|surface| surface.id == prompt_id)
                    {
                        shell.start_wtd(project, path, window, cx);
                    } else if shell
                        .ytd
                        .as_ref()
                        .is_some_and(|surface| surface.id == prompt_id)
                    {
                        shell.start_ytd(project, path, window, cx);
                    } else {
                        cx.notify();
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.rename_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn delete_texture_file(
        &mut self,
        path: PathBuf,
        id: u64,
        index: usize,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let scheduler = self.scheduler.clone();
        let job_path = path.clone();
        let job_project = project.clone();
        let job_name = name.clone();
        cx.spawn(async move |this, cx| {
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-delete".into()),
                move |_cancel| {
                    let probe = job_project
                        .read_asset_range(&job_path, 0, 0)
                        .map_err(|error| error.to_string())?;
                    if probe.len > ytd::MAX_YTD_BYTES.max(wtd::MAX_WTD_BYTES) {
                        return Err("the dictionary is too large".into());
                    }
                    let range = job_project
                        .read_asset_range(&job_path, 0, probe.len as usize)
                        .map_err(|error| error.to_string())?;
                    if range.bytes.len() as u64 != probe.len {
                        return Err("the dictionary changed while replacing".into());
                    }
                    let is_ytd = job_path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ytd"));
                    let (rebuilt, is_wtd) = if is_ytd {
                        let dictionary =
                            ytd::parse(&range.bytes).map_err(|error| error.to_string())?;
                        if dictionary
                            .textures
                            .get(index)
                            .map(|texture| texture.name.as_str())
                            != Some(job_name.as_str())
                        {
                            return Err("the dictionary changed while replacing".into());
                        }
                        let rebuilt = dictionary.delete_texture(index)?;
                        ytd::parse(&rebuilt).map_err(|error| error.to_string())?;
                        (rebuilt, false)
                    } else {
                        let dictionary =
                            wtd::parse(&range.bytes).map_err(|error| error.to_string())?;
                        if dictionary
                            .textures
                            .get(index)
                            .map(|texture| texture.name.as_str())
                            != Some(job_name.as_str())
                        {
                            return Err("the dictionary changed while replacing".into());
                        }
                        let rebuilt = dictionary.delete_texture(index)?;
                        wtd::parse(&rebuilt).map_err(|error| error.to_string())?;
                        (rebuilt, true)
                    };
                    write_dictionary_file(&job_project, &job_path, &rebuilt, is_wtd)?;
                    Ok(())
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(()) => {
                    shell.feedback = Feedback::Text(tf("texture.deleted", &[("name", &name)]));
                    if shell.wtd.as_ref().is_some_and(|surface| surface.id == id) {
                        shell.start_wtd(project, path, window, cx);
                    } else if shell.ytd.as_ref().is_some_and(|surface| surface.id == id) {
                        shell.start_ytd(project, path, window, cx);
                    } else {
                        cx.notify();
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.delete_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_dictionary_textures(&mut self, kind: DictionaryKind, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let prepared = match kind {
            DictionaryKind::Ytd => self.ytd.as_ref().and_then(|surface| {
                surface
                    .dictionary
                    .as_ref()
                    .map(|_| (surface.path.clone(), surface.id))
            }),
            DictionaryKind::Wtd => self.wtd.as_ref().and_then(|surface| {
                surface
                    .dictionary
                    .as_ref()
                    .map(|_| (surface.path.clone(), surface.id))
            }),
        };
        let Some((path, id)) = prepared else {
            return;
        };
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("texture.choose_textures").into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match dialog.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                Ok(Ok(_)) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            if chosen.len() == 1 {
                let dds = chosen.into_iter().next().expect("one chosen DDS");
                let _ = this.update_in(cx, |shell, window, cx| {
                    shell.open_texture_name_prompt(path, id, kind, dds, window, cx);
                });
                return;
            }
            let _ = this.update(cx, |shell, cx| {
                shell.start_dictionary_add(
                    DictionaryAdd {
                        project,
                        path,
                        id,
                        kind,
                        chosen,
                        explicit_name: None,
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Asks for the name of a single DDS before adding it to the dictionary.
    fn open_texture_name_prompt(
        &mut self,
        path: PathBuf,
        id: u64,
        kind: DictionaryKind,
        dds: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = dds
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "texture".into());
        let mut used: HashSet<String> = match kind {
            DictionaryKind::Ytd if self.ytd.as_ref().is_some_and(|surface| surface.id == id) => {
                self.ytd
                    .as_ref()
                    .and_then(|surface| surface.dictionary.as_ref())
                    .map(|dictionary| {
                        dictionary
                            .textures
                            .iter()
                            .map(|texture| texture.name.to_lowercase())
                            .collect()
                    })
                    .unwrap_or_default()
            }
            DictionaryKind::Wtd if self.wtd.as_ref().is_some_and(|surface| surface.id == id) => {
                self.wtd
                    .as_ref()
                    .and_then(|surface| surface.dictionary.as_ref())
                    .map(|dictionary| {
                        dictionary
                            .textures
                            .iter()
                            .map(|texture| texture.name.to_lowercase())
                            .collect()
                    })
                    .unwrap_or_default()
            }
            _ => HashSet::new(),
        };
        let initial = unique_texture_name(&stem, &mut used);
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("texture.name_placeholder")));
        input.update(cx, |state, cx| state.set_value(&initial, window, cx));
        let events = cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => shell.submit_file_prompt(window, cx),
            InputEvent::Change => {
                if let Some(prompt) = &mut shell.file_prompt {
                    prompt.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        self.file_prompt = Some(FilePrompt {
            kind: FilePromptKind::TextureName,
            target: Some(path.clone()),
            parent: PathBuf::new(),
            input: input.clone(),
            error: None,
            texture: Some(PendingTextureAdd {
                path,
                id,
                kind,
                dds,
            }),
            texture_rename: None,
            _events: events,
        });
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |state, cx| state.select_all(window, cx));
        cx.notify();
    }

    /// Validates the typed texture name and starts the add job.
    fn submit_texture_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.file_prompt.as_ref() else {
            return;
        };
        let Some(pending) = prompt.texture.clone() else {
            return;
        };
        let name = prompt.input.read(cx).value().trim().to_owned();
        if name.is_empty()
            || name.len() > 255
            || name
                .chars()
                .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
        {
            if let Some(prompt) = &mut self.file_prompt {
                prompt.error = Some(t("texture.name_invalid"));
            }
            cx.notify();
            return;
        }
        let duplicate = match pending.kind {
            DictionaryKind::Ytd => self
                .ytd
                .as_ref()
                .filter(|surface| surface.id == pending.id)
                .and_then(|surface| surface.dictionary.as_ref())
                .is_some_and(|dictionary| {
                    dictionary
                        .textures
                        .iter()
                        .any(|texture| texture.name.eq_ignore_ascii_case(&name))
                }),
            DictionaryKind::Wtd => self
                .wtd
                .as_ref()
                .filter(|surface| surface.id == pending.id)
                .and_then(|surface| surface.dictionary.as_ref())
                .is_some_and(|dictionary| {
                    dictionary
                        .textures
                        .iter()
                        .any(|texture| texture.name.eq_ignore_ascii_case(&name))
                }),
        };
        if duplicate {
            if let Some(prompt) = &mut self.file_prompt {
                prompt.error = Some(t("texture.name_exists"));
            }
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.file_prompt = None;
        window.focus(&self.list_focus, cx);
        self.start_dictionary_add(
            DictionaryAdd {
                project,
                path: pending.path,
                id: pending.id,
                kind: pending.kind,
                chosen: vec![pending.dds],
                explicit_name: Some(name),
            },
            cx,
        );
        cx.notify();
    }

    /// Reads the dictionary, adds the chosen DDS files, and writes it back.
    fn start_dictionary_add(&mut self, add: DictionaryAdd, cx: &mut Context<Self>) {
        let DictionaryAdd {
            project,
            path,
            id,
            kind,
            chosen,
            explicit_name,
        } = add;
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            let job_path = path.clone();
            let job_project = project.clone();
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-add".into()),
                move |cancel| {
                    let probe = job_project
                        .read_asset_range(&job_path, 0, 0)
                        .map_err(|error| error.to_string())?;
                    let limit = match kind {
                        DictionaryKind::Ytd => ytd::MAX_YTD_BYTES,
                        DictionaryKind::Wtd => wtd::MAX_WTD_BYTES,
                    };
                    if probe.len > limit {
                        return Err("the dictionary is too large".into());
                    }
                    let range = job_project
                        .read_asset_range(&job_path, 0, probe.len as usize)
                        .map_err(|error| error.to_string())?;
                    if range.bytes.len() as u64 != probe.len {
                        return Err("the dictionary changed while replacing".into());
                    }
                    let (rebuilt, added) = match kind {
                        DictionaryKind::Ytd => {
                            let dictionary =
                                ytd::parse(&range.bytes).map_err(|error| error.to_string())?;
                            let additions = match &explicit_name {
                                Some(name) => {
                                    vec![(name.clone(), read_dds_texture(&chosen[0], &cancel)?)]
                                }
                                None => {
                                    let mut used: HashSet<String> = dictionary
                                        .textures
                                        .iter()
                                        .map(|texture| texture.name.to_lowercase())
                                        .collect();
                                    collect_texture_additions(&chosen, &mut used, &cancel)?
                                }
                            };
                            let count = additions.len();
                            let rebuilt = dictionary.add_textures_from_dds(&additions)?;
                            ytd::parse(&rebuilt).map_err(|error| error.to_string())?;
                            (rebuilt, count)
                        }
                        DictionaryKind::Wtd => {
                            let dictionary =
                                wtd::parse(&range.bytes).map_err(|error| error.to_string())?;
                            let additions = match &explicit_name {
                                Some(name) => {
                                    vec![(name.clone(), read_dds_texture(&chosen[0], &cancel)?)]
                                }
                                None => {
                                    let mut used: HashSet<String> = dictionary
                                        .textures
                                        .iter()
                                        .map(|texture| texture.name.to_lowercase())
                                        .collect();
                                    collect_texture_additions(&chosen, &mut used, &cancel)?
                                }
                            };
                            let count = additions.len();
                            let rebuilt = dictionary.add_textures_from_dds(&additions)?;
                            wtd::parse(&rebuilt).map_err(|error| error.to_string())?;
                            (rebuilt, count)
                        }
                    };
                    write_dictionary_file(
                        &job_project,
                        &job_path,
                        &rebuilt,
                        matches!(kind, DictionaryKind::Wtd),
                    )?;
                    Ok(added)
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(count) => {
                    let key = if count == 1 {
                        "texture.add_done_one"
                    } else {
                        "texture.add_done_many"
                    };
                    shell.feedback = Feedback::Text(tf(key, &[("count", &count.to_string())]));
                    match kind {
                        DictionaryKind::Ytd => {
                            if shell.ytd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_ytd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                        DictionaryKind::Wtd => {
                            if shell.wtd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_wtd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.add_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn batch_replace_ytd_textures(&mut self, cx: &mut Context<Self>) {
        self.batch_replace_dictionary_textures(DictionaryKind::Ytd, cx);
    }

    pub fn batch_replace_wtd_textures(&mut self, cx: &mut Context<Self>) {
        self.batch_replace_dictionary_textures(DictionaryKind::Wtd, cx);
    }

    /// Replaces every dictionary texture whose name matches a chosen DDS file stem.
    fn batch_replace_dictionary_textures(&mut self, kind: DictionaryKind, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let prepared = match kind {
            DictionaryKind::Ytd => self.ytd.as_ref().and_then(|surface| {
                let dictionary = surface.dictionary.as_ref()?;
                (!dictionary.textures.is_empty()).then(|| (surface.path.clone(), surface.id))
            }),
            DictionaryKind::Wtd => self.wtd.as_ref().and_then(|surface| {
                let dictionary = surface.dictionary.as_ref()?;
                (!dictionary.textures.is_empty()).then(|| (surface.path.clone(), surface.id))
            }),
        };
        let Some((path, id)) = prepared else {
            return;
        };
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("texture.choose_batch_textures").into()),
        });
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            let chosen = match dialog.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                Ok(Ok(_)) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let job_path = path.clone();
            let job_project = project.clone();
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-batch-replace".into()),
                move |cancel| {
                    let probe = job_project
                        .read_asset_range(&job_path, 0, 0)
                        .map_err(|error| error.to_string())?;
                    let limit = match kind {
                        DictionaryKind::Ytd => ytd::MAX_YTD_BYTES,
                        DictionaryKind::Wtd => wtd::MAX_WTD_BYTES,
                    };
                    if probe.len > limit {
                        return Err("the dictionary is too large".into());
                    }
                    let range = job_project
                        .read_asset_range(&job_path, 0, probe.len as usize)
                        .map_err(|error| error.to_string())?;
                    if range.bytes.len() as u64 != probe.len {
                        return Err("the dictionary changed while replacing".into());
                    }
                    let mut current = range.bytes.clone();
                    let mut replaced = 0usize;
                    let mut skipped = 0usize;
                    for dds_path in &chosen {
                        if cancel.is_cancelled() {
                            return Err("cancelled".into());
                        }
                        let stem = dds_path
                            .file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "texture".into());
                        let next = match kind {
                            DictionaryKind::Ytd => {
                                let dictionary =
                                    ytd::parse(&current).map_err(|error| error.to_string())?;
                                let Some(index) = dictionary
                                    .textures
                                    .iter()
                                    .position(|texture| texture.name.eq_ignore_ascii_case(&stem))
                                else {
                                    skipped += 1;
                                    continue;
                                };
                                let dds = read_dds_texture(dds_path, &cancel)?;
                                let next = dictionary.replace_with_dds(index, &dds)?;
                                ytd::parse(&next).map_err(|error| error.to_string())?;
                                next
                            }
                            DictionaryKind::Wtd => {
                                let dictionary =
                                    wtd::parse(&current).map_err(|error| error.to_string())?;
                                let Some(index) = dictionary
                                    .textures
                                    .iter()
                                    .position(|texture| texture.name.eq_ignore_ascii_case(&stem))
                                else {
                                    skipped += 1;
                                    continue;
                                };
                                let dds = read_dds_texture(dds_path, &cancel)?;
                                let next = dictionary.replace_with_dds(index, &dds)?;
                                wtd::parse(&next).map_err(|error| error.to_string())?;
                                next
                            }
                        };
                        current = next;
                        replaced += 1;
                    }
                    if replaced == 0 {
                        return Err("no matching textures".into());
                    }
                    write_dictionary_file(
                        &job_project,
                        &job_path,
                        &current,
                        matches!(kind, DictionaryKind::Wtd),
                    )?;
                    Ok((replaced, skipped))
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok((replaced, skipped)) => {
                    shell.feedback = Feedback::Text(if skipped > 0 {
                        tf(
                            "texture.batch_replaced_skipped",
                            &[
                                ("count", &replaced.to_string()),
                                ("skipped", &skipped.to_string()),
                            ],
                        )
                    } else {
                        tf(
                            if replaced == 1 {
                                "texture.batch_replaced_one"
                            } else {
                                "texture.batch_replaced_many"
                            },
                            &[("count", &replaced.to_string())],
                        )
                    });
                    match kind {
                        DictionaryKind::Ytd => {
                            if shell.ytd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_ytd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                        DictionaryKind::Wtd => {
                            if shell.wtd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_wtd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.batch_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn replace_dictionary_texture(&mut self, kind: DictionaryKind, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let prepared = match kind {
            DictionaryKind::Ytd => self.ytd.as_ref().and_then(|surface| {
                let dictionary = surface.dictionary.as_ref()?;
                let index = surface.selected?;
                Some((
                    surface.path.clone(),
                    surface.id,
                    index,
                    dictionary.textures.get(index)?.name.clone(),
                ))
            }),
            DictionaryKind::Wtd => self.wtd.as_ref().and_then(|surface| {
                let dictionary = surface.dictionary.as_ref()?;
                let index = surface.selected?;
                Some((
                    surface.path.clone(),
                    surface.id,
                    index,
                    dictionary.textures.get(index)?.name.clone(),
                ))
            }),
        };
        let Some((path, id, index, name)) = prepared else {
            self.feedback = Feedback::error(t("texture.replace_missing"));
            cx.notify();
            return;
        };
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("texture.choose_dds").into()),
        });
        let scheduler = self.scheduler.clone();
        cx.spawn(async move |this, cx| {
            let chosen = match dialog.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    None
                }
                Err(_) => None,
            };
            let Some(dds_path) = chosen else {
                return;
            };
            let job_path = path.clone();
            let job_name = name.clone();
            let job_project = project.clone();
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-replace".into()),
                move |cancel| {
                    if cancel.is_cancelled() {
                        return Err("cancelled".into());
                    }
                    let metadata =
                        std::fs::metadata(&dds_path).map_err(|error| error.to_string())?;
                    if metadata.len() > texture::MAX_TEXTURE_BYTES {
                        return Err("the DDS is too large".into());
                    }
                    let dds_bytes = std::fs::read(&dds_path).map_err(|error| error.to_string())?;
                    let dds = texture::parse_dds_texture(&dds_bytes)?;
                    let probe = job_project
                        .read_asset_range(&job_path, 0, 0)
                        .map_err(|error| error.to_string())?;
                    let limit = match kind {
                        DictionaryKind::Ytd => ytd::MAX_YTD_BYTES,
                        DictionaryKind::Wtd => wtd::MAX_WTD_BYTES,
                    };
                    if probe.len > limit {
                        return Err("the dictionary is too large".into());
                    }
                    let range = job_project
                        .read_asset_range(&job_path, 0, probe.len as usize)
                        .map_err(|error| error.to_string())?;
                    if range.bytes.len() as u64 != probe.len {
                        return Err("the dictionary changed while replacing".into());
                    }
                    let rebuilt = match kind {
                        DictionaryKind::Ytd => {
                            let dictionary =
                                ytd::parse(&range.bytes).map_err(|error| error.to_string())?;
                            if dictionary
                                .textures
                                .get(index)
                                .map(|texture| texture.name.as_str())
                                != Some(job_name.as_str())
                            {
                                return Err("the dictionary changed while replacing".into());
                            }
                            let rebuilt = dictionary.replace_with_dds(index, &dds)?;
                            ytd::parse(&rebuilt).map_err(|error| error.to_string())?;
                            rebuilt
                        }
                        DictionaryKind::Wtd => {
                            let dictionary =
                                wtd::parse(&range.bytes).map_err(|error| error.to_string())?;
                            if dictionary
                                .textures
                                .get(index)
                                .map(|texture| texture.name.as_str())
                                != Some(job_name.as_str())
                            {
                                return Err("the dictionary changed while replacing".into());
                            }
                            let rebuilt = dictionary.replace_with_dds(index, &dds)?;
                            wtd::parse(&rebuilt).map_err(|error| error.to_string())?;
                            rebuilt
                        }
                    };
                    write_dictionary_file(
                        &job_project,
                        &job_path,
                        &rebuilt,
                        matches!(kind, DictionaryKind::Wtd),
                    )?;
                    Ok(())
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(()) => {
                    shell.feedback = Feedback::Text(tf("texture.replace_done", &[("name", &name)]));
                    match kind {
                        DictionaryKind::Ytd => {
                            if shell.ytd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_ytd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                        DictionaryKind::Wtd => {
                            if shell.wtd.as_ref().is_some_and(|surface| surface.id == id) {
                                shell.start_wtd(project, path, window, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.replace_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn retry_ytd_texture(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.ytd.as_ref().and_then(|surface| surface.selected) else {
            return;
        };
        self.select_ytd_texture(index, cx);
    }

    pub fn close_ytd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_prefix("ytd-");
        self.scheduler.cancel_prefix("dictionary-");
        self.ytd = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Opens the selected `.rpf` as a read-only archive.
    pub fn open_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        let Some(project) = self.project.clone() else {
            return;
        };
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.wtd = None;
        self.compact_pane = CompactPane::Content;
        self.start_archive(project, path, None, window, cx);
    }

    fn start_archive(
        &mut self,
        project: Project,
        path: PathBuf,
        target: Option<(PathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_surface_jobs();
        self.archive_reveal = None;
        self.archive_filter = None;
        self.archive_import = None;
        self.archive_drop_active = false;
        self.archive_texture_large = false;
        self.rpf_request += 1;
        let id = self.rpf_request;
        let focus = cx.focus_handle().tab_stop(true);
        self.rpf = Some(RpfSurface {
            id,
            path: path.clone(),
            archive: None,
            error: None,
            current: 0,
            query: String::new(),
            visible: Vec::new(),
            selected: None,
            selection: Vec::new(),
            anchor: None,
            focus: focus.clone(),
            scroll: UniformListScrollHandle::new(),
            preview: None,
            model: None,
            texture_candidates: HashMap::new(),
            source_bytes: None,
            levels: Vec::new(),
            nested_labels: Vec::new(),
            nested_paths: Vec::new(),
        });
        window.focus(&focus, cx);
        cx.notify();
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        let read =
            self.scheduler
                .submit(Priority::High, Some("archive-read".into()), move |cancel| {
                    let mut cache = KeyCache::default();
                    read_archive(
                        &project,
                        &path,
                        last_game.as_deref(),
                        allow_keys,
                        &mut cache,
                        &cancel,
                    )
                });
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id)
                        {
                            surface.error = Some(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                match result {
                    Ok(archive) => {
                        let (current, visible, selected) = match &target {
                            Some((inner, is_dir)) => {
                                resolve_archive_location(&archive, inner, *is_dir)
                            }
                            None => (0, rpf::sorted_children(&archive, 0), None),
                        };
                        let lead = selected.and_then(|index| visible.get(index).copied());
                        surface.current = current;
                        surface.visible = visible;
                        surface.selected = selected;
                        surface.selection = lead.into_iter().collect();
                        surface.anchor = lead;
                        surface.error = None;
                        surface.archive = Some(archive);
                        if !surface.query.is_empty() {
                            let archive = surface.archive.as_ref().expect("just set");
                            surface.visible =
                                rpf::filtered_children(archive, surface.current, &surface.query);
                            surface.selected = None;
                            surface.selection.clear();
                            surface.anchor = None;
                        }
                    }
                    Err(error) => surface.error = Some(rpf_error_text(error)),
                }
                if shell.archive_reveal.is_some() {
                    shell.continue_archive_reveal(cx);
                }
                shell.probe_archive_texture(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn archive_enter(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut nested = false;
        {
            let Some(surface) = self.rpf.as_mut() else {
                return;
            };
            surface.preview = None;
            let Some(entry_index) = surface.visible.get(index).copied() else {
                return;
            };
            let Some(archive) = surface.archive.as_ref() else {
                return;
            };
            let entry = &archive.entries[entry_index];
            let is_dir = entry.is_dir();
            let is_nested = entry.name.to_ascii_lowercase().ends_with(".rpf");
            if is_dir {
                let query = surface.query.clone();
                let children = rpf::filtered_children(archive, entry_index, &query);
                surface.current = entry_index;
                surface.visible = children;
                surface.selected = None;
                surface.selection.clear();
                surface.anchor = None;
                surface.scroll = UniformListScrollHandle::new();
            } else {
                surface.select(index);
                nested = is_nested;
            }
        }
        cx.notify();
        if nested {
            self.open_nested_archive(index, cx);
        } else {
            self.probe_archive_texture(cx);
        }
    }

    /// Opens the selected entry when it is a nested `.rpf`.
    pub fn open_selected_nested_archive(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.rpf.as_ref().and_then(|surface| surface.selected) else {
            return;
        };
        self.open_nested_archive(index, cx);
    }

    fn open_nested_archive(&mut self, index: usize, cx: &mut Context<Self>) {
        self.archive_reveal = None;
        let Some(surface) = self.rpf.as_ref() else {
            return;
        };
        let Some(entry_index) = surface.visible.get(index).copied() else {
            return;
        };
        self.open_nested_archive_entry(entry_index, cx);
    }

    /// Opens one `.rpf` entry by its archive entry index.
    fn open_nested_archive_entry(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        let Some(surface) = self.rpf.as_ref() else {
            self.archive_reveal = None;
            return;
        };
        if surface.levels.len() >= MAX_NESTED_LEVELS {
            self.archive_reveal = None;
            self.feedback = Feedback::error(t("rpf.nested_depth"));
            cx.notify();
            return;
        }
        let Some(archive) = surface.archive.as_ref() else {
            self.archive_reveal = None;
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            self.archive_reveal = None;
            return;
        };
        let Some(spec) = entry.extract_spec() else {
            self.archive_reveal = None;
            return;
        };
        if spec.encrypted
            || spec.resource
            || u64::from(spec.stored_size) > MAX_NESTED_BYTES
            || u64::from(spec.output_size) > MAX_NESTED_BYTES
        {
            self.archive_reveal = None;
            self.feedback = Feedback::error(t("rpf.nested_unsupported"));
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            self.archive_reveal = None;
            return;
        };
        let Some(nested_path) = archive_entry_path(archive, entry_index) else {
            self.archive_reveal = None;
            self.feedback = Feedback::error(t("rpf.nested_unsupported"));
            cx.notify();
            return;
        };
        let source = surface.path.clone();
        let source_bytes = surface.source_bytes.clone();
        let version = archive.header.version;
        let id = surface.id;
        let name = entry.name.clone();
        self.scheduler.cancel_prefix(&format!("rpf-preview:{id}:"));
        self.scheduler.cancel_key(&format!("rpf-sniff:{id}"));
        self.feedback = Feedback::Idle;
        cx.notify();
        let job = self.scheduler.submit(
            Priority::High,
            Some(format!("nested-read:{id}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let raw = read_archive_range(
                    &project,
                    &source,
                    source_bytes.as_ref(),
                    spec.offset,
                    spec.stored_size as usize,
                )
                .map_err(|error| error.to_string())?;
                if raw.len() < spec.stored_size as usize {
                    return Err("the nested archive is incomplete".into());
                }
                let bytes = rpf::prepare_extracted(&spec, &raw, version)?;
                if bytes.len() as u64 > MAX_NESTED_BYTES {
                    return Err("the nested archive is too large".into());
                }
                let archive = parse_archive_bytes(&bytes)?;
                Ok((Arc::new(bytes), archive))
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                match result {
                    Ok((bytes, archive)) => {
                        let Some(previous) = surface.archive.take() else {
                            return;
                        };
                        let current = rpf::ArchiveLevel {
                            archive: previous,
                            source_bytes: surface.source_bytes.take(),
                            current: surface.current,
                            visible: std::mem::take(&mut surface.visible),
                            selected: surface.selected.take(),
                            selection: std::mem::take(&mut surface.selection),
                            anchor: surface.anchor.take(),
                            query: std::mem::take(&mut surface.query),
                            scroll: std::mem::replace(
                                &mut surface.scroll,
                                UniformListScrollHandle::new(),
                            ),
                        };
                        surface.levels.push(current);
                        surface.nested_labels.push(name);
                        surface.nested_paths.push(nested_path);
                        surface.current = 0;
                        surface.visible = rpf::sorted_children(&archive, 0);
                        surface.selected = None;
                        surface.selection.clear();
                        surface.anchor = None;
                        surface.query.clear();
                        surface.scroll = UniformListScrollHandle::new();
                        surface.preview = None;
                        surface.texture_candidates.clear();
                        surface.archive = Some(archive);
                        surface.source_bytes = Some(bytes);
                        shell.continue_archive_reveal(cx);
                    }
                    Err(reason) => {
                        shell.archive_reveal = None;
                        shell.feedback = Feedback::error(tf(
                            "rpf.nested_failed",
                            &[("reason", &reason_text(&reason))],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the next nested level or selects the final target of a pending
    /// search or conflict reveal.
    fn continue_archive_reveal(&mut self, cx: &mut Context<Self>) {
        let Some(reveal) = self.archive_reveal.clone() else {
            return;
        };
        if let Some(level) = reveal.levels.first().cloned() {
            let Some(archive) = self
                .rpf
                .as_ref()
                .and_then(|surface| surface.archive.as_ref())
            else {
                self.archive_reveal = None;
                return;
            };
            let Some(entry_index) = find_archive_entry(archive, &level) else {
                self.archive_reveal = None;
                self.feedback = Feedback::Status("status.search_hit_missing");
                cx.notify();
                return;
            };
            if let Some(reveal) = self.archive_reveal.as_mut() {
                reveal.levels.remove(0);
            }
            self.open_nested_archive_entry(entry_index, cx);
            return;
        }
        let Some(surface) = self.rpf.as_mut() else {
            self.archive_reveal = None;
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            self.archive_reveal = None;
            return;
        };
        let (current, visible, selected) =
            resolve_archive_location(archive, &reveal.inner, reveal.is_dir);
        let lead = selected.and_then(|index| visible.get(index).copied());
        surface.current = current;
        surface.visible = visible;
        surface.selected = selected;
        surface.selection = lead.into_iter().collect();
        surface.anchor = lead;
        surface.query.clear();
        surface.scroll = UniformListScrollHandle::new();
        surface.preview = None;
        surface.texture_candidates.clear();
        self.archive_reveal = None;
        self.probe_archive_texture(cx);
        cx.notify();
    }

    pub fn archive_select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(surface) = &mut self.rpf {
            surface.preview = None;
            surface.select(index);
            cx.notify();
        }
        self.probe_archive_texture(cx);
    }

    /// Decodes a texture stored inside the selected archive entry without
    /// extracting it first.
    pub fn preview_archive_texture(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        self.start_archive_texture_preview(entry_index, 0, Vec::new(), cx);
    }

    /// Switches the inline preview to another texture in the same dictionary.
    pub fn select_archive_texture(&mut self, texture_index: usize, cx: &mut Context<Self>) {
        let Some(preview) = self
            .rpf
            .as_ref()
            .and_then(|surface| surface.preview.as_ref())
        else {
            return;
        };
        if preview.selected_texture == texture_index
            || preview.textures.get(texture_index).is_none()
        {
            return;
        }
        let entry = preview.entry;
        let textures = preview.textures.clone();
        self.start_archive_texture_preview(entry, texture_index, textures, cx);
    }

    fn start_archive_texture_preview(
        &mut self,
        entry_index: usize,
        texture_index: usize,
        textures: Vec<rpf::ArchiveTextureInfo>,
        cx: &mut Context<Self>,
    ) {
        self.archive_preview_request = self.archive_preview_request.wrapping_add(1);
        let generation = self.archive_preview_request;
        let Some(surface) = self.rpf.as_mut() else {
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        let extension = rpf::texture_preview_extension(&entry.name).map(str::to_owned);
        let hinted = surface
            .texture_candidates
            .get(&entry_index)
            .copied()
            .unwrap_or(false);
        if extension.is_none() && !hinted {
            return;
        }
        let Some(spec) = entry.extract_spec() else {
            return;
        };
        if spec.encrypted
            || u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES
            || u64::from(spec.output_size) > rpf::MAX_EXTRACT_BYTES
        {
            let message = if spec.encrypted {
                t("rpf.extract_encrypted")
            } else {
                t("rpf.extract_too_large")
            };
            surface.preview = Some(rpf::ArchivePreview {
                entry: entry_index,
                generation,
                textures,
                selected_texture: texture_index,
                texture_scroll: UniformListScrollHandle::new(),
                image: None,
                error: Some(message),
                loading: false,
            });
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let source = surface.path.clone();
        let source_bytes = surface.source_bytes.clone();
        let version = archive.header.version;
        let id = surface.id;
        surface.preview = Some(rpf::ArchivePreview {
            entry: entry_index,
            generation,
            textures,
            selected_texture: texture_index,
            texture_scroll: UniformListScrollHandle::new(),
            image: None,
            error: None,
            loading: true,
        });
        cx.notify();
        self.scheduler.cancel_prefix(&format!("rpf-preview:{id}:"));
        let job = self.scheduler.submit(
            Priority::Normal,
            Some(format!("rpf-preview:{id}:{entry_index}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let spec = resolve_extract_spec(&project, &source, source_bytes.as_ref(), spec)
                    .map_err(extract_reason)?;
                let range = read_archive_range(
                    &project,
                    &source,
                    source_bytes.as_ref(),
                    spec.offset,
                    spec.stored_size as usize,
                )
                .map_err(|error| error.to_string())?;
                if range.len() < spec.stored_size as usize {
                    return Err("the entry data is incomplete".to_owned());
                }
                let bytes = rpf::prepare_extracted(&spec, &range, version)?;
                decode_archive_texture(extension.as_deref(), &bytes, texture_index)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                let Some(preview) = surface.preview.as_mut().filter(|preview| {
                    preview.entry == entry_index && preview.generation == generation
                }) else {
                    return;
                };
                preview.loading = false;
                match result {
                    Err(_) => {
                        preview.image = None;
                        preview.error = Some(t("error.cancelled"));
                    }
                    Ok(Ok(decoded)) => {
                        preview.textures = decoded.textures;
                        preview.error = None;
                        match texture::render_image(decoded.image) {
                            Some(image) => preview.image = Some(image),
                            None => preview.error = Some(t("texture.image_failed")),
                        }
                    }
                    Ok(Err(reason)) => {
                        preview.image = None;
                        preview.error = Some(tf("texture.failed", &[("reason", &reason)]));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the decoded archive texture in a larger overlay.
    pub fn open_archive_texture_large(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_image = self
            .rpf
            .as_ref()
            .and_then(|surface| surface.preview.as_ref())
            .is_some_and(|preview| preview.image.is_some());
        if !has_image {
            return;
        }
        self.archive_texture_large = true;
        window.focus(&self.archive_texture_focus, cx);
        cx.notify();
    }

    pub fn close_archive_texture_large(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.archive_texture_large = false;
        if let Some(surface) = &self.rpf {
            window.focus(&surface.focus, cx);
        }
        cx.notify();
    }

    /// Checks the selected entry's leading bytes so a renamed texture still
    /// offers Preview Texture. Results are cached per entry.
    /// Reads drawable or dictionary metadata for the selected archive entry.
    fn probe_archive_model(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = self.rpf.as_mut() else {
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        let Some(entry_index) = surface.lead_entry() else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        let lower = entry.name.to_ascii_lowercase();
        let drawable = lower.ends_with(".wdr");
        let dictionary = lower.ends_with(".wdd");
        let id = surface.id;
        if !drawable && !dictionary {
            self.scheduler.cancel_prefix(&format!("rpf-model:{id}"));
            if surface.model.take().is_some() {
                cx.notify();
            }
            return;
        }
        let Some(spec) = entry.extract_spec() else {
            surface.model = Some(rpf::ArchiveModelPreview {
                entry: entry_index,
                loading: false,
                error: Some(t("rpf.model_unsupported")),
                model: None,
            });
            cx.notify();
            return;
        };
        if spec.encrypted
            || u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES
            || u64::from(spec.output_size) > rpf::MAX_EXTRACT_BYTES
        {
            surface.model = Some(rpf::ArchiveModelPreview {
                entry: entry_index,
                loading: false,
                error: Some(t("rpf.model_too_large")),
                model: None,
            });
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let source = surface.path.clone();
        let source_bytes = surface.source_bytes.clone();
        let version = archive.header.version;
        surface.model = Some(rpf::ArchiveModelPreview {
            entry: entry_index,
            loading: true,
            error: None,
            model: None,
        });
        cx.notify();
        self.scheduler.cancel_prefix(&format!("rpf-model:{id}"));
        let job = self.scheduler.submit(
            Priority::Normal,
            Some(format!("rpf-model:{id}:{entry_index}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err("cancelled".to_owned());
                }
                let spec = resolve_extract_spec(&project, &source, source_bytes.as_ref(), spec)
                    .map_err(extract_reason)?;
                let raw = read_archive_range(
                    &project,
                    &source,
                    source_bytes.as_ref(),
                    spec.offset,
                    spec.stored_size as usize,
                )
                .map_err(|error| error.to_string())?;
                if raw.len() < spec.stored_size as usize {
                    return Err("the entry data is incomplete".to_owned());
                }
                let bytes = rpf::prepare_extracted(&spec, &raw, version)?;
                if drawable {
                    crate::wdr::parse(&bytes)
                        .map(rpf::ArchiveModelInfo::Drawable)
                        .map_err(|error| error.to_string())
                } else {
                    crate::wdr::parse_dictionary(&bytes)
                        .map(rpf::ArchiveModelInfo::Dictionary)
                        .map_err(|error| error.to_string())
                }
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                let Some(model) = surface
                    .model
                    .as_mut()
                    .filter(|model| model.entry == entry_index)
                else {
                    return;
                };
                model.loading = false;
                match result {
                    Ok(info) => model.model = Some(info),
                    Err(reason) => model.error = Some(reason),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn probe_archive_texture(&mut self, cx: &mut Context<Self>) {
        self.probe_archive_model(cx);
        self.archive_texture_large = false;
        let Some(surface) = self.rpf.as_mut() else {
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        let Some(entry_index) = surface.lead_entry() else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        if entry.is_dir()
            || rpf::texture_preview_extension(&entry.name).is_some()
            || surface.texture_candidates.contains_key(&entry_index)
        {
            return;
        }
        let Some(spec) = entry.extract_spec() else {
            return;
        };
        if spec.encrypted || spec.compressed || spec.stored_size < 4 {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let source = surface.path.clone();
        let source_bytes = surface.source_bytes.clone();
        let id = surface.id;
        let job = self.scheduler.submit(
            Priority::Normal,
            Some(format!("rpf-sniff:{id}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return false;
                }
                let Ok(range) =
                    read_archive_range(&project, &source, source_bytes.as_ref(), spec.offset, 16)
                else {
                    return false;
                };
                rpf::looks_like_texture(&range)
            },
        );
        cx.spawn(async move |this, cx| {
            let Ok(candidate) = job.await else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                if let Some(surface) = shell.rpf.as_mut().filter(|surface| surface.id == id) {
                    surface.texture_candidates.insert(entry_index, candidate);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ctrl+click: adds or removes one archive row.
    pub fn archive_toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(surface) = &mut self.rpf {
            surface.preview = None;
            surface.toggle(index);
            cx.notify();
        }
        self.probe_archive_texture(cx);
    }

    /// Shift+click: extends the archive selection from the anchor.
    pub fn archive_extend(&mut self, index: usize, cx: &mut Context<Self>) -> Option<usize> {
        let surface = self.rpf.as_mut()?;
        surface.preview = None;
        surface.extend(index);
        cx.notify();
        self.probe_archive_texture(cx);
        Some(index)
    }

    /// Ctrl+A in the archive list: every visible entry.
    pub fn archive_select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(surface) = &mut self.rpf {
            surface.preview = None;
            surface.select_all();
            cx.notify();
        }
    }

    pub fn archive_step(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let surface = self.rpf.as_mut()?;
        if surface.visible.is_empty() {
            return None;
        }
        let next = match surface.selected {
            None => 0,
            Some(index) if down => (index + 1).min(surface.visible.len() - 1),
            Some(index) => index.saturating_sub(1),
        };
        surface.preview = None;
        surface.select(next);
        cx.notify();
        self.probe_archive_texture(cx);
        Some(next)
    }

    /// Shift+Up/Down: moves the lead while the range stays anchored.
    pub fn archive_shift_step(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let surface = self.rpf.as_mut()?;
        if surface.visible.is_empty() {
            return None;
        }
        let next = match surface.selected {
            None => 0,
            Some(index) if down => (index + 1).min(surface.visible.len() - 1),
            Some(index) => index.saturating_sub(1),
        };
        surface.preview = None;
        surface.extend(next);
        cx.notify();
        self.probe_archive_texture(cx);
        Some(next)
    }

    pub fn archive_up(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = self.rpf.as_mut() else {
            return;
        };
        if surface.current == 0
            && let Some(level) = surface.levels.pop()
        {
            surface.nested_labels.pop();
            surface.nested_paths.pop();
            surface.archive = Some(level.archive);
            surface.source_bytes = level.source_bytes;
            surface.current = level.current;
            surface.visible = level.visible;
            surface.selected = level.selected;
            surface.selection = level.selection;
            surface.anchor = level.anchor;
            surface.query = level.query;
            surface.scroll = level.scroll;
            surface.preview = None;
            surface.texture_candidates.clear();
            self.scheduler
                .cancel_prefix(&format!("rpf-preview:{}:", surface.id));
            self.scheduler
                .cancel_key(&format!("rpf-sniff:{}", surface.id));
            cx.notify();
            self.probe_archive_texture(cx);
            return;
        }
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        let Some(parent) = archive.entries[surface.current].parent else {
            return;
        };
        let previous = surface.current;
        let query = surface.query.clone();
        let children = rpf::filtered_children(archive, parent, &query);
        let selected = children.iter().position(|index| *index == previous);
        surface.preview = None;
        surface.current = parent;
        surface.visible = children;
        surface.selected = selected;
        surface.selection = selected.map(|_| vec![previous]).unwrap_or_default();
        surface.anchor = selected.map(|_| previous);
        surface.scroll = UniformListScrollHandle::new();
        cx.notify();
        self.probe_archive_texture(cx);
    }

    pub fn close_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_key("archive-read");
        self.scheduler.cancel_key("extract-all");
        self.scheduler.cancel_prefix("extract:");
        self.scheduler.cancel_prefix("rpf-preview:");
        self.scheduler.cancel_prefix("rpf-sniff:");
        self.scheduler.cancel_prefix("nested-read:");
        self.scheduler.cancel_key("conflict-scan");
        self.scheduler.cancel_prefix("dictionary-");
        self.archive_filter = None;
        self.archive_reveal = None;
        self.archive_import = None;
        self.archive_drop_active = false;
        self.archive_texture_large = false;
        self.rpf = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    /// Extracts the selected archive file into the project at its inner path.
    pub fn extract_archive_entry(&mut self, cx: &mut Context<Self>) {
        let prepared = {
            let Some(surface) = &self.rpf else {
                return;
            };
            let Some(archive) = &surface.archive else {
                return;
            };
            let Some(entry_index) = surface
                .selected
                .and_then(|index| surface.visible.get(index).copied())
            else {
                return;
            };
            let Some(entry) = archive.entries.get(entry_index) else {
                return;
            };
            let Some(spec) = entry.extract_spec() else {
                return;
            };
            let Some(relative) = archive_entry_path(archive, entry_index) else {
                self.feedback = Feedback::error(t("rpf.extract_unsupported"));
                cx.notify();
                return;
            };
            Some((
                spec,
                relative,
                surface.path.clone(),
                surface.source_bytes.clone(),
                archive.header.version,
                entry.name.clone(),
                archive.header.encryption,
            ))
        };
        let Some((spec, relative, source, source_bytes, version, name, encryption)) = prepared
        else {
            return;
        };
        if spec.encrypted
            || (version == rpf::RPF7_MAGIC
                && spec.resource
                && encryption == rpf::ENCRYPTION_AES
                && name.to_ascii_lowercase().ends_with(".ysc"))
        {
            self.feedback = Feedback::error(t("rpf.extract_encrypted"));
            cx.notify();
            return;
        }
        if u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES
            || u64::from(spec.output_size) > rpf::MAX_EXTRACT_BYTES
        {
            self.feedback = Feedback::error(t("rpf.extract_too_large"));
            cx.notify();
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let target = project.root.join(relative);
        if target.symlink_metadata().is_ok() {
            self.feedback = Feedback::error(t("rpf.extract_exists"));
            cx.notify();
            return;
        }
        self.feedback = Feedback::Idle;
        cx.notify();
        let key = format!("extract:{}", target.display());
        let extract = self
            .scheduler
            .submit(Priority::Critical, Some(key), move |cancel| {
                write_archive_entry(
                    &project,
                    &source,
                    source_bytes.as_ref(),
                    &target,
                    version,
                    &spec,
                    &cancel,
                )
            });
        cx.spawn(async move |this, cx| {
            let result = match extract.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(t("error.cancelled"));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| match result {
                Ok(()) => {
                    shell.feedback = Feedback::Status("status.extracted");
                    shell.refresh(cx);
                }
                Err(error) => {
                    shell.feedback = Feedback::error(extract_error_text(error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Extracts every readable file in the current archive folder and below.
    pub fn extract_archive_folder(&mut self, cx: &mut Context<Self>) {
        if self.extract_all_running {
            return;
        }
        let Some(surface) = &self.rpf else {
            return;
        };
        let Some(archive) = &surface.archive else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let version = archive.header.version;
        let encryption = archive.header.encryption;
        let mut pending = Vec::new();
        let mut skipped = 0usize;
        let mut stack = vec![surface.current];
        while let Some(directory) = stack.pop() {
            for index in rpf::sorted_children(archive, directory) {
                let entry = &archive.entries[index];
                if entry.is_dir() {
                    stack.push(index);
                    continue;
                }
                let Some(spec) = entry.extract_spec() else {
                    skipped += 1;
                    continue;
                };
                let Some(relative) = archive_entry_path(archive, index) else {
                    skipped += 1;
                    continue;
                };
                let encrypted = spec.encrypted
                    || (version == rpf::RPF7_MAGIC
                        && spec.resource
                        && encryption == rpf::ENCRYPTION_AES
                        && entry.name.to_ascii_lowercase().ends_with(".ysc"));
                if encrypted
                    || u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES
                    || u64::from(spec.output_size) > rpf::MAX_EXTRACT_BYTES
                {
                    skipped += 1;
                    continue;
                }
                pending.push((spec, relative));
            }
        }
        let source = ArchiveSource {
            path: surface.path.clone(),
            bytes: surface.source_bytes.clone(),
            version,
        };
        self.extract_archive_entries(project, source, pending, skipped, cx);
    }

    /// Extracts only the selected archive entries. Selected folders include
    /// their whole subtree.
    pub fn extract_archive_selected(&mut self, cx: &mut Context<Self>) {
        if self.extract_all_running {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        let prepared = {
            let Some(surface) = &self.rpf else {
                return;
            };
            let Some(archive) = &surface.archive else {
                return;
            };
            if surface.selection.is_empty() {
                return;
            }
            let version = archive.header.version;
            let encryption = archive.header.encryption;
            let mut pending = Vec::new();
            let mut skipped = 0usize;
            let mut stack = surface.selection.clone();
            while let Some(index) = stack.pop() {
                let Some(entry) = archive.entries.get(index) else {
                    skipped += 1;
                    continue;
                };
                if let rpf::RpfEntryKind::Directory { first, count } = entry.kind {
                    stack.extend(first..first + count);
                    continue;
                }
                let Some(spec) = entry.extract_spec() else {
                    skipped += 1;
                    continue;
                };
                let Some(relative) = archive_entry_path(archive, index) else {
                    skipped += 1;
                    continue;
                };
                let encrypted = spec.encrypted
                    || (version == rpf::RPF7_MAGIC
                        && spec.resource
                        && encryption == rpf::ENCRYPTION_AES
                        && entry.name.to_ascii_lowercase().ends_with(".ysc"));
                if encrypted
                    || u64::from(spec.stored_size) > rpf::MAX_EXTRACT_BYTES
                    || u64::from(spec.output_size) > rpf::MAX_EXTRACT_BYTES
                {
                    skipped += 1;
                    continue;
                }
                pending.push((spec, relative));
            }
            (
                ArchiveSource {
                    path: surface.path.clone(),
                    bytes: surface.source_bytes.clone(),
                    version,
                },
                pending,
                skipped,
            )
        };
        let (source, pending, skipped) = prepared;
        self.extract_archive_entries(project, source, pending, skipped, cx);
    }

    /// Runs one batch extraction with the shared summary and cancellation
    /// reporting used by Extract All and Extract Selected.
    fn extract_archive_entries(
        &mut self,
        project: Project,
        source: ArchiveSource,
        pending: Vec<(rpf::RpfExtractSpec, PathBuf)>,
        skipped: usize,
        cx: &mut Context<Self>,
    ) {
        if pending.is_empty() {
            self.feedback = if skipped > 0 {
                Feedback::Text(tf(
                    "rpf.extract_all_skipped",
                    &[("skipped", &skipped.to_string())],
                ))
            } else {
                Feedback::error(t("rpf.extract_all_none"))
            };
            cx.notify();
            return;
        }
        let total = pending.len();
        self.extract_all_running = true;
        self.feedback = Feedback::Status("rpf.extracting");
        cx.notify();
        let extract = self.scheduler.submit(
            Priority::Critical,
            Some("extract-all".into()),
            move |cancel| {
                let mut summary = ExtractAllSummary {
                    written: 0,
                    skipped,
                    failed: 0,
                    cancelled: false,
                };
                for (spec, relative) in pending {
                    if cancel.is_cancelled() {
                        summary.cancelled = true;
                        break;
                    }
                    let target = project.root.join(&relative);
                    match write_archive_entry(
                        &project,
                        &source.path,
                        source.bytes.as_ref(),
                        &target,
                        source.version,
                        &spec,
                        &cancel,
                    ) {
                        Ok(()) => summary.written += 1,
                        Err(ExtractError::Exists) => summary.skipped += 1,
                        Err(_) => summary.failed += 1,
                    }
                }
                if cancel.is_cancelled() {
                    summary.cancelled = true;
                }
                summary
            },
        );
        cx.spawn(async move |this, cx| {
            let result = extract.await;
            let _ = this.update(cx, |shell, cx| {
                shell.extract_all_running = false;
                match result {
                    Err(_) => shell.feedback = Feedback::error(t("error.cancelled")),
                    Ok(summary) => {
                        let mut message = if summary.cancelled {
                            tf(
                                "rpf.extract_all_cancelled",
                                &[
                                    ("written", &summary.written.to_string()),
                                    ("total", &total.to_string()),
                                    ("skipped", &summary.skipped.to_string()),
                                ],
                            )
                        } else {
                            tf(
                                "rpf.extract_all_done",
                                &[
                                    ("written", &summary.written.to_string()),
                                    ("total", &total.to_string()),
                                    ("skipped", &summary.skipped.to_string()),
                                ],
                            )
                        };
                        if summary.failed > 0 {
                            message.push(' ');
                            message.push_str(&tf(
                                "rpf.extract_all_failed",
                                &[("failed", &summary.failed.to_string())],
                            ));
                        }
                        shell.feedback = Feedback::Text(message);
                        if summary.written > 0 {
                            shell.refresh(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Replaces the selected binary archive entry with a file from disk. The
    /// original archive is kept beside it as `.vice.bak`.
    pub fn replace_archive_entry(&mut self, cx: &mut Context<Self>) {
        let Some(surface) = &self.rpf else {
            return;
        };
        let Some(archive) = &surface.archive else {
            return;
        };
        let Some(entry_index) = surface
            .selected
            .and_then(|index| surface.visible.get(index).copied())
        else {
            return;
        };
        let Some(entry) = archive.entries.get(entry_index) else {
            return;
        };
        let supported = rpf::is_writable(&archive.header)
            && matches!(
                entry.kind,
                rpf::RpfEntryKind::Binary {
                    encrypted: false,
                    ..
                } | rpf::RpfEntryKind::Resource { .. }
            );
        if !supported {
            self.feedback = Feedback::error(t("rpf.replace_unsupported"));
            cx.notify();
            return;
        }
        let name = entry.name.clone();
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("rpf.replace_choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match dialog.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |shell, cx| {
                        shell.feedback = Feedback::error(tf(
                            "error.open_picker",
                            &[("reason", &error.to_string())],
                        ));
                        cx.notify();
                    });
                    None
                }
                Err(_) => None,
            };
            let Some(replacement) = chosen else {
                return;
            };
            let prepared = this
                .update(cx, |shell, cx| {
                    let project = shell.project.clone()?;
                    let surface = shell.rpf.as_ref()?;
                    let path = surface.path.clone();
                    let surface_id = surface.id;
                    let reopen = archive_reopen_for(surface);
                    let chain = match archive_chain_snapshot(surface) {
                        Ok(chain) => chain,
                        Err(error) => {
                            shell.feedback = Feedback::error(tf(
                                "rpf.replace_failed",
                                &[("reason", &reason_text(&error))],
                            ));
                            cx.notify();
                            return None;
                        }
                    };
                    let job_path = project.root.join(&path);
                    if !shell.begin_archive_write(&job_path, cx) {
                        return None;
                    }
                    let scheduler = shell.scheduler.clone();
                    let job_name = name.clone();
                    let job_path_for_job = job_path.clone();
                    let job_project = project.clone();
                    let last_game = shell.prefs.last_game_directory.clone();
                    let allow_keys = shell.prefs.use_local_archive_keys;
                    let job = scheduler.submit(
                        Priority::Critical,
                        Some(format!("archive-write:{}", job_path.display())),
                        move |cancel| {
                            if let Some(chain) = chain {
                                let metadata = std::fs::metadata(&replacement)
                                    .map_err(|error| error.to_string())?;
                                if metadata.len() > rpf::MAX_EXTRACT_BYTES {
                                    return Err("the replacement file is too large".into());
                                }
                                let bytes = std::fs::read(&replacement)
                                    .map_err(|error| error.to_string())?;
                                if cancel.is_cancelled() {
                                    return Err("cancelled".into());
                                }
                                return rewrite_nested_edit(
                                    &job_project,
                                    &job_path_for_job,
                                    last_game.as_deref(),
                                    allow_keys,
                                    &chain,
                                    &cancel,
                                    |source, destination, archive| {
                                        let entry =
                                            archive.entries.get(entry_index).ok_or_else(|| {
                                                "the entry index is out of range".to_owned()
                                            })?;
                                        if entry.name != job_name {
                                            return Err(
                                                "the archive changed while replacing".into()
                                            );
                                        }
                                        let converted = if matches!(
                                            entry.kind,
                                            rpf::RpfEntryKind::Resource { .. }
                                        ) {
                                            prepare_archive_resource_bytes(
                                                archive.header.version,
                                                &job_name,
                                                bytes.clone(),
                                            )?
                                        } else {
                                            bytes.clone()
                                        };
                                        if archive.header.version == rpf::IMG3_MAGIC {
                                            rpf::edit_img3(
                                                source,
                                                destination,
                                                archive,
                                                rpf::Img3Edit::Replace {
                                                    index: entry_index,
                                                    bytes: converted.clone(),
                                                    resource: matches!(
                                                        entry.kind,
                                                        rpf::RpfEntryKind::Resource { .. }
                                                    ),
                                                },
                                            )?;
                                        } else if archive.header.version == rpf::RPF7_MAGIC {
                                            match entry.kind {
                                                rpf::RpfEntryKind::Binary {
                                                    encrypted: false,
                                                    ..
                                                } => rpf::replace_rpf7_entry(
                                                    source,
                                                    destination,
                                                    archive,
                                                    entry_index,
                                                    &converted,
                                                )?,
                                                rpf::RpfEntryKind::Resource { .. } => {
                                                    rpf::replace_rpf7_resource(
                                                        source,
                                                        destination,
                                                        archive,
                                                        entry_index,
                                                        &converted,
                                                    )?
                                                }
                                                _ => {
                                                    return Err(
                                                        "this entry cannot be replaced".into()
                                                    );
                                                }
                                            }
                                        } else {
                                            let replacement = match entry.kind {
                                                rpf::RpfEntryKind::Binary { .. } => {
                                                    rpf::LegacyNew::Binary(converted.clone())
                                                }
                                                rpf::RpfEntryKind::Resource { .. } => {
                                                    rpf::LegacyNew::Resource(converted.clone())
                                                }
                                                _ => {
                                                    return Err(
                                                        "this entry cannot be replaced".into()
                                                    );
                                                }
                                            };
                                            rpf::replace_legacy_entry(
                                                source,
                                                destination,
                                                archive,
                                                entry_index,
                                                replacement,
                                            )?;
                                        }
                                        verify_replaced_entry(
                                            destination,
                                            archive.header.version,
                                            entry_index,
                                            &job_name,
                                            &converted,
                                        )?;
                                        Ok(((), true))
                                    },
                                )
                                .map(|_| ());
                            }
                            replace_archive_on_disk(ReplaceRequest {
                                project: &job_project,
                                last_game: last_game.as_deref(),
                                allow_keys,
                                path: &job_path_for_job,
                                entry_index,
                                expected_name: &job_name,
                                replacement: &replacement,
                                cancel: &cancel,
                            })
                        },
                    );
                    Some((project, path, reopen, job, job_path, surface_id))
                })
                .ok()
                .flatten();
            let Some((project, path, reopen, job, disk_path, surface_id)) = prepared else {
                return;
            };
            let project_id = project.id;
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| {
                shell.end_archive_write(&disk_path);
                match result {
                    Ok(()) => {
                        shell.feedback = Feedback::Text(tf(
                            "rpf.replace_done",
                            &[("name", &name), ("archive", &path.display().to_string())],
                        ));
                        if shell.archive_surface_is(project_id, surface_id) {
                            shell.reopen_archive(project, path, reopen, window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(reason) => {
                        shell.feedback = Feedback::error(tf(
                            "rpf.replace_failed",
                            &[("reason", &reason_text(&reason))],
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Adds one or more local files to the current archive folder.
    pub fn add_archive_file(&mut self, cx: &mut Context<Self>) {
        self.pick_archive_import(true, false, cx);
    }

    /// Imports a local folder and everything inside it into the current folder.
    pub fn add_archive_folder(&mut self, cx: &mut Context<Self>) {
        self.pick_archive_import(false, true, cx);
    }

    fn pick_archive_import(&mut self, files: bool, directories: bool, cx: &mut Context<Self>) {
        let Some(surface) = self.rpf.as_ref() else {
            return;
        };
        let Some(archive) = surface.archive.as_ref() else {
            return;
        };
        if !rpf::is_writable(&archive.header) {
            self.feedback = Feedback::error(t("rpf.edit_unsupported"));
            cx.notify();
            return;
        }
        let prompt = if directories {
            t("rpf.add_folder_choose")
        } else {
            t("rpf.add_choose")
        };
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(Ok(Some(paths))) => shell.queue_archive_import(paths, window, cx),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    shell.feedback =
                        Feedback::error(tf("error.open_picker", &[("reason", &error.to_string())]));
                    cx.notify();
                }
                Err(_) => {
                    shell.feedback = Feedback::error(t("error.picker_closed_open"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn drop_archive_paths(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.archive_drop_active = false;
        self.queue_archive_import(paths.to_vec(), window, cx);
    }

    pub(crate) fn archive_drag_hover(&mut self, hover: bool, cx: &mut Context<Self>) {
        if self.archive_drop_active != hover {
            self.archive_drop_active = hover;
            cx.notify();
        }
    }

    pub(crate) fn queue_archive_import(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.archive_import.is_some() {
            return;
        }
        let prepared = {
            let Some(project) = self.project.clone() else {
                return;
            };
            let Some(surface) = self.rpf.as_ref() else {
                return;
            };
            let Some(archive) = surface.archive.as_ref() else {
                return;
            };
            if !rpf::is_writable(&archive.header) {
                self.feedback = Feedback::error(t("rpf.edit_unsupported"));
                cx.notify();
                return;
            }
            let disk_path = project.root.join(&surface.path);
            let busy = self
                .archive_writes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&archive_lock_key(&disk_path));
            if busy {
                self.feedback = Feedback::error(t("rpf.write_busy"));
                cx.notify();
                return;
            }
            let scan = match scan_archive_import(archive, surface.current, &paths) {
                Ok(scan) => scan,
                Err(reason) => {
                    self.feedback = Feedback::error(tf(
                        "rpf.import_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                    return;
                }
            };
            Some(ArchiveImportPlan {
                archive: surface.path.clone(),
                surface_id: surface.id,
                base_dir: surface.current,
                version: archive.header.version,
                base_path: rpf::inner_path(archive, surface.current),
                folders: scan.folders,
                files: scan.files,
                conflicts: scan.conflicts,
                total_bytes: scan.total_bytes,
            })
        };
        let Some(plan) = prepared else {
            return;
        };
        if plan.files.is_empty() && plan.folders.is_empty() {
            return;
        }
        if plan.conflicts == 0 {
            self.begin_archive_import_job(plan, rpf::ImportPolicy::Skip, cx);
            return;
        }
        let focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        let conflict_names = plan
            .files
            .iter()
            .filter(|file| file.existing_resource.is_some())
            .map(|file| file.relative.clone())
            .collect();
        self.archive_import = Some(ArchiveImportPrompt {
            files: plan.files.len(),
            folders: plan.folders.len(),
            conflicts: plan.conflicts,
            conflict_names,
            total_bytes: plan.total_bytes,
            base_path: plan.base_path.clone(),
            focus,
            plan,
        });
        cx.notify();
    }

    pub(crate) fn cancel_archive_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive_import.take().is_some() {
            if let Some(surface) = &self.rpf {
                window.focus(&surface.focus, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn confirm_archive_import(
        &mut self,
        window: &mut Window,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.archive_import.take() else {
            return;
        };
        if let Some(surface) = &self.rpf {
            window.focus(&surface.focus, cx);
        }
        let policy = if replace {
            rpf::ImportPolicy::Replace
        } else {
            rpf::ImportPolicy::Skip
        };
        self.begin_archive_import_job(prompt.plan, policy, cx);
    }

    fn begin_archive_import_job(
        &mut self,
        plan: ArchiveImportPlan,
        policy: rpf::ImportPolicy,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(surface) = self.rpf.as_ref() else {
            return;
        };
        if surface.id != plan.surface_id || surface.path != plan.archive {
            return;
        }
        let reopen = archive_reopen_for(surface);
        let chain = match archive_chain_snapshot(surface) {
            Ok(chain) => chain,
            Err(error) => {
                self.feedback =
                    Feedback::error(tf("rpf.import_failed", &[("reason", &reason_text(&error))]));
                cx.notify();
                return;
            }
        };
        let disk_path = project.root.join(&plan.archive);
        if !self.begin_archive_write(&disk_path, cx) {
            return;
        }
        let archive_path = plan.archive.clone();
        let base_dir = plan.base_dir;
        let version = plan.version;
        let folders = plan.folders.clone();
        let files = plan.files.clone();
        let conflicts = plan.conflicts;
        let project_id = project.id;
        let surface_id = plan.surface_id;
        let scheduler = self.scheduler.clone();
        let last_game = self.prefs.last_game_directory.clone();
        let allow_keys = self.prefs.use_local_archive_keys;
        let job_project = project.clone();
        let job_path = disk_path.clone();
        let job = scheduler.submit(
            Priority::Critical,
            Some(format!("archive-write:{}", disk_path.display())),
            move |cancel| {
                if let Some(chain) = chain {
                    if chain.child.header.version != version {
                        return Err("the archive changed while importing".into());
                    }
                    let item_cancel = cancel.clone();
                    return rewrite_nested_edit(
                        &job_project,
                        &job_path,
                        last_game.as_deref(),
                        allow_keys,
                        &chain,
                        &cancel,
                        move |source, destination, archive| {
                            if archive.header.version != version {
                                return Err("the archive changed while importing".into());
                            }
                            let items = build_archive_import_items(
                                version,
                                folders,
                                files,
                                policy,
                                &item_cancel,
                            )?;
                            let summary = run_archive_import(
                                source,
                                destination,
                                archive,
                                base_dir,
                                items,
                                policy,
                            )?;
                            if policy == rpf::ImportPolicy::Skip && summary.skipped != conflicts {
                                return Err("the archive changed while importing".into());
                            }
                            let changed =
                                summary.added + summary.replaced + summary.created_folders > 0;
                            if changed {
                                let verified = rpf::parse_any_file(destination)?;
                                rpf::validate_data_ranges(destination, &verified)?;
                                if verified.entries.len()
                                    != archive.entries.len()
                                        + summary.added
                                        + summary.created_folders
                                {
                                    return Err("the rewritten archive did not verify".into());
                                }
                            }
                            Ok((summary, changed))
                        },
                    );
                }
                if cancel.is_cancelled() {
                    return Err("cancelled".into());
                }
                let source = prepare_write_source(
                    &job_project,
                    &job_path,
                    last_game.as_deref(),
                    allow_keys,
                    &cancel,
                )?;
                let archive = &source.archive;
                if archive.header.version != version {
                    return Err("the archive changed while importing".into());
                }
                let items = build_archive_import_items(version, folders, files, policy, &cancel)?;
                let parent = job_path.parent().unwrap_or_else(|| Path::new("."));
                let temp = tempfile::Builder::new()
                    .prefix(".vice-rpf-")
                    .suffix(&archive_temp_suffix(&job_path))
                    .tempfile_in(parent)
                    .map_err(|error| error.to_string())?;
                let summary = run_archive_import(
                    &source.source,
                    temp.path(),
                    archive,
                    base_dir,
                    items,
                    policy,
                )?;
                if policy == rpf::ImportPolicy::Skip && summary.skipped != conflicts {
                    return Err("the archive changed while importing".into());
                }
                if summary.added == 0 && summary.replaced == 0 && summary.created_folders == 0 {
                    return Ok(summary);
                }
                if cancel.is_cancelled() {
                    return Err("cancelled".into());
                }
                if let Some(key) = &source.key {
                    encrypt_written_archive(temp.path(), key, source.encryption)?;
                }
                let verified = parse_written_archive(temp.path(), source.key.as_ref())?;
                if verified.entries.len()
                    != archive.entries.len() + summary.added + summary.created_folders
                {
                    return Err("the rewritten archive did not verify".into());
                }
                commit_archive(temp, &job_path, &verified)?;
                Ok(summary)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| {
                shell.end_archive_write(&disk_path);
                match result {
                    Ok(summary) => {
                        shell.feedback = Feedback::Text(tf(
                            "rpf.import_done",
                            &[
                                ("added", &summary.added.to_string()),
                                ("replaced", &summary.replaced.to_string()),
                                ("skipped", &summary.skipped.to_string()),
                            ],
                        ));
                        if shell.archive_surface_is(project_id, surface_id) {
                            shell.reopen_archive(project, archive_path, reopen, window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(reason) => {
                        shell.feedback = Feedback::error(tf(
                            "rpf.import_failed",
                            &[("reason", &reason_text(&reason))],
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Restores the `.vice.bak` archive and recycles the rewritten one.
    pub fn restore_archive_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(surface) = &self.rpf else {
            return;
        };
        if surface.source_bytes.is_some() {
            self.feedback = Feedback::error(t("rpf.nested_read_only"));
            cx.notify();
            return;
        }
        let path = surface.path.clone();
        let restore_target = if surface.current == 0 {
            None
        } else {
            surface
                .archive
                .as_ref()
                .and_then(|archive| archive_entry_path(archive, surface.current))
                .map(|inner| (inner, true))
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let disk_path = project.root.join(&path);
        let backup = archive_backup_path(&disk_path);
        if !backup.is_file() {
            return;
        }
        if !self.begin_archive_write(&disk_path, cx) {
            return;
        }
        if let Err(error) = backup_is_archive(&backup) {
            self.end_archive_write(&disk_path);
            self.feedback =
                Feedback::error(tf("rpf.restore_failed", &[("reason", error.as_str())]));
            cx.notify();
            return;
        }
        let Some(parent) = disk_path.parent() else {
            self.end_archive_write(&disk_path);
            return;
        };
        let displaced = parent.join(format!(".vice-restore-{}.rpf", uuid::Uuid::new_v4()));
        let result = std::fs::rename(&disk_path, &displaced).and_then(|()| {
            match std::fs::rename(&backup, &disk_path) {
                Ok(()) => Ok(()),
                Err(error) => {
                    // Put the rewritten archive back before reporting.
                    let _ = std::fs::rename(&displaced, &disk_path);
                    Err(error)
                }
            }
        });
        self.end_archive_write(&disk_path);
        match result {
            Ok(()) => {
                // The current archive is only recycled after the backup is in
                // place; a failure here leaves it beside the restored archive.
                let _ = recycle_entry(&displaced);
                self.feedback = Feedback::Text(tf(
                    "rpf.restore_done",
                    &[("path", &path.display().to_string())],
                ));
                self.start_archive(project, path, restore_target, window, cx);
            }
            Err(error) => {
                self.feedback = Feedback::error(tf(
                    "rpf.restore_failed",
                    &[("reason", &read_reason(&error))],
                ));
                cx.notify();
            }
        }
    }

    pub fn restore_wtd_backup(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.restore_dictionary_backup(DictionaryKind::Wtd, cx);
    }

    pub fn restore_ytd_backup(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.restore_dictionary_backup(DictionaryKind::Ytd, cx);
    }

    /// Swaps a dictionary with its `.vice.bak` and recycles the rewritten copy.
    fn restore_dictionary_backup(&mut self, kind: DictionaryKind, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let (path, id) = match kind {
            DictionaryKind::Wtd => self
                .wtd
                .as_ref()
                .map(|surface| (surface.path.clone(), surface.id)),
            DictionaryKind::Ytd => self
                .ytd
                .as_ref()
                .map(|surface| (surface.path.clone(), surface.id)),
        }
        .unwrap_or_else(|| (PathBuf::new(), 0));
        if path.as_os_str().is_empty() {
            return;
        }
        let disk = project.root.join(&path);
        let backup = archive_backup_path(&disk);
        if !backup.is_file() {
            return;
        }
        let scheduler = self.scheduler.clone();
        let job_path = path.clone();
        let job_project = project.clone();
        cx.spawn(async move |this, cx| {
            let job = scheduler.submit(
                Priority::Normal,
                Some("dictionary-restore".into()),
                move |_| {
                    let backup = archive_backup_path(&job_project.root.join(&job_path));
                    let disk = job_project.root.join(&job_path);
                    let bytes = std::fs::read(&backup).map_err(|error| error.to_string())?;
                    let valid = match kind {
                        DictionaryKind::Wtd => wtd::parse(&bytes).is_ok(),
                        DictionaryKind::Ytd => ytd::parse(&bytes).is_ok(),
                    };
                    if !valid {
                        return Err("the backup file is not a VICE dictionary backup".to_owned());
                    }
                    let parent = disk
                        .parent()
                        .ok_or_else(|| "the dictionary has no parent folder".to_owned())?;
                    let displaced =
                        parent.join(format!(".vice-restore-{}.bak", uuid::Uuid::new_v4()));
                    std::fs::rename(&disk, &displaced).map_err(|error| error.to_string())?;
                    match std::fs::rename(&backup, &disk) {
                        Ok(()) => {
                            let _ = recycle_entry(&displaced);
                            Ok(())
                        }
                        Err(error) => {
                            let _ = std::fs::rename(&displaced, &disk);
                            Err(error.to_string())
                        }
                    }
                },
            );
            let result = match job.await {
                Ok(result) => result,
                Err(_) => Err("cancelled".to_owned()),
            };
            let _ = this.update_in(cx, |shell, window, cx| match result {
                Ok(()) => {
                    shell.feedback = Feedback::Text(tf(
                        "texture.restore_done",
                        &[("path", &path.display().to_string())],
                    ));
                    match kind {
                        DictionaryKind::Wtd
                            if shell.wtd.as_ref().is_some_and(|surface| surface.id == id) =>
                        {
                            shell.start_wtd(project, path, window, cx);
                        }
                        DictionaryKind::Ytd
                            if shell.ytd.as_ref().is_some_and(|surface| surface.id == id) =>
                        {
                            shell.start_ytd(project, path, window, cx);
                        }
                        _ => cx.notify(),
                    }
                }
                Err(reason) => {
                    shell.feedback = Feedback::error(tf(
                        "texture.restore_failed",
                        &[("reason", &reason_text(&reason))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens the selected `.wtd` as a GTA IV texture dictionary.
    pub fn open_wtd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|entry| entry.kind == EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"))
        {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        self.page = Page::Workspace;
        self.show_editor = false;
        self.hex = None;
        self.search = None;
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.compact_pane = CompactPane::Content;
        self.start_wtd(project, path, window, cx);
    }

    fn start_wtd(
        &mut self,
        project: Project,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_surface_jobs();
        self.wtd_request += 1;
        let id = self.wtd_request;
        let focus = cx.focus_handle().tab_stop(true);
        let too_large = self.browser.selection().is_some_and(|entry| {
            entry.relative == path && entry.bytes.is_some_and(|bytes| bytes > wtd::MAX_WTD_BYTES)
        });
        self.wtd = Some(WtdSurface {
            id,
            path: path.clone(),
            dictionary: None,
            error: too_large.then(|| t("wtd.too_large")),
            selected: None,
            image: None,
            image_error: None,
            focus: focus.clone(),
            scroll: UniformListScrollHandle::new(),
        });
        window.focus(&focus, cx);
        cx.notify();
        if too_large {
            return;
        }
        let read = self.scheduler.submit(
            Priority::High,
            Some(format!("wtd-read:{id}")),
            move |cancel| {
                if cancel.is_cancelled() {
                    return Err(WtdLoadError::Read(std::io::Error::from(
                        std::io::ErrorKind::Interrupted,
                    )));
                }
                let range = project
                    .read_asset_range(&path, 0, wtd::MAX_WTD_BYTES as usize)
                    .map_err(WtdLoadError::Read)?;
                if range.len > wtd::MAX_WTD_BYTES {
                    return Err(WtdLoadError::TooLarge);
                }
                if cancel.is_cancelled() {
                    return Err(WtdLoadError::Read(std::io::Error::from(
                        std::io::ErrorKind::Interrupted,
                    )));
                }
                wtd::parse(&range.bytes)
                    .map(Arc::new)
                    .map_err(WtdLoadError::Parse)
            },
        );
        cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(surface) = shell.wtd.as_mut().filter(|surface| surface.id == id)
                        {
                            surface.error = Some(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell.wtd.as_mut().filter(|surface| surface.id == id) else {
                    return;
                };
                match result {
                    Ok(dictionary) => {
                        let selected = (!dictionary.textures.is_empty()).then_some(0);
                        surface.dictionary = Some(dictionary.clone());
                        surface.selected = selected;
                        surface.error = None;
                        surface.image = None;
                        surface.image_error = None;
                        if let Some(index) = selected {
                            shell.start_wtd_decode(id, dictionary, index, cx);
                        }
                    }
                    Err(error) => surface.error = Some(wtd_error_text(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_wtd_decode(
        &mut self,
        id: u64,
        dictionary: Arc<wtd::WtdDictionary>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(surface) = self.wtd.as_mut().filter(|surface| surface.id == id) else {
            return;
        };
        if surface.selected != Some(index) {
            return;
        }
        surface.image = None;
        surface.image_error = None;
        cx.notify();
        let decode = self.scheduler.submit(
            Priority::Normal,
            Some(format!("wtd-decode:{id}")),
            move |_cancel| wtd::decode_texture(&dictionary, index),
        );
        cx.spawn(async move |this, cx| {
            let result = match decode.await {
                Ok(result) => result,
                Err(_) => {
                    let _ =
                        this.update(cx, |shell, cx| {
                            if let Some(surface) = shell.wtd.as_mut().filter(|surface| {
                                surface.id == id && surface.selected == Some(index)
                            }) {
                                surface.image_error = Some(t("error.cancelled"));
                                cx.notify();
                            }
                        });
                    return;
                }
            };
            let _ = this.update(cx, |shell, cx| {
                let Some(surface) = shell
                    .wtd
                    .as_mut()
                    .filter(|surface| surface.id == id && surface.selected == Some(index))
                else {
                    return;
                };
                match result {
                    Ok(decoded) => match crate::texture::render_image(decoded) {
                        Some(image) => surface.image = Some(image),
                        None => surface.image_error = Some(t("wtd.image_failed")),
                    },
                    Err(reason) => {
                        surface.image_error = Some(tf("wtd.decode_failed", &[("reason", &reason)]))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_wtd_texture(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(surface) = self.wtd.as_ref() else {
            return;
        };
        let Some(dictionary) = surface.dictionary.clone() else {
            return;
        };
        let id = surface.id;
        if let Some(surface) = self.wtd.as_mut() {
            surface.selected = Some(index);
        }
        self.start_wtd_decode(id, dictionary, index, cx);
    }

    pub fn step_wtd(&mut self, down: bool, cx: &mut Context<Self>) -> Option<usize> {
        let surface = self.wtd.as_ref()?;
        let count = surface.dictionary.as_ref()?.textures.len();
        if count == 0 {
            return None;
        }
        let current = surface.selected.unwrap_or(0);
        let next = if down {
            (current + 1).min(count - 1)
        } else {
            current.saturating_sub(1)
        };
        if surface.selected == Some(next) {
            return Some(next);
        }
        self.select_wtd_texture(next, cx);
        Some(next)
    }

    pub fn retry_wtd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.wtd.as_ref().map(|surface| surface.path.clone()) else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        self.start_wtd(project, path, window, cx);
    }

    pub fn retry_wtd_texture(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.wtd.as_ref().and_then(|surface| surface.selected) else {
            return;
        };
        self.select_wtd_texture(index, cx);
    }

    pub fn close_wtd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduler.cancel_prefix("wtd-");
        self.scheduler.cancel_prefix("dictionary-");
        self.wtd = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub fn calculate_sha256(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|e| e.kind == vice_core::EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        let project = self.project.as_ref().unwrap().clone();
        let request = Arc::new(());
        // The selected file owns the only strong reference for the lifetime of this read.
        let ticket = Arc::downgrade(&request);
        self.browser.checksum = Checksum::Calculating(request);
        cx.notify();
        let scheduler = self.scheduler.clone();
        let key = format!("checksum:{}", path.display());
        cx.spawn(async move |this, cx| {
            let mut hash_priority = Priority::Low;
            let result = loop {
                let hash_project = project.clone();
                let hash_path = path.clone();
                let worker = ticket.clone();
                let read = scheduler.submit(hash_priority, Some(key.clone()), move |cancel| {
                    hash_project.asset_sha256(&hash_path, || {
                        worker.strong_count() == 0 || cancel.is_cancelled()
                    })
                });
                match read.await {
                    Ok(result) => break result,
                    Err(error) if error.panicked => return,
                    Err(_) if ticket.strong_count() > 0 => {
                        hash_priority = Priority::Normal;
                        continue;
                    }
                    Err(_) => return,
                }
            };
            let _ = this.update(cx, |shell, cx| {
                if let Checksum::Calculating(current) = &shell.browser.checksum
                    && Arc::as_ptr(current) == ticket.as_ptr()
                {
                    shell.browser.checksum = match result {
                        Ok(value) => Checksum::Ready(value),
                        Err(err) => Checksum::Failed(read_reason(&err)),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn ensure_editor(
        &mut self,
        project: Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Editor> {
        let soft_wrap = self.prefs.editor_soft_wrap;
        let whitespace = self.prefs.editor_whitespace;
        self.editor
            .get_or_insert_with(|| {
                let options = crate::editor::ViewOptions {
                    soft_wrap,
                    whitespace,
                };
                let editor = cx.new(|cx| Editor::new(project, options, cx));
                cx.subscribe(
                    &editor,
                    |shell, _, event: &crate::editor::ViewOptionsChanged, cx| {
                        shell.prefs.editor_soft_wrap = event.0.soft_wrap;
                        shell.prefs.editor_whitespace = event.0.whitespace;
                        shell.save_prefs(cx);
                    },
                )
                .detach();
                cx.subscribe(
                    &editor,
                    |shell, _, event: &crate::editor::DocumentSaved, cx| {
                        if let Some(dir) = event.0.parent()
                            && shell.browser.folders.contains_key(dir)
                        {
                            shell.refresh(cx);
                        }
                    },
                )
                .detach();
                cx.observe_in(&editor, window, |shell, editor, window, cx| {
                    if !editor.read(cx).has_tabs() && shell.show_editor {
                        shell.show_editor = false;
                        if shell.page == Page::Workspace {
                            window.focus(&shell.list_focus, cx);
                        }
                    }
                    cx.notify();
                })
                .detach();
                editor
            })
            .clone()
    }

    pub fn open_text(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_text_at(path, None, window, cx);
    }

    /// Opens a text file and optionally puts the caret at a zero-based
    /// (line, UTF-16 column) position.
    pub fn open_text_at(
        &mut self,
        path: PathBuf,
        position: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        self.cancel_surface_jobs();
        self.report = None;
        self.conflicts = None;
        self.texture_preview = None;
        self.ytd = None;
        self.rpf = None;
        self.wtd = None;
        self.text_request += 1;
        let request = self.text_request;
        if let Some(editor) = &self.editor
            && editor.update(cx, |editor, cx| editor.activate_existing(&path, window, cx))
        {
            if let Some((line, column)) = position {
                editor.update(cx, |editor, cx| editor.jump_to(line, column, window, cx));
            }
            self.show_editor = true;
            self.compact_pane = CompactPane::Content;
            self.feedback = Feedback::Idle;
            cx.notify();
            return;
        }
        let epoch = self.navigation_epoch;
        let read = self.scheduler.submit(
            Priority::High,
            Some(format!("text-open:{}", path.display())),
            move |_cancel| match project.open_text(&path) {
                Ok(document) => Ok((project, document)),
                Err(err) => Err((project.root.join(&path), err)),
            },
        );
        cx.spawn_in(window, async move |owner, cx| {
            let result = match read.await {
                Ok(result) => result,
                Err(_) => {
                    let _ = owner.update_in(cx, |shell, _window, cx| {
                        if shell.text_request == request && shell.navigation_epoch == epoch {
                            shell.feedback = Feedback::error(t("error.cancelled"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = owner.update_in(cx, |shell, window, cx| {
                if shell.text_request != request || shell.navigation_epoch != epoch {
                    return;
                }
                match result {
                    Ok((project, document)) => {
                        let editor = shell.ensure_editor(project, window, cx);
                        editor.update(cx, |editor, cx| editor.open(document, window, cx));
                        let locked = shell.prefs.edit_locked;
                        editor.update(cx, |editor, cx| editor.set_read_only(locked, cx));
                        if let Some((line, column)) = position {
                            editor
                                .update(cx, |editor, cx| editor.jump_to(line, column, window, cx));
                        }
                        shell.show_editor = true;
                        shell.compact_pane = CompactPane::Content;
                        shell.feedback = Feedback::Idle;
                    }
                    Err((path, err)) => {
                        shell.feedback = Feedback::Error {
                            message: tf(
                                "error.open_text",
                                &[
                                    ("path", &path.display().to_string()),
                                    ("reason", &read_reason(&err)),
                                ],
                            ),
                            recovery: Recovery::RefreshAssets,
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn restore_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.recovery.take() else {
            if self.debug_recovery {
                self.debug_recovery = false;
                self.feedback = Feedback::Idle;
                cx.notify();
            }
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let recovery::Snapshot {
            mut drafts,
            workspace,
        } = snapshot;
        drafts.sort_by_key(|draft| draft.active);
        let mut restored = 0;
        let mut pending = Vec::new();
        for draft in &drafts {
            let Ok(document) = project.open_text(&draft.relative) else {
                pending.push(draft.clone());
                continue;
            };
            if !draft.baseline.is_empty() && document.text != draft.baseline {
                // The file changed after the crash; keep the draft so the
                // user can merge instead of silently replacing the new bytes.
                pending.push(draft.clone());
                continue;
            }
            let editor = self.ensure_editor(project.clone(), window, cx);
            let applied = editor.update(cx, |editor, cx| {
                editor.open_recovered(document, draft.text.clone(), window, cx)
            });
            if applied {
                restored += 1;
            } else {
                pending.push(draft.clone());
            }
        }
        if restored == 0 {
            self.recovery = Some(recovery::Snapshot { drafts, workspace });
            self.feedback = Feedback::error(t("error.recovery_restore"));
            cx.notify();
            return;
        }
        // Reopen the clean tabs that were beside the drafts. Draft tabs are
        // already open, so they keep their recovered text instead of reloading.
        for relative in &workspace.open {
            if self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).has_tab(relative))
            {
                continue;
            }
            let Ok(document) = project.open_text(relative) else {
                continue;
            };
            let editor = self.ensure_editor(project.clone(), window, cx);
            editor.update(cx, |editor, cx| editor.open(document, window, cx));
        }
        if let Some(active) = &workspace.active
            && let Some(editor) = &self.editor
        {
            editor.update(cx, |editor, cx| {
                editor.activate_existing(active, window, cx);
            });
        }
        if let Some(editor) = &self.editor {
            let locked = self.prefs.edit_locked;
            editor.update(cx, |editor, cx| editor.set_read_only(locked, cx));
        }
        self.show_editor = true;
        self.compact_pane = CompactPane::Content;
        if pending.is_empty() {
            self.recovery = None;
            self.feedback = Feedback::Status("status.recovery_restored");
        } else {
            let pending_count = pending.len();
            self.recovery = Some(recovery::Snapshot {
                drafts: pending,
                workspace,
            });
            self.feedback = Feedback::Text(tf(
                "recovery.partial",
                &[
                    ("restored", &restored.to_string()),
                    ("pending", &pending_count.to_string()),
                ],
            ));
        }
        cx.notify();
    }

    pub fn discard_recovery(&mut self, cx: &mut Context<Self>) {
        if self.recovery.is_none() && self.debug_recovery {
            self.debug_recovery = false;
            self.feedback = Feedback::Idle;
            cx.notify();
            return;
        }
        self.forget_recovery_checkpoint();
        self.recovery = None;
        self.feedback = Feedback::Status("status.recovery_discarded");
        cx.notify();
    }

    fn forget_recovery_checkpoint(&self) {
        if let Some(project) = &self.project {
            // Stop an in-flight save before removing the file; the save checks
            // cancellation immediately before its atomic persist.
            self.scheduler
                .cancel_key(&format!("recovery:{}", project.id));
            let _ = recovery::clear(&self.store.0, project.id);
        }
    }

    /// Remove a stale checkpoint once every draft is safely on disk, so the
    /// next launch does not claim a recovery that no longer differs from it.
    fn clear_recovery_checkpoint(&self, cx: &App) {
        if self.recovery.is_some() || self.has_unsaved(cx) {
            return;
        }
        self.forget_recovery_checkpoint();
    }

    fn clear_asset_error(&mut self) {
        if matches!(
            self.feedback,
            Feedback::Error {
                recovery: Recovery::RefreshAssets,
                ..
            }
        ) {
            self.feedback = Feedback::Idle;
        }
    }

    pub fn toggle_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text_request += 1;
        self.show_editor = !self.show_editor
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).has_tabs());
        if !self.show_editor {
            // The button says "Back to assets", so no other centre surface may
            // remain selected behind the list.
            self.search = None;
            self.hex = None;
            self.report = None;
            self.conflicts = None;
            self.hashgen = None;
            self.texture_preview = None;
            self.ytd = None;
            self.rpf = None;
            self.wtd = None;
        }
        self.compact_pane = CompactPane::Content;
        if self.show_editor {
            self.editor
                .as_ref()
                .unwrap()
                .update(cx, |editor, cx| editor.focus_active(window, cx));
        } else {
            window.focus(&self.list_focus, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod export_tests {
    use super::{dds_export_name, read_dds_export, write_export_file};
    use std::fs;
    use std::path::Path;
    use vice_core::Project;

    #[test]
    fn dds_export_names_stay_inside_the_destination_folder() {
        assert_eq!(dds_export_name("wall.dds", "texture"), "wall.dds");
        assert_eq!(dds_export_name("WALL", "texture"), "WALL.dds");
        assert_eq!(dds_export_name("a/b\\c:d", "texture"), "a_b_c_d.dds");
        assert_eq!(dds_export_name("   ", "texture"), "texture.dds");
    }

    #[test]
    fn exporting_never_replaces_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let destination = temp.path().join("out.dds");
        fs::write(&destination, "old, longer contents").unwrap();
        let error = write_export_file(&destination, b"DDS new").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&destination).unwrap(), b"old, longer contents");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_project_texture_exports_its_exact_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let bytes = crate::texture::sample_dxt1();
        fs::write(project.root.join("wall.dds"), &bytes).unwrap();
        assert_eq!(
            read_dds_export(&project, Path::new("wall.dds")).ok(),
            Some(bytes)
        );
    }
}

#[cfg(test)]
mod texture_name_tests {
    use super::unique_texture_name;
    use std::collections::HashSet;

    #[test]
    fn texture_names_are_sanitized_and_unique() {
        let mut used: HashSet<String> = ["wall".to_owned()].into_iter().collect();
        assert_eq!(unique_texture_name("wall", &mut used), "wall_2");
        assert_eq!(unique_texture_name("WALL", &mut used), "WALL_3");
        assert_eq!(unique_texture_name("  ", &mut used), "texture");
        assert_eq!(unique_texture_name("a/b\\c", &mut used), "a_b_c");
        let long = "x".repeat(300);
        assert_eq!(unique_texture_name(&long, &mut used).len(), 255);
        let wide = "é".repeat(200);
        let name = unique_texture_name(&wide, &mut used);
        assert_eq!(name, "é".repeat(127));
    }
}

#[cfg(test)]
mod archive_index_tests {
    use super::{ArchiveSearchCollector, CancelToken};
    use std::path::Path;

    #[test]
    fn collector_follows_nested_rpf_files() {
        let temp = tempfile::tempdir().unwrap();
        let project = vice_core::Project::create(&temp.path().join("demo")).unwrap();
        std::fs::create_dir_all(project.root.join("assets")).unwrap();
        let outer = project.root.join("assets/outer.rpf");
        std::fs::write(&outer, crate::rpf::tests::sample_rpf()).unwrap();
        let archive = crate::rpf::parse_file(&outer).unwrap();
        let rebuilt = project.root.join("assets/outer.rebuilt");
        crate::rpf::add_rpf7_file(
            &outer,
            &rebuilt,
            &archive,
            0,
            "inner.rpf",
            crate::rpf::tests::sample_rpf_with_resource(),
        )
        .unwrap();
        std::fs::rename(&rebuilt, &outer).unwrap();
        let archive = crate::rpf::parse_file(&outer).unwrap();
        let cancel = CancelToken::never();
        let mut collector = ArchiveSearchCollector {
            project: &project,
            cancel: &cancel,
            items: Vec::new(),
            total: 0,
            truncated: false,
        };
        collector.collect(Path::new("assets/outer.rpf"), &archive, None, "", &[], 0);
        assert!(
            collector
                .items
                .iter()
                .any(|item| item.name == "hello.txt" && item.levels.len() == 1),
            "{:?}",
            collector
                .items
                .iter()
                .map(|item| (&item.name, &item.levels))
                .collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod real_archive_tests {
    use super::{
        CancelToken, KeyCache, PathBuf, Project, encrypt_written_archive, extract_reason,
        parse_written_archive, prepare_write_source, read_archive, read_archive_range,
        read_file_range, resolve_extract_spec, rpf, rpf_error_text,
    };
    use std::path::Path;
    use vice_core::Game;

    #[test]
    fn reads_local_game_archives() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        for (relative, game, game_folder) in [
            (
                "pc/audio/sfx/general.rpf",
                Game::GtaIv,
                "Grand Theft Auto IV",
            ),
            ("game/act.rpf", Game::Rdr, "Red Dead Redemption"),
            ("DLCClassicPack.rpf", Game::MaxPayne3, "Max Payne 3"),
            (
                "pc/data/cdimages/scripttxds.img",
                Game::GtaIv,
                "Grand Theft Auto IV",
            ),
        ] {
            let source = root.join(game_folder).join(relative);
            if !source.is_file() {
                eprintln!("missing {source:?}");
                continue;
            }
            let temp = tempfile::tempdir().unwrap();
            let project = Project::create_for_game(&temp.path().join("p"), game).unwrap();
            let copied = project.root.join(relative);
            std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
            std::fs::copy(&source, &copied).unwrap();
            let mut cache = KeyCache::default();
            let archive = read_archive(
                &project,
                Path::new(relative),
                Some(&root.join(game_folder)),
                true,
                &mut cache,
                &CancelToken::never(),
            )
            .unwrap_or_else(|error| panic!("{relative}: {}", rpf_error_text(error)));
            assert!(archive.entries.len() > 1);

            let entry = archive
                .entries
                .iter()
                .skip(1)
                .find(|entry| !entry.is_dir())
                .expect("a file entry");
            let resource = matches!(entry.kind, rpf::RpfEntryKind::Resource { .. });
            let spec = entry.extract_spec().expect("a file extract spec");
            let spec = resolve_extract_spec(&project, Path::new(relative), None, spec)
                .unwrap_or_else(|error| panic!("{relative}: {}", extract_reason(error)));
            let raw = read_archive_range(
                &project,
                Path::new(relative),
                None,
                spec.offset,
                spec.stored_size as usize,
            )
            .unwrap_or_else(|error| panic!("{relative}: {error}"));
            let bytes = rpf::prepare_extracted(&spec, &raw, archive.header.version)
                .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
            if resource {
                assert!(!bytes.is_empty());
            } else {
                assert_eq!(bytes.len(), spec.output_size as usize);
            }
            if entry.name.to_ascii_lowercase().ends_with(".wtd") {
                match crate::wtd::parse(&bytes) {
                    Ok(dictionary) => {
                        eprintln!("  {} textures={}", entry.name, dictionary.textures.len())
                    }
                    Err(error) => eprintln!("  {} parse failed: {error}", entry.name),
                }
            }
            eprintln!(
                "{relative}: version={:#X} entries={} first={} resource={} extracted={} bytes",
                archive.header.version,
                archive.entries.len(),
                entry.name,
                resource,
                bytes.len()
            );
        }
    }

    #[test]
    fn writes_real_img3() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "pc/data/cdimages/scripttxds.img";
        let source_path = root.join("Grand Theft Auto IV").join(relative);
        if !source_path.is_file() {
            eprintln!("missing {source_path:?}");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::GtaIv).unwrap();
        let copied = project.root.join(relative);
        std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
        std::fs::copy(&source_path, &copied).unwrap();
        let source = prepare_write_source(
            &project,
            &copied,
            Some(&root.join("Grand Theft Auto IV")),
            true,
            &CancelToken::never(),
        )
        .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
        let resource_index = source
            .archive
            .entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| entry.name.ends_with(".wtd"))
            .map(|(index, _)| index)
            .expect("a WTD resource");
        let entry = &source.archive.entries[resource_index];
        let spec = entry.extract_spec().unwrap();
        let bytes =
            read_file_range(&source.source, spec.offset, spec.stored_size as usize).unwrap();
        let dictionary = crate::wtd::parse(&bytes).expect("the real WTD");
        assert!(dictionary.textures.len() > 1);
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let replaced_wtd = dictionary.replace_with_dds(0, &dds).unwrap();
        let dictionary = crate::wtd::parse(&replaced_wtd).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let bytes = dictionary
            .add_textures_from_dds(&[("vice_test".into(), dds)])
            .unwrap();
        let dictionary = crate::wtd::parse(&bytes).unwrap();
        assert!(
            dictionary
                .textures
                .iter()
                .any(|texture| texture.name == "vice_test")
        );

        let replaced = temp.path().join("replaced.img");
        rpf::edit_img3(
            &source.source,
            &replaced,
            &source.archive,
            rpf::Img3Edit::Replace {
                index: resource_index,
                bytes: bytes.clone(),
                resource: true,
            },
        )
        .unwrap();
        let key = *source.key.as_ref().expect("the GTA IV key");
        encrypt_written_archive(&replaced, &key, source.encryption).unwrap();
        let verified = parse_written_archive(&replaced, Some(&key)).unwrap();
        let spec = verified.entries[resource_index].extract_spec().unwrap();
        let stored = read_file_range(&replaced, spec.offset, spec.stored_size as usize).unwrap();
        assert_eq!(stored, bytes);
        let dictionary = crate::wtd::parse(&stored).unwrap();
        assert!(
            dictionary
                .textures
                .iter()
                .any(|texture| texture.name == "vice_test")
        );

        let added = temp.path().join("added.img");
        rpf::edit_img3(
            &replaced,
            &added,
            &verified,
            rpf::Img3Edit::Add {
                name: "vice_test.bin".into(),
                bytes: b"img3 write".to_vec(),
                resource: false,
            },
        )
        .unwrap();
        encrypt_written_archive(&added, &key, source.encryption).unwrap();
        let with_added = parse_written_archive(&added, Some(&key)).unwrap();
        assert_eq!(with_added.entries.len(), verified.entries.len() + 1);
        let added_index = with_added.entries.len() - 1;
        assert_eq!(with_added.entries[added_index].name, "vice_test.bin");

        let deleted = temp.path().join("deleted.img");
        rpf::edit_img3(
            &added,
            &deleted,
            &with_added,
            rpf::Img3Edit::Delete { index: added_index },
        )
        .unwrap();
        encrypt_written_archive(&deleted, &key, source.encryption).unwrap();
        let final_image = parse_written_archive(&deleted, Some(&key)).unwrap();
        assert_eq!(final_image.entries.len(), verified.entries.len());
        eprintln!(
            "{relative}: resource replace, add, and delete verified ({} entries)",
            final_image.entries.len()
        );
    }

    #[test]
    fn reads_real_rdr_textures() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "game/textures.rpf";
        let source_path = root.join("Red Dead Redemption").join(relative);
        if !source_path.is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::Rdr).unwrap();
        let copied = project.root.join(relative);
        std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
        std::fs::copy(&source_path, &copied).unwrap();
        let mut cache = KeyCache::default();
        let archive = read_archive(
            &project,
            Path::new(relative),
            Some(&root.join("Red Dead Redemption")),
            true,
            &mut cache,
            &CancelToken::never(),
        )
        .unwrap_or_else(|error| panic!("{relative}: {}", rpf_error_text(error)));
        let entry = archive
            .entries
            .iter()
            .skip(1)
            .find(|entry| entry.name.to_ascii_lowercase().ends_with(".dds"))
            .expect("an RDR DDS entry");
        let spec = entry.extract_spec().unwrap();
        let raw = read_file_range(&copied, spec.offset, spec.stored_size as usize).unwrap();
        let bytes = rpf::prepare_extracted(&spec, &raw, archive.header.version).unwrap();
        assert_eq!(bytes.len(), spec.output_size as usize);
        assert!(matches!(
            crate::texture::parse_dds_header(&bytes),
            Some(crate::texture::DdsHeader::Info(_))
        ));
        let image = crate::texture::decode_dds(&bytes, 0).unwrap();
        assert!(image.width > 0 && image.height > 0);
        eprintln!(
            "{relative}: {} decoded at {}x{}",
            entry.name, image.width, image.height
        );
    }

    #[test]
    fn reads_real_rdr_action_trees() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "game/act.rpf";
        let source_path = root.join("Red Dead Redemption").join(relative);
        if !source_path.is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::Rdr).unwrap();
        let copied = project.root.join(relative);
        std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
        std::fs::copy(&source_path, &copied).unwrap();
        let mut cache = KeyCache::default();
        let archive = read_archive(
            &project,
            Path::new(relative),
            Some(&root.join("Red Dead Redemption")),
            true,
            &mut cache,
            &CancelToken::never(),
        )
        .unwrap_or_else(|error| panic!("{relative}: {}", rpf_error_text(error)));
        let mut parsed = 0;
        for entry in archive.entries.iter().skip(1) {
            if !entry.name.to_ascii_lowercase().ends_with(".wat") {
                continue;
            }
            let spec = entry.extract_spec().unwrap();
            let raw = read_file_range(&copied, spec.offset, spec.stored_size as usize).unwrap();
            let body =
                crate::rdr::parse(&raw).unwrap_or_else(|reason| panic!("{}: {reason}", entry.name));
            let tree = body
                .action_tree
                .as_ref()
                .unwrap_or_else(|| panic!("{}: no ActionTree", entry.name));
            assert!(matches!(tree.root_type, 3 | 4));
            assert!(tree.root_name.is_some());
            if entry.name == "hawk.wat" {
                assert_eq!(tree.root_name, Some(0x5362_2F77));
            }
            parsed += 1;
            if parsed >= 6 {
                break;
            }
        }
        assert!(parsed > 0);
        eprintln!("{relative}: parsed {parsed} ActionTree bodies");
    }

    #[test]
    fn reads_real_rdr_resource_headers() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "game/act.rpf";
        let source_path = root.join("Red Dead Redemption").join(relative);
        if !source_path.is_file() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::Rdr).unwrap();
        let copied = project.root.join(relative);
        std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
        std::fs::copy(&source_path, &copied).unwrap();
        let mut cache = KeyCache::default();
        let archive = read_archive(
            &project,
            Path::new(relative),
            Some(&root.join("Red Dead Redemption")),
            true,
            &mut cache,
            &CancelToken::never(),
        )
        .unwrap_or_else(|error| panic!("{relative}: {}", rpf_error_text(error)));
        let entry = archive
            .entries
            .iter()
            .skip(1)
            .find(|entry| matches!(entry.kind, rpf::RpfEntryKind::Resource { .. }))
            .expect("an RDR resource");
        let spec = entry.extract_spec().unwrap();
        let bytes = read_file_range(&copied, spec.offset, spec.stored_size as usize).unwrap();
        let Some(vice_core::ResourceHeader::Rdr5(info)) =
            vice_core::parse_resource_header(&bytes, bytes.len() as u64)
        else {
            panic!("{}: expected an RDR resource header", entry.name);
        };
        assert!(info.body_size > 0);
        {
            use ruzstd::decoding::StreamingDecoder;
            use std::io::Read as _;
            let mut decoder = StreamingDecoder::new(&bytes[12..]).unwrap();
            let mut decompressed = Vec::new();
            decoder.read_to_end(&mut decompressed).unwrap();
            eprintln!(
                "  body: compressed={} decompressed={} head={:02X?}",
                info.body_size,
                decompressed.len(),
                &decompressed[..decompressed.len().min(32)]
            );
        }
        eprintln!(
            "{relative}: {} type=0x{:X} flags=0x{:08X}",
            entry.name, info.resource_type, info.flags
        );
    }

    #[test]
    fn writes_real_rpf4() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "DLCClassicPack.rpf";
        let source_path = root.join("Max Payne 3").join(relative);
        if !source_path.is_file() {
            eprintln!("missing {source_path:?}");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::MaxPayne3).unwrap();
        let copied = project.root.join(relative);
        std::fs::copy(&source_path, &copied).unwrap();
        let source = prepare_write_source(
            &project,
            &copied,
            Some(&root.join("Max Payne 3")),
            true,
            &CancelToken::never(),
        )
        .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
        let target = source
            .archive
            .entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, entry)| matches!(entry.kind, rpf::RpfEntryKind::Binary { .. }))
            .map(|(index, _)| index)
            .expect("a binary entry");
        let key = *source.key.as_ref().expect("the Max Payne 3 key");
        let rebuilt = temp.path().join("rebuilt.rpf");
        rpf::replace_legacy_entry(
            &source.source,
            &rebuilt,
            &source.archive,
            target,
            rpf::LegacyNew::Binary(b"rpf4 rewrite".to_vec()),
        )
        .unwrap();
        encrypt_written_archive(&rebuilt, &key, source.encryption).unwrap();
        let verified = parse_written_archive(&rebuilt, Some(&key)).unwrap();
        assert_eq!(verified.header.version, rpf::RPF4_MAGIC);
        let spec = verified.entries[target].extract_spec().unwrap();
        let stored = read_file_range(&rebuilt, spec.offset, spec.stored_size as usize).unwrap();
        assert_eq!(stored, b"rpf4 rewrite");
        eprintln!("{relative}: RPF4 replacement verified");
    }

    #[test]
    fn reads_real_img3_drawables() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let relative = "pc/data/maps/east/bronx_w2.img";
        let source = root.join("Grand Theft Auto IV").join(relative);
        if !source.is_file() {
            eprintln!("missing {source:?}");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("p"), Game::GtaIv).unwrap();
        let copied = project.root.join(relative);
        std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
        std::fs::copy(&source, &copied).unwrap();
        let mut cache = KeyCache::default();
        let archive = read_archive(
            &project,
            Path::new(relative),
            Some(&root.join("Grand Theft Auto IV")),
            true,
            &mut cache,
            &CancelToken::never(),
        )
        .unwrap_or_else(|error| panic!("{relative}: {}", rpf_error_text(error)));
        let mut drawables = 0usize;
        let mut dictionaries = 0usize;
        for entry in archive.entries.iter().skip(1) {
            let lower = entry.name.to_ascii_lowercase();
            let wants_drawable = lower.ends_with(".wdr") || lower.ends_with(".wdd");
            if !wants_drawable {
                continue;
            }
            let spec = entry.extract_spec().expect("a drawable spec");
            let spec = resolve_extract_spec(&project, Path::new(relative), None, spec)
                .unwrap_or_else(|error| panic!("{}: {}", entry.name, extract_reason(error)));
            let raw = read_archive_range(
                &project,
                Path::new(relative),
                None,
                spec.offset,
                spec.stored_size as usize,
            )
            .unwrap();
            let bytes = rpf::prepare_extracted(&spec, &raw, archive.header.version).unwrap();
            if lower.ends_with(".wdd") {
                let dictionary = crate::wdr::parse_dictionary(&bytes)
                    .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
                eprintln!("  {}: {} drawables", entry.name, dictionary.entries.len());
                dictionaries += 1;
            } else {
                let drawable = crate::wdr::parse(&bytes)
                    .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
                let mesh = crate::wdr::parse_mesh(&bytes)
                    .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
                assert!(!mesh.is_empty(), "{} decoded no triangles", entry.name);
                assert!(
                    mesh.positions
                        .iter()
                        .all(|position| { position.iter().all(|value| value.is_finite()) })
                );
                if drawables == 0 {
                    let image = crate::model_view::render(
                        &mesh,
                        &crate::model_view::OrbitCamera::default(),
                    );
                    let width = image.width as usize;
                    let height = image.height as usize;
                    let lit = image
                        .pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .enumerate()
                        .filter(|(index, pixel)| {
                            let (x, y) = (index % width, index / width);
                            let in_gizmo = x < width / 3 && y >= height * 2 / 3;
                            !in_gizmo
                                && pixel[0] > 100
                                && pixel[0] > pixel[1].saturating_add(15)
                                && pixel[0] > pixel[2].saturating_add(30)
                        })
                        .count();
                    assert!(lit > 1_000, "{} rendered no model pixels", entry.name);
                }
                eprintln!(
                    "  {}: {} models, {} shaders, {} textures, {} vertices, {} triangles",
                    entry.name,
                    drawable.models,
                    drawable.shaders.len(),
                    drawable.textures.len(),
                    mesh.positions.len(),
                    mesh.triangles.len()
                );
                drawables += 1;
            }
        }
        assert!(drawables + dictionaries > 0, "no WDR/WDD entries");
    }

    #[test]
    fn writes_local_game_archives() {
        let Some(root) = std::env::var_os("VICE_REAL_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        for (relative, game, game_folder) in [
            (
                "pc/audio/sfx/general.rpf",
                Game::GtaIv,
                "Grand Theft Auto IV",
            ),
            ("game/act.rpf", Game::Rdr, "Red Dead Redemption"),
        ] {
            let source_path = root.join(game_folder).join(relative);
            if !source_path.is_file() {
                eprintln!("missing {source_path:?}");
                continue;
            }
            let temp = tempfile::tempdir().unwrap();
            let project = Project::create_for_game(&temp.path().join("p"), game).unwrap();
            let copied = project.root.join(relative);
            std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
            std::fs::copy(&source_path, &copied).unwrap();
            let source = prepare_write_source(
                &project,
                &copied,
                Some(&root.join(game_folder)),
                true,
                &CancelToken::never(),
            )
            .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
            let target = source
                .archive
                .entries
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, entry)| matches!(entry.kind, rpf::RpfEntryKind::Binary { .. }))
                .map(|(index, _)| index)
                .expect("a binary entry");
            let name = source.archive.entries[target].name.clone();
            let replacement = b"vice real archive rewrite".to_vec();
            let rebuilt = project.root.join("rebuilt.rpf");
            rpf::replace_legacy_entry(
                &source.source,
                &rebuilt,
                &source.archive,
                target,
                rpf::LegacyNew::Binary(replacement.clone()),
            )
            .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
            if let Some(key) = &source.key {
                encrypt_written_archive(&rebuilt, key, source.encryption)
                    .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
            }
            let verified = parse_written_archive(&rebuilt, source.key.as_ref())
                .unwrap_or_else(|reason| panic!("{relative}: {reason}"));
            let entry = &verified.entries[target];
            assert_eq!(entry.name, name);
            let spec = entry.extract_spec().expect("a rewritten extract spec");
            let bytes = std::fs::read(&rebuilt).unwrap();
            let start = spec.offset as usize;
            let stored = &bytes[start..start + spec.stored_size as usize];
            let extracted = rpf::prepare_extracted(&spec, stored, verified.header.version).unwrap();
            assert_eq!(extracted, replacement);
            eprintln!("{relative}: replaced {name}");
        }
    }
}

#[cfg(test)]
mod encrypted_write_tests {
    use super::{encrypt_written_archive, parse_written_archive, prepare_write_source};
    use crate::rpf;
    use crate::scheduler::CancelToken;
    use std::fs;
    use vice_core::{Game, Project};

    fn write_key(exe: &str, key: &[u8; 32]) {
        let mut bytes = vec![0u8; 2048];
        bytes[512..544].copy_from_slice(key);
        fs::write(exe, bytes).unwrap();
    }

    #[test]
    fn decrypts_plans_rewrites_and_reencrypts_each_layout() {
        for (name, fixture, exe, hello) in [
            (
                "rpf7",
                crate::rpf::tests::sample_rpf_encrypted() as (Vec<u8>, [u8; 32]),
                "GTA5.exe",
                2usize,
            ),
            (
                "rpf2",
                crate::rpf::tests::sample_rpf2_with_data_encrypted(),
                "GTAIV.exe",
                1,
            ),
            (
                "rpf6",
                crate::rpf::tests::sample_rpf6_with_data_encrypted(),
                "rdr.exe",
                3,
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let project =
                Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
            let source_path = temp.path().join(format!("{name}.rpf"));
            fs::write(&source_path, &fixture.0).unwrap();
            write_key(&temp.path().join(exe).display().to_string(), &fixture.1);
            let cancel = CancelToken::never();
            let source = prepare_write_source(&project, &source_path, None, true, &cancel).unwrap();
            assert!(source.key.is_some(), "{name} should use a key");
            let rewritten = temp.path().join(format!("{name}.out"));
            let replacement = b"encrypted replacement".to_vec();
            if source.archive.header.version == rpf::RPF7_MAGIC {
                rpf::replace_rpf7_entry(
                    &source.source,
                    &rewritten,
                    &source.archive,
                    hello,
                    &replacement,
                )
                .unwrap();
            } else {
                rpf::replace_legacy_entry(
                    &source.source,
                    &rewritten,
                    &source.archive,
                    hello,
                    rpf::LegacyNew::Binary(replacement.clone()),
                )
                .unwrap();
            }
            encrypt_written_archive(&rewritten, source.key.as_ref().unwrap(), source.encryption)
                .unwrap();
            let verified = parse_written_archive(&rewritten, source.key.as_ref()).unwrap();
            rpf::validate_data_ranges(&rewritten, &verified).unwrap();
            assert_eq!(
                verified.entries[hello].size(),
                Some(replacement.len() as u32),
                "{name}"
            );
            assert_eq!(verified.entries[hello].name, "hello.txt");
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::recovery_drafts_for_autosave;
    use crate::recovery::{Draft, Snapshot, Workspace};
    use std::path::Path;

    fn draft(name: &str, text: &str, active: bool) -> Draft {
        Draft {
            relative: Path::new(name).to_owned(),
            text: text.into(),
            active,
            baseline: String::new(),
        }
    }

    #[test]
    fn autosave_keeps_pending_drafts_and_prefers_editor_text() {
        let editor = vec![draft("a.txt", "new", true)];
        let pending = Snapshot {
            drafts: vec![draft("a.txt", "old", true), draft("b.txt", "kept", false)],
            workspace: Workspace::default(),
        };
        let merged = recovery_drafts_for_autosave(editor, Some(&pending));
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged
                .iter()
                .find(|draft| draft.relative == Path::new("a.txt"))
                .map(|draft| draft.text.as_str()),
            Some("new")
        );
        assert_eq!(
            merged
                .iter()
                .find(|draft| draft.relative == Path::new("b.txt"))
                .map(|draft| draft.text.as_str()),
            Some("kept")
        );
    }

    #[test]
    fn autosave_without_pending_keeps_editor_drafts() {
        let editor = vec![draft("a.txt", "new", true)];
        let merged = recovery_drafts_for_autosave(editor, None);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text, "new");
    }
}

#[cfg(test)]
mod archive_path_tests {
    use super::safe_archive_component;

    #[test]
    fn windows_normalized_names_are_refused() {
        for name in [
            ".. ", "..", ".", "foo.", "foo ", "con", "CON.txt", "com1", "lpt9", "a/b", r"a\b",
            "a:b", "a\u{1}",
        ] {
            assert!(!safe_archive_component(name), "{name:?}");
        }
        for name in [
            "normal", "..hidden", "a.b", "COM0", "LPT10", "conin", "名字",
        ] {
            assert!(safe_archive_component(name), "{name:?}");
        }
    }
}
