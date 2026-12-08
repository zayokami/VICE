# Supported formats and limits

VICE is a RAGE asset workbench for GTA IV, GTA V Legacy/Enhanced, Red Dead
Redemption, Red Dead Redemption 2, Max Payne 3, and future GTA VI projects.
IJM currently exposes project file reads, listings, text reads, and SHA-256
checksums. Format-specific archive, texture, and drawable tools are added to
the MCP surface as they become available in the running VICE build.

## Project

- VICE projects use the VICEPF manifest. IJM never changes project identity or
  opens another project.
- Text is UTF-8 and limited to 1 MiB by the VICE text layer.
- Links, traversal, absolute paths, and access outside the project root are
  rejected.

## Future format coverage

The VICE codebase already reads RPF2/RPF3/RPF4/RPF6/RPF7 and GTA IV IMG3
archives, YTD/WTD texture dictionaries, WDR/WDD drawables, DDS textures, and
Red Dead Redemption resource metadata. IJM will expose those operations through
typed tools rather than raw filesystem access. YTD rename/delete, nested archive
writes, and encrypted `.ysc` replacement remain unsupported until VICE's format
layer implements them.
