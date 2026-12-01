use crate::{
    browser::{Checksum, Directory, SortColumn, SortDirection, TreeRow, TreeRowKind},
    shell::{CompactPane, Shell},
    style::{Ink, meta_font, ui_font},
    views::action,
};
use chrono::{DateTime, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::{
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{Escape, Input},
        menu::{ContextMenuExt, PopupMenuItem},
        resizable::{h_resizable, resizable_panel},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{path::Path, time::SystemTime};
use vice_core::{Entry, EntryKind};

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
    cx: &Context<Shell>,
) -> AnyElement {
    let owner = cx.entity();
    let path = path.to_owned();
    row.context_menu(move |menu, window, _| {
        let target = path.clone();
        let menu = match kind {
            EntryKind::Directory => menu.item(PopupMenuItem::new("Open Folder").on_click(
                window.listener_for(&owner, move |shell, _, window, cx| {
                    shell.navigate(target.clone(), window, cx)
                }),
            )),
            EntryKind::File => menu.item(PopupMenuItem::new("Open as Text").on_click(
                window.listener_for(&owner, move |shell, _, window, cx| {
                    shell.open_text(target.clone(), window, cx)
                }),
            )),
            EntryKind::Link | EntryKind::Unavailable => menu,
        };
        let copy = relative_path(&path);
        menu.item(
            PopupMenuItem::new("Copy Relative Path").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
            }),
        )
    })
    .into_any_element()
}

fn kind(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Directory => "Folder".into(),
        EntryKind::Link => "Link".into(),
        EntryKind::Unavailable => "Unknown".into(),
        EntryKind::File => entry
            .relative
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_uppercase())
            .unwrap_or_else(|| "File".into()),
    }
}
fn item_count(count: usize) -> String {
    let unit = if count == 1 { "item" } else { "items" };
    format!("{count} {unit}")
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
        .map(|value| DateTime::<Utc>::from(value).format(format).to_string())
        .unwrap_or_else(|| "—".into())
}
fn panel(ink: Ink) -> Div {
    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(ink.panel)
        .font(ui_font())
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(ink.text)
}
fn bar(ink: Ink) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_1()
        .h(px(36.))
        .flex_none()
        .px(px(12.))
        .text_size(px(12.))
        .text_color(ink.quiet)
        .border_b_1()
        .border_color(ink.line)
}
fn meta(value: String) -> Div {
    div()
        .font(meta_font())
        .text_size(px(12.))
        .line_height(px(18.))
        .child(value)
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
        .icon(glyph)
        .accessibility_label(label.clone())
        .tooltip(label)
        .ghost()
        .compact()
        .size(px(26.))
        .tab_stop(true)
        .on_click(cx.listener(move |shell, _, window, cx| run(shell, window, cx)))
}

fn entry_icon(kind: EntryKind) -> IconName {
    match kind {
        EntryKind::Directory => IconName::Folder,
        EntryKind::File => IconName::File,
        EntryKind::Link => IconName::ExternalLink,
        EntryKind::Unavailable => IconName::TriangleAlert,
    }
}

// UniformList lays out each item as a root. Resolve its width against the list
// viewport so the flexible name cell gets the same space as the header's.
fn table_row(name: Div, kind: Div, size: Div, time: Option<Div>) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(14.))
        .child(name.flex_1().min_w_0().overflow_hidden())
        .child(kind.w(px(51.)).flex_none().truncate())
        .child(size.w(px(76.)).flex_none().text_right().whitespace_nowrap())
        .children(time.map(|cell| cell.w(px(106.)).pl(px(10.)).flex_none().whitespace_nowrap()))
}

fn sort_header(
    shell: &Shell,
    label: &'static str,
    id: &'static str,
    column: SortColumn,
    cx: &Context<Shell>,
) -> Div {
    let active = shell.browser.sort_column == column;
    let direction = shell.browser.sort_direction;
    let indicator = match (active, direction) {
        (true, SortDirection::Ascending) => " ↑",
        (true, SortDirection::Descending) => " ↓",
        (false, _) => "",
    };
    let state = match (active, direction) {
        (true, SortDirection::Ascending) => "ascending",
        (true, SortDirection::Descending) => "descending",
        (false, _) => "unsorted",
    };
    let accessible_label = if column == SortColumn::Modified {
        format!("Sort by modification time in UTC, {state}")
    } else {
        format!("Sort by {label}, {state}")
    };
    div().flex().items_center().child(
        Button::new(id)
            .label(format!("{label}{indicator}"))
            .accessibility_label(accessible_label.clone())
            .tooltip(accessible_label)
            .compact()
            .ghost()
            .tab_stop(true)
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
            format!("{} of {total}", self.browser.visible_len())
        }
    }

    pub fn scope(&self) -> String {
        match self.browser.folders.get(&self.browser.current) {
            Some(Directory::Ready(rows)) => format!(
                "Current folder · {}, {} selected",
                self.asset_count(rows.len()),
                usize::from(self.browser.selected.is_some())
            ),
            Some(Directory::Failed(_)) => "Couldn’t read folder".into(),
            _ => "Loading folder…".into(),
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
        let row = div()
            .w_full()
            .rounded(px(3.))
            .flex()
            .items_center()
            .h(px(if self.prefs.compact { 24. } else { 28. }))
            .pl(px(4. + item.depth.min(10) as f32 * 12.))
            .overflow_hidden();
        match item.kind {
            TreeRowKind::Loading => return row.child("Loading folder…").into_any_element(),
            TreeRowKind::Retry => {
                let retry = path.to_owned();
                return row
                    .child(
                        action(
                            SharedString::from(format!("retry-dir:{}", path.display())),
                            "Read failed · Retry",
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
        let toggle = utility(
            SharedString::from(format!("fold:{}", path.display())),
            if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
            if expanded {
                format!("Collapse {label}")
            } else {
                format!("Expand {label}")
            },
            cx,
            move |shell, _, cx| {
                let expanded = !shell.browser.expanded.contains(&target);
                shell.set_tree_expanded(&target, expanded, cx);
            },
        )
        .w(px(18.))
        .h(px(22.))
        .aria_expanded(expanded);
        let keyboard_folder = folder.clone();
        let row = row
            .id(ElementId::Path(path.into()))
            .when(current, |row| row.bg(ink.raised))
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
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .px(px(3.))
                    .when(current, |btn| btn.bg(ink.raised))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon(
                                if current || expanded {
                                    IconName::FolderOpen
                                } else {
                                    IconName::Folder
                                },
                                16.,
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
        entry_context_menu(row, path, EntryKind::Directory, cx)
    }

    fn asset_row(&self, index: usize, show_time: bool, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let entry = self.browser.visible_row(index).unwrap();
        let path = entry.relative.clone();
        let select = path.clone();
        let kind_label = kind(entry);
        let directory = entry.kind == EntryKind::Directory;
        let file = entry.kind == EntryKind::File;
        let selected = self.browser.selected.as_ref() == Some(&path);
        let filename = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(
                entry_icon(entry.kind),
                15.,
                if selected { ink.focus } else { ink.quiet },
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
            meta(kind_label.clone()).debug_selector(|| format!("asset-kind-{index}")),
            meta(bytes(entry.bytes)),
            show_time.then(|| meta(modified(entry.modified, "%m-%d %H:%M"))),
        )
        .id(ElementId::Path(path.as_path().into()))
        .test_support()
        .role(Role::ListBoxOption)
        .aria_selected(selected)
        .aria_label(format!("{}, {}", path.display(), kind_label))
        .h(px(if self.prefs.compact { 24. } else { 28. }))
        .text_color(ink.quiet)
        .cursor_pointer()
        .when(selected, |row| row.bg(ink.selected))
        .when(!selected, |row| row.hover(move |row| row.bg(ink.raised)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |shell, _, window, cx| {
                shell.browser.select(index, select.clone());
                window.focus(&shell.list_focus, cx);
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
            if directory && event.click_count() == 2 {
                shell.navigate(path.clone(), window, cx);
            } else {
                shell.browser.select(index, path.clone());
                if file && event.click_count() == 2 {
                    shell.open_selected_text(window, cx);
                } else {
                    window.focus(&shell.list_focus, cx);
                }
                cx.notify();
            }
        }));
        entry_context_menu(row, &entry.relative, entry.kind, cx)
    }

    fn assets(
        &self,
        ink: Ink,
        wide: bool,
        show_tree_button: bool,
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
            .gap(px(3.))
            .overflow_hidden();
        for crumb in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let root = crumb.as_os_str().is_empty();
            let label = if root { project.clone() } else { name(crumb) };
            if !root {
                crumbs = crumbs.child(icon(IconName::ChevronRight, 12., ink.quiet));
            }
            crumbs = if crumb == path {
                crumbs.child(div().min_w_0().truncate().text_color(ink.text).child(label))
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
                    .min_w_0()
                    .px(px(3.)),
                )
            };
        }
        let title = if path.as_os_str().is_empty() {
            project.clone()
        } else {
            name(path)
        };
        let body = panel(ink)
            .bg(ink.canvas)
            .child(
                bar(ink)
                    .when(show_tree_button, |bar| {
                        bar.child(
                            action("reveal-tree", "Folders", cx, |shell, window, cx| {
                                shell.compact_pane = CompactPane::Tree;
                                window.focus(&shell.inspector_focus, cx);
                                cx.notify();
                            })
                            .ghost()
                            .compact()
                            .icon(IconName::PanelLeftOpen),
                        )
                    })
                    .children(path.parent().map(|parent| {
                        let target = parent.to_owned();
                        utility(
                            "parent",
                            IconName::ArrowUp,
                            "Up One Level (Backspace)",
                            cx,
                            move |shell, window, cx| shell.navigate(target.clone(), window, cx),
                        )
                    }))
                    .child(crumbs)
                    .child(utility(
                        "filter-assets",
                        IconName::Search,
                        "Filter filenames in this folder (Ctrl+F)",
                        cx,
                        |shell, window, cx| shell.focus_asset_filter(window, cx),
                    ))
                    .child(utility(
                        "refresh",
                        IconName::RefreshCw,
                        "Refresh",
                        cx,
                        |shell, _, cx| shell.refresh(cx),
                    ))
                    .when(!wide || self.hide_inspector, |bar| {
                        bar.child(utility(
                            "properties",
                            IconName::PanelRightOpen,
                            "Properties",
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
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.))
                    .flex_none()
                    .px(px(17.))
                    .pt(px(18.))
                    .pb(px(14.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(23.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(
                        self.browser.folders.get(path),
                        |row, directory| match directory {
                            Directory::Ready(entries) => row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(ink.quiet)
                                    .child(self.asset_count(entries.len())),
                            ),
                            _ => row,
                        },
                    ),
            )
            .when_some(self.asset_filter.as_ref(), |body, filter| {
                body.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .px(px(14.))
                        .pb_2()
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.close_asset_filter(window, cx)
                        }))
                        .child(
                            Input::new(&filter.input)
                                .id("asset-filter-input")
                                .aria_label("Filter filenames in this folder")
                                .small()
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(utility(
                            "close-filter",
                            IconName::Close,
                            "Clear and close filter (Esc)",
                            cx,
                            |shell, window, cx| shell.close_asset_filter(window, cx),
                        )),
                )
            });
        let header = table_row(
            sort_header(self, "Name", "sort-name", SortColumn::Name, cx)
                .flex_1()
                .min_w_0()
                .overflow_hidden(),
            sort_header(self, "Type", "sort-type", SortColumn::Type, cx)
                .w(px(51.))
                .flex_none()
                .debug_selector(|| "header-kind".into()),
            sort_header(self, "Size", "sort-size", SortColumn::Size, cx)
                .w(px(76.))
                .flex_none()
                .justify_end(),
            show_time.then(|| {
                sort_header(self, "Modified", "sort-modified", SortColumn::Modified, cx)
                    .w(px(106.))
                    .flex_none()
                    .justify_end()
            }),
        )
        .h(px(34.))
        .py(px(8.))
        .flex_none()
        .border_y_1()
        .border_color(ink.line)
        .bg(ink.panel)
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(ink.quiet);
        let contents = match self.browser.folders.get(path) {
            Some(Directory::Ready(_)) if self.browser.visible_len() > 0 => {
                let list = uniform_list(
                    "assets",
                    self.browser.visible_len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| shell.asset_row(index, show_time, ink, cx))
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
            Some(Directory::Ready(entries)) => {
                div()
                    .child(header)
                    .child(
                        div()
                            .p_4()
                            .text_color(ink.quiet)
                            .child(if entries.is_empty() {
                                "This folder is empty."
                            } else {
                                "No filenames match this filter."
                            }),
                    )
            }
            Some(Directory::Failed(error)) => div()
                .p_4()
                .child(
                    div()
                        .id("folder-error")
                        .role(Role::Alert)
                        .child(error.clone()),
                )
                .child(action("retry", "Retry", cx, |shell, _, cx| {
                    shell.refresh(cx)
                })),
            _ => div().p_4().child("Loading folder…"),
        };
        let owner = cx.entity();
        body.child(
            div()
                .id("asset-focus")
                .test_support()
                .role(Role::ListBox)
                .aria_label("Assets")
                .track_focus(&self.list_focus)
                .tab_stop(true)
                .flex_1()
                .min_h_0()
                .border_2()
                .border_color(ink.canvas)
                .focus_visible(move |style| style.border_color(ink.focus))
                .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" if shell.asset_filter.is_some() => {
                            shell.close_asset_filter(window, cx);
                        }
                        "up" | "down" => {
                            if let Some(index) = shell.browser.step(event.keystroke.key == "down") {
                                shell
                                    .list_scroll
                                    .scroll_to_item(index, ScrollStrategy::Nearest);
                            }
                        }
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
                            if let Some(entry) = shell.browser.selection() {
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
                    menu.item(
                        PopupMenuItem::new("Refresh").on_click(
                            window.listener_for(&owner, |shell, _, _, cx| shell.refresh(cx)),
                        ),
                    )
                }),
        )
    }

    fn checksum_field(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let state = &self.browser.checksum;
        let mut header = div().flex().items_center().justify_between().gap_1().child(
            div()
                .text_size(px(12.))
                .text_color(ink.quiet)
                .child("SHA-256"),
        );
        if matches!(state, Checksum::Calculating(_)) {
            header = header.child(
                action("cancel-sha256", "Cancel", cx, |shell, _, cx| {
                    shell.browser.checksum = Checksum::Idle;
                    cx.notify();
                })
                .compact()
                .ghost()
                .accessibility_label("Cancel SHA-256 calculation"),
            );
        } else {
            let label = match state {
                Checksum::Ready(_) => "Recalculate",
                Checksum::Failed(_) => "Retry",
                _ => "Calculate",
            };
            header = header.child(
                action("calculate-sha256", label, cx, |shell, _, cx| {
                    shell.calculate_sha256(cx)
                })
                .compact()
                .ghost()
                .accessibility_label(format!("{label} SHA-256")),
            );
        }
        let field = div().flex().flex_col().gap_1().child(header);
        match state {
            Checksum::Idle => field,
            Checksum::Calculating(_) => field.child(
                div()
                    .id("sha256-status")
                    .role(Role::Status)
                    .child("Calculating…"),
            ),
            Checksum::Failed(reason) => field.child(
                div()
                    .id("sha256-error")
                    .test_support()
                    .role(Role::Alert)
                    .child(reason.clone()),
            ),
            Checksum::Ready(digest) => {
                // Space the hex digits for visual comparison and wrapping in a narrow inspector.
                let grouped = (0..digest.len())
                    .step_by(8)
                    .map(|start| &digest[start..start + 8])
                    .collect::<Vec<_>>()
                    .join(" ");
                field
                    .child(
                        meta(grouped.clone())
                            .id("sha256-digest")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(grouped)
                            .whitespace_normal(),
                    )
                    .child(
                        div().child(
                            action("copy-sha256", "Copy SHA-256", cx, |shell, _, cx| {
                                if let Checksum::Ready(value) = &shell.browser.checksum {
                                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                                }
                            })
                            .compact()
                            .ghost()
                            .icon(IconName::Copy),
                        ),
                    )
            }
        }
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
        let kind_label = match entry {
            Some(e) if e.kind == EntryKind::File && e.relative.extension().is_some() => {
                format!("{} file", kind(e))
            }
            Some(e) => kind(e),
            None => "Folder".into(),
        };
        let field = |label: &'static str, value: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(ink.quiet)
                        .child(label),
                )
                .child(meta(value).min_w_0().text_right())
        };
        let section = || {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .border_t_1()
                .border_color(ink.line)
                .pt(px(14.))
        };
        panel(ink)
            .child(
                bar(ink)
                    .child(icon(IconName::Settings2, 15., ink.quiet))
                    .child(div().flex_1().child("Properties"))
                    .child(utility(
                        "copy-relative",
                        IconName::Copy,
                        "Copy Relative Path",
                        cx,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        },
                    ))
                    .child(
                        utility(
                            "hide-inspector",
                            IconName::PanelRightClose,
                            if wide {
                                "Hide Properties"
                            } else {
                                "Back to Assets"
                            },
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
                    .px(px(16.))
                    .py(px(20.))
                    .gap(px(19.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_start()
                            .gap(px(10.))
                            .child(
                                div()
                                    .w(px(34.))
                                    .h(px(36.))
                                    .flex_none()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(ink.line)
                                    .bg(ink.raised)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(entry_icon(entry_kind), 19., ink.text)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(ink.quiet)
                                            .child(kind_label),
                                    ),
                            ),
                    )
                    .child(
                        section()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink.quiet)
                                    .child("Project-relative path"),
                            )
                            .child(
                                meta(relative)
                                    .debug_selector(|| "inspector-relative".into())
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal(),
                            ),
                    )
                    .when_some(entry, |body, entry| {
                        body.child(
                            section()
                                .gap(px(10.))
                                .when(entry.kind == EntryKind::File, |rows| {
                                    rows.when_some(entry.relative.extension(), |rows, ext| {
                                        rows.child(field(
                                            "Extension",
                                            format!(".{}", ext.to_string_lossy()),
                                        ))
                                    })
                                    .child(field("Size", bytes(entry.bytes)))
                                    .child(field(
                                        "Bytes",
                                        entry
                                            .bytes
                                            .map(|n| format!("{n} B"))
                                            .unwrap_or_else(|| "—".into()),
                                    ))
                                })
                                .child(field(
                                    "Modified",
                                    modified(entry.modified, "%Y-%m-%d %H:%M UTC"),
                                ))
                                .children(entry.metadata_error.as_ref().map(|err| {
                                    div().child(format!("Couldn’t read properties: {err}"))
                                }))
                                .when(entry.kind == EntryKind::File, |rows| {
                                    rows.child(self.checksum_field(ink, cx))
                                }),
                        )
                        .when(entry.kind == EntryKind::File, |body| {
                            body.child(
                                div().child(
                                    action("open-text", "Open as Text", cx, |shell, window, cx| {
                                        shell.open_selected_text(window, cx)
                                    })
                                    .ghost()
                                    .compact()
                                    .icon(IconName::FileText)
                                    .text_color(ink.focus),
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
                    .child(icon(IconName::PanelLeft, 15., ink.quiet))
                    .child(div().flex_1().child("Project Folders"))
                    .when(narrow, |head| {
                        head.child(
                            action("hide-tree", "Back to Assets", cx, |shell, window, cx| {
                                shell.compact_pane = CompactPane::Content;
                                window.focus(&shell.list_focus, cx);
                                cx.notify();
                            })
                            .ghost()
                            .compact()
                            .track_focus(&self.inspector_focus),
                        )
                    })
                    .child(utility(
                        "close-project",
                        IconName::Close,
                        "Close Project",
                        cx,
                        |shell, _, cx| shell.close(cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .py(px(10.))
                    .child(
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

    pub fn workspace(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let width = f32::from(window.viewport_size().width);
        let ink = Ink::new(self.prefs.dark, cx);
        let Some(game) = self.selected_game else {
            return self.home(width, ink, cx).into_any_element();
        };
        if self.project.is_none() {
            return div()
                .flex()
                .flex_col()
                .px(px(36.))
                .pt(px((width * 0.07).clamp(30., 80.)))
                .pb(px(36.))
                .child(
                    div()
                        .text_size(px(32.))
                        .line_height(px(40.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(game.label()),
                )
                .child(
                    div()
                        .mt_2()
                        .text_color(ink.quiet)
                        .child("Create a project for this game or open an existing project."),
                )
                .child(div().mt_6().child(self.project_actions(cx)))
                .into_any_element();
        }
        let wide = width >= INSPECTOR_BREAK;
        if !wide && self.compact_pane == CompactPane::Inspector {
            return self.inspector(ink, false, cx).into_any_element();
        }
        let tree = width >= TREE_BREAK;
        if !tree && self.compact_pane == CompactPane::Tree {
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
                    .child(if self.show_editor {
                        "Text Editor"
                    } else {
                        "Assets"
                    })
                    .child(
                        action(
                            "switch-surface",
                            if self.show_editor {
                                "Back to Assets"
                            } else {
                                "Back to Editor"
                            },
                            cx,
                            |shell, window, cx| shell.toggle_editor(window, cx),
                        )
                        .compact(),
                    ),
            );
        }
        let content = match (&self.editor, self.show_editor) {
            (Some(editor), true) => editor.clone().into_any_element(),
            _ => self
                .assets(ink, wide, !tree, show_time, cx)
                .into_any_element(),
        };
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
        let (handle, shell) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Point::default(),
                    size(px(660.), px(440.)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| {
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
            })
            .unwrap()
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
        let (handle, shell) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Point::default(),
                    size(px(1050.), px(480.)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| {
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
            })
            .unwrap()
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
