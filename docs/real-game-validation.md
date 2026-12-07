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
- RPF4 is read-only in VICE. Larger archives, compressed binaries, and RSC5
  resource bodies are not validated yet.

## Still unvalidated

- GTA IV model/texture resources are inside IMG3 archives, which VICE does not
  read yet, so WDR/WDD/WTD real-file validation remains pending.
- Red Dead Redemption resources need RDR-specific parsing.
- Legacy RPF writers were verified only by decrypt -> rewrite -> re-encrypt ->
  reparse -> extract on these archives, not by launching the games.
