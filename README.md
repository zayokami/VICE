# VICE — VI Command and Edit

VICE is a native Windows workbench for PC game mod authors, built with Rust, GPUI, and GPUI-Kit. Browse a mod project, find the file you need, and copy its project-relative path into a script or configuration file.

VICE works with ordinary folders. You can start a project without installing a game, move it to another drive, and reopen it from its manifest. GTA VI on PC is a future integration target for this game-independent workspace.

## Run from source

On Windows, install the Rust MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, and CMake. From the repository root, run:

```powershell
cargo run --locked -p vice-app
```

## Browse your first project

1. Press **Ctrl+Shift+N**, choose a parent directory, and enter a new folder name. VICE creates the folder and its `vice.project.json` manifest.
2. Add your mod files using Windows File Explorer, then refresh the VICE workspace. Select a folder in the tree to list its contents. Double-click a directory in the list (or press **Enter**) to browse it; **Backspace** returns to its parent.
3. Drag the Explorer divider to fit long filenames. In Settings, you can adjust row spacing, switch themes, or choose a default location for new projects.
4. Next time, reopen the project from Home. If you moved it, press **Ctrl+O** and select the manifest in its new location.

The manifest travels with the project. Preferences and recent projects stay on your machine under `%LOCALAPPDATA%\VICE`.

## Inspect assets

Use **Up** and **Down** in the file list to compare entries without leaving the keyboard. The inspector shows the selected path, file size in bytes, and last modification time in UTC. Press **Ctrl+C** to copy the selected entry’s project-relative path. In a narrow window, open **Properties** to inspect a file and return to the same selection.

See [DESIGN.md](DESIGN.md) for the workspace specification and [PRODUCT.md](PRODUCT.md) for the product scope.

## Development

- `crates/vice-app` — the native window, navigation, file picker, and workspace views.
- `crates/vice-core` — project manifests, directory browsing, preferences, and recent projects. Independent of the UI.

```powershell
cargo test --locked --workspace
cargo fmt --all -- --check
```
