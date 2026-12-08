# IJM tool reference

All paths are relative to the project currently open in VICE. Lists are
paginated; follow `next_cursor` rather than requesting unbounded output.

## Tools in this build

- `project_info` — project name, game, manifest name, and write policy.
- `list_entries` — one project folder. Arguments: `path`, `limit`, `cursor`.
  Omit `path` for the project root. The page is capped at 500 entries.
- `file_info` — file size. Argument: `path`.
- `read_text` — a UTF-8 text file, one line page at a time. Arguments: `path`,
  `start_line`, `line_count`. The underlying text layer caps files at 1 MiB and
  a page at 2,000 lines.
- `checksum` — SHA-256 for one project file. Argument: `path`.

The server may add archive, texture, drawable, and write tools in later VICE
builds. Use `tools/list` as the source of truth for the connected build; do not
call a tool that is not listed.
