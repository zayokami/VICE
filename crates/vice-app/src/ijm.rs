//! IJM (Interstellar Joystick Machine): the agent bridge hosted by a running
//! VICE process. The server is loopback-only, authenticated with a per-session
//! bearer token, and scoped to the project currently open in VICE.

// rmcp's CallToolResult is large, but these helpers return it only as a
// terminal tool error value, never in a hot loop.
#![allow(clippy::result_large_err)]

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{
        skill_catalog::SkillCatalog,
        tool::{ToolCallContext, ToolRouter},
        wrapper::{Json, Parameters},
    },
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        GetSkillRequestParams, GetSkillResult, ListResourcesResult, ListSkillsResult,
        ListToolsResult, PaginatedRequestParams, ReadResourceDirectoryRequestParams,
        ReadResourceDirectoryResult, ReadResourceRequestParams, ReadResourceResponse,
        ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_router,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use vice_core::{EntryKind, Project};

const MAX_LIST_ENTRIES: u32 = 500;
const MAX_TEXT_LINES: u32 = 2_000;
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

/// The running IJM listener. Drop stops the listener and joins its thread.
pub struct IjmHost {
    state: Arc<IjmState>,
    shutdown: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
    endpoint: String,
    token: String,
}

impl IjmHost {
    pub fn start(port: u16, project: Option<Project>) -> Result<Self, String> {
        let token = new_token();
        let state = Arc::new(IjmState {
            project: RwLock::new(project),
            token: token.clone(),
            keys: Mutex::new(crate::shell::KeyCache::default()),
            allow_keys: AtomicBool::new(false),
            writes: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            last_game: RwLock::new(None),
        });
        let skills_root =
            skills_root().ok_or_else(|| "the bundled IJM skill folder was not found".to_owned())?;
        let skills = Arc::new(SkillCatalog::from_dir(&skills_root).map_err(|error| {
            format!(
                "the bundled IJM skill could not be loaded from {}: {error}",
                skills_root.display()
            )
        })?);
        let shutdown = CancellationToken::new();
        let (ready_tx, ready_rx) = sync_channel(1);
        let thread_state = state.clone();
        let thread_shutdown = shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("vice-ijm".into())
            .spawn(move || run_server(port, thread_state, skills, thread_shutdown, ready_tx))
            .map_err(|error| format!("IJM could not start its server thread: {error}"))?;
        let actual_port = match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(port)) => port,
            Ok(Err(error)) => {
                shutdown.cancel();
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                shutdown.cancel();
                let _ = thread.join();
                return Err("IJM did not finish starting within 5 seconds".to_owned());
            }
        };
        Ok(Self {
            state,
            shutdown,
            thread: Some(thread),
            endpoint: format!("http://127.0.0.1:{actual_port}/mcp"),
            token,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn set_project(&self, project: Option<Project>) {
        *self
            .state
            .project
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = project;
    }

    pub fn set_archive_policy(&self, allow_keys: bool, last_game: Option<PathBuf>) {
        self.state.allow_keys.store(allow_keys, Ordering::Relaxed);
        *self
            .state
            .last_game
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = last_game;
    }

    pub fn set_writes_enabled(&self, enabled: bool) {
        self.state.writes.store(enabled, Ordering::Relaxed);
    }

    pub fn writes_enabled(&self) -> bool {
        self.state.writes.load(Ordering::Relaxed)
    }

    /// Returns true once after a successful write so the GUI can refresh.
    pub fn take_dirty(&self) -> bool {
        self.state.dirty.swap(false, Ordering::Relaxed)
    }
}

impl Drop for IjmHost {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct IjmState {
    project: RwLock<Option<Project>>,
    token: String,
    keys: Mutex<crate::shell::KeyCache>,
    allow_keys: AtomicBool,
    writes: AtomicBool,
    dirty: AtomicBool,
    last_game: RwLock<Option<PathBuf>>,
}

impl IjmState {
    fn project(&self) -> Option<Project> {
        self.project
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn archive(
        &self,
        project: &Project,
        path: &Path,
    ) -> Result<crate::rpf::RpfArchive, crate::shell::RpfLoadError> {
        let last_game = self
            .last_game
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut keys = self
            .keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::shell::read_archive(
            project,
            path,
            last_game.as_deref(),
            self.allow_keys.load(Ordering::Relaxed),
            &mut keys,
            &crate::scheduler::CancelToken::default(),
        )
    }
}

fn new_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn skills_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(executable) = std::env::current_exe()
        && let Some(folder) = executable.parent()
    {
        candidates.push(folder.join("skills"));
    }
    // Cargo test binaries live below target/debug/deps, so development also
    // checks the source tree. Release binaries must use their bundled folder.
    #[cfg(debug_assertions)]
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills"));
    candidates
        .into_iter()
        .find(|folder| folder.join("ijm").join("SKILL.md").is_file())
}

fn run_server(
    port: u16,
    state: Arc<IjmState>,
    skills: Arc<SkillCatalog>,
    shutdown: CancellationToken,
    ready: SyncSender<Result<u16, String>>,
) {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("vice-ijm-io")
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = ready.send(Err(format!("IJM could not create its runtime: {error}")));
            return;
        }
    };
    runtime.block_on(async move {
        let bind_port = port;
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", bind_port)).await {
            Ok(listener) => listener,
            Err(error) => {
                let _ = ready.send(Err(format!(
                    "IJM could not listen on 127.0.0.1:{bind_port}: {error}"
                )));
                return;
            }
        };
        let actual_port = match listener.local_addr() {
            Ok(address) => address.port(),
            Err(error) => {
                let _ = ready.send(Err(format!(
                    "IJM could not read its listening port: {error}"
                )));
                return;
            }
        };
        let service = StreamableHttpService::new(
            {
                let state = state.clone();
                let skills = skills.clone();
                move || Ok(IjmServer::new(state.clone(), skills.clone()))
            },
            LocalSessionManager::default().into(),
            StreamableHttpServerConfig::default()
                .with_allowed_hosts([
                    format!("127.0.0.1:{actual_port}"),
                    format!("localhost:{actual_port}"),
                ])
                .with_allowed_origins([
                    format!("http://127.0.0.1:{actual_port}"),
                    format!("http://localhost:{actual_port}"),
                ])
                .with_json_response(true)
                .with_cancellation_token(shutdown.child_token()),
        );
        let app = Router::new()
            .route_service("/mcp", service)
            .layer(middleware::from_fn_with_state(state.clone(), authorize));
        if ready.send(Ok(actual_port)).is_err() {
            return;
        }
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { shutdown.cancelled().await })
            .await;
    });
}

async fn authorize(
    State(state): State<Arc<IjmState>>,
    headers: HeaderMap,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if supplied.is_some_and(|token| constant_time_eq(token.as_bytes(), state.token.as_bytes())) {
        next.run(request).await
    } else {
        let mut response = StatusCode::UNAUTHORIZED.into_response();
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        response
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut different = 0u8;
    for (left, right) in left.iter().zip(right) {
        different |= left ^ right;
    }
    different == 0
}

#[derive(Clone)]
struct IjmServer {
    tools: ToolRouter<Self>,
    state: Arc<IjmState>,
    skills: Arc<SkillCatalog>,
}

#[tool_router]
impl IjmServer {
    fn new(state: Arc<IjmState>, skills: Arc<SkillCatalog>) -> Self {
        Self {
            tools: Self::tool_router(),
            state,
            skills,
        }
    }

    #[tool(
        description = "Report the project currently open in VICE. This must be called before other project tools."
    )]
    async fn project_info(&self) -> Result<Json<ProjectInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        Ok(Json(ProjectInfo {
            name: project.name.clone(),
            game: project.game.label().to_owned(),
            manifest: "project.VICEPF".to_owned(),
            write_access: self.state.writes.load(Ordering::Relaxed),
        }))
    }

    #[tool(description = "List one folder in the open VICE project. Paths are project-relative.")]
    async fn list_entries(
        &self,
        Parameters(args): Parameters<ListEntriesArgs>,
    ) -> Result<Json<EntryPage>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = args.path.unwrap_or_default();
        let path = Path::new(&path);
        let entries = project.entries(path).map_err(io_tool_error)?;
        let total = entries.len();
        let cursor = args.cursor.unwrap_or(0) as usize;
        let limit = args.limit.unwrap_or(200).min(MAX_LIST_ENTRIES) as usize;
        let page = entries
            .into_iter()
            .skip(cursor)
            .take(limit)
            .map(|entry| EntryInfo {
                path: slash_path(&entry.relative),
                kind: match entry.kind {
                    EntryKind::Directory => "directory",
                    EntryKind::File => "file",
                    EntryKind::Link => "link",
                    EntryKind::Unavailable => "unavailable",
                }
                .to_owned(),
                bytes: entry.bytes,
                modified_unix: entry.modified.and_then(|time| {
                    time.duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_secs())
                }),
                error: entry.metadata_error,
            })
            .collect::<Vec<_>>();
        let next = cursor.saturating_add(page.len());
        Ok(Json(EntryPage {
            entries: page,
            next_cursor: (next < total).then_some(next as u32),
            total: total as u32,
        }))
    }

    #[tool(
        description = "Read a UTF-8 text file from the open VICE project, one line page at a time."
    )]
    async fn read_text(
        &self,
        Parameters(args): Parameters<ReadTextArgs>,
    ) -> Result<Json<TextPage>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = Path::new(&args.path);
        let document = project.open_text(path).map_err(io_tool_error)?;
        let lines = document.text.lines().collect::<Vec<_>>();
        let total = lines.len();
        let start = (args.start_line.unwrap_or(0) as usize).min(total);
        let count = args.line_count.unwrap_or(200).min(MAX_TEXT_LINES) as usize;
        let end = start.saturating_add(count).min(total);
        Ok(Json(TextPage {
            path: slash_path(path),
            start_line: start as u32,
            line_count: (end - start) as u32,
            total_lines: total as u32,
            next_line: (end < total).then_some(end as u32),
            text: lines[start..end].join("\n"),
        }))
    }

    #[tool(description = "Compute the SHA-256 digest of one project file.")]
    async fn checksum(
        &self,
        Parameters(args): Parameters<PathArgs>,
    ) -> Result<Json<ChecksumInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = Path::new(&args.path);
        let sha256 = project
            .asset_sha256(path, || false)
            .map_err(io_tool_error)?;
        let range = project
            .read_asset_range(path, 0, 0)
            .map_err(io_tool_error)?;
        Ok(Json(ChecksumInfo {
            path: slash_path(path),
            bytes: range.len,
            sha256,
        }))
    }

    #[tool(
        description = "Report a project file's size and selected metadata without reading its contents."
    )]
    async fn file_info(
        &self,
        Parameters(args): Parameters<PathArgs>,
    ) -> Result<Json<FileInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = Path::new(&args.path);
        let range = project
            .read_asset_range(path, 0, 0)
            .map_err(io_tool_error)?;
        Ok(Json(FileInfo {
            path: slash_path(path),
            bytes: range.len,
        }))
    }

    #[tool(
        description = "List one folder inside an archive in the open VICE project. Use inner paths, not entry indices."
    )]
    async fn archive_list(
        &self,
        Parameters(args): Parameters<ArchiveListArgs>,
    ) -> Result<Json<ArchivePage>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let archive_path = Path::new(&args.path);
        let archive = self
            .state
            .archive(&project, archive_path)
            .map_err(archive_tool_error)?;
        let inner = normalize_inner(args.inner_path.as_deref())?;
        let directory = find_archive_entry(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
        if !archive.entries[directory].is_dir() {
            return Err(tool_error(format!("not an archive folder: {inner}")));
        }
        let prefix = if inner.is_empty() {
            String::new()
        } else {
            format!("{inner}/")
        };
        let children = crate::rpf::sorted_children(&archive, directory);
        let total = children.len();
        let cursor = args.cursor.unwrap_or(0) as usize;
        let limit = args.limit.unwrap_or(200).min(MAX_LIST_ENTRIES) as usize;
        let entries = children
            .into_iter()
            .skip(cursor)
            .take(limit)
            .map(|index| {
                let entry = &archive.entries[index];
                ArchiveEntrySummary {
                    path: format!("{prefix}{}", entry.name),
                    name: entry.name.clone(),
                    kind: if entry.is_dir() { "directory" } else { "file" }.to_owned(),
                    bytes: entry.size().map(u64::from),
                    unpacked_bytes: entry.unpacked_size().map(u64::from),
                }
            })
            .collect::<Vec<_>>();
        let next = cursor.saturating_add(entries.len());
        Ok(Json(ArchivePage {
            archive: slash_path(archive_path),
            format: crate::rpf::version_label(archive.header.version)
                .unwrap_or("archive")
                .to_owned(),
            game: crate::rpf::version_game(archive.header.version)
                .unwrap_or_default()
                .to_owned(),
            entries,
            next_cursor: (next < total).then_some(next as u32),
            total: total as u32,
        }))
    }

    #[tool(description = "Inspect one file or folder by its inner path inside an archive.")]
    async fn archive_entry_info(
        &self,
        Parameters(args): Parameters<ArchiveEntryArgs>,
    ) -> Result<Json<ArchiveEntryInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let archive_path = Path::new(&args.path);
        let archive = self
            .state
            .archive(&project, archive_path)
            .map_err(archive_tool_error)?;
        let inner = normalize_inner(Some(&args.inner_path))?;
        let index = find_archive_entry(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
        let entry = &archive.entries[index];
        let (encrypted, system_flags, graphics_flags, resource) = match entry.kind {
            crate::rpf::RpfEntryKind::Binary { encrypted, .. } => (encrypted, 0, 0, false),
            crate::rpf::RpfEntryKind::Resource {
                system_flags,
                graphics_flags,
                ..
            } => (false, system_flags, graphics_flags, true),
            crate::rpf::RpfEntryKind::Directory { .. } => (false, 0, 0, false),
        };
        Ok(Json(ArchiveEntryInfo {
            archive: slash_path(archive_path),
            path: inner,
            name: entry.name.clone(),
            kind: if entry.is_dir() {
                "directory"
            } else if resource {
                "resource"
            } else {
                "binary"
            }
            .to_owned(),
            bytes: entry.size().map(u64::from),
            unpacked_bytes: entry.unpacked_size().map(u64::from),
            encrypted,
            system_flags,
            graphics_flags,
        }))
    }

    #[tool(description = "List textures inside a WTD or YTD project file or archive entry.")]
    async fn dictionary_textures(
        &self,
        Parameters(args): Parameters<AssetArgs>,
    ) -> Result<Json<TexturePage>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let (bytes, name) = self.read_asset(&project, &args)?;
        let dictionary = parse_dictionary(&bytes, &name)?;
        let (format, textures) = match dictionary {
            ParsedDictionary::Wtd(dictionary) => (
                "WTD",
                dictionary
                    .textures
                    .iter()
                    .enumerate()
                    .map(|(index, texture)| TextureSummary {
                        index: index as u32,
                        name: texture.name.clone(),
                        width: texture.width,
                        height: texture.height,
                        format: texture.format.name(),
                        levels: texture.levels,
                    })
                    .collect(),
            ),
            ParsedDictionary::Ytd(dictionary) => (
                "YTD",
                dictionary
                    .textures
                    .iter()
                    .enumerate()
                    .map(|(index, texture)| TextureSummary {
                        index: index as u32,
                        name: texture.name.clone(),
                        width: texture.width,
                        height: texture.height,
                        format: texture.format.name(),
                        levels: texture.levels,
                    })
                    .collect(),
            ),
        };
        Ok(Json(TexturePage {
            source: name,
            format: format.to_owned(),
            textures,
        }))
    }

    #[tool(
        description = "Decode one texture from a WTD/YTD dictionary or DDS file and return a PNG preview."
    )]
    async fn texture_preview_png(
        &self,
        Parameters(args): Parameters<TextureArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let (bytes, name) = self.read_asset(&project, &args.asset())?;
        let decoded = if name.to_ascii_lowercase().ends_with(".dds") {
            crate::texture::decode_dds(&bytes, 0)
                .map_err(|reason| tool_error(format!("texture decode failed: {reason}")))?
        } else {
            let dictionary = parse_dictionary(&bytes, &name)?;
            match dictionary {
                ParsedDictionary::Wtd(dictionary) => {
                    let index = select_texture(
                        &dictionary
                            .textures
                            .iter()
                            .map(|texture| texture.name.as_str())
                            .collect::<Vec<_>>(),
                        args.texture.as_deref(),
                    )?;
                    crate::wtd::decode_texture(&dictionary, index)
                }
                ParsedDictionary::Ytd(dictionary) => {
                    let index = select_texture(
                        &dictionary
                            .textures
                            .iter()
                            .map(|texture| texture.name.as_str())
                            .collect::<Vec<_>>(),
                        args.texture.as_deref(),
                    )?;
                    crate::ytd::decode_texture(&dictionary, index)
                }
            }
            .map_err(|reason| tool_error(format!("texture decode failed: {reason}")))?
        };
        let (summary, block) = png_result(&decoded, &name)?;
        Ok(CallToolResult::success(vec![
            ContentBlock::text(summary),
            block,
        ]))
    }

    #[tool(description = "Read WDR/WDD drawable metadata from a project file or archive entry.")]
    async fn drawable_info(
        &self,
        Parameters(args): Parameters<AssetArgs>,
    ) -> Result<Json<DrawableInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let (bytes, name) = self.read_asset(&project, &args)?;
        if name.to_ascii_lowercase().ends_with(".wdd") {
            let dictionary = crate::wdr::parse_dictionary(&bytes)
                .map_err(|error| tool_error(error.to_string()))?;
            let models = dictionary
                .entries
                .iter()
                .map(|entry| entry.drawable.models)
                .sum::<usize>();
            let geometries = dictionary
                .entries
                .iter()
                .map(|entry| entry.drawable.geometries)
                .sum::<usize>();
            return Ok(Json(DrawableInfo {
                kind: "WDD".to_owned(),
                lods: 0,
                models: models as u32,
                shaders: 0,
                textures: Vec::new(),
                geometries: geometries as u32,
                vertices: 0,
                indices: 0,
                faces: 0,
                dictionary_entries: dictionary.entries.len() as u32,
            }));
        }
        let drawable = crate::wdr::parse(&bytes).map_err(|error| tool_error(error.to_string()))?;
        Ok(Json(DrawableInfo {
            kind: "WDR".to_owned(),
            lods: drawable.lods as u32,
            models: drawable.models as u32,
            shaders: drawable.shaders.len() as u32,
            textures: drawable.textures,
            geometries: drawable.geometries as u32,
            vertices: drawable.vertices,
            indices: drawable.indices,
            faces: drawable.faces,
            dictionary_entries: 0,
        }))
    }

    #[tool(description = "Render the highest-detail WDR mesh as a PNG preview.")]
    async fn drawable_preview_png(
        &self,
        Parameters(args): Parameters<AssetArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let (bytes, name) = self.read_asset(&project, &args)?;
        let mesh = crate::wdr::parse_mesh(&bytes).map_err(|error| tool_error(error.to_string()))?;
        if mesh.is_empty() {
            return Err(tool_error("this drawable has no triangle geometry"));
        }
        let image = crate::model_view::render(&mesh, &crate::model_view::OrbitCamera::default());
        let (_, block) = png_result(&image, &name)?;
        Ok(CallToolResult::success(vec![
            ContentBlock::text(format!(
                "{name}: {} vertices, {} triangles",
                mesh.positions.len(),
                mesh.triangles.len()
            )),
            block,
        ]))
    }

    #[tool(
        description = "Replace a UTF-8 project text file after explicit confirmation. Keeps a .vice.bak copy."
    )]
    async fn write_text(
        &self,
        Parameters(args): Parameters<WriteTextArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        project
            .read_asset_range(&path, 0, 0)
            .map_err(io_tool_error)?;
        if let Some(expected) = &args.expected_sha256 {
            let actual = project
                .asset_sha256(&path, || false)
                .map_err(io_tool_error)?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(tool_error(format!(
                    "the file changed: expected {expected}, found {actual}"
                )));
            }
        }
        let backup = backup_project_file(&project, &path)?;
        let mut document = project.open_text(&path).map_err(io_tool_error)?;
        project
            .save_text(&mut document, &args.text)
            .map_err(io_tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(&project, &path, backup)?))
    }

    #[tool(description = "Search project file names or UTF-8 text contents.")]
    async fn search(
        &self,
        Parameters(args): Parameters<SearchArgs>,
    ) -> Result<Json<SearchPage>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let query = args.query.trim();
        if query.is_empty() {
            return Err(tool_error("the search query is empty"));
        }
        let walk = project.walk(|| false).map_err(io_tool_error)?;
        let limit = args.limit.unwrap_or(100).min(MAX_LIST_ENTRIES) as usize;
        let contents = args
            .scope
            .as_deref()
            .is_some_and(|scope| scope.eq_ignore_ascii_case("contents"));
        let mut hits = Vec::new();
        if contents {
            let (content_hits, truncated) =
                crate::search::content_matches(&project, &walk.entries, query, || false);
            for hit in content_hits {
                if let crate::search::SearchHit::Content {
                    path,
                    line,
                    preview,
                    ..
                } = hit
                {
                    hits.push(SearchResult {
                        path: slash_path(&path),
                        kind: "content".to_owned(),
                        line: Some(line as u32),
                        preview: Some(preview),
                    });
                    if hits.len() >= limit {
                        break;
                    }
                }
            }
            let truncated = truncated || hits.len() >= limit;
            return Ok(Json(SearchPage {
                results: hits,
                truncated,
            }));
        }
        let matches = crate::search::matches(&walk.entries, query);
        let truncated = matches.len() > limit;
        for index in matches.into_iter().take(limit) {
            let entry = &walk.entries[index];
            hits.push(SearchResult {
                path: slash_path(&entry.relative),
                kind: match entry.kind {
                    EntryKind::Directory => "directory",
                    EntryKind::File => "file",
                    EntryKind::Link => "link",
                    EntryKind::Unavailable => "unavailable",
                }
                .to_owned(),
                line: None,
                preview: None,
            });
        }
        Ok(Json(SearchPage {
            results: hits,
            truncated,
        }))
    }

    #[tool(
        description = "Rename one project file or folder. Requires write access and confirmation."
    )]
    async fn rename_entry(
        &self,
        Parameters(args): Parameters<RenameEntryArgs>,
    ) -> Result<Json<PathInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let renamed = project
            .rename_entry(&path, &args.new_name)
            .map_err(io_tool_error)?;
        self.mark_dirty();
        Ok(Json(PathInfo {
            path: slash_path(&renamed),
        }))
    }

    #[tool(description = "Create a folder in the project. Requires write access and confirmation.")]
    async fn create_folder(
        &self,
        Parameters(args): Parameters<CreateFolderArgs>,
    ) -> Result<Json<PathInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let parent = safe_relative_allow_root(&args.parent)?;
        let created = project
            .create_folder(&parent, &args.name)
            .map_err(io_tool_error)?;
        self.mark_dirty();
        Ok(Json(PathInfo {
            path: slash_path(&created),
        }))
    }

    #[tool(
        description = "Delete one project file or folder subtree to the Recycle Bin. Requires confirmation."
    )]
    async fn delete_entry(
        &self,
        Parameters(args): Parameters<DeleteEntryArgs>,
    ) -> Result<Json<PathInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let manifest_name = project.manifest_path.file_name();
        if path
            .parent()
            .is_none_or(|parent| parent.as_os_str().is_empty())
            && path.file_name() == manifest_name
        {
            return Err(tool_error("the project manifest cannot be deleted"));
        }
        let target = project.entry_path(&path).map_err(io_tool_error)?;
        crate::shell::recycle_entry(&target).map_err(io_tool_error)?;
        self.mark_dirty();
        Ok(Json(PathInfo {
            path: slash_path(&path),
        }))
    }

    #[tool(
        description = "Extract one archive entry to a new project-relative file. Never overwrites an existing file."
    )]
    async fn archive_extract(
        &self,
        Parameters(args): Parameters<ArchiveExtractArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let destination = safe_relative(&args.destination)?;
        let asset = AssetArgs {
            path: args.path.clone(),
            inner_path: Some(args.inner_path.clone()),
        };
        let (bytes, _) = self.read_asset(&project, &asset)?;
        crate::shell::write_new_project_file(&project, &destination, &bytes).map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(&project, &destination, None)?))
    }

    #[tool(
        description = "Replace one archive entry from a project file. Keeps the previous archive as .vice.bak."
    )]
    async fn archive_replace(
        &self,
        Parameters(args): Parameters<ArchiveReplaceArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let source = safe_relative(&args.source_path)?;
        project
            .read_asset_range(&source, 0, 0)
            .map_err(io_tool_error)?;
        let inner = normalize_inner(Some(&args.inner_path))?;
        let archive = self
            .state
            .archive(&project, &path)
            .map_err(archive_tool_error)?;
        let index = find_archive_entry(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
        let entry = &archive.entries[index];
        if entry.is_dir() {
            return Err(tool_error("a folder cannot be replaced"));
        }
        let last_game = self
            .state
            .last_game
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        crate::shell::replace_archive_from_project_file(
            &project,
            last_game.as_deref(),
            self.state.allow_keys.load(Ordering::Relaxed),
            &path,
            index,
            &entry.name,
            &source,
            &crate::scheduler::CancelToken::default(),
        )
        .map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    #[tool(
        description = "Add a project file to a folder inside an archive. Keeps the previous archive as .vice.bak."
    )]
    async fn archive_add(
        &self,
        Parameters(args): Parameters<ArchiveAddArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let source_path = safe_relative(&args.source_path)?;
        let source_bytes = read_project_file(&project, &source_path)?;
        let archive = self
            .state
            .archive(&project, &path)
            .map_err(archive_tool_error)?;
        let inner = normalize_inner(args.inner_path.as_deref())?;
        let parent = find_archive_entry(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive folder not found: {inner}")))?;
        if !archive.entries[parent].is_dir() {
            return Err(tool_error("the destination is not an archive folder"));
        }
        let name = args.name.clone().unwrap_or_else(|| file_name(&source_path));
        if name.is_empty() {
            return Err(tool_error("the archive entry name is empty"));
        }
        let resource = args.resource.unwrap_or_else(|| {
            source_bytes.starts_with(b"RSC\x05") || source_bytes.starts_with(b"RSC\x07")
        });
        let last_game = self
            .state
            .last_game
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        crate::shell::add_archive_from_project_file(
            &project,
            last_game.as_deref(),
            self.state.allow_keys.load(Ordering::Relaxed),
            &path,
            parent,
            &name,
            &source_path,
            resource,
            &crate::scheduler::CancelToken::default(),
        )
        .map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    #[tool(
        description = "Delete one archive file or folder subtree. Keeps the previous archive as .vice.bak."
    )]
    async fn archive_delete(
        &self,
        Parameters(args): Parameters<ArchiveDeleteArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let inner = normalize_inner(Some(&args.inner_path))?;
        let archive = self
            .state
            .archive(&project, &path)
            .map_err(archive_tool_error)?;
        let index = find_archive_entry(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
        if index == 0 {
            return Err(tool_error("the archive root cannot be deleted"));
        }
        let name = archive.entries[index].name.clone();
        let last_game = self
            .state
            .last_game
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        crate::shell::delete_archive_from_project(
            &project,
            last_game.as_deref(),
            self.state.allow_keys.load(Ordering::Relaxed),
            &path,
            index,
            &name,
            &crate::scheduler::CancelToken::default(),
        )
        .map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    #[tool(
        description = "Replace a texture in a project WTD/YTD from a project DDS file. Keeps a .vice.bak copy."
    )]
    async fn texture_replace(
        &self,
        Parameters(args): Parameters<TextureReplaceArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        if args.inner_path.is_some() {
            return Err(tool_error(
                "writing inside archive dictionaries is not supported yet",
            ));
        }
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let bytes = read_project_file(&project, &path)?;
        let is_wtd = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"));
        let (rebuilt, backup) = match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref()
        {
            Some("wtd") => {
                let dictionary = crate::wtd::parse(&bytes)
                    .map_err(|error| tool_error(format!("WTD parse failed: {error}")))?;
                let index = select_texture(
                    &dictionary
                        .textures
                        .iter()
                        .map(|texture| texture.name.as_str())
                        .collect::<Vec<_>>(),
                    args.texture.as_deref(),
                )?;
                let dds = read_dds_from_project(&project, &args.dds_path)?;
                (
                    dictionary
                        .replace_with_dds(index, &dds)
                        .map_err(tool_error)?,
                    Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
                )
            }
            Some("ytd") => {
                let dictionary = crate::ytd::parse(&bytes)
                    .map_err(|error| tool_error(format!("YTD parse failed: {error}")))?;
                let index = select_texture(
                    &dictionary
                        .textures
                        .iter()
                        .map(|texture| texture.name.as_str())
                        .collect::<Vec<_>>(),
                    args.texture.as_deref(),
                )?;
                let dds = read_dds_from_project(&project, &args.dds_path)?;
                (
                    dictionary
                        .replace_with_dds(index, &dds)
                        .map_err(tool_error)?,
                    Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
                )
            }
            _ => return Err(tool_error("the target is not a WTD or YTD dictionary")),
        };
        crate::shell::write_dictionary_file(&project, &path, &rebuilt, is_wtd)
            .map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(&project, &path, backup)?))
    }

    #[tool(description = "Add one DDS texture to a project WTD/YTD. Keeps a .vice.bak copy.")]
    async fn texture_add(
        &self,
        Parameters(args): Parameters<TextureAddArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let bytes = read_project_file(&project, &path)?;
        let dds = read_dds_from_project(&project, &args.dds_path)?;
        let name = args.name.clone().or_else(|| {
            Path::new(&args.dds_path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        });
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Err(tool_error("a texture name is required"));
        };
        let (rebuilt, is_wtd) = match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref()
        {
            Some("wtd") => {
                let dictionary = crate::wtd::parse(&bytes)
                    .map_err(|error| tool_error(format!("WTD parse failed: {error}")))?;
                (
                    dictionary
                        .add_textures_from_dds(&[(name, dds)])
                        .map_err(tool_error)?,
                    true,
                )
            }
            Some("ytd") => {
                let dictionary = crate::ytd::parse(&bytes)
                    .map_err(|error| tool_error(format!("YTD parse failed: {error}")))?;
                (
                    dictionary
                        .add_textures_from_dds(&[(name, dds)])
                        .map_err(tool_error)?,
                    false,
                )
            }
            _ => return Err(tool_error("the target is not a WTD or YTD dictionary")),
        };
        crate::shell::write_dictionary_file(&project, &path, &rebuilt, is_wtd)
            .map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    #[tool(description = "Rename a texture in a project WTD dictionary. Keeps a .vice.bak copy.")]
    async fn texture_rename(
        &self,
        Parameters(args): Parameters<TextureRenameArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"))
        {
            return Err(tool_error("YTD texture rename is not supported yet"));
        }
        let bytes = read_project_file(&project, &path)?;
        let dictionary = crate::wtd::parse(&bytes)
            .map_err(|error| tool_error(format!("WTD parse failed: {error}")))?;
        let index = select_texture(
            &dictionary
                .textures
                .iter()
                .map(|texture| texture.name.as_str())
                .collect::<Vec<_>>(),
            Some(&args.texture),
        )?;
        let rebuilt = dictionary
            .rename_texture(index, &args.new_name)
            .map_err(tool_error)?;
        crate::shell::write_dictionary_file(&project, &path, &rebuilt, true).map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    #[tool(description = "Delete a texture from a project WTD dictionary. Keeps a .vice.bak copy.")]
    async fn texture_delete(
        &self,
        Parameters(args): Parameters<TextureDeleteArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"))
        {
            return Err(tool_error("YTD texture deletion is not supported yet"));
        }
        let bytes = read_project_file(&project, &path)?;
        let dictionary = crate::wtd::parse(&bytes)
            .map_err(|error| tool_error(format!("WTD parse failed: {error}")))?;
        let index = select_texture(
            &dictionary
                .textures
                .iter()
                .map(|texture| texture.name.as_str())
                .collect::<Vec<_>>(),
            Some(&args.texture),
        )?;
        let rebuilt = dictionary.delete_texture(index).map_err(tool_error)?;
        crate::shell::write_dictionary_file(&project, &path, &rebuilt, true).map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?))
    }

    fn read_asset(
        &self,
        project: &Project,
        args: &AssetArgs,
    ) -> Result<(Vec<u8>, String), CallToolResult> {
        let path = Path::new(&args.path);
        if let Some(inner) = &args.inner_path {
            let inner = normalize_inner(Some(inner))?;
            let archive = self
                .state
                .archive(project, path)
                .map_err(archive_tool_error)?;
            let index = find_archive_entry(&archive, &inner)
                .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
            let entry = &archive.entries[index];
            let spec = entry
                .extract_spec()
                .ok_or_else(|| tool_error("the selected archive path is a folder"))?;
            if spec.encrypted {
                return Err(tool_error("encrypted archive entries cannot be read"));
            }
            if u64::from(spec.stored_size) > MAX_ASSET_BYTES
                || u64::from(spec.output_size) > MAX_ASSET_BYTES
            {
                return Err(tool_error("the archive entry is too large"));
            }
            let range = project
                .read_asset_range(path, spec.offset, spec.stored_size as usize)
                .map_err(io_tool_error)?;
            if range.bytes.len() < spec.stored_size as usize {
                return Err(tool_error("the archive entry is incomplete"));
            }
            let bytes = crate::rpf::prepare_extracted(&spec, &range.bytes, archive.header.version)
                .map_err(tool_error)?;
            Ok((bytes, inner))
        } else {
            let probe = project
                .read_asset_range(path, 0, 0)
                .map_err(io_tool_error)?;
            if probe.len > MAX_ASSET_BYTES {
                return Err(tool_error("the file is too large"));
            }
            let range = project
                .read_asset_range(path, 0, probe.len as usize)
                .map_err(io_tool_error)?;
            Ok((range.bytes, slash_path(path)))
        }
    }

    fn project(&self) -> Option<Project> {
        self.state.project()
    }

    fn mark_dirty(&self) {
        self.state.dirty.store(true, Ordering::Relaxed);
    }

    fn require_write(&self, confirm: bool) -> Result<(), CallToolResult> {
        if !self.state.writes.load(Ordering::Relaxed) {
            return Err(tool_error(
                "Agent write access is disabled. Enable it for this VICE session in Settings first.",
            ));
        }
        if !confirm {
            return Err(tool_error(
                "This write requires confirm: true after the user approves it.",
            ));
        }
        Ok(())
    }
}

fn no_project() -> CallToolResult {
    tool_error("No project is open in VICE. Open a project in VICE and try again.")
}

impl ServerHandler for IjmServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_skills_with_directory_read()
                .build(),
        )
        .with_instructions(
            "IJM is the agent bridge inside a running VICE instance. Tools operate only on the project currently open in VICE. All paths are project-relative. Call project_info first.",
        )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: self.tools.list_all(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.tools
            .call(ToolCallContext::new(self, request, context))
            .await
    }

    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, ErrorData> {
        Ok(self.skills.list_skills())
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, ErrorData> {
        self.skills.get_skill(&request.uri)
    }

    async fn read_resource_directory(
        &self,
        request: ReadResourceDirectoryRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceDirectoryResult, ErrorData> {
        self.skills.read_resource_directory(&request.uri)
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(self.skills.resources()))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.skills
            .read_resource(&request.uri)
            .map(Into::into)
            .ok_or_else(|| ErrorData::resource_not_found(request.uri, None))
    }
}

#[derive(Debug, Serialize, JsonSchema)]
struct ProjectInfo {
    name: String,
    game: String,
    manifest: String,
    write_access: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct EntryInfo {
    path: String,
    kind: String,
    bytes: Option<u64>,
    modified_unix: Option<u64>,
    error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct EntryPage {
    entries: Vec<EntryInfo>,
    next_cursor: Option<u32>,
    total: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
struct TextPage {
    path: String,
    start_line: u32,
    line_count: u32,
    total_lines: u32,
    next_line: Option<u32>,
    text: String,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ChecksumInfo {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, JsonSchema)]
struct FileInfo {
    path: String,
    bytes: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ListEntriesArgs {
    /// Project-relative folder. Omit for the project root.
    path: Option<String>,
    /// Maximum entries to return; capped at 500.
    limit: Option<u32>,
    /// Offset returned by a previous page.
    cursor: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ReadTextArgs {
    /// Project-relative file path.
    path: String,
    /// Zero-based first line.
    start_line: Option<u32>,
    /// Maximum lines to return; capped at 2000.
    line_count: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PathArgs {
    /// Project-relative file path.
    path: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
struct AssetArgs {
    /// Project-relative file path, or an archive path when inner_path is set.
    path: String,
    /// Inner path inside the archive. Omit for a project file.
    inner_path: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureArgs {
    /// Project-relative dictionary or DDS path.
    path: String,
    /// Inner path inside an archive. Omit for a project file.
    inner_path: Option<String>,
    /// Texture name or zero-based index. Omit for the first texture.
    texture: Option<String>,
}

impl TextureArgs {
    fn asset(&self) -> AssetArgs {
        AssetArgs {
            path: self.path.clone(),
            inner_path: self.inner_path.clone(),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveListArgs {
    /// Project-relative archive path.
    path: String,
    /// Inner folder path; omit for the archive root.
    inner_path: Option<String>,
    limit: Option<u32>,
    cursor: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveEntryArgs {
    /// Project-relative archive path.
    path: String,
    /// File or folder path inside the archive.
    inner_path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SearchArgs {
    /// Name or text query.
    query: String,
    /// `files` (default) or `contents`.
    scope: Option<String>,
    /// Maximum results; capped at 500.
    limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct SearchResult {
    path: String,
    kind: String,
    line: Option<u32>,
    preview: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct SearchPage {
    results: Vec<SearchResult>,
    truncated: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenameEntryArgs {
    /// Project-relative file or folder.
    path: String,
    /// New name without slashes.
    new_name: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CreateFolderArgs {
    /// Project-relative parent folder; empty for the root.
    parent: String,
    /// New folder name.
    name: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DeleteEntryArgs {
    /// Project-relative file or folder.
    path: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct PathInfo {
    path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct WriteTextArgs {
    /// Project-relative text file path.
    path: String,
    /// Complete replacement UTF-8 text.
    text: String,
    /// Optional current SHA-256; the write is refused if it no longer matches.
    expected_sha256: Option<String>,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveExtractArgs {
    /// Project-relative archive path.
    path: String,
    /// File path inside the archive.
    inner_path: String,
    /// New project-relative destination file.
    destination: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveReplaceArgs {
    /// Project-relative archive path.
    path: String,
    /// File path inside the archive.
    inner_path: String,
    /// Project-relative replacement file.
    source_path: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveAddArgs {
    /// Project-relative archive path.
    path: String,
    /// Destination folder inside the archive; omit for the root.
    inner_path: Option<String>,
    /// Project-relative source file.
    source_path: String,
    /// Optional entry name; defaults to the source file name.
    name: Option<String>,
    /// Force resource or binary storage; defaults to detecting RSC5/RSC7 bytes.
    resource: Option<bool>,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveDeleteArgs {
    /// Project-relative archive path.
    path: String,
    /// File or folder path inside the archive.
    inner_path: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureReplaceArgs {
    /// Project-relative WTD/YTD file.
    path: String,
    /// Archive inner path. Archive texture writes are not supported yet.
    inner_path: Option<String>,
    /// Texture name or index.
    texture: Option<String>,
    /// Project-relative source DDS.
    dds_path: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureAddArgs {
    /// Project-relative WTD/YTD file.
    path: String,
    /// Project-relative source DDS.
    dds_path: String,
    /// Optional texture name; defaults to the DDS file stem.
    name: Option<String>,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureRenameArgs {
    /// Project-relative WTD file.
    path: String,
    /// Current texture name or index.
    texture: String,
    /// New texture name.
    new_name: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureDeleteArgs {
    /// Project-relative WTD file.
    path: String,
    /// Texture name or index.
    texture: String,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct WriteInfo {
    path: String,
    backup: Option<String>,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ArchiveEntrySummary {
    path: String,
    name: String,
    kind: String,
    bytes: Option<u64>,
    unpacked_bytes: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ArchivePage {
    archive: String,
    format: String,
    game: String,
    entries: Vec<ArchiveEntrySummary>,
    next_cursor: Option<u32>,
    total: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ArchiveEntryInfo {
    archive: String,
    path: String,
    name: String,
    kind: String,
    bytes: Option<u64>,
    unpacked_bytes: Option<u64>,
    encrypted: bool,
    system_flags: u32,
    graphics_flags: u32,
}

#[derive(Debug, Serialize, JsonSchema)]
struct TextureSummary {
    index: u32,
    name: String,
    width: u16,
    height: u16,
    format: String,
    levels: u8,
}

#[derive(Debug, Serialize, JsonSchema)]
struct TexturePage {
    source: String,
    format: String,
    textures: Vec<TextureSummary>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct DrawableInfo {
    kind: String,
    lods: u32,
    models: u32,
    shaders: u32,
    textures: Vec<String>,
    geometries: u32,
    vertices: u64,
    indices: u64,
    faces: u64,
    dictionary_entries: u32,
}

enum ParsedDictionary {
    Wtd(crate::wtd::WtdDictionary),
    Ytd(crate::ytd::YtdDictionary),
}

fn parse_dictionary(bytes: &[u8], name: &str) -> Result<ParsedDictionary, CallToolResult> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".wtd") {
        return crate::wtd::parse(bytes)
            .map(ParsedDictionary::Wtd)
            .map_err(|error| tool_error(format!("WTD parse failed: {error}")));
    }
    if lower.ends_with(".ytd") {
        return crate::ytd::parse(bytes)
            .map(ParsedDictionary::Ytd)
            .map_err(|error| tool_error(format!("YTD parse failed: {error}")));
    }
    match crate::wtd::parse(bytes) {
        Ok(dictionary) => Ok(ParsedDictionary::Wtd(dictionary)),
        Err(wtd_error) => {
            crate::ytd::parse(bytes)
                .map(ParsedDictionary::Ytd)
                .map_err(|ytd_error| {
                    tool_error(format!(
                        "not a WTD or YTD dictionary (WTD: {wtd_error}; YTD: {ytd_error})"
                    ))
                })
        }
    }
}

fn select_texture(names: &[&str], selector: Option<&str>) -> Result<usize, CallToolResult> {
    if names.is_empty() {
        return Err(tool_error("the texture dictionary is empty"));
    }
    let Some(selector) = selector else {
        return Ok(0);
    };
    if let Ok(index) = selector.parse::<usize>()
        && index < names.len()
    {
        return Ok(index);
    }
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(selector))
        .ok_or_else(|| tool_error(format!("texture not found: {selector}")))
}

fn png_result(
    decoded: &crate::texture::DecodedTexture,
    name: &str,
) -> Result<(String, ContentBlock), CallToolResult> {
    let mut rgba = Vec::with_capacity(decoded.pixels.len());
    for pixel in decoded.pixels.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            &rgba,
            decoded.width,
            decoded.height,
            ExtendedColorType::Rgba8,
        )
        .map_err(|error| tool_error(format!("could not encode the PNG preview: {error}")))?;
    Ok((
        format!("{name}: {}×{}", decoded.width, decoded.height),
        ContentBlock::image(BASE64.encode(png), "image/png"),
    ))
}

fn normalize_inner(value: Option<&str>) -> Result<String, CallToolResult> {
    let value = value.unwrap_or("").replace('\\', "/");
    let trimmed = value.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(tool_error("the archive inner path is invalid"));
    }
    Ok(trimmed.to_owned())
}

fn find_archive_entry(archive: &crate::rpf::RpfArchive, target: &str) -> Option<usize> {
    if target.is_empty() {
        return Some(0);
    }
    fn walk(
        archive: &crate::rpf::RpfArchive,
        directory: usize,
        prefix: &str,
        target: &str,
    ) -> Option<usize> {
        for child in crate::rpf::sorted_children(archive, directory) {
            let entry = &archive.entries[child];
            let path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            if path.eq_ignore_ascii_case(target) {
                return Some(child);
            }
            if entry.is_dir()
                && target.len() > path.len()
                && target[..path.len()].eq_ignore_ascii_case(&path)
                && let Some(found) = walk(archive, child, &path, target)
            {
                return Some(found);
            }
        }
        None
    }
    walk(archive, 0, "", target)
}

fn archive_tool_error(error: crate::shell::RpfLoadError) -> CallToolResult {
    match error {
        crate::shell::RpfLoadError::Read(error) => tool_error(error.to_string()),
        crate::shell::RpfLoadError::TooLarge => tool_error("the archive is too large"),
        crate::shell::RpfLoadError::NoKey => {
            tool_error("no local archive key is available for this archive")
        }
        crate::shell::RpfLoadError::Parse(error) => tool_error(error.to_string()),
    }
}

fn safe_relative(value: &str) -> Result<PathBuf, CallToolResult> {
    let path = Path::new(value);
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(tool_error("a project-relative path is required"));
    }
    if !path
        .components()
        .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(tool_error("the path is invalid or escapes the project"));
    }
    Ok(path.to_owned())
}

fn safe_relative_allow_root(value: &str) -> Result<PathBuf, CallToolResult> {
    if value.trim_matches('/').is_empty() {
        return Ok(PathBuf::new());
    }
    safe_relative(value)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_project_file(project: &Project, path: &Path) -> Result<Vec<u8>, CallToolResult> {
    let probe = project
        .read_asset_range(path, 0, 0)
        .map_err(io_tool_error)?;
    if probe.len > MAX_ASSET_BYTES {
        return Err(tool_error("the file is too large"));
    }
    project
        .read_asset_range(path, 0, probe.len as usize)
        .map(|range| range.bytes)
        .map_err(io_tool_error)
}

fn read_dds_from_project(
    project: &Project,
    path: &str,
) -> Result<crate::texture::DdsTexture, CallToolResult> {
    let path = safe_relative(path)?;
    let bytes = read_project_file(project, &path)?;
    crate::texture::parse_dds_texture(&bytes).map_err(tool_error)
}

fn backup_project_file(
    project: &Project,
    relative: &Path,
) -> Result<Option<PathBuf>, CallToolResult> {
    let target = project.root.join(relative);
    let metadata = target
        .symlink_metadata()
        .map_err(|error| tool_error(error.to_string()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(tool_error("the target is not a regular project file"));
    }
    let backup = target.with_file_name(format!("{}.vice.bak", file_name(relative)));
    if backup.exists() {
        std::fs::remove_file(&backup).map_err(|error| tool_error(error.to_string()))?;
    }
    std::fs::copy(&target, &backup).map_err(|error| tool_error(error.to_string()))?;
    Ok(Some(relative.with_file_name(format!(
        "{}.vice.bak",
        file_name(relative)
    ))))
}

fn write_info(
    project: &Project,
    relative: &Path,
    backup: Option<PathBuf>,
) -> Result<WriteInfo, CallToolResult> {
    let range = project
        .read_asset_range(relative, 0, 0)
        .map_err(io_tool_error)?;
    let sha256 = project
        .asset_sha256(relative, || false)
        .map_err(io_tool_error)?;
    Ok(WriteInfo {
        path: slash_path(relative),
        backup: backup.map(|backup| slash_path(&backup)),
        bytes: range.len,
        sha256,
    })
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn io_tool_error(error: std::io::Error) -> CallToolResult {
    tool_error(error.to_string())
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };
    use vice_core::Game;

    const META: &str = "\"_meta\":{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientInfo\":{\"name\":\"ijm-test\",\"version\":\"1\"},\"io.modelcontextprotocol/clientCapabilities\":{}}";

    fn post(
        endpoint: &str,
        token: Option<&str>,
        origin: Option<&str>,
        method: &str,
        name: Option<&str>,
        body: &str,
    ) -> (u16, String) {
        let authority = endpoint
            .strip_prefix("http://")
            .and_then(|rest| rest.strip_suffix("/mcp"))
            .expect("an IJM endpoint");
        let mut stream = TcpStream::connect(authority).expect("connect to IJM");
        let mut request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n"
        );
        if let Some(token) = token {
            request.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if let Some(origin) = origin {
            request.push_str(&format!("Origin: {origin}\r\n"));
        }
        if let Some(name) = name {
            request.push_str(&format!("Mcp-Name: {name}\r\n"));
        }
        request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let response = String::from_utf8_lossy(&response).into_owned();
        let (headers, body) = response.split_once("\r\n\r\n").expect("an HTTP response");
        let status = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|status| status.parse().ok())
            .expect("an HTTP status");
        (status, body.to_owned())
    }

    fn call(
        endpoint: &str,
        token: &str,
        method: &str,
        name: Option<&str>,
        arguments: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": {
                "name": name,
                "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientInfo": {"name": "ijm-test", "version": "1"},
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        });
        let body = serde_json::to_string(&body).unwrap();
        let (status, body) = post(endpoint, Some(token), None, method, name, &body);
        let value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        (status, value)
    }

    fn list_body() -> String {
        format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{{{META}}}}}")
    }

    #[test]
    fn serves_project_tools_and_rejects_bad_auth() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("notes.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::create_dir(project.root.join("sub")).unwrap();
        std::fs::write(project.root.join("sub").join("blob.bin"), b"blob").unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, body) = post(
            &endpoint,
            Some(&token),
            None,
            "tools/list",
            None,
            &list_body(),
        );
        assert_eq!(status, 200, "{body}");
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        let names = value["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        for name in [
            "project_info",
            "list_entries",
            "read_text",
            "checksum",
            "file_info",
        ] {
            assert!(names.contains(&name), "{name} missing from {names:?}");
        }

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("project_info"),
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["name"], "demo");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("list_entries"),
            serde_json::json!({"path": "", "limit": 10}),
        );
        assert_eq!(status, 200, "{value}");
        let entries = value["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap();
        assert!(entries.iter().any(|entry| entry["path"] == "notes.txt"));
        assert!(entries.iter().any(|entry| entry["path"] == "sub"));

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("read_text"),
            serde_json::json!({"path": "notes.txt", "start_line": 1, "line_count": 1}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["text"], "two");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("checksum"),
            serde_json::json!({"path": "notes.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(
            value["result"]["structuredContent"]["sha256"],
            "b6285c57e8797db5d4c51c80d6f11938afda9b11c6a003549709189e9b4b92a2"
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "skills/list",
            None,
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["skills"][0]["frontmatter"]["name"], "ijm");

        let (status, _) = post(
            &endpoint,
            Some("wrong"),
            None,
            "tools/list",
            None,
            &list_body(),
        );
        assert_eq!(status, 401);
        let (status, _) = post(
            &endpoint,
            Some(&token),
            Some("https://evil.example"),
            "tools/list",
            None,
            &list_body(),
        );
        assert_eq!(status, 403);
    }

    #[test]
    fn serves_archive_texture_and_drawable_tools() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(
            project.root.join("pack.rpf"),
            crate::rpf::tests::sample_rpf2_with_data(),
        )
        .unwrap();
        std::fs::write(
            project.root.join("model.wdr"),
            crate::wdr::tests::sample_wdr(),
        )
        .unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_list"),
            serde_json::json!({"path": "pack.rpf"}),
        );
        assert_eq!(status, 200, "{value}");
        let entries = value["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap();
        assert!(entries.iter().any(|entry| entry["path"] == "tex.wtd"));
        assert!(entries.iter().any(|entry| entry["path"] == "hello.txt"));

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_entry_info"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "tex.wtd"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["kind"], "resource");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("dictionary_textures"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "tex.wtd"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["format"], "WTD");
        let texture = &value["result"]["structuredContent"]["textures"][0];
        assert!(texture["width"].as_u64().unwrap() > 0);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_preview_png"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "tex.wtd"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["content"][1]["type"], "image");
        assert!(
            value["result"]["content"][1]["data"]
                .as_str()
                .unwrap()
                .len()
                > 100
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("drawable_info"),
            serde_json::json!({"path": "model.wdr"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["kind"], "WDR");
        assert_eq!(value["result"]["structuredContent"]["vertices"], 4);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("drawable_preview_png"),
            serde_json::json!({"path": "model.wdr"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["content"][1]["type"], "image");
        assert!(
            value["result"]["content"][1]["data"]
                .as_str()
                .unwrap()
                .len()
                > 100
        );
    }

    #[test]
    fn serves_guarded_write_tools_with_backups() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "before\n").unwrap();
        std::fs::write(
            project.root.join("wall.wtd"),
            crate::wtd::tests::sample_wtd(),
        )
        .unwrap();
        std::fs::write(project.root.join("wall.dds"), crate::texture::sample_dxt1()).unwrap();
        std::fs::write(
            project.root.join("pack.rpf"),
            crate::rpf::tests::sample_rpf2_with_data(),
        )
        .unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "after\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "after\n"
        );
        assert!(project.root.join("note.txt.vice.bak").is_file());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("search"),
            serde_json::json!({"query": "note"}),
        );
        assert_eq!(status, 200, "{value}");
        assert!(
            value["result"]["structuredContent"]["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|hit| hit["path"] == "note.txt")
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("create_folder"),
            serde_json::json!({"parent": "", "name": "newdir", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert!(project.root.join("newdir").is_dir());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("rename_entry"),
            serde_json::json!({"path": "newdir", "new_name": "renamed-dir", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert!(project.root.join("renamed-dir").is_dir());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_replace"),
            serde_json::json!({
                "path": "wall.wtd",
                "texture": "wall",
                "dds_path": "wall.dds",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert!(project.root.join("wall.wtd.vice.bak").is_file());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_add"),
            serde_json::json!({
                "path": "wall.wtd",
                "dds_path": "wall.dds",
                "name": "extra",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("dictionary_textures"),
            serde_json::json!({"path": "wall.wtd"}),
        );
        assert_eq!(status, 200, "{value}");
        let textures = value["result"]["structuredContent"]["textures"]
            .as_array()
            .unwrap();
        assert_eq!(textures.len(), 2);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_rename"),
            serde_json::json!({
                "path": "wall.wtd",
                "texture": "extra",
                "new_name": "renamed",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_delete"),
            serde_json::json!({
                "path": "wall.wtd",
                "texture": "renamed",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_extract"),
            serde_json::json!({
                "path": "pack.rpf",
                "inner_path": "hello.txt",
                "destination": "extracted.txt",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(
            std::fs::read(project.root.join("extracted.txt")).unwrap(),
            b"hello"
        );

        std::fs::write(project.root.join("replacement.txt"), b"bye").unwrap();
        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_replace"),
            serde_json::json!({
                "path": "pack.rpf",
                "inner_path": "hello.txt",
                "source_path": "replacement.txt",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert!(project.root.join("pack.rpf.vice.bak").is_file());
        let archive = crate::rpf::parse_any_file(&project.root.join("pack.rpf")).unwrap();
        let entry = archive
            .entries
            .iter()
            .find(|entry| entry.name == "hello.txt")
            .expect("the replaced entry");
        let spec = entry.extract_spec().unwrap();
        let stored = project
            .read_asset_range(
                Path::new("pack.rpf"),
                spec.offset,
                spec.stored_size as usize,
            )
            .unwrap();
        let bytes =
            crate::rpf::prepare_extracted(&spec, &stored.bytes, archive.header.version).unwrap();
        assert_eq!(bytes, b"bye");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_add"),
            serde_json::json!({
                "path": "pack.rpf",
                "source_path": "replacement.txt",
                "name": "added.txt",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        let archive = crate::rpf::parse_any_file(&project.root.join("pack.rpf")).unwrap();
        assert!(
            archive
                .entries
                .iter()
                .any(|entry| entry.name == "added.txt")
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_delete"),
            serde_json::json!({
                "path": "pack.rpf",
                "inner_path": "hello.txt",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        let archive = crate::rpf::parse_any_file(&project.root.join("pack.rpf")).unwrap();
        assert!(
            !archive
                .entries
                .iter()
                .any(|entry| entry.name == "hello.txt")
        );
    }

    #[test]
    fn write_tools_refuse_until_the_session_allows_writes() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "before\n").unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        let (status, value) = call(
            host.endpoint(),
            host.token(),
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "after\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "before\n"
        );
    }

    #[test]
    fn covers_error_paths_and_project_file_tools() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "needle\n").unwrap();
        std::fs::write(
            project.root.join("model.wdd"),
            crate::wdr::tests::sample_wdd(),
        )
        .unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("search"),
            serde_json::json!({"query": "needle", "scope": "contents"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(
            value["result"]["structuredContent"]["results"][0]["kind"],
            "content"
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "changed", "confirm": false}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({
                "path": "note.txt",
                "text": "changed",
                "expected_sha256": "0000",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("delete_entry"),
            serde_json::json!({"path": "project.VICEPF", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(project.root.join("project.VICEPF").is_file());

        for (tool, arguments) in [
            ("file_info", serde_json::json!({"path": "missing.txt"})),
            ("list_entries", serde_json::json!({"path": "../"})),
            ("archive_list", serde_json::json!({"path": "missing.rpf"})),
            (
                "archive_entry_info",
                serde_json::json!({"path": "model.wdd", "inner_path": "x"}),
            ),
            (
                "dictionary_textures",
                serde_json::json!({"path": "model.wdd"}),
            ),
            (
                "texture_preview_png",
                serde_json::json!({"path": "note.txt", "texture": "missing"}),
            ),
            (
                "drawable_preview_png",
                serde_json::json!({"path": "model.wdd"}),
            ),
        ] {
            let (status, value) = call(&endpoint, &token, "tools/call", Some(tool), arguments);
            assert_eq!(status, 200, "{tool}: {value}");
            assert_eq!(value["result"]["isError"], true, "{tool}: {value}");
        }

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("drawable_info"),
            serde_json::json!({"path": "model.wdd"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["kind"], "WDD");
        assert_eq!(
            value["result"]["structuredContent"]["dictionary_entries"],
            1
        );
    }

    #[test]
    fn rejects_tools_without_an_open_project() {
        let host = IjmHost::start(0, None).expect("start IJM");
        let (status, value) = call(
            host.endpoint(),
            host.token(),
            "tools/call",
            Some("project_info"),
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
    }

    #[test]
    fn tokens_compare_in_constant_time() {
        assert!(constant_time_eq(b"same", b"same"));
        assert!(!constant_time_eq(b"same", b"diff"));
        assert!(!constant_time_eq(b"same", b"same-longer"));
    }
}
