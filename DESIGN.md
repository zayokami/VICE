# VICE Workbench Design Specification

**Browsing and verifying assets is the confirmed priority.** This specification defines the workbench and its acceptance criteria. Reserve the default center pane for the current directory’s asset list. Keep the model viewport out of the default workspace. The full workbench must be usable without a game, a parser, or preview images.

## Workbench layout — three columns, four regions

The application shell uses one title bar for Home, Workspace, Projects, Settings and the Windows caption controls. Use GPUI Kit icons. Navigation and window controls accept clicks, and the free space between them supports dragging and double-clicking to maximize or restore the window. The bar follows the selected theme on every page. All dimensions below use logical pixels.

| Region | Initial dimensions | Purpose and behavior |
|---|---|---|
| ① Directory tree | Left column, initially 240 wide, drag to resize within 180–480 | Answers “Where can I go?” Show directories only. The disclosure arrow only expands or collapses a branch. Selecting a directory navigates to it. Show the current directory and its ancestors. Leave files in the center list. |
| ② Asset list | Center column, fills the remaining width, aim to keep 420 available | Answers “What’s here?” Put breadcrumbs at the top with a way back to the parent directory. Below them, show Name, Type, Size, and Modified. Left-align names and right-align sizes. Users can also open directories from this list. |
| ③ Inspector | Right column, 280 wide by default, resizable and collapsible | Answers “Is this the file I need?” Show the name and type first, then the project-relative path, then the properties VICE can actually read. Wrap the path as needed and let users copy it in full. When no file is selected, show information about the current directory and omit empty fields. |
| ④ Status line | Bottom edge, normally 24 high | Show the scope on the left, for example “Current directory · 128 items, 1 selected”. Use the right side for feedback as needed, such as read progress or read-only restrictions. Keep detailed errors and the Retry action in the affected region. A transient notification alone is insufficient. |

Show all three columns in the default 1050 × 680 window. When space gets tight, hide the Modified column first, then collapse side panels to preserve room for filenames. Below a window width of 960, collapse the inspector by default and let users open it through Properties. Below 760, the directory tree can collapse too. Keep the breadcrumbs and the way back to the parent directory accessible. In a narrow window, Properties can temporarily replace the center pane. Returning to the list restores focus to the original row. Preserve the user’s saved panel widths when panels collapse automatically, and restore the previous layout when the window widens. The entire verification workflow must still work at 660 × 440.

## One selection, three views

The selected tree item shows the **current location**. The selected list row identifies the **item being inspected**. The focus ring shows **where the next keystroke goes**. Keep all three states distinct. When the user moves between list rows with the Up and Down arrow keys, update the inspector in place and keep focus and scroll position in the list. Only Tab moves focus between regions. In the tree, Left collapses a branch and Right expands it. After opening a directory, users can return to its parent and locate the directory they just entered.

A single click on a regular file selects it. It does not open an editor, run a script, or display a preview. Copy Relative Path in the context menu acts on the row the user right-clicked. The inspector offers the same command for keyboard users. Once a working parser is integrated, a preview will occupy a center tab only when the user explicitly opens it. Returning to the list preserves the directory, selection, and scroll position. Unavailable previews take up no tabs.

Text documents share the center pane with the asset list. A single click still inspects; Enter, double-click, or **Open as Text** opens an editor tab. Opening the same project-relative path again reuses its buffer. Switching surfaces keeps the list selection and open drafts; closing a modified tab requires a decision. An unsuccessful save leaves the draft in place.

## Shared design tokens

Use Zed’s emphasis on content, Linear’s understated interface hierarchy, and Unreal’s property inspection workflow as references. Avoid copying their branding. Dark is the initial theme. Settings presents Dark and Light side by side. Selecting either applies it immediately and restores that choice on the next launch. Both palettes use the same semantic roles.

| Token | Default value | Usage |
|---|---|---|
| surface.canvas / panel / raised | #17191D / #1C1F24 / #262A30 | Use for the center content, side panels, and menus, respectively. Distinguish panels with differences in lightness and a single divider. |
| text.primary / secondary | #E7E9ED / #A8AFB9 | Use primary text for filenames and field values, and secondary text for column headers and descriptions. Never apply disabled styling to ordinary metadata. |
| border.separator / control | #343941 / #727D8A | Use separator for static dividers and control for outlines that identify interactive elements. Avoid boxing every field. |
| selection.fill / accent.focus | #29394C / #8DB5E8 | Use a fill for the selected row and a 2 px ring for keyboard focus. Also distinguish the selected name by font weight. Keep the selection when focus moves away. |
| feedback.warning / error | #E6BC79 / #F49A99 | Pair these colors with text such as “Restricted access” or “Read failed”. Never assign warning colors by file extension. |
| type.ui / meta | 13/20, 12/18 | Values are font size/line height. Use the system sans serif for the UI, preferring the system Chinese font for Chinese text. For metadata, use Cascadia Mono → Consolas → system Chinese fallback. |
| tree.row.default / compact | 28 / 24 | The tree and list share row heights and baselines. Make the whole row selectable. Give the disclosure arrow a hit area of at least 24 × 24. The glyph itself can stay small. |
| tree.indent / icon.size | 12 / 16 | Indent each level by 12 and use 16 px monochrome icons. Keep names visible even in deeply nested directories. The inspector provides the full path. |
| space.scale / radius | 4, 8, 12, 16, 24 / 0, 4 | Keep panel corners square. Inputs, buttons, and menus have a maximum corner radius of 4 px. |

Write interface labels, descriptions, and application messages in English. Show user-supplied names and paths in their original language. Use the UI font for filenames, field labels, and descriptions. Use monospace for paths, extensions, byte counts, and timestamps. Make file sizes easy to scan in the list and give the exact byte count in the inspector. Show zero bytes as 0 B and an unknown value as “—”. If a read fails, also give the reason. Long paths can use a middle ellipsis. Preserve filename extensions wherever possible and make full values accessible without hovering.

## States and implementation constraints

- **First use.** Home opens with a left-aligned game selector. Selecting a game enters its workspace, where New Project and Open Project are available. Keep recent projects accessible from Home. Opening a project restores its game selection.
- **Directory states.** Show “This directory is empty” for an empty directory. Wait for the read to finish before reporting zero items, and show a read failure as an error.
- **Local data.** Read relative paths, entry kinds, file sizes, and modification times when a directory is requested. Reuse those values in the list and inspector. Identify links without following them. A file extension alone does not verify a game asset’s type.
- **GPUI-Kit 0.11.** Reuse the existing Theme / ActiveTheme, h_resizable / resizable_panel, and ContextMenuExt. Map global colors to theme roles. Define tree row heights, column widths, and metadata fonts as workbench-level tokens so views share the same values. Evaluate the kit’s tree / table components first for keyboard navigation and rendering visible rows. Avoid adding a docking framework just for the three-column layout.
- **State ownership.** The workspace owns the current directory and selected path. All three panels read the same selection. No panel keeps its own “current file”. Apply asynchronously loaded properties only if their file is still selected. Save panel widths and density. Temporarily collapsing a side panel must preserve user preferences.

## Acceptance criteria after implementation

1. Using only the keyboard, find a file in one directory and then a file with the same name in another. Use the inspector to tell their locations apart and copy the relative path. On return, focus is still on the original row.
2. Check that long Chinese directory names, long file extensions, 0-byte files, and entries the user lacks permission to read are each legible. Verify that 0 B, an unknown value, and a read failure are distinguishable.
3. Complete the same workflow at 1050 × 680 and 660 × 440 with different Windows display scaling settings. Collapsing the inspector preserves the selection. Widening the window restores the saved panel widths.
4. Measure contrast in both light and dark themes. Body text must reach at least 4.5:1, and key interactive boundaries and the focus indicator must reach at least 3:1. Verify that the context menu command is also accessible by keyboard. These are targets to verify after implementation. They do not describe measured rendering results from this iteration.
