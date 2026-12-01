# VICE · VI Command and Edit

<!-- impeccable:product-schema 1 -->

## Platform and purpose

VICE is a mod and asset tool for RAGE engine games: a local workbench on Windows PCs, with open source as a project goal. The Rust core handles projects and files. The desktop app uses GPUI and GPUI-Kit. Users can choose GTA IV: The Complete Edition, Red Dead Redemption (including Undead Nightmare), Max Payne 3, GTA V Legacy, GTA V Enhanced, Red Dead Redemption 2, or GTA VI as a future release. VICE launches without any of them. OpenIV is a familiar reference point for users. VICE makes no claim to support OpenIV’s formats or match its features.

## Users and primary task

Mod authors are the primary users. The confirmed priority is **browsing and verifying assets**. An author opens a project directory, finds a candidate file, checks its name, location, and available properties to confirm it is the right asset, then copies its path to continue working. Previewing and editing models or textures are follow-up tasks that authors open explicitly. They take up no space in the default workspace.

## Scope

- On launch, users choose a game workspace or reopen a recent project. Each new project's binary `.VICEPF` file records its game so opening it restores the right workspace.
- Users can browse directories, compare file sizes and modification times, copy relative paths, and restore preferences and recent projects. Opening a project does not modify its assets.
- Ordinary directories work without a game installation or a parser. Users can still locate and check files in unknown formats. When data is unavailable, VICE does not guess.
- Text editing is explicit: open a UTF-8 resource in the center pane, switch between documents, and save to the original file. Browsing or switching pages never saves a draft.
- Asset verification relies on traceable paths, a clear indication of which directory is in scope, and values users can copy. It must work without thumbnails or decorative file-type colors.
- Windows desktop interaction, keyboard use, Chinese filenames, and mixed-language paths are basic use cases. The workbench specification is in [DESIGN.md](DESIGN.md).
