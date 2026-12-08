# IJM workflows

## Inspect a file

1. `project_info`.
2. `list_entries` for the folder, using `next_cursor` for more results.
3. `file_info` for the target size.
4. `read_text` when it is UTF-8 text; otherwise use a format tool.

## Work inside an archive

1. `archive_list` on the project-relative archive path.
2. Choose an entry by inner path, not by a remembered index.
3. `archive_entry_info` to inspect it.
4. Use `dictionary_textures` or `drawable_info`/`drawable_preview_png` when the
   entry is a supported format. Pass the archive path and `inner_path`.

## Preview a texture or model

1. Locate the dictionary or drawable.
2. Call `texture_preview_png` or `drawable_preview_png`.
3. Show the returned image to the user and summarize its dimensions and
   counts before proposing any edit.

## Edit an asset

1. Inspect and preview the current asset first.
2. State the exact project-relative target, the source file, and what will
   change.
3. Ask the user to approve the write. Do not call a write tool until they
   explicitly agree.
4. Call the write tool with `confirm: true`.
5. Report the returned backup path and SHA-256, then inspect the result again.

Archive and dictionary writes keep `<name>.vice.bak`. Text and extracted files
are not overwritten unless the write tool says so. If the user has not enabled
write access in VICE Settings, ask them to enable it for this session instead
of retrying the same call.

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
