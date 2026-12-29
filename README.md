<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/VICE_Ver_Banner_Transparent_Dark.png">
    <img src="assets/VICE_Ver_Banner_Transparent.png" alt="VICE — VI Command and Edit" width="100%">
  </picture>
</p>

# VICE — VI Command and Edit

[![CI](https://github.com/zayokami/VICE/actions/workflows/ci.yml/badge.svg)](https://github.com/zayokami/VICE/actions/workflows/ci.yml)

**A mod and asset tool for RAGE engine games.**

VICE is a native Windows workbench for people who mod Rockstar's RAGE engine games. Open a mod project, find the file you need, check that it is the right one, and copy its project-relative path into a script or config file. VICE is written in Rust with GPUI and GPUI-Kit.

A project is an ordinary folder of mod files with a small manifest, so you can move it to another drive and reopen it from its manifest. Browsing, verifying, and editing work on the files in the project folder.

## Supported games

| Series | Games |
|---|---|
| Grand Theft Auto | IV: The Complete Edition · V Legacy (PC) · V Enhanced (PC) · VI (future release) |
| Red Dead Redemption | Red Dead Redemption (PC), including Undead Nightmare · Red Dead Redemption 2 (PC) |
| Max Payne | Max Payne 3 |

The game you pick is saved in the project manifest. Every game gets the same workspace: browsing, file properties, SHA-256 checksums, and text editing, plus the archive and texture formats listed below.

## Features

- **Browse.** A three-pane workspace: folder tree, file list, and Properties. Sort by name, type, size, or modified time, and filter the current folder by filename.
- **Verify.** Check the project-relative path, exact byte count, and modification time. Calculate a file's SHA-256 on demand, hash a whole folder and its subfolders into a copyable report, and compare that report with a published checksum manifest.
- **Archives.** Open RPF7 (GTA V Legacy), RPF2/RPF3 (GTA IV), RPF4 (Max Payne 3), RPF6 (Red Dead Redemption), and GTA IV IMG3 `.img` archives. Browse their folders and files, filter a folder by name, extract files or folders into the project, and edit entries: replace a file, add files or folders (including drag-and-drop), or delete a file/folder. Edits keep a `.vice.bak` backup, and archived `.rpf` files can be opened and edited as nested archives. Encrypted GTA IV, GTA V Legacy (AES), Red Dead Redemption, and Max Payne 3 archives can open with a key read from your own local game executable.
- **Edit.** Open UTF-8 text and config files in tabs, with JSON, TOML, and Lua highlighting. Save with conflict detection, find and replace in the active file, and line commands. Unsaved drafts are checkpointed every five seconds and offered for restoration after an unexpected close.
- **Preview textures.** Select a DDS file to see its dimensions, format, mip count, depth, layers, and cubemap flag, then open it in an explicit preview surface. GTA V Legacy `.ytd` and GTA IV `.wtd` texture dictionaries open as a browsable list with a preview of each texture. Textures can be replaced, added, renamed, deleted, or exported, and the previous dictionary backup can be restored from the surface toolbar.
- **Hash names.** The **Hash Generator** computes the 32-bit Joaat hash RAGE uses for vehicles, weapons, and archive entries, with case-sensitive and case-insensitive forms and hex, unsigned, or signed output.
- **Command palette.** Press Ctrl+Shift+P or use the title-bar command button to filter and run navigation, project, and view commands with the keyboard. Shortcuts are shown inline.
- **MOD.** The **MOD** tab manages `.oiv` packages installed into the open project, or into a game folder you choose when no project is open (the folder is remembered). Drop `.oiv` files or use **Install .oiv…**, review the file operations, then confirm. Installed mods keep rollback backups and can be removed to restore the previous files. See [docs/mod-manager.md](docs/mod-manager.md) for the supported `.oiv` subset and storage layout.
- **Responsive.** File reads, archive and key scans, texture previews, checksums, and extraction share one priority scheduler. Opening an archive or starting a preview can cancel lower-priority hashing instead of waiting behind it, and repeated requests replace superseded work.
- **Desktop-native.** Full keyboard control, dark and light themes, and Chinese and mixed-language paths.
- **Multilingual.** The interface comes in English, Simplified Chinese, Traditional Chinese, and Russian.

## Agent bridge (IJM)

IJM — Interstellar Joystick Machine — is VICE's built-in bridge for agent tools such as Claude Code. It hosts a loopback MCP server inside the running VICE process, scoped to the project currently open, and ships an Agent Skill under `skills/ijm`. It is off by default and never starts on its own.

Enable it in **Settings → IJM**, then copy the endpoint, bearer token, or ready-made client configuration from the same section. The server listens only on `127.0.0.1`, requires the bearer token on every request, and rejects foreign `Host` and `Origin` values. The token is stored DPAPI-protected on Windows and can be rotated without restarting the server.

Writes are a separate opt-in for each session: **Allow agent writes** resets when VICE restarts. Every write also requires `confirm: true` after you approve the exact target. VICE keeps a `.vice.bak` next to the previous file, verifies archive rewrites before swapping them in, and refreshes the browser after a successful write. Text edits are read-before-write gated by SHA-256, and `list_changes` plus `restore_backup` make changes reversible. The recent-call list in Settings also offers **Restore** for any row that kept a backup.

The bridge can browse and search project files, read text and checksums, inspect archives, texture dictionaries, and WDR drawables, return PNG previews, edit text, rewrite archives and dictionaries, extract folder subtrees, export DDS files, reveal entries in the VICE window, and open texture or model previews. See [docs/agent-integration.md](docs/agent-integration.md) for the design and tool surface, and [skills/ijm/SKILL.md](skills/ijm/SKILL.md) for the agent workflow.

## Get started

On Windows, install the Rust MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, and CMake. The workspace is tested with Rust 1.100.1 on `x86_64-pc-windows-msvc`. From the repository root, run:

```powershell
cargo run --locked -p vice-app
```

1. **Pick a game.** On Home, choose a game. Click a series title to collapse or expand it; VICE remembers which series you collapsed. On wide windows, recent projects sit to the right of the game list.
2. **Create a project.** Press **Ctrl+Shift+N** to open the in-app project picker. Browse or type the game's installation folder, then name a new project folder inside it. VICE creates that folder and a binary `project.VICEPF` manifest that records the project ID, name, and game. If the chosen folder does not contain the game's executable, VICE warns but lets you continue. The picker stays inside VICE; no File Explorer window opens.
3. **Add files.** Copy your mod files in with File Explorer, then click **Refresh** in VICE.
4. **Reopen later.** Pick the project under **Recent Projects** on Home, or press **Ctrl+O** and choose its `.VICEPF` file. VICE restores the game recorded in the file.

The manifest travels with the project. Preferences and recent projects stay on your machine under `%LOCALAPPDATA%\VICE`. Each save keeps the previous good copy as `settings.json.bak` or `history.json.bak`; if the main file is damaged, VICE loads that backup and says so. If a recent project has moved, click it and use **Choose Project File…** to locate the manifest; **Remove from Recents** drops the entry and leaves the files on disk. Legacy `vice.project.json` files still open and keep their original format.

## Using the workspace

### Browse

- Select a folder in the tree to list it. In the tree, **Left** and **Right** collapse and expand a folder.
- Double-click a folder in the list, or press **Enter**, to open it. **Backspace** goes up one level.
- Click **Name**, **Type**, **Size**, or **Modified** to sort. Click the same heading again to reverse the order. Folders stay first, and entries with unreadable metadata stay last.
- Press **Ctrl+F** to filter the current folder by filename or extension, such as `.dds`. Matching ignores case. **Enter** moves to the results, and **Esc** clears the filter.
- Press **Ctrl+Shift+F**, or click the folder-search button in the toolbar, to search the whole project. Type part of a file or folder name, or a path such as `stream/textures`. **Files** searches the project folders, **Archive contents** searches inside every readable `.rpf` and IMG3 `.img`, and **Everything** searches files and archives. **Text contents** searches inside scripts and other text assets (Lua, meta, XML, JSON, TOML, YAML, and similar) and lists each matching line with its file, line, and column; opening a result jumps the editor to that line. Content matching ignores ASCII case, skips files over 2 MiB and non-UTF-8 data, and stops at 1,000 matching lines. Archive results show the archive and inner folder; opening one takes you to that entry in the archive. Encrypted archives are read with a key from your local game files when available; archives that cannot be opened are counted as skipped. Results show each match with its folder and size. Press **Enter** to move to the results, then **Enter** again, or double-click a result, to open it. **Esc** returns to the list. VICE reads the project once per search session; **Refresh** reads it again. Links are listed but not followed, and folders that cannot be read are skipped with a notice.
- Hide **Folders** or **Properties** from their pane headers, and bring them back from the file-list toolbar. In a narrow window, **Properties** temporarily replaces the list and returns you to the same row.

### Verify

- Use **Up** and **Down** to compare files. Properties updates in place and shows the path, the size with its exact byte count (for example, 682.8 KiB (699,192 bytes)), and the modification time in your local time zone, as File Explorer does.
- Press **Ctrl+C**, or click **Copy Relative Path**, to copy the selected file's project-relative path. Right-click any row for the same command. **Ctrl+click** adds or removes rows, **Shift+click** selects a range, and **Ctrl+A** selects every visible row. With more than one row selected, the context menu copies all paths, hashes only the selected files in a checksum report, or exports the selected files into a chosen folder without overwriting existing ones. The status line shows how many rows are selected.
- Press **F2** or choose **Rename…** to rename the selected file or folder; **Delete** or **Delete…** asks for confirmation and moves it to the Recycle Bin. **New Folder** in the toolbar or a folder's context menu creates a folder in that location. Names follow Windows filename rules, links are never followed, and an existing entry is never overwritten.
- Under **SHA-256**, click **Calculate** to hash the bytes on disk, then **Copy SHA-256** to copy all 64 lowercase hex digits. Selecting another file or refreshing cancels a pending calculation. Use **Recalculate** after an external change.
- Selecting a RAGE resource file adds a **Resource** section to Properties. `RSC7` files show the resource type version, the uncompressed system and graphics section sizes, the stored body size, and the page flags. GTA IV-era `RSC5` files show the resource type, codec, both section sizes, the uncompressed total, stored body size, and the flags word. Red Dead Redemption resources show their type, flags, stored body size, and decompressed body size; `.wat` action trees also show the root node type, name hash, and child/condition/track counts. Newer Gen9 files (`RSC8`) show their version; VICE does not interpret their size fields. Other files show no Resource section.
- Click **Compare with Reference** and paste the checksum the mod author published. VICE shows whether the calculated SHA-256 matches. Case, spaces, dashes, and a `sha256:` prefix are ignored. The reference stays while you check other files; press **Esc** or the clear button to remove it.
- Click the checksum-report button in the file-list toolbar, or right-click a folder and choose **Checksum report**, to hash every file in that folder and its subfolders. Rows show each file's path, size, and SHA-256 as hashing proceeds; **Copy report** copies standard `hash  path` lines for every successful file. Folders that cannot be read and files that cannot be hashed are counted without stopping the run. **Esc** or **Close** stops a pending run and returns to the list; **Retry** starts again after a folder read error.
- In a checksum report, **Compare manifest** accepts a pasted or loaded list of `hash  path` lines. Each entry is marked matching, mismatched, missing, or unreadable; files the manifest does not list are marked extra. Paths match without case and with either slash, project-relative first and then relative to the report folder. Comments, malformed lines, and duplicates are skipped. Mismatches show the expected and actual digests; **Back to report** returns to the hash list. Manifests are limited to 8 MiB.

### Preview textures

- Selecting a DDS file adds a **Texture** section to Properties with its dimensions, format, mip count, and, when present, depth, array layers, and cubemap flag.
- **Preview Texture** opens the base mip in an explicit centre surface. The image fits the pane without being enlarged past its native size; cubemap faces and array layers are stacked vertically. **Export DDS** in the surface toolbar saves the original file to a folder you choose. **Esc** or **Close** returns to the list.
- BC1–BC7 and the uncompressed formats `image_dds` supports are decoded. A texture that cannot be decoded shows the reason and offers **Retry**. Files larger than 128 MiB are not previewed.
- Standalone `.dds` files are supported. Textures packed inside other RSC7 resources are not decoded yet.
- Selecting a GTA V Legacy `.ytd` adds a **Texture dictionary** section; **Open Texture Dictionary** lists every texture with its dimensions and format and previews the selected one. Use **Up**/**Down** or click a row; **Esc** or **Close** returns to the list. Only RSC7 version 13 (GTA V Legacy) is supported; RSC8 and other versions show a note. Dictionaries over 256 MiB, or with more than 512 MiB of decompressed data, are refused. **Export DDS** writes the selected texture, including its mip chain, to a folder you choose.
- Selecting a GTA IV `.wtd` opens the same kind of texture dictionary. VICE reads the RSC5 resource header and its Deflate-compressed system/graphics sections; only Deflate files are supported, not LZX. The base mip of each 2D texture is previewed; cube and volume textures show their metadata but are not decoded. **Rename…** edits a texture's stored name, and **Delete…** removes it after confirmation; the dictionary always keeps at least one texture. **Export DDS** saves the selected 2D texture to a folder you choose.
- Selecting a GTA IV `.wdr` adds a **Drawable** section with its bounding box and sphere, LOD groups, models, shaders and effects, unique texture references, and geometry/vertex/index/face totals. **Preview Model** decodes the highest-detail LOD and opens an interactive viewport; drag to orbit, scroll to zoom, and press **R** or **Reset view** to return to the default angle. A `.wdd` drawable dictionary lists its entries by hash with aggregate model, shader, geometry, vertex, and texture totals. `.wft` fragment resources are not parsed yet.

### Preview models

- **Preview Model** is available for a selected `.wdr` and for `.wdr` entries inside an archive. The geometry is decoded in the background: vertex declarations, 16- and 32-bit positions, `UByte4`, `Color`, and `Dec3N` elements, and triangle lists, strips, and fans.
- The viewport is VICE's own software rasterizer with flat two-sided lighting and 2× supersampling. It draws the world XYZ axes through the origin and a Z=0 ground grid with adaptive 1/2/5 decimal spacing, plus a lower-left XYZ orientation gizmo; the grid and axes are depth-tested against the mesh. Only the highest-detail non-empty LOD is shown, centered and scaled to its bounds.
- Textures, normals, skin weights, skeleton poses, matrix palettes, and per-model transforms are not applied yet, so the model appears in its bind-pose model space. Files over 256 MiB, unsupported vertex formats, and drawables without triangle geometry show a reason instead. **Esc** or **Close** returns to the asset list or the archive that opened the viewport.

### Browse archives

- Selecting a supported `.rpf` adds an **Archive** section to Properties. **Open Archive** lists the archive's folders and files in the centre pane with their sizes, current folder, item count, and encryption type. Click a folder to enter it; use **Up** or **Backspace** to go back, and **Esc** or **Close** to return to the asset list. **Ctrl+F**, or the filter button, opens a name filter for the current archive folder; the count shows how many of its items match, and clearing the filter restores the full list. **Ctrl+click** toggles entries, **Shift+click** or **Shift+Up**/**Shift+Down** selects a range, and **Ctrl+A** selects every visible entry; the summary shows the selected count. Selecting a `.wdr` or `.wdd` entry reads its metadata in the background and shows a drawable/dictionary summary without extracting it; a `.wdr` entry also offers **Preview Model**, which renders the stored geometry without writing it to the project.
- VICE reads archives whose table of contents is unencrypted: RPF7 with `NONE` or `OPEN` (GTA V Legacy), RPF2/RPF3/RPF4 with no encryption tag (GTA IV, Max Payne 3), RPF6 with no encryption tag (Red Dead Redemption), and IMG3 images with a clear table. RPF3 audio archives list their hashed names, and so do RPF6 entries when their debug name table is unavailable.
- Encrypted RPF2/RPF3 (GTA IV), RPF4 (Max Payne 3), RPF7 with AES (GTA V Legacy), RPF6 (Red Dead Redemption), and GTA IV IMG3 images can open from a local game installation. VICE looks for `GTAIV.exe` or `EFLC.exe`, `MaxPayne3.exe`, `GTA5.exe`, or `rdr.exe` in the project folder and its parents, and in the last game folder chosen in New Project. It reads the key into memory, decrypts the table of contents and names for that read, and never saves, prints, or transmits the key. If no executable or key is found, the archive surface says so. GTA V NG-encrypted archives and RPF8 (Red Dead Redemption 2) / RPF9 (GTA VI) archives are recognised but not read yet; their Properties section names the format and explains why.
- Select a file and click **Extract File** to write it into the project at its inner path; **Extract All** does the same for every readable file in the current folder and below; **Extract Selected** extracts just the selected entries, including the whole subtree of any selected folder. VICE never overwrites an existing file. The entry is written to a temporary file beside the destination, synced, and moved into place only when complete, so an interrupted or failed extraction never leaves a truncated file at the final path. Existing, encrypted, and unsupported files are skipped and counted in the status line; Extract All can be stopped with **Esc** or **Close**. Select a binary or resource entry and click **Replace File…** to substitute a file from disk (a DDS replaces `.ytd`/`.wtd` resources through conversion). VICE rebuilds the archive, verifies its table of contents, and keeps the previous archive as `<archive>.vice.bak`; **Restore Backup** is available for the outer archive, moves the edited archive to the Recycle Bin, and brings the backup back. **Add Files…** imports one or more local files, **Add Folder…** imports a folder tree, and dropping files or folders onto an open archive imports them into the current folder. If imported names already exist, the prompt offers **Skip Existing** or **Replace Existing**; file/folder type conflicts are refused, folders merge, and IMG3 archives refuse folders because their tables are flat. A failed batch never writes a partial archive. **Delete Entry…** removes the selected file or a whole folder subtree. Nested `.rpf` archives can be opened to browse, extract, replace, add/import, and delete entries; every nested edit writes the changed archive back through each outer archive atomically with one outer `.vice.bak` backup, and returns to the same nested folder. **Restore Backup** applies to the outer archive only. Only RPF2/RPF3/RPF4/RPF6/RPF7 and IMG3 archives with a readable or decryptable table can be edited. Deflate- and Zstandard-compressed binary entries are inflated during extraction; GTA IV and Red Dead Redemption resources are written as stored, and GTA V resources get an RSC7 header rebuilt from their entry flags. Encrypted entry data and entries over 2 GiB are refused.

### Hash names

- Press **Ctrl+Shift+H**, or click the hash button in the file-list toolbar, to open the **Hash Generator**. Type a name and the 32-bit Joaat hash updates as you type.
- Choose **Default (case-insensitive)** to hash names the way the game looks them up, or **Case sensitive** to hash the exact bytes. The output can be **Hex**, **Unsigned**, or **Signed**.
- Press **Enter**, or click **Copy hash**, to copy the result. Joaat is the hash RAGE uses for vehicles, weapons, and archive entries.

### Inspect bytes

- Click **Open in Hex Viewer** in Properties, or right-click a file, to see its bytes in the centre pane. Each row shows the offset, 16 bytes in hexadecimal, and their printable text. The view is read-only.
- The header names the file's signature when it recognises one, such as a RAGE package (`RPF7`), a RAGE resource (`RSC7`), DDS, PNG, or ZIP. A signature only says what the header claims; it does not check the rest of the file.
- Scroll with the wheel, **Up**/**Down**, **Page Up**/**Page Down**, and **Home**/**End**. Click a row to mark its first byte. Files of any size open immediately: VICE reads 64 KiB at a time as you scroll and keeps only a few megabytes in memory.
- Press **Ctrl+G**, type an offset in decimal (`416`) or hexadecimal (`0x1A0`), and press **Enter** to jump there. Click a byte to mark it; its offset and value appear in the header.
- If the file's size changes on disk while it is open, VICE says so and offers **Reload**. **Esc** returns to the list.

### Edit text

- Double-click a text file, press **Enter** on it, or click **Open as Text**. Files open as tabs. **Back to Assets** returns to the list and keeps your drafts.
- **Ctrl+S** saves, **Ctrl+Shift+S** saves every changed tab, **Ctrl+W** closes a tab, and **Ctrl+PageUp** / **Ctrl+PageDown** switch tabs. Closing a tab with unsaved edits asks you to save or discard them.
- Completions come from language keywords and identifiers already in the file. Press **Tab** to accept a suggestion or **Esc** to dismiss it. With no suggestion, **Tab** indents.
- **Ctrl+F** opens find in the active file and **Ctrl+H** opens it with replace. The bar shows the match count, previous/next, match case, whole-word and regular-expression toggles, **Replace**, and **Replace All**. **Ctrl+L** limits the search to the current selection; **Alt+Enter** selects every match; in the replace field, **Ctrl+Enter** runs Replace All. **Up** and **Down** in the find field recall earlier queries. **Enter** moves to the next match, **Shift+Enter** to the previous, and **Esc** closes it. Invalid regular expressions stay in the bar with the reason. Regex replacements expand `$1` and `${name}` capture groups; literal and whole-word replacements are literal. Replace controls stay hidden while Edit Mode is off.
- JSON, TOML, Lua, YAML, and XML are highlighted. Files such as GTA V's `.meta` use the XML grammar.
- **Ctrl+D** selects the word under the caret, then adds each next occurrence as another cursor. **Ctrl+Alt+Up** / **Ctrl+Alt+Down** add a cursor on the line above or below at the same column. **Ctrl+Alt+Space** opens a completion popup with words already in the document plus the language's keywords; **Enter** accepts a suggestion, while **Tab** keeps accepting the inline hint. **Alt+L** selects the current line and repeats to extend down; **Ctrl+M** jumps to the matching bracket; **Ctrl+Shift+Down** / **Ctrl+Shift+Up** expand or shrink the selection through words, bracket pairs, and lines; **F3** / **Shift+F3** repeat the last find forward or backward. **Ctrl+Shift+\** moves to the enclosing bracket, **Ctrl+Shift+J** joins the selected lines (or the current line and the next) with single spaces, and **Ctrl+K Ctrl+L** toggles the fold under the caret. **Ctrl+K Ctrl+0** folds every block and **Ctrl+K Ctrl+J** unfolds all. **Ctrl+Shift+L**, or the LF/CRLF chip in the status line, switches line endings and saves the tab in that format. VICE detects tabs or spaces and their width from the file, shows it in the status line, and uses smart indentation, bracket/quote pairing, and code folding from the editor engine.
- The status line shows the caret's line and column, any selection, the detected indentation, the line endings (LF or CRLF), the file type, and whether the file has a UTF-8 BOM.
- Press **Ctrl+G** and type a line number, or `line:column`, to jump there. **Ctrl+/** comments or uncomments the selected lines (Lua `--`, TOML and YAML `#`, XML `<!-- -->`), **Alt+Up** and **Alt+Down** move them, **Ctrl+Shift+D** duplicates them, and **Ctrl+Shift+K** deletes them. The same commands, **Alt+Z** to wrap long lines, and a **Show Whitespace** toggle are in the right-click menu; wrap and whitespace are remembered.
- The editor accepts UTF-8 files up to 1 MiB. It keeps a BOM if one is present, and keeps LF or CRLF line endings. Files with mixed line endings or binary control bytes stay out of the editor. If the file changes on disk, VICE keeps your edits in the tab instead of overwriting the other version.
- Every five seconds VICE checkpoints dirty editor tabs under its local settings folder. If VICE closes unexpectedly, reopen the project and use the recovery banner's **Restore Drafts** to reopen them as unsaved tabs, together with the other tabs that were open. **Discard** deletes only that recovery checkpoint. Drafts are capped at 16 tabs and 6 MiB of text, restoration never writes to disk, and the checkpoint is removed once every tab is saved, when you leave the project, and when you discard it on exit.

### Edit Mode

VICE starts with **Edit Mode off**: the text editor is read-only and the lock icon in the title bar shows a closed lock. Click the lock to turn Edit Mode on; the first time, VICE asks for confirmation and offers **Don't show this again**. Clicking the lock while Edit Mode is on locks it again immediately, and refuses while a draft has unsaved changes. The choice is saved with the preferences.

### About

**Settings > About > View** opens a window with the version, developer, copyright, the full MIT license text, and the licenses of the open-source projects VICE uses (direct runtime dependencies, with versions pinned in `Cargo.lock`).

### Settings

Open Settings with the gear in the title bar. **General** sets the interface language, Dark or Light, and Standard or Compact row spacing. **Editor** controls line wrapping, whitespace marks, and whether Edit Mode asks before turning on. **Workspace** sets whether the last project reopens at launch and whether encrypted archives may read keys from local game files. **Background** shows the running and queued job counts in the status line and sets the concurrent job limit to Auto, 2, 3, or 4. Changes apply immediately and are remembered. The same page links to the sponsor window, opens the GitHub repository so you can star the project, and opens About. Settings, project history, and recovery checkpoints are written to a temporary file, synced, and only then moved into place, so a crash or a full disk cannot leave a half-written file. The two settings files also keep their last good copy as a `.bak` beside the original. If VICE itself crashes, the next launch says where its local crash report was saved; reports and draft checkpoints stay on your machine and are never transmitted. If a checkpoint cannot be written, VICE says so rather than leaving drafts quietly unprotected.

On first launch VICE follows the Windows display language: Simplified Chinese, Traditional Chinese (Taiwan, Hong Kong, and Macau), Russian, or English for anything else. File and folder names always keep their original language, and game titles stay as published. Use **Close Project** in the title bar to close the current project.

## BattlEye and GTA V Enhanced

When a GTA V Enhanced project is open, VICE reads the Rockstar Games Launcher logs in your Documents folder to see how the game was last launched. A `GTA5_Enhanced_BE.exe` launch means BattlEye was on, so VICE shows a warning asking you to turn BattlEye off, launch the game once, and check again; a `GTA5_Enhanced.exe` launch clears it. If no matching launch record exists, VICE stays quiet rather than guessing.

VICE only reads the launcher log. It never touches BattlEye, the game process, or the game's memory. Use mods only in Story Mode.

## While a game is running

GTA Online, Red Dead Online, FiveM, and RedM cannot be told apart from the same game's story mode without reading the game's memory, which VICE never does. So while a monitored process runs, VICE opens with a notice and closes itself within a few seconds, whether the game was already running or starts while VICE is open. Monitored processes are:

- Grand Theft Auto V: `GTA5.exe`, `GTA5_Enhanced.exe`, `PlayGTAV.exe`, `PlayGTAV_Enhanced.exe`, `GTAVLauncher.exe`
- Red Dead Redemption 2: `RDR2.exe`, `PlayRDR2.exe`
- Multiplayer clients, matched by name prefix so per-build helpers count too: `FiveM…`, `RedM…`, `ragemp…`, `altv…`

VICE only ends its own process; it never stops, suspends, or blocks the game or a server client. The watcher takes one process snapshot every two seconds and compares each name in a fixed stack buffer, so a check allocates nothing and reads nothing from the game.

## Development

| Crate | Contents |
|---|---|
| `crates/vice-app` | The window, navigation, workspace views, and text editor (GPUI-Kit 0.11). |
| `crates/vice-core` | Project manifests, directory listing, file access, SHA-256, preferences, and recent projects. Independent of the UI. |

### UI debug mode

Press **Ctrl+Shift+D** to draw a thick red service-mode-style frame around the whole window: a vertical **UI DEBUG MODE** label on the left edge, **VICE** and the current window size along the bottom, and a live HUD in the top-right corner with the cursor coordinates, window size, UI scale, theme, and current page. The overlay paints above the interface but registers no input, so controls underneath keep working. Start VICE with `--ui-debug` to enable it immediately, including on Home and Settings. The state lasts for the session and is not saved.

Press **Ctrl+Shift+M** to open the **UI Debug Menu** and jump straight to a page or surface: Home, Projects, Settings, the asset list, project search, Hash Generator, checksum report, text editor, hex viewer, archive and texture viewers, or the New Project, About, and Sponsor windows. It also previews the Edit Mode prompt, the four error-banner actions, a status-line message, the BattlEye warning, the draft-recovery banner, and the game-guard notice. Rows that need a project, a matching file, or open tabs show why they are unavailable; **Up**/**Down** move, **Enter** opens, and **Esc** closes. Opening the menu also turns the red frame on.

### Translations

Interface text lives in `locales/<code>.json`, one flat JSON object per language (`en`, `zh-CN`, `zh-TW`, `ru`). Placeholders such as `{name}` are filled at runtime. The build copies the folder next to the executable, and VICE reads it from there at startup; English is also compiled in, so a missing or damaged file falls back to English with a notice. A test checks that every language has every English key with the same placeholders.

To change wording, edit the JSON and restart VICE. To add a key, add it to `en.json` first, then to every other file. Error messages that VICE writes in `vice-core` carry a stable `core.*` code (`vice_core::Problem`), so the app can translate them; errors reported by Windows keep the system's own text.

### Project files

`vice_core::with_vicepf` inspects a binary manifest. On Windows, its callback borrows the project UUID and UTF-8 name directly from a read-only file mapping. `VicepfView::parse` accepts an existing byte slice.

Run the strict checks from PowerShell before submitting changes:

```powershell
.\scripts\test-strict.ps1
```

The script stops at the first stage that fails. It:

1. Checks formatting.
2. Runs Clippy on all targets with warnings treated as errors.
3. Runs every workspace test, including ignored ones.
4. Builds the Release executable into `.local\strict-target`.

The script keeps test scratch files under `.local\tmp`, so they stay beside the build tree. The Windows filesystem tests need that directory on NTFS and permission to create symlinks, which Windows Developer Mode provides.

GitHub Actions runs the same strict checks on `windows-latest` for pushes to `main`, pull requests, and manual dispatches. It then runs the test suite again with `cargo-llvm-cov` and enforces production coverage floors of **80% lines, 75% functions, and 78% regions**; the large `workspace_test.rs` UI test module is excluded from that percentage. The LCOV file, HTML report, and text summary are uploaded as the `coverage-windows` artifact, and the Release executable is packaged with `locales/`, `skills/`, and the license/notice files as the `vice-windows` artifact. The workflow lives in [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

For mutation testing, install [`cargo-mutants`](https://mutants.rs/) and run the curated set:

```powershell
.\scripts\mutants.ps1
```

The script mutates `vice-core` in a scratch copy, then the app's testable logic modules in place so they reuse `.local\strict-target`. In-place runs rewrite the source tree one mutant at a time, so do not edit files while they run. `.cargo/mutants.toml` lists the few mutations that are equivalent or would need deterministic filesystem-fault injection; each entry explains why.

See [PRODUCT.md](PRODUCT.md) for product scope and [DESIGN.md](DESIGN.md) for the workbench design specification.

## Sponsor

VICE is free and open source. If it saves you time, you can support its development with crypto. Each code below holds only a receiving address; scan it with a wallet for that network. ETH also accepts USDT and USDC on Ethereum (ERC-20); SOL also accepts USDT and USDC on Solana (SPL).

| BTC | ETH · USDT · USDC | SOL · USDT · USDC |
|---|---|---|
| Bitcoin | Ethereum (ERC-20) | Solana (SPL) |
| ![BTC QR code](assets/sponsor-btc.svg) | ![ETH QR code](assets/sponsor-eth.svg) | ![SOL QR code](assets/sponsor-sol.svg) |

## Contact

[vice@zayoka.com](mailto:vice@zayoka.com)

## Disclaimer

VICE is an independent, unofficial project. It is not affiliated with, endorsed by, or sponsored by Take-Two Interactive Software, Inc. or Rockstar Games, Inc.

VICE does not include, embed, or redistribute any assets, code, encryption keys, or other material owned by Take-Two Interactive or Rockstar Games. It works only with files that users supply from their own projects and legally obtained game copies. To open an encrypted GTA IV, GTA V Legacy, or Red Dead Redemption archive, VICE can read the key from the user's own game executable into memory for that read; it does not save or display the key.

Grand Theft Auto, Red Dead Redemption, Max Payne, RAGE, Rockstar Games, and Take-Two Interactive are trademarks or registered trademarks of their respective owners. They are used here only to identify the games VICE is designed to work with.

## License

VICE is licensed under the [MIT License](LICENSE). Copyright © 2026 zayoka.
