# IJM tool reference

All paths are relative to the project currently open in VICE. Lists are
paginated; follow `next_cursor` rather than requesting unbounded output. To
address a file inside an archive, pass the archive path as `path` and set
`inner_path`; never use an entry index as a durable identifier.

## Project and files

- `project_info` — project name, game, manifest name, and write policy.
- `list_entries` — one project folder. Arguments: `path`, `limit`, `cursor`.
  Omit `path` for the project root. The page is capped at 500 entries.
- `file_info` — file size. Argument: `path`.
- `read_text` — a UTF-8 text file, one line page at a time. Arguments: `path`,
  `start_line`, `line_count`. The text layer caps files at 1 MiB and a page at
  2,000 lines.
- `checksum` — SHA-256 for one project file. Argument: `path`.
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
- `archive_extract` — extract one entry to a new project-relative file.
- `archive_replace` — replace one entry from a project source file.
- `archive_add` — add a project file to an archive folder.
- `archive_delete` — delete an archive file/folder subtree.
- `texture_replace` — replace a WTD/YTD texture from a project DDS.
- `texture_add` — append a WTD/YTD texture from a project DDS.
- `texture_rename` — rename a WTD texture (YTD is not implemented yet).
- `texture_delete` — delete a WTD texture (the last texture is refused).
- `rename_entry` — rename a project file or folder.
- `create_folder` — create a project folder.
- `delete_entry` — delete a project file/folder to the Recycle Bin.

Use `tools/list` as the source of truth for the connected build; do not call a
tool that is not listed.
