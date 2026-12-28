# IJM tool reference

All paths are relative to the project currently open in VICE. Lists are
paginated; follow `next_cursor` rather than requesting unbounded output. To
address a file inside an archive, pass the archive path as `path` and set
`inner_path`; never use an entry index as a durable identifier.

## Project and files

- `agent_status` — IJM version, uptime, open project, write policy, and the
  last tool call. Works without a project.
- `list_changes` — recent undoable writes with target, `.vice.bak` path, and
  result SHA-256. Pass a target to `restore_backup` to undo it.
- `joaat` — GTA Joaat hash for a name. Arguments: `name`, `case_sensitive`
  (default false). Works without a project.
- `project_info` — project name, game, manifest name, and write policy.
- `list_entries` — one project folder. Arguments: `path`, `limit`, `cursor`.
  Omit `path` for the project root. The page is capped at 500 entries.
- `file_info` — file size. Argument: `path`.
- `read_text` — a UTF-8 text file, one line page at a time. Arguments: `path`,
  `start_line`, `line_count`. The text layer caps files at 1 MiB and a page at
  2,000 lines.
- `checksum` — SHA-256 for one project file. Argument: `path`.
- `reveal_in_vice` — show a project file or archive entry in the VICE window.
  Arguments: `path`, `inner_path`. The request is queued for the UI thread; it
  does not extract or modify anything.
- `preview_in_vice` — open the VICE texture preview for a `.dds` project file
  or archive entry, or the model viewport for a `.wdr` project file or archive
  entry. Arguments: `path`, `inner_path`, `kind` (`texture`, `model`, or
  `auto`).
- `search` — project file-name or UTF-8 content search. Arguments: `query`,
  `scope` (`files` or `contents`), `limit`.

## Archives

- `archive_list` — one folder inside an archive. Arguments: `path`,
  `inner_path`, `limit`, `cursor`. `inner_path` is empty for the root.
- `archive_entry_info` — one file or folder. Arguments: `path`,
  `inner_path`.

## Textures

- `dictionary_textures` — list a WTD/YTD dictionary from a project file or
  archive entry. Arguments: `path`, `inner_path`.
- `texture_preview_png` — decode a WTD/YTD texture or DDS file and return a
  PNG image. Arguments: `path`, `inner_path`, `texture` (name or index).

## Drawables

- `drawable_info` — WDR/WDD metadata and aggregate mesh counts. Arguments:
  `path`, `inner_path`.
- `drawable_preview_png` — render the highest-detail WDR mesh as a PNG.
  Arguments: `path`, `inner_path`.

## Write tools

Write tools require the user to enable **Allow agent writes** for the current
VICE session, and every call must set `confirm: true` after the user approves
the exact target. VICE keeps the previous archive or dictionary as
`<name>.vice.bak` and verifies rewritten archives before swapping them in.

Text edits are gated read-before-write: `write_text` refuses unless this session
already read the file with `read_text` or `checksum`, or the call supplies the
current `expected_sha256`. The remembered digest must still match the file on
disk; if anything changed after the read, read it again before writing.
`read_text` and `checksum` return the digest to pass back.

- `write_text` — replace a UTF-8 text file; prior read or `expected_sha256`
  required.
- `restore_backup` — restore a file from its `.vice.bak`; the current file
  becomes the new backup, so repeating it undoes the restore.
- `archive_extract` — extract one entry to a new project-relative file.
- `archive_extract_folder` — extract a folder subtree into an existing project
  folder. Never overwrites; skips encrypted, oversized, and unsafe entries.
  `max_files` defaults to 200 (cap 1000), and the result lists at most the first
  100 written paths.
- `archive_replace` — replace one entry from a project source file.
- `archive_add` — add a project file to an archive folder.
- `archive_delete` — delete an archive file/folder subtree.
- `texture_export_dds` — export a WTD/YTD texture (or copy an existing DDS) to
  a new project `.dds` file. Never overwrites.
- `texture_export_all` — export every texture in a WTD/YTD to an existing
  project folder as `.dds` files. Names are sanitized and made unique; existing
  files are skipped. Bounded by `max_textures` (200 default, 1000 cap) and the
  same 2 GiB / 100-path result caps as folder extraction.
- `texture_replace` — replace a WTD/YTD texture from a project DDS.
- `texture_add` — append a WTD/YTD texture from a project DDS.
- `texture_add_many` — append up to 64 DDS textures in one rewrite. Names
  default to the DDS stems and must be unique.
- `texture_rename` — rename a WTD or YTD texture.
- `texture_delete` — delete a WTD or YTD texture (the last texture is refused).
- `rename_entry` — rename a project file or folder.
- `create_folder` — create a project folder.
- `delete_entry` — delete a project file/folder to the Recycle Bin.
- `delete_entries` — delete up to 100 project paths to the Recycle Bin after
  validating every path before deleting anything. Duplicates and the manifest
  are refused.

Use `tools/list` as the source of truth for the connected build; do not call a
tool that is not listed.
