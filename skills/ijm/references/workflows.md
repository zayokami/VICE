# IJM workflows

## Inspect a file

1. `project_info`.
2. `list_entries` for the folder, using `next_cursor` for more results.
3. `file_info` for the target size.
4. `read_text` when it is UTF-8 text; otherwise report that this IJM build has
   no binary inspection tool for it yet.

## Verify a project asset

1. `checksum` on the project-relative file.
2. Compare with the user's expected digest or manifest value.
3. Report a match or mismatch with the exact path and digest.

## Handle failures

- No project: ask the user to open one in VICE.
- Auth/connection failure: ask the user to enable IJM and refresh the MCP
  client configuration/token.
- Path rejected: use a project-relative path and avoid links or traversal.
- Missing tool: check `tools/list`; do not invent a tool name or work around
  VICE by reading the project through shell commands.
