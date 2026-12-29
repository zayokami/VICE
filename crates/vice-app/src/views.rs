use crate::{
    CommandPalette as CommandPaletteAction, FilterAssets, HashGenerator, NewProject, OpenProject,
    SearchProject, ToggleDebugMenu, ToggleUiDebug,
    i18n::{self, Language, t, tf},
    mods::{InstalledKind, InstalledMod, PreviewKind},
    shell::{
        CommandId, DebugTarget, DeleteTarget, Feedback, FilePromptKind, ModsBusyKind, Page,
        Recovery, Shell,
    },
    sponsor,
    style::{Ink, meta_font, size, ui_font},
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, TitleBar,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Escape, Input},
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{path::Path, rc::Rc};
use vice_core::{Game, MAX_BACKGROUND_JOBS};

const FOLDER: &str = "icons/folder.svg";
const OPEN: &str = "icons/folder-open.svg";
const NEXT: &str = "icons/chevron-right.svg";
const LOCK: &str = "icons/lock.svg";
const LOCK_OPEN: &str = "icons/lock-open.svg";

/// Rockstar's copyright and trademark notices, quoted from the official
/// product listings of the games VICE supports. Legal notices stay in their
/// original English wording in every interface language.
const ROCKSTAR_NOTICES: &[(&str, &str)] = &[
    (
        "Grand Theft Auto IV",
        "© 2006-2020 Rockstar Games, Inc. Rockstar Games, the Rockstar Games R* logo, Grand Theft Auto, Grand Theft Auto IV, Take-Two Interactive and their respective logos are trademarks and/or registered trademarks of Take-Two Interactive Software, Inc. in the U.S.A. and/or other foreign countries.",
    ),
    (
        "Grand Theft Auto V",
        "©2008 - 2015 Rockstar Games, Inc. Rockstar Games, Rockstar North, Grand Theft Auto, the GTA Five, and the Rockstar Games R* marks and logos are trademarks and/or registered trademarks of Take-Two Interactive Software, Inc. in the U.S.A. and/or foreign countries.",
    ),
    (
        "Grand Theft Auto V Enhanced",
        "© 2001–2025 Rockstar Games, Inc. Rockstar Games, Rockstar North, Grand Theft Auto, GTA Five, Grand Theft Auto Online, and R* Logo are marks/logos/copyrights of Take-Two Interactive.",
    ),
    (
        "Red Dead Redemption",
        "© 2004-2024 Rockstar Games, Inc. Rockstar Games, Red Dead, Red Dead Redemption, Undead Nightmare, and [R*] are copyrights and trademarks of Take-Two Interactive Software, Inc.",
    ),
    (
        "Red Dead Redemption 2",
        "©2005-19 Rockstar Games, Inc. Rockstar Games, Red Dead Redemption, R*, Redemption, Red Dead, Dead Eye are marks/logos/copyrights of Take-Two Interactive.",
    ),
    (
        "Max Payne 3",
        "©2004 - 2020 Rockstar Games, Inc. Rockstar Games, Rockstar Studios, Max Payne, and the Rockstar Games R* marks and logos are trademarks and/or registered trademarks of Take-Two Interactive Software, Inc. in the U.S.A. and/or foreign countries.",
    ),
];

fn icon(path: &'static str, size: f32) -> Icon {
    Icon::default().path(path).with_size(px(size))
}

fn metadata(path: &Path, ink: Ink) -> Div {
    div()
        .font(meta_font())
        .text_size(px(size::META))
        .line_height(px(size::META_LINE))
        .text_color(ink.quiet)
        .child(path.display().to_string())
}

/// Level 1: the page title, bold, over a full-width divider.
fn page_title(label: &str, ink: Ink) -> Div {
    div()
        .pb(px(8.))
        .border_b_1()
        .border_color(ink.line)
        .text_size(px(28.))
        .line_height(px(36.))
        .font_weight(FontWeight::BOLD)
        .child(label.to_owned())
}

/// Level 2: a section title inside a page.
fn section_title(label: &str) -> Div {
    div()
        .text_size(px(18.))
        .line_height(px(24.))
        .font_weight(FontWeight::BOLD)
        .child(label.to_owned())
}

/// What a dropdown option does when chosen.
pub(crate) type MenuAction = Rc<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// A select-style button: the current value with a chevron, opening a menu of options.
/// The current option carries a check in the menu.
pub(crate) fn dropdown(
    id: &'static str,
    current: String,
    options: Vec<(String, MenuAction)>,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let owner = cx.entity();
    let current_label = current;
    let options = Rc::new(options);
    Button::new(id)
        .label(current_label.clone())
        .ghost()
        .small()
        .h(px(28.))
        .tab_stop(true)
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(px(size::ICON_SMALL))
                .text_color(cx.theme().muted_foreground),
        )
        .dropdown_menu(move |menu, window, _| {
            let mut menu = menu;
            for (label, run) in options.iter() {
                let run = run.clone();
                let checked = *label == current_label;
                let text = if checked {
                    format!("✓ {label}")
                } else {
                    label.clone()
                };
                menu = menu.item(PopupMenuItem::new(text).on_click(
                    window.listener_for(&owner, move |shell, _, window, cx| run(shell, window, cx)),
                ));
            }
            menu
        })
}

/// A group heading with an optional quiet note on the right.
fn group_heading(label: &str) -> Div {
    div().pb(px(8.)).child(section_title(label))
}

#[unsafe(export_name = "KMFDM better than the best")]
fn divider(ink: Ink) -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).bg(ink.line)
}

/// The saved id of the Home section that lists single titles.
const OTHER_GAMES: &str = "other";

/// A game's display title. Published titles stay as released; only Other Game translates.
pub(crate) fn game_label(game: Game) -> String {
    match game {
        Game::Generic => t("game.other"),
        _ => game.label().to_owned(),
    }
}

fn game_short_label(game: Game) -> String {
    match game {
        Game::Generic => t("game.other"),
        _ => game.short_label().to_owned(),
    }
}

pub(crate) fn game_note(game: Game) -> Option<String> {
    let key = match game {
        Game::GtaIv => "game.note.gta_iv",
        Game::Rdr => "game.note.rdr",
        Game::GtaVi => "game.note.gta_vi",
        Game::Generic => "game.note.generic",
        _ => return None,
    };
    Some(t(key))
}

/// The display name of a Home section, keyed by the series name or `OTHER_GAMES`.
fn section_name(section: &str) -> String {
    match section {
        "Grand Theft Auto" => t("game.series.gta"),
        "Red Dead Redemption" => t("game.series.rdr"),
        "Max Payne" => t("game.series.mp"),
        OTHER_GAMES => t("home.other_games"),
        other => other.to_owned(),
    }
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
        match page {
            Page::Workspace => self.selected_game.is_some(),
            _ => true,
        }
    }

    pub(crate) fn navigate_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate_to(page) {
            return;
        }
        self.page = page;
        self.navigation_epoch += 1;
        self.eight_ball_sequence.reset();
        if page == Page::Mods {
            self.reload_mods(cx);
        }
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
            .pr(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .mr(px(12.))
                    .text_size(px(size::TEXT))
                    .font_weight(FontWeight::BOLD)
                    .child("VICE"),
            )
            .child(divider(ink))
            .child(div().w(px(8.)));
        for (page, id, key) in [
            (Page::Home, "Home", "nav.home"),
            (Page::Workspace, "Workspace", "nav.workspace"),
            (Page::Mods, "Mods", "nav.mods"),
            (Page::Projects, "Projects", "nav.projects"),
        ] {
            let selected = self.page == page;
            let enabled = self.can_navigate_to(page);
            let inset = px(if width < 760. { 8. } else { 10. });
            let button = action(id, t(key), cx, move |shell, window, cx| {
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
            bar = bar.child(
                div()
                    .h_full()
                    .relative()
                    .child(button)
                    .when(selected, |tab| {
                        tab.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(inset)
                                .right(inset)
                                .h(px(2.))
                                .bg(ink.focus),
                        )
                    }),
            );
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
            .children(self.project.as_ref().map(|project| {
                // The open project and its one Close command, at every window width.
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .mr(px(8.))
                    .when(width >= 960., |chip| {
                        chip.child(
                            div()
                                .flex()
                                .min_w_0()
                                .max_w(px(240.))
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .child(icon(FOLDER, size::ICON_SMALL).flex_none())
                                .child(div().truncate().child(project.name.clone())),
                        )
                    })
                    .child(
                        action(
                            "close-project",
                            t("nav.close_project"),
                            cx,
                            |shell, _, cx| shell.close(cx),
                        )
                        .accessibility_label(t("nav.close_project"))
                        .tooltip(tf("nav.close_named", &[("name", &project.name)]))
                        .ghost()
                        .small()
                        .occlude()
                        .h(px(size::BUTTON))
                        .px(px(8.))
                        .text_color(ink.quiet),
                    )
            }))
            .child(divider(ink))
            .when(width >= 760., |bar| {
                bar.child(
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
                        .occlude()
                        .icon(
                            Icon::default()
                                .path(if self.prefs.edit_locked {
                                    LOCK
                                } else {
                                    LOCK_OPEN
                                })
                                .with_size(px(size::ICON)),
                        )
                        .size(px(size::ICON_BUTTON))
                        .ml(px(8.))
                        .text_color(if self.prefs.edit_locked {
                            ink.quiet
                        } else {
                            ink.focus
                        })
                        .on_click(cx.listener(|shell, _, _, cx| shell.toggle_edit_lock(cx))),
                )
            })
            .child(
                Button::new("command-palette-open")
                    .accessibility_label(t("command.open"))
                    .tooltip(t("command.open"))
                    .tab_stop(true)
                    .ghost()
                    .occlude()
                    .icon(Icon::new(gpui_kit::assets::IconName::Command).with_size(px(size::ICON)))
                    .size(px(size::ICON_BUTTON))
                    .ml(px(8.))
                    .text_color(if self.command_palette.is_some() {
                        ink.text
                    } else {
                        ink.quiet
                    })
                    .on_click(
                        cx.listener(|shell, _, window, cx| shell.open_command_palette(window, cx)),
                    ),
            )
            .child(
                Button::new("Settings")
                    .accessibility_label(t("nav.settings"))
                    .tooltip(t("nav.settings"))
                    .tab_stop(true)
                    .ghost()
                    .occlude()
                    .icon(Icon::new(IconName::Settings).with_size(px(size::ICON)))
                    .size(px(size::ICON_BUTTON))
                    .ml(px(8.))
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
            .h(px(size::TITLE_BAR))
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
        let shortcut = |keys: &'static str| {
            div()
                .ml(px(4.))
                .text_size(px(size::META))
                .opacity(0.75)
                .child(keys)
        };
        let open = action("open", t("project.open"), cx, |shell, window, cx| {
            shell.pick(false, window, cx)
        })
        .icon(icon(OPEN, size::ICON))
        .h(px(32.))
        .min_w(px(170.))
        .px(px(12.))
        .tooltip(t("project.open_tip"))
        .child(shortcut("Ctrl+O"))
        // Opening is the first step on Home until a project is active.
        .when(home && self.project.is_none(), |b| b.primary());
        let new = action("new", t("project.new"), cx, |shell, window, cx| {
            shell.pick(true, window, cx)
        })
        .icon(icon("icons/plus.svg", size::ICON))
        .h(px(32.))
        .px(px(12.))
        .tooltip(t("project.new_tip"))
        .child(shortcut("Ctrl+Shift+N"))
        .when(starting, |b| b.primary());
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .when_some(self.project.as_ref().filter(|_| home), |row, project| {
                row.child(
                    action("resume", t("project.resume"), cx, |shell, window, cx| {
                        shell.navigate_to(Page::Workspace, window, cx)
                    })
                    .primary()
                    .h(px(32.))
                    .px(px(12.))
                    .tooltip(tf("project.resume_named", &[("name", &project.name)]))
                    .child(icon(NEXT, size::ICON_SMALL)),
                )
            })
            .when(!home, |row| row.child(new))
            .child(open)
    }

    fn recent_projects(&self, home: bool, ink: Ink, cx: &Context<Self>) -> Div {
        let list = div()
            .flex()
            .flex_col()
            .child(group_heading(&t("home.recent")));
        if self.history.is_empty() {
            return list.child(
                div()
                    .py(px(12.))
                    .border_t_1()
                    .border_color(ink.line)
                    .text_color(ink.quiet)
                    .child(t("home.no_recent")),
            );
        }
        let mut rows = div()
            .flex()
            .flex_col()
            .rounded(px(6.))
            .border_1()
            .border_color(ink.line)
            .bg(ink.panel)
            .overflow_hidden();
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
                .h(px(48.))
                .px(px(12.))
                .accessibility_label(tf("project.open_named", &[("name", &recent.name)]))
                .tooltip(recent.path.display().to_string())
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(icon(FOLDER, size::ICON).text_color(ink.quiet))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .text_left()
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
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .child(t(if recent.created {
                                    "project.created"
                                } else {
                                    "project.opened"
                                })),
                        )
                        .child(icon(NEXT, size::ICON_SMALL).text_color(ink.quiet)),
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
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .when(index > 0, |row| row.border_t_1().border_color(ink.line))
                    .child(item)
                    .when(!home, |row| {
                        row.child(
                            action(
                                ("forget", index),
                                t("project.remove"),
                                cx,
                                move |shell, _, cx| shell.forget(index, cx),
                            )
                            .compact()
                            .ghost()
                            .small()
                            .mr(px(8.))
                            .tooltip(t("project.remove_tip")),
                        )
                    }),
            );
        }
        list.child(rows)
    }

    fn game_row(&self, game: Game, grouped: bool, ink: Ink, cx: &Context<Self>) -> Button {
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
        let note = game_note(game);
        let label = match &note {
            Some(note) => format!("{}, {note}", game_label(game)),
            None => game_label(game),
        };
        let selected = self.selected_game == Some(game);
        Button::new(id)
            .accessibility_label(label)
            .tooltip(game_label(game))
            .tab_stop(true)
            .ghost()
            .toggled(selected)
            .w_full()
            .h(px(size::ROW))
            .px(px(8.))
            .when(selected, |b| b.bg(ink.selected))
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .text_color(ink.text)
                            .when(selected, |label| label.font_weight(FontWeight::SEMIBOLD))
                            .child(if grouped {
                                game_short_label(game)
                            } else {
                                game_label(game)
                            }),
                    )
                    .children(note.map(|note| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(note)
                    }))
                    .child(div().flex_1())
                    .child(
                        icon(NEXT, size::ICON_SMALL)
                            .text_color(ink.quiet)
                            .flex_none(),
                    ),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.select_game(game, cx);
                shell.focus_workspace(window, cx);
            }))
    }

    /// One franchise: a level-2 title over its games. Single titles go untitled.
    fn franchise(
        &self,
        key: Option<&'static str>,
        games: &[Game],
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let collapsed = key.is_some_and(|section| {
            self.prefs
                .collapsed_sections
                .iter()
                .any(|saved| saved == section)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(key.map(|section| {
                let count = games.len();
                let title = section_name(section);
                Button::new(SharedString::from(format!("section:{section}")))
                    .ghost()
                    .tab_stop(true)
                    .aria_expanded(!collapsed)
                    .accessibility_label(title.clone())
                    .tooltip(t(if collapsed {
                        "home.expand"
                    } else {
                        "home.collapse"
                    }))
                    .h(px(32.))
                    .mx(px(-8.))
                    .px(px(8.))
                    .justify_start()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_start()
                            .gap(px(8.))
                            .child(
                                Icon::new(if collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .with_size(px(size::ICON))
                                .text_color(ink.quiet),
                            )
                            .child(
                                section_title(&title)
                                    .debug_selector(move || format!("section-title:{section}")),
                            )
                            .when(collapsed, |row| {
                                row.child(
                                    div().text_size(px(size::META)).text_color(ink.quiet).child(
                                        tf(
                                            if count == 1 {
                                                "home.game_count_one"
                                            } else {
                                                "home.game_count_many"
                                            },
                                            &[("count", &count.to_string())],
                                        ),
                                    ),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        let sections = &mut shell.prefs.collapsed_sections;
                        if let Some(index) = sections.iter().position(|saved| saved == section) {
                            sections.remove(index);
                        } else {
                            sections.push(section.to_owned());
                        }
                        shell.save_prefs(cx);
                    }))
            }))
            .when(!collapsed, |section| {
                section.child(crate::motion::reveal(
                    format!("home-rows:{}", key.unwrap_or("other")),
                    div()
                        .flex()
                        .flex_col()
                        // Rows sit under the title text, past the disclosure arrow.
                        .pl(px(16.))
                        .mx(px(-8.))
                        .children(
                            games
                                .iter()
                                .map(|game| self.game_row(*game, game.series() == key, ink, cx)),
                        ),
                    4.,
                    window,
                    cx,
                ))
            })
    }

    pub(crate) fn home(
        &self,
        width: f32,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut franchises: Vec<(&'static str, Vec<Game>)> = Vec::new();
        for game in Game::ALL {
            let Some(series) = game.series() else {
                continue;
            };
            match franchises.last_mut() {
                Some((title, games)) if *title == series => games.push(game),
                _ => franchises.push((series, vec![game])),
            }
        }
        // A franchise with one supported title is listed with the other single titles.
        let mut others: Vec<Game> = Vec::new();
        franchises.retain(|(_, games)| {
            if games.len() == 1 {
                others.push(games[0]);
                false
            } else {
                true
            }
        });
        let mut sections = div().flex().flex_col().gap(px(24.));
        for (title, games) in &franchises {
            sections = sections.child(self.franchise(Some(title), games, ink, window, cx));
        }
        sections = sections.child(self.franchise(Some(OTHER_GAMES), &others, ink, window, cx));
        let actions = self.project_actions(cx);
        let recent = (!self.history.is_empty()).then(|| {
            div()
                .debug_selector(|| "home-recent".into())
                .child(self.recent_projects(true, ink, cx))
        });
        // Wide windows keep the game list and recent projects side by side.
        let wide = width >= 960.;
        let body = if wide {
            div()
                .mt(px(32.))
                .flex()
                .justify_between()
                .gap(px(48.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_w(px(560.))
                        .flex()
                        .flex_col()
                        .child(sections)
                        .child(div().mt(px(24.)).child(actions)),
                )
                .children(recent.map(|recent| {
                    // The saved-project column hugs the right edge, and a quiet
                    // rule marks where the game chooser ends.
                    div()
                        .id("home-recent-column")
                        .debug_selector(|| "home-recent-column".into())
                        .flex_none()
                        .border_l_1()
                        .border_color(ink.line)
                        .pl(px(32.))
                        .child(div().w(px(340.)).child(recent))
                }))
        } else {
            div()
                .mt(px(24.))
                .flex()
                .flex_col()
                .child(sections)
                .child(div().mt(px(24.)).child(actions))
                .children(recent.map(|recent| div().mt(px(32.)).child(recent)))
        };
        div()
            .w_full()
            .max_w(px(if wide { 1_080. } else { 704. }))
            .flex()
            .flex_col()
            .text_left()
            .px(px(32.))
            .pt(px(if width >= 760. { 40. } else { 24. }))
            .pb(px(32.))
            .child(page_title(&t("home.title"), ink).debug_selector(|| "home-title".into()))
            .child(body)
    }

    fn projects(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let mut body = div().child(page_title(&t("projects.title"), ink));
        if let Some(project) = &self.project {
            body = body
                .child(
                    div()
                        .mt(px(24.))
                        .child(section_title(&t("projects.current"))),
                )
                .child(
                    preference_row(
                        div()
                            .flex()
                            .flex_col()
                            .child(project.name.clone())
                            .child(metadata(&project.root, ink)),
                        action(
                            "project-workspace",
                            t("projects.open_workspace"),
                            cx,
                            |shell, window, cx| shell.navigate_to(Page::Workspace, window, cx),
                        ),
                        ink,
                    )
                    .border_t_0()
                    .pt(px(8.)),
                );
        }
        body.child(div().mt(px(16.)).child(self.project_actions(cx)))
            .child(
                div()
                    .mt(px(32.))
                    .child(self.recent_projects(false, ink, cx)),
            )
    }

    fn settings(&self, ink: Ink, cx: &Context<Self>) -> Div {
        let current = i18n::language();
        let language = dropdown(
            "language",
            current.native_name().to_owned(),
            Language::ALL
                .into_iter()
                .map(|language| {
                    let action: MenuAction =
                        Rc::new(move |shell, window, cx| shell.set_language(language, window, cx));
                    (language.native_name().to_owned(), action)
                })
                .collect(),
            cx,
        );
        let theme = dropdown(
            "theme",
            t(if self.prefs.dark {
                "settings.dark"
            } else {
                "settings.light"
            }),
            vec![
                (
                    t("settings.dark"),
                    Rc::new(
                        |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                            shell.set_dark(true, window, cx)
                        },
                    ) as MenuAction,
                ),
                (
                    t("settings.light"),
                    Rc::new(
                        |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
                            shell.set_dark(false, window, cx)
                        },
                    ),
                ),
            ],
            cx,
        );
        let density = dropdown(
            "density",
            t(if self.prefs.compact {
                "settings.compact"
            } else {
                "settings.standard"
            }),
            vec![
                (
                    t("settings.standard"),
                    Rc::new(
                        |shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>| {
                            shell.prefs.compact = false;
                            shell.save_prefs(cx);
                        },
                    ) as MenuAction,
                ),
                (
                    t("settings.compact"),
                    Rc::new(
                        |shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>| {
                            shell.prefs.compact = true;
                            shell.save_prefs(cx);
                        },
                    ),
                ),
            ],
            cx,
        );
        let mut job_options: Vec<(String, MenuAction)> = vec![(
            t("settings.background_auto"),
            Rc::new(
                |shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>| {
                    shell.set_background_jobs(None, cx)
                },
            ) as MenuAction,
        )];
        for jobs in [2usize, 3, 4, 6, 8, 12, 16, 24, MAX_BACKGROUND_JOBS] {
            job_options.push((
                jobs.to_string(),
                Rc::new(
                    move |shell: &mut Shell, _window: &mut Window, cx: &mut Context<Shell>| {
                        shell.set_background_jobs(Some(jobs), cx)
                    },
                ) as MenuAction,
            ));
        }
        let background_jobs = dropdown(
            "background-jobs",
            self.prefs
                .background_jobs
                .map(|jobs| jobs.to_string())
                .unwrap_or_else(|| {
                    tf(
                        "settings.background_auto_current",
                        &[("count", &self.scheduler.max_running().to_string())],
                    )
                }),
            job_options,
            cx,
        );
        let ijm_status = if let Some(host) = &self.ijm {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(preference_row(
                    t("settings.ijm_endpoint"),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .child(host.endpoint().to_owned()),
                        )
                        .child(
                            action(
                                "ijm-copy-endpoint",
                                t("settings.ijm_copy_short"),
                                cx,
                                |shell, _, cx| shell.copy_ijm_endpoint(cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        ),
                    ink,
                ))
                .child(preference_row(
                    t("settings.ijm_token"),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .child(host.token().to_owned()),
                        )
                        .child(
                            action(
                                "ijm-copy-token",
                                t("settings.ijm_copy_short"),
                                cx,
                                |shell, _, cx| shell.copy_ijm_token(cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        )
                        .child(
                            action(
                                "ijm-rotate-token",
                                t("settings.ijm_rotate"),
                                cx,
                                |shell, _, cx| shell.rotate_ijm_token(cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        ),
                    ink,
                ))
                .child(preference_row(
                    t("settings.ijm_config"),
                    action(
                        "ijm-copy-config",
                        t("settings.ijm_copy"),
                        cx,
                        |shell, _, cx| shell.copy_ijm_config(cx),
                    )
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(8.)),
                    ink,
                ))
        } else if let Some(error) = &self.ijm_error {
            preference_row(
                t("settings.ijm_status"),
                div()
                    .min_w_0()
                    .max_w(px(360.))
                    .text_size(px(size::META))
                    .text_color(ink.error)
                    .whitespace_normal()
                    .child(error.clone()),
                ink,
            )
        } else {
            div()
        };
        let ijm_activity = self.ijm.as_ref().and_then(|host| {
            let entries = host.activity();
            if entries.is_empty() {
                return None;
            }
            let mut list = div().flex().flex_col().gap(px(4.)).pt(px(8.)).child(
                div()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(t("settings.ijm_activity")),
            );
            {
                for (index, entry) in entries.into_iter().take(6).enumerate() {
                    let time = chrono::DateTime::<chrono::Local>::from(entry.at)
                        .format("%H:%M:%S")
                        .to_string();
                    let restore = entry.backup.clone().map(|backup| {
                        action(
                            format!("ijm-restore-{index}"),
                            t("settings.ijm_restore"),
                            cx,
                            move |shell, _, cx| shell.restore_ijm_change(backup.clone(), cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.))
                    });
                    let status = div()
                        .flex_none()
                        .text_color(if entry.ok { ink.success } else { ink.error })
                        .child(t(if entry.ok {
                            "settings.ijm_ok"
                        } else {
                            "settings.ijm_failed"
                        }));
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(size::META))
                            .child(div().flex_none().text_color(ink.quiet).child(time))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().flex_none().child(entry.tool))
                                    .when_some(entry.target, |row, target| {
                                        row.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(ink.quiet)
                                                .child(target),
                                        )
                                    }),
                            )
                            .child(status)
                            .children(restore)
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(ink.quiet)
                                    .child(format!("{} ms", entry.millis)),
                            ),
                    );
                }
            }
            Some(list)
        });
        div().child(page_title(&t("settings.title"), ink)).child(
            div()
                .mt(px(8.))
                .child(
                    div()
                        .mt(px(20.))
                        .child(section_title(&t("settings.section_general"))),
                )
                .child(preference_row(t("settings.language"), language, ink).border_t_0())
                .child(preference_row(t("settings.theme"), theme, ink))
                .child(preference_row(t("settings.spacing"), density, ink))
                .child(
                    div()
                        .mt(px(28.))
                        .child(section_title(&t("settings.section_editor"))),
                )
                .child(toggle_row(
                    "setting-soft-wrap",
                    t("settings.soft_wrap"),
                    None,
                    self.prefs.editor_soft_wrap,
                    ink,
                    cx,
                    |shell, checked, window, cx| shell.set_editor_soft_wrap(checked, window, cx),
                ))
                .child(toggle_row(
                    "setting-whitespace",
                    t("settings.whitespace"),
                    None,
                    self.prefs.editor_whitespace,
                    ink,
                    cx,
                    |shell, checked, window, cx| shell.set_editor_whitespace(checked, window, cx),
                ))
                .child(toggle_row(
                    "setting-edit-prompt",
                    t("settings.edit_prompt"),
                    None,
                    self.prefs.edit_lock_prompt,
                    ink,
                    cx,
                    |shell, checked, _, cx| shell.set_edit_lock_prompt(checked, cx),
                ))
                .child(
                    div()
                        .mt(px(28.))
                        .child(section_title(&t("settings.section_workspace"))),
                )
                .child(toggle_row(
                    "setting-reopen-last",
                    t("settings.reopen"),
                    None,
                    self.prefs.reopen_last_project,
                    ink,
                    cx,
                    |shell, checked, _, cx| shell.set_reopen_last_project(checked, cx),
                ))
                .child(toggle_row(
                    "setting-local-keys",
                    t("settings.local_keys"),
                    Some(t("settings.local_keys_note")),
                    self.prefs.use_local_archive_keys,
                    ink,
                    cx,
                    |shell, checked, _, cx| shell.set_use_local_archive_keys(checked, cx),
                ))
                .child(
                    div()
                        .mt(px(28.))
                        .child(section_title(&t("settings.section_background"))),
                )
                .child(toggle_row(
                    "setting-background-activity",
                    t("settings.background_activity"),
                    None,
                    self.prefs.show_background_activity,
                    ink,
                    cx,
                    |shell, checked, _, cx| shell.set_show_background_activity(checked, cx),
                ))
                .child(preference_row(
                    t("settings.background_jobs"),
                    background_jobs,
                    ink,
                ))
                .child(
                    div()
                        .mt(px(28.))
                        .child(section_title(&t("settings.section_ijm"))),
                )
                .child(toggle_row(
                    "setting-ijm",
                    t("settings.ijm"),
                    None,
                    self.ijm.is_some(),
                    ink,
                    cx,
                    |shell, checked, window, cx| shell.set_ijm_enabled(checked, window, cx),
                ))
                .child(ijm_status)
                .when(self.ijm.is_some(), |settings| {
                    settings.child(toggle_row(
                        "setting-ijm-writes",
                        t("settings.ijm_writes"),
                        None,
                        self.ijm.as_ref().is_some_and(|host| host.writes_enabled()),
                        ink,
                        cx,
                        |shell, checked, window, cx| shell.set_ijm_writes(checked, window, cx),
                    ))
                })
                .children(ijm_activity)
                .child(
                    div()
                        .py(px(12.))
                        .border_t_1()
                        .border_color(ink.line)
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(t("settings.storage"))
                        .child(metadata(&self.store.0, ink)),
                )
                .child(
                    div()
                        .py(px(12.))
                        .border_t_1()
                        .border_color(ink.line)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(sponsor::row(ink, cx)))
                        .child(
                            action(
                                "sponsor-open",
                                t("sponsor.open"),
                                cx,
                                |shell, window, cx| shell.open_sponsor(window, cx),
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        ),
                )
                .child(
                    div()
                        .py(px(12.))
                        .border_t_1()
                        .border_color(ink.line)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(t("settings.star")))
                        .child({
                            let gold = crate::style::star_gold(self.prefs.dark);
                            div()
                                .flex_none()
                                .rounded(px(4.))
                                .with_animation(
                                    "star-glow",
                                    Animation::new(std::time::Duration::from_millis(1800))
                                        .repeat()
                                        .with_easing(|time| {
                                            (time * std::f32::consts::PI).sin().max(0.0)
                                        })
                                        .with_max_fps(30.),
                                    move |container, pulse| {
                                        container.shadow(vec![gpui_kit::base::box_shadow(
                                            0.,
                                            0.,
                                            4. + 8. * pulse,
                                            1. + 2. * pulse,
                                            gold.opacity(0.2 + 0.55 * pulse),
                                        )])
                                    },
                                )
                                .child(
                                    action(
                                        "star-project",
                                        t("settings.star_action"),
                                        cx,
                                        |shell, _, cx| shell.open_repository(cx),
                                    )
                                    .icon(Icon::new(IconName::Star).with_size(px(size::ICON_SMALL)))
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(8.)),
                                )
                        }),
                )
                .child(
                    div()
                        .py(px(12.))
                        .border_t_1()
                        .border_color(ink.line)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(t("settings.about")))
                        .child(
                            action("about-open", t("about.open"), cx, |shell, window, cx| {
                                shell.open_about(window, cx)
                            })
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(8.)),
                        ),
                ),
        )
    }

    fn recovery_banner(&self, ink: Ink, cx: &Context<Self>) -> Option<AnyElement> {
        let count = self
            .recovery
            .as_ref()
            .map(|recovery| recovery.drafts.len())
            .or_else(|| self.debug_recovery.then_some(1))?;
        Some(
            div()
                .id("recovery-banner")
                .debug_selector(|| "recovery-banner".into())
                .role(Role::Status)
                .flex_none()
                .bg(ink.panel)
                .border_b_1()
                .border_color(ink.line)
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    Icon::new(IconName::Info)
                        .with_size(px(size::ICON))
                        .text_color(ink.warning)
                        .mt(px(2.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink.text)
                                .child(t("recovery.title")),
                        )
                        .child(
                            div()
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .whitespace_normal()
                                .child(tf("recovery.body", &[("count", &count.to_string())])),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    action(
                                        "recovery-restore",
                                        t("recovery.restore"),
                                        cx,
                                        |shell, window, cx| shell.restore_recovery(window, cx),
                                    )
                                    .small(),
                                )
                                .child(
                                    action(
                                        "recovery-discard",
                                        t("recovery.discard"),
                                        cx,
                                        |shell, _, cx| shell.discard_recovery(cx),
                                    )
                                    .small()
                                    .ghost(),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn battle_eye_banner(&self, ink: Ink, cx: &Context<Self>) -> Option<AnyElement> {
        if self.page != Page::Workspace {
            return None;
        }
        if !self.debug_battleye
            && (self.battle_eye != crate::battle_eye::BattlEyeState::Enabled
                || self.battle_eye_dismissed
                || !self
                    .project
                    .as_ref()
                    .is_some_and(|project| project.game == Game::GtaVEnhanced))
        {
            return None;
        }
        Some(
            div()
                .id("battle-eye-banner")
                .debug_selector(|| "battle-eye-banner".into())
                .role(Role::Alert)
                .flex_none()
                .bg(ink.panel)
                .border_b_1()
                .border_color(ink.line)
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .with_size(px(size::ICON))
                        .text_color(ink.warning)
                        .mt(px(2.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink.text)
                                .child(t("battleye.title")),
                        )
                        .child(
                            div()
                                .text_size(px(size::META))
                                .text_color(ink.quiet)
                                .whitespace_normal()
                                .child(t("battleye.body")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    action(
                                        "battle-eye-check",
                                        t("battleye.check"),
                                        cx,
                                        |shell, _, cx| {
                                            shell.debug_battleye = false;
                                            shell.check_battle_eye(cx);
                                        },
                                    )
                                    .small(),
                                )
                                .child(
                                    action(
                                        "battle-eye-dismiss",
                                        t("battleye.dismiss"),
                                        cx,
                                        |shell, _, cx| {
                                            shell.debug_battleye = false;
                                            shell.dismiss_battle_eye(cx);
                                        },
                                    )
                                    .small()
                                    .ghost(),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn error_banner(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Feedback::Error { message, recovery } = &self.feedback else {
            return None;
        };
        let mut actions = div().flex().flex_wrap().items_center().gap(px(4.));
        match recovery {
            Recovery::OpenProject { missing } => {
                actions = actions.child(
                    action(
                        "choose-project-file",
                        t("error.choose_project_file"),
                        cx,
                        |shell, window, cx| shell.pick(false, window, cx),
                    )
                    .small(),
                );
                if let Some(path) = missing
                    && self.history.iter().any(|entry| entry.path == *path)
                {
                    let path = path.clone();
                    actions = actions.child(
                        action(
                            "remove-missing-project",
                            t("error.remove_missing"),
                            cx,
                            move |shell, _, cx| {
                                if let Some(index) =
                                    shell.history.iter().position(|entry| entry.path == path)
                                {
                                    shell.forget(index, cx);
                                }
                            },
                        )
                        .small(),
                    );
                }
            }
            Recovery::CreateProject => {
                actions = actions.child(
                    action(
                        "choose-project-location",
                        t("error.choose_location"),
                        cx,
                        |shell, window, cx| shell.pick(true, window, cx),
                    )
                    .small(),
                )
            }
            Recovery::RefreshAssets => {
                actions = actions.child(
                    action(
                        "refresh-after-error",
                        t("error.refresh_files"),
                        cx,
                        |shell, _, cx| shell.refresh(cx),
                    )
                    .small(),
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
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    Icon::new(IconName::CircleAlert)
                        .with_size(px(size::ICON))
                        .text_color(cx.theme().danger)
                        .mt(px(2.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("shell-error")
                                .role(Role::Alert)
                                .max_h(px(96.))
                                .overflow_y_scroll()
                                .child(message.clone()),
                        )
                        .child(
                            actions.child(
                                action("dismiss-error", t("error.dismiss"), cx, |shell, _, cx| {
                                    shell.feedback = Feedback::Idle;
                                    cx.notify();
                                })
                                .small()
                                .ghost(),
                            ),
                        ),
                ),
        )
        .map(|banner| crate::motion::reveal("shell-error-banner", banner, 4., window, cx))
    }

    fn status_bar(&self, ink: Ink) -> Div {
        let (game, scope) = if self.page == Page::Workspace
            && let Some(project) = &self.project
        {
            let context = if self.show_editor {
                t("status.text_editor")
            } else if self.hex.is_some() {
                t("status.hex")
            } else if self.search.is_some() {
                t("status.search")
            } else {
                self.scope()
            };
            (Some(game_label(project.game)), context)
        } else {
            (None, t("status.local"))
        };
        let stats = self.scheduler.stats();
        let activity = (self.prefs.show_background_activity && stats.active + stats.queued > 0)
            .then(|| {
                tf(
                    "status.background",
                    &[
                        ("running", &stats.active.to_string()),
                        ("queued", &stats.queued.to_string()),
                    ],
                )
            });
        let feedback = match &self.feedback {
            Feedback::Status(key) => t(key),
            Feedback::Text(text) => text.clone(),
            _ if self.project.is_none() => t("status.no_project"),
            _ => activity.unwrap_or_default(),
        };
        div()
            .flex_none()
            .flex()
            .min_h(px(size::STATUS_BAR))
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(4.))
            .border_t_1()
            .border_color(ink.line)
            .bg(ink.chrome)
            .text_size(px(size::META))
            .line_height(px(size::META_LINE))
            .text_color(ink.quiet)
            .children(game.map(|game| div().flex_none().text_color(ink.text).child(game)))
            .child(div().min_w_0().truncate().child(scope))
            .child(div().flex_1())
            .child(
                div()
                    .id("shell-feedback")
                    .role(Role::Status)
                    .min_w_0()
                    .child(feedback),
            )
    }
}

impl Shell {
    /// The sponsor window: a centred panel over a dimmed page.
    fn sponsor_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sample = crate::motion::presence("sponsor-window", self.sponsor_open, window, cx);
        if !sample.should_render() {
            return None;
        }
        let progress = sample.progress;
        Some(
            div()
                .id("sponsor-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(crate::motion::scrim(cx.theme().overlay, progress))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_sponsor(window, cx)),
                )
                .child(
                    div()
                        .id("sponsor-window")
                        .debug_selector(|| "sponsor-window".into())
                        .track_focus(&self.sponsor_focus)
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.close_sponsor(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .w(px(560.))
                        .max_w(px(640.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .opacity(0.2 + 0.8 * progress)
                        .relative()
                        .top(crate::motion::leaving_offset(sample, crate::motion::RISE))
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(size::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t("sponsor.title")),
                                )
                                .child(
                                    action(
                                        "sponsor-close",
                                        t("sponsor.close"),
                                        cx,
                                        |shell, window, cx| shell.close_sponsor(window, cx),
                                    )
                                    .ghost()
                                    .small()
                                    .tooltip(t("sponsor.close")),
                                ),
                        )
                        .child(sponsor::body(ink)),
                )
                .into_any_element(),
        )
    }
}

impl Shell {
    /// The in-app New Project picker: a folder browser and a project name.
    fn new_project_window(&self, ink: Ink, cx: &Context<Self>) -> Option<AnyElement> {
        let dialog = self.new_project.as_ref()?;
        let can_create = dialog.folder.is_some() && !dialog.loading && dialog.error.is_none();
        let mut body = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    action(
                        "new-project-up",
                        t("newproject.up"),
                        cx,
                        |shell, window, cx| shell.new_project_up(window, cx),
                    )
                    .icon(Icon::new(IconName::ArrowUp).with_size(px(size::ICON_SMALL)))
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(8.)),
                )
                .child(
                    action(
                        "new-project-drives",
                        t("newproject.drives"),
                        cx,
                        |shell, window, cx| shell.new_project_drives(window, cx),
                    )
                    .icon(Icon::new(IconName::HardDrive).with_size(px(size::ICON_SMALL)))
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(8.)),
                )
                .child(
                    Input::new(&dialog.path_input)
                        .id("new-project-path")
                        .small()
                        .flex_1()
                        .min_w_0(),
                ),
        );
        if dialog.missing_game {
            body = body.child(
                div()
                    .id("new-project-warning")
                    .debug_selector(|| "new-project-warning".into())
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_color(ink.warning)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(px(size::ICON_SMALL))
                            .text_color(ink.warning)
                            .mt(px(3.)),
                    )
                    .child(div().min_w_0().whitespace_normal().child(tf(
                        "newproject.missing_game",
                        &[("game", dialog.game.label())],
                    ))),
            );
        }
        let list = if dialog.loading {
            div()
                .h(px(240.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(ink.quiet)
                .child(t("newproject.reading"))
                .into_any_element()
        } else if let Some(error) = &dialog.error {
            div()
                .id("new-project-error")
                .role(Role::Alert)
                .h(px(240.))
                .p(px(size::PANE_X))
                .flex()
                .items_start()
                .gap(px(6.))
                .text_color(ink.error)
                .child(
                    Icon::new(IconName::CircleAlert)
                        .with_size(px(size::ICON_SMALL))
                        .text_color(ink.error)
                        .mt(px(3.)),
                )
                .child(div().min_w_0().child(error.clone()))
                .into_any_element()
        } else if dialog.rows.is_empty() {
            div()
                .h(px(240.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(ink.quiet)
                .child(t("newproject.empty"))
                .into_any_element()
        } else {
            uniform_list(
                "new-project-rows",
                dialog.rows.len(),
                cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| shell.new_project_row(index, ink, cx))
                        .collect()
                }),
            )
            .track_scroll(&dialog.scroll)
            .h(px(240.))
            .w_full()
            .into_any_element()
        };
        body = body
            .child(
                div()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(ink.line)
                    .overflow_hidden()
                    .child(list),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("newproject.name")),
                    )
                    .child(
                        Input::new(&dialog.name_input)
                            .id("new-project-name")
                            .small()
                            .w_full(),
                    )
                    .when_some(
                        dialog
                            .folder
                            .as_ref()
                            .map(|folder| folder.join(dialog.name_input.read(cx).value().as_ref())),
                        |column, path| {
                            column.child(
                                div()
                                    .font(meta_font())
                                    .text_size(px(size::META))
                                    .line_height(px(size::META_LINE))
                                    .text_color(ink.quiet)
                                    .min_w_0()
                                    .truncate()
                                    .child(path.display().to_string()),
                            )
                        },
                    ),
            );
        if let Some(error) = &dialog.name_error {
            body = body.child(
                div()
                    .id("new-project-name-error")
                    .role(Role::Alert)
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_color(ink.error)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(px(size::ICON_SMALL))
                            .text_color(ink.error)
                            .mt(px(3.)),
                    )
                    .child(div().min_w_0().child(error.clone())),
            );
        }
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .child(action(
                    "new-project-cancel",
                    t("newproject.cancel"),
                    cx,
                    |shell, window, cx| shell.close_new_project(window, cx),
                ))
                .child(
                    action(
                        "new-project-create",
                        t("newproject.create"),
                        cx,
                        |shell, window, cx| shell.create_new_project(window, cx),
                    )
                    .primary()
                    .disabled(!can_create),
                ),
        );
        Some(
            div()
                .id("new-project-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_new_project(window, cx)),
                )
                .child(
                    div()
                        .id("new-project")
                        .debug_selector(|| "new-project".into())
                        .role(Role::Alert)
                        .track_focus(&dialog.focus)
                        .w(px(640.))
                        .max_h(px(600.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.close_new_project(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(size::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tf(
                                            "newproject.title",
                                            &[("game", dialog.game.label())],
                                        )),
                                )
                                .child(
                                    Button::new("new-project-close")
                                        .icon(Icon::new(IconName::Close).with_size(px(size::ICON)))
                                        .accessibility_label(t("newproject.cancel"))
                                        .tooltip(t("newproject.cancel"))
                                        .tab_stop(true)
                                        .ghost()
                                        .size(px(size::ICON_BUTTON))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.close_new_project(window, cx)
                                        })),
                                ),
                        )
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn new_project_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let Some(dialog) = &self.new_project else {
            return div().into_any_element();
        };
        let Some(row) = dialog.rows.get(index) else {
            return div().into_any_element();
        };
        let glyph = match row {
            crate::new_project::NewProjectRow::Up => IconName::ArrowUp,
            crate::new_project::NewProjectRow::Folder(_) => IconName::Folder,
            crate::new_project::NewProjectRow::Drive(_) => IconName::HardDrive,
        };
        Button::new(("new-project-row", index))
            .ghost()
            .tab_stop(true)
            .accessibility_label(row.label())
            .w_full()
            .h(px(size::ROW))
            .px(px(size::PANE_X))
            .justify_start()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::new(glyph)
                            .with_size(px(size::ICON))
                            .text_color(ink.quiet),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ink.text)
                            .child(row.label()),
                    ),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.new_project_select_row(index, window, cx);
            }))
            .into_any_element()
    }

    fn about_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.about_open {
            return None;
        }
        // Groups of direct runtime dependencies, each a collapsible section.
        let groups: [(&'static str, usize); 4] = [
            ("about.group.ui", 2),
            ("about.group.icons", 1),
            ("about.group.crates", 19),
            ("about.group.grammars", 1),
        ];
        let dependencies: [&[(&str, &str)]; 4] = [
            &[
                (
                    "gpui-kit, gpui-base, gpui-component, gpui, gpui-fast",
                    "Apache-2.0",
                ),
                ("gpui-kit-assets", "Apache-2.0"),
            ],
            &[("Lucide icons", "ISC")],
            &[
                ("aes", "MIT OR Apache-2.0"),
                ("anyhow", "MIT OR Apache-2.0"),
                ("axum", "MIT"),
                ("base64", "MIT OR Apache-2.0"),
                ("chrono", "MIT OR Apache-2.0"),
                ("flate2", "MIT OR Apache-2.0"),
                ("image_dds", "MIT"),
                ("lsp-types", "MIT"),
                ("unicode-ident", "(MIT OR Apache-2.0) AND Unicode-3.0"),
                ("serde, serde_json", "MIT OR Apache-2.0"),
                ("sha2", "MIT OR Apache-2.0"),
                ("tempfile", "MIT OR Apache-2.0"),
                ("uuid", "Apache-2.0 OR MIT"),
                ("memmap2", "MIT OR Apache-2.0"),
                ("rmcp", "Apache-2.0"),
                (
                    "rustix",
                    "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
                ),
                ("schemars", "MIT"),
                ("tokio, tokio-util", "MIT"),
                ("windows-sys", "MIT OR Apache-2.0"),
            ],
            &[(
                "tree-sitter-lua, tree-sitter-toml-ng, tree-sitter-html, tree-sitter-yaml",
                "MIT",
            )],
        ];
        let group_ids = [
            "about-group-ui",
            "about-group-icons",
            "about-group-crates",
            "about-group-grammars",
        ];
        let max_height = (f32::from(window.viewport_size().height) - 32.).max(240.);
        let row = |label: String, value: String| {
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(label),
                )
                .child(
                    div()
                        .font(meta_font())
                        .text_size(px(size::META))
                        .line_height(px(size::META_LINE))
                        .min_w_0()
                        .text_right()
                        .child(value),
                )
        };
        let mut body = div()
            .id("about-body")
            // While the license box owns the wheel, the page itself cannot move.
            .when(self.about_license_scroll, |body| body.overflow_hidden())
            .when(!self.about_license_scroll, |body| body.overflow_y_scroll())
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(row(
                t("about.version"),
                env!("CARGO_PKG_VERSION").to_owned(),
            ))
            .child(row(t("about.developer"), "zayoka".into()))
            .child(
                row(t("about.email"), "vice@zayoka.com".into())
                    .debug_selector(|| "about-email".into()),
            )
            .child(row(t("about.copyright"), "© 2026 zayoka".into()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("about.license")),
                    )
                    .child(div().child(t("about.license_note")))
                    .child(
                        div()
                            .id("about-license")
                            .debug_selector(|| "about-license".into())
                            .font(meta_font())
                            .text_size(px(size::META))
                            .line_height(px(size::META_LINE))
                            .max_h(px(120.))
                            // Scrolling is armed by a click, so a stray wheel turn
                            // over the About window never moves the license text.
                            .when(self.about_license_scroll, |license| {
                                license.overflow_y_scroll()
                            })
                            .when(!self.about_license_scroll, |license| {
                                license.overflow_hidden().cursor_pointer()
                            })
                            .p(px(8.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if self.about_license_scroll {
                                ink.focus
                            } else {
                                ink.line
                            })
                            .whitespace_normal()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|shell, _, _, cx| {
                                    shell.about_license_scroll = !shell.about_license_scroll;
                                    cx.notify();
                                }),
                            )
                            .child(include_str!("../../../LICENSE")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("about.third_party")),
                    )
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("about.third_party_note")),
                    ),
            );
        for (index, ((title, _), deps)) in groups.iter().zip(dependencies).enumerate() {
            let expanded = self.about_groups[index];
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        Button::new(group_ids[index])
                            .ghost()
                            .tab_stop(true)
                            .aria_expanded(expanded)
                            .accessibility_label(t(title))
                            .h(px(size::ROW))
                            .px(px(4.))
                            .justify_start()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        Icon::new(if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .with_size(px(size::ICON_SMALL))
                                        .text_color(ink.quiet),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(size::META))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(t(title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(size::META))
                                            .text_color(ink.quiet)
                                            .child(format!("{}", deps.len())),
                                    ),
                            )
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.about_groups[index] = !shell.about_groups[index];
                                cx.notify();
                            })),
                    )
                    .when(expanded, |section| {
                        section.child(crate::motion::reveal(
                            format!("about-deps-{index}"),
                            div()
                                .id(("about-deps", index))
                                .debug_selector(move || format!("about-deps-{index}"))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .pl(px(18.))
                                .children(deps.iter().map(|(name, license)| {
                                    div()
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap(px(12.))
                                        .child(
                                            div().min_w_0().text_size(px(size::META)).child(*name),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_size(px(size::META))
                                                .text_color(ink.quiet)
                                                .child(*license),
                                        )
                                })),
                            3.,
                            window,
                            cx,
                        ))
                    }),
            );
        }
        body = body
            .child(
                div()
                    .id("about-disclaimer")
                    .debug_selector(|| "about-disclaimer".into())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("about.disclaimer")),
                    )
                    .child(div().child(t("about.disclaimer_body")))
                    .child(
                        div()
                            .id("about-notices")
                            .debug_selector(|| "about-notices".into())
                            .mt(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(size::META))
                                    .text_color(ink.quiet)
                                    .child(t("about.disclaimer_notices")),
                            )
                            .child(
                                div()
                                    .text_size(px(size::META))
                                    .text_color(ink.quiet)
                                    .child(t("about.disclaimer_notices_note")),
                            )
                            .children(ROCKSTAR_NOTICES.iter().map(|(game, notice)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(size::META))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(*game),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(size::META))
                                            .line_height(px(size::META_LINE))
                                            .text_color(ink.quiet)
                                            .whitespace_normal()
                                            .child(*notice),
                                    )
                            }))
                            .child(
                                div()
                                    .text_size(px(size::META))
                                    .text_color(ink.quiet)
                                    .whitespace_normal()
                                    .child(
                                        "All other marks and trademarks are properties \
                                         of their respective owners. All rights reserved.",
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .id("about-acknowledgements")
                    .debug_selector(|| "about-acknowledgements".into())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(size::META))
                            .text_color(ink.quiet)
                            .child(t("about.acknowledgements")),
                    )
                    .child(div().child(t("about.acknowledgements_body")))
                    .children(
                        [
                            ("OpenIV", "https://openiv.com/"),
                            ("Zed", "https://zed.dev/"),
                            ("Alexander Blade", "https://www.dev-c.com/"),
                        ]
                        .into_iter()
                        .map(|(name, url)| {
                            div()
                                .id(name)
                                .debug_selector(move || format!("about-thanks-{name}"))
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(12.))
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(size::META))
                                        .text_color(ink.focus)
                                        .underline()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .font(meta_font())
                                        .text_size(px(size::META))
                                        .text_color(ink.quiet)
                                        .child(url),
                                )
                                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                        }),
                    ),
            )
            .child(row(
                t("about.repository"),
                "github.com/zayokami/VICE".into(),
            ));
        Some(
            div()
                .id("about-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_about(window, cx)),
                )
                .child(crate::motion::reveal(
                    "about-window",
                    div()
                        .id("about-window")
                        .debug_selector(|| "about-window".into())
                        .role(Role::Alert)
                        .track_focus(&self.about_focus)
                        .w(px(560.))
                        .max_w(px(640.))
                        .max_h(px(max_height))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(size::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t("about.title")),
                                )
                                .child(
                                    Button::new("about-close")
                                        .icon(Icon::new(IconName::Close).with_size(px(size::ICON)))
                                        .accessibility_label(t("about.close"))
                                        .tooltip(t("about.close"))
                                        .tab_stop(true)
                                        .ghost()
                                        .size(px(size::ICON_BUTTON))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.close_about(window, cx)
                                        })),
                                ),
                        )
                        .child(body)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.close_about(window, cx);
                                cx.stop_propagation();
                            }
                        })),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The hidden Magic 8-Ball: a black ball with one of the classic replies.
    fn eight_ball_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.eight_ball_open {
            return None;
        }
        let answer = crate::eight_ball::ANSWER_KEYS[self.eight_ball_answer];
        let ball = div()
            .id("eight-ball")
            .debug_selector(|| "eight-ball".into())
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16.))
            .size(px(250.))
            .rounded_full()
            .border_1()
            .border_color(rgb(0x33363e))
            .bg(rgb(0x0c0d10))
            .shadow_lg()
            .cursor_pointer()
            .on_click(cx.listener(|shell, _, _, cx| shell.shake_eight_ball(cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(52.))
                    .rounded_full()
                    .bg(rgb(0xf5f4ee))
                    .text_size(px(26.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0x0c0d10))
                    .child("8"),
            )
            .child(
                div()
                    .w(px(182.))
                    .min_h(px(76.))
                    .p(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(rgb(0xf5f4ee))
                    .text_center()
                    .text_size(px(size::TEXT))
                    .line_height(px(size::TEXT_LINE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0x1b2c52))
                    .child(t(answer)),
            );
        Some(
            div()
                .id("eight-ball-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_eight_ball(window, cx)),
                )
                .child(crate::motion::reveal(
                    "eight-ball-window",
                    div()
                        .id("eight-ball-window")
                        .debug_selector(|| "eight-ball-window".into())
                        .role(Role::Alert)
                        .track_focus(&self.eight_ball_focus)
                        .w(px(370.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(size::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(t("eightball.title")),
                                )
                                .child(
                                    Button::new("eight-ball-close")
                                        .icon(Icon::new(IconName::Close).with_size(px(size::ICON)))
                                        .accessibility_label(t("eightball.close"))
                                        .tooltip(t("eightball.close"))
                                        .tab_stop(true)
                                        .ghost()
                                        .size(px(size::ICON_BUTTON))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.close_eight_ball(window, cx)
                                        })),
                                ),
                        )
                        .child(div().flex().justify_center().child(ball))
                        .child(
                            div().flex().justify_center().child(
                                action(
                                    "eight-ball-again",
                                    t("eightball.again"),
                                    cx,
                                    |shell, _, cx| shell.shake_eight_ball(cx),
                                )
                                .ghost()
                                .occlude()
                                .px(px(16.)),
                            ),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.close_eight_ball(window, cx);
                                cx.stop_propagation();
                            }
                        })),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The decoded archive texture in a larger overlay.
    fn archive_texture_window(
        &mut self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.archive_texture_large {
            return None;
        }
        let surface = self.rpf.as_ref()?;
        let preview = surface.preview.as_ref()?;
        let image = preview.image.as_ref()?;
        let name = preview
            .textures
            .get(preview.selected_texture)
            .map(|texture| {
                if texture.name.is_empty() {
                    t("wtd.unnamed")
                } else {
                    texture.name.clone()
                }
            })
            .or_else(|| {
                self.rpf
                    .as_ref()?
                    .archive
                    .as_ref()?
                    .entries
                    .get(preview.entry)
                    .map(|entry| entry.name.clone())
            })
            .unwrap_or_else(|| t("rpf.preview_texture"));
        Some(
            div()
                .id("rpf-preview-backdrop")
                .debug_selector(|| "rpf-preview-backdrop".into())
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| {
                        shell.close_archive_texture_large(window, cx)
                    }),
                )
                .child(crate::motion::reveal(
                    "rpf-preview-large",
                    div()
                        .id("rpf-preview-large")
                        .debug_selector(|| "rpf-preview-large".into())
                        .track_focus(&self.archive_texture_focus)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.close_archive_texture_large(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .w(px(760.))
                        .max_w(relative(0.9))
                        .h(px(560.))
                        .max_h(relative(0.85))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ink.text)
                                        .child(name),
                                )
                                .child(
                                    Button::new("rpf-preview-large-close")
                                        .icon(Icon::new(IconName::Close).with_size(px(size::ICON)))
                                        .accessibility_label(t("rpf.preview_close"))
                                        .tooltip(t("rpf.preview_close"))
                                        .tab_stop(true)
                                        .ghost()
                                        .size(px(size::ICON_BUTTON))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.close_archive_texture_large(window, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    img(image.clone())
                                        .object_fit(ObjectFit::Contain)
                                        .w_full()
                                        .h_full(),
                                ),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The Edit Mode confirmation: turning writes back on asks first.
    fn unlock_edit_window(
        &mut self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.unlock_prompt {
            return None;
        }
        if self.unlock_focus_pending {
            self.unlock_focus_pending = false;
            window.focus(&self.unlock_focus, cx);
        }
        let dont_ask = self.unlock_prompt_dont_ask;
        Some(
            div()
                .id("unlock-edit-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.cancel_unlock(window, cx)),
                )
                .child(crate::motion::reveal(
                    "unlock-edit",
                    div()
                        .id("unlock-edit")
                        .debug_selector(|| "unlock-edit".into())
                        .role(Role::Alert)
                        .track_focus(&self.unlock_focus)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.cancel_unlock(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .w(px(460.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(size::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("editmode.confirm_title")),
                        )
                        .child(
                            div()
                                .text_color(ink.quiet)
                                .child(t("editmode.confirm_body")),
                        )
                        .child(
                            Checkbox::new("unlock-dont-ask")
                                .label(t("editmode.dont_ask"))
                                .checked(dont_ask)
                                .on_click(cx.listener(|shell, checked: &bool, _, cx| {
                                    shell.unlock_prompt_dont_ask = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    action(
                                        "stay-locked",
                                        t("editmode.stay_locked"),
                                        cx,
                                        |shell, window, cx| shell.cancel_unlock(window, cx),
                                    )
                                    .small()
                                    .h(px(size::BUTTON)),
                                )
                                .child(
                                    action(
                                        "unlock-edit-confirm",
                                        t("editmode.unlock_button"),
                                        cx,
                                        |shell, window, cx| shell.confirm_unlock(window, cx),
                                    )
                                    .primary()
                                    .small()
                                    .h(px(size::BUTTON)),
                                ),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The rename or new-folder name prompt.
    fn file_prompt_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = self.file_prompt.as_ref()?;
        let (title, confirm) = match prompt.kind {
            FilePromptKind::Rename => (t("fileops.rename_title"), t("fileops.rename_button")),
            FilePromptKind::NewFolder => (t("fileops.new_folder_title"), t("fileops.create")),
            FilePromptKind::TextureName => (t("texture.name_title"), t("texture.add_confirm")),
            FilePromptKind::TextureRename => {
                (t("texture.rename_title"), t("texture.rename_confirm"))
            }
        };
        Some(
            div()
                .id("file-prompt-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_action(
                    cx.listener(|shell, _: &Escape, window, cx| {
                        shell.cancel_file_prompt(window, cx)
                    }),
                )
                .child(crate::motion::reveal(
                    "file-prompt",
                    div()
                        .id("file-prompt")
                        .debug_selector(|| "file-prompt".into())
                        .role(Role::Alert)
                        .w(px(420.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(size::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            Input::new(&prompt.input)
                                .id("file-prompt-input")
                                .small()
                                .w_full(),
                        )
                        .children(prompt.error.as_ref().map(|error| {
                            div()
                                .id("file-prompt-error")
                                .role(Role::Alert)
                                .text_color(ink.error)
                                .whitespace_normal()
                                .child(error.clone())
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    action(
                                        "file-prompt-cancel",
                                        t("fileops.cancel"),
                                        cx,
                                        |shell, window, cx| shell.cancel_file_prompt(window, cx),
                                    )
                                    .small()
                                    .h(px(size::BUTTON)),
                                )
                                .child(
                                    action(
                                        "file-prompt-confirm",
                                        confirm,
                                        cx,
                                        |shell, window, cx| shell.submit_file_prompt(window, cx),
                                    )
                                    .primary()
                                    .small()
                                    .h(px(size::BUTTON)),
                                ),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The Recycle Bin confirmation for one asset entry.
    fn delete_prompt_window(
        &mut self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = self.delete_prompt.as_ref()?;
        if self.delete_focus_pending {
            self.delete_focus_pending = false;
            window.focus(&self.delete_focus, cx);
        }
        let (title, body) = match &prompt.target {
            DeleteTarget::Project(_) => (
                tf("fileops.delete_title", &[("name", &prompt.name)]),
                t(if prompt.is_dir {
                    "fileops.delete_folder_body"
                } else {
                    "fileops.delete_file_body"
                }),
            ),
            DeleteTarget::Archive { .. } => (
                tf("rpf.delete_title", &[("name", &prompt.name)]),
                t(if prompt.is_dir {
                    "rpf.delete_body_folder"
                } else {
                    "rpf.delete_body_file"
                }),
            ),
            DeleteTarget::Texture { .. } => (
                tf("texture.delete_title", &[("name", &prompt.name)]),
                t("texture.delete_body"),
            ),
        };
        Some(
            div()
                .id("delete-prompt-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_action(cx.listener(|shell, _: &Escape, _, cx| shell.cancel_delete(cx)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, _, cx| shell.cancel_delete(cx)),
                )
                .child(crate::motion::reveal(
                    "delete-prompt",
                    div()
                        .id("delete-prompt")
                        .debug_selector(|| "delete-prompt".into())
                        .role(Role::Alert)
                        .track_focus(&self.delete_focus)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                shell.cancel_delete(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .w(px(440.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(size::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_normal()
                                .child(title),
                        )
                        .child(div().text_color(ink.quiet).whitespace_normal().child(body))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    action(
                                        "delete-cancel",
                                        t("fileops.cancel"),
                                        cx,
                                        |shell, _, cx| shell.cancel_delete(cx),
                                    )
                                    .small()
                                    .h(px(size::BUTTON))
                                    .tab_stop(true),
                                )
                                .child(
                                    action(
                                        "delete-confirm",
                                        t("fileops.delete_button"),
                                        cx,
                                        |shell, window, cx| shell.confirm_delete(window, cx),
                                    )
                                    .danger()
                                    .small()
                                    .h(px(size::BUTTON))
                                    .tab_stop(true),
                                ),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// A blocking notice for known illegal GTA VI leak files.
    fn busted_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preview = self.wanted_level.is_none() && self.debug_busted;
        if self.wanted_level.is_none() && !preview {
            return None;
        }
        let seconds = if preview { 10 } else { self.busted_seconds };
        Some(
            div()
                .id("busted-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .child(crate::motion::reveal(
                    "busted",
                    div()
                        .id("busted")
                        .debug_selector(|| "busted".into())
                        .role(Role::Alert)
                        .w(px(500.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(size::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink.warning)
                                .child(t("busted.title")),
                        )
                        .child(
                            div()
                                .text_color(ink.quiet)
                                .whitespace_normal()
                                .child(tf("busted.body", &[("seconds", &seconds.to_string())])),
                        )
                        .child(
                            div()
                                .text_size(px(size::META))
                                .text_color(ink.warning)
                                .child(tf(
                                    "busted.countdown",
                                    &[("seconds", &seconds.to_string())],
                                )),
                        )
                        .child(if preview {
                            action(
                                "debug-busted-close",
                                t("debug.close_preview"),
                                cx,
                                |shell, _, cx| {
                                    shell.debug_busted = false;
                                    shell.crime_reported = false;
                                    shell.crime_stars = 0;
                                    cx.notify();
                                },
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(10.))
                            .into_any_element()
                        } else {
                            action("busted-quit", t("busted.quit"), cx, |_, _, cx| cx.quit())
                                .small()
                                .h(px(size::BUTTON))
                                .px(px(10.))
                                .into_any_element()
                        }),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The hidden ten-hit reference: six wanted stars climb in at the top-right
    /// while the leak notice is up. The note underneath is deliberately clear
    /// that nothing was reported anywhere.
    fn crime_report_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.crime_reported {
            return None;
        }
        let white = rgb(0xFFFFFF);
        let mut star = |index: usize| {
            let graphic = div()
                .relative()
                .w(px(28.))
                .h(px(28.))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::StarFill)
                                .with_size(px(32.))
                                .text_color(rgba(0xFFFF_FF12)),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::StarFill)
                                .with_size(px(25.))
                                .text_color(rgba(0xFFFF_FF24)),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::StarFill)
                                .with_size(px(19.))
                                .text_color(white),
                        ),
                );
            div()
                .id(("crime-star", index))
                .debug_selector(move || format!("crime-star-{index}"))
                .w(px(28.))
                .h(px(28.))
                .child(crate::motion::reveal(
                    format!("crime-star-reveal-{index}"),
                    graphic,
                    2.,
                    window,
                    cx,
                ))
                .into_any_element()
        };
        let slots = (0..6).map(|index| {
            if index < self.crime_stars {
                star(index)
            } else {
                div().w(px(28.)).h(px(28.)).into_any_element()
            }
        });
        let stars = div()
            .id("crime-stars")
            .debug_selector(|| "crime-stars".into())
            .absolute()
            .top(px(18.))
            .right(px(18.))
            .flex()
            .items_center()
            .gap(px(1.))
            .children(slots);
        let note = div()
            .w_full()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(4.))
            .bg(rgba(0x1415_18D9))
            .border_1()
            .border_color(rgba(0xFFFF_FF14))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(14.))
                    .text_color(white)
                    .child(t("busted.crime_title")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgba(0xFFFF_FFE6))
                    .whitespace_normal()
                    .child(t("busted.crime_body")),
            )
            .child(
                div()
                    .text_size(px(size::META))
                    .line_height(px(size::META_LINE))
                    .text_color(rgba(0xFFFF_FF99))
                    .whitespace_normal()
                    .child(t("busted.crime_note")),
            );
        let top = (f32::from(window.viewport_size().height) * 0.30).max(96.);
        Some(
            div()
                .id("crime-report")
                .debug_selector(|| "crime-report".into())
                .absolute()
                .inset_0()
                .child(stars)
                .child(
                    div()
                        .absolute()
                        .left(px(16.))
                        .top(px(top))
                        .w(px(320.))
                        .child(crate::motion::reveal(
                            "crime-report-note",
                            note,
                            3.,
                            window,
                            cx,
                        )),
                )
                .into_any_element(),
        )
    }

    /// A blocking notice shown when a monitored game or multiplayer client starts.
    fn game_block_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preview = self.debug_game_block && self.game_block.is_none();
        let exe = self
            .game_block
            .as_deref()
            .or_else(|| preview.then_some("GTA5.exe"))?;
        let game = crate::game_watch::product_label(exe);
        Some(
            div()
                .id("game-block-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .child(crate::motion::reveal(
                    "game-block",
                    div()
                        .id("game-block")
                        .debug_selector(|| "game-block".into())
                        .role(Role::Alert)
                        .w(px(460.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(20.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(size::TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("game.block_title")),
                        )
                        .child(
                            div()
                                .text_color(ink.quiet)
                                .child(tf("game.block_body", &[("game", game)])),
                        )
                        .child(if preview {
                            action(
                                "debug-game-guard-close",
                                t("debug.close_preview"),
                                cx,
                                |shell, _, cx| {
                                    shell.debug_game_block = false;
                                    cx.notify();
                                },
                            )
                            .small()
                            .h(px(size::BUTTON))
                            .px(px(10.))
                            .into_any_element()
                        } else {
                            action("quit-now", t("game.quit_now"), cx, |_, _, cx| cx.quit())
                                .small()
                                .h(px(size::BUTTON))
                                .px(px(10.))
                                .into_any_element()
                        }),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }
}

fn mod_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    const MB: f64 = KB * 1024.;
    const GB: f64 = MB * 1024.;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

fn installed_bytes(installed: &InstalledMod) -> u64 {
    installed
        .operations
        .iter()
        .map(|operation| operation.bytes)
        .sum()
}

fn mod_op_row(
    kind: &str,
    color: Hsla,
    path: String,
    bytes: u64,
    conflict: Option<String>,
    ink: Ink,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(24.))
        .px(px(8.))
        .text_size(px(size::META))
        .child(
            div()
                .flex_none()
                .w(px(64.))
                .text_color(color)
                .child(kind.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(ink.text)
                .child(path),
        )
        .when_some(conflict, |row, conflict| {
            row.child(
                div()
                    .flex_none()
                    .max_w(px(140.))
                    .truncate()
                    .text_color(ink.warning)
                    .child(format!("! {conflict}")),
            )
        })
        .child(
            div()
                .flex_none()
                .w(px(72.))
                .text_right()
                .text_color(ink.quiet)
                .child(mod_size(bytes)),
        )
}

fn toggle_row(
    id: &'static str,
    title: String,
    note: Option<String>,
    checked: bool,
    ink: Ink,
    cx: &Context<Shell>,
    on_change: impl Fn(&mut Shell, bool, &mut Window, &mut Context<Shell>) + 'static,
) -> Div {
    let callback = Rc::new(on_change);
    preference_row(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(title.clone())
            .when_some(note, |label, note| {
                label.child(
                    div()
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(note),
                )
            }),
        Switch::new(id)
            .checked(checked)
            .accessibility_label(title)
            .on_change(cx.listener(move |shell, checked, window, cx| {
                callback(shell, *checked, window, cx);
            })),
        ink,
    )
}

fn preference_row(label: impl IntoElement, control: impl IntoElement, ink: Ink) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .py(px(12.))
        .border_t_1()
        .border_color(ink.line)
        .child(div().flex_1().min_w_0().child(label))
        .child(control)
}

impl Shell {
    /// A Tesla service-mode style frame for checking layout and UI states: a
    /// thick red border around the whole window, a vertical label on the left,
    /// and status text along the bottom. None of its elements register a
    /// hitbox, so every control underneath stays clickable.
    fn ui_debug_overlay(
        &self,
        width: f32,
        height: f32,
        scale: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        const EDGE: f32 = 10.;
        let red = rgb(0xE82127);
        let white = rgb(0xFFFFFF);
        let quiet = rgba(0xFFFFFF99);
        let vertical = "U\nI\n\nD\nE\nB\nU\nG\n\nM\nO\nD\nE";
        let size = format!("{} × {}", width.round() as i32, height.round() as i32);
        let cursor = self
            .mouse
            .map(|position| {
                format!(
                    "{}, {}",
                    f32::from(position.x).round() as i32,
                    f32::from(position.y).round() as i32
                )
            })
            .unwrap_or_else(|| "—".into());
        let page = match self.page {
            Page::Home => "Home",
            Page::Workspace => "Workspace",
            Page::Mods => "Mods",
            Page::Projects => "Projects",
            Page::Settings => "Settings",
        };
        let theme = if self.prefs.dark { "Dark" } else { "Light" };
        let row = |label: &str, value: String| {
            div()
                .flex()
                .justify_between()
                .gap(px(8.))
                .child(div().text_color(quiet).child(label.to_owned()))
                .child(div().text_color(white).child(value))
        };
        let owner = cx.entity();
        let hud = div()
            .id("ui-debug-hud")
            .debug_selector(|| "ui-debug-hud".into())
            .absolute()
            .top(px(EDGE + 8.))
            .right(px(EDGE + 8.))
            .w(px(196.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(4.))
            .bg(rgba(0x0B0C_0E99))
            .border_1()
            .border_color(red)
            .font(meta_font())
            .text_size(px(10.))
            .line_height(px(12.))
            .child(row("CURSOR", cursor))
            .child(row("WINDOW", size.clone()))
            .child(row("SCALE", format!("{scale:.2}×")))
            .child(row("THEME", theme.into()))
            .child(row("PAGE", page.into()));
        let top = div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .right(px(0.))
            .h(px(EDGE))
            .bg(red);
        let bottom = div()
            .absolute()
            .bottom(px(0.))
            .left(px(0.))
            .right(px(0.))
            .h(px(EDGE))
            .bg(red);
        let left = div()
            .absolute()
            .top(px(0.))
            .bottom(px(0.))
            .left(px(0.))
            .w(px(EDGE))
            .bg(red);
        let right = div()
            .absolute()
            .top(px(0.))
            .bottom(px(0.))
            .right(px(0.))
            .w(px(EDGE))
            .bg(red);
        div()
            .id("ui-debug")
            .debug_selector(|| "ui-debug".into())
            .absolute()
            .inset_0()
            .child(top)
            .child(bottom)
            .child(left)
            .child(right)
            .child(hud)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _cx| {
                        let owner = owner.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                owner.update(cx, |shell, cx| {
                                    shell.mouse = Some(event.position);
                                    cx.notify();
                                });
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(px(0.))
                    .w(px(EDGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("ui-debug-label")
                            .debug_selector(|| "ui-debug-label".into())
                            .font(meta_font())
                            .text_size(px(9.))
                            .line_height(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(white)
                            .child(vertical),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(EDGE + 8.))
                    .right(px(EDGE + 8.))
                    .bottom(px(0.))
                    .h(px(EDGE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font(meta_font())
                    .text_size(px(9.))
                    .line_height(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(white)
                    .child("VICE")
                    .child(size),
            )
    }

    pub(crate) fn mods_page(
        &self,
        ink: Ink,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.mods_busy.as_ref();
        let busy_label = busy.map(|busy| match busy.action {
            ModsBusyKind::Reading => tf("mods.reading", &[("name", &busy.name)]),
            ModsBusyKind::Installing => tf("mods.installing", &[("name", &busy.name)]),
            ModsBusyKind::Removing => tf("mods.removing", &[("name", &busy.name)]),
        });
        let locked = self.prefs.edit_locked;
        let drop_active = self.mod_drop_active;
        let mut inner = div()
            .w_full()
            .max_w(px(1080.))
            .px(px(32.))
            .pt(px(40.))
            .pb(px(32.))
            .flex()
            .flex_col()
            .child(page_title(&t("nav.mods"), ink));
        let target_root = self.mods_target_root();
        inner = inner.child(
            div()
                .mt(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("mods.col_target"))
                .when_some(
                    target_root.as_ref().map(|path| path.display().to_string()),
                    |row, path| row.child(div().min_w_0().truncate().child(path)),
                )
                .when(target_root.is_none(), |row| {
                    row.child(div().text_color(ink.warning).child(t("mods.no_target")))
                })
                .when(self.project.is_none(), |row| {
                    row.child(
                        action(
                            "mods-choose-folder",
                            t("mods.choose_folder"),
                            cx,
                            |shell, _, cx| shell.pick_mods_folder(cx),
                        )
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.))
                        .disabled(busy.is_some()),
                    )
                }),
        );
        let drop_zone = div()
            .flex_1()
            .min_w_0()
            .h(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_dashed()
            .border_color(ink.line)
            .bg(ink.panel)
            .text_size(px(size::META))
            .text_color(ink.quiet)
            .child(
                Icon::new(gpui_kit::assets::IconName::Package)
                    .with_size(px(size::ICON))
                    .text_color(ink.quiet),
            )
            .child(t("mods.drop"));
        let install = action(
            "mods-install-package",
            t("mods.install_button"),
            cx,
            |shell, _, cx| shell.pick_mod_package(cx),
        )
        .primary()
        .small()
        .h(px(32.))
        .px(px(12.))
        .disabled(busy.is_some());
        inner = inner.child(
            div()
                .mt(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(drop_zone)
                .child(install),
        );
        if let Some(label) = busy_label {
            inner = inner.child(
                div()
                    .mt(px(8.))
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(label),
            );
        }
        if locked {
            inner = inner.child(
                div()
                    .mt(px(8.))
                    .text_size(px(size::META))
                    .text_color(ink.warning)
                    .child(t("mods.edit_locked")),
            );
        }
        if let Some(error) = &self.mods_error {
            inner = inner.child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(ink.line)
                    .bg(ink.panel)
                    .px(px(12.))
                    .py(px(10.))
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .with_size(px(size::ICON))
                            .text_color(ink.error),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(size::META))
                            .whitespace_normal()
                            .child(tf("mods.load_failed", &[("reason", error)])),
                    )
                    .child(
                        action("mods-retry", t("assets.retry"), cx, |shell, _, cx| {
                            shell.reload_mods(cx)
                        })
                        .small()
                        .h(px(size::BUTTON))
                        .px(px(8.))
                        .disabled(busy.is_some()),
                    ),
            );
        } else if self.mods.is_empty() {
            inner = inner.child(
                div()
                    .mt(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .py(px(48.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(ink.line)
                    .bg(ink.panel)
                    .child(
                        Icon::new(gpui_kit::assets::IconName::Package)
                            .with_size(px(28.))
                            .text_color(ink.quiet),
                    )
                    .child(div().text_color(ink.quiet).child(t("mods.empty"))),
            );
        } else {
            let mut list = div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .rounded(px(6.))
                .border_1()
                .border_color(ink.line)
                .bg(ink.panel)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .h(px(28.))
                        .border_b_1()
                        .border_color(ink.line)
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(div().flex_1().min_w_0().child(t("mods.col_name")))
                        .child(div().w(px(72.)).child(t("mods.col_version")))
                        .child(div().w(px(120.)).child(t("mods.col_author")))
                        .child(div().w(px(48.)).text_right().child(t("mods.col_files")))
                        .child(div().w(px(76.)).text_right().child(t("mods.col_size"))),
                );
            let total = self.mods.len();
            for (display_index, installed) in self.mods.iter().rev().enumerate() {
                list = list.child(self.mod_row(display_index, total, installed, ink, cx));
            }
            inner = inner.child(list);
            if let Some(detail) = self.mod_detail(ink, cx) {
                inner = inner.child(detail);
            }
        }
        div()
            .id("mods-page")
            .debug_selector(|| "mods-page".into())
            .size_full()
            .relative()
            .on_drop(cx.listener(|shell, paths: &ExternalPaths, _, cx| {
                if shell.page == Page::Mods {
                    shell.accept_mod_drop(paths.paths(), cx);
                }
            }))
            .on_drag_move(
                cx.listener(|shell, _: &DragMoveEvent<ExternalPaths>, _, cx| {
                    shell.mod_drag_hover(true, cx);
                }),
            )
            .on_file_drop_exit(cx.listener(|shell, _: &FileDropEvent, _, cx| {
                shell.mod_drag_hover(false, cx);
            }))
            .child(inner)
            .when(drop_active, |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(cx.theme().overlay)
                        .child(
                            div()
                                .px(px(24.))
                                .py(px(20.))
                                .rounded(px(8.))
                                .border_1()
                                .border_dashed()
                                .border_color(ink.focus)
                                .bg(ink.panel)
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::Package)
                                        .with_size(px(size::ICON))
                                        .text_color(ink.focus),
                                )
                                .child(div().text_color(ink.text).child(t("mods.drop"))),
                        ),
                )
            })
            .into_any_element()
    }

    fn mod_row(
        &self,
        index: usize,
        total: usize,
        installed: &InstalledMod,
        ink: Ink,
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = self.mod_selected.as_deref() == Some(installed.id.as_str());
        let id = installed.id.clone();
        div()
            .id(("mod-row", index))
            .debug_selector(move || format!("mod-row-{index}"))
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .w_full()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .when(index + 1 < total, |row| {
                row.border_b_1().border_color(ink.line)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::new(gpui_kit::assets::IconName::FileArchive)
                            .with_size(px(size::ICON_SMALL))
                            .text_color(ink.quiet),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(installed.name.clone()),
                    ),
            )
            .child(
                div()
                    .w(px(72.))
                    .truncate()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(if installed.version.is_empty() {
                        "—".to_owned()
                    } else {
                        installed.version.clone()
                    }),
            )
            .child(
                div()
                    .w(px(120.))
                    .truncate()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(if installed.author.is_empty() {
                        "—".to_owned()
                    } else {
                        installed.author.clone()
                    }),
            )
            .child(
                div()
                    .w(px(48.))
                    .text_right()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(installed.operations.len().to_string()),
            )
            .child(
                div()
                    .w(px(76.))
                    .text_right()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .child(mod_size(installed_bytes(installed))),
            )
            .on_click(cx.listener(move |shell, _, _, cx| {
                shell.mod_selected = Some(id.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn mod_detail(&self, ink: Ink, cx: &Context<Self>) -> Option<Div> {
        let selected = self.mod_selected.as_deref()?;
        let index = self
            .mods
            .iter()
            .position(|installed| installed.id == selected)?;
        let installed = &self.mods[index];
        let conflict = crate::mods::later_conflict(&self.mods, index);
        let locked = self.prefs.edit_locked;
        let busy = self.mods_busy.is_some();
        let id = installed.id.clone();
        let remove = action("mods-remove", t("mods.remove"), cx, move |shell, _, cx| {
            shell.start_mod_remove(id.clone(), cx)
        })
        .small()
        .danger()
        .h(px(size::BUTTON))
        .px(px(10.))
        .disabled(locked || busy || conflict.is_some());
        let time = i64::try_from(installed.installed_unix)
            .ok()
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
            .map(|utc| {
                utc.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "—".to_owned());
        let mut meta = Vec::new();
        if !installed.author.is_empty() {
            meta.push(installed.author.clone());
        }
        meta.push(installed.target.clone());
        meta.push(tf("mods.installed_at", &[("time", &time)]));
        meta.push(installed.source_name.clone());
        let mut detail = div()
            .mt(px(20.))
            .rounded(px(6.))
            .border_1()
            .border_color(ink.line)
            .bg(ink.panel)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(size::TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(installed.name.clone()),
                            )
                            .when(!installed.version.is_empty(), |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(size::META))
                                        .text_color(ink.quiet)
                                        .child(installed.version.clone()),
                                )
                            }),
                    )
                    .child(remove),
            )
            .child(
                div()
                    .text_size(px(size::META))
                    .text_color(ink.quiet)
                    .whitespace_normal()
                    .child(meta.join(" · ")),
            );
        if !installed.description.is_empty() {
            detail = detail.child(
                div()
                    .text_color(ink.quiet)
                    .whitespace_normal()
                    .child(installed.description.clone()),
            );
        }
        if let Some((name, path)) = conflict {
            detail = detail.child(
                div()
                    .text_size(px(size::META))
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(tf(
                        "mods.remove_blocked",
                        &[("name", &name), ("path", &path)],
                    )),
            );
        }
        if locked {
            detail = detail.child(
                div()
                    .text_size(px(size::META))
                    .text_color(ink.warning)
                    .child(t("mods.edit_locked")),
            );
        }
        detail = detail.child(
            div()
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("mods.col_files")),
        );
        let mut operations = div()
            .id("mod-detail-operations")
            .flex()
            .flex_col()
            .gap(px(4.))
            .max_h(px(220.))
            .overflow_y_scroll();
        for operation in &installed.operations {
            let (key, color) = match operation.kind {
                InstalledKind::Added => ("mods.added", ink.success),
                InstalledKind::Replaced => ("mods.replaced", ink.warning),
                InstalledKind::Deleted => ("mods.deleted", ink.error),
            };
            operations = operations.child(mod_op_row(
                &t(key),
                color,
                operation.path.clone(),
                operation.bytes,
                None,
                ink,
            ));
        }
        detail.child(operations).into()
    }

    fn mod_review_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.mod_review.as_ref()?;
        let preview = &review.preview;
        let package = &preview.package;
        let total = preview.operations.len();
        let viewport = window.viewport_size();
        let panel_width = (f32::from(viewport.width) - 48.).clamp(360., 600.);
        let list_height = (total as f32 * 24.).clamp(48., 240.);
        let locked = self.prefs.edit_locked;
        let busy = self.mods_busy.is_some();
        let mut meta = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(size::META))
            .text_color(ink.quiet);
        for (label, value) in [
            (t("mods.col_version"), package.metadata.version.clone()),
            (t("mods.col_author"), package.metadata.author.clone()),
            (t("mods.col_target"), package.target.label().to_owned()),
            (t("mods.col_source"), package.file_name.clone()),
        ] {
            if value.is_empty() {
                continue;
            }
            meta = meta.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_none().w(px(64.)).child(label))
                    .child(div().min_w_0().child(value)),
            );
        }
        let counts = tf(
            "mods.counts",
            &[
                ("added", &preview.added.to_string()),
                ("replaced", &preview.replaced.to_string()),
                ("deleted", &preview.deleted.to_string()),
                ("size", &mod_size(preview.total_bytes)),
            ],
        );
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Icon::new(gpui_kit::assets::IconName::Package)
                    .with_size(px(size::ICON))
                    .text_color(ink.quiet),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(size::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf("mods.review_title", &[("name", &package.metadata.name)])),
            );
        let mut body = div().flex().flex_col().gap(px(10.)).child(header);
        if !package.metadata.description.is_empty() {
            body = body.child(
                div()
                    .text_color(ink.quiet)
                    .whitespace_normal()
                    .child(package.metadata.description.clone()),
            );
        }
        body = body.child(meta).child(
            div()
                .text_size(px(size::META))
                .text_color(ink.text)
                .child(counts),
        );
        if preview.conflicts > 0 {
            body = body.child(
                div()
                    .text_size(px(size::META))
                    .text_color(ink.warning)
                    .whitespace_normal()
                    .child(tf(
                        "mods.conflicts",
                        &[("count", &preview.conflicts.to_string())],
                    )),
            );
        }
        body = body.child(
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(ink.line)
                .bg(ink.canvas)
                .overflow_hidden()
                .child(
                    uniform_list(
                        "mod-review-list",
                        total,
                        cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|index| shell.mod_review_row(index, ink, cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&review.scroll)
                    .w_full()
                    .h(px(list_height)),
                ),
        );
        let mut footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(12.))
            .border_t_1()
            .border_color(ink.line);
        if locked {
            footer = footer
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(size::META))
                        .text_color(ink.warning)
                        .child(t("mods.edit_locked")),
                )
                .child(
                    action(
                        "mod-review-unlock",
                        t("editmode.unlock"),
                        cx,
                        |shell, _, cx| shell.toggle_edit_lock(cx),
                    )
                    .small()
                    .h(px(size::BUTTON))
                    .px(px(10.)),
                );
        } else {
            footer = footer.child(div().flex_1());
        }
        footer = footer
            .child(
                action(
                    "mod-review-cancel",
                    t("fileops.cancel"),
                    cx,
                    |shell, window, cx| shell.cancel_mod_review(window, cx),
                )
                .small()
                .h(px(size::BUTTON))
                .px(px(10.)),
            )
            .child(
                action(
                    "mod-review-install",
                    t("mods.install"),
                    cx,
                    |shell, window, cx| shell.start_mod_install(window, cx),
                )
                .primary()
                .small()
                .h(px(size::BUTTON))
                .px(px(12.))
                .disabled(locked || busy),
            );
        body = body.child(footer);
        Some(
            div()
                .id("mod-review-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.cancel_mod_review(window, cx)),
                )
                .child(crate::motion::reveal(
                    "mod-review-window",
                    div()
                        .id("mod-review")
                        .debug_selector(|| "mod-review".into())
                        .track_focus(&self.mod_review_focus)
                        .w(px(panel_width))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .p(px(16.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.cancel_mod_review(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.cancel_mod_review(window, cx)
                        }))
                        .child(body),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn archive_import_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = self.archive_import.as_ref()?;
        let viewport = window.viewport_size();
        let panel_width = (f32::from(viewport.width) - 48.).clamp(340., 520.);
        let title = tf("rpf.import_title", &[("folder", &prompt.base_path)]);
        let summary = tf(
            "rpf.import_summary",
            &[
                ("files", &prompt.files.to_string()),
                ("folders", &prompt.folders.to_string()),
                ("size", &mod_size(prompt.total_bytes)),
            ],
        );
        let conflicts = tf(
            "rpf.import_conflicts",
            &[("count", &prompt.conflicts.to_string())],
        );
        let conflict_preview = (!prompt.conflict_names.is_empty()).then(|| {
            let shown = prompt
                .conflict_names
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ");
            if prompt.conflict_names.len() > 8 {
                format!("{shown} …")
            } else {
                shown
            }
        });
        Some(
            div()
                .id("archive-import-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.cancel_archive_import(window, cx)),
                )
                .child(crate::motion::reveal(
                    "archive-import-window",
                    div()
                        .id("archive-import")
                        .debug_selector(|| "archive-import".into())
                        .track_focus(&prompt.focus)
                        .w(px(panel_width))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .p(px(16.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                shell.cancel_archive_import(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.cancel_archive_import(window, cx)
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::FolderPlus)
                                        .with_size(px(size::ICON))
                                        .text_color(ink.quiet),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(size::TITLE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                ),
                        )
                        .child(div().text_color(ink.text).child(summary))
                        .child(
                            div()
                                .text_size(px(size::META))
                                .text_color(ink.warning)
                                .whitespace_normal()
                                .child(conflicts),
                        )
                        .when_some(conflict_preview, |panel, names| {
                            panel.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(size::META))
                                    .text_color(ink.quiet)
                                    .child(names),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .pt(px(4.))
                                .child(
                                    action(
                                        "archive-import-cancel",
                                        t("fileops.cancel"),
                                        cx,
                                        |shell, window, cx| shell.cancel_archive_import(window, cx),
                                    )
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(10.)),
                                )
                                .child(
                                    action(
                                        "archive-import-skip",
                                        t("rpf.import_skip"),
                                        cx,
                                        |shell, window, cx| {
                                            shell.confirm_archive_import(window, false, cx)
                                        },
                                    )
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(10.)),
                                )
                                .child(
                                    action(
                                        "archive-import-replace",
                                        t("rpf.import_replace"),
                                        cx,
                                        |shell, window, cx| {
                                            shell.confirm_archive_import(window, true, cx)
                                        },
                                    )
                                    .primary()
                                    .small()
                                    .h(px(size::BUTTON))
                                    .px(px(10.)),
                                ),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn mod_review_row(&self, index: usize, ink: Ink, _cx: &Context<Self>) -> Option<AnyElement> {
        let operation = self.mod_review.as_ref()?.preview.operations.get(index)?;
        let (key, color) = match operation.kind {
            PreviewKind::Added => ("mods.added", ink.success),
            PreviewKind::Replaced => ("mods.replaced", ink.warning),
            PreviewKind::Deleted => ("mods.deleted", ink.error),
        };
        Some(
            mod_op_row(
                &t(key),
                color,
                operation.path.clone(),
                operation.bytes,
                operation.conflict.clone(),
                ink,
            )
            .into_any_element(),
        )
    }

    fn command_palette_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = self.command_palette.as_ref()?;
        let count = self.command_palette_actions(cx).len();
        let viewport = window.viewport_size();
        let panel_width = (f32::from(viewport.width) - 48.).clamp(320., 560.);
        let list_height =
            (count as f32 * 32.).clamp(0., (f32::from(viewport.height) - 220.).clamp(120., 380.));
        let body = if count == 0 {
            div()
                .id("command-palette-empty")
                .debug_selector(|| "command-palette-empty".into())
                .px(px(12.))
                .py(px(14.))
                .text_size(px(size::META))
                .text_color(ink.quiet)
                .child(t("command.empty"))
                .into_any_element()
        } else {
            uniform_list(
                "command-palette-list",
                count,
                cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                    let actions = shell.command_palette_actions(cx);
                    range
                        .filter_map(|index| {
                            actions
                                .get(index)
                                .copied()
                                .map(|action| shell.command_palette_row(index, action, ink, cx))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&palette.scroll)
            .w_full()
            .h(px(list_height))
            .into_any_element()
        };
        Some(
            div()
                .id("command-palette-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(88.))
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_command_palette(window, cx)),
                )
                .child(crate::motion::reveal(
                    "command-palette-window",
                    div()
                        .id("command-palette")
                        .debug_selector(|| "command-palette".into())
                        .w(px(panel_width))
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .capture_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "up" | "down" => {
                                    shell.step_command(event.keystroke.key == "down", cx);
                                    cx.stop_propagation();
                                }
                                "enter" => {
                                    shell.run_selected_command(window, cx);
                                    cx.stop_propagation();
                                }
                                "escape" => {
                                    shell.close_command_palette(window, cx);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }))
                        .on_action(cx.listener(|shell, _: &Escape, window, cx| {
                            shell.close_command_palette(window, cx)
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .py(px(8.))
                                .border_b_1()
                                .border_color(ink.line)
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::Command)
                                        .with_size(px(size::ICON))
                                        .text_color(ink.quiet),
                                )
                                .child(
                                    Input::new(&palette.input)
                                        .id("command-palette-input")
                                        .aria_label(t("command.label"))
                                        .appearance(false)
                                        .small()
                                        .flex_1()
                                        .min_w_0(),
                                ),
                        )
                        .child(body),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn command_palette_row(
        &self,
        index: usize,
        action: CommandId,
        ink: Ink,
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = self
            .command_palette
            .as_ref()
            .is_some_and(|palette| palette.selected == index);
        let label = action.label(self);
        div()
            .id(("command-palette-row", index))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .w_full()
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when_some(action.shortcut(), |row, shortcut| {
                row.child(
                    div()
                        .flex_none()
                        .font(meta_font())
                        .text_size(px(size::META))
                        .text_color(ink.quiet)
                        .child(shortcut),
                )
            })
            .on_click(
                cx.listener(move |shell, _, window, cx| shell.run_command(action, window, cx)),
            )
            .into_any_element()
    }

    fn debug_menu_window(
        &self,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.debug_menu {
            return None;
        }
        let viewport = window.viewport_size();
        let panel_width = (f32::from(viewport.width) - 48.).clamp(320., 560.);
        let list_height = (f32::from(viewport.height) - 150.).clamp(160., 460.);
        Some(
            div()
                .id("debug-menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, window, cx| shell.close_debug_menu(window, cx)),
                )
                .child(crate::motion::reveal(
                    "debug-menu-window",
                    div()
                        .id("debug-menu")
                        .debug_selector(|| "debug-menu".into())
                        .role(Role::Alert)
                        .track_focus(&self.debug_menu_focus)
                        .w(px(panel_width))
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .bg(ink.panel)
                        .border_1()
                        .border_color(ink.line)
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "up" | "down" => {
                                    shell.step_debug_menu(event.keystroke.key == "down", cx)
                                }
                                "enter" => {
                                    let index = shell.debug_menu_selected;
                                    shell.activate_debug_target(index, window, cx);
                                }
                                "escape" => shell.close_debug_menu(window, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(16.))
                                .py(px(12.))
                                .border_b_1()
                                .border_color(ink.line)
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::Bug)
                                        .with_size(px(size::ICON))
                                        .text_color(ink.error),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(ink.text)
                                        .truncate()
                                        .child(t("debug.title")),
                                )
                                .child(
                                    Button::new("debug-menu-close")
                                        .icon(Icon::new(IconName::Close).with_size(px(size::ICON)))
                                        .accessibility_label(t("debug.close"))
                                        .tooltip(t("debug.close"))
                                        .tab_stop(true)
                                        .ghost()
                                        .size(px(size::ICON_BUTTON))
                                        .on_click(cx.listener(|shell, _, window, cx| {
                                            shell.close_debug_menu(window, cx)
                                        })),
                                ),
                        )
                        .child(
                            uniform_list(
                                "debug-menu-items",
                                DebugTarget::ALL.len(),
                                cx.processor(move |shell, range: std::ops::Range<usize>, _, cx| {
                                    range
                                        .map(|index| shell.debug_menu_row(index, ink, cx))
                                        .collect()
                                }),
                            )
                            .track_scroll(&self.debug_menu_scroll)
                            .w_full()
                            .h(px(list_height)),
                        ),
                    crate::motion::RISE,
                    window,
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn debug_menu_row(&self, index: usize, ink: Ink, cx: &Context<Self>) -> AnyElement {
        let target = DebugTarget::ALL[index];
        let enabled = target.enabled(self, cx);
        let current = target.is_current(self, cx);
        let selected = self.debug_menu_selected == index;
        let detail = if !enabled {
            target.hint_key().map(t).unwrap_or_default()
        } else if target == DebugTarget::ToggleFrame {
            t(if self.ui_debug {
                "debug.on"
            } else {
                "debug.off"
            })
        } else {
            String::new()
        };
        div()
            .id(("debug-menu-row", index))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_selected(selected)
            .w_full()
            .h(px(30.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .cursor_pointer()
            .when(selected, |row| row.bg(ink.selected))
            .when(!selected, |row| row.hover(move |row| row.bg(ink.hover)))
            .child(
                div()
                    .w(px(6.))
                    .h(px(6.))
                    .flex_none()
                    .rounded_full()
                    .when(current, |dot| dot.bg(ink.focus)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(if enabled { ink.text } else { ink.quiet })
                    .when(selected && enabled, |label| {
                        label.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(t(target.label_key())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .font(meta_font())
                    .text_size(px(size::META))
                    .text_color(if enabled { ink.quiet } else { ink.warning })
                    .child(detail),
            )
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell.debug_menu_selected = index;
                shell.activate_debug_target(index, window, cx);
            }))
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_list_pending {
            self.focus_list_pending = false;
            if self.page == Page::Workspace {
                cx.defer_in(window, |shell, window, cx| {
                    window.focus(&shell.list_focus, cx);
                });
            }
        }
        if let Some(reveal) = self.pending_ijm_reveal.take() {
            cx.defer_in(window, move |shell, window, cx| {
                shell.apply_ijm_reveal(reveal, window, cx);
            });
        }
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        let scale = window.scale_factor();
        let ink = Ink::new(self.prefs.dark);
        let workspace = self.page == Page::Workspace && self.project.is_some();
        let content = match self.page {
            Page::Workspace => self.workspace(window, cx),
            Page::Home => crate::motion::reveal(
                "page-home",
                div().size_full().child(self.home(width, ink, window, cx)),
                crate::motion::RISE,
                window,
                cx,
            ),
            Page::Mods => crate::motion::reveal(
                "page-mods",
                div().size_full().child(self.mods_page(ink, window, cx)),
                crate::motion::RISE,
                window,
                cx,
            ),
            Page::Projects | Page::Settings => {
                let page = if self.page == Page::Projects {
                    self.projects(ink, cx)
                } else {
                    self.settings(ink, cx)
                };
                crate::motion::reveal(
                    if self.page == Page::Projects {
                        "page-projects"
                    } else {
                        "page-settings"
                    },
                    div()
                        .w_full()
                        .max_w(px(704.))
                        .pt(px(40.))
                        .pb(px(32.))
                        .px(px(32.))
                        .child(page),
                    crate::motion::RISE,
                    window,
                    cx,
                )
            }
        };
        div()
            .key_context(if workspace && !self.show_editor {
                "Vice AssetBrowser"
            } else {
                "Vice"
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                shell.eight_ball_key(event, window, cx);
            }))
            .on_key_up(cx.listener(|shell, event: &KeyUpEvent, _, _| {
                shell.eight_ball_key_up(event);
            }))
            .on_action(cx.listener(|shell, _: &CommandPaletteAction, window, cx| {
                if shell.command_palette.is_some() {
                    shell.close_command_palette(window, cx);
                } else if !shell.overlay_open() {
                    shell.open_command_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &FilterAssets, window, cx| {
                if shell.overlay_open() {
                    return;
                }
                if shell.rpf.is_some() {
                    shell.focus_archive_filter(window, cx);
                    return;
                }
                let assets_visible = !shell.show_editor
                    && shell.search.is_none()
                    && shell.hex.is_none()
                    && shell.report.is_none()
                    && shell.hashgen.is_none()
                    && shell.wtd.is_none()
                    && shell.ytd.is_none()
                    && shell.texture_preview.is_none();
                if assets_visible {
                    shell.focus_asset_filter(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &SearchProject, window, cx| {
                if !shell.overlay_open() {
                    shell.open_search(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &HashGenerator, window, cx| {
                if !shell.overlay_open() {
                    shell.open_hash_generator(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &ToggleUiDebug, _, cx| {
                if !shell.overlay_open() {
                    shell.toggle_ui_debug(cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &ToggleDebugMenu, window, cx| {
                if !shell.overlay_open() || shell.debug_menu {
                    shell.toggle_debug_menu(window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &NewProject, window, cx| {
                if !shell.overlay_open() {
                    shell.pick(true, window, cx);
                }
            }))
            .on_action(cx.listener(|shell, _: &OpenProject, window, cx| {
                if !shell.overlay_open() {
                    shell.pick(false, window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .font(ui_font())
            .text_size(px(size::TEXT))
            .line_height(px(size::TEXT_LINE))
            .bg(ink.canvas)
            .text_color(ink.text)
            .child(self.navigation(width, ink, cx))
            .children(self.battle_eye_banner(ink, cx))
            .children(self.recovery_banner(ink, cx))
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .when(workspace, |view| view.overflow_hidden())
                    .when(!workspace, |view| view.overflow_y_scroll())
                    .child(content),
            )
            .children(self.error_banner(ink, window, cx))
            .child(self.status_bar(ink))
            .children(self.command_palette_window(ink, window, cx))
            .children(self.mod_review_window(ink, window, cx))
            .children(self.archive_import_window(ink, window, cx))
            .children(self.sponsor_window(ink, window, cx))
            .children(self.unlock_edit_window(ink, window, cx))
            .children(self.about_window(ink, window, cx))
            .children(self.eight_ball_window(ink, window, cx))
            .children(self.archive_texture_window(ink, window, cx))
            .children(self.new_project_window(ink, cx))
            .children(self.file_prompt_window(ink, window, cx))
            .children(self.delete_prompt_window(ink, window, cx))
            .children(self.debug_menu_window(ink, window, cx))
            // Guard and leak notices render last: their countdown can end the
            // process, so they must stay visible above every other surface.
            .children(self.game_block_window(ink, window, cx))
            .children(self.busted_window(ink, window, cx))
            .children(self.crime_report_overlay(window, cx))
            .when(self.ui_debug, |root| {
                root.child(self.ui_debug_overlay(width, height, scale, cx))
            })
    }
}
