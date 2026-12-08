# Supported formats and limits

VICE is a RAGE asset workbench for GTA IV, GTA V Legacy/Enhanced, Red Dead
Redemption, Red Dead Redemption 2, Max Payne 3, and future GTA VI projects.
IJM exposes bounded project file operations, archive operations, texture
dictionary preview/edit, and drawable metadata/preview through typed tools.

## Project

- VICE projects use the VICEPF manifest. IJM never changes project identity or
  opens another project.
- Text is UTF-8 and limited to 1 MiB by the VICE text layer.
- Links, traversal, absolute paths, and access outside the project root are
  rejected.
- Writes require the session write toggle plus `confirm: true`; archives and
  dictionaries keep a `.vice.bak` backup.

## Formats

- Archives: RPF2/RPF3 (GTA IV), RPF4 (Max Payne 3), RPF6 (Red Dead Redemption),
  RPF7 (GTA V Legacy), and GTA IV IMG3.
- Textures: YTD (GTA V Legacy) and WTD (GTA IV), plus DDS source files.
- Drawables: WDR metadata/mesh preview and WDD metadata.
- Red Dead resource metadata is available only where VICE decodes it.

YTD texture rename/delete, nested archive writes, and encrypted `.ysc`
replacement remain unsupported until VICE's format layer implements them.
