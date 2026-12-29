# RPF4 and RPF8 research

Researched 2026-12-06 from independent public format readers and format notes.
On 2026-12-07 a real Max Payne 3 install became available; RPF4 was validated
against a retail DLC archive and is read and written by VICE. RPF8 still has no
local sample, so VICE only identifies it; it does not parse or write RPF8.

## Version map

| Format | Magic bytes | Game or titles | VICE status |
| --- | --- | --- | --- |
| RPF0 | `RPF0` | Table Tennis | Not read |
| RPF2 | `RPF2` | GTA IV | Read and write |
| RPF3 | `RPF3` | GTA IV audio, Midnight Club: Los Angeles | Read and write |
| RPF4 | `RPF4` | Max Payne 3 | Read and write |
| RPF6 | `RPF6` | Red Dead Redemption | Read and write |
| RPF7 | `7FPR` | GTA V | Read and write |
| RPF8 | `8FPR` | Red Dead Redemption 2 | Identified, not read |
| RPF9 | `9FPR` | GTA VI | Identified, not read |

The RPF4 mapping is stated by OpenRAGE and the `rpf-archive-rs` version table.
OpenRAGE also maps RPF8 to Red Dead Redemption 2 and RPF9 to GTA VI. RPF8 and
RPF9 use reversed four-character tags like RPF7.

## RPF4 (Max Payne 3)

RPF4 is the classic layout with 8-byte offset units.

### Header

- Meaningful header: 20 bytes; several readers accept or write 24 bytes and
  leave the last word unused.
- `0x00` — magic `0x34465052` (`RPF4`).
- `0x04` — table size: entry rows plus the name heap.
- `0x08` — entry count.
- `0x0C` — unknown/padding in the sources.
- `0x10` — encryption tag. `0` means the table is not encrypted; encrypted
  archives use AES-256-ECB with 16 passes and a Max Payne 3 key.
- The table of contents starts at `0x800`, as with RPF2/RPF3.

### Entries

Rows are 16 bytes of little-endian words, unlike the big-endian RPF2/RPF3
tables.

- Word 0 — name offset into the heap.
- Word 1 — uncompressed size; resource rows use it as the stored size.
- Word 2 — bit 31 marks a directory, with the low 31 bits holding the first
  child index. Other rows store the file offset in 8-byte units; a resource row
  keeps its version/tag in the low byte and uses the `0x7FFFFF00` offset mask.
- Word 3 — for a directory this is the child count; for a binary row bit 30
  means raw Deflate and the remaining bits hold the stored size; for a resource
  row it carries the RSC5 page flags with the top bits marking a resource.
- Names follow the rows as a NUL-terminated Latin-1/ASCII heap whose length is
  the table size minus `entry_count * 16`.

### Bodies

- Binary bodies may be raw Deflate compressed.
- Resources are RSC5 files in the same family as GTA IV WTD resources; readers
  skip a 12-byte `RSC`/version/flags prefix.
- File data is aligned to 2048 bytes.

### Validation

On 2026-12-07 VICE read `DLCClassicPack.rpf` from a Max Payne 3 install:

- Header: 20 meaningful bytes, table size `0x800`, six rows, encryption tag
  `0xFFFFFFFC`.
- The AES-256 key was found in `MaxPayne3.exe` by the archive's own root entry
  oracle (sixteen ECB rounds).
- Names and the directory tree parsed correctly, and a 161-byte binary entry
  extracted.
- Reading uses the 20-byte header; the trailing 24th word is ignored.

Remaining open points:

- Binary stored-size masks (`0x00FFFFFF` versus a wider mask) still need a
  compressed sample; the validated entry was uncompressed.
- RSC5 resource bodies in RPF4 have not been validated.
- Replace/add/delete rebuild the little-endian rows and names heap; a real
  encrypted DLC archive was rewritten and verified structurally.
- Only a small DLC archive was tested, not `pc.rpf`/`common.rpf`.

## RPF8 (Red Dead Redemption 2)

RPF8 is a flat, hash-named table with 16-byte alignment.

### Header

- 16-byte header followed by a 256-byte RSA signature; the entry table starts
  at `0x110` (272).
- `0x00` — magic `0x52504638` (`8FPR`).
- `0x04` — entry count.
- `0x08` — names-blob length. The blob is stored at the end of the archive.
- `0x0C` — table decryption tag (16-bit); `0xFF` means clear.
- `0x0E` — platform (16-bit). `0x79` (`y`) is RAGE 64-bit PC; other readers
  mention `z` for Xbox Series and `x` for Xbox 360.

### Entries

Each row is 24 bytes:

- `0x00` — 32-bit name hash.
- `0x04` — encryption configuration byte.
- `0x05` — encryption key id; `0xFF` means the body is clear.
- `0x06` — extension id.
- `0x07` — flags: bit 0 marks a resource, bit 1 marks signature protection.
- `0x08` — packed 64-bit word: bits 0–27 stored size in 16-byte units,
  bits 28–58 offset in 16-byte units, bits 59–63 compressor id.
- `0x10` — virtual size/flags.
- `0x14` — physical size/flags. The low nibble of each flag word contributes
  to the RSC8 resource version.

There are no directory rows. The table is flat and entries carry hashes rather
than names; readers reconstruct paths from an external RDR2 name list and show
`hash_XXXXXXXX` when a hash is unknown.

### Bodies

- Compressor ids: `0` stored, `1` Deflate, `2` Oodle Kraken.
- Resources are RSC8 files with a 16-byte header.
- Per-entry AES-style decryption uses RDR2 keys; signature-protected entries
  also reserve 256 bytes.
- File data is aligned to 16 bytes.

### Feasibility

Full browsing has low value without an RDR2 name database: without it every row
is a hash and the flat table has no folder tree. Oodle-compressed bodies need an
Oodle decoder, and encrypted bodies need RDR2 keys. A later read-only mode could
list hash-named entries and extract stored or Deflate binaries, but it would not
match OpenIV-style browsing and should not be presented as such.

## RPF9 (GTA VI)

RPF9 (`0x52504639`, bytes `9FPR`) has a 64-byte clear header, then an enciphered
table of contents and names blob. Public tooling reads keys from the user's own
GTA VI executable; rebuilt archives fail the game's signature check. This is
outside the current scope; VICE only identifies the magic.

## Current VICE behaviour

- `rpf::parse_header` recognises the RPF4 and RPF8 headers and
  `rpf::version_label` / `rpf::version_game` name the format and title.
- RPF4 (Max Payne 3) is browsed, searched, extracted, and edited (replace, batch
  add/folder import, delete, nested-archive write-through) like the other
  supported archive versions.
- RPF8 (Red Dead Redemption 2) is identified only: Properties names the format
  and title and says it is not supported yet, and archive browsing, search,
  extraction, and writing skip it. RPF9 (GTA VI) is likewise identified only.
- Nothing is guessed from magic alone: contents are not parsed.

## Next steps

1. Validate RPF4 on `pc.rpf`/`common.rpf`, compressed binaries, larger
   resource replacements, and an in-game launch.
2. Defer RPF8 parsing unless an RDR2 name database and Oodle decoding are
   available; hash-only listing is possible but limited.
3. Do not add RPF8 writing; its signatures and per-entry encryption make
   arbitrary rebuilds unsafe.

## Sources

- OpenRAGE supported formats and version metadata:
  <https://github.com/ragetools/openrage/blob/main/docs/features/File_Support.md>
  and `crates/io/or-io/src/container/rpf/version.rs`, `layout/classic.rs`.
- `rpf-archive-rs` version table and RPF4 parser:
  <https://github.com/VIRUXE/rpf-archive-rs>
- Max Payne 3 RPF4 and RSC5 notes:
  <https://github.com/ChaosTheory1075/mp3-ps5/blob/master/tools/rpf4.py>
- RPF4 reader from `rpftool`:
  <https://github.com/twisted89/rpftool/tree/master/RPFTool/RPFLib/RPF4>
- RageForge RPF8 header and entry parser:
  <https://github.com/nullbrik/RageForge/tree/main/RageForge.Rdr2/Rpf8>
- RDR2 RPF8 tool:
  <https://github.com/lazenes/RPF8_TOOL/blob/main/RDR2_RPF_Tool/Core/RPF8.cs>
- HikariHopper RPF8 adapter (hash-only names):
  <https://github.com/Hancapo/HikariHopper/blob/main/src/Games/Rdr2/Files/Rpf8ArchiveNode.cs>
- OpenRAGE RPF9 notes:
  <https://github.com/ragetools/openrage/blob/main/crates/io/or-io/src/container/rpf/rpf9/mod.rs>

These sources disagree in places; the open questions above are intentional and
must be resolved against real archives rather than guessed.
