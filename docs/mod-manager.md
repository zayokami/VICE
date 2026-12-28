# MOD manager

The **MOD** tab manages OpenIV `.oiv` packages installed into the project currently open in VICE. It is available only while a project is open and requires Edit Mode to change files.

## Installing

- Drop one or more `.oiv` files onto the MOD page, or choose **Install .oiv…**.
- VICE parses the package in the background and opens a confirmation panel with the package metadata, target, operation counts, conflicts with installed mods, and the add/replace/delete file list.
- Nothing is written until **Install** is clicked. Edit Mode must be unlocked; the review panel offers an Unlock action.
- Multiple dropped packages are reviewed one at a time.

## Package support

An `.oiv` is a ZIP archive with an `assembly.xml` manifest. The parser currently accepts package versions 1–4 and a safe declarative subset:

- `add`, `replace`, and `delete` operations with project-relative destinations.
- Case-insensitive source lookup inside the ZIP.
- Package targets: GTA IV (and EFLC), GTA V (Legacy/Enhanced), Red Dead Redemption, Red Dead Redemption 2, and Max Payne 3.

Packages fail closed when they contain unsupported elements or operations (including archive-targeted writes), an unknown target or version, encrypted or symbolic-link entries, unsafe paths, duplicate destinations, missing replacement/delete targets, or sizes beyond the limits (8192 ZIP entries, 4096 operations, 2 GiB per file, 8 GiB total, 2 MiB `assembly.xml`).

## Storage and recovery

Everything mod-related lives in the hidden project folder `.vice/`, which is excluded from project listings, search, and IJM paths:

```text
.vice/mods/
  state.json
  state.json.bak
  pending.json
  staging/<mod-id>/
  backups/<mod-id>/
  transactions/<mod-id>/
```

Each install writes `pending.json` before touching project files. Existing files are moved into `backups/<mod-id>/`; staged files are moved into place. `state.json` is the commit point. If VICE stops mid-transaction, the next project load rolls back uncommitted changes from backups or cleans up a committed transaction.

## Removing

Removing a mod restores every replaced or deleted file from its backup and removes files the mod added. Removal is refused when:

- a later installed mod changed one of the same files (remove the later mod first);
- a file's current hash no longer matches what the mod installed;
- a deleted file was recreated.

Removal uses the same pending transaction and rollback path as installation.

## Validation

- `oiv.rs`: parser and path-safety tests using synthetic `.oiv` archives.
- `mods.rs`: install/remove round trips, conflict detection, reserved destinations, target mismatch, and crash-recovery tests for both install and remove.
- `workspace_test.rs`: MOD tab install/review/remove flow, locked Edit Mode refusal, and file-drop event handling.
