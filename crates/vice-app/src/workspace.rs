use crate::{
    browser::{Checksum, Directory, SortColumn, SortDirection, TreeRow, TreeRowKind},
    checksum::{Comparison, compare},
    conflicts::{ConflictRow, ConflictState},
    hashgen::{Algorithm as HashAlgorithm, Format as HashFormat},
    hex::{self, ROW_BYTES, Signature},
    i18n::{t, tf},
    model_view,
    report::CompareStatus,
    rpf,
    search::{ArchiveIndex, SearchHit, SearchIndex, SearchScope},
    shell::{CompactPane, Shell, archive_has_backup, reason_text},
    style::{Ink, meta_font, row_height, size, ui_font},
    texture::DdsHeader,
    views::{MenuAction, action, dropdown, game_label},
};
use chrono::{DateTime, Local};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{Escape, Input, Textarea},
        menu::{ContextMenuExt, PopupMenuItem},
        resizable::{h_resizable, resizable_panel},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{path::Path, rc::Rc, time::SystemTime};
use vice_core::{
    Entry, EntryKind, Game, ResourceHeader, resource5_codec_name, resource5_type_name,
};

const TREE_BREAK: f32 = 760.;
const INSPECTOR_BREAK: f32 = 960.;

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn relative_path(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        ".".into()
    } else {
        path.display().to_string()
    }
}

fn entry_context_menu(
    row: impl ContextMenuExt + IntoElement + 'static,
    path: &Path,
    kind: EntryKind,
    // The asset row to select when the menu opens, if this row sits in the list.
    select_row: Option<usize>,
    cx: &Context<Shell>,
) -> AnyElement {
    let owner = cx.entity();
    let path = path.to_owned();
    row.context_menu(move |menu, window, cx| {
        // The menu consumes the right-click before the row's own handler runs,
        // so selecting here is what shows which entry the menu acts on. A row
        // already inside a multi-selection keeps the selection intact.
        if let Some(index) = select_row {
            let already_selected = owner.read_with(cx, |shell, _| shell.browser.is_selected(&path));
            if !already_selected {
                let target = path.clone();
                owner.update(cx, |shell, cx| {
                    shell.select_asset(index, target, cx);
                    cx.notify();
                });
            }
        }
        let target = path.clone();
        let menu = match kind {
            EntryKind::Directory => {
                let report_target = target.clone();
                menu.item(PopupMenuItem::new(t("assets.open_folder")).on_click(
                    window.listener_for(&owner, move |shell, _, window, cx| {
                        shell.navigate(target.clone(), window, cx)
                    }),
                ))
                .item(
                    PopupMenuItem::new(t("report.open")).on_click(window.listener_for(
                        &owner,
                        move |shell, _, window, cx| {
                            shell.report_folder(report_target.clone(), window, cx)
                        },
                    )),
                )
            }
            EntryKind::File => {
                let hex_target = target.clone();
                menu.item(PopupMenuItem::new(t("assets.open_text")).on_click(
                    window.listener_for(&owner, move |shell, _, window, cx| {
                        shell.open_text(target.clone(), window, cx)
                    }),
                ))
                .item(PopupMenuItem::new(t("hex.open")).on_click(
                    window.listener_for(&owner, move |shell, _, window, cx| {
                        shell.open_hex(hex_target.clone(), window, cx)
                    }),
                ))
            }
            EntryKind::Link | EntryKind::Unavailable => menu,
        };
        let copy = relative_path(&path);
        let menu = menu.item(PopupMenuItem::new(t("assets.copy_path")).on_click(
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
            },
        ));
        let count = owner.read_with(cx, |shell, _| shell.browser.selected_count());
        let tree_row = select_row.is_none();
        if tree_row || count == 1 {
            let rename_target = path.clone();
            let delete_target = path.clone();
            let folder_target = path.clone();
            let menu = menu
                .separator()
                .item(
                    PopupMenuItem::new(t("fileops.rename")).on_click(window.listener_for(
                        &owner,
                        move |shell, _, window, cx| {
                            shell.open_rename_at(rename_target.clone(), kind, window, cx)
                        },
                    )),
                )
                .item(PopupMenuItem::new(t("fileops.delete")).on_click(
                    window.listener_for(&owner, move |shell, _, _, cx| {
                        shell.open_delete_at(delete_target.clone(), kind, cx)
                    }),
                ));
            if kind == EntryKind::Directory {
                menu.item(PopupMenuItem::new(t("fileops.new_folder")).on_click(
                    window.listener_for(&owner, move |shell, _, window, cx| {
                        shell.open_new_folder_prompt(folder_target.clone(), window, cx)
                    }),
                ))
            } else {
                menu
            }
        } else if count > 1 {
            let label = |key: &str| tf(key, &[("count", &count.to_string())]);
            let can_convert = owner.read_with(cx, |shell, _| {
                shell
                    .project
                    .as_ref()
                    .is_some_and(|project| matches!(project.game, Game::GtaVLegacy | Game::GtaIv))
            });
            let menu = menu
                .separator()
                .item(PopupMenuItem::new(label("assets.copy_paths")).on_click(
                    window.listener_for(&owner, |shell, _, _, cx| shell.copy_selected_paths(cx)),
                ))
                .item(
                    PopupMenuItem::new(label("assets.checksum_selected")).on_click(
                        window.listener_for(&owner, |shell, _, window, cx| {
                            shell.report_selected(window, cx)
                        }),
                    ),
                )
                .item(
                    PopupMenuItem::new(label("assets.export_selected")).on_click(
                        window.listener_for(&owner, |shell, _, _, cx| shell.export_selected(cx)),
                    ),
                );
            if can_convert {
                menu.item(PopupMenuItem::new(t("texture.convert_selected")).on_click(
                    window.listener_for(&owner, |shell, _, _, cx| shell.convert_selected_dds(cx)),
                ))
            } else {
                menu
            }
        } else {
            menu
        }
    })
    .into_any_element()
}

fn kind(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Directory => t("kind.folder"),
        EntryKind::Link => t("kind.link"),
        EntryKind::Unavailable => t("kind.unknown"),
        EntryKind::File => entry
            .relative
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_uppercase())
            .unwrap_or_else(|| t("kind.file")),
    }
}
fn item_count(count: usize) -> String {
    tf(
        if count == 1 {
            "assets.count_one"
        } else {
            "assets.count_many"
        },
        &[("count", &count.to_string())],
    )
}
fn bytes(value: Option<u64>) -> String {
    match value {
        None => "—".into(),
        Some(value) if value < 1024 => format!("{value} B"),
        Some(value) => {
            let mut amount = value as f64;
            let mut unit = "B";
            for next in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
                if amount < 1024. {
                    break;
                }
                amount /= 1024.;
                unit = next;
            }
            format!("{amount:.1} {unit}")
        }
    }
}
fn modified(value: Option<SystemTime>, format: &str) -> String {
    value
        .map(|value| DateTime::<Local>::from(value).format(format).to_string())
        .unwrap_or_else(|| "—".into())
}

/// Groups digits in threes, such as 699,192, so byte counts compare at a glance.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The scaled size followed by the exact byte count, as File Explorer shows it.
fn size_with_bytes(value: Option<u64>) -> String {
    match value {
        None => "—".into(),
        Some(value) if value < 1024 => tf("props.bytes_exact", &[("bytes", &grouped(value))]),
        Some(value) => tf(
            "props.size_and_bytes",
            &[("size", &bytes(Some(value))), ("bytes", &grouped(value))],
        ),
    }
}

fn vector_text(values: &[f32; 4]) -> String {
    if values.iter().all(|value| value.is_finite()) {
        format!(
            "{:.2}, {:.2}, {:.2}, {:.2}",
            values[0], values[1], values[2], values[3]
        )
    } else {
        "—".into()
    }
}

/// A label/value row for a narrow Properties section.
fn property_field(id: &'static str, label: String, value: String, ink: Ink) -> Div {
    div()
        .w_full()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_none()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .text_color(ink.quiet)
                .child(label),
        )
        .child(
            meta(value.clone())
                .id(id)
                .aria_label(value)
                .test_support()
                .min_w_0()
                .text_right(),
        )
}

/// A label followed by a wrapped list, for shader and texture references.
fn wrapped_field(id: &'static str, label: String, value: String, ink: Ink) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.))
        .debug_selector(move || id.into())
        .child(
            div()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .text_color(ink.quiet)
                .child(label),
        )
        .child(meta(value).whitespace_normal().text_color(ink.text))
}
fn panel(ink: Ink) -> Div {
    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(ink.panel)
        .font(ui_font())
        .text_size(px(size::TEXT))
        .line_height(px(size::TEXT_LINE))
        .text_color(ink.text)
}
/// A pane toolbar. Panes share its height so their top edges line up.
fn bar(ink: Ink) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(size::TOOLBAR))
        .flex_none()
        .pl(px(size::PANE_X))
        .pr(px(4.))
        .text_size(px(size::META))
        .text_color(ink.quiet)
        .border_b_1()
        .border_color(ink.line)
}
fn meta(value: String) -> Div {
    div()
        .font(meta_font())
        .text_size(px(size::META))
        .line_height(px(size::META_LINE))
        .child(value)
}
/// A small muted heading that opens a group of related fields.
fn section_label(label: String, ink: Ink) -> Div {
    div()
        .text_size(px(size::META))
        .line_height(px(size::META_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink.quiet)
        .child(label)
}

/// One group of Properties fields: a divider, then a tight column.
fn section(ink: Ink) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(6.))
        .pt(px(size::PANE_X))
        .border_t_1()
        .border_color(ink.line)
}

/// A message block for empty, failed and loading panes.
fn notice(ink: Ink) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .max_w(px(420.))
        .px(px(size::PANE_X))
        .py(px(size::SECTION_GAP))
        .text_color(ink.text)
}

fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

fn utility(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: impl Into<SharedString>,
    cx: &Context<Shell>,
    run: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .icon(Icon::new(glyph).size(px(size::ICON)))
        .accessibility_label(label.clone())
        .tooltip(label)
        .ghost()
        .compact()
        .size(px(size::ICON_BUTTON))
        .tab_stop(true)
        .on_click(cx.listener(move |shell, _, window, cx| run(shell, window, cx)))
}

/// A labelled command inside a pane: ghost, 24 px tall, left-aligned.
fn command(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: impl Into<SharedString>,
    cx: &Context<Shell>,
    run: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Button {
    action(id, label, cx, run)
        .icon(Icon::new(glyph).size(px(size::ICON_SMALL)))
        .ghost()
        .small()
        .h(px(size::BUTTON))
}

fn entry_icon(kind: EntryKind) -> IconName {
    match kind {
        EntryKind::Directory => IconName::Folder,
        EntryKind::File => IconName::File,
        EntryKind::Link => IconName::ExternalLink,
        EntryKind::Unavailable => IconName::TriangleAlert,
    }
}

const KIND_COLUMN: f32 = 56.;
const SIZE_COLUMN: f32 = 80.;
const HEX_ROW: f32 = 20.;
const HEX_CELL: f32 = 22.;
const HEX_GROUP_GAP: f32 = 8.;
/// The approximate advance of one metadata-font character at 12 px.
const HEX_CHAR: f32 = 7.4;
const TIME_COLUMN: f32 = 120.;

// UniformList lays out each item as a root. Resolve its width against the list
// viewport so the flexible name cell gets the same space as the header's.
fn table_row(name: Div, kind: Div, size: Div, time: Option<Div>) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(size::PANE_X))
        .child(name.flex_1().min_w_0().overflow_hidden())
        .child(kind.w(px(KIND_COLUMN)).flex_none().truncate())
        .child(
            size.w(px(SIZE_COLUMN))
                .flex_none()
                .text_right()
                .whitespace_nowrap(),
        )
        .children(time.map(|cell| {
            cell.w(px(TIME_COLUMN))
                .flex_none()
                .text_right()
                .whitespace_nowrap()
        }))
}

fn sort_header(
    shell: &Shell,
    label: &'static str,
    id: &'static str,
    column: SortColumn,
    ink: Ink,
    cx: &Context<Shell>,
) -> Div {
    let active = shell.browser.sort_column == column;
    let direction = shell.browser.sort_direction;
    let state = match (active, direction) {
        (true, SortDirection::Ascending) => t("column.ascending"),
        (true, SortDirection::Descending) => t("column.descending"),
        (false, _) => t("column.unsorted"),
    };
    let label = t(label);
    let accessible_label = if column == SortColumn::Modified {
        tf("column.sort_modified", &[("state", &state)])
    } else {
        tf("column.sort", &[("column", &label), ("state", &state)])
    };
    let indicator = active.then(|| {
        icon(
            match direction {
                SortDirection::Ascending => IconName::ArrowUp,
                SortDirection::Descending => IconName::ArrowDown,
            },
            12.,
            ink.text,
        )
    });
    let right = matches!(column, SortColumn::Size | SortColumn::Modified);
    div()
        .flex()
        .items_center()
        .when(right, |cell| cell.justify_end())
        .child(
            Button::new(id)
                .accessibility_label(accessible_label.clone())
                .tooltip(accessible_label)
                .ghost()
                .compact()
                .small()
                .h(px(22.))
                .px(px(4.))
                .mx(px(-4.))
                .tab_stop(true)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(size::META))
                        .text_color(if active { ink.text } else { ink.quiet })
                        .when(active, |cell| cell.font_weight(FontWeight::SEMIBOLD))
                        .when(right, |cell| cell.children(indicator.clone()))
                        .child(label)
                        .when(!right, |cell| cell.children(indicator)),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    if let Some(index) = shell.browser.sort_by(column) {
                        shell
                            .list_scroll
                            .scroll_to_item(index, ScrollStrategy::Nearest);
                    }
                    window.focus(&shell.list_focus, cx);
                    cx.notify();
                })),
        )
}

impl Shell {
    fn asset_count(&self, total: usize) -> String {
        let total = item_count(total);
        if self.browser.filter().is_empty() {
            total
        } else {
            tf(
                "assets.count_filtered",
                &[
                    ("visible", &self.browser.visible_len().to_string()),
                    ("total", &total),
                ],
            )
        }
    }

    pub fn scope(&self) -> String {
        match self.browser.folders.get(&self.browser.current) {
            Some(Directory::Ready(rows)) => tf(
                "status.scope",
                &[
                    ("count", &self.asset_count(rows.len())),
                    ("selected", &self.browser.selected_count().to_string()),
                ],
            ),
            Some(Directory::Failed(_)) => t("status.read_failed"),
            _ => t("status.loading"),
        }
    }

    fn set_tree_expanded(&mut self, path: &Path, expanded: bool, cx: &mut Context<Self>) {
        self.browser.set_expanded(path, expanded);
        if expanded {
            self.expand(path.to_owned(), cx);
        }
        cx.notify();
    }

    fn directory_row(&self, item: &TreeRow, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let path = item.path.as_path();
        let depth = item.depth.min(10);
        // One 1 px guide per ancestor level, centred under that level's disclosure arrow.
        let guides = (1..=depth).map(move |level| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(4. + (level - 1) as f32 * size::INDENT + 10.))
                .w(px(1.))
                .bg(ink.line)
        });
        let row = div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .h(px(row_height(self.prefs.compact)))
            .pl(px(4. + depth as f32 * size::INDENT))
            .pr(px(4.))
            .overflow_hidden()
            .children(guides);
        match item.kind {
            TreeRowKind::Loading => {
                return row
                    .text_color(ink.quiet)
                    .child(div().pl(px(22.)).child(t("pane.loading")))
                    .into_any_element();
            }
            TreeRowKind::Retry => {
                let retry = path.to_owned();
                return row
                    .child(
                        action(
                            SharedString::from(format!("retry-dir:{}", path.display())),
                            t("pane.read_failed_retry"),
                            cx,
                            move |shell, _, cx| {
                                shell.browser.folders.remove(&retry);
                                shell.expand(retry.clone(), cx);
                            },
                        )
                        .compact(),
                    )
                    .into_any_element();
            }
            TreeRowKind::Folder => {}
        }
        let root = path.as_os_str().is_empty();
        let label = if root {
            self.project.as_ref().unwrap().name.clone()
        } else {
            name(path)
        };
        let expanded = self.browser.expanded.contains(path);
        let target = path.to_owned();
        let folder = target.clone();
        let key = SharedString::from(format!("dir:{}", path.display()));
        let current = self.browser.current == path;
        // Ancestors of the current folder keep full-strength text, so the path reads down the tree.
        let on_path = current || self.browser.current.starts_with(path);
        let toggle = utility(
            SharedString::from(format!("fold:{}", path.display())),
            if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
            if expanded {
                tf("pane.collapse_named", &[("name", &label)])
            } else {
                tf("pane.expand_named", &[("name", &label)])
            },
            cx,
            move |shell, _, cx| {
                let expanded = !shell.browser.expanded.contains(&target);
                shell.set_tree_expanded(&target, expanded, cx);
            },
        )
        .w(px(20.))
        .h(px(22.))
        .text_color(ink.quiet)
        .aria_expanded(expanded);
        let keyboard_folder = folder.clone();
        let row = row
            .id(ElementId::Path(path.into()))
            .when(current, |row| row.bg(ink.selected_dim))
            .when(!current, |row| row.hover(move |row| row.bg(ink.hover)))
            .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, _, cx| {
                let expanded = match event.keystroke.key.as_str() {
                    "right" => true,
                    "left" => false,
                    _ => return,
                };
                shell.set_tree_expanded(&keyboard_folder, expanded, cx);
                cx.stop_propagation();
            }))
            .child(toggle)
            .child(
                Button::new(key)
                    .tab_stop(true)
                    .ghost()
                    .compact()
                    .accessibility_label(label.clone())
                    .toggled(current)
                    .h(px(22.))
                    .min_w_0()
                    .flex_1()
                    .px(px(4.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(if on_path { ink.text } else { ink.quiet })
                            .child(icon(
                                if current || expanded {
                                    IconName::FolderOpen
                                } else {
                                    IconName::Folder
                                },
                                size::ICON,
                                if current { ink.focus } else { ink.quiet },
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(current || root, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(label),
                            ),
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.navigate(folder.clone(), window, cx)
                    })),
            );
        entry_context_menu(row, path, EntryKind::Directory, None, cx)
    }

    fn asset_row(
        &self,
        index: usize,
        show_time: bool,
        list_focused: bool,
        ink: Ink,
        cx: &Context<Self>,
    ) -> AnyElement {
        let entry = self.browser.visible_row(index).unwrap();
        let path = entry.relative.clone();
        let select = path.clone();
        let kind_label = kind(entry);
        let directory = entry.kind == EntryKind::Directory;
        let file = entry.kind == EntryKind::File;
        let selected = self.browser.is_selected(&path);
        // Selection keeps its fill when focus leaves the list, at a quieter strength.
        // The selection keeps its full fill when focus moves away, so right-clicking a
        // row still shows which file the menu acts on.
        let fill = ink.selected;
        let filename = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(
                entry_icon(entry.kind),
                size::ICON,
                if selected && list_focused {
                    ink.focus
                } else {
                    ink.quiet
                },
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_color(ink.text)
                    .when(selected, |cell| cell.font_weight(FontWeight::SEMIBOLD))
                    .child(name(&path)),
            );
        let row = table_row(
            filename,
            div()
                .text_size(px(size::META))
                .child(kind_label.clone())
                .debug_selector(|| format!("asset-kind-{index}")),
            meta(bytes(entry.bytes)),
            show_time.then(|| meta(modified(entry.modified, "%Y-%m-%d %H:%M"))),
        )
        .id(ElementId::Path(path.as_path().into()))
        .test_support()
        .role(Role::ListBoxOption)
        .aria_selected(selected)
        .aria_label(format!("{}, {}", path.display(), kind_label))
        .h(px(row_height(self.prefs.compact)))
        .text_color(ink.quiet)
        .cursor_pointer()
        .when(selected, |row| row.bg(fill))
        .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |shell, _, window, cx| {
                if !shell.browser.is_selected(&select) {
                    shell.select_asset(index, select.clone(), cx);
                }
                window.focus(&shell.list_focus, cx);
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
            let modifiers = event.modifiers();
            if directory && event.click_count() == 2 {
                shell.navigate(path.clone(), window, cx);
            } else if modifiers.control {
                shell.toggle_asset(index, path.clone(), cx);
                window.focus(&shell.list_focus, cx);
                cx.notify();
            } else if modifiers.shift {
                shell.extend_asset(index, cx);
                window.focus(&shell.list_focus, cx);
                cx.notify();
            } else {
                shell.select_asset(index, path.clone(), cx);
                if file && event.click_count() == 2 {
                    shell.open_selected_text(window, cx);
                } else {
                    window.focus(&shell.list_focus, cx);
                }
                cx.notify();
            }
        }));
        entry_context_menu(row, &entry.relative, entry.kind, Some(index), cx)
    }

    fn assets(
        &self,
        ink: Ink,
        wide: bool,
        show_tree_button: bool,
        wide_tree: bool,
        show_time: bool,
        cx: &Context<Self>,
    ) -> Div {
        let path = &self.browser.current;
        let project = &self.project.as_ref().unwrap().name;
        let mut crumbs = div()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap(px(2.))
            .text_size(px(size::TEXT))
            .overflow_hidden();
        for crumb in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let root = crumb.as_os_str().is_empty();
            let label = if root { project.clone() } else { name(crumb) };
            if !root {
                crumbs = crumbs.child(icon(IconName::ChevronRight, 12., ink.quiet).flex_none());
            }
            crumbs = if crumb == path {
                crumbs.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .px(px(4.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink.text)
                        .child(label),
                )
            } else {
                let target = crumb.to_owned();
                crumbs.child(
                    action(
                        SharedString::from(format!("crumb:{}", crumb.display())),
                        label,
                        cx,
                        move |shell, window, cx| shell.navigate(target.clone(), window, cx),
                    )
                    .compact()
                    .ghost()
                    .small()
                    .min_w_0()
                    .px(px(4.))
                    .text_color(ink.quiet),
                )
            };
        }
        let count = match self.browser.folders.get(path) {
            Some(Directory::Ready(entries)) => Some(self.asset_count(entries.len())),
            _ => None,
        };
        let body = panel(ink)
            .bg(ink.canvas)
            .child(
                bar(ink)
                    .when(show_tree_button, |bar| {
                        bar.child(
                            action(
                                "reveal-tree",
                                t("pane.folders"),
                                cx,
                                move |shell, window, cx| {
                                    if shell.hide_tree && wide_tree {
                                        shell.hide_tree = false;
                                        window.focus(&shell.list_focus, cx);
                                    } else {
                                        shell.compact_pane = CompactPane::Tree;
                                        window.focus(&shell.inspector_focus, cx);
                                    }
                                    cx.notify();
                                },
                            )
                            .ghost()
                            .compact()
                            .small()
                            .icon(IconName::PanelLeftOpen),
                        )
                    })
                    .children(path.parent().map(|parent| {
                        let target = parent.to_owned();
                        utility(
                            "parent",
                            IconName::ArrowUp,
                            t("assets.up"),
                            cx,
                            move |shell, window, cx| shell.navigate(target.clone(), window, cx),
                        )
                    }))
                    .child(crumbs)
                    .children(count.map(|count| {
                        div()
                            .id("asset-count")
                            .flex_none()
                            .px(px(4.))
                            .text_color(ink.quiet)
                            .child(count)
                    }))
                    .child(
                        Button::new("edit-mode")
                            .accessibility_label(t(if self.prefs.edit_locked {
                                "editmode.unlock_hint"
                            } else {
                                "editmode.lock_hint"
                            }))
                            .tooltip(t(if self.prefs.edit_locked {
                                "editmode.unlock_hint"
                            } else {
                                "editmode.lock_hint"
                            }))
                            .tab_stop(true)
                            .ghost()
                            .compact()
                            .size(px(size::ICON_BUTTON))
                            .icon(
                                Icon::default()
                                    .path(if self.prefs.edit_locked {
                                        "icons/lock.svg"
                                    } else {
                                        "icons/lock-open.svg"
                                    })
                                    .with_size(px(size::ICON)),
                            )
                            .text_color(if self.prefs.edit_locked {
                                ink.quiet
                            } else {
                                ink.focus
                            })
                            .on_click(cx.listener(|shell, _, _, cx| shell.toggle_edit_lock(cx))),
                    )
                    .child(utility(
                        "filter-assets",
                        IconName::Search,
                        t("assets.filter"),
                        cx,
                        |shell, window, cx| shell.focus_asset_filter(window, cx),
                    ))
                    .child(utility(
                        "new-folder",
                        IconName::FolderPlus,
                        t("fileops.new_folder"),
                        cx,
                        |shell, window, cx| {
                            let parent = shell.browser.current.clone();
                            shell.open_new_folder_prompt(parent, window, cx);
                        },
                    ))
                    .child(utility(
                        "hash-generator",
                        IconName::Hash,
                        t("hashgen.open"),
                        cx,
                        |shell, window, cx| shell.open_hash_generator(window, cx),
                    ))
                    .child(utility(
                        "search-project",
                        IconName::FolderSearch,
                        t("search.open"),
                        cx,
                        |shell, window, cx| shell.open_search(window, cx),
                    ))
                    .child(utility(
                        "conflicts",
                        IconName::TriangleAlert,
                        t("conflicts.open"),
                        cx,
                        |shell, window, cx| shell.open_conflicts(window, cx),
                    ))
                    .child(utility(
                        "checksum-report",
                        IconName::ListChecks,
                        t("report.open"),
                        cx,
                        |shell, window, cx| shell.open_report(window, cx),
                    ))
                    .child(utility(
                        "refresh",
                        IconName::RefreshCw,
                        t("assets.refresh"),
                        cx,
                        |shell, _, cx| shell.refresh(cx),
                    ))
                    .when(!wide || self.hide_inspector, |bar| {
                        bar.child(utility(
                            "properties",
                            IconName::PanelRightOpen,
                            t("pane.properties"),
                            cx,
                            move |shell, window, cx| {
                                if wide {
                                    shell.hide_inspector = false;
                                } else {
                                    shell.compact_pane = CompactPane::Inspector;
                                }
                                window.focus(&shell.inspector_focus, cx);
                                cx.notify();
                            },
                        ))
                    }),
            )
            .when_some(self.asset_filter.as_ref(), |body, filter| {
                body.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .h(px(size::TOOLBAR))
                        .pl(px(size::PANE_X))
                        .pr(px(4.))
                        .border_b_1()
                        .border_color(ink.line)
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.close_asset_filter(window, cx)
                        }))
                        .child(
                            Input::new(&filter.input)
                                .id("asset-filter-input")
                                .aria_label(t("assets.filter_label"))
                                .small()
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(utility(
                            "close-filter",
                            IconName::Close,
                            t("assets.filter_close"),
                            cx,
                            |shell, window, cx| shell.close_asset_filter(window, cx),
                        )),
                )
            });
        let header = table_row(
            sort_header(self, "column.name", "sort-name", SortColumn::Name, ink, cx)
                .overflow_hidden(),
            sort_header(self, "column.type", "sort-type", SortColumn::Type, ink, cx)
                .debug_selector(|| "header-kind".into()),
            sort_header(self, "column.size", "sort-size", SortColumn::Size, ink, cx),
            show_time.then(|| {
                sort_header(
                    self,
                    "column.modified",
                    "sort-modified",
                    SortColumn::Modified,
                    ink,
                    cx,
                )
            }),
        )
        .h(px(28.))
        .flex_none()
        .border_b_1()
        .border_color(ink.line)
        .text_size(px(size::META))
        .line_height(px(size::META_LINE))
        .text_color(ink.quiet);
        let contents = match self.browser.folders.get(path) {
            Some(Directory::Ready(_)) if self.browser.visible_len() > 0 => {
                let list = uniform_list(
                    "assets",
                    self.browser.visible_len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, window, cx| {
                        let focused = shell.list_focus.contains_focused(window, cx);
                        range
                            .map(|index| shell.asset_row(index, show_time, focused, ink, cx))
                            .collect()
                    }),
                )
                .track_scroll(&self.list_scroll)
                .w_full()
                .flex_1()
                .min_h_0();
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(header)
                    .child(list)
            }
            Some(Directory::Ready(entries)) => div().child(header).child(
                notice(ink)
                    .text_color(ink.quiet)
                    .child(if entries.is_empty() {
                        t("assets.empty")
                    } else {
                        t("assets.no_match")
                    })
                    .child(div().child(if entries.is_empty() {
                        command(
                            "empty-refresh",
                            IconName::RefreshCw,
                            t("assets.refresh"),
                            cx,
                            |shell, _, cx| shell.refresh(cx),
                        )
                    } else {
                        command(
                            "empty-clear-filter",
                            IconName::Close,
                            t("assets.clear_filter"),
                            cx,
                            |shell, window, cx| shell.close_asset_filter(window, cx),
                        )
                    })),
            ),
            Some(Directory::Failed(error)) => notice(ink)
                .child(
                    div()
                        .id("folder-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(div().min_w_0().child(error.clone())),
                )
                .child(div().child(command(
                    "retry",
                    IconName::RefreshCw,
                    t("assets.retry"),
                    cx,
                    |shell, _, cx| shell.refresh(cx),
                ))),
            _ => notice(ink).text_color(ink.quiet).child(t("pane.loading")),
        };
        let owner = cx.entity();
        body.child(
            div()
                .id("asset-focus")
                .test_support()
                .role(Role::ListBox)
                .aria_label(t("assets.list_label"))
                .track_focus(&self.list_focus)
                .tab_stop(true)
                .flex_1()
                .min_h_0()
                .border_1()
                .border_color(ink.canvas)
                .focus_visible(move |style| style.border_color(ink.focus))
                .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" if shell.asset_filter.is_some() => {
                            shell.close_asset_filter(window, cx);
                        }
                        "up" | "down" => {
                            let down = event.keystroke.key == "down";
                            let index = if event.keystroke.modifiers.shift {
                                shell.shift_asset(down, cx)
                            } else {
                                shell.step_asset(down, cx)
                            };
                            if let Some(index) = index {
                                shell
                                    .list_scroll
                                    .scroll_to_item(index, ScrollStrategy::Nearest);
                            }
                        }
                        "a" if event.keystroke.modifiers.control => {
                            shell.select_all_assets(cx);
                        }
                        "f2" => shell.open_rename_prompt(window, cx),
                        "delete" => shell.open_delete_prompt(cx),
                        "enter" => {
                            if let Some(entry) = shell.browser.selection() {
                                if entry.kind == EntryKind::Directory {
                                    shell.navigate(entry.relative.clone(), window, cx);
                                } else if entry.kind == EntryKind::File {
                                    shell.open_selected_text(window, cx);
                                }
                            }
                        }
                        "backspace" => {
                            if let Some(parent) = shell.browser.current.parent() {
                                shell.navigate(parent.to_owned(), window, cx);
                            }
                        }
                        "c" if event.keystroke.modifiers.control => {
                            if shell.browser.selected_count() > 1 {
                                shell.copy_selected_paths(cx);
                            } else if let Some(entry) = shell.browser.selection() {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    entry.relative.display().to_string(),
                                ));
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(contents)
                .context_menu(move |menu, window, _| {
                    menu.item(PopupMenuItem::new(t("report.open")).on_click(
                        window.listener_for(&owner, |shell, _, window, cx| {
                            shell.open_report(window, cx)
                        }),
                    ))
                    .item(
                        PopupMenuItem::new(t("assets.refresh")).on_click(
                            window.listener_for(&owner, |shell, _, _, cx| shell.refresh(cx)),
                        ),
                    )
                }),
        )
    }

    fn hex_row(&self, row: u64, digits: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(view) = &self.hex else {
            return div().into_any_element();
        };
        let len = view.len.unwrap_or(0);
        let start = row.saturating_mul(ROW_BYTES);
        let end = (start + ROW_BYTES).min(len);
        let selected = view.mark.is_some_and(|mark| mark / ROW_BYTES == row);
        // One text run per column: far fewer elements to lay out than a cell per byte.
        let (mut hex_before, mut hex_marked, mut hex_after) =
            (String::new(), String::new(), String::new());
        let (mut text_before, mut text_marked, mut text_after) =
            (String::new(), String::new(), String::new());
        let mut in_after = false;
        for offset in start..start + ROW_BYTES {
            let column = offset - start;
            if column == 8 {
                for part in [&mut hex_before, &mut hex_marked, &mut hex_after] {
                    part.push(' ');
                }
            }
            if offset >= end {
                hex_before.push_str("   ");
                text_before.push(' ');
                continue;
            }
            let byte = view.chunks.byte(offset);
            let marked = view.mark == Some(offset);
            if marked {
                in_after = true;
            }
            let hex_part = match byte {
                Some(byte) => format!("{byte:02X} "),
                None => "·· ".to_owned(),
            };
            let glyph = byte.map_or('·', hex::ascii);
            if marked {
                hex_marked = hex_part;
                text_marked = glyph.to_string();
            } else if in_after {
                hex_after.push_str(&hex_part);
                text_after.push(glyph);
            } else {
                hex_before.push_str(&hex_part);
                text_before.push(glyph);
            }
        }
        let hex_cell = div()
            .flex()
            .flex_none()
            .text_color(ink.text)
            .child(hex_before)
            .when(!hex_marked.is_empty(), |cell| {
                cell.child(
                    div()
                        .bg(ink.selected)
                        .font_weight(FontWeight::BOLD)
                        .child(hex_marked),
                )
            })
            .child(hex_after);
        let text_cell = div()
            .flex()
            .flex_none()
            .text_color(ink.text)
            .child(text_before)
            .when(!text_marked.is_empty(), |cell| {
                cell.child(div().bg(ink.selected).child(text_marked))
            })
            .child(text_after);
        div()
            .id(("hex-row", row))
            .h(px(HEX_ROW))
            .flex()
            .flex_none()
            .when(selected, |this| this.bg(ink.selected))
            .items_center()
            .gap(px(16.))
            .px(px(size::PANE_X))
            .font(meta_font())
            .text_size(px(size::META))
            .child(
                div()
                    .w(px(digits as f32 * HEX_CHAR + 4.))
                    .flex_none()
                    .text_color(ink.quiet)
                    .child(format!("{start:0digits$X}")),
            )
            .child(hex_cell)
            .child(text_cell)
            .on_click(cx.listener(move |shell, _, window, cx| {
                if let Some(view) = &mut shell.hex {
                    // Clicking a row marks its first byte and keeps the row highlighted.
                    view.mark = Some(row.saturating_mul(ROW_BYTES));
                    window.focus(&view.focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn hex_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(view) = &self.hex else {
            return div();
        };
        let digits = hex::offset_digits(view.len.unwrap_or(0));
        let signature = view.signature.map(|signature| match signature {
            Signature::Rpf(version) => tf("hex.sig.rpf", &[("version", &version.to_string())]),
            Signature::Rsc(version) => tf("hex.sig.rsc", &[("version", &version.to_string())]),
            Signature::Dds => t("hex.sig.dds"),
            Signature::Png => t("hex.sig.png"),
            Signature::Jpeg => t("hex.sig.jpeg"),
            Signature::Zip => t("hex.sig.zip"),
            Signature::Gzip => t("hex.sig.gzip"),
            Signature::Ogg => t("hex.sig.ogg"),
            Signature::Wav => t("hex.sig.wav"),
            Signature::Executable => t("hex.sig.exe"),
            Signature::Xml => t("hex.sig.xml"),
            Signature::Utf8Bom => t("hex.sig.utf8_bom"),
        });
        let mark = view.mark.map(|offset| {
            let value = view
                .chunks
                .byte(offset)
                .map_or_else(|| "··".to_owned(), |byte| format!("0x{byte:02X}"));
            tf(
                "hex.mark",
                &[
                    ("hex", &format!("0x{offset:X}")),
                    ("decimal", &grouped(offset)),
                    ("value", &value),
                ],
            )
        });
        let info = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(4.))
            .min_h(px(36.))
            .py(px(4.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(
                div()
                    .id("hex-signature")
                    .test_support()
                    .aria_label(signature.clone().unwrap_or_else(|| t("hex.no_signature")))
                    .child(match &signature {
                        Some(name) => tf("hex.signature", &[("name", name)]),
                        None if view.len.is_none() => t("hex.reading"),
                        None => t("hex.no_signature"),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(t("hex.goto_label"))
                    .child(
                        Input::new(&view.goto)
                            .id("hex-goto")
                            .aria_label(t("hex.goto_label"))
                            .small()
                            .w(px(160.)),
                    ),
            )
            .children(
                view.goto_error
                    .clone()
                    .map(|error| div().text_color(ink.warning).child(error)),
            )
            .children(mark.map(|mark| {
                div()
                    .id("hex-mark")
                    .role(Role::Status)
                    .font(meta_font())
                    .text_color(ink.text)
                    .child(mark)
            }));
        let notice_row = |id: &'static str, glyph, color, message: String, action: Button| {
            div()
                .id(id)
                .role(Role::Alert)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(size::PANE_X))
                .py(px(4.))
                .border_b_1()
                .border_color(ink.line)
                .text_color(color)
                .child(icon(glyph, size::ICON_SMALL, color))
                .child(div().flex_1().min_w_0().child(message))
                .child(action)
        };
        let header = div()
            .h(px(28.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .font(meta_font())
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(
                div()
                    .w(px(digits as f32 * HEX_CHAR + 4.))
                    .flex_none()
                    .font(ui_font())
                    .child(t("hex.column_offset")),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .children((0..ROW_BYTES).map(|column| {
                        div()
                            .w(px(HEX_CELL))
                            .ml(px(if column == 8 { HEX_GROUP_GAP } else { 0. }))
                            .text_center()
                            .child(format!("{column:02X}"))
                    })),
            )
            .child(div().font(ui_font()).child(t("hex.column_text")));
        let rows_total = hex::row_count(view.len.unwrap_or(0));
        // Until the first chunk reports the length there is one placeholder row.
        let count = if view.len.is_none() {
            1
        } else {
            rows_total.min(usize::MAX as u64) as usize
        };
        let list = uniform_list(
            "hex-rows",
            count,
            cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                shell.ensure_hex_rows(range.start as u64, range.end as u64, cx);
                range
                    .map(|row| shell.hex_row(row as u64, digits, ink, cx))
                    .collect()
            }),
        )
        .track_scroll(&view.scroll)
        .w_full()
        .flex_1()
        .min_h_0();
        let contents = if view.len == Some(0) && !view.chunks.get(0).is_some() {
            div().child(t("hex.reading")).into_any_element()
        } else if view.len == Some(0) {
            notice(ink)
                .text_color(ink.quiet)
                .child(t("hex.empty"))
                .into_any_element()
        } else {
            list.into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| shell.close_hex(window, cx)),
                    )
                    .child(icon(IconName::Binary, size::ICON, ink.quiet))
                    .child(
                        meta(view.path.display().to_string())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(ink.text),
                    )
                    .children(
                        view.len
                            .map(|len| meta(size_with_bytes(Some(len))).id("hex-size").flex_none()),
                    )
                    .child(utility(
                        "close-hex",
                        IconName::Close,
                        t("hex.close"),
                        cx,
                        |shell, window, cx| shell.close_hex(window, cx),
                    )),
            )
            .child(info)
            .when(view.changed, |surface| {
                surface.child(notice_row(
                    "hex-changed",
                    IconName::TriangleAlert,
                    ink.warning,
                    t("hex.changed"),
                    command(
                        "hex-reload",
                        IconName::RefreshCw,
                        t("hex.reload"),
                        cx,
                        |shell, _, cx| shell.reload_hex(cx),
                    ),
                ))
            })
            .children(view.error.clone().map(|error| {
                notice_row(
                    "hex-error",
                    IconName::CircleAlert,
                    ink.error,
                    error,
                    command(
                        "hex-retry",
                        IconName::RefreshCw,
                        t("assets.retry"),
                        cx,
                        |shell, _, cx| shell.retry_hex(cx),
                    ),
                )
            }))
            .child(header)
            .child(
                div()
                    .id("hex-focus")
                    .test_support()
                    .role(Role::Grid)
                    .aria_label(tf(
                        "hex.label",
                        &[("path", &view.path.display().to_string())],
                    ))
                    .track_focus(&view.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        let Some(view) = &shell.hex else {
                            return;
                        };
                        let rows_total = hex::row_count(view.len.unwrap_or(0));
                        match event.keystroke.key.as_str() {
                            "up" => shell.scroll_hex_by(-1, cx),
                            "down" => shell.scroll_hex_by(1, cx),
                            "pageup" => shell.scroll_hex_by(-20, cx),
                            "pagedown" => shell.scroll_hex_by(20, cx),
                            "home" => shell.scroll_hex_to(0, cx),
                            "end" => shell.scroll_hex_to(rows_total.saturating_sub(1) as usize, cx),
                            "g" if event.keystroke.modifiers.control => {
                                let goto = view.goto.focus_handle(cx);
                                window.focus(&goto, cx);
                            }
                            "escape" => shell.close_hex(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(contents),
            )
    }

    fn search_row(&self, index: usize, focused: bool, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(search) = &self.search else {
            return div().into_any_element();
        };
        let Some(hit) = search.hits.get(index) else {
            return div().into_any_element();
        };
        let (item_name, folder, glyph, size, aria) = match hit {
            SearchHit::File(entry_index) => {
                let Some(SearchIndex::Ready(walk)) = &self.search_index else {
                    return div().into_any_element();
                };
                let Some(entry) = walk.entries.get(*entry_index) else {
                    return div().into_any_element();
                };
                let folder = entry
                    .relative
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_else(|| t("search.root"));
                (
                    name(&entry.relative),
                    folder,
                    entry_icon(entry.kind),
                    bytes(entry.bytes),
                    entry.relative.display().to_string(),
                )
            }
            SearchHit::Archive { archive, entry } => {
                let Some(ArchiveIndex::Ready(data)) = &self.archive_index else {
                    return div().into_any_element();
                };
                let Some(listing) = data.archives.get(*archive) else {
                    return div().into_any_element();
                };
                let Some(item) = listing.entries.get(*entry) else {
                    return div().into_any_element();
                };
                let archive_name = listing.path.display().to_string();
                let mut location = archive_name.clone();
                for level in &item.levels {
                    location.push_str(" › ");
                    location.push_str(&level.display().to_string());
                }
                let inner_folder = item
                    .inner
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_default();
                if !inner_folder.is_empty() {
                    location.push_str(" › ");
                    location.push_str(&inner_folder);
                }
                (
                    item.name.clone(),
                    location,
                    if item.is_dir {
                        IconName::Folder
                    } else {
                        IconName::FileArchive
                    },
                    bytes(item.size.map(u64::from)),
                    format!("{archive_name} › {}", item.display),
                )
            }
            SearchHit::Content {
                path,
                line,
                column,
                preview,
            } => (
                name(path),
                preview.clone(),
                IconName::FileText,
                format!("{}:{}", line + 1, column + 1),
                format!("{}:{} · {}", path.display(), line + 1, preview),
            ),
        };
        let selected = search.selected == Some(index);
        let fill = if focused {
            ink.selected
        } else {
            ink.selected_dim
        };
        div()
            .id(("search-result", index))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .aria_label(aria)
            .w_full()
            .h(px(row_height(self.prefs.compact)))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(size::PANE_X))
            .cursor_pointer()
            .text_color(ink.quiet)
            .when(selected, |row| row.bg(fill))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .max_w(relative(0.5))
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(
                        glyph,
                        size::ICON,
                        if selected && focused {
                            ink.focus
                        } else {
                            ink.quiet
                        },
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ink.text)
                            .when(selected, |name| name.font_weight(FontWeight::SEMIBOLD))
                            .child(item_name),
                    ),
            )
            .child(meta(folder).flex_1().min_w_0().truncate())
            .child(meta(size).w(px(SIZE_COLUMN)).flex_none().text_right())
            .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
                if let Some(search) = &mut shell.search {
                    search.selected = Some(index);
                    if event.click_count() == 2 {
                        shell.open_search_hit(window, cx);
                        return;
                    }
                    window.focus(&search.results_focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn search_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(search) = &self.search else {
            return div();
        };
        let query_empty = search.input.read(cx).value().trim().is_empty();
        let scope = search.scope;
        let count = search.hits.len();
        let files_loading = scope.includes_files()
            && !matches!(
                self.search_index,
                Some(SearchIndex::Ready(_) | SearchIndex::Failed(_))
            );
        let contents_loading = scope.includes_contents()
            && (search.content_searching
                || !matches!(
                    self.search_index,
                    Some(SearchIndex::Ready(_) | SearchIndex::Failed(_))
                ));
        let archives_loading = scope.includes_archives()
            && !matches!(
                self.archive_index,
                Some(ArchiveIndex::Ready(_) | ArchiveIndex::Failed(_))
            );
        let loading = files_loading || archives_loading || contents_loading;
        let summary_text = if query_empty {
            String::new()
        } else if count == 0 && loading {
            t("search.searching")
        } else if count == 0 {
            t("search.no_match")
        } else {
            tf(
                if count == 1 {
                    "search.count_one"
                } else {
                    "search.count_many"
                },
                &[("count", &count.to_string())],
            )
        };
        let mut chips: Vec<AnyElement> = Vec::new();
        if scope.includes_files() || scope.includes_contents() {
            match &self.search_index {
                None | Some(SearchIndex::Loading(_)) => chips.push(
                    div()
                        .text_color(ink.quiet)
                        .child(t("search.indexing"))
                        .into_any_element(),
                ),
                Some(SearchIndex::Failed(message)) => {
                    chips.push(
                        div()
                            .id("search-error")
                            .role(Role::Alert)
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                            .child(div().min_w_0().child(message.clone()))
                            .into_any_element(),
                    );
                    chips.push(
                        command(
                            "search-retry",
                            IconName::RefreshCw,
                            t("assets.retry"),
                            cx,
                            |shell, _, cx| shell.retry_search_index(cx),
                        )
                        .into_any_element(),
                    );
                }
                Some(SearchIndex::Ready(walk)) => {
                    let skipped = walk.unreadable.len();
                    if skipped > 0 {
                        chips.push(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(ink.warning)
                                .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                                .child(tf(
                                    if skipped == 1 {
                                        "search.unreadable_one"
                                    } else {
                                        "search.unreadable_many"
                                    },
                                    &[("count", &skipped.to_string())],
                                ))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        if scope.includes_archives() {
            match &self.archive_index {
                None | Some(ArchiveIndex::Loading(_)) => chips.push(
                    div()
                        .text_color(ink.quiet)
                        .child(t("search.archives_indexing"))
                        .into_any_element(),
                ),
                Some(ArchiveIndex::Failed(message)) => {
                    chips.push(
                        div()
                            .id("search-archives-error")
                            .role(Role::Alert)
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                            .child(div().min_w_0().child(message.clone()))
                            .into_any_element(),
                    );
                    chips.push(
                        command(
                            "search-archives-retry",
                            IconName::RefreshCw,
                            t("assets.retry"),
                            cx,
                            |shell, _, cx| shell.retry_archive_index(cx),
                        )
                        .into_any_element(),
                    );
                }
                Some(ArchiveIndex::Ready(data)) => {
                    if data.skipped > 0 {
                        chips.push(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(ink.warning)
                                .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                                .child(tf(
                                    if data.skipped == 1 {
                                        "search.archives_skipped_one"
                                    } else {
                                        "search.archives_skipped_many"
                                    },
                                    &[("count", &data.skipped.to_string())],
                                ))
                                .into_any_element(),
                        );
                    }
                    if data.truncated {
                        chips.push(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(ink.warning)
                                .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                                .child(t("search.archives_truncated"))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        if scope.includes_contents() {
            if search.content_searching {
                chips.push(
                    div()
                        .text_color(ink.quiet)
                        .child(t("search.contents_searching"))
                        .into_any_element(),
                );
            }
            if search.content_truncated {
                chips.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(ink.warning)
                        .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                        .child(tf(
                            "search.contents_truncated",
                            &[("count", &count.to_string())],
                        ))
                        .into_any_element(),
                );
            }
        }
        let summary = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(
                div()
                    .id("search-summary")
                    .role(Role::Status)
                    .child(summary_text),
            )
            .children(chips);
        let results = (!search.hits.is_empty()).then(|| {
            uniform_list(
                "search-results",
                search.hits.len(),
                cx.processor(move |shell, range: std::ops::Range<usize>, window, cx| {
                    let focused = shell
                        .search
                        .as_ref()
                        .is_some_and(|search| search.results_focus.is_focused(window));
                    range
                        .map(|index| shell.search_row(index, focused, ink, cx))
                        .collect()
                }),
            )
            .track_scroll(&search.scroll)
            .w_full()
            .flex_1()
            .min_h_0()
        });
        let scope_menu = vec![
            (
                t("search.scope_files"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_search_scope(SearchScope::Files, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("search.scope_archives"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_search_scope(SearchScope::Archives, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("search.scope_contents"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_search_scope(SearchScope::Contents, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("search.scope_everything"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_search_scope(SearchScope::Everything, cx)
                    },
                ) as MenuAction,
            ),
        ];
        panel(ink)
            .bg(ink.canvas)
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| shell.close_search(window, cx)),
                    )
                    .child(icon(IconName::FolderSearch, size::ICON, ink.quiet))
                    .child(
                        Input::new(&search.input)
                            .id("search-input")
                            .aria_label(t("search.label"))
                            .small()
                            .appearance(false)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(div().w(px(8.)))
                    .child(dropdown(
                        "search-scope",
                        t(scope.label_key()),
                        scope_menu,
                        cx,
                    ))
                    .child(utility(
                        "close-search",
                        IconName::Close,
                        t("search.close"),
                        cx,
                        |shell, window, cx| shell.close_search(window, cx),
                    )),
            )
            .child(summary)
            .child(
                div()
                    .id("search-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("search.results"))
                    .track_focus(&search.results_focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" | "down" => shell.step_search(event.keystroke.key == "down", cx),
                            "enter" => shell.open_search_hit(window, cx),
                            "escape" => shell.close_search(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .children(results),
            )
    }

    fn hashgen_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(generator) = &self.hashgen else {
            return div();
        };
        let algorithm = t(generator.algorithm.label_key()).to_string();
        let format = t(generator.format.label_key()).to_string();
        let result = generator.result.clone();
        let has_result = result.is_some();
        let algorithm_menu = vec![
            (
                t("hashgen.default"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_hashgen_algorithm(HashAlgorithm::Default, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("hashgen.case_sensitive"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_hashgen_algorithm(HashAlgorithm::CaseSensitive, cx)
                    },
                ) as MenuAction,
            ),
        ];
        let format_menu = vec![
            (
                t("hashgen.hex"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_hashgen_format(HashFormat::Hex, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("hashgen.unsigned"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_hashgen_format(HashFormat::Unsigned, cx)
                    },
                ) as MenuAction,
            ),
            (
                t("hashgen.signed"),
                Rc::new(
                    |shell: &mut Shell, _: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_hashgen_format(HashFormat::Signed, cx)
                    },
                ) as MenuAction,
            ),
        ];
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(size::PANE_X))
            .w_full()
            .max_w(px(760.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(meta(t("hashgen.algorithm")).flex_none())
                    .child(dropdown("hashgen-algorithm", algorithm, algorithm_menu, cx))
                    .child(div().w(px(12.)))
                    .child(meta(t("hashgen.format")).flex_none())
                    .child(dropdown("hashgen-format", format, format_menu, cx)),
            )
            .child(
                Input::new(&generator.input)
                    .id("hashgen-input")
                    .aria_label(t("hashgen.input"))
                    .small()
                    .w_full(),
            )
            .child(
                div()
                    .id("hashgen-result")
                    .test_support()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(ink.line)
                    .bg(ink.raised)
                    .px(px(12.))
                    .py(px(12.))
                    .child(meta(t("hashgen.result")).flex_none())
                    .child(match &result {
                        Some(result) => meta(result.clone())
                            .text_size(px(18.))
                            .text_color(ink.text)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("hashgen.empty")),
                    })
                    .when(has_result, |row| {
                        row.child(command(
                            "hashgen-copy",
                            IconName::Copy,
                            t("hashgen.copy"),
                            cx,
                            |shell, _, cx| shell.copy_hashgen(cx),
                        ))
                    }),
            );
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "hashgen-view".into())
            .on_action(cx.listener(|shell, _: &Escape, window, cx| shell.close_hashgen(window, cx)))
            .child(
                bar(ink)
                    .child(icon(IconName::Hash, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("hashgen.title")),
                    )
                    .child(div().flex_1())
                    .child(utility(
                        "hashgen-close",
                        IconName::Close,
                        t("hashgen.close"),
                        cx,
                        |shell, window, cx| shell.close_hashgen(window, cx),
                    )),
            )
            .child(body)
    }

    fn conflicts_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(view) = &self.conflicts else {
            return div();
        };
        let failed = matches!(view.state, ConflictState::Failed(_));
        let message = match &view.state {
            ConflictState::Loading(_) => t("conflicts.reading"),
            ConflictState::Computing(_) => t("conflicts.grouping"),
            ConflictState::Failed(reason) => tf("conflicts.failed", &[("reason", reason)]),
            ConflictState::Ready(report) => {
                if report.rows.is_empty() {
                    t("conflicts.none")
                } else {
                    tf(
                        "conflicts.summary",
                        &[
                            ("groups", &report.groups.len().to_string()),
                            ("files", &report.files.to_string()),
                            ("entries", &report.archive_entries.to_string()),
                        ],
                    )
                }
            }
        };
        let mut summary = div()
            .id("conflicts-summary")
            .debug_selector(|| "conflicts-summary".into())
            .role(if failed { Role::Alert } else { Role::Status })
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(if failed { ink.error } else { ink.quiet })
            .child(message);
        if let ConflictState::Ready(report) = &view.state {
            if report.truncated {
                summary = summary.child(
                    div()
                        .text_color(ink.warning)
                        .child(t("conflicts.truncated")),
                );
            }
            if report.skipped_archives > 0 {
                summary = summary.child(div().text_color(ink.warning).child(tf(
                    "conflicts.skipped",
                    &[("count", &report.skipped_archives.to_string())],
                )));
            }
        }
        if failed {
            summary = summary.child(command(
                "conflicts-retry",
                IconName::RefreshCw,
                t("assets.retry"),
                cx,
                |shell, _, cx| shell.retry_conflicts(cx),
            ));
        }
        let rows = match &view.state {
            ConflictState::Ready(report) if !report.rows.is_empty() => Some(
                uniform_list(
                    "conflict-rows",
                    report.rows.len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| shell.conflict_row(index, ink, cx))
                            .collect()
                    }),
                )
                .track_scroll(&view.scroll)
                .w_full()
                .flex_1()
                .min_h_0(),
            ),
            _ => None,
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "conflicts-view".into())
            .child(
                bar(ink)
                    .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                        shell.close_conflicts(window, cx)
                    }))
                    .child(icon(IconName::TriangleAlert, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("conflicts.open")),
                    )
                    .child(div().flex_1())
                    .child(utility(
                        "conflicts-close",
                        IconName::Close,
                        t("conflicts.close"),
                        cx,
                        |shell, window, cx| shell.close_conflicts(window, cx),
                    )),
            )
            .child(summary)
            .child(
                div()
                    .id("conflicts-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("conflicts.open"))
                    .track_focus(&view.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            shell.close_conflicts(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .children(rows),
            )
    }

    fn conflict_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(view) = &self.conflicts else {
            return div().into_any_element();
        };
        let ConflictState::Ready(report) = &view.state else {
            return div().into_any_element();
        };
        let Some(row) = report.rows.get(index) else {
            return div().into_any_element();
        };
        match row {
            ConflictRow::Group(group) => {
                let Some(group) = report.groups.get(*group) else {
                    return div().into_any_element();
                };
                let count = group.locations.len();
                div()
                    .id(("conflict-group", index))
                    .w_full()
                    .h(px(row_height(self.prefs.compact)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(size::PANE_X))
                    .border_t_1()
                    .border_color(ink.line)
                    .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(group.name.clone()),
                    )
                    .child(
                        meta(tf(
                            if count == 1 {
                                "conflicts.count_one"
                            } else {
                                "conflicts.count_many"
                            },
                            &[("count", &count.to_string())],
                        ))
                        .flex_none()
                        .text_color(ink.warning),
                    )
                    .into_any_element()
            }
            ConflictRow::Location { group, location } => {
                let Some(entry) = report
                    .groups
                    .get(*group)
                    .and_then(|group| group.locations.get(*location))
                else {
                    return div().into_any_element();
                };
                let context = match &entry.archive {
                    Some(archive) => format!(
                        "{} · {}",
                        archive.display(),
                        entry.display.trim_start_matches('/')
                    ),
                    None => entry
                        .path
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .map(|parent| parent.display().to_string())
                        .unwrap_or_else(|| t("rpf.root")),
                };
                let glyph = if entry.archive.is_some() {
                    IconName::FileArchive
                } else {
                    IconName::File
                };
                let group = *group;
                let location = *location;
                div()
                    .id(("conflict-location", index))
                    .test_support()
                    .w_full()
                    .h(px(row_height(self.prefs.compact)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(size::PANE_X + 16.))
                    .pr(px(size::PANE_X))
                    .cursor_pointer()
                    .hover(move |row| row.bg(ink.hover))
                    .child(icon(glyph, size::ICON_SMALL, ink.quiet))
                    .child(meta(context).min_w_0().flex_1().truncate())
                    .child(
                        meta(bytes(entry.size))
                            .w(px(SIZE_COLUMN))
                            .flex_none()
                            .text_right(),
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.open_conflict_location(group, location, window, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    fn report_row(&self, index: usize, ink: Ink) -> AnyElement {
        let Some(report) = &self.report else {
            return div().into_any_element();
        };
        let row = &report.rows[index];
        let folder = row
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| parent.display().to_string())
            .unwrap_or_else(|| relative_path(&report.root));
        let hashing = row.digest.is_none() && report.running.is_some() && index == report.done;
        let detail = match &row.digest {
            Some(Ok(digest)) => meta(digest.clone())
                .text_color(ink.text)
                .w_full()
                .min_w_0()
                .truncate(),
            Some(Err(error)) => div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .text_color(ink.warning)
                .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                .child(div().min_w_0().truncate().child(error.clone())),
            None if hashing => div()
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("report.hashing")),
            None => div()
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("report.waiting")),
        };
        div()
            .id(("report-row", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact) + 18.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .px(px(size::PANE_X))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(IconName::File, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.45))
                            .min_w_0()
                            .truncate()
                            .text_color(ink.text)
                            .child(name(&row.path)),
                    )
                    .child(meta(folder).flex_1().min_w_0().truncate())
                    .child(
                        meta(bytes(row.bytes))
                            .w(px(SIZE_COLUMN))
                            .flex_none()
                            .text_right(),
                    ),
            )
            .child(div().pl(px(size::ICON + 8.)).min_w_0().child(detail))
            .into_any_element()
    }

    fn rpf_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(surface) = &self.rpf else {
            return div().into_any_element();
        };
        let Some(archive) = surface.archive.as_ref() else {
            return div().into_any_element();
        };
        let Some(&entry_index) = surface.visible.get(index) else {
            return div().into_any_element();
        };
        let entry = &archive.entries[entry_index];
        let selected = surface.selection.contains(&entry_index);
        let glyph = match entry.kind {
            rpf::RpfEntryKind::Directory { .. } => IconName::Folder,
            rpf::RpfEntryKind::Binary { .. } => IconName::File,
            rpf::RpfEntryKind::Resource { .. } => IconName::FileArchive,
        };
        let size = entry
            .size()
            .map(|size| bytes(Some(u64::from(size))))
            .unwrap_or_else(|| "—".into());
        let name = if entry.name.is_empty() {
            t("rpf.root")
        } else {
            entry.name.clone()
        };
        let is_dir = entry.is_dir();
        div()
            .id(("rpf-row", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact)))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(size::PANE_X))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(
                Icon::new(glyph)
                    .with_size(px(size::ICON))
                    .text_color(ink.quiet),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(ink.text)
                    .child(name),
            )
            .child(meta(size).w(px(SIZE_COLUMN)).flex_none().text_right())
            .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if modifiers.control {
                    shell.archive_toggle(index, cx);
                } else if modifiers.shift {
                    shell.archive_extend(index, cx);
                } else if is_dir {
                    shell.archive_enter(index, cx);
                } else {
                    shell.archive_select(index, cx);
                }
                if let Some(surface) = &shell.rpf {
                    window.focus(&surface.focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn rpf_preview_texture_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(surface) = &self.rpf else {
            return div().into_any_element();
        };
        let Some(preview) = &surface.preview else {
            return div().into_any_element();
        };
        let Some(texture) = preview.textures.get(index) else {
            return div().into_any_element();
        };
        let selected = preview.selected_texture == index;
        let name = if texture.name.is_empty() {
            t("wtd.unnamed")
        } else {
            texture.name.clone()
        };
        div()
            .id(("rpf-preview-texture-row", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact)))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(size::PANE_X))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(ink.text)
                    .child(name),
            )
            .child(
                meta(format!("{} × {}", texture.width, texture.height))
                    .flex_none()
                    .text_color(ink.quiet),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_archive_texture(index, cx);
                if let Some(surface) = &shell.rpf {
                    window.focus(&surface.focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn rpf_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(surface) = &self.rpf else {
            return div();
        };
        let archive = surface.archive.as_ref();
        let inner = archive
            .map(|archive| rpf::inner_path(archive, surface.current))
            .unwrap_or_else(|| "/".into());
        let inner = if surface.nested_labels.is_empty() {
            inner
        } else {
            format!(
                "{} / {}",
                surface.nested_labels.join(" / "),
                inner.trim_start_matches('/')
            )
        };
        let count = surface.visible.len();
        let total = archive
            .map(|archive| rpf::sorted_children(archive, surface.current).len())
            .unwrap_or(0);
        let filtering = !surface.query.trim().is_empty();
        let encryption = archive
            .map(|archive| rpf::encryption_name(archive.header.encryption))
            .unwrap_or_else(|| "—".into());
        let summary = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(meta(inner.clone()).flex_1().min_w_0().truncate())
            .child(
                div()
                    .id("rpf-count")
                    .debug_selector(|| "rpf-count".into())
                    .child(if filtering {
                        tf(
                            "rpf.count_filtered",
                            &[("count", &count.to_string()), ("total", &total.to_string())],
                        )
                    } else {
                        tf(
                            if count == 1 {
                                "rpf.count_one"
                            } else {
                                "rpf.count_many"
                            },
                            &[("count", &count.to_string())],
                        )
                    }),
            )
            .child(div().child(tf("rpf.encryption", &[("encryption", encryption.as_str())])))
            .when(surface.selection.len() > 1, |row| {
                row.child(tf(
                    "rpf.selected",
                    &[("count", &surface.selection.len().to_string())],
                ))
            });
        let rows = (!surface.visible.is_empty()).then(|| {
            uniform_list(
                "rpf-rows",
                surface.visible.len(),
                cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                    range.map(|index| shell.rpf_row(index, ink, cx)).collect()
                }),
            )
            .track_scroll(&surface.scroll)
            .w_full()
            .flex_1()
            .min_h_0()
        });
        let writing = self.archive_is_writing(&surface.path);
        let selected = surface
            .selected
            .and_then(|index| surface.visible.get(index).copied())
            .and_then(|entry_index| {
                archive.map(|archive| (entry_index, &archive.entries[entry_index]))
            });
        let details = selected.map(|(entry_index, entry)| {
            let name = if entry.name.is_empty() {
                t("rpf.root")
            } else {
                entry.name.clone()
            };
            let kind = match entry.kind {
                rpf::RpfEntryKind::Directory { .. } => t("rpf.folder"),
                rpf::RpfEntryKind::Binary { .. } => t("rpf.file"),
                rpf::RpfEntryKind::Resource { .. } => t("rpf.resource"),
            };
            let size = entry
                .unpacked_size()
                .map(|size| bytes(Some(u64::from(size))))
                .unwrap_or_else(|| "—".into());
            let mut panel = div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(2.))
                .px(px(size::PANE_X))
                .py(px(8.))
                .border_t_1()
                .border_color(ink.line)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink.text)
                        .child(name),
                )
                .child(
                    meta(tf("rpf.entry", &[("kind", &kind), ("size", &size)]))
                        .text_color(ink.quiet),
                );
            if let rpf::RpfEntryKind::Binary {
                encrypted: true, ..
            } = entry.kind
            {
                panel = panel.child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.warning)
                        .child(t("rpf.encrypted_entry")),
                );
            }
            if archive.is_some_and(|archive| archive.header.version == rpf::RPF7_MAGIC)
                && let rpf::RpfEntryKind::Resource {
                    system_flags,
                    graphics_flags,
                    ..
                } = entry.kind
            {
                panel = panel.child(
                    meta(format!("0x{system_flags:08X} · 0x{graphics_flags:08X}"))
                        .text_color(ink.quiet),
                );
            }
            if let Some(model) = surface
                .model
                .as_ref()
                .filter(|model| model.entry == entry_index)
            {
                let content = if model.loading {
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(t("rpf.model_loading"))
                        .into_any_element()
                } else if let Some(error) = &model.error {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .text_size(px(size::META))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .child(tf("rpf.model_failed", &[("reason", &reason_text(error))])),
                        )
                        .into_any_element()
                } else if let Some(rpf::ArchiveModelInfo::Drawable(drawable)) = &model.model {
                    meta(tf(
                        "rpf.model_drawable",
                        &[
                            ("models", &drawable.models.to_string()),
                            ("shaders", &drawable.shaders.len().to_string()),
                            ("textures", &drawable.textures.len().to_string()),
                            ("vertices", &drawable.vertices.to_string()),
                        ],
                    ))
                    .text_color(ink.quiet)
                    .into_any_element()
                } else if let Some(rpf::ArchiveModelInfo::Dictionary(dictionary)) = &model.model {
                    let models = dictionary
                        .entries
                        .iter()
                        .map(|entry| entry.drawable.models)
                        .sum::<usize>();
                    let geometries = dictionary
                        .entries
                        .iter()
                        .map(|entry| entry.drawable.geometries)
                        .sum::<usize>();
                    meta(tf(
                        "rpf.model_dictionary",
                        &[
                            ("drawables", &dictionary.entries.len().to_string()),
                            ("models", &models.to_string()),
                            ("geometries", &geometries.to_string()),
                        ],
                    ))
                    .text_color(ink.quiet)
                    .into_any_element()
                } else {
                    div().into_any_element()
                };
                panel = panel.child(
                    div()
                        .id("rpf-model")
                        .debug_selector(|| "rpf-model".into())
                        .w_full()
                        .child(content),
                );
            }
            if !entry.is_dir() {
                let encrypted = matches!(
                    entry.kind,
                    rpf::RpfEntryKind::Binary {
                        encrypted: true,
                        ..
                    }
                );
                if entry.name.to_ascii_lowercase().ends_with(".rpf") && !encrypted {
                    panel = panel.child(
                        action(
                            "rpf-open-nested",
                            t("rpf.open_nested"),
                            cx,
                            |shell, _, cx| shell.open_selected_nested_archive(cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.)),
                    );
                }
                panel = panel.child(
                    action("rpf-extract", t("rpf.extract"), cx, |shell, _, cx| {
                        shell.extract_archive_entry(cx)
                    })
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(8.))
                    .disabled(encrypted),
                );
                let previewable = rpf::texture_preview_extension(&entry.name).is_some()
                    || surface
                        .texture_candidates
                        .get(&entry_index)
                        .copied()
                        .unwrap_or(false);
                if previewable {
                    panel = panel.child(
                        action(
                            "rpf-preview-texture",
                            t("rpf.preview_texture"),
                            cx,
                            move |shell, _, cx| shell.preview_archive_texture(entry_index, cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.)),
                    );
                }
                if entry.name.to_ascii_lowercase().ends_with(".wdr") {
                    panel = panel.child(
                        action(
                            "rpf-preview-model",
                            t("rpf.preview_model"),
                            cx,
                            move |shell, window, cx| {
                                shell.preview_archive_model(entry_index, window, cx)
                            },
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.)),
                    );
                }
                let replaceable = archive.is_some_and(|archive| rpf::is_writable(&archive.header))
                    && matches!(
                        entry.kind,
                        rpf::RpfEntryKind::Binary {
                            encrypted: false,
                            ..
                        } | rpf::RpfEntryKind::Resource { .. }
                    );
                if replaceable {
                    panel = panel.child(
                        action("rpf-replace", t("rpf.replace"), cx, |shell, _, cx| {
                            shell.replace_archive_entry(cx)
                        })
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.))
                        .disabled(writing),
                    );
                }
            }
            if archive.is_some_and(|archive| rpf::is_writable(&archive.header)) {
                panel = panel.child(
                    action(
                        "rpf-delete-entry",
                        t("rpf.delete_entry"),
                        cx,
                        |shell, _, cx| shell.open_archive_delete_prompt(cx),
                    )
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(8.))
                    .disabled(writing),
                );
            }
            if let Some(preview) = surface
                .preview
                .as_ref()
                .filter(|preview| preview.entry == entry_index)
            {
                if preview.textures.len() > 1 {
                    let count = preview.textures.len();
                    panel = panel.child(
                        div()
                            .id("rpf-preview-textures")
                            .debug_selector(|| "rpf-preview-textures".into())
                            .w_full()
                            .mt(px(4.))
                            .border_1()
                            .border_color(ink.line)
                            .child(
                                uniform_list(
                                    "rpf-preview-texture-rows",
                                    count,
                                    cx.processor(
                                        move |shell, range: std::ops::Range<usize>, _, cx| {
                                            range
                                                .map(|index| {
                                                    shell.rpf_preview_texture_row(index, ink, cx)
                                                })
                                                .collect()
                                        },
                                    ),
                                )
                                .track_scroll(&preview.texture_scroll)
                                .w_full()
                                .h(px(96.)),
                            ),
                    );
                }
                let content = if preview.loading {
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(t("rpf.preview_loading"))
                        .into_any_element()
                } else if let Some(error) = &preview.error {
                    div()
                        .id("rpf-preview-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .text_size(px(size::META))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error))
                        .child(div().min_w_0().child(error.clone()))
                        .into_any_element()
                } else if let Some(image) = &preview.image {
                    div()
                        .w_full()
                        .h(px(160.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(image.clone())
                                .object_fit(ObjectFit::Contain)
                                .w_full()
                                .h_full(),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };
                panel = panel.child(
                    div()
                        .id("rpf-preview")
                        .debug_selector(|| "rpf-preview".into())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .mt(px(4.))
                        .child(content),
                );
                if preview.image.is_some() && !preview.loading {
                    panel = panel.child(
                        action(
                            "rpf-preview-larger",
                            t("rpf.preview_larger"),
                            cx,
                            |shell, window, cx| shell.open_archive_texture_large(window, cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.)),
                    );
                }
            }
            panel
        });
        let drop_ready =
            !writing && archive.is_some_and(|archive| rpf::is_writable(&archive.header));
        let body = if archive.is_none() {
            if let Some(error) = &surface.error {
                notice(ink)
                    .child(
                        div()
                            .id("rpf-error")
                            .role(Role::Alert)
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .text_color(ink.error)
                            .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                            .child(div().min_w_0().child(error.clone())),
                    )
                    .into_any_element()
            } else {
                notice(ink)
                    .text_color(ink.quiet)
                    .child(t("rpf.reading"))
                    .into_any_element()
            }
        } else {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(size::PANE_X))
                        .h(px(size::TOOLBAR))
                        .border_b_1()
                        .border_color(ink.line)
                        .child(
                            action("rpf-up", t("rpf.up"), cx, |shell, _, cx| {
                                shell.archive_up(cx)
                            })
                            .icon(Icon::new(IconName::ArrowUp).with_size(px(size::ICON_SMALL)))
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        )
                        .child(
                            action("rpf-filter", t("rpf.filter"), cx, |shell, window, cx| {
                                shell.focus_archive_filter(window, cx)
                            })
                            .icon(Icon::new(IconName::Search).with_size(px(size::ICON_SMALL)))
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        )
                        .child(
                            action(
                                "rpf-extract-all",
                                t("rpf.extract_all"),
                                cx,
                                |shell, _, cx| shell.extract_archive_folder(cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        )
                        .child(
                            action(
                                "rpf-extract-selected",
                                tf(
                                    "rpf.extract_selected",
                                    &[("count", &surface.selection.len().to_string())],
                                ),
                                cx,
                                |shell, _, cx| shell.extract_archive_selected(cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.))
                            .disabled(surface.selection.is_empty()),
                        )
                        .when(
                            archive.is_some_and(|archive| rpf::is_writable(&archive.header)),
                            |bar| {
                                bar.child(
                                    action(
                                        "rpf-add-file",
                                        t("rpf.add_files"),
                                        cx,
                                        |shell, _, cx| shell.add_archive_file(cx),
                                    )
                                    .icon(Icon::new(IconName::Plus).with_size(px(size::ICON_SMALL)))
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(8.))
                                    .disabled(writing),
                                )
                                .child(
                                    action(
                                        "rpf-add-folder",
                                        t("rpf.add_folder"),
                                        cx,
                                        |shell, _, cx| shell.add_archive_folder(cx),
                                    )
                                    .icon(
                                        Icon::new(IconName::FolderPlus)
                                            .with_size(px(size::ICON_SMALL)),
                                    )
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(8.))
                                    .disabled(
                                        writing
                                            || archive.is_some_and(|archive| {
                                                archive.header.version == rpf::IMG3_MAGIC
                                            }),
                                    ),
                                )
                            },
                        )
                        .when(
                            surface.source_bytes.is_none()
                                && self.project.as_ref().is_some_and(|project| {
                                    archive_has_backup(&project.root.join(&surface.path))
                                }),
                            |bar| {
                                bar.child(
                                    action(
                                        "rpf-restore-backup",
                                        t("rpf.restore_backup"),
                                        cx,
                                        |shell, window, cx| {
                                            shell.restore_archive_backup(window, cx)
                                        },
                                    )
                                    .icon(
                                        Icon::new(IconName::RotateCcw)
                                            .with_size(px(size::ICON_SMALL)),
                                    )
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(8.))
                                    .disabled(writing),
                                )
                            },
                        )
                        .child(if writing {
                            meta(t("rpf.writing")).min_w_0().truncate()
                        } else if self.archive_drop_active && drop_ready {
                            meta(t("rpf.drop_hint"))
                                .text_color(ink.focus)
                                .min_w_0()
                                .truncate()
                        } else {
                            meta(inner.clone()).min_w_0().truncate()
                        }),
                )
                .when(surface.visible.is_empty(), |body| {
                    if surface.query.is_empty() {
                        body.child(notice(ink).text_color(ink.quiet).child(t("rpf.empty")))
                    } else {
                        body.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(notice(ink).text_color(ink.quiet).child(t("rpf.no_matches")))
                                .child(action(
                                    "clear-rpf-filter",
                                    t("assets.clear_filter"),
                                    cx,
                                    |shell, _, cx| shell.clear_archive_filter(cx),
                                )),
                        )
                    }
                })
                .when(!surface.visible.is_empty(), |body| {
                    body.children(rows).children(details)
                })
                .into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "rpf-view".into())
            .on_drop(cx.listener(|shell, paths: &ExternalPaths, window, cx| {
                shell.drop_archive_paths(paths.paths(), window, cx);
            }))
            .on_drag_move(
                cx.listener(move |shell, _: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if drop_ready {
                        shell.archive_drag_hover(true, cx);
                    }
                }),
            )
            .on_file_drop_exit(cx.listener(|shell, _: &FileDropEvent, _, cx| {
                shell.archive_drag_hover(false, cx);
            }))
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| {
                            shell.close_archive(window, cx)
                        }),
                    )
                    .child(icon(IconName::FolderArchive, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("rpf.title")),
                    )
                    .child(
                        meta(relative_path(&surface.path))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(utility(
                        "rpf-close",
                        IconName::Close,
                        t("rpf.close"),
                        cx,
                        |shell, window, cx| shell.close_archive(window, cx),
                    )),
            )
            .child(summary)
            .when_some(self.archive_filter.as_ref(), |panel, filter| {
                panel.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .h(px(size::TOOLBAR))
                        .pl(px(size::PANE_X))
                        .pr(px(4.))
                        .border_b_1()
                        .border_color(ink.line)
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.close_archive_filter(window, cx)
                        }))
                        .child(
                            Input::new(&filter.input)
                                .id("archive-filter-input")
                                .aria_label(t("rpf.filter_label"))
                                .small()
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(utility(
                            "close-archive-filter",
                            IconName::Close,
                            t("rpf.filter_close"),
                            cx,
                            |shell, window, cx| shell.close_archive_filter(window, cx),
                        )),
                )
            })
            .child(
                div()
                    .id("rpf-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("rpf.title"))
                    .track_focus(&surface.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(if self.archive_drop_active && drop_ready {
                        ink.focus
                    } else {
                        ink.canvas
                    })
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" | "down" => {
                                let down = event.keystroke.key == "down";
                                let index = if event.keystroke.modifiers.shift {
                                    shell.archive_shift_step(down, cx)
                                } else {
                                    shell.archive_step(down, cx)
                                };
                                if let Some(index) = index
                                    && let Some(surface) = &shell.rpf
                                {
                                    surface
                                        .scroll
                                        .scroll_to_item(index, ScrollStrategy::Nearest);
                                }
                            }
                            "a" if event.keystroke.modifiers.control => {
                                shell.archive_select_all(cx);
                            }
                            "enter" => {
                                if let Some(index) =
                                    shell.rpf.as_ref().and_then(|surface| surface.selected)
                                {
                                    shell.archive_enter(index, cx);
                                }
                            }
                            "backspace" => shell.archive_up(cx),
                            "escape" => {
                                if shell.archive_filter.is_some() {
                                    shell.close_archive_filter(window, cx);
                                } else {
                                    shell.close_archive(window, cx);
                                }
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(body),
            )
    }

    fn wtd_texture_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(surface) = &self.wtd else {
            return div().into_any_element();
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return div().into_any_element();
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return div().into_any_element();
        };
        let selected = surface.selected == Some(index);
        let name = if texture.name.is_empty() {
            t("wtd.unnamed")
        } else {
            texture.name.clone()
        };
        let details = format!(
            "{} × {} · {}",
            texture.width,
            texture.height,
            texture.format.name()
        );
        div()
            .id(("wtd-texture", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact) + 18.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .px(px(size::PANE_X))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(div().min_w_0().truncate().text_color(ink.text).child(name))
            .child(
                div()
                    .text_size(px(size::META))
                    .line_height(px(size::META_LINE))
                    .text_color(ink.quiet)
                    .truncate()
                    .child(details),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_wtd_texture(index, cx);
                if let Some(surface) = &shell.wtd {
                    window.focus(&surface.focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn wtd_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(surface) = &self.wtd else {
            return div();
        };
        let dictionary = surface.dictionary.as_ref();
        let count = dictionary
            .map(|dictionary| dictionary.textures.len())
            .unwrap_or(0);
        let summary = dictionary.map(|_| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(12.))
                .min_h(px(28.))
                .px(px(size::PANE_X))
                .border_b_1()
                .border_color(ink.line)
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(
                    div()
                        .id("wtd-count")
                        .debug_selector(|| "wtd-count".into())
                        .child(tf(
                            if count == 1 {
                                "wtd.count_one"
                            } else {
                                "wtd.count_many"
                            },
                            &[("count", &count.to_string())],
                        )),
                )
        });
        let body = if let Some(dictionary) = dictionary {
            if dictionary.textures.is_empty() {
                notice(ink)
                    .text_color(ink.quiet)
                    .child(t("wtd.empty"))
                    .into_any_element()
            } else {
                let selected = surface
                    .selected
                    .and_then(|index| dictionary.textures.get(index));
                let (max_width, max_height) = selected
                    .map(|texture| (texture.width.max(1) as f32, texture.height.max(1) as f32))
                    .unwrap_or((1., 1.));
                let details = selected.map(|texture| {
                    let name = if texture.name.is_empty() {
                        t("wtd.unnamed")
                    } else {
                        texture.name.clone()
                    };
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(size::PANE_X))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(ink.line)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink.text)
                                .child(name),
                        )
                        .child(
                            meta(tf(
                                if texture.levels == 1 {
                                    "texture.summary_one"
                                } else {
                                    "texture.summary_many"
                                },
                                &[
                                    ("width", &texture.width.to_string()),
                                    ("height", &texture.height.to_string()),
                                    ("format", &texture.format.name()),
                                    ("count", &texture.levels.to_string()),
                                ],
                            ))
                            .text_color(ink.quiet)
                            .truncate(),
                        )
                });
                let preview = if let Some(image) = &surface.image {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(16.))
                        .child(
                            img(image.clone())
                                .object_fit(ObjectFit::Contain)
                                .w_full()
                                .h_full()
                                .max_w(px(max_width))
                                .max_h(px(max_height)),
                        )
                        .into_any_element()
                } else if let Some(error) = &surface.image_error {
                    notice(ink)
                        .child(
                            div()
                                .id("wtd-decode-error")
                                .role(Role::Alert)
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .text_color(ink.error)
                                .child(
                                    icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)),
                                )
                                .child(div().min_w_0().child(error.clone())),
                        )
                        .child(command(
                            "wtd-decode-retry",
                            IconName::RefreshCw,
                            t("assets.retry"),
                            cx,
                            |shell, _, cx| shell.retry_wtd_texture(cx),
                        ))
                        .into_any_element()
                } else {
                    notice(ink)
                        .text_color(ink.quiet)
                        .child(t("texture.reading"))
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .border_r_1()
                            .border_color(ink.line)
                            .flex()
                            .flex_col()
                            .child(
                                uniform_list(
                                    "wtd-textures",
                                    dictionary.textures.len(),
                                    cx.processor(
                                        move |shell, range: std::ops::Range<usize>, _, cx| {
                                            range
                                                .map(|index| shell.wtd_texture_row(index, ink, cx))
                                                .collect()
                                        },
                                    ),
                                )
                                .track_scroll(&surface.scroll)
                                .w_full()
                                .flex_1()
                                .min_h_0(),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .children(details)
                            .child(preview),
                    )
                    .into_any_element()
            }
        } else if let Some(error) = &surface.error {
            notice(ink)
                .child(
                    div()
                        .id("wtd-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(div().min_w_0().child(error.clone())),
                )
                .child(command(
                    "wtd-retry",
                    IconName::RefreshCw,
                    t("assets.retry"),
                    cx,
                    |shell, window, cx| shell.retry_wtd(window, cx),
                ))
                .into_any_element()
        } else {
            notice(ink)
                .text_color(ink.quiet)
                .child(t("wtd.reading"))
                .into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "wtd-view".into())
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| shell.close_wtd(window, cx)),
                    )
                    .child(icon(IconName::FileImage, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("wtd.title")),
                    )
                    .child(
                        meta(relative_path(&surface.path))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        utility(
                            "wtd-add",
                            IconName::Plus,
                            t("texture.add_textures"),
                            cx,
                            |shell, _, cx| shell.add_wtd_textures(cx),
                        )
                        .disabled(surface.dictionary.is_none()),
                    )
                    .child(
                        utility(
                            "wtd-rename",
                            IconName::Replace,
                            t("texture.rename"),
                            cx,
                            |shell, window, cx| shell.rename_wtd_texture(window, cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(
                        utility(
                            "wtd-delete",
                            IconName::Delete,
                            t("texture.delete"),
                            cx,
                            |shell, _, cx| shell.delete_wtd_texture(cx),
                        )
                        .disabled(
                            surface.selected.is_none()
                                || surface
                                    .dictionary
                                    .as_ref()
                                    .is_none_or(|dictionary| dictionary.textures.len() <= 1),
                        ),
                    )
                    .when(
                        self.project.as_ref().is_some_and(|project| {
                            archive_has_backup(&project.root.join(&surface.path))
                        }),
                        |bar| {
                            bar.child(utility(
                                "wtd-restore-backup",
                                IconName::RotateCcw,
                                t("texture.restore_backup"),
                                cx,
                                |shell, window, cx| shell.restore_wtd_backup(window, cx),
                            ))
                        },
                    )
                    .child(
                        utility(
                            "wtd-batch-replace",
                            IconName::Replace,
                            t("texture.batch_replace"),
                            cx,
                            |shell, _, cx| shell.batch_replace_wtd_textures(cx),
                        )
                        .disabled(
                            surface
                                .dictionary
                                .as_ref()
                                .is_none_or(|dictionary| dictionary.textures.is_empty()),
                        ),
                    )
                    .child(
                        utility(
                            "wtd-replace",
                            IconName::Replace,
                            t("texture.replace_with_dds"),
                            cx,
                            |shell, _, cx| shell.replace_wtd_texture(cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(
                        utility(
                            "wtd-export",
                            IconName::Download,
                            t("texture.export"),
                            cx,
                            |shell, _, cx| shell.export_wtd_texture(cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(utility(
                        "wtd-close",
                        IconName::Close,
                        t("wtd.close"),
                        cx,
                        |shell, window, cx| shell.close_wtd(window, cx),
                    )),
            )
            .children(summary)
            .child(
                div()
                    .id("wtd-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("wtd.title"))
                    .track_focus(&surface.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" | "down" => {
                                if let Some(index) =
                                    shell.step_wtd(event.keystroke.key == "down", cx)
                                    && let Some(surface) = &shell.wtd
                                {
                                    surface
                                        .scroll
                                        .scroll_to_item(index, ScrollStrategy::Nearest);
                                }
                            }
                            "escape" => shell.close_wtd(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(body),
            )
    }

    fn ytd_texture_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(surface) = &self.ytd else {
            return div().into_any_element();
        };
        let Some(dictionary) = surface.dictionary.as_ref() else {
            return div().into_any_element();
        };
        let Some(texture) = dictionary.textures.get(index) else {
            return div().into_any_element();
        };
        let selected = surface.selected == Some(index);
        let name = if texture.name.is_empty() {
            t("ytd.unnamed")
        } else {
            texture.name.clone()
        };
        let details = format!(
            "{} × {} · {}",
            texture.width,
            texture.height,
            texture.format.name()
        );
        div()
            .id(("ytd-texture", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact) + 18.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .px(px(size::PANE_X))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(div().min_w_0().truncate().text_color(ink.text).child(name))
            .child(
                div()
                    .text_size(px(size::META))
                    .line_height(px(size::META_LINE))
                    .text_color(ink.quiet)
                    .truncate()
                    .child(details),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_ytd_texture(index, cx);
                if let Some(surface) = &shell.ytd {
                    window.focus(&surface.focus, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn ytd_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(surface) = &self.ytd else {
            return div();
        };
        let dictionary = surface.dictionary.as_ref();
        let count = dictionary
            .map(|dictionary| dictionary.textures.len())
            .unwrap_or(0);
        let summary = dictionary.map(|_| {
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(12.))
                .min_h(px(28.))
                .px(px(size::PANE_X))
                .border_b_1()
                .border_color(ink.line)
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(
                    div()
                        .id("ytd-count")
                        .debug_selector(|| "ytd-count".into())
                        .child(tf(
                            if count == 1 {
                                "ytd.count_one"
                            } else {
                                "ytd.count_many"
                            },
                            &[("count", &count.to_string())],
                        )),
                )
        });
        let body = if let Some(dictionary) = dictionary {
            if dictionary.textures.is_empty() {
                notice(ink)
                    .text_color(ink.quiet)
                    .child(t("ytd.empty"))
                    .into_any_element()
            } else {
                let selected = surface
                    .selected
                    .and_then(|index| dictionary.textures.get(index));
                let (max_width, max_height) = selected
                    .map(|texture| (texture.width.max(1) as f32, texture.height.max(1) as f32))
                    .unwrap_or((1., 1.));
                let details = selected.map(|texture| {
                    let name = if texture.name.is_empty() {
                        t("ytd.unnamed")
                    } else {
                        texture.name.clone()
                    };
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .px(px(size::PANE_X))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(ink.line)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink.text)
                                .child(name),
                        )
                        .child(
                            meta(tf(
                                if texture.levels == 1 {
                                    "texture.summary_one"
                                } else {
                                    "texture.summary_many"
                                },
                                &[
                                    ("width", &texture.width.to_string()),
                                    ("height", &texture.height.to_string()),
                                    ("format", &texture.format.name()),
                                    ("count", &texture.levels.to_string()),
                                ],
                            ))
                            .text_color(ink.quiet)
                            .truncate(),
                        )
                });
                let preview = if let Some(image) = &surface.image {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(16.))
                        .child(
                            img(image.clone())
                                .object_fit(ObjectFit::Contain)
                                .w_full()
                                .h_full()
                                .max_w(px(max_width))
                                .max_h(px(max_height)),
                        )
                        .into_any_element()
                } else if let Some(error) = &surface.image_error {
                    notice(ink)
                        .child(
                            div()
                                .id("ytd-decode-error")
                                .role(Role::Alert)
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .text_color(ink.error)
                                .child(
                                    icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)),
                                )
                                .child(div().min_w_0().child(error.clone())),
                        )
                        .child(command(
                            "ytd-decode-retry",
                            IconName::RefreshCw,
                            t("assets.retry"),
                            cx,
                            |shell, _, cx| shell.retry_ytd_texture(cx),
                        ))
                        .into_any_element()
                } else {
                    notice(ink)
                        .text_color(ink.quiet)
                        .child(t("texture.reading"))
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .border_r_1()
                            .border_color(ink.line)
                            .flex()
                            .flex_col()
                            .child(
                                uniform_list(
                                    "ytd-textures",
                                    dictionary.textures.len(),
                                    cx.processor(
                                        move |shell, range: std::ops::Range<usize>, _, cx| {
                                            range
                                                .map(|index| shell.ytd_texture_row(index, ink, cx))
                                                .collect()
                                        },
                                    ),
                                )
                                .track_scroll(&surface.list_scroll)
                                .w_full()
                                .flex_1()
                                .min_h_0(),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .children(details)
                            .child(preview),
                    )
                    .into_any_element()
            }
        } else if let Some(error) = &surface.error {
            notice(ink)
                .child(
                    div()
                        .id("ytd-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(div().min_w_0().child(error.clone())),
                )
                .child(command(
                    "ytd-retry",
                    IconName::RefreshCw,
                    t("assets.retry"),
                    cx,
                    |shell, window, cx| shell.retry_ytd(window, cx),
                ))
                .into_any_element()
        } else {
            notice(ink)
                .text_color(ink.quiet)
                .child(t("ytd.reading"))
                .into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "ytd-view".into())
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| shell.close_ytd(window, cx)),
                    )
                    .child(icon(IconName::Images, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("ytd.title")),
                    )
                    .child(
                        meta(relative_path(&surface.path))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        utility(
                            "ytd-add",
                            IconName::Plus,
                            t("texture.add_textures"),
                            cx,
                            |shell, _, cx| shell.add_ytd_textures(cx),
                        )
                        .disabled(surface.dictionary.is_none()),
                    )
                    .child(
                        utility(
                            "ytd-batch-replace",
                            IconName::Replace,
                            t("texture.batch_replace"),
                            cx,
                            |shell, _, cx| shell.batch_replace_ytd_textures(cx),
                        )
                        .disabled(
                            surface
                                .dictionary
                                .as_ref()
                                .is_none_or(|dictionary| dictionary.textures.is_empty()),
                        ),
                    )
                    .child(
                        utility(
                            "ytd-replace",
                            IconName::Replace,
                            t("texture.replace_with_dds"),
                            cx,
                            |shell, _, cx| shell.replace_ytd_texture(cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(
                        utility(
                            "ytd-rename",
                            IconName::Replace,
                            t("texture.rename"),
                            cx,
                            |shell, window, cx| shell.rename_ytd_texture(window, cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(
                        utility(
                            "ytd-delete",
                            IconName::Delete,
                            t("texture.delete"),
                            cx,
                            |shell, _, cx| shell.delete_ytd_texture(cx),
                        )
                        .disabled(
                            surface.selected.is_none()
                                || surface
                                    .dictionary
                                    .as_ref()
                                    .is_none_or(|dictionary| dictionary.textures.len() <= 1),
                        ),
                    )
                    .when(
                        self.project.as_ref().is_some_and(|project| {
                            archive_has_backup(&project.root.join(&surface.path))
                        }),
                        |bar| {
                            bar.child(utility(
                                "ytd-restore-backup",
                                IconName::RotateCcw,
                                t("texture.restore_backup"),
                                cx,
                                |shell, window, cx| shell.restore_ytd_backup(window, cx),
                            ))
                        },
                    )
                    .child(
                        utility(
                            "ytd-export",
                            IconName::Download,
                            t("texture.export"),
                            cx,
                            |shell, _, cx| shell.export_ytd_texture(cx),
                        )
                        .disabled(surface.selected.is_none()),
                    )
                    .child(utility(
                        "ytd-close",
                        IconName::Close,
                        t("ytd.close"),
                        cx,
                        |shell, window, cx| shell.close_ytd(window, cx),
                    )),
            )
            .children(summary)
            .child(
                div()
                    .id("ytd-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("ytd.title"))
                    .track_focus(&surface.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" | "down" => {
                                if let Some(index) =
                                    shell.step_ytd(event.keystroke.key == "down", cx)
                                    && let Some(surface) = &shell.ytd
                                {
                                    surface
                                        .list_scroll
                                        .scroll_to_item(index, ScrollStrategy::Nearest);
                                }
                            }
                            "escape" => shell.close_ytd(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(body),
            )
    }

    fn model_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(view) = &self.model_preview else {
            return div();
        };
        let summary = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(
                div()
                    .id("model-summary")
                    .role(Role::Status)
                    .child(match &view.mesh {
                        Some(mesh) => tf(
                            "model.summary",
                            &[
                                ("vertices", &mesh.positions.len().to_string()),
                                ("triangles", &mesh.triangles.len().to_string()),
                            ],
                        ),
                        None if view.error.is_some() => String::new(),
                        None => t("model.reading").to_owned(),
                    }),
            )
            .when(view.image.is_some(), |row| {
                row.child(meta(t("model.orbit_hint")))
                    .child(meta(t("model.zoom_hint")))
            });
        let body = if let Some(image) = &view.image {
            div()
                .id("model-image")
                .flex_1()
                .min_h_0()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, event: &MouseDownEvent, window, cx| {
                        if let Some(view) = shell.model_preview.as_mut() {
                            view.dragging = true;
                            view.last_pointer = Some(event.position);
                            window.focus(&view.focus, cx);
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|shell, _, _, cx| {
                        if let Some(view) = shell.model_preview.as_mut() {
                            view.dragging = false;
                            view.last_pointer = None;
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|shell, _, _, _| {
                        if let Some(view) = shell.model_preview.as_mut() {
                            view.dragging = false;
                            view.last_pointer = None;
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|shell, event: &MouseMoveEvent, _, cx| {
                    let Some(view) = shell.model_preview.as_mut() else {
                        return;
                    };
                    let last = view.last_pointer.replace(event.position);
                    if !view.dragging || !event.dragging() {
                        return;
                    }
                    let Some(last) = last else {
                        return;
                    };
                    let delta = event.position - last;
                    shell.orbit_model(f32::from(delta.x), f32::from(delta.y), cx);
                }))
                .on_scroll(cx.listener(|shell, event: &ScrollEvent, _, cx| {
                    let steps = match event.delta {
                        ScrollDelta::Lines(point) => point.y,
                        ScrollDelta::Pixels(point) => f32::from(point.y) / 24.0,
                    };
                    if steps != 0.0 {
                        shell.zoom_model(steps, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    img(image.clone())
                        .object_fit(ObjectFit::Contain)
                        .w_full()
                        .h_full()
                        .max_w(px(model_view::VIEW_WIDTH as f32))
                        .max_h(px(model_view::VIEW_HEIGHT as f32)),
                )
                .into_any_element()
        } else if let Some(error) = &view.error {
            notice(ink)
                .child(
                    div()
                        .id("model-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(div().min_w_0().child(error.clone())),
                )
                .into_any_element()
        } else {
            notice(ink)
                .text_color(ink.quiet)
                .child(t("model.reading"))
                .into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "model-view".into())
            .child(
                bar(ink)
                    .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                        shell.close_model_preview(window, cx)
                    }))
                    .child(icon(IconName::Cuboid, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("model.title")),
                    )
                    .child(meta(view.source.clone()).flex_1().min_w_0().truncate())
                    .child(utility(
                        "model-reset",
                        IconName::RotateCcw,
                        t("model.reset"),
                        cx,
                        |shell, _, cx| shell.reset_model_view(cx),
                    ))
                    .child(utility(
                        "model-close",
                        IconName::Close,
                        t("model.close"),
                        cx,
                        |shell, window, cx| shell.close_model_preview(window, cx),
                    )),
            )
            .child(summary)
            .child(
                div()
                    .id("model-focus")
                    .test_support()
                    .role(Role::Image)
                    .aria_label(t("model.title"))
                    .track_focus(&view.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        let modifiers = event.keystroke.modifiers;
                        match event.keystroke.key.as_str() {
                            "escape" => shell.close_model_preview(window, cx),
                            "r" | "0"
                                if !modifiers.control && !modifiers.alt && !modifiers.platform =>
                            {
                                shell.reset_model_view(cx)
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(body),
            )
    }

    fn texture_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(view) = &self.texture_preview else {
            return div();
        };
        let info = &view.info;
        let summary = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(div().id("texture-summary").role(Role::Status).child(tf(
                if info.mipmaps == 1 {
                    "texture.summary_one"
                } else {
                    "texture.summary_many"
                },
                &[
                    ("width", &info.width.to_string()),
                    ("height", &info.height.to_string()),
                    ("format", &info.format),
                    ("count", &info.mipmaps.to_string()),
                ],
            )))
            .when(info.cubemap, |row| row.child(t("texture.cubemap")))
            .when(info.array_layers > 1, |row| {
                row.child(tf(
                    "texture.layers",
                    &[("count", &info.array_layers.to_string())],
                ))
            });
        let body = if let Some(image) = &view.image {
            div()
                .id("texture-image")
                .flex_1()
                .min_h_0()
                .p(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(image.clone())
                        .object_fit(ObjectFit::Contain)
                        .w_full()
                        .h_full()
                        .max_w(px(info.width.max(1) as f32))
                        .max_h(px(info.height.max(1) as f32)),
                )
                .into_any_element()
        } else if let Some(error) = &view.error {
            notice(ink)
                .child(
                    div()
                        .id("texture-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(div().min_w_0().child(error.clone())),
                )
                .child(command(
                    "texture-retry",
                    IconName::RefreshCw,
                    t("assets.retry"),
                    cx,
                    |shell, window, cx| shell.retry_texture(window, cx),
                ))
                .into_any_element()
        } else {
            notice(ink)
                .text_color(ink.quiet)
                .child(t("texture.reading"))
                .into_any_element()
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "texture-view".into())
            .child(
                bar(ink)
                    .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                        shell.close_texture_preview(window, cx)
                    }))
                    .child(icon(IconName::Image, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("texture.title")),
                    )
                    .child(
                        meta(relative_path(&view.path))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(utility(
                        "texture-export",
                        IconName::Download,
                        t("texture.export"),
                        cx,
                        |shell, _, cx| shell.export_texture(cx),
                    ))
                    .child(utility(
                        "texture-close",
                        IconName::Close,
                        t("texture.close"),
                        cx,
                        |shell, window, cx| shell.close_texture_preview(window, cx),
                    )),
            )
            .child(summary)
            .child(
                div()
                    .id("texture-focus")
                    .test_support()
                    .role(Role::Image)
                    .aria_label(t("texture.title"))
                    .track_focus(&view.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            shell.close_texture_preview(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(body),
            )
    }

    fn report_compare_row(&self, index: usize, ink: Ink) -> AnyElement {
        let Some(report) = &self.report else {
            return div().into_any_element();
        };
        let Some(comparison) = &report.comparison else {
            return div().into_any_element();
        };
        let row = &comparison.rows[index];
        let (glyph, color, label) = match row.status {
            CompareStatus::Match => (IconName::CircleCheck, ink.success, "report.status_match"),
            CompareStatus::Mismatch => (IconName::CircleAlert, ink.error, "report.status_mismatch"),
            CompareStatus::Missing => (
                IconName::TriangleAlert,
                ink.warning,
                "report.status_missing",
            ),
            CompareStatus::Extra => (IconName::CirclePlus, ink.quiet, "report.status_extra"),
            CompareStatus::Unreadable => (
                IconName::CircleAlert,
                ink.warning,
                "report.status_unreadable",
            ),
        };
        let detail = match row.status {
            CompareStatus::Match => meta(
                row.actual
                    .as_ref()
                    .and_then(|value| value.as_ref().ok())
                    .cloned()
                    .unwrap_or_default(),
            )
            .text_color(ink.quiet)
            .w_full()
            .min_w_0()
            .truncate()
            .into_any_element(),
            CompareStatus::Mismatch => {
                let expected = row.expected.as_deref().unwrap_or("");
                let actual = row
                    .actual
                    .as_ref()
                    .and_then(|value| value.as_ref().ok())
                    .map(String::as_str)
                    .unwrap_or("");
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(meta(tf("report.expected", &[("hash", expected)])).truncate())
                    .child(meta(tf("report.actual", &[("hash", actual)])).truncate())
                    .into_any_element()
            }
            CompareStatus::Missing => div()
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("report.missing_detail"))
                .into_any_element(),
            CompareStatus::Extra => div()
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("report.extra_detail"))
                .into_any_element(),
            CompareStatus::Unreadable => {
                let reason = match &row.actual {
                    Some(Err(reason)) => reason.as_str(),
                    _ => "",
                };
                div()
                    .text_size(px(size::META))
                    .text_color(ink.warning)
                    .child(tf("report.unreadable_detail", &[("reason", reason)]))
                    .into_any_element()
            }
        };
        div()
            .id(("report-compare-row", index))
            .test_support()
            .w_full()
            .h(px(row_height(self.prefs.compact) + 36.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .px(px(size::PANE_X))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(glyph, size::ICON, color))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(ink.text)
                            .child(row.path.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(size::META))
                            .text_color(color)
                            .child(t(label)),
                    ),
            )
            .child(div().pl(px(size::ICON + 8.)).min_w_0().child(detail))
            .into_any_element()
    }

    fn report_view(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(report) = &self.report else {
            return div();
        };
        let running = report.running.is_some();
        let comparing = report.comparison.is_some();
        let total = report.rows.len();
        let size = bytes(Some(report.total_bytes()));
        let mut summary = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .min_h(px(28.))
            .px(px(size::PANE_X))
            .border_b_1()
            .border_color(ink.line)
            .text_size(px(size::META))
            .text_color(ink.quiet);
        if let Some(error) = &report.error {
            summary = summary
                .child(
                    div()
                        .id("report-error")
                        .role(Role::Alert)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON, ink.error).mt(px(2.)))
                        .child(
                            div()
                                .min_w_0()
                                .child(tf("report.error", &[("reason", error)])),
                        ),
                )
                .child(command(
                    "report-retry",
                    IconName::RefreshCw,
                    t("assets.retry"),
                    cx,
                    |shell, window, cx| shell.retry_report(window, cx),
                ));
        } else if let Some(comparison) = &report.comparison {
            summary = summary
                .child(
                    div()
                        .id("report-compare-summary")
                        .debug_selector(|| "report-compare-summary".into())
                        .role(Role::Status)
                        .child(tf(
                            "report.compare_summary",
                            &[
                                ("matched", &comparison.matched.to_string()),
                                ("mismatched", &comparison.mismatched.to_string()),
                                ("missing", &comparison.missing.to_string()),
                                ("extra", &comparison.extra.to_string()),
                            ],
                        )),
                )
                .when(
                    comparison.mismatched + comparison.missing + comparison.unreadable > 0,
                    |row| row.child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning)),
                );
            if comparison.unreadable > 0 {
                summary = summary.child(div().text_color(ink.warning).child(tf(
                    "report.compare_unreadable",
                    &[("count", &comparison.unreadable.to_string())],
                )));
            }
            if comparison.skipped > 0 {
                summary = summary.child(div().child(tf(
                    "report.compare_skipped",
                    &[("count", &comparison.skipped.to_string())],
                )));
            }
        } else if report.rows.is_empty() {
            summary = summary.child(t(if running {
                "report.reading"
            } else {
                "report.empty"
            }));
        } else {
            summary = summary.child(div().id("report-summary").role(Role::Status).child(
                if running {
                    tf(
                        "report.progress",
                        &[
                            ("done", &report.done.to_string()),
                            ("total", &total.to_string()),
                            ("size", &size),
                        ],
                    )
                } else {
                    tf(
                        if total == 1 {
                            "report.summary_one"
                        } else {
                            "report.summary_many"
                        },
                        &[("count", &total.to_string()), ("size", &size)],
                    )
                },
            ));
            if report.failed > 0 {
                summary = summary.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(ink.warning)
                        .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                        .child(tf(
                            if report.failed == 1 {
                                "report.failed_one"
                            } else {
                                "report.failed_many"
                            },
                            &[("count", &report.failed.to_string())],
                        )),
                );
            }
            if report.unreadable > 0 {
                summary = summary.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(ink.warning)
                        .child(icon(IconName::TriangleAlert, size::ICON_SMALL, ink.warning))
                        .child(tf(
                            if report.unreadable == 1 {
                                "report.unreadable_one"
                            } else {
                                "report.unreadable_many"
                            },
                            &[("count", &report.unreadable.to_string())],
                        )),
                );
            }
        }
        let compare_panel = report.compare_open.then(|| {
            let mut panel = div()
                .id("report-compare-panel")
                .debug_selector(|| "report-compare-panel".into())
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(8.))
                .px(px(size::PANE_X))
                .py(px(size::PANE_X))
                .border_b_1()
                .border_color(ink.line)
                .child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .whitespace_normal()
                        .child(t("report.compare_hint")),
                );
            if let Some(input) = report.manifest_input.as_ref() {
                panel = panel.child(Textarea::new(input).h(px(120.)).w_full());
            }
            if let Some(error) = &report.manifest_error {
                panel = panel.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .text_color(ink.error)
                        .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error).mt(px(3.)))
                        .child(div().min_w_0().child(error.clone())),
                );
            }
            panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .mx(px(-6.))
                    .child(command(
                        "manifest-browse",
                        IconName::FolderOpen,
                        t("report.manifest_browse"),
                        cx,
                        |shell, window, cx| shell.browse_manifest(window, cx),
                    ))
                    .child(
                        command(
                            "manifest-compare",
                            IconName::ListChecks,
                            t("report.manifest_compare"),
                            cx,
                            |shell, window, cx| shell.compare_manifest(window, cx),
                        )
                        .primary(),
                    )
                    .child(command(
                        "manifest-cancel",
                        IconName::Close,
                        t("report.manifest_cancel"),
                        cx,
                        |shell, window, cx| shell.cancel_manifest(window, cx),
                    )),
            )
        });
        let rows = if let Some(comparison) = &report.comparison {
            (!comparison.rows.is_empty()).then(|| {
                uniform_list(
                    "report-compare-rows",
                    comparison.rows.len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|index| shell.report_compare_row(index, ink))
                            .collect()
                    }),
                )
                .track_scroll(&report.scroll)
                .w_full()
                .flex_1()
                .min_h_0()
            })
        } else {
            (!report.rows.is_empty()).then(|| {
                uniform_list(
                    "report-rows",
                    report.rows.len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, _, _| {
                        range.map(|index| shell.report_row(index, ink)).collect()
                    }),
                )
                .track_scroll(&report.scroll)
                .w_full()
                .flex_1()
                .min_h_0()
            })
        };
        panel(ink)
            .bg(ink.canvas)
            .debug_selector(|| "report-view".into())
            .child(
                bar(ink)
                    .on_action(
                        cx.listener(|shell, _: &Escape, window, cx| shell.close_report(window, cx)),
                    )
                    .child(icon(IconName::ListChecks, size::ICON, ink.quiet))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink.text)
                            .child(t("report.open")),
                    )
                    .child(
                        meta(relative_path(&report.root))
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .when(comparing, |bar| {
                        bar.child(utility(
                            "report-back",
                            IconName::ArrowLeft,
                            t("report.back_to_report"),
                            cx,
                            |shell, window, cx| shell.clear_comparison(window, cx),
                        ))
                    })
                    .child(
                        utility(
                            "report-compare",
                            IconName::FileCheck,
                            t("report.compare"),
                            cx,
                            |shell, window, cx| shell.open_manifest_compare(window, cx),
                        )
                        .disabled(running || !report.copyable()),
                    )
                    .child(
                        utility(
                            "report-copy",
                            IconName::Copy,
                            t("report.copy"),
                            cx,
                            |shell, _, cx| shell.copy_report(cx),
                        )
                        .disabled(!report.copyable()),
                    )
                    .child(utility(
                        "report-close",
                        IconName::Close,
                        t("report.close"),
                        cx,
                        |shell, window, cx| shell.close_report(window, cx),
                    )),
            )
            .child(summary)
            .children(compare_panel)
            .child(
                div()
                    .id("report-focus")
                    .test_support()
                    .role(Role::ListBox)
                    .aria_label(t("report.open"))
                    .track_focus(&report.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(ink.canvas)
                    .focus_visible(move |style| style.border_color(ink.focus))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            shell.close_report(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .children(rows),
            )
    }

    /// The selected file's RAGE resource header, when it has one. The section
    /// stays out of the way for ordinary files.
    fn resource_section(&self, ink: Ink) -> Option<Div> {
        let state = self.headers.as_ref()?;
        let result = state.result.as_ref()?;
        let dds_name = state
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dds"));
        let field = |id: &'static str, label: String, value: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(size::META))
                        .line_height(px(size::META_LINE))
                        .text_color(ink.quiet)
                        .child(label),
                )
                .child(
                    meta(value.clone())
                        .id(id)
                        .aria_label(value)
                        .test_support()
                        .min_w_0()
                        .text_right(),
                )
        };
        let body = match result {
            Ok(headers) => match headers.resource.as_ref()? {
                ResourceHeader::Rsc7(info) => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field(
                        "resource-format",
                        t("props.resource_format"),
                        "RSC7".into(),
                    ))
                    .child(field(
                        "resource-version",
                        t("props.resource_version"),
                        format!("{} (0x{:X})", info.version, info.version),
                    ))
                    .child(field(
                        "resource-system",
                        t("props.resource_system"),
                        size_with_bytes(Some(info.system_size)),
                    ))
                    .child(field(
                        "resource-graphics",
                        t("props.resource_graphics"),
                        size_with_bytes(Some(info.graphics_size)),
                    ))
                    .child(field(
                        "resource-total",
                        t("props.resource_total"),
                        size_with_bytes(Some(info.system_size + info.graphics_size)),
                    ))
                    .child(field(
                        "resource-stored",
                        t("props.resource_stored"),
                        size_with_bytes(Some(info.body_size)),
                    ))
                    .child(field(
                        "resource-flags",
                        t("props.resource_flags"),
                        format!(
                            "0x{:08X} · 0x{:08X}",
                            info.system_flags, info.graphics_flags
                        ),
                    ))
                    .into_any_element(),
                ResourceHeader::Rsc5(info) => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field(
                        "resource-format",
                        t("props.resource_format"),
                        "RSC5".into(),
                    ))
                    .child(field(
                        "resource-type",
                        t("props.resource_type"),
                        match resource5_type_name(info.resource_type) {
                            Some(name) => format!("{name} (0x{:X})", info.resource_type),
                            None => format!("0x{:X}", info.resource_type),
                        },
                    ))
                    .child(field(
                        "resource-codec",
                        t("props.resource_codec"),
                        match resource5_codec_name(info.codec) {
                            Some(name) => format!("{name} (0x{:04X})", info.codec),
                            None => format!("0x{:04X}", info.codec),
                        },
                    ))
                    .child(field(
                        "resource-system",
                        t("props.resource_system"),
                        size_with_bytes(Some(info.system_size)),
                    ))
                    .child(field(
                        "resource-graphics",
                        t("props.resource_graphics"),
                        size_with_bytes(Some(info.graphics_size)),
                    ))
                    .child(field(
                        "resource-total",
                        t("props.resource_total"),
                        size_with_bytes(Some(info.system_size + info.graphics_size)),
                    ))
                    .child(field(
                        "resource-stored",
                        t("props.resource_stored"),
                        size_with_bytes(Some(info.body_size)),
                    ))
                    .child(field(
                        "resource-flags",
                        t("props.resource_flags"),
                        format!("0x{:08X}", info.flags),
                    ))
                    .into_any_element(),
                ResourceHeader::Rdr5(info) => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field(
                        "resource-format",
                        t("props.resource_format"),
                        "RSC5 (RDR)".into(),
                    ))
                    .child(field(
                        "resource-type",
                        t("props.resource_type"),
                        format!("0x{:X}", info.resource_type),
                    ))
                    .child(field(
                        "resource-flags",
                        t("props.resource_flags"),
                        format!("0x{:08X}", info.flags),
                    ))
                    .child(field(
                        "resource-stored",
                        t("props.resource_stored"),
                        size_with_bytes(Some(info.body_size)),
                    ))
                    .children(headers.rdr.as_ref().map(|result| {
                        match result {
                            Ok(body) => {
                                let mut details = div().flex().flex_col().gap(px(6.)).child(field(
                                    "resource-decompressed",
                                    t("props.resource_decompressed"),
                                    size_with_bytes(Some(body.decompressed_size)),
                                ));
                                if let Some(tree) = &body.action_tree {
                                    let name = match tree.root_type {
                                        3 => "Bank",
                                        4 => "Implementation",
                                        _ => "Node",
                                    };
                                    details = details
                                        .child(field(
                                            "resource-rdr-root",
                                            t("props.resource_rdr_root"),
                                            format!("{name} ({})", tree.root_type),
                                        ))
                                        .children(tree.root_name.map(|hash| {
                                            field(
                                                "resource-rdr-name",
                                                t("props.resource_rdr_name"),
                                                format!("0x{hash:08X}"),
                                            )
                                        }))
                                        .child(field(
                                            "resource-rdr-counts",
                                            t("props.resource_rdr_counts"),
                                            tf(
                                                "props.resource_rdr_counts_value",
                                                &[
                                                    ("children", &tree.children.to_string()),
                                                    ("conditions", &tree.conditions.to_string()),
                                                    ("tracks", &tree.tracks.to_string()),
                                                ],
                                            ),
                                        ));
                                } else {
                                    details = details.child(
                                        div()
                                            .text_size(px(size::META))
                                            .text_color(ink.quiet)
                                            .whitespace_normal()
                                            .child(t("props.resource_rdr_body")),
                                    );
                                }
                                details.into_any_element()
                            }
                            Err(reason) => div()
                                .text_color(ink.warning)
                                .whitespace_normal()
                                .child(tf(
                                    "props.resource_rdr_failed",
                                    &[("reason", &reason_text(reason))],
                                ))
                                .into_any_element(),
                        }
                    }))
                    .into_any_element(),
                ResourceHeader::Rsc8 { version } => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field(
                        "resource-format",
                        t("props.resource_format"),
                        "RSC8 (Gen9)".into(),
                    ))
                    .child(field(
                        "resource-version",
                        t("props.resource_version"),
                        format!("{} (0x{:X})", version, version),
                    ))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .whitespace_normal()
                            .child(t("props.resource_rsc8")),
                    )
                    .into_any_element(),
                ResourceHeader::IncompleteRsc7
                | ResourceHeader::IncompleteRsc5
                | ResourceHeader::IncompleteRsc8 => div()
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(t("props.resource_incomplete"))
                    .into_any_element(),
            },
            Err(_) if dds_name => return None,
            Err(reason) => div()
                .flex()
                .items_start()
                .gap(px(6.))
                .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error).mt(px(3.)))
                .child(
                    div()
                        .min_w_0()
                        .child(tf("props.resource_error", &[("reason", reason.as_str())])),
                )
                .into_any_element(),
        };
        Some(
            section(ink)
                .debug_selector(|| "resource-section".into())
                .child(section_label(t("props.resource"), ink))
                .child(body),
        )
    }

    /// The selected GTA IV `.wtd` can open as a texture dictionary.
    fn wtd_section(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let state = self.headers.as_ref()?;
        if !state
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wtd"))
        {
            return None;
        }
        let headers = state.result.as_ref()?.as_ref().ok()?;
        let header = headers.wtd.as_ref()?;
        let body = if header.is_supported() {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .whitespace_normal()
                        .child(t("props.wtd_hint")),
                )
                .child(command(
                    "open-wtd",
                    IconName::FileImage,
                    t("props.wtd_open"),
                    cx,
                    |shell, window, cx| shell.open_wtd(window, cx),
                ))
                .into_any_element()
        } else {
            div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(t("props.wtd_unsupported"))
                .into_any_element()
        };
        Some(
            section(ink)
                .debug_selector(|| "wtd-section".into())
                .child(section_label(t("props.wtd"), ink))
                .child(body),
        )
    }

    /// GTA IV `.wdr` metadata, when the selected file parsed as a drawable.
    fn model_section(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let state = self.headers.as_ref()?;
        let headers = state.result.as_ref()?.as_ref().ok()?;
        let model = headers.model.as_ref()?;
        let field =
            |id: &'static str, label: String, value: String| property_field(id, label, value, ink);
        let body = match model {
            Ok(model) => {
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        action(
                            "model-preview",
                            t("model.preview"),
                            cx,
                            |shell, window, cx| shell.open_model_preview(window, cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.)),
                    )
                    .child(field(
                        "model-format",
                        t("props.model_format"),
                        "GTA IV WDR".into(),
                    ))
                    .child(field(
                        "model-bounds-min",
                        t("props.model_bounds_min"),
                        vector_text(&model.bounds_min),
                    ))
                    .child(field(
                        "model-bounds-max",
                        t("props.model_bounds_max"),
                        vector_text(&model.bounds_max),
                    ))
                    .child(field(
                        "model-sphere",
                        t("props.model_sphere"),
                        vector_text(&model.sphere),
                    ))
                    .child(field(
                        "model-lods",
                        t("props.model_lods"),
                        model.lods.to_string(),
                    ))
                    .child(field(
                        "model-models",
                        t("props.model_models"),
                        model.models.to_string(),
                    ))
                    .child(field(
                        "model-shaders",
                        t("props.model_shaders"),
                        model.shaders.len().to_string(),
                    ))
                    .child(field(
                        "model-geometries",
                        t("props.model_geometries"),
                        model.geometries.to_string(),
                    ))
                    .child(field(
                        "model-vertices",
                        t("props.model_vertices"),
                        model.vertices.to_string(),
                    ))
                    .child(field(
                        "model-indices",
                        t("props.model_indices"),
                        model.indices.to_string(),
                    ))
                    .child(field(
                        "model-faces",
                        t("props.model_faces"),
                        model.faces.to_string(),
                    ));
                if !model.shaders.is_empty() {
                    let mut names = model
                        .shaders
                        .iter()
                        .take(8)
                        .map(|shader| {
                            if shader.effect.is_empty() {
                                shader.name.clone()
                            } else {
                                format!("{} ({})", shader.name, shader.effect)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    if model.shaders.len() > 8 {
                        names.push(' ');
                        names.push_str(&tf(
                            "props.model_more",
                            &[("count", &(model.shaders.len() - 8).to_string())],
                        ));
                    }
                    body = body.child(wrapped_field(
                        "model-shader-names",
                        t("props.model_shader_names"),
                        names,
                        ink,
                    ));
                }
                if !model.textures.is_empty() {
                    let mut names = model
                        .textures
                        .iter()
                        .take(16)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    if model.textures.len() > 16 {
                        names.push(' ');
                        names.push_str(&tf(
                            "props.model_more",
                            &[("count", &(model.textures.len() - 16).to_string())],
                        ));
                    }
                    body = body.child(wrapped_field(
                        "model-textures",
                        t("props.model_textures"),
                        names,
                        ink,
                    ));
                }
                body.into_any_element()
            }
            Err(reason) => div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(tf(
                    "props.model_failed",
                    &[("reason", &reason_text(reason))],
                ))
                .into_any_element(),
        };
        Some(
            section(ink)
                .debug_selector(|| "model-section".into())
                .child(section_label(t("props.model"), ink))
                .child(body),
        )
    }

    /// GTA IV `.wdd` drawable dictionary metadata.
    fn dictionary_section(&self, ink: Ink) -> Option<Div> {
        let state = self.headers.as_ref()?;
        let headers = state.result.as_ref()?.as_ref().ok()?;
        let dictionary = headers.dictionary.as_ref()?;
        let body = match dictionary {
            Ok(dictionary) => {
                let models = dictionary
                    .entries
                    .iter()
                    .map(|entry| entry.drawable.models)
                    .sum::<usize>();
                let shaders = dictionary
                    .entries
                    .iter()
                    .map(|entry| entry.drawable.shaders.len())
                    .sum::<usize>();
                let geometries = dictionary
                    .entries
                    .iter()
                    .map(|entry| entry.drawable.geometries)
                    .sum::<usize>();
                let vertices = dictionary
                    .entries
                    .iter()
                    .map(|entry| entry.drawable.vertices)
                    .sum::<u64>();
                let mut textures: Vec<String> = Vec::new();
                for entry in &dictionary.entries {
                    for texture in &entry.drawable.textures {
                        if !textures
                            .iter()
                            .any(|known| known.eq_ignore_ascii_case(texture))
                        {
                            textures.push(texture.clone());
                        }
                    }
                }
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(property_field(
                        "dictionary-format",
                        t("props.dictionary_format"),
                        "GTA IV WDD".into(),
                        ink,
                    ))
                    .child(property_field(
                        "dictionary-entries",
                        t("props.dictionary_entries"),
                        dictionary.entries.len().to_string(),
                        ink,
                    ))
                    .child(property_field(
                        "dictionary-models",
                        t("props.dictionary_models"),
                        models.to_string(),
                        ink,
                    ))
                    .child(property_field(
                        "dictionary-shaders",
                        t("props.dictionary_shaders"),
                        shaders.to_string(),
                        ink,
                    ))
                    .child(property_field(
                        "dictionary-geometries",
                        t("props.dictionary_geometries"),
                        geometries.to_string(),
                        ink,
                    ))
                    .child(property_field(
                        "dictionary-vertices",
                        t("props.dictionary_vertices"),
                        vertices.to_string(),
                        ink,
                    ));
                if !textures.is_empty() {
                    let mut names = textures
                        .iter()
                        .take(16)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    if textures.len() > 16 {
                        names.push(' ');
                        names.push_str(&tf(
                            "props.model_more",
                            &[("count", &(textures.len() - 16).to_string())],
                        ));
                    }
                    body = body.child(wrapped_field(
                        "dictionary-textures",
                        t("props.dictionary_textures"),
                        names,
                        ink,
                    ));
                }
                let mut list = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .debug_selector(|| "dictionary-drawables".into())
                    .child(
                        div()
                            .text_size(px(size::META))
                            .line_height(px(size::META_LINE))
                            .text_color(ink.quiet)
                            .child(t("props.dictionary_drawables")),
                    )
                    .children(dictionary.entries.iter().take(16).map(|entry| {
                        meta(tf(
                            "props.dictionary_entry",
                            &[
                                ("hash", &format!("0x{:08X}", entry.hash)),
                                ("models", &entry.drawable.models.to_string()),
                                ("geometries", &entry.drawable.geometries.to_string()),
                            ],
                        ))
                    }));
                if dictionary.entries.len() > 16 {
                    list = list.child(meta(tf(
                        "props.model_more",
                        &[("count", &(dictionary.entries.len() - 16).to_string())],
                    )));
                }
                body = body.child(list);
                body.into_any_element()
            }
            Err(reason) => div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(tf(
                    "props.dictionary_failed",
                    &[("reason", &reason_text(reason))],
                ))
                .into_any_element(),
        };
        Some(
            section(ink)
                .debug_selector(|| "dictionary-section".into())
                .child(section_label(t("props.dictionary"), ink))
                .child(body),
        )
    }

    /// The selected RPF archive can open read-only when its TOC is not encrypted.
    fn archive_section(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let state = self.headers.as_ref()?;
        let headers = state.result.as_ref()?.as_ref().ok()?;
        let header = headers.rpf.as_ref()?;
        let encryption = rpf::encryption_name(header.encryption);
        let keys_available = rpf::is_decryptable(header);
        let decryptable = self.prefs.use_local_archive_keys && keys_available;
        let body = if rpf::is_readable(header) {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .whitespace_normal()
                        .child(tf(
                            "props.archive_entries",
                            &[
                                ("count", &header.entries.to_string()),
                                ("encryption", encryption.as_str()),
                            ],
                        )),
                )
                .child(command(
                    "open-rpf",
                    IconName::FolderArchive,
                    t("props.archive_open"),
                    cx,
                    |shell, window, cx| shell.open_archive(window, cx),
                ))
                .into_any_element()
        } else if decryptable {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .whitespace_normal()
                        .child(tf(
                            "props.archive_decrypt_hint",
                            &[("encryption", encryption.as_str())],
                        )),
                )
                .child(command(
                    "open-rpf",
                    IconName::KeyRound,
                    t("props.archive_decrypt"),
                    cx,
                    |shell, window, cx| shell.open_archive(window, cx),
                ))
                .into_any_element()
        } else if keys_available {
            div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(t("props.archive_keys_disabled"))
                .into_any_element()
        } else if matches!(
            header.version,
            rpf::RPF7_MAGIC
                | rpf::RPF2_MAGIC
                | rpf::RPF3_MAGIC
                | rpf::RPF4_MAGIC
                | rpf::RPF6_MAGIC
                | rpf::IMG3_MAGIC
        ) {
            div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(tf(
                    "props.archive_encrypted",
                    &[("encryption", encryption.as_str())],
                ))
                .into_any_element()
        } else {
            let format = rpf::version_label(header.version)
                .map(|label| match rpf::version_game(header.version) {
                    Some(game) => format!("{label} ({game})"),
                    None => label.to_owned(),
                })
                .unwrap_or_else(|| format!("0x{:08X}", header.version));
            div()
                .text_color(ink.warning)
                .whitespace_normal()
                .child(tf("props.archive_unsupported", &[("format", &format)]))
                .into_any_element()
        };
        Some(
            section(ink)
                .debug_selector(|| "archive-section".into())
                .child(section_label(t("props.archive"), ink))
                .child(body),
        )
    }

    /// The selected GTA V `.ytd` can open as a texture dictionary.
    fn ytd_section(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let state = self.headers.as_ref()?;
        if !state
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ytd"))
        {
            return None;
        }
        let result = state.result.as_ref()?;
        let body = match result {
            Ok(headers) => match &headers.resource {
                Some(ResourceHeader::Rsc7(info)) if info.version == crate::ytd::YTD_VERSION => {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .whitespace_normal()
                                .child(t("props.ytd_hint")),
                        )
                        .child(command(
                            "open-ytd",
                            IconName::Images,
                            t("props.ytd_open"),
                            cx,
                            |shell, window, cx| shell.open_ytd(window, cx),
                        ))
                        .into_any_element()
                }
                Some(ResourceHeader::Rsc7(info)) => div()
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(tf(
                        "ytd.unsupported_version",
                        &[("version", &info.version.to_string())],
                    ))
                    .into_any_element(),
                Some(ResourceHeader::Rsc8 { .. }) => div()
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(t("ytd.rsc8"))
                    .into_any_element(),
                _ => return None,
            },
            Err(_) => return None,
        };
        Some(
            section(ink)
                .debug_selector(|| "ytd-section".into())
                .child(section_label(t("props.ytd"), ink))
                .child(body),
        )
    }

    /// The selected file's DDS texture header, when it has one.
    fn texture_section(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let state = self.headers.as_ref()?;
        let result = state.result.as_ref()?;
        let dds_name = state
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dds"));
        let field = |id: &'static str, label: String, value: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(size::META))
                        .line_height(px(size::META_LINE))
                        .text_color(ink.quiet)
                        .child(label),
                )
                .child(
                    meta(value.clone())
                        .id(id)
                        .aria_label(value)
                        .test_support()
                        .min_w_0()
                        .text_right(),
                )
        };
        let body = match result {
            Ok(headers) => match headers.dds.as_ref()? {
                DdsHeader::Info(info) => {
                    let convert = self
                        .project
                        .as_ref()
                        .and_then(|project| match project.game {
                            Game::GtaVLegacy => Some(t("props.texture_convert_ytd")),
                            Game::GtaIv => Some(t("props.texture_convert_wtd")),
                            _ => None,
                        });
                    let rows = div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(field(
                            "texture-dimensions",
                            t("props.texture_dimensions"),
                            format!("{} × {}", info.width, info.height),
                        ))
                        .child(field(
                            "texture-format",
                            t("props.texture_format"),
                            info.format.clone(),
                        ))
                        .child(field(
                            "texture-mipmaps",
                            t("props.texture_mipmaps"),
                            info.mipmaps.to_string(),
                        ))
                        .when(info.depth > 1, |rows| {
                            rows.child(field(
                                "texture-depth",
                                t("props.texture_depth"),
                                info.depth.to_string(),
                            ))
                        })
                        .when(info.array_layers > 1, |rows| {
                            rows.child(field(
                                "texture-layers",
                                t("props.texture_layers"),
                                info.array_layers.to_string(),
                            ))
                        })
                        .when(info.cubemap, |rows| {
                            rows.child(field(
                                "texture-cubemap",
                                t("props.texture_cubemap"),
                                t("props.yes"),
                            ))
                        })
                        .child(
                            div()
                                .flex()
                                .mx(px(-6.))
                                .child(command(
                                    "preview-texture",
                                    IconName::Image,
                                    t("props.texture_preview"),
                                    cx,
                                    |shell, window, cx| shell.open_texture_preview(window, cx),
                                ))
                                .when_some(convert, |row, label| {
                                    row.child(command(
                                        "convert-texture",
                                        IconName::Replace,
                                        label,
                                        cx,
                                        |shell, _, cx| shell.convert_dds_asset(cx),
                                    ))
                                }),
                        );
                    rows.into_any_element()
                }
                DdsHeader::Incomplete => div()
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(t("props.texture_incomplete"))
                    .into_any_element(),
                DdsHeader::Invalid => div()
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(t("props.texture_invalid"))
                    .into_any_element(),
            },
            Err(reason) if dds_name => div()
                .flex()
                .items_start()
                .gap(px(6.))
                .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error).mt(px(3.)))
                .child(div().min_w_0().child(tf(
                    "props.texture_read_error",
                    &[("reason", reason.as_str())],
                )))
                .into_any_element(),
            Err(_) => return None,
        };
        Some(
            section(ink)
                .debug_selector(|| "texture-section".into())
                .child(section_label(t("props.texture"), ink))
                .child(body),
        )
    }

    fn checksum_field(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let state = &self.browser.checksum;
        let mut commands = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .when(!matches!(state, Checksum::Idle), |row| row.mx(px(-6.)));
        let status = match state {
            Checksum::Idle => div()
                .text_color(ink.quiet)
                .child(t("sha.idle"))
                .into_any_element(),
            Checksum::Calculating(_) => div()
                .id("sha256-status")
                .role(Role::Status)
                .text_color(ink.quiet)
                .child(t("sha.calculating"))
                .into_any_element(),
            Checksum::Failed(reason) => div()
                .id("sha256-error")
                .test_support()
                .role(Role::Alert)
                .flex()
                .items_start()
                .gap(px(6.))
                .child(icon(IconName::CircleAlert, size::ICON_SMALL, ink.error).mt(px(3.)))
                .child(div().min_w_0().child(reason.clone()))
                .into_any_element(),
            Checksum::Ready(digest) => {
                // Space the hex digits for visual comparison and wrapping in a narrow inspector.
                let grouped = (0..digest.len())
                    .step_by(8)
                    .map(|start| &digest[start..start + 8])
                    .collect::<Vec<_>>()
                    .join(" ");
                meta(grouped.clone())
                    .id("sha256-digest")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(grouped)
                    .whitespace_normal()
                    .into_any_element()
            }
        };
        if let Checksum::Ready(_) = state {
            commands = commands.child(command(
                "copy-sha256",
                IconName::Copy,
                t("sha.copy"),
                cx,
                |shell, _, cx| {
                    if let Checksum::Ready(value) = &shell.browser.checksum {
                        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                    }
                },
            ));
        }
        commands = if matches!(state, Checksum::Calculating(_)) {
            commands.child(
                command(
                    "cancel-sha256",
                    IconName::Close,
                    t("sha.cancel"),
                    cx,
                    |shell, _, cx| {
                        shell.browser.checksum = Checksum::Idle;
                        cx.notify();
                    },
                )
                .accessibility_label(t("sha.cancel_label")),
            )
        } else {
            let (label, glyph) = match state {
                Checksum::Ready(_) => (t("sha.recalculate"), IconName::RefreshCw),
                Checksum::Failed(_) => (t("sha.retry"), IconName::RefreshCw),
                _ => (t("sha.calculate"), IconName::Play),
            };
            let button = command(
                "calculate-sha256",
                glyph,
                label.clone(),
                cx,
                |shell, _, cx| shell.calculate_sha256(cx),
            )
            .accessibility_label(tf("sha.action_label", &[("action", &label)]));
            // Calculate is the pane's next step until a digest exists.
            commands.child(if matches!(state, Checksum::Idle) {
                button.primary()
            } else {
                button
            })
        };
        section(ink)
            .child(section_label(t("sha.title"), ink))
            .child(status)
            .child(commands)
            .child(self.sha_reference_field(ink, cx))
    }

    /// A pasted reference digest and, once the file is hashed, whether they match.
    fn sha_reference_field(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let Some(reference) = &self.sha_reference else {
            return div().flex().mx(px(-6.)).child(command(
                "compare-sha256",
                IconName::Search,
                t("sha.compare"),
                cx,
                |shell, window, cx| shell.focus_sha_reference(window, cx),
            ));
        };
        let text = reference.input.read(cx).value().to_string();
        let verdict = match &self.browser.checksum {
            Checksum::Ready(digest) => compare(digest, &text),
            _ if text.trim().is_empty() => Comparison::None,
            _ => match crate::checksum::normalize(&text) {
                None => Comparison::Invalid,
                // A valid reference waits for the digest.
                Some(_) => Comparison::None,
            },
        };
        let waiting = !matches!(self.browser.checksum, Checksum::Ready(_))
            && crate::checksum::normalize(&text).is_some();
        let (glyph, color, message) = match verdict {
            Comparison::Match => (IconName::CircleCheck, ink.success, t("sha.match")),
            Comparison::Mismatch => (IconName::CircleX, ink.error, t("sha.mismatch")),
            Comparison::Invalid => (
                IconName::TriangleAlert,
                ink.warning,
                t("sha.reference_invalid"),
            ),
            Comparison::None if waiting => (IconName::Info, ink.quiet, t("sha.reference_waiting")),
            Comparison::None => (IconName::Info, ink.quiet, t("sha.reference_hint")),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .pt(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .on_action(
                        cx.listener(|shell, _: &Escape, _, cx| shell.clear_sha_reference(cx)),
                    )
                    .child(
                        Input::new(&reference.input)
                            .id("sha256-reference")
                            .aria_label(t("sha.reference_label"))
                            .small()
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(utility(
                        "clear-sha256-reference",
                        IconName::Close,
                        t("sha.reference_clear"),
                        cx,
                        |shell, _, cx| shell.clear_sha_reference(cx),
                    )),
            )
            .child(
                div()
                    .id("sha256-verdict")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(message.clone())
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_color(color)
                    .when(
                        matches!(verdict, Comparison::Match | Comparison::Mismatch),
                        |row| row.font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(icon(glyph, size::ICON_SMALL, color).mt(px(3.)))
                    .child(div().min_w_0().child(message)),
            )
    }

    fn inspector(&self, ink: Ink, wide: bool, cx: &Context<Self>) -> Div {
        let project = self.project.as_ref().unwrap();
        let entry = self.browser.selection();
        let path = entry
            .map(|entry| &entry.relative)
            .unwrap_or(&self.browser.current);
        let title = if path.as_os_str().is_empty() {
            project.name.clone()
        } else {
            name(path)
        };
        let relative = relative_path(path);
        let copy = relative.clone();
        let entry_kind = entry.map(|e| e.kind).unwrap_or(EntryKind::Directory);
        let file = entry_kind == EntryKind::File;
        let kind_label = match entry {
            Some(e) if e.kind == EntryKind::File && e.relative.extension().is_some() => {
                tf("kind.typed_file", &[("type", &kind(e))])
            }
            Some(e) => kind(e),
            None => t("kind.current_folder"),
        };
        let field = |label: String, value: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(size::META))
                        .line_height(px(size::META_LINE))
                        .text_color(ink.quiet)
                        .child(label),
                )
                .child(meta(value).min_w_0().text_right())
        };
        panel(ink)
            .child(
                bar(ink)
                    .child(div().flex_1().child(t("pane.properties")))
                    .child(
                        utility(
                            "hide-inspector",
                            IconName::PanelRightClose,
                            t(if wide {
                                "pane.hide_properties"
                            } else {
                                "pane.back_to_assets"
                            }),
                            cx,
                            move |shell, window, cx| {
                                if wide {
                                    shell.hide_inspector = true;
                                }
                                shell.compact_pane = CompactPane::Content;
                                window.focus(&shell.list_focus, cx);
                                cx.notify();
                            },
                        )
                        .track_focus(&self.inspector_focus),
                    ),
            )
            .child(
                div()
                    .id("inspector-body")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .px(px(size::PANE_X))
                    .pt(px(size::PANE_X))
                    .pb(px(size::SECTION_GAP))
                    .gap(px(size::PANE_X))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_start()
                            .gap(px(8.))
                            .child(icon(entry_icon(entry_kind), size::ICON, ink.quiet).mt(px(2.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(size::TITLE))
                                            .line_height(px(20.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(size::META))
                                            .line_height(px(size::META_LINE))
                                            .text_color(ink.quiet)
                                            .child(kind_label),
                                    ),
                            ),
                    )
                    .child(
                        section(ink)
                            .child(section_label(t("props.location"), ink))
                            .child(
                                meta(relative)
                                    .debug_selector(|| "inspector-relative".into())
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal(),
                            )
                            .child(div().flex().mx(px(-6.)).child(command(
                                "copy-relative",
                                IconName::Copy,
                                t("assets.copy_path"),
                                cx,
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                },
                            ))),
                    )
                    .when_some(entry, |body, entry| {
                        body.child(
                            section(ink)
                                .child(section_label(t("props.details"), ink))
                                .when(entry.kind == EntryKind::File, |rows| {
                                    rows.when_some(entry.relative.extension(), |rows, ext| {
                                        rows.child(field(
                                            t("props.extension"),
                                            format!(".{}", ext.to_string_lossy()),
                                        ))
                                    })
                                    .child(field(t("props.size"), size_with_bytes(entry.bytes)))
                                })
                                .child(field(
                                    t("props.modified"),
                                    modified(entry.modified, "%Y-%m-%d %H:%M"),
                                ))
                                .children(entry.metadata_error.as_ref().map(|err| {
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(px(6.))
                                        .child(
                                            icon(
                                                IconName::TriangleAlert,
                                                size::ICON_SMALL,
                                                ink.warning,
                                            )
                                            .mt(px(3.)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .child(tf("props.read_error", &[("reason", err)])),
                                        )
                                })),
                        )
                        .children(self.ytd_section(ink, cx))
                        .children(self.wtd_section(ink, cx))
                        .children(self.model_section(ink, cx))
                        .children(self.dictionary_section(ink))
                        .children(self.archive_section(ink, cx))
                        .children(self.resource_section(ink))
                        .children(self.texture_section(ink, cx))
                        .when(file, |body| {
                            body.child(self.checksum_field(ink, cx)).child(
                                section(ink).child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(4.))
                                        .mx(px(-6.))
                                        .child(command(
                                            "open-text",
                                            IconName::FileText,
                                            t("assets.open_text"),
                                            cx,
                                            |shell, window, cx| {
                                                shell.open_selected_text(window, cx)
                                            },
                                        ))
                                        .child(command(
                                            "open-hex",
                                            IconName::Binary,
                                            t("hex.open"),
                                            cx,
                                            |shell, window, cx| shell.open_selected_hex(window, cx),
                                        )),
                                ),
                            )
                        })
                    }),
            )
    }

    fn tree_panel(&self, ink: Ink, narrow: bool, cx: &Context<Self>) -> Div {
        let rows = self.browser.tree_rows();
        panel(ink)
            .child(
                bar(ink)
                    .child(div().flex_1().child(t("pane.folders")))
                    .when(narrow, |head| {
                        head.child(
                            action(
                                "hide-tree",
                                t("pane.back_to_assets"),
                                cx,
                                |shell, window, cx| {
                                    shell.compact_pane = CompactPane::Content;
                                    window.focus(&shell.list_focus, cx);
                                    cx.notify();
                                },
                            )
                            .ghost()
                            .compact()
                            .small()
                            .track_focus(&self.inspector_focus),
                        )
                    })
                    .when(!narrow, |head| {
                        head.child(utility(
                            "hide-folders",
                            IconName::PanelLeftClose,
                            t("pane.hide_folders"),
                            cx,
                            |shell, window, cx| {
                                shell.hide_tree = true;
                                window.focus(&shell.list_focus, cx);
                                cx.notify();
                            },
                        ))
                    }),
            )
            .child(
                div().flex().flex_col().flex_1().min_h_0().py(px(4.)).child(
                    uniform_list(
                        "folder-tree",
                        rows.len(),
                        cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|index| shell.directory_row(&rows[index], ink, cx))
                                .collect()
                        }),
                    )
                    .flex_1()
                    .w_full()
                    .min_h_0(),
                ),
            )
    }

    pub fn workspace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = f32::from(window.viewport_size().width);
        let ink = Ink::new(self.prefs.dark);
        let Some(game) = self.selected_game else {
            return self.home(width, ink, window, cx).into_any_element();
        };
        if self.project.is_none() {
            return div()
                .flex()
                .flex_col()
                .max_w(px(640.))
                .px(px(32.))
                .pt(px(40.))
                .pb(px(32.))
                .child(
                    div()
                        .text_size(px(22.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(game_label(game)),
                )
                .children(crate::views::game_note(game).map(|note| {
                    div()
                        .text_size(px(size::META))
                        .line_height(px(size::META_LINE))
                        .text_color(ink.quiet)
                        .child(note)
                }))
                .child(div().mt(px(16.)).child(self.project_actions(cx)))
                .into_any_element();
        }
        let wide = width >= INSPECTOR_BREAK;
        if !wide && self.compact_pane == CompactPane::Inspector {
            return self.inspector(ink, false, cx).into_any_element();
        }
        let tree = width >= TREE_BREAK && !self.hide_tree;
        if width < TREE_BREAK && self.compact_pane == CompactPane::Tree {
            return self.tree_panel(ink, true, cx).into_any_element();
        }
        let inspect = wide && !self.hide_inspector && !self.show_editor;
        let tree_width = if tree {
            self.prefs
                .explorer_width
                .min(width - 420. - if inspect { 220. } else { 0. })
        } else {
            0.
        };
        let inspector_width = if inspect {
            self.prefs.inspector_width.min(width - tree_width - 420.)
        } else {
            0.
        };
        let mut group = h_resizable(("workspace-panes", tree as usize + 2 * inspect as usize));
        if tree {
            group = group.child(
                resizable_panel()
                    .size(px(tree_width))
                    .size_range(
                        px(180.)..px((width - 420. - if inspect { 220. } else { 0. }).min(480.)),
                    )
                    .fixed()
                    .child(self.tree_panel(ink, false, cx)),
            );
        }
        let show_time = width - tree_width - inspector_width >= 520.;
        let mut center = panel(ink).bg(ink.canvas);
        if let Some(editor) = &self.editor
            && editor.read(cx).has_tabs()
        {
            center = center.child(
                bar(ink)
                    .bg(ink.panel)
                    .child(div().flex_1().child(if self.show_editor {
                        t("pane.text_editor")
                    } else {
                        t("pane.assets")
                    }))
                    .child(command(
                        "switch-surface",
                        if self.show_editor {
                            IconName::ArrowLeft
                        } else {
                            IconName::FileText
                        },
                        t(if self.show_editor {
                            "pane.back_to_assets"
                        } else {
                            "pane.back_to_editor"
                        }),
                        cx,
                        |shell, window, cx| shell.toggle_editor(window, cx),
                    )),
            );
        }
        let (surface, content) = match (&self.editor, self.show_editor) {
            (Some(editor), true) if editor.read(cx).has_tabs() => {
                ("centre-editor", editor.clone().into_any_element())
            }
            _ if self.model_preview.is_some() => {
                ("centre-model", self.model_view(ink, cx).into_any_element())
            }
            _ if self.wtd.is_some() => ("centre-wtd", self.wtd_view(ink, cx).into_any_element()),
            _ if self.rpf.is_some() => ("centre-rpf", self.rpf_view(ink, cx).into_any_element()),
            _ if self.ytd.is_some() => ("centre-ytd", self.ytd_view(ink, cx).into_any_element()),
            _ if self.texture_preview.is_some() => (
                "centre-texture",
                self.texture_view(ink, cx).into_any_element(),
            ),
            _ if self.hex.is_some() => ("centre-hex", self.hex_view(ink, cx).into_any_element()),
            _ if self.search.is_some() => (
                "centre-search",
                self.search_view(ink, cx).into_any_element(),
            ),
            _ if self.conflicts.is_some() => (
                "centre-conflicts",
                self.conflicts_view(ink, cx).into_any_element(),
            ),
            _ if self.report.is_some() => (
                "centre-report",
                self.report_view(ink, cx).into_any_element(),
            ),
            _ if self.hashgen.is_some() => (
                "centre-hashgen",
                self.hashgen_view(ink, cx).into_any_element(),
            ),
            _ => (
                "centre-assets",
                self.assets(ink, wide, !tree, width >= TREE_BREAK, show_time, cx)
                    .into_any_element(),
            ),
        };
        // Each surface rises and fades in as it takes the centre pane.
        let content = crate::motion::reveal(
            surface,
            div().size_full().child(content),
            crate::motion::RISE,
            window,
            cx,
        );
        group = group.child(
            resizable_panel()
                .size_range(px(420.)..px(10000.))
                .child(center.child(div().flex_1().min_h_0().size_full().child(content))),
        );
        if inspect {
            group = group.child(
                resizable_panel()
                    .size(px(inspector_width))
                    .size_range(px(220.)..px((width - tree_width - 420.).clamp(220., 420.)))
                    .fixed()
                    .child(self.inspector(ink, true, cx)),
            );
        }
        let owner = cx.weak_entity();
        group
            .on_resize(move |state, _, cx| {
                let sizes = state.read(cx).sizes().clone();
                let _ = owner.update(cx, |shell, cx| {
                    if tree && let Some(size) = sizes.first() {
                        shell.prefs.explorer_width = f32::from(*size).clamp(180., 480.);
                    }
                    if inspect && let Some(size) = sizes.last() {
                        shell.prefs.inspector_width = f32::from(*size).clamp(220., 420.);
                    }
                    if tree || inspect {
                        shell.save_prefs(cx);
                    }
                });
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod format_tests {
    use super::{grouped, size_with_bytes};

    #[test]
    fn byte_counts_group_thousands_and_follow_the_scaled_size() {
        for (value, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (699_192, "699,192"),
            (1_234_567_890, "1,234,567,890"),
        ] {
            assert_eq!(grouped(value), expected);
        }
        assert_eq!(size_with_bytes(None), "—");
        assert_eq!(size_with_bytes(Some(0)), "0 bytes");
        assert_eq!(size_with_bytes(Some(512)), "512 bytes");
        assert_eq!(size_with_bytes(Some(699_192)), "682.8 KiB (699,192 bytes)");
    }
}

#[cfg(test)]
mod tree_tests {
    use crate::{
        browser::Directory,
        shell::{Page, Shell},
    };
    use gpui_kit::{
        AppContext, Bounds, Point, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, point,
        px, size, test::TestWindowExt,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
    };
    use vice_core::{Project, SettingsStore};

    #[gpui_kit::test]
    fn compact_tree_preserves_selection_and_long_paths_wrap_and_copy(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = PathBuf::from("x".repeat(150) + ".txt");
        let root = Path::new("");
        fs::write(project.root.join(&relative), "text").unwrap();
        let entries = project.entries(root).unwrap();
        let index = entries.iter().position(|e| e.relative == relative).unwrap();
        cx.update(gpui_kit::init);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Point::default(),
                size(px(660.), px(440.)),
            ))),
            ..Default::default()
        };
        let (handle, shell) = crate::test_window::open_test_window(cx, options, |_, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(SettingsStore(temp.path().join("settings")), cx);
                shell.page = Page::Workspace;
                shell.selected_game = Some(project.game);
                shell.project = Some(project);
                shell
                    .browser
                    .set_directory(root.into(), Directory::Ready(entries));
                shell.browser.select(index, relative.clone());
                shell
            })
        });
        let mut view = gpui_kit::VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("dir:").is_none());
            window.click("reveal-tree", cx);
            assert!(window.find("dir:").visible());
            assert_eq!(window.find("hide-tree").focused(), Some(true));
            window.press("enter", cx);
            assert!(shell.read(cx).list_focus.is_focused(window));
            assert!(window.try_find("dir:").is_none());
            assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&relative));
            window.click("properties", cx);
            window.click("copy-relative", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                relative.to_str()
            );
            window.render_frame(cx);
        });
        assert!(view.debug_bounds("inspector-relative").unwrap().size.height > px(18.));
    }

    #[gpui_kit::test]
    fn virtual_tree_retries_and_handles_arrow_keys(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let assets = project.root.join("assets");
        fs::create_dir(&assets).unwrap();
        for index in 0..64 {
            fs::create_dir(project.root.join(format!("dir-{index:02}"))).unwrap();
        }
        let root = Path::new("");
        let entries = project.entries(root).unwrap();
        // The cached root lists a folder which disappears before its first expansion.
        fs::remove_dir(&assets).unwrap();
        cx.update(gpui_kit::init);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Point::default(),
                size(px(1050.), px(480.)),
            ))),
            ..Default::default()
        };
        let (handle, shell) = crate::test_window::open_test_window(cx, options, |_, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(SettingsStore(temp.path().join("settings")), cx);
                shell.page = Page::Workspace;
                shell.selected_game = Some(project.game);
                shell.project = Some(project);
                shell.browser.set_expanded(root, true);
                shell
                    .browser
                    .set_directory(root.into(), Directory::Ready(entries));
                shell
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("fold:assets").visible());
            assert!(window.try_find("fold:dir-63").is_none());
            window.click("fold:assets", cx);
        })
        .unwrap();
        cx.run_until_parked();
        fs::create_dir_all(assets.join("models")).unwrap();
        cx.update_window(handle, |_, window, cx| window.click("retry-dir:assets", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let child = format!("dir:{}", Path::new("assets").join("models").display());
            assert!(window.find(child.clone()).visible());
            for _ in 0..64 {
                if window.find("fold:assets").focused() == Some(true) {
                    break;
                }
                window.focus_next(cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("fold:assets").focused(), Some(true));
            window.press("left", cx);
            assert_eq!(window.find("fold:assets").expanded(), Some(false));
            assert!(window.try_find(child.clone()).is_none());
            window.press("right", cx);
            assert_eq!(window.find("fold:assets").expanded(), Some(true));
            assert!(window.find(child).visible());
            window.scroll(
                "fold:assets",
                ScrollDelta::Pixels(point(px(0.), px(-4000.))),
                cx,
            );
            assert!(window.find("fold:dir-63").visible());
        })
        .unwrap();

        let mut view = gpui_kit::VisualTestContext::from_window(handle, cx);
        let header = view.debug_bounds("header-kind").unwrap();
        assert_eq!(
            view.debug_bounds("asset-kind-0").unwrap().left(),
            header.left()
        );
        view.update(|window, cx| {
            let scroll = &shell.read(cx).list_scroll;
            scroll.scroll_to_item(65, gpui_kit::ScrollStrategy::Nearest);
            window.render_frame(cx);
        });
        // The project manifest has a longer name than the sibling folders.
        for selector in ["asset-kind-64", "asset-kind-65"] {
            let cell = view.debug_bounds(selector).unwrap();
            assert_eq!((cell.left(), cell.right()), (header.left(), header.right()));
        }
    }
}
