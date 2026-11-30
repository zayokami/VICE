use crate::{
    browser::{Directory, TreeRow, TreeRowKind},
    shell::Shell,
    views::action,
};
use chrono::{DateTime, Utc};
use gpui_kit::{
    component::{
        ActiveTheme,
        button::ButtonVariants,
        menu::{ContextMenuExt, PopupMenuItem},
        resizable::{h_resizable, resizable_panel},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{path::Path, time::SystemTime};
use vice_core::{Entry, EntryKind};

const MONO: &str = "Cascadia Mono";
const TREE_BREAK: f32 = 760.;
const INSPECTOR_BREAK: f32 = 960.;

#[derive(Clone, Copy)]
struct Ink {
    canvas: Hsla,
    panel: Hsla,
    text: Hsla,
    quiet: Hsla,
    line: Hsla,
    selected: Hsla,
    focus: Hsla,
}

impl Ink {
    fn new(dark: bool, cx: &App) -> Self {
        if dark {
            Self {
                canvas: rgb(0x17191d).into(),
                panel: rgb(0x1c1f24).into(),
                text: rgb(0xe7e9ed).into(),
                quiet: rgb(0xa8afb9).into(),
                line: rgb(0x343941).into(),
                selected: rgb(0x29394c).into(),
                focus: rgb(0x8db5e8).into(),
            }
        } else {
            let theme = cx.theme();
            Self {
                canvas: theme.background,
                panel: theme.secondary,
                text: theme.foreground,
                quiet: theme.muted_foreground,
                line: theme.border,
                selected: theme.accent,
                focus: rgb(0x24578a).into(),
            }
        }
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
fn kind(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Directory => "目录".into(),
        EntryKind::Link => "链接".into(),
        EntryKind::Unavailable => "未知".into(),
        EntryKind::File => entry
            .relative
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_uppercase())
            .unwrap_or_else(|| "文件".into()),
    }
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
fn modified(value: Option<SystemTime>) -> String {
    value
        .map(|value| {
            DateTime::<Utc>::from(value)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
fn panel(ink: Ink) -> Div {
    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(ink.panel)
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
        .h(px(38.))
        .flex_none()
        .px_2()
        .border_b_1()
        .border_color(ink.line)
}
fn meta(value: String) -> Div {
    static FALLBACKS: std::sync::LazyLock<FontFallbacks> = std::sync::LazyLock::new(|| {
        FontFallbacks::from_fonts(vec!["Consolas".into(), "Microsoft YaHei UI".into()])
    });
    div()
        .font(Font {
            fallbacks: Some(FALLBACKS.clone()),
            ..font(MONO)
        })
        .text_size(px(12.))
        .line_height(px(18.))
        .child(value)
}

impl Shell {
    pub fn scope(&self) -> String {
        match self.browser.folders.get(&self.browser.current) {
            Some(Directory::Ready(rows)) => format!(
                "当前目录 · {} 项，已选 {} 项",
                rows.len(),
                usize::from(self.browser.selected.is_some())
            ),
            Some(Directory::Failed(_)) => "当前目录 · 读取失败".into(),
            _ => "当前目录 · 读取中…".into(),
        }
    }

    fn set_tree_expanded(&mut self, path: &Path, expanded: bool, cx: &mut Context<Self>) {
        self.browser.set_expanded(path, expanded);
        if expanded {
            self.expand(path.to_owned(), cx);
        }
        cx.notify();
    }

    fn directory_row(&self, item: &TreeRow, cx: &Context<Self>) -> Div {
        let path = item.path.as_path();
        let row = div()
            .flex()
            .items_center()
            .h(px(if self.prefs.compact { 24. } else { 28. }))
            .pl(px(4. + item.depth.min(10) as f32 * 12.))
            .overflow_hidden();
        match item.kind {
            TreeRowKind::Loading => return row.child("正在读取目录…"),
            TreeRowKind::Retry => {
                let retry = path.to_owned();
                return row.child(
                    action(
                        SharedString::from(format!("retry-dir:{}", path.display())),
                        "读取失败 · 重试",
                        cx,
                        move |shell, _, cx| {
                            shell.browser.folders.remove(&retry);
                            shell.expand(retry.clone(), cx);
                        },
                    )
                    .compact(),
                );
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
        let toggle = action(
            SharedString::from(format!("fold:{}", path.display())),
            if expanded { "▾" } else { "▸" },
            cx,
            move |shell, _, cx| {
                let expanded = !shell.browser.expanded.contains(&target);
                shell.set_tree_expanded(&target, expanded, cx);
            },
        )
        .compact()
        .ghost()
        .aria_expanded(expanded)
        .accessibility_label(format!("展开或折叠 {label}"));
        let keyboard_folder = folder.clone();
        row.on_key_down(cx.listener(move |shell, event: &KeyDownEvent, _, cx| {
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
            action(key, label, cx, move |shell, window, cx| {
                shell.navigate(folder.clone(), window, cx)
            })
            .compact()
            .ghost()
            .toggled(self.browser.current == path),
        )
    }

    fn asset_row(&self, index: usize, show_time: bool, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let entry = &self.browser.rows()[index];
        let path = entry.relative.clone();
        let copy = path.display().to_string();
        let kind_label = kind(entry);
        let directory = entry.kind == EntryKind::Directory;
        let selected = self.browser.selected.as_ref() == Some(&path);
        div()
            .id(("asset", index))
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .aria_label(format!("{}，{}", path.display(), kind_label))
            .h(px(if self.prefs.compact { 24. } else { 28. }))
            .flex()
            .items_center()
            .px_2()
            .gap_2()
            .cursor_pointer()
            .when(selected, |row| {
                row.bg(ink.selected).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!selected, |row| row.hover(move |row| row.bg(ink.panel)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_ellipsis_middle()
                    .child(name(&path)),
            )
            .child(meta(kind_label).w(px(54.)).truncate().text_color(ink.quiet))
            .child(
                meta(bytes(entry.bytes))
                    .w(px(76.))
                    .text_right()
                    .text_color(ink.quiet),
            )
            .when(show_time, |row| {
                row.child(
                    meta(modified(entry.modified))
                        .w(px(132.))
                        .text_right()
                        .text_color(ink.quiet),
                )
            })
            .on_click(cx.listener(move |shell, event: &ClickEvent, window, cx| {
                if directory && event.click_count() == 2 {
                    shell.navigate(path.clone(), window, cx);
                } else {
                    shell.browser.select(index, path.clone());
                    window.focus(&shell.list_focus, cx);
                    cx.notify();
                }
            }))
            .context_menu(move |menu, _, _| {
                let copy = copy.clone();
                menu.item(
                    PopupMenuItem::new("复制相对路径").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    }),
                )
            })
            .into_any_element()
    }

    fn assets(&self, ink: Ink, wide: bool, show_time: bool, cx: &Context<Self>) -> Div {
        let path = &self.browser.current;
        let project = &self.project.as_ref().unwrap().name;
        let location = if path.as_os_str().is_empty() {
            project.clone()
        } else {
            format!("{project}  /  {}", path.display())
        };
        let parent = path.parent().map(Path::to_owned);
        let body = panel(ink).bg(ink.canvas).child(
            bar(ink)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .overflow_hidden()
                        .children(parent.map(|parent| {
                            action("parent", "上级", cx, move |shell, window, cx| {
                                shell.navigate(parent.clone(), window, cx)
                            })
                            .ghost()
                            .compact()
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .text_ellipsis_start()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(location),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_1()
                        .child(
                            action("refresh", "刷新", cx, |shell, _, cx| shell.refresh(cx))
                                .compact()
                                .ghost(),
                        )
                        .when(!wide || self.hide_inspector, |bar| {
                            bar.child(
                                action("properties", "属性", cx, move |shell, window, cx| {
                                    if wide {
                                        shell.hide_inspector = false;
                                    } else {
                                        shell.narrow_inspector = true;
                                    }
                                    window.focus(&shell.inspector_focus, cx);
                                    cx.notify();
                                })
                                .compact(),
                            )
                        }),
                ),
        );
        let contents = match self.browser.folders.get(path) {
            Some(Directory::Ready(entries)) if !entries.is_empty() => {
                let header = div()
                    .h(px(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .border_b_1()
                    .border_color(ink.line)
                    .text_size(px(12.))
                    .text_color(ink.quiet)
                    .child(div().flex_1().child("名称"))
                    .child(div().w(px(54.)).child("类型"))
                    .child(div().w(px(76.)).text_right().child("大小"))
                    .when(show_time, |row| {
                        row.child(div().w(px(132.)).text_right().child("修改时间 · UTC"))
                    });
                let list = uniform_list(
                    "assets",
                    entries.len(),
                    cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| shell.asset_row(index, show_time, ink, cx))
                            .collect()
                    }),
                )
                .track_scroll(&self.list_scroll)
                .size_full();
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(header)
                    .child(list)
            }
            Some(Directory::Ready(_)) => div().p_4().child("此目录为空"),
            Some(Directory::Failed(error)) => div()
                .p_4()
                .child(format!("无法读取目录：{error}"))
                .child(action("retry", "重试", cx, |shell, _, cx| {
                    shell.refresh(cx)
                })),
            _ => div().p_4().child("正在读取目录…"),
        };
        body.child(
            div()
                .id("asset-focus")
                .role(Role::ListBox)
                .aria_label("资产清单")
                .track_focus(&self.list_focus)
                .tab_stop(true)
                .flex_1()
                .min_h_0()
                .border_2()
                .border_color(ink.canvas)
                .focus_visible(move |style| style.border_color(ink.focus))
                .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "up" | "down" => {
                            if let Some(index) = shell.browser.step(event.keystroke.key == "down") {
                                shell
                                    .list_scroll
                                    .scroll_to_item(index, ScrollStrategy::Nearest);
                            }
                        }
                        "enter" => {
                            if let Some(entry) = shell.browser.selection()
                                && entry.kind == EntryKind::Directory
                            {
                                shell.navigate(entry.relative.clone(), window, cx);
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
                .child(contents),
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
        let relative = if path.as_os_str().is_empty() {
            ".".into()
        } else {
            path.display().to_string()
        };
        let copy = relative.clone();
        let field = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_size(px(12.)).text_color(ink.quiet).child(label))
                .child(meta(value))
        };
        panel(ink)
            .child(
                bar(ink).child("属性").child(
                    action(
                        "hide-inspector",
                        if wide { "收起" } else { "返回清单" },
                        cx,
                        move |shell, window, cx| {
                            if wide {
                                shell.hide_inspector = true;
                            }
                            shell.narrow_inspector = false;
                            window.focus(&shell.list_focus, cx);
                            cx.notify();
                        },
                    )
                    .track_focus(&self.inspector_focus)
                    .compact()
                    .ghost(),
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
                    .p_3()
                    .gap_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(field(
                        "类型",
                        entry.map(kind).unwrap_or_else(|| "目录".into()),
                    ))
                    .child(field("项目相对路径", relative))
                    .child(
                        div().child(
                            action(
                                "copy-relative",
                                "复制相对路径",
                                cx,
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                },
                            )
                            .compact(),
                        ),
                    )
                    .when_some(entry, |body, entry| {
                        body.when(entry.kind == EntryKind::File, |body| {
                            body.child(field(
                                "大小",
                                entry
                                    .bytes
                                    .map(|bytes| format!("{bytes} B"))
                                    .unwrap_or_else(|| "—".into()),
                            ))
                        })
                        .child(field("修改时间 · UTC", modified(entry.modified)))
                        .children(
                            entry
                                .metadata_error
                                .as_ref()
                                .map(|err| div().child(format!("属性读取失败：{err}"))),
                        )
                    }),
            )
    }

    pub fn workspace(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        if self.project.is_none() {
            return div()
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child("工作区")
                .child("打开或创建项目以浏览本地资源。")
                .child(self.project_actions(cx))
                .into_any_element();
        }
        let width = f32::from(window.viewport_size().width);
        let ink = Ink::new(self.prefs.dark, cx);
        let wide = width >= INSPECTOR_BREAK;
        if !wide && self.narrow_inspector {
            return self.inspector(ink, false, cx).into_any_element();
        }
        let tree = width >= TREE_BREAK;
        let inspect = wide && !self.hide_inspector;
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
            let rows = self.browser.tree_rows();
            let pane = panel(ink)
                .child(
                    bar(ink).child("项目目录").child(
                        action("close-project", "关闭项目", cx, |shell, _, cx| {
                            shell.close(cx)
                        })
                        .ghost()
                        .compact(),
                    ),
                )
                .child(
                    uniform_list(
                        "folder-tree",
                        rows.len(),
                        cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|index| shell.directory_row(&rows[index], cx))
                                .collect()
                        }),
                    )
                    .flex_1()
                    .min_h_0(),
                );
            group = group.child(
                resizable_panel()
                    .size(px(tree_width))
                    .size_range(
                        px(180.)..px((width - 420. - if inspect { 220. } else { 0. }).min(480.)),
                    )
                    .fixed()
                    .child(pane),
            );
        }
        let show_time = width - tree_width - inspector_width >= 520.;
        group = group.child(
            resizable_panel()
                .size_range(px(420.)..px(10000.))
                .child(self.assets(ink, wide, show_time, cx)),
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
    use std::{fs, path::Path};
    use vice_core::{Project, SettingsStore};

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
        let (handle, _) = cx.update(|cx| {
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
            window.scroll("fold:assets", ScrollDelta::Pixels(point(px(0.), px(-4000.))), cx);
            assert!(window.find("fold:dir-63").visible());
        })
        .unwrap();
    }
}
