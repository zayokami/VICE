//! IJM (Interstellar Joystick Machine): the agent bridge hosted by a running
//! VICE process. The server is loopback-only, authenticated with a per-session
//! bearer token, and scoped to the project currently open in VICE.

// rmcp's CallToolResult is large, but these helpers return it only as a
// terminal tool error value, never in a hot loop.
#![allow(clippy::result_large_err)]

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant, SystemTime},
};

use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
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
const MAX_FOLDER_FILES: u32 = 1_000;
const MAX_FOLDER_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FOLDER_LIST: usize = 100;
const MAX_CONCURRENT_CALLS: usize = 4;
const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const RATE_BURST: u32 = 60;
const RATE_PER_SECOND: f64 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IjmPreviewKind {
    Texture,
    Model,
}

/// A pending request to show a project file or archive entry in the VICE UI.
#[derive(Clone, Debug)]
pub struct IjmReveal {
    pub path: PathBuf,
    pub inner: Option<String>,
    pub is_dir: bool,
    pub preview: Option<IjmPreviewKind>,
    /// DDS metadata when previewing an archive texture entry.
    pub texture_info: Option<crate::texture::DdsInfo>,
}

/// One finished agent tool call. Arguments are deliberately not recorded.
#[derive(Clone, Debug)]
pub struct IjmActivity {
    pub at: SystemTime,
    pub tool: String,
    /// Project-relative path, with an inner archive path or texture name when
    /// the call supplied one.
    pub target: Option<String>,
    /// Backup created by a write, when the tool returned one.
    pub backup: Option<String>,
    /// Digest of the result, when the tool returned one.
    pub sha256: Option<String>,
    pub ok: bool,
    pub millis: u128,
}

/// The running IJM listener. Drop stops the listener and joins its thread.
pub struct IjmHost {
    state: Arc<IjmState>,
    shutdown: CancellationToken,
    thread: Option<std::thread::JoinHandle<()>>,
    endpoint: String,
    token: String,
}

impl IjmHost {
    #[cfg(test)]
    pub fn start(port: u16, project: Option<Project>) -> Result<Self, String> {
        Self::start_with_locks(port, project, Arc::new(Mutex::new(HashSet::new())), None)
    }

    pub(crate) fn start_with_locks(
        port: u16,
        project: Option<Project>,
        locks: Arc<Mutex<HashSet<PathBuf>>>,
        token: Option<String>,
    ) -> Result<Self, String> {
        let token = token.unwrap_or_else(new_token);
        let state = Arc::new(IjmState {
            project: RwLock::new(project),
            token: RwLock::new(token.clone()),
            keys: Mutex::new(crate::shell::KeyCache::default()),
            allow_keys: AtomicBool::new(false),
            writes: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            locks,
            last_game: RwLock::new(None),
            activity: Mutex::new(VecDeque::new()),
            activity_dirty: AtomicBool::new(false),
            reads: Mutex::new(HashMap::new()),
            reveal: Mutex::new(None),
            started: Instant::now(),
            calls: tokio::sync::Semaphore::new(MAX_CONCURRENT_CALLS),
            rate: Mutex::new(RateLimiter::new(Instant::now())),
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

    /// Replaces the live bearer token. The caller persists it first and must
    /// tell connected clients to reconnect with the new value.
    pub fn set_token(&mut self, token: String) {
        *self
            .state
            .token
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = token.clone();
        self.token = token;
    }

    pub fn set_project(&self, project: Option<Project>) {
        *self
            .state
            .project
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = project;
        // Read stamps belong to the project they came from.
        self.state
            .reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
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

    pub fn activity(&self) -> Vec<IjmActivity> {
        self.state
            .activity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub fn take_activity_dirty(&self) -> bool {
        self.state.activity_dirty.swap(false, Ordering::Relaxed)
    }

    pub fn take_reveal(&self) -> Option<IjmReveal> {
        self.state
            .reveal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    /// Restores a project file from the given project-relative `.vice.bak`
    /// path. Used by the Settings activity list, so it does not require the
    /// agent write policy; the user made the request directly.
    pub fn restore_change(&self, backup: &str) -> Result<(), String> {
        let project = self
            .state
            .project()
            .ok_or_else(|| "no project is open in VICE".to_owned())?;
        let backup_path = Path::new(backup.trim_start_matches('/'));
        let name = backup_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "the backup path is invalid".to_owned())?;
        let original = name
            .strip_suffix(".vice.bak")
            .ok_or_else(|| "not a .vice.bak path".to_owned())?;
        let path = backup_path.with_file_name(original);
        let path = safe_relative(&slash_path(&path))
            .map_err(|_| "the backup path is invalid".to_owned())?;
        let _guard = self
            .state
            .lock_archive(project.root.join(&path))
            .map_err(|_| "the file is busy".to_owned())?;
        let info = restore_project_file(&project, &path)?;
        self.state.record_read(&path, &info.sha256);
        self.state.dirty.store(true, Ordering::Relaxed);
        Ok(())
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
    /// Rotatable while the server keeps running.
    token: RwLock<String>,
    keys: Mutex<crate::shell::KeyCache>,
    allow_keys: AtomicBool,
    writes: AtomicBool,
    dirty: AtomicBool,
    /// Shared with the GUI: one archive writer at a time across both paths.
    locks: Arc<Mutex<HashSet<PathBuf>>>,
    last_game: RwLock<Option<PathBuf>>,
    activity: Mutex<VecDeque<IjmActivity>>,
    activity_dirty: AtomicBool,
    /// Digests observed by read tools, keyed by normalized project-relative path.
    reads: Mutex<HashMap<String, String>>,
    /// Latest UI reveal request; the GUI drains it on its refresh tick.
    reveal: Mutex<Option<IjmReveal>>,
    started: Instant,
    /// Limits how many blocking tool handlers run at once.
    calls: tokio::sync::Semaphore,
    rate: Mutex<RateLimiter>,
}

/// Simple token bucket for tool calls: a burst of 60, refilled at 20/second.
struct RateLimiter {
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    fn new(now: Instant) -> Self {
        Self {
            tokens: f64::from(RATE_BURST),
            last: now,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * RATE_PER_SECOND).min(f64::from(RATE_BURST));
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct ArchiveWriteGuard {
    locks: Arc<Mutex<HashSet<PathBuf>>>,
    path: PathBuf,
}

impl Drop for ArchiveWriteGuard {
    fn drop(&mut self) {
        self.locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.path);
    }
}

impl IjmState {
    fn project(&self) -> Option<Project> {
        self.project
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn lock_archive(&self, path: PathBuf) -> Result<ArchiveWriteGuard, CallToolResult> {
        let path = crate::shell::archive_lock_key(&path);
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !locks.insert(path.clone()) {
            return Err(tool_error(
                "the archive is already being written by VICE or another agent",
            ));
        }
        drop(locks);
        Ok(ArchiveWriteGuard {
            locks: self.locks.clone(),
            path,
        })
    }

    fn record_read(&self, path: &Path, sha256: &str) {
        let mut reads = self
            .reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Bound the ledger; the oldest entries are the least useful.
        if reads.len() >= 512 {
            reads.clear();
        }
        reads.insert(read_key(path), sha256.to_owned());
    }

    fn read_digest(&self, path: &Path) -> Option<String> {
        self.reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&read_key(path))
            .cloned()
    }

    fn request_reveal(&self, reveal: IjmReveal) {
        *self
            .reveal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(reveal);
    }

    fn record_activity(
        &self,
        tool: String,
        target: Option<String>,
        backup: Option<String>,
        sha256: Option<String>,
        ok: bool,
        elapsed: Duration,
    ) {
        let mut activity = self
            .activity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        activity.push_front(IjmActivity {
            at: SystemTime::now(),
            tool,
            target,
            backup,
            sha256,
            ok,
            millis: elapsed.as_millis(),
        });
        activity.truncate(32);
        drop(activity);
        self.activity_dirty.store(true, Ordering::Relaxed);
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

/// Loads the stable IJM token from the VICE settings folder, creating and
/// protecting a new one when needed. The token is a credential: the persisted
/// bytes are DPAPI-protected on Windows and the value is never logged.
pub fn load_or_create_token(store: &Path) -> String {
    let path = store.join("ijm-token");
    if let Ok(bytes) = std::fs::read(&path)
        && let Some(token) = unprotect_token(&bytes)
        && valid_token(&token)
    {
        return token;
    }
    let token = new_token();
    let _ = persist_token(store, &token);
    token
}

/// Creates and persists a fresh bearer token without restarting the server.
pub fn rotate_token(store: &Path) -> Result<String, String> {
    let token = new_token();
    persist_token(store, &token)?;
    Ok(token)
}

fn persist_token(store: &Path, token: &str) -> Result<(), String> {
    let bytes = protect_token(token.as_bytes())
        .ok_or_else(|| "the token could not be protected".to_owned())?;
    std::fs::create_dir_all(store).map_err(|error| error.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix(".ijm-token-")
        .tempfile_in(store)
        .map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    file.persist(store.join("ijm-token"))
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(windows)]
fn protect_token(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData},
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input points at `data` for the duration of the call; output is
    // initialized by DPAPI and freed below.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: a successful DPAPI call returns a LocalAlloc buffer of cbData bytes.
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    // SAFETY: the buffer came from LocalAlloc inside CryptProtectData.
    unsafe {
        LocalFree(output.pbData as _);
    }
    Some(bytes)
}

#[cfg(not(windows))]
fn protect_token(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(windows)]
fn unprotect_token(data: &[u8]) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        },
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).ok()?,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input points at `data` for the duration of the call; output is
    // initialized by DPAPI and freed below.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: a successful DPAPI call returns a LocalAlloc buffer of cbData bytes.
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    // SAFETY: the buffer came from LocalAlloc inside CryptUnprotectData.
    unsafe {
        LocalFree(output.pbData as _);
    }
    String::from_utf8(bytes).ok()
}

#[cfg(not(windows))]
fn unprotect_token(data: &[u8]) -> Option<String> {
    String::from_utf8(data.to_vec()).ok()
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
            .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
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
    let expected = state
        .token
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if supplied.is_some_and(|token| constant_time_eq(token.as_bytes(), expected.as_bytes())) {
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
        description = "Report IJM server status: version, uptime, open project, write policy, and the last tool call. This works without an open project."
    )]
    async fn agent_status(&self) -> Result<Json<AgentStatus>, CallToolResult> {
        let project = self.project();
        let last_activity = self
            .state
            .activity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .front()
            .cloned();
        Ok(Json(AgentStatus {
            name: "IJM".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_seconds: self.state.started.elapsed().as_secs(),
            project: project.as_ref().map(|project| project.name.clone()),
            game: project
                .as_ref()
                .map(|project| project.game.label().to_owned()),
            writes_enabled: self.state.writes.load(Ordering::Relaxed),
            last_activity: last_activity.map(|activity| StatusActivity {
                at_unix: unix_seconds(activity.at),
                tool: activity.tool,
                ok: activity.ok,
                millis: u64::try_from(activity.millis).unwrap_or(u64::MAX),
            }),
        }))
    }

    #[tool(
        description = "List recent undoable writes with their target, .vice.bak path, and result SHA-256."
    )]
    async fn list_changes(&self) -> Result<Json<ChangePage>, CallToolResult> {
        let activity = self
            .state
            .activity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut changes = Vec::new();
        let mut truncated = false;
        for entry in activity.iter() {
            if entry.backup.is_none() {
                continue;
            }
            if changes.len() == 32 {
                truncated = true;
                break;
            }
            changes.push(ChangeInfo {
                at_unix: unix_seconds(entry.at),
                tool: entry.tool.clone(),
                target: entry.target.clone(),
                backup: entry.backup.clone(),
                sha256: entry.sha256.clone(),
                ok: entry.ok,
            });
        }
        Ok(Json(ChangePage { changes, truncated }))
    }

    #[tool(description = "Compute the GTA Joaat hash for a name. Works without an open project.")]
    async fn joaat(
        &self,
        Parameters(args): Parameters<JoaatArgs>,
    ) -> Result<Json<JoaatInfo>, CallToolResult> {
        let case_sensitive = args.case_sensitive.unwrap_or(false);
        let hash = if case_sensitive {
            crate::rpf::joaat_case_sensitive(&args.name)
        } else {
            crate::rpf::joaat(&args.name)
        };
        Ok(Json(JoaatInfo {
            name: args.name,
            case_sensitive,
            hex: format!("{hash:08X}"),
            unsigned: hash,
            signed: hash as i32,
        }))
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
        let path = safe_relative(&args.path)?;
        let document = project.open_text(&path).map_err(io_tool_error)?;
        let sha256 = project
            .asset_sha256(&path, || false)
            .map_err(io_tool_error)?;
        self.state.record_read(&path, &sha256);
        let lines = document.text.lines().collect::<Vec<_>>();
        let total = lines.len();
        let start = (args.start_line.unwrap_or(0) as usize).min(total);
        let count = args.line_count.unwrap_or(200).min(MAX_TEXT_LINES) as usize;
        let end = start.saturating_add(count).min(total);
        Ok(Json(TextPage {
            path: slash_path(&path),
            start_line: start as u32,
            line_count: (end - start) as u32,
            total_lines: total as u32,
            next_line: (end < total).then_some(end as u32),
            sha256,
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
        let path = safe_relative(&args.path)?;
        let sha256 = project
            .asset_sha256(&path, || false)
            .map_err(io_tool_error)?;
        self.state.record_read(&path, &sha256);
        let range = project
            .read_asset_range(&path, 0, 0)
            .map_err(io_tool_error)?;
        Ok(Json(ChecksumInfo {
            path: slash_path(&path),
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
        description = "Show a project file or an archive entry in the VICE UI. The request is queued and handled on the UI thread."
    )]
    async fn reveal_in_vice(
        &self,
        Parameters(args): Parameters<RevealArgs>,
    ) -> Result<Json<RevealInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        if let Some(inner) = args
            .inner_path
            .as_deref()
            .filter(|inner| !inner.trim_matches('/').is_empty())
        {
            let inner = normalize_inner(Some(inner))?;
            let archive = self
                .state
                .archive(&project, &path)
                .map_err(archive_tool_error)?;
            let index = No_fishballs(&archive, &inner)
                .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
            let is_dir = archive.entries[index].is_dir();
            self.state.request_reveal(IjmReveal {
                path: path.clone(),
                inner: Some(inner.clone()),
                is_dir,
                preview: None,
                texture_info: None,
            });
            Ok(Json(RevealInfo {
                path: slash_path(&path),
                inner_path: Some(inner),
                is_dir,
                preview: None,
                queued: true,
            }))
        } else {
            project
                .read_asset_range(&path, 0, 0)
                .map_err(io_tool_error)?;
            self.state.request_reveal(IjmReveal {
                path: path.clone(),
                inner: None,
                is_dir: false,
                preview: None,
                texture_info: None,
            });
            Ok(Json(RevealInfo {
                path: slash_path(&path),
                inner_path: None,
                is_dir: false,
                preview: None,
                queued: true,
            }))
        }
    }

    #[tool(
        description = "Open the texture preview for a project .dds file or the model viewport for a project .wdr file. The request is queued for the UI thread."
    )]
    async fn preview_in_vice(
        &self,
        Parameters(args): Parameters<PreviewArgs>,
    ) -> Result<Json<RevealInfo>, CallToolResult> {
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let kind_arg = args
            .kind
            .as_deref()
            .map(|kind| kind.trim().to_ascii_lowercase())
            .filter(|kind| !kind.is_empty() && kind != "auto");
        if let Some(inner) = args
            .inner_path
            .as_deref()
            .filter(|inner| !inner.trim_matches('/').is_empty())
        {
            let inner = normalize_inner(Some(inner))?;
            let archive = self
                .state
                .archive(&project, &path)
                .map_err(archive_tool_error)?;
            let index = No_fishballs(&archive, &inner)
                .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
            let entry = &archive.entries[index];
            if entry.is_dir() {
                return Err(tool_error("a folder cannot be previewed"));
            }
            let lower = entry.name.to_ascii_lowercase();
            let is_wdr = lower.ends_with(".wdr");
            let is_dds = lower.ends_with(".dds");
            let kind = match kind_arg.as_deref() {
                Some("texture") if is_dds => IjmPreviewKind::Texture,
                Some("model") if is_wdr => IjmPreviewKind::Model,
                Some(_) => {
                    return Err(tool_error(
                        "preview kind must be texture or model, and match the entry",
                    ));
                }
                None if is_dds => IjmPreviewKind::Texture,
                None if is_wdr => IjmPreviewKind::Model,
                None => {
                    return Err(tool_error(
                        "only .dds and .wdr archive entries can be previewed",
                    ));
                }
            };
            let texture_info = if kind == IjmPreviewKind::Texture {
                let (bytes, _) = self.read_asset(
                    &project,
                    &AssetArgs {
                        path: args.path.clone(),
                        inner_path: Some(inner.clone()),
                    },
                )?;
                if bytes.len() as u64 > crate::texture::MAX_TEXTURE_BYTES {
                    return Err(tool_error("the texture is too large to preview"));
                }
                match crate::texture::parse_dds_header(&bytes) {
                    Some(crate::texture::DdsHeader::Info(info)) => Some(info),
                    _ => return Err(tool_error("the archive entry is not a valid DDS texture")),
                }
            } else {
                None
            };
            let label = match kind {
                IjmPreviewKind::Texture => "texture",
                IjmPreviewKind::Model => "model",
            };
            self.state.request_reveal(IjmReveal {
                path: path.clone(),
                inner: Some(inner.clone()),
                is_dir: false,
                preview: Some(kind),
                texture_info,
            });
            return Ok(Json(RevealInfo {
                path: slash_path(&path),
                inner_path: Some(inner),
                is_dir: false,
                preview: Some(label.to_owned()),
                queued: true,
            }));
        }
        project
            .read_asset_range(&path, 0, 0)
            .map_err(io_tool_error)?;
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        let (kind, label) = match (kind_arg.as_deref(), extension) {
            (None, extension) if extension.eq_ignore_ascii_case("dds") => {
                (IjmPreviewKind::Texture, "texture")
            }
            (None, extension) if extension.eq_ignore_ascii_case("wdr") => {
                (IjmPreviewKind::Model, "model")
            }
            (Some("texture"), extension) if extension.eq_ignore_ascii_case("dds") => {
                (IjmPreviewKind::Texture, "texture")
            }
            (Some("model"), extension) if extension.eq_ignore_ascii_case("wdr") => {
                (IjmPreviewKind::Model, "model")
            }
            (Some(_), _) => {
                return Err(tool_error(
                    "preview kind must be texture, model, or auto, and match the file",
                ));
            }
            (None, _) => {
                return Err(tool_error(
                    "only .dds and .wdr project files can be previewed",
                ));
            }
        };
        self.state.request_reveal(IjmReveal {
            path: path.clone(),
            inner: None,
            is_dir: false,
            preview: Some(kind),
            texture_info: None,
        });
        Ok(Json(RevealInfo {
            path: slash_path(&path),
            inner_path: None,
            is_dir: false,
            preview: Some(label.to_owned()),
            queued: true,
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
        let directory = No_fishballs(&archive, &inner)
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
        let index = No_fishballs(&archive, &inner)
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

    #[tool(
        description = "Export a WTD/YTD texture, or an existing DDS file, to a new project .dds file. Never overwrites."
    )]
    async fn texture_export_dds(
        &self,
        Parameters(args): Parameters<TextureExportDdsArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let destination = safe_relative(&args.destination)?;
        if !destination
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dds"))
        {
            return Err(tool_error("the destination must end in .dds"));
        }
        let asset = AssetArgs {
            path: args.path.clone(),
            inner_path: args.inner_path.clone(),
        };
        let (bytes, name) = self.read_asset(&project, &asset)?;
        let dds = if name.to_ascii_lowercase().ends_with(".dds") {
            bytes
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
                    dictionary.to_dds(index).map_err(tool_error)?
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
                    dictionary.to_dds(index).map_err(tool_error)?
                }
            }
        };
        crate::shell::write_new_project_file(&project, &destination, &dds).map_err(tool_error)?;
        self.mark_dirty();
        Ok(Json(write_info(&project, &destination, None)?))
    }

    #[tool(
        description = "Export every texture in a WTD/YTD dictionary to new DDS files in an existing project folder. Never overwrites. Bounded by max_textures."
    )]
    async fn texture_export_all(
        &self,
        Parameters(args): Parameters<TextureExportAllArgs>,
    ) -> Result<Json<TextureExportSummary>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let destination = safe_relative_allow_root(&args.destination)?;
        let destination_dir = if destination.as_os_str().is_empty() {
            project.root.clone()
        } else {
            project.entry_path(&destination).map_err(io_tool_error)?
        };
        if !destination_dir.is_dir() {
            return Err(tool_error(
                "the destination must be an existing project folder",
            ));
        }
        let max_textures = args.max_textures.unwrap_or(200).clamp(1, MAX_FOLDER_FILES) as usize;
        let (bytes, name) = self.read_asset(
            &project,
            &AssetArgs {
                path: args.path.clone(),
                inner_path: args.inner_path.clone(),
            },
        )?;
        if name.to_ascii_lowercase().ends_with(".dds") {
            return Err(tool_error(
                "the source is a single DDS file, not a dictionary",
            ));
        }
        let dictionary = parse_dictionary(&bytes, &name)?;
        let summary = match dictionary {
            ParsedDictionary::Wtd(dictionary) => {
                let names = dictionary
                    .textures
                    .iter()
                    .map(|texture| texture.name.clone())
                    .collect::<Vec<_>>();
                export_dictionary_textures(&project, &destination, max_textures, &names, |index| {
                    dictionary.to_dds(index)
                })?
            }
            ParsedDictionary::Ytd(dictionary) => {
                let names = dictionary
                    .textures
                    .iter()
                    .map(|texture| texture.name.clone())
                    .collect::<Vec<_>>();
                export_dictionary_textures(&project, &destination, max_textures, &names, |index| {
                    dictionary.to_dds(index)
                })?
            }
        };
        if summary.written > 0 {
            self.mark_dirty();
        }
        Ok(Json(summary))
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
        description = "Replace a UTF-8 project text file after explicit confirmation. Requires a prior read_text or checksum, or an expected_sha256. Keeps a .vice.bak copy."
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
        let actual = project
            .asset_sha256(&path, || false)
            .map_err(io_tool_error)?;
        let expected = match &args.expected_sha256 {
            Some(expected) => expected.clone(),
            None => self.state.read_digest(&path).ok_or_else(|| {
                tool_error(
                    "read the file first with read_text or checksum, or pass expected_sha256",
                )
            })?,
        };
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(tool_error(format!(
                "the file changed since it was read: expected {expected}, found {actual}; read it again before writing"
            )));
        }
        let backup = backup_project_file(&project, &path)?;
        let mut document = project.open_text(&path).map_err(io_tool_error)?;
        project
            .save_text(&mut document, &args.text)
            .map_err(io_tool_error)?;
        self.mark_dirty();
        let info = write_info(&project, &path, backup)?;
        self.state.record_read(&path, &info.sha256);
        Ok(Json(info))
    }

    #[tool(
        description = "Restore a project file from its .vice.bak backup. The current file becomes the new .vice.bak, so repeating the call undoes the restore. Requires a prior read/checksum or expected_sha256."
    )]
    async fn restore_backup(
        &self,
        Parameters(args): Parameters<RestoreBackupArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        // A restore replaces the whole file, so it shares the GUI's lock for
        // archive targets and serializes with agent writes to the same path.
        let _guard = self.state.lock_archive(project.root.join(&path))?;
        let backup = path.with_file_name(format!("{}.vice.bak", file_name(&path)));
        let backup_file = project.root.join(&backup);
        let metadata = backup_file
            .symlink_metadata()
            .map_err(|_| tool_error(format!("no backup exists at {}", slash_path(&backup))))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(tool_error("the backup is not a regular project file"));
        }
        let actual = project
            .asset_sha256(&path, || false)
            .map_err(io_tool_error)?;
        let expected = match &args.expected_sha256 {
            Some(expected) => expected.clone(),
            None => self.state.read_digest(&path).ok_or_else(|| {
                tool_error(
                    "read the file first with read_text or checksum, or pass expected_sha256",
                )
            })?,
        };
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(tool_error(format!(
                "the file changed since it was read: expected {expected}, found {actual}; read it again before restoring"
            )));
        }
        let info = restore_project_file(&project, &path).map_err(tool_error)?;
        self.mark_dirty();
        self.state.record_read(&path, &info.sha256);
        Ok(Json(info))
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
        description = "Delete up to 100 project files or folders to the Recycle Bin after explicit confirmation. All paths are validated before anything is deleted."
    )]
    async fn delete_entries(
        &self,
        Parameters(args): Parameters<DeleteEntriesArgs>,
    ) -> Result<Json<DeleteBatchResult>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        if args.paths.is_empty() {
            return Err(tool_error("no paths were given"));
        }
        if args.paths.len() > 100 {
            return Err(tool_error("at most 100 paths can be deleted at once"));
        }
        let manifest_name = project.manifest_path.file_name();
        let mut seen = HashSet::new();
        let mut targets = Vec::with_capacity(args.paths.len());
        for raw in &args.paths {
            let path = safe_relative(raw)?;
            if path
                .parent()
                .is_none_or(|parent| parent.as_os_str().is_empty())
                && path.file_name() == manifest_name
            {
                return Err(tool_error("the project manifest cannot be deleted"));
            }
            if !seen.insert(slash_path(&path).to_ascii_lowercase()) {
                return Err(tool_error(format!("duplicate path: {raw}")));
            }
            let target = project.entry_path(&path).map_err(io_tool_error)?;
            targets.push((path, target));
        }
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        for (path, target) in targets {
            match crate::shell::recycle_entry(&target) {
                Ok(()) => deleted.push(slash_path(&path)),
                Err(error) => failed.push(DeleteFailure {
                    path: slash_path(&path),
                    error: error.to_string(),
                }),
            }
        }
        if !deleted.is_empty() {
            self.mark_dirty();
        }
        Ok(Json(DeleteBatchResult { deleted, failed }))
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
        description = "Extract a folder subtree from an archive into an existing project folder. Never overwrites; skips encrypted, oversized, or unsafe entries. Bounded by max_files and a total byte cap."
    )]
    async fn archive_extract_folder(
        &self,
        Parameters(args): Parameters<ArchiveExtractFolderArgs>,
    ) -> Result<Json<ExtractFolderSummary>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let archive_path = safe_relative(&args.path)?;
        let destination = safe_relative_allow_root(&args.destination)?;
        let destination_dir = if destination.as_os_str().is_empty() {
            project.root.clone()
        } else {
            project.entry_path(&destination).map_err(io_tool_error)?
        };
        if !destination_dir.is_dir() {
            return Err(tool_error(
                "the destination must be an existing project folder",
            ));
        }
        let archive = self
            .state
            .archive(&project, &archive_path)
            .map_err(archive_tool_error)?;
        let inner = normalize_inner(args.inner_path.as_deref())?;
        let directory = No_fishballs(&archive, &inner)
            .ok_or_else(|| tool_error(format!("archive path not found: {inner}")))?;
        if !archive.entries[directory].is_dir() {
            return Err(tool_error(format!("not an archive folder: {inner}")));
        }
        let max_files = args.max_files.unwrap_or(200).clamp(1, MAX_FOLDER_FILES) as usize;
        let prefix = Path::new(&inner);
        let mut stack = vec![directory];
        let mut summary = ExtractFolderSummary {
            destination: slash_path(&destination),
            written: 0,
            skipped: 0,
            failed: 0,
            bytes: 0,
            files: Vec::new(),
            files_truncated: false,
            truncated: false,
        };
        'walk: while let Some(folder) = stack.pop() {
            for index in crate::rpf::sorted_children(&archive, folder) {
                let entry = &archive.entries[index];
                if entry.is_dir() {
                    stack.push(index);
                    continue;
                }
                if summary.written as usize + summary.failed as usize >= max_files {
                    summary.truncated = true;
                    break 'walk;
                }
                let Some(spec) = entry.extract_spec() else {
                    summary.skipped += 1;
                    continue;
                };
                let encrypted = spec.encrypted
                    || (archive.header.version == crate::rpf::RPF7_MAGIC
                        && spec.resource
                        && archive.header.encryption == crate::rpf::ENCRYPTION_AES
                        && entry.name.to_ascii_lowercase().ends_with(".ysc"));
                if encrypted
                    || u64::from(spec.stored_size) > MAX_ASSET_BYTES
                    || u64::from(spec.output_size) > MAX_ASSET_BYTES
                {
                    summary.skipped += 1;
                    continue;
                }
                let Some(full) = archive_entry_path(&archive, index) else {
                    summary.skipped += 1;
                    continue;
                };
                let relative = if inner.is_empty() {
                    full
                } else {
                    match full.strip_prefix(prefix) {
                        Ok(relative) if !relative.as_os_str().is_empty() => relative.to_path_buf(),
                        _ => {
                            summary.skipped += 1;
                            continue;
                        }
                    }
                };
                let target = destination.join(&relative);
                let Ok(target) = safe_relative(&slash_path(&target)) else {
                    summary.skipped += 1;
                    continue;
                };
                if project.root.join(&target).symlink_metadata().is_ok() {
                    summary.skipped += 1;
                    continue;
                }
                let range = match project.read_asset_range(
                    &archive_path,
                    spec.offset,
                    spec.stored_size as usize,
                ) {
                    Ok(range) if range.bytes.len() >= spec.stored_size as usize => range,
                    _ => {
                        summary.failed += 1;
                        continue;
                    }
                };
                let bytes = match crate::rpf::prepare_extracted(
                    &spec,
                    &range.bytes,
                    archive.header.version,
                ) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        summary.failed += 1;
                        continue;
                    }
                };
                if summary.bytes + bytes.len() as u64 > MAX_FOLDER_BYTES {
                    summary.truncated = true;
                    break 'walk;
                }
                if let Some(parent) = target
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    && ensure_project_folders(&project, parent).is_err()
                {
                    summary.failed += 1;
                    continue;
                }
                match crate::shell::write_new_project_file(&project, &target, &bytes) {
                    Ok(()) => {
                        summary.written += 1;
                        summary.bytes += bytes.len() as u64;
                        if summary.files.len() < MAX_FOLDER_LIST {
                            summary.files.push(slash_path(&target));
                        } else {
                            summary.files_truncated = true;
                        }
                    }
                    Err(_) if project.root.join(&target).symlink_metadata().is_ok() => {
                        summary.skipped += 1;
                    }
                    Err(_) => summary.failed += 1,
                }
            }
        }
        if summary.written > 0 {
            self.mark_dirty();
        }
        Ok(Json(summary))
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
        let index = No_fishballs(&archive, &inner)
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
        let _guard = self.state.lock_archive(project.root.join(&path))?;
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
        let parent = No_fishballs(&archive, &inner)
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
        let _guard = self.state.lock_archive(project.root.join(&path))?;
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
        let index = No_fishballs(&archive, &inner)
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
        let _guard = self.state.lock_archive(project.root.join(&path))?;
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

    #[tool(
        description = "Append many DDS textures to a project WTD/YTD in one rewrite. Names default to the DDS stems and must be unique. Keeps a .vice.bak copy."
    )]
    async fn texture_add_many(
        &self,
        Parameters(args): Parameters<TextureAddManyArgs>,
    ) -> Result<Json<TextureAddInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        if args.additions.is_empty() {
            return Err(tool_error("no textures were chosen"));
        }
        if args.additions.len() > 64 {
            return Err(tool_error("at most 64 textures can be added at once"));
        }
        let path = safe_relative(&args.path)?;
        let bytes = read_project_file(&project, &path)?;
        let mut seen = HashSet::new();
        let mut names = Vec::with_capacity(args.additions.len());
        let mut additions = Vec::with_capacity(args.additions.len());
        for addition in args.additions {
            let dds = read_dds_from_project(&project, &addition.dds_path)?;
            let name = addition.name.or_else(|| {
                Path::new(&addition.dds_path)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            });
            let Some(name) = name.filter(|name| !name.is_empty()) else {
                return Err(tool_error("every texture needs a name"));
            };
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(tool_error(format!("duplicate texture name: {name}")));
            }
            names.push(name.clone());
            additions.push((name, dds));
        }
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
                        .add_textures_from_dds(&additions)
                        .map_err(tool_error)?,
                    true,
                )
            }
            Some("ytd") => {
                let dictionary = crate::ytd::parse(&bytes)
                    .map_err(|error| tool_error(format!("YTD parse failed: {error}")))?;
                (
                    dictionary
                        .add_textures_from_dds(&additions)
                        .map_err(tool_error)?,
                    false,
                )
            }
            _ => return Err(tool_error("the target is not a WTD or YTD dictionary")),
        };
        crate::shell::write_dictionary_file(&project, &path, &rebuilt, is_wtd)
            .map_err(tool_error)?;
        self.mark_dirty();
        let info = write_info(
            &project,
            &path,
            Some(path.with_file_name(format!("{}.vice.bak", file_name(&path)))),
        )?;
        Ok(Json(TextureAddInfo {
            path: info.path,
            backup: info.backup,
            bytes: info.bytes,
            sha256: info.sha256,
            names,
        }))
    }

    #[tool(
        description = "Rename a texture in a project WTD or YTD dictionary. Keeps a .vice.bak copy."
    )]
    async fn texture_rename(
        &self,
        Parameters(args): Parameters<TextureRenameArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let bytes = read_project_file(&project, &path)?;
        let (rebuilt, is_wtd) = match path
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
                    Some(&args.texture),
                )?;
                (
                    dictionary
                        .rename_texture(index, &args.new_name)
                        .map_err(tool_error)?,
                    true,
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
                    Some(&args.texture),
                )?;
                (
                    dictionary
                        .rename_texture(index, &args.new_name)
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

    #[tool(
        description = "Delete a texture from a project WTD or YTD dictionary. Keeps a .vice.bak copy."
    )]
    async fn texture_delete(
        &self,
        Parameters(args): Parameters<TextureDeleteArgs>,
    ) -> Result<Json<WriteInfo>, CallToolResult> {
        self.require_write(args.confirm)?;
        let Some(project) = self.project() else {
            return Err(no_project());
        };
        let path = safe_relative(&args.path)?;
        let bytes = read_project_file(&project, &path)?;
        let (rebuilt, is_wtd) = match path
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
                    Some(&args.texture),
                )?;
                (dictionary.delete_texture(index).map_err(tool_error)?, true)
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
                    Some(&args.texture),
                )?;
                (dictionary.delete_texture(index).map_err(tool_error)?, false)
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
            let index = No_fishballs(&archive, &inner)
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
        let mut tools = self.tools.list_all();
        for tool in &mut tools {
            let (read_only, destructive) = match tool.name.as_ref() {
                "project_info"
                | "agent_status"
                | "list_changes"
                | "joaat"
                | "list_entries"
                | "file_info"
                | "reveal_in_vice"
                | "preview_in_vice"
                | "read_text"
                | "checksum"
                | "search"
                | "archive_list"
                | "archive_entry_info"
                | "dictionary_textures"
                | "texture_preview_png"
                | "drawable_info"
                | "drawable_preview_png" => (true, false),
                "write_text" | "restore_backup" | "archive_replace" | "archive_delete"
                | "texture_replace" | "texture_delete" | "delete_entry" | "delete_entries" => {
                    (false, true)
                }
                _ => (false, false),
            };
            tool.annotations = Some(
                rmcp::model::ToolAnnotations::new()
                    .read_only(read_only)
                    .destructive(destructive)
                    .idempotent(read_only)
                    .open_world(false),
            );
        }
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let allowed = self
            .state
            .rate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .allow(Instant::now());
        if !allowed {
            return Ok(CallToolResponse::Complete(CallToolResult::error(vec![
                ContentBlock::text("rate limit exceeded; wait briefly and retry"),
            ])));
        }
        let Ok(_permit) = self.state.calls.acquire().await else {
            return Err(ErrorData::internal_error("IJM is shutting down", None));
        };
        let tool = request.name.to_string();
        let target = activity_target(request.arguments.as_ref());
        let started = Instant::now();
        let response = self
            .tools
            .call(ToolCallContext::new(self, request, context))
            .await;
        let ok = response
            .as_ref()
            .map(|response| match response {
                CallToolResponse::Complete(result) => !result.is_error.unwrap_or(false),
                _ => true,
            })
            .unwrap_or(false);
        let (backup, sha256) = response
            .as_ref()
            .ok()
            .and_then(|response| match response {
                CallToolResponse::Complete(result) => result.structured_content.as_ref(),
                _ => None,
            })
            .map(|content| {
                (
                    content
                        .get("backup")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    content
                        .get("sha256")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                )
            })
            .unwrap_or_default();
        self.state
            .record_activity(tool, target, backup, sha256, ok, started.elapsed());
        response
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
struct AgentStatus {
    name: String,
    version: String,
    uptime_seconds: u64,
    project: Option<String>,
    game: Option<String>,
    writes_enabled: bool,
    last_activity: Option<StatusActivity>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct StatusActivity {
    at_unix: u64,
    tool: String,
    ok: bool,
    millis: u64,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ChangePage {
    changes: Vec<ChangeInfo>,
    truncated: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct ChangeInfo {
    at_unix: u64,
    tool: String,
    target: Option<String>,
    backup: Option<String>,
    sha256: Option<String>,
    ok: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct JoaatArgs {
    /// Name to hash.
    name: String,
    /// Use the case-sensitive variant; the default is case-insensitive.
    case_sensitive: Option<bool>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct JoaatInfo {
    name: String,
    case_sensitive: bool,
    hex: String,
    unsigned: u32,
    signed: i32,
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
    /// Digest of the whole file, for `write_text`'s `expected_sha256`.
    sha256: String,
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
struct RevealArgs {
    /// Project-relative file or archive path.
    path: String,
    /// Optional entry path inside the archive.
    inner_path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct RevealInfo {
    path: String,
    inner_path: Option<String>,
    is_dir: bool,
    preview: Option<String>,
    queued: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PreviewArgs {
    /// Project-relative `.dds` or `.wdr` file, or an archive path.
    path: String,
    /// Optional entry path inside an archive.
    inner_path: Option<String>,
    /// `texture`, `model`, or `auto` (default: by extension).
    kind: Option<String>,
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
struct TextureAddition {
    /// Project-relative `.dds` source file.
    dds_path: String,
    /// Texture name; defaults to the DDS file stem.
    name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureAddManyArgs {
    /// Project-relative WTD or YTD file.
    path: String,
    /// Textures to append; at most 64.
    additions: Vec<TextureAddition>,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct TextureAddInfo {
    path: String,
    backup: Option<String>,
    bytes: u64,
    sha256: String,
    names: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureExportAllArgs {
    /// Project file or archive path holding a WTD/YTD dictionary.
    path: String,
    /// Entry path when `path` is an archive.
    inner_path: Option<String>,
    /// Existing project folder; empty means the project root.
    destination: String,
    /// Maximum textures to export; default 200, capped at 1000.
    max_textures: Option<u32>,
    /// Must be true after the user approves the export.
    confirm: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct TextureExportSummary {
    destination: String,
    written: u32,
    skipped: u32,
    failed: u32,
    bytes: u64,
    /// The first 100 written paths; `files_truncated` marks a longer list.
    files: Vec<String>,
    files_truncated: bool,
    /// The export stopped at `max_textures` or the total byte cap.
    truncated: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct TextureExportDdsArgs {
    /// Project file or archive path holding a WTD/YTD dictionary or DDS file.
    path: String,
    /// Entry path when `path` is an archive.
    inner_path: Option<String>,
    /// Texture name or index inside the dictionary; defaults to the first.
    texture: Option<String>,
    /// New project-relative `.dds` path.
    destination: String,
    /// Must be true after the user approves the export.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct WriteTextArgs {
    /// Project-relative text file path.
    path: String,
    /// Complete replacement UTF-8 text.
    text: String,
    /// Current SHA-256 from read_text or checksum. When omitted, the digest
    /// remembered by a prior read in this session is used; without either,
    /// the write is refused.
    expected_sha256: Option<String>,
    /// Must be true after the user approves the write.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RestoreBackupArgs {
    /// Project-relative file whose sibling `.vice.bak` should be restored.
    path: String,
    /// Current SHA-256; the restore is refused if it no longer matches.
    expected_sha256: Option<String>,
    /// Must be true after the user approves the restore.
    confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DeleteEntriesArgs {
    /// Project-relative files or folders to delete; at most 100.
    paths: Vec<String>,
    /// Must be true after the user approves the batch.
    confirm: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
struct DeleteBatchResult {
    deleted: Vec<String>,
    failed: Vec<DeleteFailure>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct DeleteFailure {
    path: String,
    error: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ArchiveExtractFolderArgs {
    /// Project-relative archive path.
    path: String,
    /// Folder inside the archive; the archive root when absent.
    inner_path: Option<String>,
    /// Existing project folder; empty means the project root.
    destination: String,
    /// Maximum files to write; default 200, capped at 1000.
    max_files: Option<u32>,
    /// Must be true after the user approves the extraction.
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
struct ExtractFolderSummary {
    destination: String,
    written: u32,
    skipped: u32,
    failed: u32,
    bytes: u64,
    /// The first 100 written paths; `files_truncated` marks a longer list.
    files: Vec<String>,
    files_truncated: bool,
    /// The walk stopped at `max_files` or the total byte cap.
    truncated: bool,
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

#[allow(non_snake_case)]
fn No_fishballs(archive: &crate::rpf::RpfArchive, target: &str) -> Option<usize> {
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
    if path.components().next().is_some_and(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(".vice")
    }) {
        return Err(tool_error("the .vice folder is reserved for VICE"));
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

/// Builds the project-relative path named by an archive entry's parent chain.
fn archive_entry_path(archive: &crate::rpf::RpfArchive, index: usize) -> Option<PathBuf> {
    let mut parts = Vec::new();
    let mut current = Some(index);
    while let Some(entry_index) = current {
        let entry = archive.entries.get(entry_index)?;
        if !entry.name.is_empty() {
            parts.push(entry.name.clone());
        }
        current = entry.parent;
    }
    parts.reverse();
    if parts.is_empty() {
        return None;
    }
    safe_relative(&parts.join("/")).ok()
}

/// Creates each missing folder in `relative` inside the project, refusing
/// links and non-directory components. Existing folders are accepted.
fn ensure_project_folders(project: &Project, relative: &Path) -> Result<(), CallToolResult> {
    let mut current = PathBuf::new();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(tool_error("the folder path is invalid"));
        };
        let parent = current.clone();
        let name = name.to_string_lossy();
        current.push(name.as_ref());
        match project.create_folder(&parent, &name) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_tool_error(error)),
        }
    }
    project.entry_path(relative).map_err(io_tool_error)?;
    Ok(())
}

/// Builds a safe, unique `.dds` file name for a texture.
fn dds_export_name(name: &str, index: usize, used: &mut HashSet<String>) -> String {
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let mut base = String::new();
    for ch in sanitized.trim().chars() {
        if base.len() + ch.len_utf8() > 240 {
            break;
        }
        base.push(ch);
    }
    while base.ends_with('.') || base.ends_with(' ') {
        base.pop();
    }
    if base.is_empty() || base == "." || base == ".." {
        base = format!("texture_{index}");
    }
    let upper = base.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0');
    if reserved {
        base = format!("texture_{index}");
    }
    let mut candidate = format!("{base}.dds");
    let mut suffix = 2;
    while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{base}-{suffix}.dds");
        suffix += 1;
    }
    candidate
}

fn export_dictionary_textures(
    project: &Project,
    destination: &Path,
    max_textures: usize,
    names: &[String],
    mut to_dds: impl FnMut(usize) -> Result<Vec<u8>, String>,
) -> Result<TextureExportSummary, CallToolResult> {
    let mut summary = TextureExportSummary {
        destination: slash_path(destination),
        written: 0,
        skipped: 0,
        failed: 0,
        bytes: 0,
        files: Vec::new(),
        files_truncated: false,
        truncated: false,
    };
    let mut used = HashSet::new();
    for (index, name) in names.iter().enumerate() {
        if summary.written as usize + summary.failed as usize >= max_textures {
            summary.truncated = true;
            break;
        }
        let bytes = match to_dds(index) {
            Ok(bytes) => bytes,
            Err(_) => {
                summary.failed += 1;
                continue;
            }
        };
        if summary.bytes + bytes.len() as u64 > MAX_FOLDER_BYTES {
            summary.truncated = true;
            break;
        }
        let target = destination.join(dds_export_name(name, index, &mut used));
        let Ok(target) = safe_relative(&slash_path(&target)) else {
            summary.failed += 1;
            continue;
        };
        if project.root.join(&target).symlink_metadata().is_ok() {
            summary.skipped += 1;
            continue;
        }
        match crate::shell::write_new_project_file(project, &target, &bytes) {
            Ok(()) => {
                summary.written += 1;
                summary.bytes += bytes.len() as u64;
                if summary.files.len() < MAX_FOLDER_LIST {
                    summary.files.push(slash_path(&target));
                } else {
                    summary.files_truncated = true;
                }
            }
            Err(_) if project.root.join(&target).symlink_metadata().is_ok() => {
                summary.skipped += 1;
            }
            Err(_) => summary.failed += 1,
        }
    }
    Ok(summary)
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

/// Replaces a regular project file with `bytes`, using a synced sibling temp
/// file and an atomic rename so a crash never leaves a torn file.
fn replace_project_bytes(project: &Project, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    let target = project.root.join(relative);
    let metadata = target
        .symlink_metadata()
        .map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("the target is not a regular project file".into());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "the target has no parent folder".to_owned())?;
    let mut file = tempfile::Builder::new()
        .prefix(".vice-restore-")
        .tempfile_in(parent)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    file.persist(&target)
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

/// Swaps a project file with its sibling `.vice.bak`, making the pre-restore
/// content the new backup. The caller holds the path lock and read gate.
fn restore_project_file(project: &Project, path: &Path) -> Result<WriteInfo, String> {
    let backup = path.with_file_name(format!("{}.vice.bak", file_name(path)));
    let backup_file = project.root.join(&backup);
    let metadata = backup_file
        .symlink_metadata()
        .map_err(|_| format!("no backup exists at {}", slash_path(&backup)))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("the backup is not a regular project file".into());
    }
    let probe = project
        .read_asset_range(path, 0, 0)
        .map_err(|error| error.to_string())?;
    if probe.len > MAX_ASSET_BYTES {
        return Err("the file is too large".into());
    }
    let current = project
        .read_asset_range(path, 0, probe.len as usize)
        .map_err(|error| error.to_string())?
        .bytes;
    let backup_probe = project
        .read_asset_range(&backup, 0, 0)
        .map_err(|error| error.to_string())?;
    if backup_probe.len > MAX_ASSET_BYTES {
        return Err("the backup is too large".into());
    }
    let restored = project
        .read_asset_range(&backup, 0, backup_probe.len as usize)
        .map_err(|error| error.to_string())?
        .bytes;
    replace_project_bytes(project, path, &restored)?;
    replace_project_bytes(project, &backup, &current)?;
    let range = project
        .read_asset_range(path, 0, 0)
        .map_err(|error| error.to_string())?;
    let sha256 = project
        .asset_sha256(path, || false)
        .map_err(|error| error.to_string())?;
    Ok(WriteInfo {
        path: slash_path(path),
        backup: Some(slash_path(&backup)),
        bytes: range.len,
        sha256,
    })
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

fn read_key(path: &Path) -> String {
    let key = slash_path(path);
    #[cfg(windows)]
    let key = key.to_ascii_lowercase();
    key
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// A short display target for the agent activity list. Arguments are not stored.
fn activity_target(
    arguments: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<String> {
    let arguments = arguments?;
    let mut target = arguments.get("path")?.as_str()?.to_owned();
    if let Some(inner) = arguments
        .get("inner_path")
        .and_then(serde_json::Value::as_str)
        .filter(|inner| !inner.is_empty())
    {
        target.push_str(" › ");
        target.push_str(inner);
    } else if let Some(texture) = arguments.get("texture").and_then(serde_json::Value::as_str) {
        target.push_str(": ");
        target.push_str(texture);
    }
    Some(target)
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
        let tools = value["result"]["tools"].as_array().unwrap();
        let project_info = tools
            .iter()
            .find(|tool| tool["name"] == "project_info")
            .unwrap();
        assert_eq!(project_info["annotations"]["readOnlyHint"], true);
        assert_eq!(project_info["annotations"]["openWorldHint"], false);
        let write_text = tools
            .iter()
            .find(|tool| tool["name"] == "write_text")
            .unwrap();
        assert_eq!(write_text["annotations"]["readOnlyHint"], false);
        assert_eq!(write_text["annotations"]["destructiveHint"], true);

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
    fn reveal_requests_queue_for_the_ui() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "hello\n").unwrap();
        std::fs::write(
            project.root.join("pack.rpf"),
            crate::rpf::tests::sample_rpf2_with_data(),
        )
        .unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("reveal_in_vice"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let reveal = host.take_reveal().expect("queued reveal");
        assert_eq!(reveal.path, PathBuf::from("note.txt"));
        assert_eq!(reveal.inner, None);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("reveal_in_vice"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "hello.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let reveal = host.take_reveal().expect("queued reveal");
        assert_eq!(reveal.path, PathBuf::from("pack.rpf"));
        assert_eq!(reveal.inner.as_deref(), Some("hello.txt"));
        assert!(!reveal.is_dir);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("reveal_in_vice"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "missing"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(host.take_reveal().is_none());
    }

    #[test]
    fn preview_requests_queue_the_right_surface() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("wall.dds"), crate::texture::sample_dxt1()).unwrap();
        std::fs::write(
            project.root.join("model.wdr"),
            crate::wdr::tests::sample_wdr(),
        )
        .unwrap();
        std::fs::write(project.root.join("note.txt"), "hello\n").unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("preview_in_vice"),
            serde_json::json!({"path": "wall.dds"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(value["result"]["structuredContent"]["preview"], "texture");
        let reveal = host.take_reveal().expect("queued preview");
        assert_eq!(reveal.path, PathBuf::from("wall.dds"));
        assert_eq!(reveal.preview, Some(IjmPreviewKind::Texture));

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("preview_in_vice"),
            serde_json::json!({"path": "model.wdr", "kind": "model"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let reveal = host.take_reveal().expect("queued preview");
        assert_eq!(reveal.preview, Some(IjmPreviewKind::Model));

        for arguments in [
            serde_json::json!({"path": "note.txt"}),
            serde_json::json!({"path": "wall.dds", "kind": "model"}),
        ] {
            let (status, value) = call(
                &endpoint,
                &token,
                "tools/call",
                Some("preview_in_vice"),
                arguments,
            );
            assert_eq!(status, 200, "{value}");
            assert_eq!(value["result"]["isError"], true);
        }
        assert!(host.take_reveal().is_none());
    }

    #[test]
    fn archive_preview_rejects_unsupported_entries() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(
            project.root.join("pack.rpf"),
            crate::rpf::tests::sample_rpf2_with_data(),
        )
        .unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        for (arguments, message) in [
            (
                serde_json::json!({"path": "pack.rpf", "inner_path": "hello.txt"}),
                "only .dds and .wdr archive entries",
            ),
            (
                serde_json::json!({
                    "path": "pack.rpf",
                    "inner_path": "tex.wtd",
                    "kind": "texture"
                }),
                "preview kind must be texture or model",
            ),
            (
                serde_json::json!({"path": "pack.rpf", "inner_path": "missing.wdr"}),
                "archive path not found",
            ),
        ] {
            let (status, value) = call(
                &endpoint,
                &token,
                "tools/call",
                Some("preview_in_vice"),
                arguments,
            );
            assert_eq!(status, 200, "{value}");
            assert_eq!(value["result"]["isError"], true);
            assert!(
                value["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains(message)
            );
        }
        assert!(host.take_reveal().is_none());
    }

    #[test]
    fn archive_preview_queues_a_dds_entry() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        let mut file = crate::rpf::tests::sample_rpf2_with_data();
        let dds = crate::texture::sample_dxt1();
        assert!(dds.len() < 0x1000);
        file[0x1000..0x1000 + dds.len()].copy_from_slice(&dds);
        file[0x800 + 16 + 4..0x800 + 16 + 8].copy_from_slice(&(dds.len() as u32).to_le_bytes());
        let names = 0x800 + 3 * 16;
        file[names + 1..names + 10].copy_from_slice(b"hello.dds");
        std::fs::write(project.root.join("pack.rpf"), file).unwrap();
        let host = IjmHost::start(0, Some(project)).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("preview_in_vice"),
            serde_json::json!({"path": "pack.rpf", "inner_path": "hello.dds"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(value["result"]["structuredContent"]["preview"], "texture");
        let reveal = host.take_reveal().expect("queued preview");
        assert_eq!(reveal.path, PathBuf::from("pack.rpf"));
        assert_eq!(reveal.inner.as_deref(), Some("hello.dds"));
        assert_eq!(reveal.preview, Some(IjmPreviewKind::Texture));
        assert!(reveal.texture_info.is_some());
    }

    #[test]
    fn extracts_an_archive_folder_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(
            project.root.join("pack.rpf"),
            crate::rpf::tests::sample_rpf2_with_data(),
        )
        .unwrap();
        std::fs::create_dir(project.root.join("out")).unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_extract_folder"),
            serde_json::json!({
                "path": "pack.rpf",
                "destination": "out",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(value["result"]["structuredContent"]["written"], 2);
        assert_eq!(
            std::fs::read_to_string(project.root.join("out").join("hello.txt")).unwrap(),
            "hello"
        );
        assert!(project.root.join("out").join("tex.wtd").is_file());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_extract_folder"),
            serde_json::json!({
                "path": "pack.rpf",
                "destination": "out",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["written"], 0);
        assert_eq!(value["result"]["structuredContent"]["skipped"], 2);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("archive_extract_folder"),
            serde_json::json!({
                "path": "pack.rpf",
                "destination": "missing",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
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
    fn exports_dictionary_textures_to_new_dds_files() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(
            project.root.join("wall.wtd"),
            crate::wtd::tests::sample_wtd(),
        )
        .unwrap();
        std::fs::write(project.root.join("wall.dds"), crate::texture::sample_dxt1()).unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_export_dds"),
            serde_json::json!({
                "path": "wall.wtd",
                "destination": "exported.dds",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let exported = std::fs::read(project.root.join("exported.dds")).unwrap();
        assert_eq!(&exported[..4], b"DDS ");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_export_dds"),
            serde_json::json!({
                "path": "wall.dds",
                "destination": "copy.dds",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(
            std::fs::read(project.root.join("copy.dds")).unwrap(),
            crate::texture::sample_dxt1()
        );

        for arguments in [
            serde_json::json!({
                "path": "wall.wtd",
                "destination": "exported.dds",
                "confirm": true
            }),
            serde_json::json!({
                "path": "wall.wtd",
                "destination": "exported.bin",
                "confirm": true
            }),
        ] {
            let (status, value) = call(
                &endpoint,
                &token,
                "tools/call",
                Some("texture_export_dds"),
                arguments,
            );
            assert_eq!(status, 200, "{value}");
            assert_eq!(value["result"]["isError"], true);
        }
    }

    #[test]
    fn renames_and_deletes_ytd_textures() {
        let temp = tempfile::tempdir().unwrap();
        let project =
            Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
        std::fs::write(
            project.root.join("dict.ytd"),
            crate::ytd::tests::sample_ytd_two_textures(),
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
            Some("texture_rename"),
            serde_json::json!({
                "path": "dict.ytd",
                "texture": "wall",
                "new_name": "wall2",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let dictionary = crate::ytd::parse(&std::fs::read(project.root.join("dict.ytd")).unwrap())
            .expect("parse YTD");
        assert_eq!(dictionary.textures[0].name, "wall2");
        assert_eq!(dictionary.textures[1].name, "floor");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_delete"),
            serde_json::json!({
                "path": "dict.ytd",
                "texture": "wall2",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let dictionary = crate::ytd::parse(&std::fs::read(project.root.join("dict.ytd")).unwrap())
            .expect("parse YTD");
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].name, "floor");
    }

    #[test]
    fn adds_many_textures_in_one_write() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(
            project.root.join("wall.wtd"),
            crate::wtd::tests::sample_wtd(),
        )
        .unwrap();
        std::fs::write(project.root.join("one.dds"), crate::texture::sample_dxt1()).unwrap();
        std::fs::write(project.root.join("two.dds"), crate::texture::sample_dxt1()).unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_add_many"),
            serde_json::json!({
                "path": "wall.wtd",
                "additions": [
                    {"dds_path": "one.dds", "name": "one"},
                    {"dds_path": "two.dds"}
                ],
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(
            value["result"]["structuredContent"]["names"],
            serde_json::json!(["one", "two"])
        );
        assert!(project.root.join("wall.wtd.vice.bak").is_file());
        let dictionary = crate::wtd::parse(&std::fs::read(project.root.join("wall.wtd")).unwrap())
            .expect("parse WTD");
        assert!(
            dictionary
                .textures
                .iter()
                .any(|texture| texture.name == "one")
        );
        assert!(
            dictionary
                .textures
                .iter()
                .any(|texture| texture.name == "two")
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_add_many"),
            serde_json::json!({
                "path": "wall.wtd",
                "additions": [
                    {"dds_path": "one.dds", "name": "dup"},
                    {"dds_path": "two.dds", "name": "DUP"}
                ],
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(
            value["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("duplicate texture name")
        );
    }

    #[test]
    fn exports_all_dictionary_textures_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let project =
            Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
        std::fs::write(
            project.root.join("wall.wtd"),
            crate::wtd::tests::sample_wtd(),
        )
        .unwrap();
        std::fs::write(
            project.root.join("dict.ytd"),
            crate::ytd::tests::sample_ytd_two_textures(),
        )
        .unwrap();
        std::fs::write(project.root.join("one.dds"), crate::texture::sample_dxt1()).unwrap();
        std::fs::create_dir(project.root.join("out")).unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_export_all"),
            serde_json::json!({
                "path": "wall.wtd",
                "destination": "out",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(value["result"]["structuredContent"]["written"], 1);
        let exported = std::fs::read(project.root.join("out").join("wall.dds")).unwrap();
        assert_eq!(&exported[..4], b"DDS ");

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_export_all"),
            serde_json::json!({
                "path": "wall.wtd",
                "destination": "out",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["written"], 0);
        assert_eq!(value["result"]["structuredContent"]["skipped"], 1);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("texture_export_all"),
            serde_json::json!({
                "path": "dict.ytd",
                "destination": "out",
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["written"], 1);
        assert_eq!(value["result"]["structuredContent"]["skipped"], 1);
        assert!(project.root.join("out").join("floor.dds").is_file());

        for arguments in [
            serde_json::json!({
                "path": "dict.ytd",
                "destination": "missing",
                "confirm": true
            }),
            serde_json::json!({
                "path": "one.dds",
                "destination": "out",
                "confirm": true
            }),
        ] {
            let (status, value) = call(
                &endpoint,
                &token,
                "tools/call",
                Some("texture_export_all"),
                arguments,
            );
            assert_eq!(status, 200, "{value}");
            assert_eq!(value["result"]["isError"], true);
        }
    }

    #[test]
    fn dds_export_names_sanitize_and_unique() {
        let mut used = HashSet::new();
        assert_eq!(dds_export_name("a/b", 0, &mut used), "a_b.dds");
        assert_eq!(dds_export_name("CON", 1, &mut used), "texture_1.dds");
        assert_eq!(dds_export_name("wall", 2, &mut used), "wall.dds");
        assert_eq!(dds_export_name("WALL", 3, &mut used), "WALL-2.dds");
        assert_eq!(dds_export_name("..", 4, &mut used), "texture_4.dds");
    }

    #[test]
    fn deletes_batches_after_validating_every_path() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("a.txt"), "a").unwrap();
        std::fs::write(project.root.join("b.txt"), "b").unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        for arguments in [
            serde_json::json!({"paths": [], "confirm": true}),
            serde_json::json!({"paths": ["a.txt", "A.TXT"], "confirm": true}),
            serde_json::json!({"paths": ["project.VICEPF"], "confirm": true}),
            serde_json::json!({"paths": ["a.txt", "missing.txt"], "confirm": true}),
        ] {
            let (status, value) = call(
                &endpoint,
                &token,
                "tools/call",
                Some("delete_entries"),
                arguments,
            );
            assert_eq!(status, 200, "{value}");
            assert_eq!(value["result"]["isError"], true);
        }
        assert!(project.root.join("a.txt").is_file());
        assert!(project.root.join("b.txt").is_file());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("delete_entries"),
            serde_json::json!({"paths": ["a.txt", "b.txt"], "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let result = &value["result"]["structuredContent"];
        assert_eq!(result["deleted"], serde_json::json!(["a.txt", "b.txt"]));
        assert_eq!(result["failed"], serde_json::json!([]));
        assert!(!project.root.join("a.txt").exists());
        assert!(!project.root.join("b.txt").exists());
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
            Some("read_text"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["structuredContent"]["text"], "before");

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
    fn write_text_requires_a_fresh_read_before_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "before\n").unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "blind\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(
            value["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("read the file first")
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "before\n"
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("read_text"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        let digest = value["result"]["structuredContent"]["sha256"]
            .as_str()
            .unwrap()
            .to_owned();

        std::fs::write(project.root.join("note.txt"), "external\n").unwrap();
        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "stale\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(
            value["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("changed since it was read")
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "external\n"
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({
                "path": "note.txt",
                "text": "fresh\n",
                "expected_sha256": digest,
                "confirm": true
            }),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("checksum"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "fresh\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "fresh\n"
        );
    }

    #[test]
    fn restore_backup_restores_and_can_be_repeated() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "before\n").unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("restore_backup"),
            serde_json::json!({"path": "note.txt", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], true);
        assert!(
            value["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no backup exists")
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("read_text"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "after\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("restore_backup"),
            serde_json::json!({"path": "note.txt", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt.vice.bak")).unwrap(),
            "after\n"
        );

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("restore_backup"),
            serde_json::json!({"path": "note.txt", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "after\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt.vice.bak")).unwrap(),
            "before\n"
        );

        host.restore_change("note.txt.vice.bak")
            .expect("restore from the Settings list");
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.root.join("note.txt.vice.bak")).unwrap(),
            "after\n"
        );
        assert!(host.restore_change("missing.vice.bak").is_err());
        assert!(host.restore_change("note.txt").is_err());
    }

    #[test]
    fn list_changes_reports_undoable_writes() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
        std::fs::write(project.root.join("note.txt"), "before\n").unwrap();
        let host = IjmHost::start(0, Some(project.clone())).expect("start IJM");
        host.set_writes_enabled(true);
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("read_text"),
            serde_json::json!({"path": "note.txt"}),
        );
        assert_eq!(status, 200, "{value}");
        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("write_text"),
            serde_json::json!({"path": "note.txt", "text": "after\n", "confirm": true}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("list_changes"),
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let changes = value["result"]["structuredContent"]["changes"]
            .as_array()
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["tool"], "write_text");
        assert_eq!(changes[0]["target"], "note.txt");
        assert_eq!(changes[0]["backup"], "note.txt.vice.bak");
        assert_eq!(changes[0]["sha256"].as_str().unwrap().len(), 64);
        assert_eq!(changes[0]["ok"], true);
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
    fn activity_ledger_keeps_recent_calls_and_marks_refresh() {
        let host = IjmHost::start(0, None).expect("start IJM");
        assert!(host.activity().is_empty());
        assert!(!host.take_activity_dirty());
        host.state.record_activity(
            "project_info".into(),
            Some("note.txt".into()),
            Some("note.txt.vice.bak".into()),
            Some("abc".into()),
            true,
            Duration::from_millis(7),
        );
        assert!(host.take_activity_dirty());
        let entries = host.activity();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].tool, "project_info");
        assert_eq!(entries[0].target.as_deref(), Some("note.txt"));
        assert_eq!(entries[0].backup.as_deref(), Some("note.txt.vice.bak"));
        assert_eq!(entries[0].sha256.as_deref(), Some("abc"));
        assert!(entries[0].ok);
        assert_eq!(entries[0].millis, 7);
        for index in 0..40 {
            host.state.record_activity(
                format!("call-{index}"),
                None,
                None,
                None,
                index % 2 == 0,
                Duration::ZERO,
            );
        }
        let entries = host.activity();
        assert_eq!(entries.len(), 32);
        assert_eq!(entries[0].tool, "call-39");
        assert!(!entries[0].ok);
    }

    #[test]
    fn activity_targets_include_inner_paths_and_textures() {
        let mut arguments = serde_json::Map::new();
        arguments.insert("path".into(), serde_json::json!("pack.rpf"));
        arguments.insert("inner_path".into(), serde_json::json!("cars/a.wft"));
        arguments.insert("texture".into(), serde_json::json!("paint"));
        assert_eq!(
            activity_target(Some(&arguments)).as_deref(),
            Some("pack.rpf › cars/a.wft")
        );
        arguments.remove("inner_path");
        assert_eq!(
            activity_target(Some(&arguments)).as_deref(),
            Some("pack.rpf: paint")
        );
        arguments.remove("path");
        assert_eq!(activity_target(Some(&arguments)), None);
        assert_eq!(activity_target(None), None);
    }

    #[test]
    fn status_and_joaat_work_without_a_project() {
        let host = IjmHost::start(0, None).expect("start IJM");
        let token = host.token().to_owned();
        let endpoint = host.endpoint().to_owned();

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("agent_status"),
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(value["result"]["isError"], false);
        let info = &value["result"]["structuredContent"];
        assert_eq!(info["name"], "IJM");
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(info["writes_enabled"], false);
        assert!(info["project"].is_null());

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("joaat"),
            serde_json::json!({"name": "Hello"}),
        );
        assert_eq!(status, 200, "{value}");
        let info = &value["result"]["structuredContent"];
        assert_eq!(info["hex"], format!("{:08X}", crate::rpf::joaat("Hello")));
        assert_eq!(info["unsigned"], crate::rpf::joaat("Hello"));
        assert_eq!(info["case_sensitive"], false);

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("joaat"),
            serde_json::json!({"name": "Hello", "case_sensitive": true}),
        );
        assert_eq!(status, 200, "{value}");
        let info = &value["result"]["structuredContent"];
        assert_eq!(
            info["hex"],
            format!("{:08X}", crate::rpf::joaat_case_sensitive("Hello"))
        );
        assert_ne!(info["unsigned"], crate::rpf::joaat("Hello"));

        let (status, value) = call(
            &endpoint,
            &token,
            "tools/call",
            Some("agent_status"),
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
        assert_eq!(
            value["result"]["structuredContent"]["last_activity"]["tool"],
            "joaat"
        );
    }

    #[cfg(windows)]
    #[test]
    fn persists_a_protected_token() {
        let temp = tempfile::tempdir().unwrap();
        let first = load_or_create_token(temp.path());
        let second = load_or_create_token(temp.path());
        assert_eq!(first, second);
        assert!(valid_token(&first));
        let stored = std::fs::read(temp.path().join("ijm-token")).unwrap();
        assert_ne!(stored, first.as_bytes());
        std::fs::write(temp.path().join("ijm-token"), b"broken").unwrap();
        let third = load_or_create_token(temp.path());
        assert!(valid_token(&third));
        assert_ne!(third, first);
    }

    #[test]
    fn rotated_tokens_replace_the_live_credential() {
        let temp = tempfile::tempdir().unwrap();
        let mut host = IjmHost::start(0, None).expect("start IJM");
        let old = host.token().to_owned();
        let new = rotate_token(temp.path()).expect("rotate token");
        assert!(valid_token(&new));
        assert_eq!(load_or_create_token(temp.path()), new);
        host.set_token(new.clone());
        let (status, _) = call(
            host.endpoint(),
            &old,
            "tools/list",
            None,
            serde_json::json!({}),
        );
        assert_eq!(status, 401);
        let (status, value) = call(
            host.endpoint(),
            &new,
            "tools/list",
            None,
            serde_json::json!({}),
        );
        assert_eq!(status, 200, "{value}");
    }

    #[test]
    fn rate_limiter_bursts_and_refills() {
        let start = Instant::now();
        let mut limiter = RateLimiter::new(start);
        for _ in 0..RATE_BURST {
            assert!(limiter.allow(start));
        }
        assert!(!limiter.allow(start));
        let refill = start + Duration::from_millis(100);
        assert!(limiter.allow(refill));
        assert!(limiter.allow(refill));
        assert!(!limiter.allow(refill));
        assert!(limiter.allow(start + Duration::from_secs(1)));
    }

    #[test]
    fn tokens_compare_in_constant_time() {
        assert!(constant_time_eq(b"same", b"same"));
        assert!(!constant_time_eq(b"same", b"diff"));
        assert!(!constant_time_eq(b"same", b"same-longer"));
    }
}
