# Real-game validation notes

Validated 2026-12-07 against local copies of GTA IV, Red Dead Redemption
(PC port), and Max Payne 3. Game files are never committed or uploaded; tests
copy small archives into temporary projects and leave the originals untouched.

## How to rerun

Set `VICE_REAL_ROOT` to the folder holding the three game directories:

```text
Grand Theft Auto IV/
Red Dead Redemption/
Max Payne 3/
```

Then run:

```powershell
$env:VICE_REAL_ROOT = 'G:\RAGE'
cargo test -p vice-app real_archive_tests -- --nocapture
```

The tests return immediately when the variable is unset, so the normal strict
check does not require game files.

## Findings and fixes

### GTA IV RPF3 audio

- `pc/audio/sfx/general.rpf` is RPF3 with an AES table (`0xFFFFFFFF`), four
  entries, and hashed names.
- The root entry uses the `0xBAADF00D` name sentinel instead of a name offset.
  The key oracle previously required a zero name offset, so it never accepted
  the GTA IV key. It now accepts the sentinel.
- After the fix, the archive opens with the key from `GTAIV.exe`, names and
  directory ranges parse, a 937,984-byte binary entry extracts, and a rewritten
  copy re-encrypts and verifies.

### Red Dead Redemption (2024 PC port)

- `game/act.rpf` is RPF6 with AES tables and readable debug names.
- Compressed binary entries are **Zstandard frames** (`28 B5 2F FD`), not
  Deflate. `prepare_extracted` now detects the frame and decodes it with
  `ruzstd`; `list.txt` extracts to 6,542 bytes.
- `game/textures.rpf` stores textures as ordinary `.dds` entries compressed with
  Zstandard. `button_dpad.dds` extracts and decodes as a 128×128 image, so RDR
  texture browsing already works through the normal DDS preview path.
- RSC-style resources such as `hawk.wat` in `act.rpf` use a 12-byte RSC5 header
  (`type 0x1FB7D21E`, flags `0xC0000818`) followed by a Zstandard frame. The
  decompressed body starts with the ActionTree VFT `0x049FFF38`; its root node
  is an ActionNodeBank (`0x04C9E138`) with a name hash and child/condition/track
  counts. VICE reads those fields and validates six real `.wat` files; other
  resource types still expose only the container and decompressed size.
- Resources in this PC port start with a 12-byte `RSC\x05` header followed by a
  Zstandard stream. VICE still extracts them as stored bytes; their
  RDR-specific body/header handling is not implemented.
- A rewritten copy with a replaced binary entry re-encrypts and verifies.

### Max Payne 3 RPF4

- `DLCClassicPack.rpf` is RPF4 with a 20-byte header, table at `0x800`, six
  little-endian rows, and AES tag `0xFFFFFFFC`.
- The key oracle gained an RPF4 layout (sixteen AES-256 ECB rounds, little-endian
  root). It finds the key in `MaxPayne3.exe`; the archive parses and extracts a
  161-byte binary entry.
- Replacing a binary entry in a copy of `DLCClassicPack.rpf`, re-encrypting, and
  reparsing verified the new little-endian writer. Larger archives, compressed
  binaries, and RSC5 resource bodies are not validated yet.

### GTA IV IMG3

- `pc/data/cdimages/scripttxds.img` has 43 entries; the first, `bowling.wtd`,
  extracts as a standalone RSC5 resource and parses as a WTD with 14 textures.
- `pc/data/maps/east/bronx_w2.img` produced real WDR and WDD metadata:
  drawables such as `blockbarrier.wdr` (1 model, 2 shaders, 2 textures) and
  dictionaries such as `slod_wii2_grp.wdd` (80 drawables).
- All 180 `.wdr` entries in that image now decode through `parse_mesh`; every
  mesh has finite vertices and at least one triangle. The largest sampled mesh
  had 6,458 vertices and 5,636 triangles. The samples cover vertex buffers,
  declarations, and triangle lists/strips through the same reader the model
  preview uses.
- IMG3 stores the first 16 header bytes and the 16-byte row table encrypted
  with the same GTA IV key; bytes 16–17 (`u16` row width = 16) stay clear for
  detection, and file data uses 2048-byte sectors. VICE decrypts the header and
  table, builds a synthetic root, and exposes the flat file list through the
  archive surface.
- IMG3 entries are included in project search and the conflict inspector.
- IMG3 writing rebuilds the flat rows, names, sector data, and encrypted table.
  Replacing a WTD resource, adding a binary file, and deleting it were verified
  structurally on an encrypted copy of `scripttxds.img`. The rewritten images
  parse and preserve their data, but were not launched in the game.
- The real `bowling.wtd` resource was edited end-to-end: texture 0 was replaced
  from a DDS, a `vice_test` texture was added, the WTD was written back into the
  image, and the re-extracted dictionary still parsed with the new texture.
- IMG3 rewrites stream untouched entry data and hold only new or replacement
  bytes in memory, so full-size map images are not capped by RAM. A single
  entry is still limited to 65,535 sectors (about 128 MiB) by the row format.
- RDR resources open up to 2 GiB stored and 4 GiB decompressed; ActionTree
  fields are read from the first 64 MiB of a body.

## Still unvalidated

- IMG3 rewrites were not launched in the game; only structural reparse and
  extraction were checked.
- WDR textures, normals, skinning, and per-model transforms are not applied in
  the preview; only bind-pose geometry is rendered. IMG3 files beyond the
  sampled WTD/WDR/WDD resources are not exercised yet.
- RDR resource bodies other than `.wat` ActionTrees are decompressed for size
  but their type-specific fields are not decoded.
- Legacy RPF writers were verified only by decrypt -> rewrite -> re-encrypt ->
  reparse -> extract on these archives, not by launching the games.
