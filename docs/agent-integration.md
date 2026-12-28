# IJM — Interstellar Joystick Machine

Status: implementing. This document records the design research for **IJM**
(星际摇杆机, *Interstellar Joystick Machine*): a manually enabled MCP server
inside the running VICE GUI, plus the official Agent Skill that teaches an
agent how to use it.

VICE is the application. IJM is the agent bridge inside it. Public identifiers
use `ijm`: the MCP server name, Skill name, crate/module prefix, and settings
section. MCP tool names therefore become `mcp__ijm__<tool>`.

## Current implementation (2026-12-08)

- Phase 0 protocol spike passed with `rmcp` 3.12.1: current `2026-07-28`
  `tools/list`, SEP-2640 `skills/list`, bearer auth, and Host/Origin rejection.
- The first in-app slice is in `crates/vice-app/src/ijm.rs`: loopback
  Streamable HTTP, per-session 256-bit bearer token, manual Settings toggle,
  active-project state, and the read tools `project_info`, project listings,
  `search`, `file_info`, `read_text`, `checksum`, archive listing and
  entry inspection, WTD/YTD preview, and WDR/WDD information/preview.
- The bundled `skills/ijm` SkillCatalog is served over MCP from the same folder
  that the build copies beside the executable.
- Guarded write tools now cover text writes, project rename/folder/delete,
  archive extract/replace/add/delete, and WTD/YTD texture replace/add plus WTD
  rename/delete. They require the session write toggle and `confirm: true`,
  reuse VICE's verified archive/dictionary writers, and keep `.vice.bak`
  backups. Successful writes mark the UI for a refresh.
- The server is session-only: it is not auto-started, and the user enables IJM
  manually. The token is stable across runs, stored DPAPI-protected in the VICE
  settings folder on Windows and shown/copied from Settings. Write permission
  remains session-only.
- To keep the first slice reviewable, the transport and service boundary start
  inside `vice-app` with no GPUI calls in the tool handlers. The
  `vice-formats`/`vice-service` extraction remains the target once the tool
  surface stabilises; it has not been done yet.
- Agent archive writes now share the GUI's per-archive lock, so a UI rewrite and
  an agent rewrite cannot race over the same backup.
- The bearer token can be rotated from Settings without restarting the server;
  the new token is persisted immediately and the old one stops authenticating.
- `restore_backup` restores a project file from its `.vice.bak` and makes the
  pre-restore content the next backup, so the call is reversible.
- `list_changes` filters the activity ledger to writes that returned a backup,
  including the target, backup path, and result SHA-256, so an agent can undo a
  specific change with `restore_backup`.
- `archive_extract_folder` extracts a subtree without overwriting, skipping
  encrypted, oversized, and unsafe entries. It is bounded by `max_files`
  (200 default, 1000 cap), a 2 GiB total byte cap, and a 100-path result list.
- `reveal_in_vice` queues a file or archive-entry selection for the UI thread;
  the GUI drains it on its refresh tick and opens the browser or archive view.
- `agent_status` reports version, uptime, project, write policy, and the last
  call; `joaat` hashes names. Both work without an open project.
- `preview_in_vice` opens the texture preview for a `.dds` or the model
  viewport for a `.wdr`, in the project or inside an archive. Archive entries
  are read through the scheduler with the same cancellation and size limits.
- `texture_export_dds` writes a dictionary texture, or copies a DDS file, to a
  new project `.dds`; it refuses existing destinations.
- `texture_export_all` exports every texture of a WTD/YTD to an existing project
  folder with sanitized unique names, skipping existing files and bounding the
  result like folder extraction.
- `texture_add_many` appends up to 64 DDS textures to a WTD/YTD in one verified
  rewrite, with unique names and one `.vice.bak`.
- `delete_entries` validates up to 100 project paths (manifest protection,
  duplicates, existence) before recycling anything, then reports per-path
  failures.
- `texture_rename` and `texture_delete` now work for YTD as well as WTD; both
  rebuild the hash, pointer, struct, and name tables and keep the last texture.
  The YTD surface exposes Rename and Delete in its toolbar like WTD.
- CI packages the Release executable with `locales/`, `skills/`, and the
  license/notice files as the `vice-windows` artifact.
- Still pending: additional batch operations and deeper preview surfaces.
- Clean production coverage after the IJM handlers landed is 82.25% lines,
  76.60% functions, and 81.17% regions; the CI floors remain 80% / 75% / 78%.

## Product decision

The integration is **manual and GUI-hosted**:

- The user opens VICE normally and turns on **IJM** in Settings.
- VICE listens on loopback only and exposes a Streamable HTTP MCP endpoint.
- MCP clients connect to that running instance; VICE is never launched by the
  client and no second executable is distributed.
- The server is off by default. No project is exposed until the user turns it
  on.
- Agent operations are scoped to the **currently open project**. The agent
  cannot open another project or address arbitrary filesystem paths.
- The official Skill ships only with VICE. It is also served through MCP, so a
  supporting client can discover it without a marketplace install.

## Why this shape

The alternatives were considered:

| Shape | Trade-off |
| --- | --- |
| Client-launched stdio server | Simple and universal, but does not share the running GUI and starts a second VICE process. |
| GUI-hosted Streamable HTTP | Shares the open project and UI state; requires Settings, authentication, and lifecycle work. **Chosen.** |
| Named pipe bridge | Windows-friendly, but needs a second bridge process and non-standard client configuration. |
| Remote HTTP service | Rejected: no need for network exposure, authentication complexity, or a server component. |

Prior art supports the chosen shape. UnityMCP’s in-Editor server exposes a
single `127.0.0.1` Streamable HTTP endpoint with a bearer token and a discovery
descriptor, with no second process. `rust-blender-mcp` uses typed tools,
transactional operations, grouped capabilities, and read-only/execution
policies. VICE will copy the architectural ideas, not the code.

## Research summary

### Protocol and SDK

- Current MCP revision: `2026-07-28`. Streamable HTTP uses one POST endpoint,
  request-scoped JSON or SSE responses, per-request metadata headers, and no
  protocol-level sessions. GET and session IDs from earlier revisions remain
  only for backward compatibility.
- Use [`rmcp`](https://github.com/modelcontextprotocol/rust-sdk) 3.12.1
  (Apache-2.0). It provides Streamable HTTP server/client transports, typed
  tool macros, resources, protocol negotiation, Host/Origin validation, and
  the SEP-2640 Skills extension.
- rmcp’s HTTP config can bind loopback, validate `Host` and `Origin`, enable
  legacy sessions for older clients, and cap request bodies. The server will
  keep legacy session compatibility because not every MCP client has moved to
  `2026-07-28` yet.
- Claude Code currently expects MCP revision `2026-07-28` or later over HTTP.
  Its config supports `"type": "http"`, `url`, and static
  `Authorization` headers. Tool names become `mcp__ijm__<tool>`.
- MCP Inspector is the reference test client. Its CLI supports authenticated
  HTTP calls, `tools/list --strict`, and
  `skills/list --verify --require-digests`.

### Skills

- [Agent Skills](https://agentskills.io/specification): a skill is a directory
  with `SKILL.md` and optional `references/`, `scripts/`, and `assets/`.
  Frontmatter requires `name` and `description`; `name` must match the folder.
  Keep `SKILL.md` under 500 lines and use progressive disclosure.
- The MCP [Skills extension](https://modelcontextprotocol.io/extensions/skills/overview)
  (SEP-2640) serves skills over MCP resources. `rmcp` has beta support through
  its `skills-fs` feature and `SkillCatalog`; Claude Code supports MCP skills
  from v2.1.331 under the documented plan/model conditions. The physical
  `skills/ijm/` folder remains the portable fallback for other clients.
- Claude Code truncates tool descriptions and server instructions; server
  instructions and upfront tool descriptions cap at 4,096 characters. Detailed
  workflows belong in the Skill and its references, not in every tool
  description.
- Claude Code output limits matter for tool design: HTTP responses over 16 MiB
  fail, large text results are saved to a file after 50,000 characters, and
  image results are supported inline and saved to disk. VICE tools must
  paginate and return PNGs rather than large JSON blobs.

### Security

- Bind only to `127.0.0.1`; never `0.0.0.0`.
- Require a bearer token on every request. The token is a credential: it must
  not appear in logs, URLs, tool results, or chat; expose it only in Settings
  and a copyable client configuration.
- Validate `Origin` and `Host` to prevent DNS rebinding. Native clients may
  omit `Origin`; browser origins are rejected unless explicitly loopback.
- Treat all tool arguments as untrusted. Resolve only project-relative paths
  through `Project`, reject traversal, links, device names, and absolute paths.
- Rate-limit and cap concurrent operations/body size. The MCP spec requires
  access control and rate limiting; loopback is not an authorization boundary.
- Never expose archive keys, game executable paths, decrypted temp copies, or
  `.vice-dec-*` paths. Keys stay in memory and are zeroized.
- Writes are the highest-risk surface. They require an explicit write policy,
  confirmations, preconditions, backups, verification, and a shared write lock
  with the GUI.

## Component architecture

```text
Agent client (Claude Code, Claude Desktop, Cursor, ...)
        │  Streamable HTTP POST /mcp + Bearer token
        ▼
┌───────────────────────────── vice-app.exe ─────────────────────────────┐
│  GPUI UI thread                         tokio HTTP runtime thread      │
│  Settings / activity / approvals        rmcp server + auth middleware   │
│         │  UI events (refresh/status)            │                      │
│         └────────────── AgentBridge ─────────────┘                      │
│                              │                                           │
│                       vice-service (headless)                           │
│             project state · operation locks · cancellation              │
│                              │                                           │
│                 vice-formats + vice-core                                │
│            RPF/IMG · WTD/YTD · WDR/WDD · RDR · DDS · text               │
└─────────────────────────────────────────────────────────────────────────┘
```

The transport stays out of the GPUI layer. `vice-app` is a binary-only crate
today, so headless code must not try to depend on it. The recommended split is:

1. **`vice-core`** — existing project, manifest, entries, text, SHA-256,
   settings. Stays the base.
2. **`vice-formats`** — move headless format code from `vice-app`: game keys,
   RPF/IMG, DDS, WTD/YTD, WDR/WDD, RDR, Joaat, archive search helpers.
   Extract `*Surface` structs and `RenderImage`/`FocusHandle` imports back into
   `vice-app`.
3. **`vice-service`** — a headless façade with owned DTOs, stable error codes,
   path resolution, archive-key lifecycle, write locks, backup/atomic-swap
   helpers, preview decoding, and cancellation.
4. **`vice-ijm`** — rmcp transport, auth/Origin/Host policy, SkillCatalog,
   tool schemas and handlers. No GPUI.
5. **`vice-app`** — GUI composition root: Settings, lifecycle, Activity view,
   UI event bridge, optional reveal/preview actions.

Internal crates still compile into the single `vice-app.exe`; no extra
executable or marketplace distribution is introduced.

## Threading and lifecycle

- The MCP server runs on a dedicated Tokio runtime thread owned by an
  `AgentHost` handle stored in `Shell`.
- Tool handlers are async; format/file work runs on the Tokio blocking pool or
  a dedicated service worker, never on the GPUI thread.
- `AgentService` is `Send + Sync` and holds:
  - `Arc<RwLock<Option<Project>>>` for the active project;
  - a shared per-path write-lock registry used by both GUI and agent;
  - a policy snapshot (writes enabled, local-key setting);
  - a bounded activity log and a UI event sender.
- The GUI posts project changes at `Shell::load` success and clears the state
  in `select_game`/`close`. It drains agent events on a timer and refreshes the
  asset browser/surfaces as needed.
- The server starts on startup only when the saved toggle is on, on toggle, and
  stops on toggle off, project close, or app exit. Bind failure is shown in
  Settings; it must not crash the GUI.
- `AgentHost` holds the cancellation token and joins the runtime with a
  timeout. Decrypted temp files are cleaned up on cancellation/failure.

## Transport, endpoint, and authentication

- Endpoint: `POST http://127.0.0.1:<port>/mcp`; default port `48620`,
  configurable in Settings.
- Protocol: Streamable HTTP, current revision with legacy-session fallback.
  JSON responses for simple calls; SSE only when a handler emits progress.
- Auth: `Authorization: Bearer <token>` on every request; 401 on missing or
  wrong token.
- Token: 256-bit random, generated by VICE, shown only in Settings, rotatable.
  Persist encrypted with Windows DPAPI under `%LOCALAPPDATA%\VICE`; never write
  it to project files or logs.
- `Host` must be `127.0.0.1:<port>`/`localhost:<port>`. `Origin`, if present,
  must be the matching loopback origin. Reject other origins with 403. No CORS.
- Request body cap: 8 MiB (start conservative; writes use project-relative
  source files, not large base64). Response cap: below Claude Code’s 16 MiB
  limit. Concurrency cap: 2 heavy operations. Add a simple per-minute request
  limit.
- No token in query strings. No remote access, TLS, or OAuth in v1; a static
  bearer header is the local-only policy. If OAuth is added later, it will be
  a separate milestone.

The Settings pane will provide a copyable Claude Code entry:

```json
{
  "mcpServers": {
    "ijm": {
      "type": "http",
      "url": "http://127.0.0.1:48620/mcp",
      "headers": {
        "Authorization": "Bearer ${IJM_MCP_TOKEN}"
      }
    }
  }
}
```

The pane will also show the exact token and a `claude mcp add ... --header`
command for users who do not use `.mcp.json`.

## Tool surface

Tool names are stable, typed, and project-relative. The server name is `ijm`,
so clients expose `mcp__ijm__<tool>`. Results use structured JSON plus a short
text summary; images are MCP `image/png` content. Lists paginate.

### Read tools

| Tool | Purpose |
| --- | --- |
| `project_info` | Active project, game, root identity, agent policy, skill version. |
| `current_context` | Current folder, selected files, open archive/entry, active surface. |
| `list_entries` | Project directory listing with sizes/kind/modified time. |
| `search` | Filename/content/archive search with scope, limits, and cursors. |
| `file_info` | Size, type, header summary, optional SHA-256. |
| `read_text` | UTF-8 text, line/byte offsets, 1 MiB cap. |
| `read_bytes` | Bounded binary range as base64, with a strict size cap. |
| `checksum` | SHA-256 for project files/folders. |
| `archive_list` | Archive header and entries for a project-relative archive. |
| `archive_entry_info` | Resource/container metadata for one inner path. |
| `archive_read_bytes` | Bounded stored bytes for one inner path. |
| `dictionary_textures` | YTD/WTD texture names, dimensions, format, mips. |
| `texture_preview_png` | Decode a dictionary texture or DDS to PNG. |
| `texture_export_dds` | Export a dictionary texture as DDS (write-policy gated). |
| `drawable_info` | WDR/WDD metadata, mesh counts, bounds. |
| `drawable_preview_png` | Render the current WDR mesh to PNG. |
| `joaat` | Hash a name with case-insensitive/sensitive policy. |
| `agent_status` | Server/version/uptime/last activity/write policy. |

### Write tools

All write tools are unavailable unless the session write policy is enabled.
They require `confirm: true`, take project-relative paths, use the existing
backup/atomic-verify path, and return the backup path, verification result, and
new SHA-256. Optional `expected_sha256` prevents overwriting a changed file.

| Tool | Purpose |
| --- | --- |
| `write_text` | Replace a UTF-8 project text file with baseline checks. |
| `rename_entry` | Rename a project file/folder. |
| `create_folder` | Create a project folder. |
| `delete_entry` | Delete a project file/folder (policy/confirmation). |
| `archive_extract` | Extract an entry/folder to a project-relative destination. |
| `archive_replace` | Replace a binary/resource entry from a project source file. |
| `archive_add` | Add a project file/resource to an inner folder. |
| `archive_delete` | Delete an archive entry/folder. |
| `archive_restore_backup` | Restore the `<archive>.vice.bak` backup. |
| `texture_replace` | Replace a dictionary texture from a project DDS. |
| `texture_add` | Add one or more DDS textures with names. |
| `texture_rename` | Rename a WTD texture (YTD is not implemented yet). |
| `texture_delete` | Delete a WTD texture (last texture is refused). |

Unsupported format operations are not advertised as tools: YTD rename/delete,
nested-archive writing, and encrypted `.ysc` replacement need format work
first. The Skill must state this instead of promising them.

### UI tools (phase after the data API)

- `reveal_in_vice` selects a project file or archive entry and brings the
  matching surface forward.
- `open_preview` opens the texture/model preview for the current selection.

These require a GPUI-thread command queue and will be added after read/write
tools are stable.

## Write policy and confirmations

The project has full write capability, but writes are deliberately controlled:

- Write access is **off by default and session-only**. The user enables it in
  Settings for the current VICE session; restarting VICE turns it off.
- Every destructive tool requires `confirm: true` in its arguments.
- The MCP client still shows its own tool approval; VICE does not rely on it.
- A future option can require an in-app approval modal. It is not in the first
  implementation.
- A single shared write lock serializes GUI and agent writes per path; a second
  writer gets a retryable busy error.
- Before a write, VICE verifies the project generation and optional expected
  hash. After a write, it reparses/verifies the result, refreshes the UI, and
  records the action in the activity log.
- Agent writes are refused if the target is a dirty file in the editor until
  the user saves or closes it.
- Delete uses the same policy as the GUI; the Recycle Bin path remains the
  default on Windows.

This preserves “full write” capability while keeping the manual, controllable
model the project wants.

## Official Skill

Source layout:

```text
skills/ijm/
├── SKILL.md
└── references/
    ├── tools.md
    ├── formats.md
    └── workflows.md
```

`SKILL.md` stays under 500 lines, with frontmatter `name: ijm` and a description
that triggers on VICE, IJM, RAGE assets, RPF/IMG, WDR/WDD, WTD/YTD, and
mod-project work. It instructs the agent to:

1. Check that the `vice` MCP server is connected and the project is open.
2. Use `current_context`/`project_info` before asking the user where to go.
3. Prefer VICE tools over raw binary parsing or shell tools.
4. Use project-relative paths; never absolute paths or paths outside the
   project.
5. Preview/inspect before editing; explain destructive operations and obtain
   confirmation.
6. Verify with checksums and post-write parse results.
7. Never handle archive keys, game executables, or decrypted temp files.
8. State unsupported operations honestly.

The build script copies `skills/` beside the executable. The MCP server loads
the same directory with `SkillCatalog` and declares the SEP-2640 extension, so
Claude Code can list/activate it without installation. Clients that do not
support MCP skills can copy the bundled folder to their skills directory. No
marketplace or network distribution is added.

Validation: `skills-ref validate skills/ijm`, plus MCP Inspector
`skills/list --verify --require-digests` in the integration test harness.

## Headless refactor

The audit shows that format kernels are almost entirely GPUI-free; only the
surface structs at the ends of the modules pull in GPUI. The refactor is
therefore mechanical but must be done before MCP code is added:

1. Create `vice-formats`; move `game_keys`, `rpf`, `texture`, `wtd`, `ytd`,
   `wdr`, `rdr`, `checksum`, and pure search/Joaat helpers. Leave
   `*Surface`, `RenderImage`, `FocusHandle`, and UI state in `vice-app`.
2. Move shared write/read/key helpers from `shell.rs` into `vice-service`:
   key cache, archive read/decrypt, extract planning, write/verify/commit,
   backup helpers, dictionary file writes, preview decode, folder checksums,
   archive search collector, and text/project operations.
3. Keep test fixtures with the headless crates. The existing RPF/IMG/WTD/YTD/
   WDR/DDS fixtures and `vice-core` tests are sufficient for service tests;
   real-game tests stay opt-in through `VICE_REAL_ROOT`.
4. Replace localization helpers in the service with stable error codes and
   English messages. UI text and `Feedback` stay in `vice-app`.
5. Add a shared per-path write lock registry. Do not reuse the Shell-only
   `archive_writes` set for agent writes.

Known unsupported or gated operations from the audit: YTD rename/delete,
nested-archive writes, encrypted `.ysc` replacement, editor entity workflows,
file pickers, and UI presentation. The MCP tool list must not claim them.

## Settings and UI

Add a **Settings → IJM (星际摇杆机)** section with four-language strings:

- Toggle: **Enable agent integration** (off by default)
- Port (validated; default 48620)
- Status: stopped/running, endpoint, bind error, last request time
- Token: masked by default; **Reveal**, **Copy token**, **Rotate token**
- **Allow agent writes for this session** (off by default; warning text)
- **Copy Claude Code configuration** / **Copy `claude mcp add` command**
- Activity: last N tool calls with time, tool name, result, duration; clear
- Skill: version and path/install hint

No native folder dialogs are needed. The UI uses the existing settings
components, clipboard helpers, and a confirmation prompt for token rotation.
The About window’s dependency/license list must add `rmcp` (Apache-2.0), `tokio`
(MIT), `axum` (MIT), and any new direct dependencies.

## Testing and CI

- Service unit tests: DTOs, path confinement, size caps, cancellation, locks,
  key zeroization, backup/verify, and write-policy behavior.
- Integration tests: start the actual HTTP server on an ephemeral loopback
  port with a temp project, connect with an rmcp client, test auth, wrong
  Origin/Host, pagination, read tools, write tools, archive/dictionary writes,
  and skill discovery.
- MCP conformance checks: `tools/list --strict`, `skills/list --verify
  --require-digests` through MCP Inspector or the Rust client harness.
- GPUI tests: toggle start/stop, setting persistence, token rotation, project
  switch clears/updates the active project, and event-driven refresh.
- Windows CI: extend the existing strict job; keep coverage floors meaningful
  after the refactor. Add no extra runtime to the shipped app.
- Manual smoke test with Claude Code once the endpoint is available; verify
  `mcp__ijm__*` tools, image results, timeouts, and reconnection after
  toggling the server.

## Implementation phases

0. **Protocol spike** — a throwaway rmcp server on loopback with bearer auth,
   one tool, and a Claude Code/MCP Inspector connection. Confirms protocol
   version, auth headers, and Origin behavior before touching VICE.
1. **Headless boundary** — create `vice-formats` and `vice-service`, move
   kernels, keep strict checks green. No behavior change.
2. **Agent service** — project state, DTOs, read operations, path checks,
   locks, cancellation, tests.
3. **MCP host** — rmcp HTTP adapter, auth, Settings/token/lifecycle, read
   tools, PNG previews, activity events.
4. **Full write** — write tools, session write policy, confirmations,
   post-write verification, shared locks, UI refresh, dirty-editor checks.
5. **Skill and UX** — `skills/ijm`, SkillCatalog over MCP, settings copy
   helpers, activity view, reveal/preview UI tools.
6. **Hardening** — DPAPI token storage, rate limits, output caps, tests,
   licenses, CI packaging (exe + locales + skills).

## Lessons adopted from the LaBunbun notes

The LaBunbun development notes (`docs/dev/mcp.md`, `tools.md`,
`output-limits.md`, `crash-consistency.md`, `checkpoint-ledger.md`, and
`error-handling.md`) were reviewed before extending IJM. The following changes
come directly from those failure modes:

- Every tool now declares MCP annotations: read tools set
  `readOnlyHint: true` and `openWorldHint: false`; destructive writes set
  `readOnlyHint: false` and `destructiveHint: true`. Clients must treat these as
  hints, not guarantees, but an unannotated tool is fail-closed and cannot be
  admitted as read-only.
- The persisted bearer token is written through a synced sibling temp file and
  rename, not an in-place write, so a killed process cannot leave a torn
  credential. It is DPAPI-protected on Windows.
- Archive write-lock keys are canonicalized before insertion. Two spellings of
  one archive (case, junction, or Windows 8.3 short name) must not acquire two
  locks.
- Tool results remain bounded: lists paginate, text reads are paged, previews
  are images, and error values are short. The MCP client still owns its call
  timeout and result cap.
- HTTP request bodies are capped at 4 MiB, and at most four tool calls run at
  once. Excess calls wait instead of starting more blocking file work.
- Tool calls use a token bucket: a burst of 60, refilled at 20 per second.
  Excess calls return a normal tool error asking the agent to retry shortly.
- The IJM skill states that a write must be preceded by inspection and explicit
  approval; the server separately enforces the session write toggle and
  `confirm: true`.
- Text writes are read-before-write gated. `read_text` and `checksum` record the
  observed SHA-256 per normalized project path; `write_text` refuses a target
  that was not read and refuses a digest that no longer matches the file. The
  same digest is returned to the agent and is accepted as `expected_sha256`.
- Settings → IJM shows a bounded agent activity list (latest 32 calls: time,
  tool, OK/failed, duration). Rows that returned a backup also offer Restore,
  which swaps the file with its `.vice.bak` from the UI thread; this path is a
  direct user action and does not need the agent write policy. The GUI wakes on
  a dirty flag rather than polling the list.

## Open decisions

- Token persistence: DPAPI-encrypted token (recommended) versus a token that
  changes every launch.
- Write access: off per session (recommended for control) versus remembered.
- UI tool scope: include `reveal_in_vice`/preview in the first release or add
  after data tools.
- In-app write approval: later option, or required from the first write release.
- Branch strategy: develop the refactor and agent host on a feature branch and
  use the protected-main CI gate, or land it in small main commits.

## References

- MCP specification 2026-07-28:
  https://modelcontextprotocol.io/specification/2026-07-28/
- Streamable HTTP:
  https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http
- MCP tools:
  https://modelcontextprotocol.io/specification/2026-07-28/server/tools
- MCP security best practices:
  https://modelcontextprotocol.io/specification/2026-07-28/basic/security_best_practices
- MCP Skills extension:
  https://modelcontextprotocol.io/extensions/skills/overview
- Agent Skills specification:
  https://agentskills.io/specification
- rmcp:
  https://github.com/modelcontextprotocol/rust-sdk
- MCP Inspector:
  https://modelcontextprotocol.io/docs/tools/inspector
- Claude Code MCP:
  https://code.claude.com/docs/en/mcp
- Claude Code skills:
  https://code.claude.com/docs/en/skills
- UnityMCP in-Editor HTTP server:
  https://github.com/isuzu-shiranui/UnityMCP
- rust-blender-mcp:
  https://github.com/EL4CTEO/rust-blender-mcp
- Coplay Unity MCP:
  https://github.com/CoplayDev/unity-mcp
