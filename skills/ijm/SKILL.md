---
name: ijm
description: Work with files in an open VICE project through the IJM MCP bridge. Use when the user mentions VICE, IJM, RAGE asset projects, project files, checksums, or wants an agent to inspect a mod project through VICE.
license: MIT
compatibility: Requires VICE to be running with IJM enabled and the MCP server named ijm.
metadata:
  application: VICE
  bridge: IJM
  version: "0.1"
---

# IJM — Interstellar Joystick Machine

IJM is VICE's agent bridge. The user opens VICE, opens a project, and enables
IJM in Settings. The MCP client connects to that running VICE instance. Tools
operate only on the project currently open in VICE.

## Before acting

1. Call `project_info`. If it reports no project, ask the user to open the
   project in VICE; do not try to open a path yourself.
2. Use project-relative paths with `/` separators. Never pass absolute paths,
   `..`, drive letters, or paths outside the VICE project.
3. Use IJM tools instead of parsing project files with shell scripts or ad-hoc
   readers when the tool exists.

## Workflow

- Check the server: `agent_status` for version, project, write policy, and the
  last call. Hash names with `joaat` when an archive or manifest needs one.
- Find a file: `project_info` → `list_entries` → `file_info`.
- Read text: `read_text` with line offsets; keep reads small and paginate.
- Inspect archives: `archive_list` → `archive_entry_info`, using inner paths.
  To pull a whole subtree out, create a destination folder and call
  `archive_extract_folder` with an explicit `max_files`.
- Inspect dictionaries and drawables: `dictionary_textures`,
  `texture_preview_png`, `drawable_info`, `drawable_preview_png`.
- Export a texture for external editing with `texture_export_dds`; it writes a
  new `.dds` file and never overwrites an existing one. Use `texture_export_all`
  for a whole dictionary, and `texture_add_many` to append several textures in
  one rewrite.
- Verify: `checksum` for one file, then report the exact digest and path.
- To show the user something, call `reveal_in_vice`; it queues the selection or
  archive view in the running VICE window without changing project files. Use
  `preview_in_vice` for a `.dds` texture or `.wdr` model, in the project or an
  archive.
- Before a write, inspect/preview the target, state the exact project-relative
  target and source, and wait for the user's explicit approval.
- Text writes are read-before-write: call `read_text` (or `checksum`) first and
  keep the returned `sha256`. If the file changed after that read, read it again
  before writing.
- Write tools are only available when the user enables IJM write access in
  VICE for the current session. Every write requires `confirm: true`. For
  cleanup, `delete_entries` validates the whole list before deleting anything.
- After a write, report the backup path and SHA-256 and inspect the result.
  `list_changes` returns recent undoable writes and their backups.
- To undo a write, read the current file and call `restore_backup`. The current
  file becomes the new `.vice.bak`, so the same call can undo the restore.

## Safety rules

- Never expose or ask for archive keys, game executable paths, or decrypted
  temporary files.
- Never write outside the open project.
- Do not guess a filename or format. Report the tool error and ask for the
  missing information.
- If VICE is not connected or IJM reports a protocol/auth error, stop and ask
  the user to enable IJM or refresh the token in Settings. If a call reports
  the rate limit, wait briefly and retry.

## Additional resources

- For the complete tool list and argument shapes, read
  [references/tools.md](references/tools.md).
- For supported asset formats and current limits, read
  [references/formats.md](references/formats.md).
- For end-to-end workflows, read [references/workflows.md](references/workflows.md).
