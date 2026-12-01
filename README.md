# VICE — VI Command and Edit

VICE is a native Windows workbench for PC game mod authors, built with Rust, GPUI, and GPUI-Kit. Browse a mod project, find the file you need, and copy its project-relative path into a script or configuration file.

VICE works with ordinary folders. You can start a project without installing a game, move it to another drive, and reopen it from its manifest.

## Supported games

Choose one of these games on Home, or choose **Other Game** for any other project folder:

- Grand Theft Auto IV: The Complete Edition
- Red Dead Redemption (PC), including Undead Nightmare
- Max Payne 3
- Grand Theft Auto V Legacy (PC)
- Grand Theft Auto V Enhanced (PC)
- Red Dead Redemption 2 (PC)
- Grand Theft Auto VI (future release)

The chosen game is saved in the project manifest. The workspace currently works the same for every game: it browses, inspects, and hashes files and edits text, without reading game-specific archive or resource formats.

## Run from source

On Windows, install the Rust MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, and CMake. This workspace is tested with Rust 1.100.1 on `x86_64-pc-windows-msvc`. From the repository root, run:

```powershell
cargo run --locked -p vice-app
```

## Browse your first project

1. On Home, select a game from the list or **Other Game** to enter its workspace. Click a series title to collapse or expand it; VICE remembers collapsed series. Every choice works with local files and requires no game installation.
2. Press **Ctrl+Shift+N**, choose a parent directory, and enter a new folder name. VICE creates the folder and a binary `project.VICEPF` file containing the project ID, name, and game.
3. Add your mod files using Windows File Explorer, then refresh the VICE workspace. Select a folder in the tree to list its contents. Double-click a directory in the list (or press **Enter**) to browse it; **Backspace** returns to its parent.
4. Drag the pane dividers to fit long filenames, or hide the Folders and Properties panes from their headers and bring them back from the asset toolbar. Open Settings with the gear in the upper-right corner. Under Theme, choose Dark or Light. VICE applies the choice immediately and remembers it the next time you launch. Settings also offers Standard or Compact row spacing and the default location for new projects. Use **Close** next to the project name in the title bar to close the project.
5. Reopen a recent project from Home, or press **Ctrl+O** and choose its `.VICEPF` file. VICE loads the game recorded in the file. Legacy `vice.project.json` files open in the **Other Game** workspace and keep their original format.

The manifest travels with the project. Preferences and recent projects stay on your machine under `%LOCALAPPDATA%\VICE`.

If a recent project has moved, click its entry and use **Choose Project File…** to open the manifest at its new location. VICE updates the recent entry using the project ID. **Remove from Recents** drops the missing path from history and leaves the project files on disk.

## Inspect assets

Press **Ctrl+F** in the asset browser to filter the current folder. Type part of a filename or an extension such as `.dds`. Matching ignores case and includes folders. Press **Enter** to move focus to the results, then use the arrow keys to select a match. **Esc** clears the filter. Refresh keeps the query, and entering another folder starts with its full listing.

Use **Up** and **Down** in the file list to compare entries without leaving the keyboard. Click **Name**, **Type**, **Size**, or **Modified** to sort the current folder. Click the active heading again to reverse its order. Folders remain grouped first, and entries with unavailable metadata remain last. The inspector shows the selected path, file size in bytes, and last modification time in UTC. Press **Ctrl+C** to copy the selected entry’s project-relative path. In a narrow window, open **Properties** to inspect a file and return to the same selection.

Right-click a file to open it as text or copy its project-relative path. The same menu on a folder, in the list or the tree, offers **Open Folder**. Right-click the empty area of the list to refresh it.

To verify a file's contents, select it and choose **Calculate** in the **SHA-256** section of Properties. Use **Copy SHA-256** to copy all 64 lowercase hex digits for comparison with a reference checksum or another file. The checksum covers the bytes on disk, including binary assets. Selecting another file or refreshing the folder clears the result and cancels a pending read. Use **Recalculate** after an external change.

See [DESIGN.md](DESIGN.md) for the workspace specification and [PRODUCT.md](PRODUCT.md) for the product scope.

## Edit text

Double-click a text file, select it and press **Enter**, or choose **Open as Text** in the inspector. Files open as tabs in the center pane. Use **Back to Assets** to browse for another file without closing your drafts. The editor opens local UTF-8 text and configuration files; it does not execute scripts.

Use **Ctrl+PageUp** and **Ctrl+PageDown** to cycle through open tabs. Tabs show the filename and add folder names when needed to distinguish files with the same name. The editor status line shows the active file’s full project-relative path.

Right-click in the editor for **Undo**, **Redo**, **Cut**, **Copy**, **Paste**, and **Select All**. Right-click a tab to copy its project-relative path or close it. Closing a tab with unsaved edits prompts you to save or discard them.

The editor highlights JSON, TOML, and Lua as you type. Start typing a language keyword or an identifier already used in the file. When a suggestion appears at the caret, press **Tab** to insert the suggested suffix or **Esc** to dismiss it. With no suggestion, **Tab** indents.

The editor accepts files up to 1 MiB and preserves their UTF-8 BOM (if present) and LF or CRLF line endings. Files with mixed line endings or binary control bytes stay out of the editor.

Press **Ctrl+S** to save the active document or **Ctrl+W** to close its tab. If the file changed on disk, VICE keeps your edits in the tab rather than overwriting the other version. Copy any edits you want to keep before discarding the tab and reopening the file.

## Development

- `crates/vice-app` — the native window, navigation, file picker, and workspace views.
- `crates/vice-core` — project manifests, directory browsing, preferences, and recent projects. Independent of the UI.

Use `vice_core::with_vicepf` to inspect a binary manifest. On Windows, the callback borrows the project UUID and UTF-8 name directly from a read-only file mapping. `VicepfView::parse` accepts an existing byte slice. Opening a workspace keeps an owned project summary and releases the mapping when loading finishes.

Run the strict checks from PowerShell:

```powershell
.\scripts\test-strict.ps1
```

The script checks formatting, runs Clippy across all workspace targets with warnings treated as errors, runs the workspace tests including ignored cases, and builds the Windows Release executable. It exits on the first failed stage. The Windows filesystem tests use an NTFS temporary directory and require permission to create file symlinks (available with Windows Developer Mode).

## License

VICE is licensed under the [MIT License](LICENSE). Copyright © 2026 zayoka.
