# VICE Workbench Design Specification

**Browsing and verifying assets is the confirmed priority.** This specification defines the workbench and its acceptance criteria. Reserve the default center pane for the current directory’s asset list. Keep the model viewport out of the default workspace. The full workbench must be usable without a game, a parser, or preview images.

## Workbench layout — three columns, four regions

The application shell uses one 36 px title bar for Home, Workspace, Projects, Settings and the Windows caption controls. When a project is open, the bar also shows its name (from 960 wide) and one labelled **Close** command at every width. Use GPUI Kit icons. Navigation and window controls accept clicks, and the free space between them supports dragging and double-clicking to maximize or restore the window. The bar follows the selected theme on every page. All dimensions below use logical pixels.

The three panes share one 36 px toolbar baseline: **Folders** with Hide Folders, the asset breadcrumb with the item count, Filter and Refresh, and **Properties** with Hide Properties. A hidden pane comes back from a labelled control in the asset toolbar.

| Region | Initial dimensions | Purpose and behavior |
|---|---|---|
| ① Directory tree | Left column, initially 240 wide, drag to resize within 180–480 | Answers “Where can I go?” Show directories only. The disclosure arrow only expands or collapses a branch. Selecting a directory navigates to it. Show the current directory and its ancestors. Leave files in the center list. |
| ② Asset list | Center column, fills the remaining width, aim to keep 420 available | Answers “What’s here?” Put breadcrumbs at the top with a way back to the parent directory. The last crumb names the current folder; there is no separate folder heading. Below them, show Name, Type, Size, and Modified. Left-align names and right-align sizes and times. Users can also open directories from this list. |
| ③ Inspector | Right column, 280 wide by default, resizable and collapsible | Answers “Is this the file I need?” Show the name and type first, then grouped sections: **Location** (the project-relative path and Copy Relative Path), **Details** (the properties VICE can actually read), **SHA-256** for files, then **Open as Text**. Each section opens with a divider and a 12 px semibold heading. Wrap the path as needed and let users copy it in full. When no file is selected, show the current folder and omit empty fields. |
| ④ Status line | Bottom edge, 26 high | Show the game and scope on the left, for example “Red Dead Redemption 2 · Current folder · 128 items, 1 selected”. Reserve the right side for feedback, such as read progress or a saved preference, and leave it empty otherwise. Keep detailed errors and the Retry action in the affected region. A transient notification alone is insufficient. |

Show all three columns in the default 1050 × 680 window. When space gets tight, hide the Modified column first, then collapse side panels to preserve room for filenames. Below a window width of 960, collapse the inspector by default and let users open it through Properties. Below 760, the directory tree can collapse too. Keep the breadcrumbs and the way back to the parent directory accessible. In a narrow window, Properties can temporarily replace the center pane. Returning to the list restores focus to the original row. Preserve the user’s saved panel widths when panels collapse automatically, and restore the previous layout when the window widens. The entire verification workflow must still work at 660 × 440.

## One selection, three views

The selected tree item shows the **current location**. The selected list row identifies the **item being inspected**. The focus ring shows **where the next keystroke goes**. Keep all three states distinct. When the user moves between list rows with the Up and Down arrow keys, update the inspector in place and keep focus and scroll position in the list. Only Tab moves focus between regions. In the tree, Left collapses a branch and Right expands it. After opening a directory, users can return to its parent and locate the directory they just entered.

A single click on a regular file selects it. It does not open an editor, run a script, or display a preview. Copy Relative Path in the context menu acts on the row the user right-clicked. The inspector offers the same command for keyboard users. Once a working parser is integrated, a preview will occupy a center tab only when the user explicitly opens it. Returning to the list preserves the directory, selection, and scroll position. Unavailable previews take up no tabs.

The editor's status line gives the caret position, selection length, line endings, file type, BOM, and save state, with the path on the left. Line commands (comment, move, duplicate, delete) act on the lines a selection touches and are one undo step each. Wrap and whitespace display are saved with the preferences. Text documents share the center pane with the asset list. A single click still inspects; Enter, double-click, or **Open as Text** opens an editor tab. Opening the same project-relative path again reuses its buffer. Switching surfaces keeps the list selection and open drafts; closing a modified tab requires a decision. An unsuccessful save leaves the draft in place.

## Motion

Motion shows where a surface came from, never decoration. All curves are non-linear; durations stay between 130 and 180 ms, so nothing makes the user wait.

| Role | Spec | Applied to |
|---|---|---|
| Enter | 180 ms, cubic-bezier(0.05, 0.7, 0.1, 1.0) | A centre surface (assets, search, hex, editor), a page, an expanded Home section, the error banner |
| Exit | 130 ms, cubic-bezier(0.3, 0, 0.8, 0.15) | The sponsor window fading out |
| Reveal | Opacity 0.2 → 1 and a 4–8 px rise | Paired with both curves; the layout box never moves |

GPUI finishes every animation immediately when the system asks for reduced motion, so keyboard flow and screen-reader use are unaffected. No orchestrated page-load sequences; menus and dialogs open in place.

## Shared design tokens

The look is the category standard for a desktop explorer, finished to the level of Zed and Linear: neutral surfaces, one blue accent, dense rows, and familiar controls. Use those products for their emphasis on content and understated hierarchy, and Unreal for its property inspection workflow. Avoid copying their branding or code. Dark is the initial theme. Settings presents Dark and Light side by side. Selecting either applies it immediately and restores that choice on the next launch. Both palettes fill the same semantic roles, defined in `crates/vice-app/src/style.rs` (`Ink` and `size`).

| Role | Dark / Light | Usage |
|---|---|---|
| chrome / panel / canvas | #1B1D21 · #212429 · #1A1C20 / #E9EBEE · #F3F4F6 · #FFFFFF | Title and status bars, side panes, and the centre work area. Distinguish panes by lightness and a single divider. |
| raised / hover | #2B2F35 · #2A2E34 / #E4E7EB · #EAECEF | Menus and raised controls; the pointer-over fill for rows and ghost buttons. |
| selected / selected dim | #223753 · #2C3138 / #DBE8FB · #E3E6EA | The selected row while its list has focus, and the same row after focus moves elsewhere. The current folder in the tree uses the dim fill. Selection never disappears when focus leaves. |
| text / quiet | #E3E6EA · #A3ABB5 / #1E2227 · #56606B | Primary text for filenames and values; quiet text for headers, labels, descriptions, and tree folders off the current path. Never apply disabled styling to ordinary metadata. |
| line / control | #31353C · #6E7783 / #D9DDE2 · #7B8490 | Static dividers and tree indent guides; outlines that identify interactive controls. Avoid boxing every field. |
| focus (accent) | #66ADFF / #1F5FBF | Keyboard focus ring (1 px on the list), the selected row's icon, the current tree folder's icon, the active title-bar tab underline, and primary buttons. Use the accent for nothing else: not for branding, links in body text, or file types. |
| success / warning / error | #6CC38A · #E2B862 · #F28B82 / #237A45 · #8A6400 · #C4372F | Pair each with an icon and text such as “Read failed”. Never assign them by file extension. |
| type.ui / meta / title | 13/20 · 12/18 · 15/20; headings H1 28/36 bold over a divider, H2 18/24 bold | Size/line height. Segoe UI with the system Chinese font fallback for UI text. Cascadia Mono → Consolas → system Chinese fallback only for data: paths, sizes, byte counts, timestamps, and digests. |
| row standard / compact | 28 / 24 | The tree and list share row heights and baselines. Make the whole row selectable. The disclosure arrow has a 20 × 22 hit area. |
| indent / icon | 16 / 16 (small 14) | Indent each tree level by 16 with a 1 px guide per ancestor level. Use 16 px monochrome icons; 14 px inside buttons. |
| bars / buttons | title 36, pane toolbar 36, status 26 / icon button 28, command 24 | Pane commands are ghost buttons with an icon and label, left-aligned to the text column. A section's next step may be the one filled primary button. |
| space / radius | 2, 4, 6, 8, 12, 16, 24, 32 / 0, 4, 6, 8 | Panes and rows are square. Buttons and inputs use 4; grouped lists on Home and Projects use 6; menus, popovers, and dialogs use 8. |

All text and control pairs meet the contrast targets below in both palettes; re-measure when a value changes.

Write interface labels, descriptions, and application messages in English first, as keys in `locales/en.json`; Simplified Chinese, Traditional Chinese, and Russian translations live beside it, and the language follows the system until the user picks one in Settings. Game titles stay as published in every language. Show user-supplied names and paths in their original language. Use the UI font for filenames, field labels, and descriptions. Use monospace for paths, extensions, byte counts, and timestamps. Make file sizes easy to scan in the list and give the exact byte count, grouped in thousands, beside the scaled size in the inspector. Show modification times in the local time zone with the full date, as File Explorer does. Show zero bytes as 0 B and an unknown value as “—”. If a read fails, also give the reason. Long paths can use a middle ellipsis. Preserve filename extensions wherever possible and make full values accessible without hovering.

## States and implementation constraints

- **First use.** Home opens with a left-aligned game selector laid out like a document. The level-1 title “Games” (28/36 bold) sits over a full-width divider; each franchise with more than one supported game (Grand Theft Auto, Red Dead Redemption) gets a level-2 title (18/24 bold) with a disclosure arrow, followed by plain rows; numbered sequels show only what differs from the title (IV, V Legacy), and Red Dead Redemption rows keep their full names plus an optional quiet note. Single titles such as Max Payne 3 and Other Game are listed under “Other Games” with their full names. Clicking a section title collapses or expands it; a collapsed title shows its game count, and the collapsed set is saved with the preferences. Open Project follows. From 960 wide, Recent Projects sits in a right-hand column beside the game list; below that it follows underneath. Projects and Settings use the same title scale and left-aligned column. Selecting a game enters its workspace, where New Project and Open Project are available. Opening a project restores its game selection.
- **Project search.** Ctrl+Shift+F replaces the centre list with a search surface: the query input in the pane toolbar, a one-line summary (count, hint, or skipped folders), then one row per match with its name, its folder in metadata type, and its size. The project is listed once in the background and filtered in memory as the user types; a query with a slash matches whole paths. Choosing a result closes search, opens the containing folder, and selects the entry there.
- **Hex viewer.** A read-only centre surface: the file path and size in the pane toolbar, then the signature, a Go to offset field, and the marked byte; then a column header and 16-byte rows of offset, hexadecimal bytes in two groups of eight, and printable text. The rows are a uniform list, so wheel and arrow keys scroll it; clicking a row marks its first byte with a row highlight. Bytes load in 64 KiB chunks on demand; unloaded bytes show as quiet dots.
- **Edit Mode lock.** VICE starts read-only. A title-bar lock toggles Edit Mode; turning it on asks once, with an opt-out that is saved with the preferences, and turning it off is immediate but refused while a draft is unsaved. While locked, the editor surface is read-only, save and line commands are disabled, and the editor status line says so.
- **About.** Settings opens a window with the version, developer, copyright, the full MIT license text, and the licenses of VICE's direct runtime dependencies; versions are pinned in `Cargo.lock`.
- **Game guard.** A background watcher takes one process snapshot every two seconds and compares executable names in a fixed stack buffer without allocating. Games and launchers match by exact name; the multiplayer clients FiveM, RedM, RAGE Multiplayer, and alt:V match by name prefix, so their per-build helper processes count. If one is already running, VICE still opens and shows the notice; if one appears later, the same notice covers the window. In both cases VICE quits itself after six seconds. VICE never signals or interferes with the game process.
- **Directory states.** An empty directory says so and offers Refresh; a filter with no matches offers Clear Filter. Wait for the read to finish before reporting zero items, and show a read failure as an error with an icon, the reason, and Retry.
- **Local data.** Read relative paths, entry kinds, file sizes, and modification times when a directory is requested. Reuse those values in the list and inspector. Identify links without following them. A file extension alone does not verify a game asset’s type.
- **GPUI-Kit 0.11.** Reuse the existing Theme / ActiveTheme, h_resizable / resizable_panel, and ContextMenuExt. Map global colors to theme roles. Define tree row heights, column widths, and metadata fonts as workbench-level tokens so views share the same values. Evaluate the kit’s tree / table components first for keyboard navigation and rendering visible rows. Avoid adding a docking framework just for the three-column layout.
- **State ownership.** The workspace owns the current directory and selected path. All three panels read the same selection. No panel keeps its own “current file”. Apply asynchronously loaded properties only if their file is still selected. Save panel widths and density. Temporarily collapsing a side panel must preserve user preferences.

## Acceptance criteria after implementation

1. Using only the keyboard, find a file in one directory and then a file with the same name in another. Use the inspector to tell their locations apart and copy the relative path. On return, focus is still on the original row.
2. Check that long Chinese directory names, long file extensions, 0-byte files, and entries the user lacks permission to read are each legible. Verify that 0 B, an unknown value, and a read failure are distinguishable.
3. Complete the same workflow at 1050 × 680 and 660 × 440 with different Windows display scaling settings. Collapsing the inspector preserves the selection. Widening the window restores the saved panel widths.
4. Measure contrast in both light and dark themes. Body text must reach at least 4.5:1, and key interactive boundaries and the focus indicator must reach at least 3:1. Verify that the context menu command is also accessible by keyboard. These are targets to verify after implementation. They do not describe measured rendering results from this iteration.
