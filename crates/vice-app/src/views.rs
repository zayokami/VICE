use crate::{
    FilterAssets, NewProject, OpenProject,
    shell::{Feedback, Page, Recovery, Shell},
    style::{Ink, apply_theme, meta_font, ui_font},
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, TitleBar,
        button::{Button, ButtonVariants},
        radio::RadioGroup,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::path::Path;
use vice_core::Game;

const FOLDER: &str = "icons/folder.svg";
const OPEN: &str = "icons/folder-open.svg";
const NEXT: &str = "icons/chevron-right.svg";

fn icon(path: &'static str, size: f32) -> Icon {
    Icon::default().path(path).with_size(px(size))
}

fn metadata(path: &Path, ink: Ink) -> Div {
    div()
        .font(meta_font())
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(ink.quiet)
        .child(path.display().to_string())
}

fn section_title(label: &str, size: f32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.25).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.to_owned())
}

#[unsafe(export_name = "KMFDM better than the best")]
fn divider(ink: Ink) -> Div {
    div().flex_none().w(px(1.)).h(px(17.)).bg(ink.line)
}

pub(crate) fn action(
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
    fn can_navigate_to(&self, page: Page) -> bool {
        page != Page::Workspace || self.selected_game.is_some()
    }

    fn navigate_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate_to(page) {
            return;
        }
        self.page = page;
        self.navigation_epoch += 1;
        self.focus_workspace(window, cx);
        cx.notify();
    }

    fn focus_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Workspace {
            return;
        }
        if self.project.is_none() {
            window.focus(&self.focus, cx);
            return;
        }
        self.compact_pane = crate::shell::CompactPane::Content;
        if self.show_editor
            && let Some(editor) = &self.editor
        {
            editor.update(cx, |editor, cx| editor.focus_active(window, cx));
        } else {
            window.focus(&self.list_focus, cx);
        }
    }

    fn navigation(&self, width: f32, ink: Ink, cx: &Context<Self>) -> TitleBar {
        let mut bar = div()
            .flex()
            .items_center()
            .h_full()
            .flex_1()
            .min_w_0()
            .pr(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .mr(px(12.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .with_size(px(20.))
                            .text_color(ink.text),
                    )
                    .child("VICE"),
            )
            .child(divider(ink))
            .child(div().w(px(12.)));
        for (page, label) in [
            (Page::Home, "Home"),
            (Page::Workspace, "Workspace"),
            (Page::Projects, "Projects"),
        ] {
            let selected = self.page == page;
            let enabled = self.can_navigate_to(page);
            let inset = px(if width < 760. { 10. } else { 13. });
            let button = action(label, label, cx, move |shell, window, cx| {
                shell.navigate_to(page, window, cx)
            })
            .ghost()
            .disabled(!enabled)
            // Exclude the button from the Kit title bar's native caption hit test.
            .occlude()
            .rounded(px(0.))
            .h_full()
            .px(inset)
            .when(enabled, |b| {
                b.text_color(if selected { ink.text } else { ink.quiet })
            })
            .when(selected, |b| b.font_weight(FontWeight::SEMIBOLD));
            bar = bar.child(div().h_full().mr(px(3.)).relative().child(button).when(
                selected,
                |tab| {
                    tab.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left(inset)
                            .right(inset)
                            .h(px(2.))
                            .bg(ink.focus),
                    )
                },
            ));
        }
        let bar = bar
            .child(
                div()
                    .id("title-bar-drag")
                    .test_support()
                    .flex_1()
                    .min_w(px(32.))
                    .h_full(),
            )
            .when(width >= 960., |bar| {
                bar.children(self.project.as_ref().map(|project| {
                    div()
                        .flex()
                        .min_w_0()
                        .max_w(px(280.))
                        .items_center()
                        .gap(px(7.))
                        .mr(px(12.))
                        .text_size(px(12.))
                        .text_color(ink.quiet)
                        .child(icon(FOLDER, 16.))
                        .child(div().truncate().child(project.name.clone()))
                }))
            })
            .when(
                width < 760. && self.page == Page::Workspace && self.project.is_some(),
                |bar| {
                    bar.child(
                        Button::new("close-narrow")
                            .icon(Icon::new(IconName::FolderClosed).with_size(px(16.)))
                            .accessibility_label("Close Project")
                            .tooltip("Close Project")
                            .tab_stop(true)
                            .ghost()
                            .occlude()
                            .size(px(28.))
                            .mr_2()
                            .on_click(cx.listener(|shell, _, _, cx| shell.close(cx))),
                    )
                },
            )
            .child(divider(ink))
            .child(
                Button::new("Settings")
                    .accessibility_label("Settings")
                    .tooltip("Settings")
                    .tab_stop(true)
                    .ghost()
                    .occlude()
                    .icon(Icon::new(IconName::Settings).with_size(px(16.)))
                    .size(px(28.))
                    .ml(px(12.))
                    .text_color(if self.page == Page::Settings {
                        ink.text
                    } else {
                        ink.quiet
                    })
                    .toggled(self.page == Page::Settings)
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.navigate_to(Page::Settings, window, cx)
                    })),
            );
        TitleBar::new()
            .h(px(44.))
            .bg(ink.chrome)
            .border_color(ink.line)
            // Windows sends WM_CLOSE. The Kit's client-side close fallback needs the same guard.
            .on_close_window(cx.listener(|shell, _, window, cx| {
                if shell.confirm_window_close(window, cx) {
                    window.remove_window();
                }
            }))
            .child(bar)
    }

    pub(crate) fn project_actions(&self, cx: &Context<Self>) -> Div {
        let starting = self.page == Page::Workspace && self.project.is_none();
        let home = self.page == Page::Home;
        let open = action("open", "Open Project", cx, |shell, _, cx| {
            shell.pick(false, cx)
        })
        .icon(icon(OPEN, 16.))
        .h(px(34.))
        .px_3()
        .tooltip("Open a project file · Ctrl+O")
        .when(home, |b| b.ghost())
        .when(starting, |b| {
            b.child(div().ml_1().text_size(px(12.)).child("Ctrl+O"))
        });
        let new = action("new", "New Project", cx, |shell, _, cx| {
            shell.pick(true, cx)
        })
        .icon(icon("icons/plus.svg", 16.))
        .h(px(34.))
        .px_3()
        .tooltip("Create a project in a new folder · Ctrl+Shift+N")
        .when(starting, |b| {
            b.primary()
                .child(div().ml_1().text_size(px(12.)).child("Ctrl+Shift+N"))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .when_some(self.project.as_ref().filter(|_| home), |row, project| {
                row.child(
                    action("resume", "Resume Project", cx, |shell, window, cx| {
                        shell.navigate_to(Page::Workspace, window, cx)
                    })
                    .h(px(34.))
                    .px_3()
                    .tooltip(format!("Resume {}", project.name))
                    .child(icon(NEXT, 16.)),
                )
            })
            .when(!home, |row| row.child(new))
            .child(open)
    }

    fn recent_projects(&self, home: bool, ink: Ink, cx: &Context<Self>) -> Div {
        let mut list = div().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mb(px(10.))
                .pr(px(if home { 46. } else { 100. }))
                .child(section_title("Recent Projects", 16.))
                .when(!self.history.is_empty(), |head| {
                    head.child(
                        div()
                            .text_size(px(12.))
                            .text_color(ink.quiet)
                            .child("Last action"),
                    )
                }),
        );
        if self.history.is_empty() {
            return list.child(
                div()
                    .py_3()
                    .border_t_1()
                    .border_color(ink.line)
                    .text_color(ink.quiet)
                    .child("No recent projects"),
            );
        }
        for (index, recent) in self
            .history
            .iter()
            .take(if home { 5 } else { 16 })
            .enumerate()
        {
            let manifest = recent.path.clone();
            let directory = recent.path.parent().unwrap_or(&recent.path);
            let item = Button::new(("recent", index))
                .ghost()
                .rounded(px(0.))
                .tab_stop(true)
                .flex_1()
                .min_w_0()
                .h(px(63.))
                .px(px(14.))
                .accessibility_label(format!("Open {}", recent.name))
                .tooltip(recent.path.display().to_string())
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(icon(FOLDER, 18.).text_color(ink.quiet))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .when(home, |column| column.text_left())
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(recent.name.clone()),
                                )
                                .child(metadata(directory, ink).truncate()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(ink.quiet)
                                .child(if recent.created { "Created" } else { "Opened" }),
                        )
                        .child(icon(NEXT, 16.).text_color(ink.quiet)),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    if shell
                        .project
                        .as_ref()
                        .is_some_and(|p| p.manifest_path == manifest)
                    {
                        shell.navigate_to(Page::Workspace, window, cx);
                    } else {
                        shell.load(manifest.clone(), None, cx);
                    }
                }));
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .bg(ink.panel)
                    .border_t_1()
                    .border_color(ink.line)
                    .child(item)
                    .when(!home, |row| {
                        row.child(
                            action(("forget", index), "Remove", cx, move |shell, _, cx| {
                                shell.forget(index, cx)
                            })
                            .compact()
                            .ghost()
                            .mr_2()
                            .tooltip("Remove from recent projects. Project files stay on disk."),
                        )
                    }),
            );
        }
        list.border_b_1().border_color(ink.line)
    }

    pub(crate) fn home(&self, width: f32, ink: Ink, cx: &Context<Self>) -> Div {
        let left_inset = 36.;
        let right_inset = 24.;
        let choices = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(Game::ALL.map(|game| {
                let id = match game {
                    Game::GtaIv => "game-gta-iv",
                    Game::Rdr => "game-rdr",
                    Game::MaxPayne3 => "game-max-payne-3",
                    Game::GtaVLegacy => "game-gta-v-legacy",
                    Game::GtaVEnhanced => "game-gta-v-enhanced",
                    Game::Rdr2 => "game-rdr-2",
                    Game::GtaVi => "game-gta-vi",
                    Game::Generic => "game-generic",
                };
                let label = match game.note() {
                    Some(note) => format!("{}, {note}", game.label()),
                    None => game.label().to_owned(),
                };
                Button::new(id)
                    .accessibility_label(label)
                    .tab_stop(true)
                    .toggled(self.selected_game == Some(game))
                    .w(px(286.))
                    .h(px(52.))
                    .px_3()
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .text_left()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(game.label()),
                                    )
                                    .children(game.note().map(|note| {
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .line_height(px(18.))
                                            .text_color(ink.quiet)
                                            .child(note)
                                    })),
                            )
                            .child(icon(NEXT, 15.).text_color(ink.quiet).flex_none()),
                    )
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.select_game(game, cx);
                        shell.focus_workspace(window, cx);
                    }))
            }));
        div()
            .w_full()
            .max_w(px(880. + left_inset + right_inset))
            .flex()
            .flex_col()
            .text_left()
            .pl(px(left_inset))
            .pr(px(right_inset))
            .pt(px((width * 0.07).clamp(30., 80.)))
            .pb(px(36.))
            .child(section_title("Select a game", 32.))
            .child(choices.mt_4())
            .child(div().mt_4().child(self.project_actions(cx)))
            .when(!self.history.is_empty(), |body| {
                body.child(div().mt(px(48.)).child(self.recent_projects(true, ink, cx)))
            })
    }

    fn projects(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let mut body = div().child(section_title("Projects", 24.));
        if let Some(project) = &self.project {
            body = body.child(
                preference_row(
                    div()
                        .flex()
                        .flex_col()
                        .child(project.name.clone())
                        .child(metadata(&project.root, ink)),
                    action(
                        "project-workspace",
                        "Open Workspace",
                        cx,
                        |shell, window, cx| shell.navigate_to(Page::Workspace, window, cx),
                    ),
                    ink,
                )
                .mt_6(),
            );
        }
        body.child(div().mt_6().child(self.project_actions(cx)))
            .child(div().mt_6().child(self.recent_projects(false, ink, cx)))
    }

    fn settings(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let theme = RadioGroup::horizontal("theme")
            .flex_none()
            .child("Dark")
            .child("Light")
            .selected_index(Some(usize::from(!self.prefs.dark)))
            .on_change(cx.listener(|shell, index, window, cx| {
                let dark = *index == 0;
                if shell.prefs.dark != dark {
                    shell.prefs.dark = dark;
                    apply_theme(dark, window, cx);
                    shell.save_prefs(cx);
                }
            }));
        let density = action(
            "density",
            if self.prefs.compact {
                "Compact · 24 px"
            } else {
                "Standard · 28 px"
            },
            cx,
            |shell, _, cx| {
                shell.prefs.compact = !shell.prefs.compact;
                shell.save_prefs(cx);
            },
        );
        let directory = self
            .prefs
            .default_directory
            .as_ref()
            .map(|p| metadata(p, ink))
            .unwrap_or_else(|| {
                div()
                    .text_size(px(12.))
                    .text_color(ink.quiet)
                    .child("Home folder")
            });
        div().child(section_title("Settings", 24.)).child(
            div()
                .mt_6()
                .child(preference_row("Theme", theme, ink))
                .child(preference_row("File row spacing", density, ink))
                .child(preference_row(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Default project location")
                        .child(directory),
                    action("folder", "Choose folder…", cx, |shell, _, cx| {
                        shell.pick_existing(true, cx)
                    }),
                    ink,
                ))
                .child(
                    div()
                        .py_3()
                        .border_t_1()
                        .border_color(ink.line)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("Local settings and project history")
                        .child(metadata(&self.store.0, ink)),
                ),
        )
    }

    fn error_banner(&self, ink: Ink, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let Feedback::Error { message, recovery } = &self.feedback else {
            return None;
        };
        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        match recovery {
            Recovery::OpenProject { missing } => {
                actions = actions.child(
                    action(
                        "choose-project-file",
                        "Choose Project File…",
                        cx,
                        |shell, _, cx| shell.pick(false, cx),
                    )
                    .compact(),
                );
                if let Some(path) = missing
                    && self.history.iter().any(|entry| entry.path == *path)
                {
                    let path = path.clone();
                    actions = actions.child(
                        action(
                            "remove-missing-project",
                            "Remove from Recents",
                            cx,
                            move |shell, _, cx| {
                                if let Some(index) =
                                    shell.history.iter().position(|entry| entry.path == path)
                                {
                                    shell.forget(index, cx);
                                }
                            },
                        )
                        .compact(),
                    );
                }
            }
            Recovery::CreateProject => {
                actions = actions.child(
                    action(
                        "choose-project-location",
                        "Choose Location…",
                        cx,
                        |shell, _, cx| shell.pick(true, cx),
                    )
                    .compact(),
                )
            }
            Recovery::RefreshAssets => {
                actions = actions.child(
                    action(
                        "refresh-after-error",
                        "Refresh Files",
                        cx,
                        |shell, _, cx| shell.refresh(cx),
                    )
                    .compact(),
                )
            }
            Recovery::Dismiss => {}
        }
        Some(
            div()
                .flex_none()
                .bg(ink.panel)
                .border_t_1()
                .border_color(ink.line)
                .px_3()
                .py_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .id("shell-error")
                        .role(Role::Alert)
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .border_l_2()
                        .border_color(cx.theme().danger)
                        .pl_2()
                        .child(message.clone()),
                )
                .child(
                    actions.child(
                        action("dismiss-error", "Dismiss", cx, |shell, _, cx| {
                            shell.feedback = Feedback::Idle;
                            cx.notify();
                        })
                        .compact()
                        .ghost(),
                    ),
                ),
        )
    }

    fn status_bar(&self, ink: Ink) -> Div {
        let scope = if self.page == Page::Workspace
            && let Some(project) = &self.project
        {
            let context = if self.show_editor {
                "Text Editor".to_owned()
            } else {
                self.scope()
            };
            format!("{} · {context}", project.game.label())
        } else {
            "Local workspace".to_owned()
        };
        let feedback = match &self.feedback {
            Feedback::Status(status) => *status,
            _ => self
                .project
                .as_ref()
                .map(|project| project.name.as_str())
                .unwrap_or("No project open"),
        };
        div()
            .flex_none()
            .flex()
            .min_h(px(25.))
            .items_center()
            .gap_2()
            .px_3()
            .py(px(3.))
            .border_t_1()
            .border_color(ink.line)
            .bg(ink.panel)
            .text_size(px(11.))
            .line_height(px(17.))
            .text_color(ink.quiet)
            .child(icon(OPEN, 13.))
            .child(div().flex_none().child(scope))
            .child(div().flex_1())
            .child(
                div()
                    .id("shell-feedback")
                    .role(Role::Status)
                    .min_w_0()
                    .child(feedback.to_owned()),
            )
    }
}

fn preference_row(label: impl IntoElement, control: impl IntoElement, ink: Ink) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_3()
        .border_t_1()
        .border_color(ink.line)
        .child(div().flex_1().min_w_0().child(label))
        .child(control)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        let ink = Ink::new(self.prefs.dark, cx);
        let workspace = self.page == Page::Workspace && self.project.is_some();
        let content = match self.page {
            Page::Workspace => self.workspace(window, cx),
            Page::Home => self.home(width, ink, cx).into_any_element(),
            Page::Projects | Page::Settings => div()
                .pt(px(42.))
                .pb_6()
                .px(px(((width - 720.) / 2.).max(32.)))
                .child(if self.page == Page::Projects {
                    self.projects(ink, cx)
                } else {
                    self.settings(ink, cx)
                })
                .into_any_element(),
        };
        div()
            .key_context(if workspace && !self.show_editor {
                "Vice AssetBrowser"
            } else {
                "Vice"
            })
            .track_focus(&self.focus)
            .on_action(cx.listener(|shell, _: &FilterAssets, window, cx| {
                shell.focus_asset_filter(window, cx)
            }))
            .on_action(cx.listener(|shell, _: &NewProject, _, cx| shell.pick(true, cx)))
            .on_action(cx.listener(|shell, _: &OpenProject, _, cx| shell.pick(false, cx)))
            .size_full()
            .flex()
            .flex_col()
            .font(ui_font())
            .text_size(px(13.))
            .line_height(px(20.))
            .bg(ink.canvas)
            .text_color(ink.text)
            .child(self.navigation(width, ink, cx))
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .when(workspace, |view| view.overflow_hidden())
                    .when(!workspace, |view| view.overflow_y_scroll())
                    .child(content),
            )
            .children(self.error_banner(ink, cx))
            .child(self.status_bar(ink))
    }
}
