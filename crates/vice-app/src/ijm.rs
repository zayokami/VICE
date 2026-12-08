//! IJM (Interstellar Joystick Machine): the agent bridge hosted by a running
//! VICE process. The server is loopback-only, authenticated with a per-session
//! bearer token, and scoped to the project currently open in VICE.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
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
}

impl IjmState {
    fn project(&self) -> Option<Project> {
        self.project
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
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
            write_access: false,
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

    fn project(&self) -> Option<Project> {
        self.state.project()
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
