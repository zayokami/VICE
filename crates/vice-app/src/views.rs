use crate::{
    NewProject, OpenProject,
    shell::{Page, Shell},
};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::{
    component::{
        ActiveTheme, Theme, ThemeMode,
        button::{Button, ButtonVariants},
        resizable::{h_resizable, resizable_panel},
    },
    *,
};
use std::path::{Path, PathBuf};
use vice_core::EntryKind;

fn column() -> Div {
    div().flex().flex_col().gap_2()
}
fn row() -> Div {
    div().flex().items_center().gap_2().flex_wrap()
}
fn heading(title: impl Into<SharedString>) -> Div {
    div()
        .text_xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}
fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Shell>,
    run: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .tab_stop(true)
        .on_click(cx.listener(move |shell, _, window, cx| run(shell, window, cx)))
}

impl Shell {
    fn project_actions(&self, cx: &Context<Self>) -> Div {
        row()
            .child(
                action("new", "新建项目", cx, |shell, _, cx| {
                    shell.pick(true, cx)
                })
                .primary()
                .tooltip("在新目录中创建项目 · Ctrl+Shift+N"),
            )
            .child(
                action("open", "打开项目", cx, |shell, _, cx| {
                    shell.pick(false, cx)
                })
                .tooltip("选择 vice.project.json · Ctrl+O"),
            )
    }

    fn projects(&self, cx: &Context<Self>) -> Div {
        let home = self.page == Page::Home;
        let mut body = column()
            .p_5()
            .child(heading(if home { "首页" } else { "项目" }))
            .child(self.project_actions(cx))
            .child(div().mt_4().child("最近项目"));
        if self.history.is_empty() {
            body = body.child("还没有项目记录。新建项目，或打开已有的 vice.project.json。");
        }
        for (index, recent) in self
            .history
            .iter()
            .take(if home { 5 } else { 16 })
            .enumerate()
        {
            let path = recent.path.clone();
            body = body.child(
                column()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .py_2()
                    .child(
                        row()
                            .child(
                                action(
                                    ("recent", index),
                                    recent.name.clone(),
                                    cx,
                                    move |shell, _, cx| shell.load(path.clone(), false, cx),
                                )
                                .ghost(),
                            )
                            .child(if recent.created {
                                "上次操作：创建"
                            } else {
                                "上次操作：打开"
                            })
                            .children((!home).then(|| {
                                action(
                                    ("forget", index),
                                    "移除记录",
                                    cx,
                                    move |shell, _, cx| {
                                        shell.forget(index, cx);
                                    },
                                )
                                .ghost()
                                .tooltip("仅移除本机记录，不删除项目文件")
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(recent.path.display().to_string()),
                    ),
            );
        }
        body
    }

    fn settings(&self, cx: &Context<Self>) -> Div {
        column()
            .p_5()
            .child(heading("设置"))
            .child("外观与布局")
            .child(
                row()
                    .child(action(
                        "theme",
                        if self.prefs.dark {
                            "主题：深色"
                        } else {
                            "主题：浅色"
                        },
                        cx,
                        |shell, window, cx| {
                            shell.prefs.dark = !shell.prefs.dark;
                            Theme::change(
                                if shell.prefs.dark {
                                    ThemeMode::Dark
                                } else {
                                    ThemeMode::Light
                                },
                                Some(window),
                                cx,
                            );
                            shell.save_prefs(cx);
                        },
                    ))
                    .child(action(
                        "density",
                        if self.prefs.compact {
                            "文件行距：紧凑"
                        } else {
                            "文件行距：标准"
                        },
                        cx,
                        |shell, _, cx| {
                            shell.prefs.compact = !shell.prefs.compact;
                            shell.save_prefs(cx);
                        },
                    )),
            )
            .child(div().mt_4().child("默认项目父目录"))
            .child(
                self.prefs
                    .default_directory
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "用户主目录".into()),
            )
            .child(
                row().child(action("folder", "选择目录…", cx, |shell, _, cx| {
                    shell.pick_existing(true, cx)
                })),
            )
            .child(div().mt_4().child("本机设置与最近记录"))
            .child(self.store.0.display().to_string())
    }

    fn tree_rows(&self, folder: &Path, depth: usize, rows: &mut Vec<Div>, cx: &Context<Self>) {
        let Some(entries) = self.tree.get(folder) else {
            return;
        };
        for entry in entries {
            let path = entry.relative.clone();
            let kind = entry.kind;
            let expanded = self.tree.contains_key(&path);
            let prefix = match kind {
                EntryKind::Directory if expanded => "▾ ",
                EntryKind::Directory => "▸ ",
                EntryKind::Link => "↗ ",
                EntryKind::File => "",
            };
            let label = format!("{prefix}{}", path.file_name().unwrap().to_string_lossy());
            let key = SharedString::from(format!("entry:{}", path.display()));
            let selected = self.selected.as_ref() == Some(&path);
            let mut button = action(key, label, cx, move |shell, _, cx| {
                shell.selected = Some(path.clone());
                if kind == EntryKind::Directory {
                    if shell.tree.contains_key(&path) {
                        shell.tree.retain(|item, _| !item.starts_with(&path));
                    } else {
                        shell.expand(path.clone(), cx);
                    }
                }
                cx.notify();
            })
            .ghost()
            .toggled(selected);
            if self.prefs.compact {
                button = button.compact();
            }
            let relative = entry.relative.display().to_string();
            rows.push(
                div().child(
                    div()
                        .id(SharedString::from(format!(
                            "menu:{}",
                            entry.relative.display()
                        )))
                        .pl(px((depth.min(10) * 12) as f32))
                        .child(button)
                        .context_menu(move |menu, _, _| {
                            let relative = relative.clone();
                            menu.item(PopupMenuItem::new("复制相对路径").on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        relative.clone(),
                                    ))
                                },
                            ))
                        }),
                ),
            );
            if expanded {
                self.tree_rows(&entry.relative, depth + 1, rows, cx);
            }
        }
    }

    fn workspace(&self, cx: &Context<Self>) -> AnyElement {
        let Some(project) = &self.project else {
            return column()
                .p_5()
                .child(heading("工作区"))
                .child("尚未打开项目。创建或打开项目后，即可浏览本地资源。")
                .child(self.project_actions(cx))
                .into_any_element();
        };
        let mut rows = Vec::new();
        self.tree_rows(Path::new(""), 0, &mut rows, cx);
        let selected = self.selected.clone().unwrap_or_else(PathBuf::new);
        let explorer =
            column()
                .size_full()
                .p_2()
                .child(row().child("资源浏览器").child(
                    action("refresh", "刷新", cx, |shell, _, cx| shell.refresh(cx)).compact(),
                ))
                .child(
                    column()
                        .id("tree-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(rows),
                );
        let info = column()
            .p_4()
            .child(heading(project.name.clone()))
            .child("项目目录")
            .child(project.root.display().to_string())
            .child(div().mt_4().child("当前选择"))
            .child(if selected.as_os_str().is_empty() {
                "从左侧选择文件或展开目录。".into()
            } else {
                selected.display().to_string()
            })
            .child(
                row()
                    .child(action("copy", "复制相对路径", cx, |shell, _, cx| {
                        if let Some(path) = &shell.selected {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                path.display().to_string(),
                            ));
                        }
                    }))
                    .child(action("close", "关闭项目", cx, |shell, _, cx| {
                        shell.close(cx)
                    })),
            );
        let owner = cx.weak_entity();
        h_resizable("workspace-split")
            .child(
                resizable_panel()
                    .size(px(self.prefs.explorer_width))
                    .size_range(px(180.)..px(480.))
                    .fixed()
                    .child(explorer),
            )
            .child(resizable_panel().child(info))
            .on_resize(move |state, _, cx| {
                if let Some(width) = state.read(cx).sizes().first().copied() {
                    let _ = owner.update(cx, |shell, cx| {
                        shell.prefs.explorer_width = f32::from(width).clamp(180., 480.);
                        shell.save_prefs(cx);
                    });
                }
            })
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = row()
            .flex_none()
            .px_3()
            .py_2()
            .bg(cx.theme().secondary)
            .child(div().mr_3().font_weight(FontWeight::BOLD).child("VICE"));
        for (page, label) in [
            (Page::Home, "首页"),
            (Page::Workspace, "工作区"),
            (Page::Projects, "项目"),
            (Page::Settings, "设置"),
        ] {
            nav = nav.child(
                action(label, label, cx, move |shell, _, cx| {
                    shell.page = page;
                    cx.notify();
                })
                .ghost()
                .toggled(self.page == page),
            );
        }
        let content = match self.page {
            Page::Workspace => self.workspace(cx),
            Page::Settings => self.settings(cx).into_any_element(),
            _ => self.projects(cx).into_any_element(),
        };
        let status = self
            .project
            .as_ref()
            .map(|project| project.name.as_str())
            .unwrap_or("未打开项目");
        div()
            .key_context("Vice")
            .track_focus(&self.focus)
            .on_action(cx.listener(|shell, _: &NewProject, _, cx| shell.pick(true, cx)))
            .on_action(cx.listener(|shell, _: &OpenProject, _, cx| shell.pick(false, cx)))
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(nav)
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_3()
                    .py_1()
                    .text_sm()
                    .child(if self.notice.is_empty() {
                        format!("本地工作区   /   {status}")
                    } else {
                        self.notice.clone()
                    }),
            )
    }
}
