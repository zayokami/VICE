use crate::search::{SearchHit, SearchScope};
use crate::shell::{DeleteTarget, Feedback, Page, Shell};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, ElementId, Entity, Focusable, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Point, TestAppContext, VisualTestContext, Window, WindowBounds,
    WindowOptions, point, px, size,
    test::{ClickOptions, TestEventExt, TestWindowExt},
};
use std::{fs, path::Path};
use tempfile::tempdir;
use vice_core::{Game, MANIFEST, Preferences, Project, Recent, ResourceHeader, SettingsStore};

fn open_shell(cx: &mut TestAppContext, directory: &Path) -> (AnyWindowHandle, Entity<Shell>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::editor::init(cx);
        crate::bind_project_keys(cx);
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Point::default(),
            size(px(1100.), px(680.)),
        ))),
        ..Default::default()
    };
    crate::test_window::open_test_window(cx, options, |window, cx| {
        cx.new(|cx| {
            let mut shell = Shell::new(SettingsStore(directory.join("settings")), cx);
            // Most tests exercise editing, so they start with Edit Mode on.
            // The lock itself is covered by its own tests below.
            shell.prefs.edit_locked = false;
            let owner = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                owner
                    .update(cx, |shell, cx| shell.confirm_window_close(window, cx))
                    .unwrap_or(true)
            });
            window.focus(&shell.focus, cx);
            shell
        })
    })
}

fn open_assets(
    cx: &mut TestAppContext,
    directory: &Path,
    count: usize,
) -> (AnyWindowHandle, Entity<Shell>) {
    open_assets_for_game(cx, directory, count, Game::GtaVi)
}

fn open_assets_for_game(
    cx: &mut TestAppContext,
    directory: &Path,
    count: usize,
    game: Game,
) -> (AnyWindowHandle, Entity<Shell>) {
    let project = Project::create_for_game(&directory.join("demo"), game).unwrap();
    let assets = project.root.join("assets");
    fs::create_dir(&assets).unwrap();
    for i in 0..count {
        fs::write(assets.join(format!("shot-{i:02}.dat")), b"asset").unwrap();
    }

    let (handle, shell) = open_shell(cx, directory);
    cx.update_window(handle, |_, window, cx| {
        let game_id = match game {
            Game::GtaIv => "game-gta-iv",
            Game::GtaVLegacy => "game-gta-v-legacy",
            Game::GtaVEnhanced => "game-gta-v-enhanced",
            Game::GtaVi => "game-gta-vi",
            _ => "game-gta-vi",
        };
        window.click(game_id, cx);
        window.click("open", cx);
    })
    .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![project.manifest_path.clone()]));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.click("dir:assets", cx))
        .unwrap();
    cx.run_until_parked();
    (handle, shell)
}

fn navigate_new_project(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    shell: &Entity<Shell>,
    folder: &Path,
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let input = shell
            .read(cx)
            .new_project
            .as_ref()
            .expect("the new project dialog")
            .path_input
            .clone();
        input.update(cx, |state, cx| {
            state.set_value(folder.display().to_string(), window, cx)
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn set_new_project_name(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    shell: &Entity<Shell>,
    name: &str,
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let input = shell
            .read(cx)
            .new_project
            .as_ref()
            .expect("the new project dialog")
            .name_input
            .clone();
        input.update(cx, |state, cx| state.set_value(name, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn new_project_shortcut_on_home_requests_a_game_without_creating_files(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-n", cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(!cx.did_prompt_for_new_path());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Home);
        assert_eq!(shell.selected_game, None);
        assert!(shell.project.is_none());
        assert!(matches!(
            shell.feedback,
            Feedback::Status("status.select_game_first")
        ));
    });
    assert!(fs::read_dir(temp.path()).unwrap().next().is_none());
}

#[gpui_kit::test]
fn created_project_persists_the_selected_game_and_restores_it_from_home(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let game_dir = temp.path().join("game");
    fs::create_dir(&game_dir).unwrap();
    let root = game_dir.join("harbor");
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(shell.read(cx).page == Page::Home);
        assert_eq!(shell.read(cx).selected_game, None);
        assert!(window.try_find("game-generic").is_none());
        for _ in 0..32 {
            if window.find("game-gta-vi").focused() == Some(true) {
                break;
            }
            window.focus_next(cx);
            window.render_frame(cx);
        }
        assert_eq!(window.find("game-gta-vi").focused(), Some(true));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_new_path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(shell.read(cx).page == Page::Workspace);
        assert_eq!(shell.read(cx).selected_game, Some(Game::GtaVi));
        assert!(shell.read(cx).project.is_none());
        assert!(window.try_find("game-gta-vi").is_none());
        assert!(window.find("open").visible());
        window.press("ctrl-shift-n", cx);
        window.render_frame(cx);
        assert!(shell.read(cx).new_project.is_some());
    })
    .unwrap();
    navigate_new_project(cx, handle, &shell, &game_dir);
    set_new_project_name(cx, handle, &shell, "harbor");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("new-project-create", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let manifest = root.join(MANIFEST);
    let saved = Project::open(&manifest).unwrap();
    assert_eq!(saved.game, Game::GtaVi);
    cx.read(|cx| {
        let shell = shell.read(cx);
        let active = shell.project.as_ref().unwrap();
        assert!(shell.page == Page::Workspace);
        assert_eq!(shell.selected_game, Some(saved.game));
        assert_eq!(active.id, saved.id);
        assert_eq!(active.manifest_path, manifest);
        assert_eq!(shell.store.history().unwrap()[0].path, manifest);
    });

    // A recent project must restore its saved game even after selecting a different one.
    cx.simulate_window_resize(handle, size(px(1100.), px(800.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("Home", cx);
        window.click("game-max-payne-3", cx);
        assert_eq!(shell.read(cx).selected_game, Some(Game::MaxPayne3));
        assert!(shell.read(cx).project.is_none());
        window.click("Home", cx);
        window.click(("recent", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Workspace);
        assert_eq!(shell.selected_game, Some(Game::GtaVi));
        assert_eq!(shell.project.as_ref().unwrap().id, saved.id);
    });
}

#[gpui_kit::test]
fn opening_a_manifest_restores_its_game_over_the_picker_selection(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let saved = Project::create_for_game(&temp.path().join("other"), Game::Generic).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("game-gta-vi", cx);
        assert_eq!(shell.read(cx).selected_game, Some(Game::GtaVi));
        window.click("open", cx);
    })
    .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![saved.manifest_path.clone()]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Workspace);
        assert_eq!(shell.selected_game, Some(Game::Generic));
        let active = shell.project.as_ref().unwrap();
        assert_eq!(active.id, saved.id);
        assert_eq!(active.manifest_path, saved.manifest_path);
    });
}

#[gpui_kit::test]
fn home_lists_every_game_and_a_new_title_restores_its_workspace(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let saved = Project::create_for_game(&temp.path().join("frontier"), Game::Rdr2).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let choices = [
            ("game-gta-iv", "Grand Theft Auto IV, The Complete Edition"),
            ("game-gta-v-legacy", "Grand Theft Auto V Legacy"),
            ("game-gta-v-enhanced", "Grand Theft Auto V Enhanced"),
            ("game-gta-vi", "Grand Theft Auto VI, PC release not out yet"),
            ("game-rdr", "Red Dead Redemption, Includes Undead Nightmare"),
            ("game-rdr-2", "Red Dead Redemption 2"),
            ("game-max-payne-3", "Max Payne 3"),
        ];
        for (id, label) in choices {
            let choice = window.find(id);
            assert!(choice.visible(), "{id}");
            assert_eq!(choice.label(), Some(label));
        }
        assert!(window.try_find("game-generic").is_none());
        window.click("game-max-payne-3", cx);
        assert_eq!(shell.read(cx).selected_game, Some(Game::MaxPayne3));
        window.click("open", cx);
    })
    .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![saved.manifest_path.clone()]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Workspace);
        assert_eq!(shell.selected_game, Some(Game::Rdr2));
        assert_eq!(shell.project.as_ref().unwrap().id, saved.id);
    });
}

#[gpui_kit::test]
fn home_puts_recent_projects_beside_the_games_on_wide_windows(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, _) = open_assets(cx, temp.path(), 1);
    cx.simulate_window_resize(handle, size(px(1280.), px(800.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("Home", cx);
        window.render_frame(cx);
        assert!(window.find("open").visible());
        // Choosing a game leads to New Project, so Home keeps only the open action.
        assert!(window.try_find("new").is_none());
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    let title = view.debug_bounds("home-title").expect("page title");
    let column = view
        .debug_bounds("home-recent-column")
        .expect("recent column rule");
    let recent = view.debug_bounds("home-recent").expect("recent column");
    // The right-hand column starts well past the narrow single-column width,
    // hugs the page's right edge, and carries a rule between the two areas.
    assert!(recent.left() > px(560.), "{:?}", recent.left());
    assert!(recent.right() >= title.right() - px(1.), "{recent:?}");
    assert!(column.left() < recent.left(), "{column:?}");
    assert!(column.size.height > recent.size.height, "{column:?}");
}

#[gpui_kit::test]
fn home_game_sections_collapse_and_stay_collapsed_after_restart(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("section:Red Dead Redemption").expanded(),
            Some(true)
        );
        assert!(window.find("game-rdr-2").visible());
        window.click("section:Red Dead Redemption", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("section:Red Dead Redemption").expanded(),
            Some(false)
        );
        assert!(window.try_find("game-rdr").is_none());
        assert!(window.try_find("game-rdr-2").is_none());
        assert!(window.find("game-gta-iv").visible());
    })
    .unwrap();
    let saved = cx.read(|cx| shell.read(cx).store.preferences().unwrap());
    assert_eq!(saved.collapsed_sections, ["Red Dead Redemption"]);

    let (handle, _) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("game-rdr-2").is_none());
        window.click("section:Red Dead Redemption", cx);
        window.render_frame(cx);
        assert!(window.find("game-rdr-2").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn home_titles_and_game_rows_share_one_left_edge(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, _) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    let page = view.debug_bounds("home-title").unwrap().left();
    for selector in [
        "section-title:Grand Theft Auto",
        "section-title:Red Dead Redemption",
        "section-title:other",
    ] {
        let title = view.debug_bounds(selector).unwrap();
        // The title text follows a 16 px disclosure arrow and an 8 px gap.
        assert_eq!(title.left(), page + px(24.), "{selector}");
    }
}

#[gpui_kit::test]
fn edit_mode_starts_locked_and_unlocking_asks_with_an_opt_out(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.set_edit_locked(true, cx));
        window.render_frame(cx);
        assert!(shell.read(cx).prefs.edit_locked);
        window.click("edit-mode", cx);
        window.render_frame(cx);
        assert!(window.try_find("unlock-edit-confirm").is_some());
        // Keep locked leaves everything as it was.
        window.click("stay-locked", cx);
        window.render_frame(cx);
        assert!(window.try_find("unlock-edit-confirm").is_none());
        assert!(shell.read(cx).prefs.edit_locked);
        // Unlock with the opt-out chosen.
        window.click("edit-mode", cx);
        window.render_frame(cx);
        window.click("unlock-dont-ask", cx);
        window.click("unlock-edit-confirm", cx);
    })
    .unwrap();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(!shell.prefs.edit_locked);
        let prefs = shell.store.preferences().unwrap();
        assert!(!prefs.edit_locked);
        assert!(!prefs.edit_lock_prompt);
    });
    // With the prompt off, locking and unlocking no longer asks.
    cx.update_window(handle, |_, window, cx| {
        window.click("edit-mode", cx);
        assert!(shell.read(cx).prefs.edit_locked);
        window.click("edit-mode", cx);
        window.render_frame(cx);
        assert!(window.try_find("unlock-edit-confirm").is_none());
        assert!(!shell.read(cx).prefs.edit_locked);
    })
    .unwrap();
}

#[gpui_kit::test]
fn edit_mode_off_keeps_the_editor_read_only(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        shell.update(cx, |shell, cx| shell.set_edit_locked(true, cx));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let editor = shell.read(cx).editor.clone().unwrap();
        assert!(editor.read(cx).read_only);
        let before = editor.read(cx).active_text(cx).unwrap();
        window.input("x", cx);
        window.press("ctrl-s", cx);
        assert_eq!(editor.read(cx).active_text(cx).unwrap(), before);
        assert!(!editor.read(cx).is_dirty(cx));
    })
    .unwrap();
}

#[gpui_kit::test]
fn about_window_fits_at_the_minimum_window_size(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.simulate_window_resize(handle, size(px(660.), px(440.)));
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.open_about(window, cx));
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    let bounds = view.debug_bounds("about-window").expect("about window");
    assert!(bounds.top() >= px(0.));
    assert!(bounds.bottom() <= px(440.));
    assert!(bounds.left() >= px(0.));
    assert!(bounds.right() <= px(660.));
}

#[gpui_kit::test]
fn settings_opens_an_about_window_with_license_notices(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.open_about(window, cx));
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("about-window").is_some());
    // The contact row, MIT text, and the third-party section are present.
    assert!(view.debug_bounds("about-email").is_some());
    assert!(view.debug_bounds("about-license").is_some());
    assert!(view.debug_bounds("about-disclaimer").is_some());
    assert!(view.debug_bounds("about-notices").is_some());
    assert!(view.debug_bounds("about-acknowledgements").is_some());
    // Groups collapse like disclosure sections.
    assert!(view.debug_bounds("about-deps-0").is_some());
    view.update(|window, cx| {
        window.click("about-group-ui", cx);
        window.render_frame(cx);
    });
    assert!(view.debug_bounds("about-deps-0").is_none());
    // Clicking inside the window must not dismiss it.
    assert!(view.debug_bounds("about-window").is_some());
    // The license box arms its scrolling on the first click and disarms on the next.
    let license = view.debug_bounds("about-license").unwrap().center();
    view.update(|window, cx| {
        window.pointer_down(license, MouseButton::Left, cx);
        window.pointer_up(license, MouseButton::Left, cx);
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).about_license_scroll));
    view.update(|window, cx| {
        window.pointer_down(license, MouseButton::Left, cx);
        window.pointer_up(license, MouseButton::Left, cx);
        window.render_frame(cx);
    });
    assert!(!cx.read(|cx| shell.read(cx).about_license_scroll));
    assert!(view.debug_bounds("about-window").is_some());
    // Escape closes it.
    view.update(|window, cx| {
        window.press("escape", cx);
        window.render_frame(cx);
    });
    assert!(view.debug_bounds("about-window").is_none());
}

#[gpui_kit::test]
fn command_palette_filters_and_runs_commands(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("command-palette-open", cx);
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).command_palette.is_some()));
    assert!(view.debug_bounds("command-palette").is_some());
    view.update(|window, cx| {
        window.press("down", cx);
        window.press("escape", cx);
    });
    assert!(cx.read(|cx| shell.read(cx).command_palette.is_none()));

    view.update(|window, cx| window.press("ctrl-shift-p", cx));
    assert!(cx.read(|cx| shell.read(cx).command_palette.is_some()));
    view.update(|window, cx| {
        window.input("zzzz", cx);
        window.render_frame(cx);
    });
    assert!(view.debug_bounds("command-palette-empty").is_some());
    view.update(|window, cx| {
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
        window.render_frame(cx);
        for _ in 0..4 {
            window.press("down", cx);
        }
        window.press("enter", cx);
    });
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Settings);
        assert!(shell.command_palette.is_none());
    });
}

#[gpui_kit::test]
fn global_shortcuts_stay_inert_while_a_modal_is_open(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.open_about(window, cx));
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.press("ctrl-shift-f", cx);
        window.render_frame(cx);
    });
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.about_open);
        assert!(shell.page == Page::Settings);
    });
    assert!(view.debug_bounds("about-window").is_some());
    view.update(|window, cx| window.press("escape", cx));
    assert!(cx.read(|cx| !shell.read(cx).about_open));
}

#[gpui_kit::test]
fn delete_and_unlock_prompts_close_with_escape(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create(&temp.path().join("demo")).unwrap();
    fs::write(project.root.join("file.txt"), b"x").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_delete_at(
                Path::new("file.txt").to_owned(),
                vice_core::EntryKind::File,
                cx,
            );
        });
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).delete_prompt.is_some()));
    view.update(|window, cx| window.press("escape", cx));
    assert!(cx.read(|cx| shell.read(cx).delete_prompt.is_none()));

    view.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.prefs.edit_locked = true;
            shell.toggle_edit_lock(cx);
        });
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).unlock_prompt));
    view.update(|window, cx| window.press("escape", cx));
    assert!(cx.read(|cx| !shell.read(cx).unlock_prompt));
}

#[gpui_kit::test]
fn switching_projects_clears_open_file_prompts(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let first = Project::create(&temp.path().join("first")).unwrap();
    fs::write(first.root.join("a.txt"), b"a").unwrap();
    let second = Project::create(&temp.path().join("second")).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(first.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_delete_at(
                Path::new("a.txt").to_owned(),
                vice_core::EntryKind::File,
                cx,
            );
            assert!(shell.delete_prompt.is_some());
            shell.load(second.manifest_path.clone(), None, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(shell.read(cx).delete_prompt.is_none()));
}

#[gpui_kit::test]
fn tree_prompts_target_the_explicit_folder(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create(&temp.path().join("demo")).unwrap();
    fs::create_dir(project.root.join("textures")).unwrap();
    fs::write(project.root.join("file.txt"), b"x").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_delete_at(
                Path::new("textures").to_owned(),
                vice_core::EntryKind::Directory,
                cx,
            );
        });
    })
    .unwrap();
    cx.read(|cx| {
        let prompt = shell.read(cx).delete_prompt.as_ref().unwrap();
        assert_eq!(prompt.name, "textures");
        assert!(matches!(
            &prompt.target,
            DeleteTarget::Project(path) if path == Path::new("textures")
        ));
    });
}

#[gpui_kit::test]
fn a_running_game_makes_vice_show_a_closing_notice(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("game-block").is_none());
        shell.update(cx, |shell, cx| shell.block_for_game("FiveM.exe".into(), cx));
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    // The blocking notice names the notice and offers the immediate exit.
    assert!(view.debug_bounds("game-block").is_some());
    assert!(view.update(|window, _| window.find("quit-now").visible()));
}

#[gpui_kit::test]
fn settings_shows_the_sponsor_codes(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.open_sponsor(window, cx));
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("sponsor-window").is_some());
    for id in ["sponsor-btc", "sponsor-eth", "sponsor-sol"] {
        let bounds = view.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
        assert!(
            bounds.size.width > px(100.) && bounds.size.height > px(100.),
            "{id}"
        );
    }
    // Escape closes the window and returns to the page.
    view.update(|window, cx| {
        let focus = shell.read(cx).sponsor_focus.clone();
        window.focus(&focus, cx);
        window.press("escape", cx);
        window.render_frame(cx);
    });
    assert!(view.debug_bounds("sponsor-window").is_none());
}

#[gpui_kit::test]
fn settings_remember_editor_background_and_startup_choices(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| {
            shell.set_editor_soft_wrap(true, window, cx);
            shell.set_editor_whitespace(true, window, cx);
            shell.set_edit_lock_prompt(false, cx);
            shell.set_show_background_activity(false, cx);
            shell.set_reopen_last_project(true, cx);
            shell.set_use_local_archive_keys(false, cx);
            shell.set_background_jobs(Some(32), cx);
        });
    })
    .unwrap();
    let saved = cx.read(|cx| shell.read(cx).store.preferences().unwrap());
    assert!(saved.editor_soft_wrap);
    assert!(saved.editor_whitespace);
    assert!(!saved.edit_lock_prompt);
    assert!(!saved.show_background_activity);
    assert!(saved.reopen_last_project);
    assert!(!saved.use_local_archive_keys);
    assert_eq!(saved.background_jobs, Some(32));
    assert_eq!(cx.read(|cx| shell.read(cx).scheduler.max_running()), 32);
}

#[gpui_kit::test]
fn reopening_the_last_project_at_startup_restores_it(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVi).unwrap();
    let store = SettingsStore(temp.path().join("settings"));
    store
        .save_preferences(&Preferences {
            reopen_last_project: true,
            ..Preferences::default()
        })
        .unwrap();
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    store.save_history(&history).unwrap();

    let (handle, shell) = open_shell(cx, temp.path());
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.project.as_ref().map(|project| project.id),
            Some(project.id)
        );
        assert!(matches!(shell.page, Page::Workspace));
    });
}

#[gpui_kit::test]
fn settings_star_opens_the_repository(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        shell.update(cx, |shell, cx| shell.open_repository(cx));
    })
    .unwrap();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/zayokami/VICE")
    );
}

#[gpui_kit::test]
fn settings_switch_the_interface_language_and_remember_it(cx: &mut TestAppContext) {
    use crate::i18n::{self as i18n_api, Language};

    let temp = tempdir().unwrap();
    let locales = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        // Language and theme are dropdowns showing the current value; the first
        // launch follows the system language, so compute the expected labels.
        let current = crate::i18n::language().native_name();
        assert_eq!(window.find("language").label(), Some(current));
        assert_eq!(
            window.find("theme").label(),
            Some(crate::i18n::t("settings.dark").as_str())
        );
        window.click("language", cx);
        window.render_frame(cx);
        assert!(window.try_find("popup-menu").is_some());
        window.press("escape", cx);
        window.render_frame(cx);
        i18n_api::set_language(Language::English, Some(&locales)).unwrap();
        i18n_api::set_language(Language::SimplifiedChinese, Some(&locales)).unwrap();
        shell.update(cx, |shell, cx| {
            shell.prefs.language = Some("zh-CN".into());
            shell.save_prefs(cx);
        });
        window.render_frame(cx);
        assert_eq!(window.find("language").label(), Some("简体中文"));
        assert_eq!(window.find("theme").label(), Some("深色"));
        assert_eq!(window.find("Home").label(), Some("主页"));
        i18n_api::set_language(Language::Russian, Some(&locales)).unwrap();
        window.render_frame(cx);
        assert_eq!(window.find("Home").label(), Some("Главная"));
        assert_eq!(window.find("theme").label(), Some("Тёмная"));
        i18n_api::set_language(Language::English, None).unwrap();
    })
    .unwrap();
    let saved = cx.read(|cx| shell.read(cx).store.preferences().unwrap());
    assert_eq!(saved.language.as_deref(), Some("zh-CN"));
}

#[gpui_kit::test]
fn sha256_reference_reports_match_and_mismatch_and_survives_switching_files(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::input::InputState;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    // SHA-256 of the fixture bytes b"asset".
    let expected = "d59386e0ae435e292fbe0ebcdb954b75ed5fb3922091277cb19f798fc5d50718".to_owned();
    let set_reference = |cx: &mut TestAppContext, text: String| {
        cx.update_window(handle, |_, window, cx| {
            let input: Entity<InputState> =
                shell.read(cx).sha_reference.as_ref().unwrap().input.clone();
            input.update(cx, |input, cx| input.set_value(text, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
    };
    let verdict = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window
                .find("sha256-verdict")
                .label()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap()
    };
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        window.render_frame(cx);
        window.click("compare-sha256", cx);
    })
    .unwrap();
    // Uppercase, grouped, and prefixed references are accepted before the file is hashed.
    set_reference(cx, format!("SHA256: {}", expected.to_uppercase()));
    assert_eq!(
        verdict(cx),
        "Calculate the SHA-256 to compare it with the reference."
    );
    cx.update_window(handle, |_, window, cx| window.click("calculate-sha256", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(verdict(cx), "Matches the reference.");
    set_reference(cx, "0".repeat(64));
    assert_eq!(verdict(cx), "Does not match the reference.");
    set_reference(cx, "abc".into());
    assert_eq!(verdict(cx), "A SHA-256 has 64 hexadecimal digits.");
    // The reference stays while another file is selected and hashed.
    set_reference(cx, expected.clone());
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        window.render_frame(cx);
        window.click("calculate-sha256", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(verdict(cx), "Matches the reference.");
}

#[gpui_kit::test]
fn checksum_report_hashes_the_current_folder_and_copies_its_lines(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    let nested = temp.path().join("demo/assets/stream/models");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("crane.ydr"), b"asset").unwrap();
    // A file outside the reported folder stays out of the report.
    fs::create_dir(temp.path().join("demo/meta")).unwrap();
    fs::write(temp.path().join("demo/meta/handling.meta"), b"asset").unwrap();

    cx.update_window(handle, |_, window, cx| window.click("checksum-report", cx))
        .unwrap();
    cx.run_until_parked();

    // SHA-256 of the fixture bytes b"asset".
    let digest = "d59386e0ae435e292fbe0ebcdb954b75ed5fb3922091277cb19f798fc5d50718";
    let line = |path: std::path::PathBuf| format!("{digest}  {}\n", path.display());
    let expected = [
        line(Path::new("assets").join("shot-00.dat")),
        line(Path::new("assets").join("shot-01.dat")),
        line(
            Path::new("assets")
                .join("stream")
                .join("models")
                .join("crane.ydr"),
        ),
    ]
    .concat();
    let paths = cx.read(|cx| {
        let shell = shell.read(cx);
        let report = shell.report.as_ref().unwrap();
        assert!(report.running.is_none());
        assert_eq!((report.done, report.failed, report.unreadable), (3, 0, 0));
        assert!(
            report
                .rows
                .iter()
                .all(|row| { matches!(&row.digest, Some(Ok(value)) if value == digest) })
        );
        assert_eq!(report.copy_text(), expected);
        report
            .rows
            .iter()
            .map(|row| row.path.to_string_lossy().replace('\\', "/"))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        paths,
        [
            "assets/shot-00.dat",
            "assets/shot-01.dat",
            "assets/stream/models/crane.ydr",
        ]
    );

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("report-view").is_some());
    view.update(|window, cx| window.click("report-copy", cx));
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().unwrap().text())
            .unwrap(),
        expected
    );
    cx.update_window(handle, |_, window, cx| window.click("report-close", cx))
        .unwrap();
    assert!(cx.read(|cx| shell.read(cx).report.is_none()));
}

#[gpui_kit::test]
fn checksum_report_says_when_the_folder_has_no_files(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 0);
    cx.update_window(handle, |_, window, cx| window.click("checksum-report", cx))
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let report = shell.read(cx).report.as_ref().unwrap();
        assert!(report.rows.is_empty());
        assert!(report.running.is_none());
        assert!(report.error.is_none());
    });
}

#[gpui_kit::test]
fn selecting_a_resource_shows_its_header_in_properties(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RSC7");
    bytes.extend_from_slice(&165u32.to_le_bytes());
    bytes.extend_from_slice(&0xA002_0000u32.to_le_bytes());
    bytes.extend_from_slice(&0x5000_0000u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 100]);
    fs::write(temp.path().join("demo/assets/crane.ydr"), bytes).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/crane.ydr").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("resource-section").is_some());
    let version =
        view.update(|window, _| window.find("resource-version").label().map(str::to_owned));
    assert_eq!(version, Some("165 (0xA5)".into()));
    cx.read(|cx| {
        let Some(state) = &shell.read(cx).headers else {
            panic!("the file headers were not read");
        };
        let Some(Ok(headers)) = &state.result else {
            panic!("the file headers could not be read");
        };
        let Some(ResourceHeader::Rsc7(info)) = &headers.resource else {
            panic!("expected an RSC7 header");
        };
        assert_eq!(
            (info.system_size, info.graphics_size, info.body_size),
            (8192, 0, 100)
        );
    });

    // A plain file drops the section and the stored header.
    view.update(|window, cx| {
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("resource-section").is_none());
    assert!(cx.read(|cx| {
        let shell = shell.read(cx);
        shell.headers.as_ref().is_some_and(
            |state| matches!(&state.result, Some(Ok(headers)) if headers.resource.is_none()),
        )
    }));
}

#[gpui_kit::test]
fn replaces_and_adds_img3_entries_with_a_backup(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 0, Game::GtaIv);
    fs::write(
        temp.path().join("demo/assets/script.img"),
        crate::rpf::tests::sample_img3(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/script.img").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 0usize), cx));

    let replacement = b"img replacement".to_vec();
    let replacement_file = temp.path().join("replacement.bin");
    fs::write(&replacement_file, &replacement).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement_file.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/script.img");
    assert!(path.with_file_name("script.img.vice.bak").is_file());
    let archive = crate::rpf::parse_img3(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(archive.entries[1].name, "hello.txt");
    assert_eq!(archive.entries[1].size(), Some(replacement.len() as u32));

    let added_file = temp.path().join("second.bin");
    fs::write(&added_file, b"second").unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![added_file.clone()]));
    cx.run_until_parked();
    let archive = crate::rpf::parse_img3(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(archive.entries.len(), 3);
    assert_eq!(archive.entries[2].name, "second.bin");

    view.update(|window, cx| {
        window.render_frame(cx);
        window.click(("rpf-row", 1usize), cx);
    });
    shell.update(cx, |shell, cx| shell.open_archive_delete_prompt(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.confirm_delete(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let archive = crate::rpf::parse_img3(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(archive.entries.len(), 2);
    assert_eq!(archive.entries[1].name, "hello.txt");
}

#[gpui_kit::test]
fn selecting_an_rsc5_resource_shows_its_header_in_properties(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let bytes = crate::wtd::tests::sample_wtd();
    fs::write(temp.path().join("demo/assets/wall.wtd"), &bytes).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("resource-section").is_some());
    let format = view.update(|window, _| window.find("resource-format").label().map(str::to_owned));
    assert_eq!(format, Some("RSC5".into()));
    let resource_type =
        view.update(|window, _| window.find("resource-type").label().map(str::to_owned));
    assert_eq!(resource_type, Some("Texture dictionary (0x8)".into()));
    let codec = view.update(|window, _| window.find("resource-codec").label().map(str::to_owned));
    assert_eq!(codec, Some("Deflate (0xDA78)".into()));
    cx.read(|cx| {
        let Some(state) = &shell.read(cx).headers else {
            panic!("the file headers were not read");
        };
        let Some(Ok(headers)) = &state.result else {
            panic!("the file headers could not be read");
        };
        let Some(ResourceHeader::Rsc5(info)) = &headers.resource else {
            panic!("expected an RSC5 header");
        };
        assert_eq!(info.resource_type, 8);
        assert_eq!(info.codec, 0xDA78);
        assert_eq!((info.system_size, info.graphics_size), (512, 512));
        assert_eq!(info.body_size, bytes.len() as u64 - 14);
    });
}

#[gpui_kit::test]
fn selecting_an_rdr_resource_shows_its_header(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, _shell) = open_assets(cx, temp.path(), 1);
    let body = crate::rdr::tests::sample_action_tree_body();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RSC\x05");
    bytes.extend_from_slice(&0x1FB7_D21Eu32.to_le_bytes());
    bytes.extend_from_slice(&0xC000_0818u32.to_le_bytes());
    bytes.extend_from_slice(&crate::rdr::tests::zstd_frame(&body));
    fs::write(temp.path().join("demo/assets/hawk.wat"), bytes).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/hawk.wat").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("resource-section").is_some());
    let format = view.update(|window, _| window.find("resource-format").label().map(str::to_owned));
    assert_eq!(format, Some("RSC5 (RDR)".into()));
    let resource_type =
        view.update(|window, _| window.find("resource-type").label().map(str::to_owned));
    assert_eq!(resource_type, Some("0x1FB7D21E".into()));
    let root = view.update(|window, _| window.find("resource-rdr-root").label().map(str::to_owned));
    assert_eq!(root, Some("Bank (3)".into()));
    let name = view.update(|window, _| window.find("resource-rdr-name").label().map(str::to_owned));
    assert_eq!(name, Some("0x53622F77".into()));
    let counts = view.update(|window, _| {
        window
            .find("resource-rdr-counts")
            .label()
            .map(str::to_owned)
    });
    assert_eq!(
        counts,
        Some("2 child nodes · 3 conditions · 4 tracks".into())
    );
}

#[gpui_kit::test]
fn selecting_a_wdr_shows_its_drawable_metadata(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/model.wdr"),
        crate::wdr::tests::sample_wdr(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/model.wdr").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("model-section").is_some());
    let shaders = view.update(|window, _| window.find("model-shaders").label().map(str::to_owned));
    assert_eq!(shaders, Some("1".into()));
    let vertices =
        view.update(|window, _| window.find("model-vertices").label().map(str::to_owned));
    assert_eq!(vertices, Some("4".into()));
    cx.read(|cx| {
        let Some(state) = &shell.read(cx).headers else {
            panic!("the file headers were not read");
        };
        let Some(Ok(headers)) = &state.result else {
            panic!("the file headers could not be read");
        };
        let Some(Ok(model)) = &headers.model else {
            panic!("expected parsed drawable metadata");
        };
        assert_eq!(model.lods, 1);
        assert_eq!(model.models, 1);
        assert_eq!(model.shaders.len(), 1);
        assert_eq!(model.shaders[0].name, "gta_normal");
        assert_eq!(model.textures, vec!["wall".to_owned()]);
        assert_eq!((model.vertices, model.indices, model.faces), (4, 6, 2));
    });

    view.update(|window, cx| window.click("model-preview", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("model-view").is_some());
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .model_preview
            .as_ref()
            .expect("the model preview should be open");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert!(preview.image.is_some());
        let mesh = preview.mesh.as_ref().expect("the decoded mesh");
        assert_eq!(mesh.positions.len(), 4);
        assert_eq!(mesh.triangles.len(), 2);
    });
    view.update(|window, cx| window.click("model-close", cx));
    assert!(cx.read(|cx| shell.read(cx).model_preview.is_none()));
}

#[gpui_kit::test]
fn renames_a_wtd_texture(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/wall.wtd"),
        crate::wtd::tests::sample_wtd(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_wtd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("wtd-rename", cx));
    cx.run_until_parked();
    view.update(|window, cx| {
        window.render_frame(cx);
        window.input("brick", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    assert!(path.with_file_name("wall.wtd.vice.bak").is_file());
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "brick");
}

#[gpui_kit::test]
fn deletes_a_wtd_texture_after_confirmation(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let base = crate::wtd::parse(&crate::wtd::tests::sample_wtd()).unwrap();
    let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
    let two = base
        .add_textures_from_dds(&[("brick".into(), dds)])
        .unwrap();
    fs::write(temp.path().join("demo/assets/wall.wtd"), two).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_wtd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("wtd-delete", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("delete-prompt").is_some());
    view.update(|window, cx| window.click("delete-confirm", cx));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    assert!(path.with_file_name("wall.wtd.vice.bak").is_file());
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "brick");
}

#[gpui_kit::test]
fn restores_a_wtd_backup_from_the_surface(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let base = crate::wtd::parse(&crate::wtd::tests::sample_wtd()).unwrap();
    let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
    let two = base
        .add_textures_from_dds(&[("brick".into(), dds)])
        .unwrap();
    fs::write(temp.path().join("demo/assets/wall.wtd"), two).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_wtd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("wtd-delete", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("delete-confirm", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.update(|window, _| window.find("wtd-restore-backup").visible()));
    view.update(|window, cx| window.click("wtd-restore-backup", cx));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 2);
}

#[gpui_kit::test]
fn selecting_a_wdd_shows_its_drawable_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/models.wdd"),
        crate::wdr::tests::sample_wdd(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/models.wdd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("dictionary-section").is_some());
    let entries =
        view.update(|window, _| window.find("dictionary-entries").label().map(str::to_owned));
    assert_eq!(entries, Some("1".into()));
    cx.read(|cx| {
        let Some(state) = &shell.read(cx).headers else {
            panic!("the file headers were not read");
        };
        let Some(Ok(headers)) = &state.result else {
            panic!("the file headers could not be read");
        };
        let Some(Ok(dictionary)) = &headers.dictionary else {
            panic!("expected parsed drawable dictionary metadata");
        };
        assert_eq!(dictionary.entries.len(), 1);
        assert_eq!(dictionary.entries[0].hash, crate::rpf::joaat("first"));
        assert_eq!(dictionary.entries[0].drawable.shaders[0].name, "gta_normal");
    });
}

#[gpui_kit::test]
fn opens_a_gta_iv_img3_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 0, Game::GtaIv);
    fs::write(
        temp.path().join("demo/assets/script.img"),
        crate::rpf::tests::sample_img3(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/script.img").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the IMG3 surface");
        let archive = surface.archive.as_ref().expect("the parsed IMG3");
        assert_eq!(archive.header.version, crate::rpf::IMG3_MAGIC);
        assert_eq!(archive.entries.len(), 2);
        assert_eq!(archive.entries[1].name, "hello.txt");
        assert_eq!(surface.visible, vec![1]);
    });
}

#[gpui_kit::test]
fn edits_rpf4_archive_entries(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 0, Game::MaxPayne3);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf4(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 0usize), cx));

    let replacement = temp.path().join("replacement.bin");
    fs::write(&replacement, b"rpf4 replacement").unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/pack.rpf");
    assert!(path.with_file_name("pack.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_any_file(&path).unwrap();
    assert_eq!(archive.entries[1].size(), Some(16));

    let added = temp.path().join("added.bin");
    fs::write(&added, b"added").unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![added.clone()]));
    cx.run_until_parked();
    let archive = crate::rpf::parse_any_file(&path).unwrap();
    assert_eq!(archive.entries.len(), 3);
    assert_eq!(archive.entries[2].name, "added.bin");
}

#[gpui_kit::test]
fn archive_shows_drawable_metadata_for_wdr_entries(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 0, Game::GtaIv);
    let source = temp.path().join("demo/assets/base.rpf");
    fs::write(&source, crate::rpf::tests::sample_rpf2_with_data()).unwrap();
    let archive = crate::rpf::parse_any_file(&source).unwrap();
    let rebuilt = temp.path().join("demo/assets/rebuilt.rpf");
    crate::rpf::add_legacy_entry(
        &source,
        &rebuilt,
        &archive,
        0,
        "model.wdr",
        crate::rpf::LegacyNew::Resource(crate::wdr::tests::sample_wdr()),
    )
    .unwrap();
    fs::rename(&rebuilt, temp.path().join("demo/assets/pack.rpf")).unwrap();
    fs::remove_file(&source).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive");
        let model = surface.model.as_ref().expect("the model probe");
        assert!(model.error.is_none(), "{:?}", model.error);
        let Some(crate::rpf::ArchiveModelInfo::Drawable(drawable)) = &model.model else {
            panic!("expected drawable metadata");
        };
        assert_eq!(drawable.models, 1);
        assert_eq!(drawable.shaders.len(), 1);
        assert_eq!(drawable.textures, vec!["wall".to_owned()]);
    });
    assert!(view.debug_bounds("rpf-model").is_some());

    view.update(|window, cx| window.click("rpf-preview-model", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("model-view").is_some());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(
            shell.rpf.is_some(),
            "the archive should stay behind the preview"
        );
        let preview = shell.model_preview.as_ref().expect("the model preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert!(preview.image.is_some());
        assert!(preview.source.ends_with("model.wdr"));
    });
    view.update(|window, cx| window.click("model-close", cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.model_preview.is_none());
        assert!(shell.rpf.is_some());
    });
}

#[gpui_kit::test]
fn selecting_a_dds_texture_shows_its_header_and_previews_it(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/wall.dds"),
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.dds").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("texture-section").is_some());
    let dimensions =
        view.update(|window, _| window.find("texture-dimensions").label().map(str::to_owned));
    assert_eq!(dimensions, Some("4 × 4".into()));
    let format = view.update(|window, _| window.find("texture-format").label().map(str::to_owned));
    assert_eq!(format, Some("BC1 (DXT1)".into()));

    view.update(|window, cx| window.click("preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("texture-view").is_some());
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .texture_preview
            .as_ref()
            .expect("the preview should be open");
        assert!(preview.error.is_none());
        assert!(preview.image.is_some());
    });

    view.update(|window, cx| window.click("texture-close", cx));
    assert!(cx.read(|cx| shell.read(cx).texture_preview.is_none()));
}

#[gpui_kit::test]
fn converts_a_dds_asset_to_a_ytd(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 1, Game::GtaVLegacy);
    fs::write(
        temp.path().join("demo/assets/wall.dds"),
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.dds").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("texture-section").is_some());
    view.update(|window, cx| window.click("convert-texture", cx));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.ytd");
    assert!(path.is_file());
    let dictionary = crate::ytd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "wall");
    assert_eq!(
        (dictionary.textures[0].width, dictionary.textures[0].height),
        (4, 4)
    );
    let decoded = crate::ytd::decode_texture(&dictionary, 0).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    cx.read(|cx| {
        assert!(
            shell
                .read(cx)
                .browser
                .rows()
                .iter()
                .any(|row| row.relative == Path::new("assets/wall.ytd"))
        );
    });
}

#[gpui_kit::test]
fn converts_a_dds_asset_to_a_wtd(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, _) = open_assets_for_game(cx, temp.path(), 1, Game::GtaIv);
    fs::write(
        temp.path().join("demo/assets/wall.dds"),
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.dds").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("convert-texture", cx));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    assert!(path.is_file());
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "wall");
    let decoded = crate::wtd::decode_texture(&dictionary, 0).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn checksum_report_compares_a_pasted_manifest(cx: &mut TestAppContext) {
    use crate::report::CompareStatus;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    cx.update_window(handle, |_, window, cx| window.click("checksum-report", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("report-compare", cx);
    })
    .unwrap();
    let text = format!(
        "d59386e0ae435e292fbe0ebcdb954b75ed5fb3922091277cb19f798fc5d50718  assets/shot-00.dat\n{}  assets/shot-01.dat\n{}  assets/missing.dat\n",
        "0".repeat(64),
        "1".repeat(64)
    );
    cx.update_window(handle, |_, window, cx| {
        let input = shell
            .read(cx)
            .report
            .as_ref()
            .unwrap()
            .manifest_input
            .clone()
            .unwrap();
        input.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        window.render_frame(cx);
        window.click("manifest-compare", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("report-compare-summary").is_some());
    assert!(view.debug_bounds("report-compare-panel").is_none());
    cx.read(|cx| {
        let report = shell.read(cx).report.as_ref().unwrap();
        let comparison = report.comparison.as_ref().unwrap();
        assert_eq!(
            (
                comparison.matched,
                comparison.mismatched,
                comparison.missing,
                comparison.extra,
                comparison.unreadable,
            ),
            (1, 1, 1, 0, 0)
        );
        let statuses: Vec<_> = comparison.rows.iter().map(|row| row.status).collect();
        assert_eq!(
            statuses,
            [
                CompareStatus::Match,
                CompareStatus::Mismatch,
                CompareStatus::Missing,
            ]
        );
    });

    view.update(|window, cx| window.click("report-back", cx));
    assert!(cx.read(|cx| { shell.read(cx).report.as_ref().unwrap().comparison.is_none() }));
}

#[gpui_kit::test]
fn checksum_report_loads_a_manifest_file(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let manifest = temp.path().join("checksums.txt");
    fs::write(
        &manifest,
        "d59386e0ae435e292fbe0ebcdb954b75ed5fb3922091277cb19f798fc5d50718  assets/shot-00.dat\n",
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("checksum-report", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("report-compare", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("manifest-browse", cx);
    })
    .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![manifest.clone()]));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("manifest-compare", cx);
    })
    .unwrap();
    cx.read(|cx| {
        let comparison = shell
            .read(cx)
            .report
            .as_ref()
            .unwrap()
            .comparison
            .as_ref()
            .unwrap();
        assert_eq!((comparison.matched, comparison.missing), (1, 0));
    });
}

#[gpui_kit::test]
fn selecting_a_ytd_opens_its_texture_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/textures.ytd"),
        crate::ytd::tests::sample_ytd(false),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/textures.ytd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("ytd-section").is_some());
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_ytd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("ytd-view").is_some());
    assert!(view.debug_bounds("ytd-count").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).ytd.as_ref().expect("the dictionary view");
        let dictionary = surface.dictionary.as_ref().expect("the parsed dictionary");
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].name, "wall");
        assert_eq!(surface.selected, Some(0));
        assert!(surface.image.is_some());
        assert!(surface.error.is_none());
    });

    view.update(|window, cx| window.click("ytd-close", cx));
    assert!(cx.read(|cx| shell.read(cx).ytd.is_none()));
}

#[gpui_kit::test]
fn replaces_one_texture_in_a_ytd_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/textures.ytd"),
        crate::ytd::tests::sample_ytd_two_textures(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/textures.ytd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_ytd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("ytd-texture", 1usize), cx));
    view.update(|window, cx| window.render_frame(cx));

    let dds = temp.path().join("replacement.dds");
    fs::write(&dds, crate::texture::sample_dxt1()).unwrap();
    shell.update(cx, |shell, cx| shell.replace_ytd_texture(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![dds.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/textures.ytd");
    assert!(path.with_file_name("textures.ytd.vice.bak").is_file());
    let dictionary = crate::ytd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 2);
    assert_eq!(dictionary.textures[0].name, "wall");
    assert_eq!(dictionary.textures[1].name, "floor");
    assert_eq!(
        (dictionary.textures[1].width, dictionary.textures[1].height),
        (4, 4)
    );
    let decoded = crate::ytd::decode_texture(&dictionary, 1).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn replaces_one_texture_in_a_wtd_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/wall.wtd"),
        crate::wtd::tests::sample_wtd(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_wtd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let dds = temp.path().join("replacement.dds");
    fs::write(&dds, crate::texture::sample_dxt1()).unwrap();
    shell.update(cx, |shell, cx| shell.replace_wtd_texture(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![dds.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    assert!(path.with_file_name("wall.wtd.vice.bak").is_file());
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "wall");
    let decoded = crate::wtd::decode_texture(&dictionary, 0).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn adds_dds_textures_to_a_ytd_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/textures.ytd"),
        crate::ytd::tests::sample_ytd_two_textures(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/textures.ytd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_ytd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let first = temp.path().join("wall.dds");
    let second = temp.path().join("new_sign.dds");
    fs::write(&first, crate::texture::sample_dxt1()).unwrap();
    fs::write(&second, crate::texture::sample_dxt1()).unwrap();
    view.update(|window, cx| window.click("ytd-add", cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![first.clone(), second.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/textures.ytd");
    assert!(path.with_file_name("textures.ytd.vice.bak").is_file());
    let dictionary = crate::ytd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 4);
    assert_eq!(dictionary.textures[0].name, "wall");
    assert_eq!(dictionary.textures[1].name, "floor");
    assert_eq!(dictionary.textures[2].name, "wall_2");
    assert_eq!(dictionary.textures[3].name, "new_sign");
    let decoded = crate::ytd::decode_texture(&dictionary, 3).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn adds_dds_textures_to_a_wtd_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/wall.wtd"),
        crate::wtd::tests::sample_wtd(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_wtd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let first = temp.path().join("wall.dds");
    let second = temp.path().join("brick.dds");
    fs::write(&first, crate::texture::sample_dxt1()).unwrap();
    fs::write(&second, crate::texture::sample_dxt1()).unwrap();
    view.update(|window, cx| window.click("wtd-add", cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![first.clone(), second.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/wall.wtd");
    assert!(path.with_file_name("wall.wtd.vice.bak").is_file());
    let dictionary = crate::wtd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 3);
    assert_eq!(dictionary.textures[0].name, "wall");
    assert_eq!(dictionary.textures[1].name, "wall_2");
    assert_eq!(dictionary.textures[2].name, "brick");
    let decoded = crate::wtd::decode_texture(&dictionary, 2).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn batch_replaces_dictionary_textures_by_name(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/textures.ytd"),
        crate::ytd::tests::sample_ytd_two_textures(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/textures.ytd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_ytd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let wall = temp.path().join("wall.dds");
    let floor = temp.path().join("FLOOR.dds");
    let ghost = temp.path().join("ghost.dds");
    for path in [&wall, &floor, &ghost] {
        fs::write(path, crate::texture::sample_dxt1()).unwrap();
    }
    view.update(|window, cx| window.click("ytd-batch-replace", cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![wall.clone(), floor.clone(), ghost.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/textures.ytd");
    assert!(path.with_file_name("textures.ytd.vice.bak").is_file());
    let dictionary = crate::ytd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 2);
    assert_eq!(dictionary.textures[0].name, "wall");
    assert_eq!(dictionary.textures[1].name, "floor");
    for index in 0..2 {
        let decoded = crate::ytd::decode_texture(&dictionary, index).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }
}

#[gpui_kit::test]
fn converts_selected_dds_assets_into_dictionaries(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 0, Game::GtaVLegacy);
    fs::write(
        temp.path().join("demo/assets/one.dds"),
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    fs::write(
        temp.path().join("demo/assets/two.dds"),
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Path(Path::new("assets/one.dds").into()), cx);
        window.click_with_options(
            ElementId::Path(Path::new("assets/two.dds").into()),
            control,
            cx,
        );
    })
    .unwrap();
    shell.update(cx, |shell, cx| shell.convert_selected_dds(cx));
    cx.run_until_parked();

    for name in ["one", "two"] {
        let path = temp.path().join(format!("demo/assets/{name}.ytd"));
        let dictionary = crate::ytd::parse(&fs::read(path).unwrap()).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].name, name);
    }
}

#[gpui_kit::test]
fn names_a_new_dictionary_texture_before_adding(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/textures.ytd"),
        crate::ytd::tests::sample_ytd(false),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/textures.ytd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_ytd(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let dds = temp.path().join("plain.dds");
    fs::write(&dds, crate::texture::sample_dxt1()).unwrap();
    view.update(|window, cx| window.click("ytd-add", cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![dds.clone()]));
    cx.run_until_parked();

    let path = temp.path().join("demo/assets/textures.ytd");
    view.update(|window, cx| {
        window.render_frame(cx);
        window.input("wall", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| {
        shell
            .read(cx)
            .file_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.error.is_some())
    }));
    assert_eq!(
        crate::ytd::parse(&fs::read(&path).unwrap())
            .unwrap()
            .textures
            .len(),
        1
    );

    view.update(|window, cx| {
        window.press("ctrl-a", cx);
        window.input("custom_wall", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert!(path.with_file_name("textures.ytd.vice.bak").is_file());
    let dictionary = crate::ytd::parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(dictionary.textures.len(), 2);
    assert_eq!(dictionary.textures[1].name, "custom_wall");
    assert!(cx.read(|cx| shell.read(cx).file_prompt.is_none()));
}

#[gpui_kit::test]
fn selecting_an_rpf_opens_its_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.entries.len(), 5);
        assert_eq!(surface.visible, vec![1, 2, 3]);
    });

    view.update(|window, cx| window.click(("rpf-row", 0usize), cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert_eq!(surface.current, 1);
        assert_eq!(surface.visible, vec![4]);
    });
    view.update(|window, cx| window.click(("rpf-row", 0usize), cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert_eq!(surface.selected, Some(0));
    });

    view.update(|window, cx| window.click("rpf-close", cx));
    assert!(cx.read(|cx| shell.read(cx).rpf.is_none()));
}

#[gpui_kit::test]
fn archive_extracts_a_selected_file_into_the_project(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-extract", cx));
    cx.run_until_parked();

    assert_eq!(
        fs::read(temp.path().join("demo/hello.txt")).unwrap(),
        b"hello"
    );
    assert!(cx.read(|cx| shell.read(cx).rpf.is_some()));

    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-extract", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(temp.path().join("demo/hello.txt")).unwrap(),
        b"hello"
    );
}

#[gpui_kit::test]
fn archive_previews_a_texture_without_extracting_it(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let pack = temp.path().join("demo/assets/pack.rpf");
    fs::write(&pack, crate::rpf::tests::sample_rpf()).unwrap();
    let archive = crate::rpf::parse_file(&pack).unwrap();
    let rebuilt = temp.path().join("demo/assets/pack.rebuilt");
    crate::rpf::add_rpf7_file(
        &pack,
        &rebuilt,
        &archive,
        0,
        "tex.dds",
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    fs::rename(&rebuilt, &pack).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        surface
            .visible
            .iter()
            .position(|entry| archive.entries[*entry].name == "tex.dds")
            .expect("the added texture row")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the texture preview");
        assert!(!preview.loading);
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert!(preview.image.is_some());
    });
    assert!(
        !temp.path().join("demo/tex.dds").exists(),
        "previewing must not extract the entry"
    );
}

#[gpui_kit::test]
fn archive_preview_recognises_renamed_texture_content(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let pack = temp.path().join("demo/assets/pack.rpf");
    fs::write(&pack, crate::rpf::tests::sample_rpf()).unwrap();
    let archive = crate::rpf::parse_file(&pack).unwrap();
    let rebuilt = temp.path().join("demo/assets/pack.rebuilt");
    crate::rpf::add_rpf7_file(
        &pack,
        &rebuilt,
        &archive,
        0,
        "mystery.bin",
        crate::texture::sample_dxt1(),
    )
    .unwrap();
    fs::rename(&rebuilt, &pack).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        surface
            .visible
            .iter()
            .position(|entry| archive.entries[*entry].name == "mystery.bin")
            .expect("the renamed entry")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let entry = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        surface.visible[row]
    });
    assert_eq!(
        cx.read(|cx| shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .texture_candidates
            .get(&entry)
            .copied()),
        Some(true)
    );
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the sniffed texture preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert!(preview.image.is_some());
    });
}

#[gpui_kit::test]
fn archive_preview_lists_dictionary_textures(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let pack = temp.path().join("demo/assets/pack.rpf");
    fs::write(&pack, crate::rpf::tests::sample_rpf()).unwrap();
    let archive = crate::rpf::parse_file(&pack).unwrap();
    let rebuilt = temp.path().join("demo/assets/pack.rebuilt");
    crate::rpf::add_rpf7_file(
        &pack,
        &rebuilt,
        &archive,
        0,
        "dictionary.ytd",
        crate::ytd::tests::sample_ytd_two_textures(),
    )
    .unwrap();
    fs::rename(&rebuilt, &pack).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        surface
            .visible
            .iter()
            .position(|entry| archive.entries[*entry].name == "dictionary.ytd")
            .expect("the dictionary entry")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(
        view.debug_bounds("rpf-preview").is_some(),
        "the preview panel must be laid out"
    );
    // The virtual row list registers its rows on the frame after it appears.
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the dictionary preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert_eq!(preview.textures.len(), 2);
        assert_eq!(preview.textures[0].name, "wall");
        assert_eq!(preview.textures[1].name, "floor");
        assert_eq!(preview.selected_texture, 0);
        assert!(preview.image.is_some());
    });

    assert!(
        view.debug_bounds("rpf-preview-textures").is_some(),
        "the dictionary texture list must be laid out"
    );
    view.update(|window, cx| window.click(("rpf-preview-texture-row", 1usize), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(preview.selected_texture, 1);
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert!(preview.image.is_some());
    });
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-larger", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-preview-large").is_some());
    view.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| shell.read(cx).archive_texture_large));
}

#[gpui_kit::test]
fn conflict_inspector_lists_duplicate_names(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::create_dir_all(temp.path().join("demo/mods/a")).unwrap();
    fs::create_dir_all(temp.path().join("demo/mods/b")).unwrap();
    fs::write(temp.path().join("demo/mods/a/vehicles.meta"), b"one").unwrap();
    fs::write(temp.path().join("demo/mods/b/vehicles.meta"), b"two").unwrap();
    fs::write(temp.path().join("demo/hello.txt"), b"hello").unwrap();
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.click("conflicts", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("conflicts-view").is_some());

    let (names, project_row, archive_row) = cx.read(|cx| {
        let shell = shell.read(cx);
        let view = shell.conflicts.as_ref().expect("the conflict inspector");
        let crate::conflicts::ConflictState::Ready(report) = &view.state else {
            panic!("the conflict report should be ready");
        };
        let names = report
            .groups
            .iter()
            .map(|group| group.name.clone())
            .collect::<Vec<_>>();
        let mut project_row = None;
        let mut archive_row = None;
        for (index, row) in report.rows.iter().enumerate() {
            let crate::conflicts::ConflictRow::Location { group, location } = row else {
                continue;
            };
            if report.groups[*group].name == "hello.txt" {
                if report.groups[*group].locations[*location].archive.is_none() {
                    project_row = Some(index);
                } else {
                    archive_row = Some(index);
                }
            }
        }
        (
            names,
            project_row.expect("a project location"),
            archive_row.expect("an archive location"),
        )
    });
    assert!(names.iter().any(|name| name == "vehicles.meta"));
    assert!(names.iter().any(|name| name == "hello.txt"));

    view.update(|window, cx| window.click(("conflict-location", project_row), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            shell.read(cx).browser.selected.as_deref(),
            Some(Path::new("hello.txt"))
        );
        assert!(shell.read(cx).conflicts.is_none());
    });

    // Open the report again and reveal the copy inside the archive.
    cx.update_window(handle, |_, window, cx| window.click("conflicts", cx))
        .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("conflict-location", archive_row), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        let surface = shell.rpf.as_ref().expect("the archive surface");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        let selected = surface.lead_entry().expect("the selected entry");
        assert_eq!(archive.entries[selected].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn search_finds_img3_entries_and_opens_the_image(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 1, Game::GtaIv);
    fs::write(
        temp.path().join("demo/assets/script.img"),
        crate::rpf::tests::sample_img3(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.press("ctrl-shift-f", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.input("hello", cx));
    choose_dropdown(cx, handle, "search-scope", "Everything");
    cx.run_until_parked();

    let hit = cx.read(|cx| {
        let shell = shell.read(cx);
        let search = shell.search.as_ref().expect("open search");
        search
            .hits
            .iter()
            .position(|hit| {
                let crate::search::SearchHit::Archive { archive, entry } = hit else {
                    return false;
                };
                let crate::search::ArchiveIndex::Ready(data) =
                    shell.archive_index.as_ref().expect("archive index")
                else {
                    panic!("the archive index should be ready");
                };
                let listing = &data.archives[*archive];
                listing.path == Path::new("assets/script.img")
                    && listing.entries[*entry].name == "hello.txt"
            })
            .expect("the IMG3 hello.txt hit")
    });
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.search.as_mut().unwrap().selected = Some(hit);
            shell.open_search_hit(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the IMG3 opened");
        let archive = surface.archive.as_ref().expect("the IMG3 parsed");
        assert_eq!(archive.header.version, crate::rpf::IMG3_MAGIC);
        let selected = surface.selected.expect("the IMG3 entry is selected");
        assert_eq!(archive.entries[surface.visible[selected]].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn conflict_inspector_includes_img3_entries(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets_for_game(cx, temp.path(), 1, Game::GtaIv);
    fs::write(temp.path().join("demo/hello.txt"), b"project").unwrap();
    fs::write(
        temp.path().join("demo/assets/script.img"),
        crate::rpf::tests::sample_img3(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.click("conflicts", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let shell = shell.read(cx);
        let view = shell.conflicts.as_ref().expect("the conflict inspector");
        let crate::conflicts::ConflictState::Ready(report) = &view.state else {
            panic!("the conflict report should be ready");
        };
        report
            .rows
            .iter()
            .position(|row| {
                let crate::conflicts::ConflictRow::Location { group, location } = row else {
                    return false;
                };
                let group = &report.groups[*group];
                let location = &group.locations[*location];
                group.name == "hello.txt"
                    && location.archive.as_deref() == Some(Path::new("assets/script.img"))
            })
            .expect("the IMG3 conflict location")
    });
    view.update(|window, cx| window.click(("conflict-location", row), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the IMG3 opened");
        let archive = surface.archive.as_ref().expect("the IMG3 parsed");
        assert_eq!(archive.header.version, crate::rpf::IMG3_MAGIC);
        let selected = surface.lead_entry().expect("the IMG3 entry is selected");
        assert_eq!(archive.entries[selected].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn conflict_inspector_opens_nested_archive_locations(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    write_nested_outer(temp.path());
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.click("conflicts", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));

    let nested_row = cx.read(|cx| {
        let shell = shell.read(cx);
        let view = shell.conflicts.as_ref().expect("the conflict inspector");
        let crate::conflicts::ConflictState::Ready(report) = &view.state else {
            panic!("the conflict report should be ready");
        };
        report
            .rows
            .iter()
            .enumerate()
            .find_map(|(index, row)| {
                let crate::conflicts::ConflictRow::Location { group, location } = row else {
                    return None;
                };
                let location = &report.groups[*group].locations[*location];
                (report.groups[*group].name == "hello.txt"
                    && location.archive.is_some()
                    && location.levels == [std::path::PathBuf::from("inner.rpf")])
                .then_some(index)
            })
            .expect("a nested hello.txt location")
    });
    view.update(|window, cx| window.click(("conflict-location", nested_row), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive opened");
        assert_eq!(surface.nested_labels, vec!["inner.rpf"]);
        let archive = surface.archive.as_ref().expect("the nested archive");
        let selected = surface.lead_entry().expect("the selected nested entry");
        assert_eq!(archive.entries[selected].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn hash_generator_hashes_with_both_algorithms(cx: &mut TestAppContext) {
    use crate::hashgen::{Algorithm, Format};

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("hash-generator", cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.input("adder", cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        let generator = shell.hashgen.as_ref().expect("the hash generator");
        assert_eq!(generator.result.as_deref(), Some("0xB779A091"));
    });

    shell.update(cx, |shell, cx| shell.set_hashgen_format(Format::Signed, cx));
    cx.read(|cx| {
        assert_eq!(
            shell.read(cx).hashgen.as_ref().unwrap().result.as_deref(),
            Some("-1216765807")
        );
    });

    shell.update(cx, |shell, cx| {
        shell.set_hashgen_format(Format::Hex, cx);
        shell.set_hashgen_algorithm(Algorithm::CaseSensitive, cx);
    });
    view.update(|window, cx| {
        window.press("ctrl-a", cx);
        window.input("Adder", cx);
    });
    cx.read(|cx| {
        assert_ne!(
            shell.read(cx).hashgen.as_ref().unwrap().result.as_deref(),
            Some("0xB779A091")
        );
    });
    shell.update(cx, |shell, cx| {
        shell.set_hashgen_algorithm(Algorithm::Default, cx)
    });
    cx.read(|cx| {
        assert_eq!(
            shell.read(cx).hashgen.as_ref().unwrap().result.as_deref(),
            Some("0xB779A091")
        );
    });
}

#[gpui_kit::test]
fn search_finds_archive_entries_and_opens_their_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.press("ctrl-shift-f", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.input("hello", cx));
    view.update(|window, cx| window.render_frame(cx));
    // Files-only search does not look inside archives.
    cx.read(|cx| assert!(shell.read(cx).search.as_ref().unwrap().hits.is_empty()));

    choose_dropdown(cx, handle, "search-scope", "Everything");
    cx.run_until_parked();
    cx.read(|cx| {
        let search = shell.read(cx).search.as_ref().expect("open search");
        assert!(
            search
                .hits
                .iter()
                .any(|hit| matches!(hit, crate::search::SearchHit::Archive { .. }))
        );
    });

    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.search.as_mut().unwrap().selected = Some(0);
            shell.open_search_hit(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive opened");
        let archive = surface
            .archive
            .as_ref()
            .expect("the archive finished loading");
        assert_eq!(surface.current, 0);
        let selected = surface.selected.expect("the matching entry is selected");
        assert_eq!(archive.entries[surface.visible[selected]].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn search_opens_nested_archive_entries_at_their_inner_location(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    write_nested_outer(temp.path());
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.press("ctrl-shift-f", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.input("hello", cx));
    choose_dropdown(cx, handle, "search-scope", "Everything");
    cx.run_until_parked();

    let nested_hit = cx.read(|cx| {
        let shell = shell.read(cx);
        let search = shell.search.as_ref().expect("open search");
        let crate::search::ArchiveIndex::Ready(data) =
            shell.archive_index.as_ref().expect("archive index")
        else {
            panic!("the archive index should be ready");
        };
        search
            .hits
            .iter()
            .position(|hit| {
                let crate::search::SearchHit::Archive { archive, entry } = hit else {
                    return false;
                };
                let item = &data.archives[*archive].entries[*entry];
                item.name == "hello.txt" && item.levels == [std::path::PathBuf::from("inner.rpf")]
            })
            .expect("the nested hello.txt hit")
    });
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.search.as_mut().unwrap().selected = Some(nested_hit);
            shell.open_search_hit(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive opened");
        assert_eq!(surface.nested_labels, vec!["inner.rpf"]);
        assert_eq!(surface.levels.len(), 1);
        let archive = surface.archive.as_ref().expect("the nested archive");
        let selected = surface.selected.expect("the nested entry is selected");
        assert_eq!(archive.entries[surface.visible[selected]].name, "hello.txt");
    });
}

#[gpui_kit::test]
fn archive_filter_narrows_entries_without_touching_the_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-filter", cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.input("ytd", cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert_eq!(surface.query, "ytd");
        assert_eq!(surface.visible.len(), 1);
        assert_eq!(
            surface.archive.as_ref().unwrap().entries[surface.visible[0]].name,
            "tex.ytd"
        );
    });
    view.update(|window, cx| window.click("close-archive-filter", cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.query.is_empty());
        assert_eq!(surface.visible.len(), 3);
    });
}

#[gpui_kit::test]
fn archive_extracts_every_file_in_the_folder(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-extract-all", cx));
    cx.run_until_parked();

    let root = temp.path().join("demo");
    assert_eq!(fs::read(root.join("hello.txt")).unwrap(), b"hello");
    assert_eq!(
        fs::read(root.join("folder/inner.bin")).unwrap(),
        b"compressed data"
    );
    // The fixture's resource entry is synthetic, so it fails on its own and the
    // rest of the batch still lands.
    assert!(!root.join("tex.ytd").exists());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(matches!(shell.feedback, Feedback::Text(_)));
        assert!(!shell.extract_all_running);
    });

    // Running it again never overwrites what is already there.
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-extract-all", cx));
    cx.run_until_parked();
    assert_eq!(fs::read(root.join("hello.txt")).unwrap(), b"hello");
    assert_eq!(
        fs::read(root.join("folder/inner.bin")).unwrap(),
        b"compressed data"
    );
}

#[gpui_kit::test]
fn archive_extracts_only_the_selected_rows(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    let shift = ClickOptions::new().with_modifiers(Modifiers {
        shift: true,
        ..Default::default()
    });
    view.update(|window, cx| {
        window.click(("rpf-row", 1usize), cx);
        window.click_with_options(("rpf-row", 2usize), shift, cx);
    });
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.rpf.as_ref().unwrap().selection.len()),
        2
    );
    view.update(|window, cx| {
        window.click_with_options(("rpf-row", 2usize), control, cx);
    });
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.rpf.as_ref().unwrap().selection.len()),
        1
    );
    view.update(|window, cx| {
        window.click_with_options(("rpf-row", 2usize), control, cx);
    });
    view.update(|window, cx| window.click("rpf-extract-selected", cx));
    cx.run_until_parked();

    let root = temp.path().join("demo");
    assert_eq!(fs::read(root.join("hello.txt")).unwrap(), b"hello");
    assert!(!root.join("folder/inner.bin").exists());
    assert!(!root.join("tex.ytd").exists());
    assert!(!cx.read(|cx| shell.read(cx).extract_all_running));
}

#[gpui_kit::test]
fn archive_extracts_the_subtree_of_a_selected_folder(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    view.update(|window, cx| {
        window.click_with_options(("rpf-row", 0usize), control, cx);
    });
    view.update(|window, cx| window.click("rpf-extract-selected", cx));
    cx.run_until_parked();

    let root = temp.path().join("demo");
    assert_eq!(
        fs::read(root.join("folder/inner.bin")).unwrap(),
        b"compressed data"
    );
    assert!(!root.join("hello.txt").exists());
    assert!(cx.read(|cx| shell.read(cx).rpf.is_some()));
}

#[gpui_kit::test]
fn replacing_an_archive_entry_keeps_a_backup_and_can_be_restored(cx: &mut TestAppContext) {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));

    let replacement = b"replacement payload".to_vec();
    let replacement_file = temp.path().join("replacement.bin");
    fs::write(&replacement_file, &replacement).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement_file.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    let backup = archive_path.with_file_name("pack.rpf.vice.bak");
    assert!(backup.is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    assert_eq!(archive.entries[2].name, "hello.txt");
    assert_eq!(archive.entries[2].size(), Some(replacement.len() as u32));
    let spec = archive.entries[2].extract_spec().unwrap();
    let mut file = fs::File::open(&archive_path).unwrap();
    file.seek(SeekFrom::Start(spec.offset)).unwrap();
    let mut stored = vec![0u8; spec.stored_size as usize];
    file.read_exact(&mut stored).unwrap();
    assert_eq!(stored, replacement);

    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.restore_archive_backup(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        fs::read(&archive_path).unwrap(),
        crate::rpf::tests::sample_rpf()
    );
    assert!(!backup.exists());
}

#[gpui_kit::test]
fn replacing_an_archive_resource_keeps_a_backup_and_previews(cx: &mut TestAppContext) {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf_with_resource(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 2usize), cx));
    view.update(|window, cx| window.render_frame(cx));

    let replacement = crate::ytd::tests::sample_ytd_two_textures();
    let replacement_file = temp.path().join("replacement.ytd");
    fs::write(&replacement_file, &replacement).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement_file.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    let backup = archive_path.with_file_name("pack.rpf.vice.bak");
    assert!(backup.is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let entry = &archive.entries[3];
    assert_eq!(entry.name, "tex.ytd");
    assert!(matches!(
        entry.kind,
        crate::rpf::RpfEntryKind::Resource { packed_size: 0, .. }
    ));
    let spec = entry.extract_spec().unwrap();
    let mut file = fs::File::open(&archive_path).unwrap();
    file.seek(SeekFrom::Start(spec.offset)).unwrap();
    let mut stored = vec![0u8; spec.stored_size as usize];
    file.read_exact(&mut stored).unwrap();
    assert_eq!(
        crate::rpf::prepare_extracted(&spec, &stored, archive.header.version).unwrap(),
        replacement
    );

    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 2usize), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the replaced resource preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert_eq!(preview.textures.len(), 2);
        assert!(preview.image.is_some());
    });
}

#[gpui_kit::test]
fn replacing_an_archive_resource_from_a_dds_builds_a_ytd(cx: &mut TestAppContext) {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf_with_resource(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 2usize), cx));
    view.update(|window, cx| window.render_frame(cx));

    let replacement_file = temp.path().join("replacement.dds");
    fs::write(&replacement_file, crate::texture::sample_dxt1()).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement_file.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    assert!(archive_path.with_file_name("pack.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let entry = &archive.entries[3];
    assert_eq!(entry.name, "tex.ytd");
    let spec = entry.extract_spec().unwrap();
    let mut file = fs::File::open(&archive_path).unwrap();
    file.seek(SeekFrom::Start(spec.offset)).unwrap();
    let mut stored = vec![0u8; spec.stored_size as usize];
    file.read_exact(&mut stored).unwrap();
    let resource = crate::rpf::prepare_extracted(&spec, &stored, archive.header.version).unwrap();
    let dictionary = crate::ytd::parse(&resource).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "tex");
    assert_eq!(
        (dictionary.textures[0].width, dictionary.textures[0].height),
        (4, 4)
    );
    let decoded = crate::ytd::decode_texture(&dictionary, 0).unwrap();
    assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
}

#[gpui_kit::test]
fn deleting_an_archive_entry_keeps_a_backup(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));
    shell.update(cx, |shell, cx| shell.open_archive_delete_prompt(cx));
    assert!(cx.read(|cx| shell.read(cx).delete_prompt.is_some()));
    view.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.confirm_delete(window, cx));
    });
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    let backup = archive_path.with_file_name("pack.rpf.vice.bak");
    assert_eq!(fs::read(&backup).unwrap(), crate::rpf::tests::sample_rpf());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    assert_eq!(archive.entries.len(), 4);
    assert!(
        archive
            .entries
            .iter()
            .all(|entry| entry.name != "hello.txt")
    );
}

#[gpui_kit::test]
fn adding_a_file_to_the_archive_keeps_a_backup(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let added = b"added from the test".to_vec();
    let source = temp.path().join("added.bin");
    fs::write(&source, &added).unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    assert!(archive_path.with_file_name("pack.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    assert_eq!(archive.entries.len(), 6);
    let added_entry = archive
        .entries
        .iter()
        .find(|entry| entry.name == "added.bin")
        .expect("the added entry");
    assert_eq!(added_entry.size(), Some(added.len() as u32));
}

#[gpui_kit::test]
fn adding_a_resource_file_keeps_a_backup_and_previews(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/pack.rpf"),
        crate::rpf::tests::sample_rpf(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let resource = crate::ytd::tests::sample_ytd_two_textures();
    let source = temp.path().join("added.ytd");
    fs::write(&source, &resource).unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/pack.rpf");
    assert!(archive_path.with_file_name("pack.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let added = archive
        .entries
        .iter()
        .find(|entry| entry.name == "added.ytd")
        .expect("the added resource");
    assert!(matches!(
        added.kind,
        crate::rpf::RpfEntryKind::Resource { packed_size: 0, .. }
    ));
    assert_eq!(added.size(), Some(2560));

    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "added.ytd")
            .expect("the added row")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the added resource preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert_eq!(preview.textures.len(), 2);
        assert!(preview.image.is_some());
    });
}

fn open_sample_archive(
    cx: &mut TestAppContext,
    temp: &Path,
    relative: &str,
    bytes: Vec<u8>,
) -> (AnyWindowHandle, Entity<Shell>, std::path::PathBuf) {
    let (handle, shell) = open_assets(cx, temp, 1);
    let path = temp.join("demo").join(relative);
    fs::write(&path, bytes).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new(relative).into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    (handle, shell, path)
}

fn archive_entry_index(archive: &crate::rpf::RpfArchive, path: &str) -> usize {
    let mut parent = 0usize;
    let mut found = 0usize;
    for part in path.split('/') {
        let index = archive
            .entries
            .iter()
            .position(|entry| entry.parent == Some(parent) && entry.name == part)
            .unwrap_or_else(|| panic!("missing entry {path}"));
        parent = index;
        found = index;
    }
    found
}

#[gpui_kit::test]
fn archive_batch_import_adds_multiple_files_and_folder_trees(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf(),
    );
    let input = temp.path().join("input");
    let files = input.join("files");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("one.bin"), b"one").unwrap();
    fs::write(files.join("two.bin"), b"two").unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![files.join("one.bin"), files.join("two.bin")]));
    cx.run_until_parked();
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let one = archive_entry_index(&archive, "one.bin");
    let two = archive_entry_index(&archive, "two.bin");
    assert_eq!(
        archive_entry_bytes(&archive_path, &archive.entries[one], archive.header.version),
        b"one"
    );
    assert_eq!(
        archive_entry_bytes(&archive_path, &archive.entries[two], archive.header.version),
        b"two"
    );

    let bundle = temp.path().join("bundle");
    fs::create_dir_all(bundle.join("nested/sub")).unwrap();
    fs::write(bundle.join("root.bin"), b"root").unwrap();
    fs::write(bundle.join("nested/sub/leaf.bin"), b"leaf").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    shell.update(cx, |shell, cx| shell.add_archive_folder(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![bundle]));
    cx.run_until_parked();
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let root = archive_entry_index(&archive, "bundle/root.bin");
    let leaf = archive_entry_index(&archive, "bundle/nested/sub/leaf.bin");
    assert_eq!(
        archive_entry_bytes(
            &archive_path,
            &archive.entries[root],
            archive.header.version
        ),
        b"root"
    );
    assert_eq!(
        archive_entry_bytes(
            &archive_path,
            &archive.entries[leaf],
            archive.header.version
        ),
        b"leaf"
    );
    assert!(archive_path.with_file_name("pack.rpf.vice.bak").is_file());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.rpf.is_some());
        assert!(matches!(shell.feedback, Feedback::Text(_)));
    });
    view.update(|window, cx| window.render_frame(cx));
}

#[gpui_kit::test]
fn archive_import_conflicts_offer_skip_replace_and_cancel(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf(),
    );
    let original = fs::read(&archive_path).unwrap();
    let incoming = temp.path().join("incoming/hello.txt");
    fs::create_dir_all(incoming.parent().unwrap()).unwrap();
    fs::write(&incoming, b"new hello").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);

    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![incoming.clone()]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        let prompt = shell.archive_import.as_ref().expect("conflict prompt");
        assert_eq!((prompt.files, prompt.conflicts), (1, 1));
        assert_eq!(fs::read(&archive_path).unwrap(), original);
    });
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-import").is_some());
    view.update(|window, cx| window.click("archive-import-skip", cx));
    cx.run_until_parked();
    cx.read(|cx| assert!(shell.read(cx).archive_import.is_none()));
    assert_eq!(fs::read(&archive_path).unwrap(), original);
    assert!(!archive_path.with_file_name("pack.rpf.vice.bak").exists());

    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![incoming.clone()]));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("archive-import-cancel", cx));
    cx.run_until_parked();
    assert_eq!(fs::read(&archive_path).unwrap(), original);

    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![incoming.clone()]));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| shell.read(cx).archive_import.is_none()));
    assert_eq!(fs::read(&archive_path).unwrap(), original);

    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![incoming]));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("archive-import-replace", cx));
    cx.run_until_parked();
    assert!(archive_path.with_file_name("pack.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let hello = archive_entry_index(&archive, "hello.txt");
    assert_eq!(
        archive_entry_bytes(
            &archive_path,
            &archive.entries[hello],
            archive.header.version
        ),
        b"new hello"
    );
}

#[gpui_kit::test]
fn archive_import_replace_converts_a_dds_to_a_ytd_resource(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf_with_resource(),
    );
    let incoming = temp.path().join("incoming/tex.ytd");
    fs::create_dir_all(incoming.parent().unwrap()).unwrap();
    fs::write(&incoming, crate::texture::sample_dxt1()).unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![incoming]));
    cx.run_until_parked();
    cx.read(|cx| {
        let prompt = shell.read(cx).archive_import.as_ref().unwrap();
        assert_eq!(prompt.conflict_names, vec!["tex.ytd"]);
    });
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-import").is_some());
    view.update(|window, cx| window.click("archive-import-replace", cx));
    cx.run_until_parked();
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let index = archive_entry_index(&archive, "tex.ytd");
    let resource = archive_entry_bytes(
        &archive_path,
        &archive.entries[index],
        archive.header.version,
    );
    let dictionary = crate::ytd::parse(&resource).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "tex");
    assert_eq!(
        (dictionary.textures[0].width, dictionary.textures[0].height),
        (4, 4)
    );
}

#[gpui_kit::test]
fn archive_edit_buttons_disable_while_a_write_is_running(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf(),
    );
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| {
        shell.update(cx, |shell, _| {
            shell
                .archive_writes
                .lock()
                .unwrap()
                .insert(crate::shell::archive_lock_key(&archive_path));
        });
        window.render_frame(cx);
    });
    assert_eq!(
        view.update(|window, _| window.find("rpf-add-file").disabled()),
        Some(true)
    );
    assert_eq!(
        view.update(|window, _| window.find("rpf-add-folder").disabled()),
        Some(true)
    );
    view.update(|window, cx| {
        shell.update(cx, |shell, _| {
            shell
                .archive_writes
                .lock()
                .unwrap()
                .remove(&crate::shell::archive_lock_key(&archive_path));
        });
        window.render_frame(cx);
    });
    assert_eq!(
        view.update(|window, _| window.find("rpf-add-file").disabled()),
        None
    );
}

#[gpui_kit::test]
fn archive_import_failure_leaves_the_archive_untouched(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf(),
    );
    let original = fs::read(&archive_path).unwrap();
    let bundle = temp.path().join("bundle");
    fs::create_dir_all(&bundle).unwrap();
    fs::write(bundle.join("good.bin"), b"good").unwrap();
    fs::write(bundle.join("bad.ytd"), b"RSC7").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    shell.update(cx, |shell, cx| shell.add_archive_folder(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![bundle]));
    cx.run_until_parked();
    cx.read(|cx| assert!(matches!(shell.read(cx).feedback, Feedback::Error { .. })));
    assert_eq!(fs::read(&archive_path).unwrap(), original);
    assert!(!archive_path.with_file_name("pack.rpf.vice.bak").exists());

    let conflict = temp.path().join("conflict");
    fs::create_dir_all(conflict.join("hello.txt")).unwrap();
    fs::write(conflict.join("hello.txt/inside.bin"), b"x").unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_folder(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![conflict.join("hello.txt")]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.archive_import.is_none());
        assert!(matches!(shell.feedback, Feedback::Error { .. }));
    });
    assert_eq!(fs::read(&archive_path).unwrap(), original);
    view.update(|window, cx| window.render_frame(cx));
}

#[gpui_kit::test]
fn dropping_files_onto_an_archive_imports_them(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent as _};
    let temp = tempdir().unwrap();
    let (handle, shell, archive_path) = open_sample_archive(
        cx,
        temp.path(),
        "assets/pack.rpf",
        crate::rpf::tests::sample_rpf(),
    );
    let dropped = temp.path().join("dropped.bin");
    fs::write(&dropped, b"dropped").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    let position = point(px(520.), px(300.));
    view.update(|window, cx| {
        window.dispatch_event(
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths([dropped].into_iter().collect()),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    cx.run_until_parked();
    let archive = crate::rpf::parse_file(&archive_path).unwrap();
    let index = archive_entry_index(&archive, "dropped.bin");
    assert_eq!(
        archive_entry_bytes(
            &archive_path,
            &archive.entries[index],
            archive.header.version
        ),
        b"dropped"
    );
    cx.read(|cx| assert!(!shell.read(cx).archive_drop_active));
}

fn archive_entry_bytes(path: &Path, entry: &crate::rpf::RpfEntry, version: u32) -> Vec<u8> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let spec = entry.extract_spec().unwrap();
    let mut file = fs::File::open(path).unwrap();
    file.seek(SeekFrom::Start(spec.offset)).unwrap();
    let mut stored = vec![0u8; spec.stored_size as usize];
    file.read_exact(&mut stored).unwrap();
    crate::rpf::prepare_extracted(&spec, &stored, version).unwrap()
}

/// Writes an outer RPF that contains a nested `inner.rpf`.
fn write_nested_outer(temp: &Path) -> std::path::PathBuf {
    let outer = temp.join("demo/assets/outer.rpf");
    fs::write(&outer, crate::rpf::tests::sample_rpf()).unwrap();
    let archive = crate::rpf::parse_file(&outer).unwrap();
    let rebuilt = temp.join("demo/assets/outer.rebuilt");
    crate::rpf::add_rpf7_file(
        &outer,
        &rebuilt,
        &archive,
        0,
        "inner.rpf",
        crate::rpf::tests::sample_rpf_with_resource(),
    )
    .unwrap();
    fs::rename(&rebuilt, &outer).unwrap();
    outer
}

#[gpui_kit::test]
fn nested_archives_open_extract_preview_and_return(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let outer = temp.path().join("demo/assets/outer.rpf");
    fs::write(&outer, crate::rpf::tests::sample_rpf()).unwrap();
    let archive = crate::rpf::parse_file(&outer).unwrap();
    let rebuilt = temp.path().join("demo/assets/outer.rebuilt");
    crate::rpf::add_rpf7_file(
        &outer,
        &rebuilt,
        &archive,
        0,
        "inner.rpf",
        crate::rpf::tests::sample_rpf_with_resource(),
    )
    .unwrap();
    fs::rename(&rebuilt, &outer).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/outer.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the outer archive");
        let archive = surface.archive.as_ref().expect("the outer archive");
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "inner.rpf")
            .expect("the nested archive row")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-open-nested", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert_eq!(surface.nested_labels, vec!["inner.rpf"]);
        assert_eq!(surface.levels.len(), 1);
        let archive = surface.archive.as_ref().unwrap();
        assert_eq!(archive.entries.len(), 5);
        assert_eq!(surface.visible, vec![1, 2, 3]);
    });

    // Extract the nested hello.txt into the project.
    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-extract", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(temp.path().join("demo/hello.txt")).unwrap(),
        b"hello"
    );

    // Preview the nested texture dictionary.
    view.update(|window, cx| window.click(("rpf-row", 2usize), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-preview-texture", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let preview = shell
            .read(cx)
            .rpf
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .expect("the nested texture preview");
        assert!(preview.error.is_none(), "{:?}", preview.error);
        assert_eq!(preview.textures.len(), 1);
        assert!(preview.image.is_some());
    });

    // Return to the outer archive.
    shell.update(cx, |shell, cx| shell.archive_up(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert!(surface.levels.is_empty());
        assert!(surface.nested_labels.is_empty());
        assert_eq!(surface.archive.as_ref().unwrap().entries.len(), 6);
    });
}

#[gpui_kit::test]
fn nested_archives_can_replace_add_and_delete_entries(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let outer_path = write_nested_outer(temp.path());
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/outer.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    let inner_row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        let archive = surface.archive.as_ref().unwrap();
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "inner.rpf")
            .unwrap()
    });
    view.update(|window, cx| window.click(("rpf-row", inner_row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("rpf-open-nested", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        surface.levels.len() == 1
    }));

    // Replace hello.txt inside the nested archive.
    let hello_row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        let archive = surface.archive.as_ref().unwrap();
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "hello.txt")
            .unwrap()
    });
    view.update(|window, cx| window.click(("rpf-row", hello_row), cx));
    view.update(|window, cx| window.render_frame(cx));
    let replacement = temp.path().join("nested-replacement.bin");
    fs::write(&replacement, b"nested edit").unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement]));
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert!(surface.source_bytes.is_some());
        assert_eq!(surface.nested_labels, vec!["inner.rpf"]);
        assert_eq!(
            surface.nested_paths,
            vec![std::path::PathBuf::from("inner.rpf")]
        );
    });
    let inner_path = temp.path().join("check-inner.rpf");
    let outer_archive = crate::rpf::parse_file(&outer_path).unwrap();
    let inner_entry = outer_archive
        .entries
        .iter()
        .find(|entry| entry.name == "inner.rpf")
        .unwrap();
    fs::write(
        &inner_path,
        archive_entry_bytes(&outer_path, inner_entry, outer_archive.header.version),
    )
    .unwrap();
    let inner = crate::rpf::parse_file(&inner_path).unwrap();
    let hello = archive_entry_index(&inner, "hello.txt");
    assert_eq!(
        archive_entry_bytes(&inner_path, &inner.entries[hello], inner.header.version),
        b"nested edit"
    );

    // Add a file inside the nested archive.
    let added = temp.path().join("nested-added.bin");
    fs::write(&added, b"added below").unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![added]));
    cx.run_until_parked();
    fs::write(
        &inner_path,
        archive_entry_bytes(&outer_path, inner_entry, outer_archive.header.version),
    )
    .unwrap();
    let inner = crate::rpf::parse_file(&inner_path).unwrap();
    let added_index = archive_entry_index(&inner, "nested-added.bin");
    assert_eq!(
        archive_entry_bytes(
            &inner_path,
            &inner.entries[added_index],
            inner.header.version
        ),
        b"added below"
    );

    // Enter the nested folder and delete its file, then check the reopened
    // nested surface restored that folder.
    view.update(|window, cx| window.render_frame(cx));
    let folder_row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        let archive = surface.archive.as_ref().unwrap();
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "folder")
            .unwrap()
    });
    view.update(|window, cx| window.click(("rpf-row", folder_row), cx));
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 0usize), cx));
    shell.update(cx, |shell, cx| shell.open_archive_delete_prompt(cx));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.confirm_delete(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert!(surface.source_bytes.is_some());
        let archive = surface.archive.as_ref().unwrap();
        assert!(archive.entries[surface.current].name == "folder");
        assert!(surface.visible.is_empty());
    });
    fs::write(
        &inner_path,
        archive_entry_bytes(&outer_path, inner_entry, outer_archive.header.version),
    )
    .unwrap();
    let inner = crate::rpf::parse_file(&inner_path).unwrap();
    assert!(inner.entries.iter().all(|entry| entry.name != "inner.bin"));
    assert!(outer_path.with_file_name("outer.rpf.vice.bak").is_file());
    shell.update(cx, |shell, cx| shell.archive_up(cx));
    shell.update(cx, |shell, cx| shell.archive_up(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert!(surface.levels.is_empty());
        assert!(surface.source_bytes.is_none());
    });
}

#[gpui_kit::test]
fn nested_archive_edits_write_through_two_outer_levels(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let middle_base = temp.path().join("middle-base.rpf");
    fs::write(&middle_base, crate::rpf::tests::sample_rpf()).unwrap();
    let middle_archive = crate::rpf::parse_file(&middle_base).unwrap();
    let middle_full = temp.path().join("middle-full.rpf");
    crate::rpf::add_rpf7_file(
        &middle_base,
        &middle_full,
        &middle_archive,
        0,
        "inner.rpf",
        crate::rpf::tests::sample_rpf_with_resource(),
    )
    .unwrap();
    let outer_base = temp.path().join("outer-base.rpf");
    fs::write(&outer_base, crate::rpf::tests::sample_rpf()).unwrap();
    let outer_archive = crate::rpf::parse_file(&outer_base).unwrap();
    let outer_path = temp.path().join("demo/assets/deep.rpf");
    crate::rpf::add_rpf7_file(
        &outer_base,
        &outer_path,
        &outer_archive,
        0,
        "middle.rpf",
        fs::read(&middle_full).unwrap(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/deep.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    for name in ["middle.rpf", "inner.rpf"] {
        let row = cx.read(|cx| {
            let surface = shell.read(cx).rpf.as_ref().unwrap();
            let archive = surface.archive.as_ref().unwrap();
            surface
                .visible
                .iter()
                .position(|index| archive.entries[*index].name == name)
                .unwrap()
        });
        view.update(|window, cx| window.click(("rpf-row", row), cx));
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.click("rpf-open-nested", cx));
        cx.run_until_parked();
        view.update(|window, cx| window.render_frame(cx));
    }
    assert!(cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        surface.levels.len() == 2 && surface.nested_labels == vec!["middle.rpf", "inner.rpf"]
    }));
    let hello_row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        let archive = surface.archive.as_ref().unwrap();
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "hello.txt")
            .unwrap()
    });
    view.update(|window, cx| window.click(("rpf-row", hello_row), cx));
    view.update(|window, cx| window.render_frame(cx));
    let replacement = temp.path().join("deep-replacement.bin");
    fs::write(&replacement, b"deep edit").unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![replacement]));
    cx.run_until_parked();
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().unwrap();
        assert_eq!(surface.levels.len(), 2);
        assert_eq!(surface.nested_labels, vec!["middle.rpf", "inner.rpf"]);
    });
    let outer_archive = crate::rpf::parse_file(&outer_path).unwrap();
    let middle_entry = outer_archive
        .entries
        .iter()
        .find(|entry| entry.name == "middle.rpf")
        .unwrap();
    let middle_path = temp.path().join("check-middle.rpf");
    fs::write(
        &middle_path,
        archive_entry_bytes(&outer_path, middle_entry, outer_archive.header.version),
    )
    .unwrap();
    let middle_archive = crate::rpf::parse_file(&middle_path).unwrap();
    let inner_entry = middle_archive
        .entries
        .iter()
        .find(|entry| entry.name == "inner.rpf")
        .unwrap();
    let inner_path = temp.path().join("check-inner-deep.rpf");
    fs::write(
        &inner_path,
        archive_entry_bytes(&middle_path, inner_entry, middle_archive.header.version),
    )
    .unwrap();
    let inner_archive = crate::rpf::parse_file(&inner_path).unwrap();
    let hello = archive_entry_index(&inner_archive, "hello.txt");
    assert_eq!(
        archive_entry_bytes(
            &inner_path,
            &inner_archive.entries[hello],
            inner_archive.header.version
        ),
        b"deep edit"
    );
}

#[gpui_kit::test]
fn writes_a_gta_iv_archive_with_wtd_resources(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/gtiv.rpf"),
        crate::rpf::tests::sample_rpf2_with_data(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/gtiv.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    // Add a standalone WTD as a resource entry.
    let wtd = crate::wtd::tests::sample_wtd();
    let source = temp.path().join("added.wtd");
    fs::write(&source, &wtd).unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/gtiv.rpf");
    assert!(archive_path.with_file_name("gtiv.rpf.vice.bak").is_file());
    let archive = crate::rpf::parse_any_file(&archive_path).unwrap();
    let added = archive
        .entries
        .iter()
        .find(|entry| entry.name == "added.wtd")
        .expect("the added resource");
    assert!(matches!(
        added.kind,
        crate::rpf::RpfEntryKind::Resource { .. }
    ));
    assert_eq!(
        archive_entry_bytes(&archive_path, added, archive.header.version),
        wtd
    );

    // Rebuild the existing tex.wtd from a DDS.
    view.update(|window, cx| window.render_frame(cx));
    let row = cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        surface
            .visible
            .iter()
            .position(|index| archive.entries[*index].name == "tex.wtd")
            .expect("the texture row")
    });
    view.update(|window, cx| window.click(("rpf-row", row), cx));
    view.update(|window, cx| window.render_frame(cx));
    let dds = temp.path().join("replacement.dds");
    fs::write(&dds, crate::texture::sample_dxt1()).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![dds.clone()]));
    cx.run_until_parked();

    let archive = crate::rpf::parse_any_file(&archive_path).unwrap();
    let entry = archive
        .entries
        .iter()
        .find(|entry| entry.name == "tex.wtd")
        .expect("the replaced resource");
    let resource = archive_entry_bytes(&archive_path, entry, archive.header.version);
    let dictionary = crate::wtd::parse(&resource).unwrap();
    assert_eq!(dictionary.textures.len(), 1);
    assert_eq!(dictionary.textures[0].name, "tex");
    assert_eq!(
        (dictionary.textures[0].width, dictionary.textures[0].height),
        (4, 4)
    );
}

#[gpui_kit::test]
fn writes_a_red_dead_redemption_archive_with_wtd_resources(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/rdr.rpf"),
        crate::rpf::tests::sample_rpf6_with_data(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/rdr.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let wtd = crate::wtd::tests::sample_wtd();
    let source = temp.path().join("added.wtd");
    fs::write(&source, &wtd).unwrap();
    shell.update(cx, |shell, cx| shell.add_archive_file(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    cx.run_until_parked();

    let archive_path = temp.path().join("demo/assets/rdr.rpf");
    let archive = crate::rpf::parse_any_file(&archive_path).unwrap();
    let added = archive
        .entries
        .iter()
        .find(|entry| entry.name == "added.wtd")
        .expect("the added resource");
    assert!(matches!(
        added.kind,
        crate::rpf::RpfEntryKind::Resource { .. }
    ));
    assert_eq!(
        archive_entry_bytes(&archive_path, added, archive.header.version),
        wtd
    );
    assert_eq!(
        archive_entry_bytes(&archive_path, &archive.entries[2], archive.header.version,),
        crate::wtd::tests::sample_wtd()
    );
}

#[gpui_kit::test]
fn selecting_a_gta_iv_rpf_opens_its_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/gtiv.rpf"),
        crate::rpf::tests::sample_rpf2(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/gtiv.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.header.version, crate::rpf::RPF2_MAGIC);
        assert_eq!(archive.entries.len(), 3);
        assert_eq!(archive.entries[1].name, "hello.txt");
        assert_eq!(surface.visible, vec![1, 2]);
    });
    view.update(|window, cx| window.click("rpf-close", cx));
    assert!(cx.read(|cx| shell.read(cx).rpf.is_none()));
}

#[gpui_kit::test]
fn selecting_a_red_dead_redemption_rpf_opens_its_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/rdr.rpf"),
        crate::rpf::tests::sample_rpf6(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/rdr.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.header.version, crate::rpf::RPF6_MAGIC);
        assert_eq!(archive.entries.len(), 4);
        assert_eq!(surface.visible, vec![1, 2]);
        assert_eq!(archive.entries[3].name, "hello.txt");
    });
    view.update(|window, cx| window.click("rpf-close", cx));
    assert!(cx.read(|cx| shell.read(cx).rpf.is_none()));
}

#[gpui_kit::test]
fn encrypted_red_dead_redemption_archive_uses_a_local_game_key(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let (file, key) = crate::rpf::tests::sample_rpf6_encrypted();
    fs::write(temp.path().join("demo/assets/rdr.rpf"), file).unwrap();
    let mut exe = vec![0u8; 2048];
    exe[512..544].copy_from_slice(&key);
    fs::write(temp.path().join("rdr.exe"), exe).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/rdr.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.error.is_none());
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.header.version, crate::rpf::RPF6_MAGIC);
        assert_eq!(archive.entries[1].name, "folder");
        assert_eq!(archive.entries[2].name, "tex.wtd");
    });
    view.update(|window, cx| window.click("rpf-close", cx));
    assert!(cx.read(|cx| shell.read(cx).rpf.is_none()));
}

#[gpui_kit::test]
fn encrypted_gta_iv_archive_uses_a_local_game_key(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let (file, key) = crate::rpf::tests::sample_rpf2_encrypted();
    fs::write(temp.path().join("demo/assets/gtiv.rpf"), file).unwrap();
    let mut exe = vec![0u8; 2048];
    exe[512..544].copy_from_slice(&key);
    fs::write(temp.path().join("GTAIV.exe"), exe).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/gtiv.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.error.is_none());
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.header.version, crate::rpf::RPF2_MAGIC);
        assert_eq!(archive.entries[1].name, "hello.txt");
        assert_eq!(archive.entries[2].name, "tex.wtd");
    });
    view.update(|window, cx| window.click("rpf-close", cx));
}

#[gpui_kit::test]
fn replaces_an_entry_in_an_encrypted_gta_v_archive(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let (file, key) = crate::rpf::tests::sample_rpf_encrypted();
    fs::write(temp.path().join("demo/assets/pack.rpf"), file).unwrap();
    let mut exe = vec![0u8; 2048];
    exe[512..544].copy_from_slice(&key);
    fs::write(temp.path().join("GTA5.exe"), exe).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click(("rpf-row", 1usize), cx));
    view.update(|window, cx| window.render_frame(cx));

    let replacement = b"encrypted replacement payload".to_vec();
    let source = temp.path().join("replacement.bin");
    fs::write(&source, &replacement).unwrap();
    shell.update(cx, |shell, cx| shell.replace_archive_entry(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    cx.run_until_parked();

    assert!(temp.path().join("demo/assets/pack.rpf.vice.bak").is_file());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.error.is_none());
        let archive = surface.archive.as_ref().expect("the decrypted archive");
        assert_eq!(archive.entries[2].name, "hello.txt");
        assert_eq!(archive.entries[2].size(), Some(replacement.len() as u32));
    });
}

#[gpui_kit::test]
fn encrypted_gta_v_archive_uses_a_local_game_key(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let (file, key) = crate::rpf::tests::sample_rpf_encrypted();
    fs::write(temp.path().join("demo/assets/pack.rpf"), file).unwrap();
    let mut exe = vec![0u8; 2048];
    exe[512..544].copy_from_slice(&key);
    fs::write(temp.path().join("GTA5.exe"), exe).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/pack.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("archive-section").is_some());
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("rpf-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.error.is_none());
        let archive = surface.archive.as_ref().expect("the parsed archive");
        assert_eq!(archive.header.version, crate::rpf::RPF7_MAGIC);
        assert_eq!(archive.entries[2].name, "hello.txt");
        assert_eq!(archive.entries[3].name, "tex.ytd");
    });
    view.update(|window, cx| window.click("rpf-close", cx));
}

#[gpui_kit::test]
fn encrypted_red_dead_redemption_archive_without_a_game_says_so(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let (file, _) = crate::rpf::tests::sample_rpf6_encrypted();
    fs::write(temp.path().join("demo/assets/rdr.rpf"), file).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/rdr.rpf").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("open-rpf", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let surface = shell.read(cx).rpf.as_ref().expect("the archive view");
        assert!(surface.archive.is_none());
        assert_eq!(
            surface.error.as_deref(),
            Some(crate::i18n::t("rpf.key_missing").as_str())
        );
    });
    view.update(|window, cx| window.click("rpf-close", cx));
}

#[gpui_kit::test]
fn selecting_a_gta_iv_wtd_opens_its_texture_dictionary(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/wall.wtd"),
        crate::wtd::tests::sample_wtd(),
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(Path::new("assets/wall.wtd").into()), cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("wtd-section").is_some());
    view.update(|window, cx| window.click("open-wtd", cx));
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("wtd-view").is_some());
    cx.read(|cx| {
        let surface = shell.read(cx).wtd.as_ref().expect("the texture dictionary");
        let dictionary = surface.dictionary.as_ref().expect("the parsed dictionary");
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].name, "wall");
        assert!(surface.image.is_some());
        assert!(surface.error.is_none());
    });
    view.update(|window, cx| window.click("wtd-close", cx));
    assert!(cx.read(|cx| shell.read(cx).wtd.is_none()));
}

#[gpui_kit::test]
fn project_search_finds_files_in_any_folder_and_reveals_the_choice(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    let deep = temp.path().join("demo/stream/textures");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("Harbor_Wall.dds"), b"dds").unwrap();
    fs::write(deep.join("harbor_roof.dds"), b"dds").unwrap();
    cx.update_window(handle, |_, window, cx| window.press("ctrl-shift-f", cx))
        .unwrap();
    cx.run_until_parked();
    let matches =
        |cx: &mut TestAppContext| cx.read(|cx| shell.read(cx).search.as_ref().unwrap().hits.len());
    cx.update_window(handle, |_, window, cx| window.input("HARBOR", cx))
        .unwrap();
    assert_eq!(matches(cx), 2);
    cx.update_window(handle, |_, window, cx| {
        // A path query narrows to one folder; Enter moves to the results.
        window.press("ctrl-a", cx);
        window.input("textures/harbor_w", cx);
    })
    .unwrap();
    assert_eq!(matches(cx), 1);
    cx.update_window(handle, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        let search = shell.read(cx).search.as_ref().unwrap();
        assert!(search.results_focus.is_focused(window));
        assert_eq!(search.selected, Some(0));
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.search.is_none());
        assert_eq!(shell.browser.current, Path::new("stream").join("textures"));
        assert_eq!(
            shell.browser.selection().unwrap().relative,
            Path::new("stream").join("textures").join("Harbor_Wall.dds")
        );
    });
    // A new search reuses the listing; Escape closes it and returns to the list.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-shift-f", cx);
        window.input("missing", cx);
    })
    .unwrap();
    assert_eq!(matches(cx), 0);
    cx.update_window(handle, |_, window, cx| {
        window.press("escape", cx);
        assert!(shell.read(cx).search.is_none());
        assert!(shell.read(cx).list_focus.is_focused(window));
    })
    .unwrap();
}

#[gpui_kit::test]
fn content_search_finds_lines_and_opens_the_editor_at_the_match(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::write(
        temp.path().join("demo/assets/script.lua"),
        "first line\nlocal harbor = 1\n",
    )
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.press("ctrl-shift-f", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_search_scope(SearchScope::Contents, cx)
        });
        window.input("HARBOR", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let hits = &shell.read(cx).search.as_ref().unwrap().hits;
        assert_eq!(hits.len(), 1);
        match &hits[0] {
            SearchHit::Content {
                path,
                line,
                column,
                preview,
            } => {
                assert_eq!(path, Path::new("assets/script.lua"));
                assert_eq!((*line, *column), (1, 6));
                assert!(preview.contains("harbor"));
            }
            other => panic!("expected a content hit, got {other:?}"),
        }
    });
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_search_hit(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.search.is_none());
        assert!(shell.show_editor);
        let editor = shell.editor.as_ref().unwrap().read(cx);
        assert_eq!(
            editor.active_text(cx).as_deref(),
            Some("first line\nlocal harbor = 1\n")
        );
        assert_eq!(
            editor.cursor_position(cx),
            Some(lsp_types::Position::new(1, 6))
        );
    });
}

#[gpui_kit::test]
fn hex_view_opens_the_project_manifest_from_the_properties_button(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    cx.update_window(handle, |_, window, cx| {
        // Back to the project root, then select the manifest row (folders sort first).
        window.press("backspace", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("down", cx);
        window.render_frame(cx);
        assert_eq!(
            shell
                .read(cx)
                .browser
                .selection()
                .map(|entry| entry.relative.clone()),
            Some(Path::new("project.VICEPF").to_path_buf())
        );
        window.click("open-hex", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let view = shell.read(cx).hex.as_ref().expect("hex view");
        // "demo" is four bytes, so the manifest is the 26-byte header plus the name.
        assert_eq!(view.len, Some(30));
        assert_eq!(view.chunks.byte(0), Some(b'V'));
        assert_eq!(view.chunks.byte(29), Some(b'o'));
        window.press("escape", cx);
        assert!(shell.read(cx).hex.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn hex_view_opens_from_properties_and_scrolls_a_huge_sparse_file(cx: &mut TestAppContext) {
    use crate::hex::Signature;
    use std::io::Write as _;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    // A 4 GiB sparse file: larger than 32-bit offsets and than any pixel-scrolled list.
    let file = temp.path().join("demo/assets/huge.rpf");
    let mut opened = fs::File::create(&file).unwrap();
    opened.write_all(b"7FPR").unwrap();
    opened.set_len(4 * 1024 * 1024 * 1024).unwrap();
    drop(opened);
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.refresh(cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        // The list sorts by name, so "huge.rpf" is first.
        window.press("down", cx);
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).browser.selection().unwrap().relative,
            Path::new("assets").join("huge.rpf")
        );
        window.click("open-hex", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let view = shell.read(cx).hex.as_ref().expect("hex view");
        assert_eq!(view.len, Some(4 * 1024 * 1024 * 1024));
        assert_eq!(view.signature, Some(Signature::Rpf('7')));
        assert_eq!(view.chunks.byte(0), Some(b'7'));
        assert!(view.focus.is_focused(window));
    })
    .unwrap();
    // Jump to the end and back; each viewport loads its chunk without stalling the UI.
    cx.update_window(handle, |_, window, cx| {
        window.press("end", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let view = shell.read(cx).hex.as_ref().unwrap();
        let end = 4 * 1024 * 1024 * 1024 - 1;
        assert_eq!(view.chunks.byte(end), Some(0));
        window.press("pageup", cx);
        window.press("pageup", cx);
        window.press("home", cx);
        window.render_frame(cx);
        assert_eq!(shell.read(cx).hex.as_ref().unwrap().top_row(), 0);
        window.press("escape", cx);
        assert!(shell.read(cx).hex.is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn hex_view_reads_on_demand_jumps_to_offsets_and_closes_with_escape(cx: &mut TestAppContext) {
    use crate::hex::Signature;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    // 3 MiB: the start and the end live in different 64 KiB chunks.
    let mut bytes = vec![0u8; 3 * 1024 * 1024];
    bytes[..4].copy_from_slice(b"RSC7");
    let end = bytes.len() - 1;
    bytes[end] = 0xab;
    fs::write(temp.path().join("demo/assets/big.ytd"), &bytes).unwrap();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.refresh(cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_hex(Path::new("assets").join("big.ytd"), window, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let view = shell.read(cx).hex.as_ref().unwrap();
        assert_eq!(view.len, Some(bytes.len() as u64));
        assert_eq!(view.signature, Some(Signature::Rsc('7')));
        assert_eq!(view.chunks.byte(0), Some(b'R'));
        assert_eq!(view.chunks.byte(end as u64), None);
        assert!(view.focus.is_focused(window));
        window.press("ctrl-g", cx);
        window.input("0x2FFFFF", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let view = shell.read(cx).hex.as_ref().unwrap();
        assert_eq!(view.mark, Some(end as u64));
        assert_eq!(view.chunks.byte(end as u64), Some(0xab));
        assert!(view.goto_error.is_none());
        assert!(view.focus.is_focused(window));
        window.press("home", cx);
        assert_eq!(shell.read(cx).hex.as_ref().unwrap().top_row(), 0);
        window.press("escape", cx);
        assert!(shell.read(cx).hex.is_none());
        assert!(shell.read(cx).list_focus.is_focused(window));
    })
    .unwrap();
}

/// Opens a dropdown in one frame and picks an option in the next, as a reader would.
fn choose_dropdown(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str, label: &str) {
    let id = id.to_owned();
    let label = label.to_owned();
    cx.update_window(handle, move |_, window, cx| window.click(id, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, move |_, window, cx| {
        click_menu_item(window, &label, cx)
    })
    .unwrap();
    cx.run_until_parked();
}

fn error_message(shell: &Shell) -> &str {
    match &shell.feedback {
        Feedback::Error { message, .. } => message,
        _ => panic!("expected a workspace error"),
    }
}

fn assert_history(actual: &[Recent], expected: &[Recent]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.id, expected.id);
        assert_eq!(actual.name, expected.name);
        assert_eq!(actual.path, expected.path);
        assert_eq!(actual.created, expected.created);
    }
}

#[gpui_kit::test]
fn missing_recent_can_be_reopened_at_its_new_path_or_removed(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let active = Project::create_for_game(&temp.path().join("active"), Game::GtaVi).unwrap();
    let moved = Project::create(&temp.path().join("harbor")).unwrap();
    let mut history = Vec::new();
    Recent::record(&mut history, &moved, true);
    let store = SettingsStore(temp.path().join("settings"));
    store.save_history(&history).unwrap();
    let new_manifest = moved.root.join("relocated.VICEPF");
    fs::rename(&moved.manifest_path, &new_manifest).unwrap();

    let (handle, shell) = open_shell(cx, temp.path());
    shell.update(cx, |shell, cx| {
        shell.load(active.manifest_path.clone(), None, cx)
    });
    cx.run_until_parked();
    let history = shell.read_with(cx, |shell, _| shell.history.clone());
    let history_file = store.0.join("history.json");
    let saved_history = fs::read(&history_file).unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.click("Projects", cx);
        window.click(("recent", 1usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let state = shell.read(cx);
        assert_eq!(state.project.as_ref().unwrap().id, active.id);
        assert_eq!(state.history.len(), 2);
        assert!(error_message(state).contains("could not be found"));
        assert!(error_message(state).contains(&moved.manifest_path.display().to_string()));
        assert!(window.find("remove-missing-project").visible());
        window.click("choose-project-file", cx);
    })
    .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let state = shell.read(cx);
        let project = state.project.as_ref().unwrap();
        assert!(state.page == Page::Projects);
        assert_eq!(state.selected_game, Some(active.game));
        assert_eq!(project.id, active.id);
        assert_eq!(project.manifest_path, active.manifest_path);
        assert_history(&state.history, &history);
        assert_eq!(fs::read(&history_file).unwrap(), saved_history);
        assert!(window.find("remove-missing-project").visible());
        window.click("choose-project-file", cx);
    })
    .unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![new_manifest.clone()]));
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.project.as_ref().unwrap().id, moved.id);
        assert_eq!(shell.store.history().unwrap()[0].path, new_manifest);
        assert_eq!(shell.history.len(), 2);
    });
    fs::remove_file(&new_manifest).unwrap();
    shell.update(cx, |shell, cx| shell.close(cx));
    cx.update_window(handle, |_, window, cx| {
        window.click("Projects", cx);
        window.click(("recent", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.click("remove-missing-project", cx)
    })
    .unwrap();
    shell.read_with(cx, |shell, _| {
        assert_history(&shell.history, &history[..1]);
        assert_history(&shell.store.history().unwrap(), &history[..1]);
        assert!(moved.root.is_dir());
    });
}

#[gpui_kit::test]
fn corrupt_recent_offers_a_file_picker_without_missing_project_removal(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create(&temp.path().join("harbor")).unwrap();
    let manifest = fs::read(&project.manifest_path).unwrap();
    fs::write(&project.manifest_path, b"broken").unwrap();
    let store = SettingsStore(temp.path().join("settings"));
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    store.save_history(&history).unwrap();

    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.click("Projects", cx);
        window.click(("recent", 0usize), cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        window.render_frame(cx);
        let state = shell.read(cx);
        let message = error_message(state);
        assert!(message.contains(&project.manifest_path.display().to_string()));
        assert!(message.contains("Incomplete VICEPF header"));
        assert!(window.find("choose-project-file").visible());
        assert!(window.find("dismiss-error").visible());
        assert!(window.try_find("remove-missing-project").is_none());
        assert_history(&state.history, &history);
        assert_history(&store.history().unwrap(), &history);
        window.click("choose-project-file", cx);
    });

    assert!(cx.did_prompt_for_paths());
    fs::write(&project.manifest_path, manifest).unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![project.manifest_path.clone()]));
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.project.as_ref().unwrap().id, project.id);
        assert!(matches!(shell.feedback, Feedback::Idle));
    });
}

#[gpui_kit::test]
fn opening_a_deleted_asset_offers_refresh_and_drops_the_stale_row(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    fs::remove_file(temp.path().join("demo/assets/shot-00.dat")).unwrap();
    open_first_asset_with_enter(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        assert!(!shell.read(cx).show_editor);
        let message = error_message(shell.read(cx));
        assert!(message.contains("shot-00.dat") && message.contains("moved or deleted"));
        window.click("refresh-after-error", cx);
    })
    .unwrap();
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.browser.visible_len(), 0);
        assert!(matches!(shell.feedback, Feedback::Idle));
    });
}

#[gpui_kit::test]
fn creating_a_game_project_warns_when_the_game_is_missing(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let game_dir = temp.path().join("game");
    fs::create_dir(&game_dir).unwrap();
    let project_dir = game_dir.join("VICE Project");
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.selected_game = Some(Game::GtaVLegacy);
            shell.pick(true, window, cx);
        });
    })
    .unwrap();
    navigate_new_project(cx, handle, &shell, &game_dir);
    assert!(cx.read(|cx| {
        shell
            .read(cx)
            .new_project
            .as_ref()
            .is_some_and(|dialog| dialog.missing_game)
    }));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("new-project-create", cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(project_dir.join(MANIFEST).exists());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.project.as_ref().unwrap().root, project_dir);
        assert_eq!(shell.selected_game, Some(Game::GtaVLegacy));
    });
}

#[gpui_kit::test]
fn failed_creation_keeps_the_dialog_and_preserves_existing_files(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let existing = temp.path().join("existing");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("keep.txt"), "original").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("game-max-payne-3", cx);
        window.click("new", cx);
    })
    .unwrap();
    navigate_new_project(cx, handle, &shell, temp.path());
    set_new_project_name(cx, handle, &shell, "existing");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("new-project-create", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        let dialog = shell.new_project.as_ref().expect("the dialog stays open");
        assert!(
            dialog
                .name_error
                .as_deref()
                .is_some_and(|error| error.contains("already exists"))
        );
    });
    assert!(!existing.join(MANIFEST).exists());

    let fresh = temp.path().join("fresh");
    set_new_project_name(cx, handle, &shell, "fresh");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("new-project-create", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.project.as_ref().unwrap().root.clone()),
        fresh
    );
    assert!(!existing.join(MANIFEST).exists());
    assert_eq!(fs::read(existing.join("keep.txt")).unwrap(), b"original");
}

#[gpui_kit::test]
fn corrupt_settings_are_reported_and_preserved_when_preferences_change(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let folder = temp.path().join("settings");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("settings.json");
    fs::write(&file, "{bad").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        assert!(error_message(shell.read(cx)).contains(&file.display().to_string()));
        window.click("dismiss-error", cx);
        window.click("Settings", cx);
    })
    .unwrap();
    choose_dropdown(cx, handle, "density", "Compact");
    cx.update_window(handle, |_, _, cx| {
        assert!(error_message(shell.read(cx)).contains("session only"));
    })
    .unwrap();
    assert_eq!(fs::read(file).unwrap(), b"{bad");
}

#[gpui_kit::test]
fn preferences_write_failure_recovers_on_the_next_change(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let folder = temp.path().join("settings");
    let (handle, shell) = open_shell(cx, temp.path());
    fs::write(&folder, b"blocked").unwrap();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.click("Settings", cx));
    choose_dropdown(cx, handle, "density", "Compact");
    view.update(|window, cx| {
        let state = shell.read(cx);
        assert!(state.prefs.compact);
        let message = error_message(state);
        assert!(message.contains("Could not save") && message.contains("session only"));
        assert!(message.contains(&folder.join("settings.json").display().to_string()));
        assert!(window.find("dismiss-error").visible());
    });

    fs::remove_file(&folder).unwrap();
    shell.update(cx, |shell, cx| {
        shell.prefs.show_background_activity = false;
        shell.save_prefs(cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("dismiss-error").is_none());
        let saved = shell.read(cx).store.preferences().unwrap();
        assert!(saved.compact);
        assert!(!saved.show_background_activity);
    });
}

#[gpui_kit::test]
fn history_write_failure_recovers_without_restoring_removed_recents(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let folder = temp.path().join("settings");
    let store = SettingsStore(folder.clone());
    let mut history = Vec::new();
    for name in ["keep", "second", "first"] {
        let project = Project::create(&temp.path().join(name)).unwrap();
        Recent::record(&mut history, &project, true);
    }
    store.save_history(&history).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let backup = temp.path().join("settings-backup");
    fs::rename(&folder, &backup).unwrap();
    fs::write(&folder, b"blocked").unwrap();

    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.click("Projects", cx);
        window.click(("forget", 0usize), cx);
        let state = shell.read(cx);
        let message = error_message(state);
        assert!(message.contains("Could not save") && message.contains("session only"));
        assert!(message.contains(&folder.join("history.json").display().to_string()));
        assert!(window.find("dismiss-error").visible());
        assert_history(&state.history, &history[1..]);
    });

    fs::remove_file(&folder).unwrap();
    fs::rename(&backup, &folder).unwrap();
    assert_history(&store.history().unwrap(), &history);
    view.update(|window, cx| {
        window.click(("forget", 0usize), cx);
        assert!(window.try_find("dismiss-error").is_none());
        assert_history(&shell.read(cx).history, &history[2..]);
    });
    assert_history(&store.history().unwrap(), &history[2..]);
}

#[gpui_kit::test]
fn keyboard_selection_scrolls_to_a_virtual_row(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 64);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let scroll = shell.read(cx).list_scroll.clone();
        assert!(scroll.is_scrollable());
        assert_eq!(scroll.is_scrolled_to_end(), Some(false));
        assert!(shell.read(cx).list_focus.is_focused(window));

        window.press("up", cx);
        let last = Path::new("assets").join("shot-63.dat");
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&last));
        assert_eq!(scroll.is_scrolled_to_end(), Some(true));
        window.press("up", cx);
        assert_eq!(
            shell.read(cx).browser.selected.as_deref(),
            Some(Path::new("assets/shot-62.dat"))
        );

        let bounds = scroll.0.borrow().base_handle.bounds();
        let bottom_row = point(bounds.center().x, bounds.bottom() - px(8.));
        window.pointer_down(bottom_row, MouseButton::Left, cx);
        window.pointer_up(bottom_row, MouseButton::Left, cx);
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&last));
    })
    .unwrap();
}

fn assert_visible_assets(shell: &Entity<Shell>, cx: &App, expected: &[&Path]) {
    let browser = &shell.read(cx).browser;
    assert_eq!(browser.visible_len(), expected.len());
    for (index, &path) in expected.iter().enumerate() {
        assert_eq!(browser.visible_row(index).unwrap().relative, path);
    }
}

#[gpui_kit::test]
fn asset_size_header_sorts_both_directions_and_preserves_selection(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 3);
    let assets = temp.path().join("demo/assets");
    fs::write(assets.join("shot-00.dat"), b"12345").unwrap();
    fs::write(assets.join("shot-01.dat"), b"x").unwrap();
    fs::write(assets.join("shot-02.dat"), b"123").unwrap();

    cx.update_window(handle, |_, window, cx| window.click("refresh", cx))
        .unwrap();
    cx.run_until_parked();
    let selected = Path::new("assets/shot-02.dat");
    cx.update_window(handle, |_, window, cx| {
        window.click(ElementId::Path(selected.into()), cx);
        window.click("sort-size", cx);
    })
    .unwrap();
    let ascending = [
        Path::new("assets/shot-01.dat"),
        Path::new("assets/shot-02.dat"),
        Path::new("assets/shot-00.dat"),
    ];
    cx.read(|cx| {
        assert_visible_assets(&shell, cx, &ascending);
        assert_eq!(
            shell.read(cx).browser.selection().unwrap().relative,
            selected
        );
    });

    cx.update_window(handle, |_, window, cx| window.click("sort-size", cx))
        .unwrap();
    let descending = [
        Path::new("assets/shot-00.dat"),
        Path::new("assets/shot-02.dat"),
        Path::new("assets/shot-01.dat"),
    ];
    cx.read(|cx| {
        assert_visible_assets(&shell, cx, &descending);
        assert_eq!(
            shell.read(cx).browser.selection().unwrap().relative,
            selected
        );
    });

    cx.update_window(handle, |_, window, cx| window.click("sort-name", cx))
        .unwrap();
    cx.read(|cx| {
        assert_visible_assets(
            &shell,
            cx,
            &[
                Path::new("assets/shot-00.dat"),
                Path::new("assets/shot-01.dat"),
                Path::new("assets/shot-02.dat"),
            ],
        );
        assert_eq!(
            shell.read(cx).browser.selection().unwrap().relative,
            selected
        );
    });
}

fn click_menu_item(window: &mut Window, label: &str, cx: &mut App) {
    // Lay out a few frames: text with fallback fonts can register a frame later.
    for _ in 0..8 {
        window.render_frame(cx);
        let mut menu = window.within("popup-menu");
        if let Some(id) = menu
            .try_find_by_label(label)
            .map(|item| item.path().last().unwrap().clone())
        {
            menu.click(id, cx);
            return;
        }
    }
    panic!("missing menu item {label}");
}

#[gpui_kit::test]
fn right_click_selects_the_row_the_menu_acts_on(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 3);
    let target = Path::new("assets").join("shot-01.dat");
    let row = ElementId::Path(target.as_path().into());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        assert!(shell.read(cx).browser.selected.is_none());
        window.right_click(row.clone(), cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            shell.read(cx).browser.selected.as_ref(),
            Some(&target),
            "the menu should select its row"
        );
        assert_eq!(window.find(row).selected(), Some(true));
    });
}

#[gpui_kit::test]
fn asset_menu_copies_and_opens_the_right_clicked_filtered_file(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 13);
    let target = Path::new("assets").join("shot-12.dat");
    fs::write(temp.path().join("demo").join(&target), "selected from menu").unwrap();
    let row = ElementId::Path(target.as_path().into());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.press("ctrl-f", cx);
        window.input("2.dat", cx);
        window.press("enter", cx);
    });
    view.update(|window, cx| {
        window.press("down", cx);
        assert_eq!(
            shell.read(cx).browser.selected.as_deref(),
            Some(Path::new("assets/shot-02.dat"))
        );
        window.right_click(row.clone(), cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(row.clone()).selected(), Some(true));
        assert!(!shell.read(cx).show_editor);
        let menu = window.within("popup-menu");
        assert!(menu.find_by_label("Open as Text").visible());
        assert!(menu.try_find_by_label("Open Folder").is_none());
        assert!(menu.try_find_by_label("Refresh").is_none());
        click_menu_item(window, "Copy Relative Path", cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("popup-menu").is_none());
        assert!(shell.read(cx).list_focus.is_focused(window));
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            target.to_str()
        );
        window.right_click(row, cx);
    });
    view.update(|window, cx| click_menu_item(window, "Open as Text", cx));
    cx.run_until_parked();
    view.update(|window, cx| {
        assert!(shell.read(cx).show_editor);
        window.press("ctrl-a", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("selected from menu")
        );
    });
}

#[gpui_kit::test]
fn folder_menus_target_the_clicked_tree_or_asset_row(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.right_click("fold:", cx);
    });
    view.update(|window, cx| {
        assert_eq!(shell.read(cx).browser.current, Path::new("assets"));
        assert!(shell.read(cx).browser.expanded.contains(Path::new("")));
        click_menu_item(window, "Copy Relative Path", cx);
    });
    view.update(|window, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(".")
        );
        window.right_click("dir:", cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        let mut menu = window.within("popup-menu");
        assert!(menu.try_find_by_label("Open as Text").is_none());
        menu.press("down", cx);
        assert_eq!(menu.find_by_label("Open Folder").selected(), Some(true));
        menu.press("enter", cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("popup-menu").is_none());
        assert_eq!(shell.read(cx).browser.current, Path::new(""));
        assert!(shell.read(cx).list_focus.is_focused(window));
        window.right_click(ElementId::Path(Path::new("assets").into()), cx);
    });
    view.update(|window, cx| click_menu_item(window, "Open Folder", cx));
    view.update(|_, cx| assert_eq!(shell.read(cx).browser.current, Path::new("assets")));
}

#[gpui_kit::test]
fn empty_asset_list_menu_can_be_cancelled_and_refreshes_files(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 0);
    fs::write(temp.path().join("demo/assets/new.txt"), "new").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.right_click("asset-focus", cx));
    view.update(|window, cx| {
        window.render_frame(cx);
        let mut menu = window.within("popup-menu");
        assert!(menu.find_by_label("Refresh").visible());
        assert!(menu.try_find_by_label("Open as Text").is_none());
        menu.press("escape", cx);
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("popup-menu").is_none());
        assert_visible_assets(&shell, cx, &[]);
        window.right_click("asset-focus", cx);
    });
    view.update(|window, cx| click_menu_item(window, "Refresh", cx));
    cx.run_until_parked();
    view.update(|_, cx| assert_visible_assets(&shell, cx, &[Path::new("assets/new.txt")]));
}

#[gpui_kit::test]
fn toolbar_filter_routes_list_keys_to_matching_assets(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 13);
    let first = Path::new("assets").join("shot-02.dat");
    let second = Path::new("assets").join("shot-12.dat");
    fs::write(temp.path().join("demo").join(&second), "twelfth shot").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.click("filter-assets", cx);
        let filter = shell.read(cx).asset_filter.as_ref().unwrap();
        assert!(filter.input.focus_handle(cx).is_focused(window));
        window.input("2.DaT", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_visible_assets(&shell, cx, &[&first, &second]);
        window.press("enter", cx);
    });
    view.update(|window, cx| {
        assert!(shell.read(cx).list_focus.is_focused(window));
        window.press("down", cx);
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&first));
        window.press("down", cx);
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&second));
        window.press("up", cx);
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&first));
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            first.to_str()
        );
        window.press("down", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert!(shell.read(cx).show_editor);
        window.press("ctrl-a", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("twelfth shot")
        );
    });
}

#[gpui_kit::test]
fn shortcut_filter_restores_all_assets_on_escape_and_close(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 3);
    let all = [
        Path::new("assets/shot-00.dat"),
        Path::new("assets/shot-01.dat"),
        Path::new("assets/shot-02.dat"),
    ];
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        assert!(shell.read(cx).list_focus.is_focused(window));
        window.press("ctrl-f", cx);
        let filter = shell.read(cx).asset_filter.as_ref().unwrap();
        assert!(filter.input.focus_handle(cx).is_focused(window));
        window.input("01", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_visible_assets(&shell, cx, &[all[1]]);
        window.press("escape", cx);
    });
    view.update(|window, cx| {
        assert!(shell.read(cx).list_focus.is_focused(window));
        assert!(window.try_find("close-filter").is_none());
        assert_visible_assets(&shell, cx, &all);
        window.press("ctrl-f", cx);
        window.input("assets", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_visible_assets(&shell, cx, &[]);
        window.click("close-filter", cx);
    });
    view.update(|_, cx| assert_visible_assets(&shell, cx, &all));
}

// Independent SHA-256 vectors for the exact bytes b"asset" and b"changed".
const ASSET_SHA256: &str = "d59386e0ae435e292fbe0ebcdb954b75ed5fb3922091277cb19f798fc5d50718";
const CHANGED_SHA256: &str = "d67e2e944994496c8d8ec76eed0cf9f09679448d584b532bebf941852a37f5ed";

fn open_sha256_properties(cx: &mut TestAppContext, directory: &Path) -> VisualTestContext {
    let (handle, _) = open_assets(cx, directory, 2);
    cx.simulate_window_resize(handle, size(px(1100.), px(900.)));
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
    });
    cx.run_until_parked();
    view
}

fn assert_sha256_idle(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    assert_eq!(
        window.find("calculate-sha256").label(),
        Some("Calculate SHA-256")
    );
    assert!(window.try_find("copy-sha256").is_none());
    assert!(window.try_find("cancel-sha256").is_none());
    assert!(window.try_find("sha256-error").is_none());
}

fn assert_copies_sha256(window: &mut Window, cx: &mut App, expected: &str) {
    window.render_frame(cx);
    let result = window.find("sha256-digest");
    assert_eq!(result.label().unwrap().replace(' ', ""), expected);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("before copy".into()));
    window.click("copy-sha256", cx);
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().as_deref(),
        Some(expected)
    );
}

#[gpui_kit::test]
fn properties_sha256_is_on_demand_and_switching_files_clears_the_result(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let mut view = open_sha256_properties(cx, temp.path());
    view.update(|window, cx| {
        assert_sha256_idle(window, cx);
        window.click("calculate-sha256", cx);
        assert!(window.find("cancel-sha256").visible());
        assert!(window.try_find("copy-sha256").is_none());
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_copies_sha256(window, cx, ASSET_SHA256);
        window.click(ElementId::Path(Path::new("assets/shot-01.dat").into()), cx);
        assert_sha256_idle(window, cx);
    });
    cx.run_until_parked();
    view.update(assert_sha256_idle);
}

#[gpui_kit::test]
fn properties_sha256_retries_a_deleted_file_and_refresh_invalidates_its_digest(
    cx: &mut TestAppContext,
) {
    let temp = tempdir().unwrap();
    let mut view = open_sha256_properties(cx, temp.path());
    let file = temp.path().join("demo/assets/shot-00.dat");
    fs::remove_file(&file).unwrap();
    view.update(|window, cx| window.click("calculate-sha256", cx));
    cx.run_until_parked();
    view.update(|window, cx| {
        window.render_frame(cx);
        let error = window.find("sha256-error");
        assert!(error.visible());
        assert_eq!(error.role(), Some(gpui_kit::Role::Alert));
        assert_eq!(
            window.find("calculate-sha256").label(),
            Some("Retry SHA-256")
        );
        assert!(window.try_find("copy-sha256").is_none());
        fs::write(&file, b"asset").unwrap();
        window.click("calculate-sha256", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_copies_sha256(window, cx, ASSET_SHA256);
        assert!(window.try_find("sha256-error").is_none());
        fs::write(&file, b"changed").unwrap();
        window.click("refresh", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_sha256_idle(window, cx);
        window.click("calculate-sha256", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| assert_copies_sha256(window, cx, CHANGED_SHA256));
}

#[gpui_kit::test]
fn properties_sha256_ignores_a_large_files_completion_after_switching(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let mut view = open_sha256_properties(cx, temp.path());
    let file = temp.path().join("demo/assets/shot-00.dat");
    fs::write(file, vec![0x5a; 1024 * 1024]).unwrap();
    view.update(|window, app| {
        window.click("calculate-sha256", app);
        // Finish the read but keep its completion off the UI thread until the selection changes.
        while cx.dispatcher.tick(true) {}
        window.click(ElementId::Path(Path::new("assets/shot-01.dat").into()), app);
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        assert_sha256_idle(window, cx);
        window.click("calculate-sha256", cx);
    });
    cx.run_until_parked();
    view.update(|window, cx| assert_copies_sha256(window, cx, ASSET_SHA256));
}

#[gpui_kit::test]
fn properties_sha256_can_cancel_and_restart_on_the_same_file(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let mut view = open_sha256_properties(cx, temp.path());
    view.update(|window, cx| window.click("calculate-sha256", cx));
    cx.run_until_parked();
    view.update(|window, app| {
        assert_copies_sha256(window, app, ASSET_SHA256);
        window.click("calculate-sha256", app);
        assert!(window.try_find("copy-sha256").is_none());
        // The cancelled recalculation has already read "asset" when its replacement starts.
        while cx.dispatcher.tick(true) {}
        window.click("cancel-sha256", app);
        assert_sha256_idle(window, app);
        fs::write(temp.path().join("demo/assets/shot-00.dat"), b"changed").unwrap();
        window.click("calculate-sha256", app);
        assert!(window.find("cancel-sha256").visible());
        assert!(window.try_find("copy-sha256").is_none());
    });
    cx.run_until_parked();
    view.update(|window, cx| assert_copies_sha256(window, cx, CHANGED_SHA256));
}

#[gpui_kit::test]
fn narrow_inspector_returns_to_the_selected_asset(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        assert!(window.find("refresh").visible());
        assert!(window.find("copy-relative").visible());
        assert!(window.try_find("properties").is_none());
    })
    .unwrap();

    let minimum_size = size(px(660.), px(440.));
    cx.simulate_window_resize(handle, minimum_size);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.viewport_size(), minimum_size);
        assert!(window.try_find("dir:assets").is_none());
        assert!(window.try_find("copy-relative").is_none());
        window.click("reveal-tree", cx);
        assert!(window.find("dir:assets").visible());
        assert!(window.try_find("refresh").is_none());
        window.click("hide-tree", cx);
        assert!(shell.read(cx).list_focus.is_focused(window));
        window.click("properties", cx);
        assert!(window.try_find("refresh").is_none());
        window.click("copy-relative", cx);
        let selected = Path::new("assets").join("shot-00.dat");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            selected.to_str()
        );

        window.click("hide-inspector", cx);
        assert!(window.find("refresh").visible());
        assert!(window.try_find("copy-relative").is_none());
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&selected));
        window.press("down", cx);
        assert_eq!(
            shell.read(cx).browser.selected.as_deref(),
            Some(Path::new("assets/shot-01.dat"))
        );
    })
    .unwrap();
}

fn open_first_asset_with_enter(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn changing_theme_updates_controls_and_preserves_the_selected_file(cx: &mut TestAppContext) {
    use crate::style::Ink;
    use gpui_kit::component::ActiveTheme;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    cx.update_window(handle, |_, window, cx| {
        window.press("down", cx);
        let selected = shell.read(cx).browser.selected.clone().unwrap();
        window.click("Settings", cx);
        window.click("Workspace", cx);
        assert_eq!(shell.read(cx).browser.selected.as_ref(), Some(&selected));
        assert!(shell.read(cx).list_focus.is_focused(window));
    })
    .unwrap();
    for (label, dark) in [("Light", false), ("Dark", true)] {
        cx.update_window(handle, |_, window, cx| window.click("Settings", cx))
            .unwrap();
        choose_dropdown(cx, handle, "theme", label);
        let ink = Ink::new(dark);
        cx.update(|cx| {
            assert_eq!(cx.theme().mode.is_dark(), dark);
            assert_eq!(cx.theme().button_primary, ink.focus);
            assert_eq!(shell.read(cx).store.preferences().unwrap().dark, dark);
        });
    }
}

#[cfg(windows)]
#[gpui_kit::test]
fn caption_controls_fit_beside_navigation_at_minimum_width(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, _) = open_assets(cx, temp.path(), 1);
    cx.simulate_window_resize(handle, size(px(660.), px(440.)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let nav = window.find("Projects").bounds();
        let drag = window.find("title-bar-drag").bounds();
        let settings = window.find("Settings").bounds();
        let close = window.find("close").bounds();
        assert!(drag.size.width >= px(32.));
        assert!(nav.right() <= drag.left());
        assert!(drag.right() <= settings.left());
        assert!(settings.right() <= close.left());
        assert!(close.right() <= window.viewport_size().width);
        assert!(close.contains(&point(close.center().x, nav.center().y)));
    })
    .unwrap();
}

#[gpui_kit::test]
fn shift_howsmyluck_opens_the_eight_ball_only_on_home(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let shifted = [
        "shift-h", "shift-o", "shift-w", "shift-s", "shift-m", "shift-y", "shift-l", "shift-u",
        "shift-c", "shift-k",
    ];
    let plain = ["h", "o", "w", "s", "m", "y", "l", "u", "c", "k"];

    // Without Shift the letters do nothing on Home.
    cx.update_window(handle, |_, window, cx| {
        for key in plain {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.read(|cx| assert!(!shell.read(cx).eight_ball_open));

    // Shift + HOWSMYLUCK opens the ball with one of the classic replies.
    cx.update_window(handle, |_, window, cx| {
        for key in shifted {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.eight_ball_open);
        assert!(shell.eight_ball_answer < crate::eight_ball::ANSWER_KEYS.len());
    });

    // Escape closes the window again.
    cx.update_window(handle, |_, window, cx| window.press("escape", cx))
        .unwrap();
    cx.read(|cx| assert!(!shell.read(cx).eight_ball_open));

    // The same word works only on Home.
    cx.update_window(handle, |_, window, cx| window.click("Settings", cx))
        .unwrap();
    cx.update_window(handle, |_, window, cx| {
        for key in shifted {
            window.press(key, cx);
        }
    })
    .unwrap();
    cx.read(|cx| assert!(!shell.read(cx).eight_ball_open));
}

fn editor_is_dirty(shell: &Entity<Shell>, cx: &App) -> bool {
    shell
        .read(cx)
        .editor
        .as_ref()
        .expect("opening the asset should create an editor")
        .read(cx)
        .is_dirty(cx)
}

fn append_in_focused_editor(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press("end", cx);
        window.input(text, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn enter_opens_focused_text_and_ctrl_s_saves_it(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("demo/assets/shot-00.dat");
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);

    cx.read(|cx| {
        assert!(shell.read(cx).show_editor);
        assert!(!editor_is_dirty(&shell, cx));
    });
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        assert!(editor_is_dirty(&shell, cx));
        assert_eq!(fs::read(&path).unwrap(), b"asset");
        window.press("ctrl-s", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"assetx");
    assert!(!cx.read(|cx| editor_is_dirty(&shell, cx)));
}

#[gpui_kit::test]
fn ctrl_s_preserves_an_external_edit_and_the_local_draft(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("demo/assets/shot-00.dat");
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        assert!(editor_is_dirty(&shell, cx));
        fs::write(&path, b"other").unwrap();
        window.press("ctrl-s", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"other");
    cx.update_window(handle, |_, window, cx| {
        assert!(editor_is_dirty(&shell, cx));
        window.press("ctrl-a", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("assetx")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn switching_games_from_home_keeps_a_dirty_document_in_its_original_project(
    cx: &mut TestAppContext,
) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let asset = temp.path().join("demo/assets/shot-00.dat");
    let original = cx.read(|cx| shell.read(cx).project.as_ref().unwrap().id);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        assert!(editor_is_dirty(&shell, cx));
        window.click("Home", cx);
        window.click("game-max-payne-3", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        let state = shell.read(cx);
        assert!(state.page == Page::Workspace && state.show_editor);
        assert_eq!(state.selected_game, Some(Game::GtaVi));
        assert_eq!(state.project.as_ref().unwrap().id, original);
        assert!(editor_is_dirty(&shell, cx));
        assert_eq!(fs::read(&asset).unwrap(), b"asset");
        window.click("editor-save", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(asset).unwrap(), b"assetx");
    assert!(!cx.read(|cx| editor_is_dirty(&shell, cx)));
}

#[gpui_kit::test]
fn dirty_document_blocks_project_switch_and_close_from_the_list(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let original = temp.path().join("demo");
    let other = Project::create_for_game(&temp.path().join("other"), Game::Generic).unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        window.click("switch-surface", cx);
        assert!(!shell.read(cx).show_editor);
        shell.update(cx, |shell, cx| {
            shell.load(other.manifest_path.clone(), None, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        assert_eq!(shell.read(cx).project.as_ref().unwrap().root, original);
        assert!(shell.read(cx).show_editor);
        assert!(editor_is_dirty(&shell, cx));

        window.click("switch-surface", cx);
        assert!(!shell.read(cx).show_editor);
        window.click("close-project", cx);
        assert_eq!(shell.read(cx).project.as_ref().unwrap().root, original);
        assert!(shell.read(cx).show_editor);
        assert!(matches!(
            shell.read(cx).feedback,
            Feedback::Status("status.save_first")
        ));
        assert!(editor_is_dirty(&shell, cx));
    })
    .unwrap();
    assert_eq!(
        fs::read(original.join("assets/shot-00.dat")).unwrap(),
        b"asset"
    );
}

#[gpui_kit::test]
fn double_clicked_document_survives_home_and_list_navigation(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    let mut view = VisualTestContext::from_window(handle, cx);
    let position = view.update(|window, cx| {
        window.render_frame(cx);
        let shell = shell.read(cx);
        let scroll = shell.list_scroll.0.borrow();
        let bounds = scroll.base_handle.bounds();
        let height =
            scroll.last_item_size.unwrap().contents.height / shell.browser.rows().len() as f32;
        let y = bounds.top() + scroll.base_handle.offset().y + height * 1.5;
        let position = point(bounds.center().x, y);
        assert!(bounds.contains(&position));
        position
    });
    view.simulate_mouse_move(position, None, Default::default());
    for click_count in 1..=2 {
        view.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count,
            first_mouse: false,
        });
        view.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count,
        });
    }
    cx.run_until_parked();
    assert!(cx.read(|cx| shell.read(cx).show_editor));
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        window.click("Home", cx);
        assert!(shell.read(cx).page == Page::Home);
        window.click("Workspace", cx);
        assert!(shell.read(cx).show_editor);
        window.click("switch-surface", cx);
        assert!(shell.read(cx).list_focus.is_focused(window));
        window.press("up", cx);
        assert_eq!(
            shell.read(cx).browser.selected.as_deref(),
            Some(Path::new("assets/shot-00.dat"))
        );
        window.click("switch-surface", cx);
        assert!(editor_is_dirty(&shell, cx));
    })
    .unwrap();
    append_in_focused_editor(cx, handle, "y");
    cx.update_window(handle, |_, window, cx| window.press("ctrl-s", cx))
        .unwrap();
    cx.run_until_parked();
    let assets = temp.path().join("demo/assets");
    assert_eq!(fs::read(assets.join("shot-01.dat")).unwrap(), b"assetxy");
    assert_eq!(fs::read(assets.join("shot-00.dat")).unwrap(), b"asset");
}

fn assert_last_tab_closed(shell: &Entity<Shell>, cx: &App) {
    let shell = shell.read(cx);
    assert!(!shell.show_editor);
    assert!(
        shell
            .editor
            .as_ref()
            .is_none_or(|editor| !editor.read(cx).has_tabs())
    );
}

#[gpui_kit::test]
fn cancelling_tab_close_keeps_the_draft_for_save_and_close(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("demo/assets/shot-00.dat");
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-w", cx);
        window.click("editor-cancel", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| editor_is_dirty(&shell, cx)));
    assert_eq!(fs::read(&path).unwrap(), b"asset");
    append_in_focused_editor(cx, handle, "y");

    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-w", cx);
        window.click("editor-save-close", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"assetxy");
    cx.read(|cx| assert_last_tab_closed(&shell, cx));
}

#[gpui_kit::test]
fn discarding_a_dirty_tab_closes_it_without_writing(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("demo/assets/shot-00.dat");
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");

    cx.update_window(handle, |_, window, cx| {
        assert!(editor_is_dirty(&shell, cx));
        window.press("ctrl-w", cx);
        window.click("editor-discard", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"asset");
    cx.read(|cx| assert_last_tab_closed(&shell, cx));
}

#[gpui_kit::test]
fn cancelling_window_close_restores_the_dirty_editor_from_home(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let path = temp.path().join("demo/assets/shot-00.dat");
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    open_first_asset_with_enter(cx, handle);
    append_in_focused_editor(cx, handle, "x");
    cx.update_window(handle, |_, window, cx| {
        window.click("Home", cx);
        assert!(shell.read(cx).page == Page::Home);
    })
    .unwrap();

    let mut window = VisualTestContext::from_window(handle, cx);
    assert!(!window.simulate_close());
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Return to Workspace");
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    cx.read(|cx| {
        assert!(shell.read(cx).page == Page::Workspace);
        assert!(shell.read(cx).show_editor);
        assert!(editor_is_dirty(&shell, cx));
    });
    assert_eq!(fs::read(&path).unwrap(), b"asset");

    append_in_focused_editor(cx, handle, "y");
    window.update(|window, cx| window.press("ctrl-s", cx));
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"assetxy");
}

#[gpui_kit::test]
fn workspace_navigation_requires_a_selected_game(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        for (label, page) in [("Projects", Page::Projects), ("Settings", Page::Settings)] {
            window.click(label, cx);
            assert!(shell.read(cx).page == page);
            let workspace = window.find("Workspace");
            assert!(workspace.visible());
            assert_eq!(workspace.disabled(), Some(true));
            window.click("Workspace", cx);
            assert!(shell.read(cx).page == page);
        }

        // Mods does not need a project; Workspace still needs a selected game.
        window.click("Mods", cx);
        assert!(shell.read(cx).page == Page::Mods);
        assert_eq!(window.find("Mods").disabled(), None);
        window.click("Home", cx);

        // Tab from Home skips Workspace until a game has been selected.
        window.focus(&shell.read(cx).focus.clone(), cx);
        window.press("tab", cx);
        assert_eq!(window.find("Home").focused(), Some(true));
        window.press("tab", cx);
        assert_eq!(window.find("Mods").focused(), Some(true));
        window.press("tab", cx);
        assert_eq!(window.find("Projects").focused(), Some(true));
        window.press("enter", cx);
        assert!(shell.read(cx).page == Page::Projects);

        window.click("Home", cx);
        window.click("game-gta-v-legacy", cx);
        assert!(shell.read(cx).project.is_none());
        window.click("Settings", cx);
        assert_eq!(window.find("Workspace").disabled(), None);
        window.focus(&shell.read(cx).focus.clone(), cx);
        window.press("tab", cx);
        window.press("tab", cx);
        assert_eq!(window.find("Workspace").focused(), Some(true));
        window.press("enter", cx);
        assert!(shell.read(cx).page == Page::Workspace);
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_switches_toggle_the_editor_preference(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        window.click("Settings", cx);
        window.render_frame(cx);
        window.click("setting-soft-wrap", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert!(cx.read(|cx| shell.read(cx).prefs.editor_soft_wrap));
}

#[gpui_kit::test]
fn ijm_starts_copies_its_config_and_stops(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.prefs.ijm_port = 0;
            shell.set_ijm_enabled(true, window, cx);
        });
    })
    .unwrap();
    cx.read(|cx| {
        let host = shell.read(cx).ijm.as_ref().expect("IJM should be running");
        assert!(host.endpoint().starts_with("http://127.0.0.1:"));
        assert_eq!(host.token().len(), 64);
    });
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.copy_ijm_config(cx));
    })
    .unwrap();
    let copied = cx
        .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .unwrap_or_default();
    assert!(copied.contains("\"mcpServers\""));
    assert!(copied.contains("\"ijm\""));

    let (endpoint, token) = cx.read(|cx| {
        let host = shell.read(cx).ijm.as_ref().unwrap();
        (host.endpoint().to_owned(), host.token().to_owned())
    });
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.copy_ijm_endpoint(cx));
    })
    .unwrap();
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(endpoint)
    );
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| shell.copy_ijm_token(cx));
    })
    .unwrap();
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(token)
    );
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.set_ijm_enabled(false, window, cx));
    })
    .unwrap();
    assert!(cx.read(|cx| shell.read(cx).ijm.is_none()));
}

#[gpui_kit::test]
fn an_enabled_battleye_warning_can_be_dismissed(cx: &mut TestAppContext) {
    use crate::battle_eye::BattlEyeState;

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVEnhanced).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, _| {
            shell.battle_eye = BattlEyeState::Enabled;
            shell.battle_eye_dismissed = false;
        });
        window.render_frame(cx);
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("battle-eye-banner").is_some());
    view.update(|window, cx| {
        window.click("battle-eye-dismiss", cx);
        window.render_frame(cx);
    });
    assert!(view.debug_bounds("battle-eye-banner").is_none());
}

#[gpui_kit::test]
fn a_cyberleek_hit_opens_the_busted_notice(cx: &mut TestAppContext) {
    use crate::dead_hand::WantedFile;

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVi).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, _| {
            shell.wanted_level = Some(WantedFile {
                suspect_last_seen_on_foot: Path::new("clip.mp4").to_owned(),
            });
            shell.busted_seconds = 10;
        });
        window.render_frame(cx);
    })
    .unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("busted").is_some());
}

#[gpui_kit::test]
fn the_leak_scan_runs_only_for_gta_vi_projects(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let other = Project::create_for_game(&temp.path().join("other"), Game::GtaVLegacy).unwrap();
    let gta_vi = Project::create_for_game(&temp.path().join("six"), Game::GtaVi).unwrap();
    let mut build = b"XEX2".to_vec();
    build.extend(
        "Grand Theft Auto VI"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    build.resize(4096, 0);
    fs::write(other.root.join("default.xex"), &build).unwrap();
    fs::write(gta_vi.root.join("default.xex"), &build).unwrap();

    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        let path = other.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.project.as_ref().map(|project| project.game),
            Some(Game::GtaVLegacy)
        );
        assert!(shell.wanted_level.is_none());
    });

    cx.update_window(handle, |_, _, cx| {
        let path = gta_vi.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(shell.read(cx).wanted_level.is_some()));
}

#[gpui_kit::test]
fn ui_debug_mode_draws_the_frame_and_label(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("ui-debug").is_none());

    view.update(|window, cx| window.press("ctrl-shift-d", cx));
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("ui-debug").is_some());
    assert!(view.debug_bounds("ui-debug-label").is_some());
    assert!(view.debug_bounds("ui-debug-hud").is_some());

    view.update(|window, cx| window.hover("Settings", cx));
    cx.read(|cx| assert!(shell.read(cx).mouse.is_some()));

    view.update(|window, cx| window.press("ctrl-shift-d", cx));
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("ui-debug").is_none());
}

#[gpui_kit::test]
fn debug_menu_previews_a_ui_surface(cx: &mut TestAppContext) {
    use crate::shell::DebugTarget;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.press("ctrl-shift-m", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.debug_menu);
        assert!(shell.ui_debug);
    });
    assert!(view.debug_bounds("debug-menu").is_some());

    let hash_index = DebugTarget::ALL
        .iter()
        .position(|target| *target == DebugTarget::HashGen)
        .expect("the hash generator row");
    view.update(|window, cx| window.click(("debug-menu-row", hash_index), cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(!shell.debug_menu);
        assert!(shell.hashgen.is_some());
    });
}

#[gpui_kit::test]
fn debug_menu_previews_error_and_notice_banners(cx: &mut TestAppContext) {
    use crate::shell::DebugTarget;

    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let mut view = VisualTestContext::from_window(handle, cx);
    let activate = |cx: &mut TestAppContext, target: DebugTarget| {
        cx.update_window(handle, |_, window, cx| {
            shell.update(cx, |shell, cx| {
                let index = DebugTarget::ALL
                    .iter()
                    .position(|candidate| *candidate == target)
                    .expect("the debug target");
                shell.activate_debug_target(index, window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
    };

    activate(cx, DebugTarget::BattlEye);
    assert!(view.debug_bounds("battle-eye-banner").is_some());

    activate(cx, DebugTarget::Recovery);
    assert!(view.debug_bounds("recovery-banner").is_some());

    activate(cx, DebugTarget::GameGuard);
    assert!(view.debug_bounds("game-block").is_some());
    view.update(|window, cx| window.click("debug-game-guard-close", cx));
    cx.read(|cx| assert!(!shell.read(cx).debug_game_block));

    activate(cx, DebugTarget::BustedNotice);
    assert!(view.debug_bounds("busted").is_some());
    view.update(|window, cx| window.click("debug-busted-close", cx));
    cx.read(|cx| assert!(!shell.read(cx).debug_busted));

    activate(cx, DebugTarget::StatusMessage);
    cx.read(|cx| {
        assert!(matches!(
            &shell.read(cx).feedback,
            Feedback::Status("debug.status_sample")
        ))
    });

    activate(cx, DebugTarget::ErrorOpenProject);
    cx.read(|cx| {
        assert!(matches!(
            &shell.read(cx).feedback,
            Feedback::Error {
                recovery: crate::shell::Recovery::OpenProject { .. },
                ..
            }
        ))
    });
}

#[gpui_kit::test]
fn the_six_star_easter_egg_renders_over_the_leak_notice(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    shell.update(cx, |shell, cx| {
        shell.debug_busted = true;
        shell.crime_reported = true;
        shell.crime_stars = 6;
        cx.notify();
    });
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("busted").is_some());
    assert!(view.debug_bounds("crime-report").is_some());
    for selector in [
        "crime-star-0",
        "crime-star-1",
        "crime-star-2",
        "crime-star-3",
        "crime-star-4",
        "crime-star-5",
    ] {
        assert!(view.debug_bounds(selector).is_some(), "{selector}");
    }
    view.update(|window, cx| window.click("debug-busted-close", cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(!shell.debug_busted);
        assert!(!shell.crime_reported);
        assert_eq!(shell.crime_stars, 0);
    });
}

#[gpui_kit::test]
fn recovered_drafts_open_as_dirty_tabs(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    recovery::save(
        &temp.path().join("settings"),
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "recovered".into(),
            active: true,
            baseline: String::new(),
        }],
        &crate::recovery::Workspace::default(),
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, window, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("recovery-banner").is_some());
    view.update(|window, cx| window.click("recovery-restore", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.recovery.is_none());
        assert!(shell.show_editor);
        let editor = shell.editor.as_ref().unwrap();
        assert_eq!(
            editor.read(cx).active_text(cx).as_deref(),
            Some("recovered")
        );
    });
    assert_eq!(fs::read(project.root.join("draft.txt")).unwrap(), b"disk");
}

#[gpui_kit::test]
fn recovered_draft_applies_to_an_already_open_clean_tab(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    recovery::save(
        &temp.path().join("settings"),
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "recovered".into(),
            active: true,
            baseline: String::new(),
        }],
        &crate::recovery::Workspace::default(),
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_text(Path::new("draft.txt").to_owned(), window, cx)
        });
    });
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("recovery-restore", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.recovery.is_none());
        let editor = shell.editor.as_ref().unwrap().read(cx);
        assert_eq!(editor.active_text(cx).as_deref(), Some("recovered"));
        assert!(!editor.drafts(cx).is_empty());
    });
    assert_eq!(fs::read(project.root.join("draft.txt")).unwrap(), b"disk");
}

#[gpui_kit::test]
fn recovered_draft_keeps_a_dirty_open_tab_and_stays_pending(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    recovery::save(
        &temp.path().join("settings"),
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "recovered".into(),
            active: true,
            baseline: String::new(),
        }],
        &crate::recovery::Workspace::default(),
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_text(Path::new("draft.txt").to_owned(), window, cx)
        });
    });
    cx.run_until_parked();
    view.update(|window, cx| {
        let editor = shell.read(cx).editor.clone().unwrap();
        editor.update(cx, |editor, cx| editor.set_active_text("mine", window, cx));
    });
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("recovery-restore", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        let editor = shell.editor.as_ref().unwrap().read(cx);
        assert_eq!(editor.active_text(cx).as_deref(), Some("mine"));
        assert!(
            shell
                .recovery
                .as_ref()
                .is_some_and(|snapshot| snapshot.drafts.len() == 1)
        );
    });
}

#[gpui_kit::test]
fn recovered_draft_is_kept_when_the_file_changed_after_the_crash(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    recovery::save(
        &temp.path().join("settings"),
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "recovered".into(),
            baseline: "disk".into(),
            active: true,
        }],
        &crate::recovery::Workspace::default(),
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    fs::write(project.root.join("draft.txt"), b"external").unwrap();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("recovery-restore", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(
            shell
                .recovery
                .as_ref()
                .is_some_and(|snapshot| snapshot.drafts.len() == 1)
        );
        if let Some(editor) = &shell.editor {
            assert_ne!(
                editor.read(cx).active_text(cx).as_deref(),
                Some("recovered")
            );
        }
    });
    assert_eq!(
        fs::read(project.root.join("draft.txt")).unwrap(),
        b"external"
    );
}

#[gpui_kit::test]
fn recovery_reopens_the_tabs_that_were_open(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft, Workspace};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("clean.txt"), b"clean").unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    recovery::save(
        &temp.path().join("settings"),
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "recovered".into(),
            active: false,
            baseline: String::new(),
        }],
        &Workspace {
            open: vec![
                Path::new("clean.txt").to_owned(),
                Path::new("draft.txt").to_owned(),
            ],
            active: Some(Path::new("clean.txt").to_owned()),
            root: None,
        },
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    view.update(|window, cx| window.click("recovery-restore", cx));
    view.update(|window, cx| window.render_frame(cx));
    cx.read(|cx| {
        let shell = shell.read(cx);
        let editor = shell.editor.as_ref().unwrap().read(cx);
        assert_eq!(
            editor.workspace().open,
            [
                Path::new("draft.txt").to_owned(),
                Path::new("clean.txt").to_owned()
            ]
        );
        assert_eq!(
            editor.workspace().active.as_deref(),
            Some(Path::new("clean.txt"))
        );
        assert_eq!(editor.active_text(cx).as_deref(), Some("clean"));
        assert!(editor.is_dirty(cx));
    });
}

#[gpui_kit::test]
fn leaving_a_clean_project_removes_its_recovery_checkpoint(cx: &mut TestAppContext) {
    use crate::recovery::{self, Draft};

    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaVLegacy).unwrap();
    fs::write(project.root.join("draft.txt"), b"disk").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        let path = project.manifest_path.clone();
        shell.update(cx, |shell, cx| shell.load(path, None, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let settings = temp.path().join("settings");
    let checkpoint = settings
        .join("recovery")
        .join(format!("{}.json", project.id));
    recovery::save(
        &settings,
        project.id,
        &[Draft {
            relative: Path::new("draft.txt").to_owned(),
            text: "saved already".into(),
            active: true,
            baseline: String::new(),
        }],
        &crate::recovery::Workspace::default(),
    )
    .unwrap();
    assert!(checkpoint.is_file());
    shell.update(cx, |shell, cx| shell.close(cx));
    assert!(!checkpoint.exists());
}

#[gpui_kit::test]
fn shift_and_ctrl_clicks_build_and_trim_the_asset_selection(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 4);
    let row = |index: usize| {
        ElementId::Path(
            Path::new(&format!("assets/shot-{index:02}.dat"))
                .to_owned()
                .into(),
        )
    };
    let shift = ClickOptions::new().with_modifiers(Modifiers {
        shift: true,
        ..Default::default()
    });
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(row(0), cx);
        window.click_with_options(row(2), shift, cx);
    })
    .unwrap();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.browser.selected_count()),
        3
    );
    cx.update_window(handle, |_, window, cx| {
        window.click_with_options(row(1), control, cx);
    })
    .unwrap();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.browser.selected_count()),
        2
    );
    cx.update_window(handle, |_, window, cx| window.press("ctrl-a", cx))
        .unwrap();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.browser.selected_count()),
        4
    );
    cx.update_window(handle, |_, window, cx| window.press("ctrl-c", cx))
        .unwrap();
    let copied = cx
        .read(|cx| cx.read_from_clipboard().unwrap().text())
        .unwrap();
    assert_eq!(
        copied.replace('\\', "/"),
        "assets/shot-00.dat\nassets/shot-01.dat\nassets/shot-02.dat\nassets/shot-03.dat"
    );
}

#[gpui_kit::test]
fn exporting_selected_assets_writes_them_under_the_chosen_folder(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 2);
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
        window.click_with_options(
            ElementId::Path(Path::new("assets/shot-01.dat").into()),
            control,
            cx,
        );
    })
    .unwrap();
    let destination = temp.path().join("exported");
    shell.update(cx, |shell, cx| shell.export_selected(cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![destination.clone()]));
    cx.run_until_parked();
    assert_eq!(
        fs::read(destination.join("assets/shot-00.dat")).unwrap(),
        b"asset"
    );
    assert_eq!(
        fs::read(destination.join("assets/shot-01.dat")).unwrap(),
        b"asset"
    );
}

#[gpui_kit::test]
fn f2_renames_the_selected_asset_and_enter_commits(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
        window.press("f2", cx);
        window.render_frame(cx);
        window.input("renamed.dat", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(temp.path().join("demo/assets/renamed.dat").is_file());
    assert!(!temp.path().join("demo/assets/shot-00.dat").exists());
    assert!(cx.read(|cx| shell.read(cx).file_prompt.is_none()));
}

#[gpui_kit::test]
fn new_folder_creates_a_folder_in_the_current_directory(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("new-folder", cx);
        window.render_frame(cx);
        window.input("textures", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(temp.path().join("demo/assets/textures").is_dir());
    assert!(cx.read(|cx| shell.read(cx).file_prompt.is_none()));
}

#[gpui_kit::test]
fn delete_moves_the_selected_asset_to_the_recycle_bin(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 1);
    let file = temp.path().join("demo/assets/shot-00.dat");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
        window.press("delete", cx);
    })
    .unwrap();
    assert!(cx.read(|cx| shell.read(cx).delete_prompt.is_some()));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("delete-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!file.exists());
    assert!(cx.read(|cx| shell.read(cx).delete_prompt.is_none()));
}

#[gpui_kit::test]
fn checksum_selected_hashes_only_the_selected_files(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_assets(cx, temp.path(), 3);
    let control = ClickOptions::new().with_modifiers(Modifiers {
        control: true,
        ..Default::default()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Path(Path::new("assets/shot-00.dat").into()), cx);
        window.click_with_options(
            ElementId::Path(Path::new("assets/shot-02.dat").into()),
            control,
            cx,
        );
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.report_selected(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let report = shell.read(cx).report.as_ref().expect("the report");
        assert_eq!(report.done, 2);
        assert_eq!(report.rows.len(), 2);
        assert_eq!(report.rows[0].path, Path::new("assets/shot-00.dat"));
        assert_eq!(report.rows[1].path, Path::new("assets/shot-02.dat"));
        assert!(report.rows.iter().all(|row| row.digest.is_some()));
    });
}

fn write_oiv(dir: &Path, name: &str, files: &[(&str, &[u8])], ops: &str) -> std::path::PathBuf {
    use std::io::{Cursor, Write as _};
    let path = dir.join(name);
    let assembly = format!(
        r#"<package version="4.0" target="GTAIV">
  <metadata><name>Harbor Mod</name><version>1.2</version><author>Tester</author><description>Demo package</description></metadata>
  <content>{ops}</content>
</package>"#
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (entry, bytes) in files {
        writer.start_file(*entry, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.start_file("assembly.xml", options).unwrap();
    writer.write_all(assembly.as_bytes()).unwrap();
    fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
    path
}

#[gpui_kit::test]
fn mods_tab_installs_reviews_and_removes_an_oiv_package(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    fs::create_dir_all(project.root.join("common")).unwrap();
    fs::write(project.root.join("common/replaced.bin"), b"old").unwrap();
    fs::write(project.root.join("common/old.bin"), b"remove").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).page == Page::Mods));

    let package = write_oiv(
        temp.path(),
        "mod.oiv",
        &[
            ("content/new.dat", b"new file"),
            ("content/replaced.bin", b"replacement"),
        ],
        r#"<add source="content/new.dat" destination="common/new.dat"/>
           <replace source="content/replaced.bin" destination="common/replaced.bin"/>
           <delete destination="common/old.bin"/>"#,
    );
    cx.update(|cx| {
        shell.update(cx, |shell, cx| shell.queue_mod_packages(vec![package], cx));
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| shell.read(cx).mod_review.is_some()));
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("mod-review").is_some());
    assert!(view.update(|window, _| window.find("mod-review-install").visible()));

    view.update(|window, cx| window.click("mod-review-install", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(project.root.join("common/new.dat")).unwrap(),
        b"new file"
    );
    assert_eq!(
        fs::read(project.root.join("common/replaced.bin")).unwrap(),
        b"replacement"
    );
    assert!(!project.root.join("common/old.bin").exists());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.mods.len(), 1);
        assert!(shell.mod_review.is_none());
        assert_eq!(shell.mods[0].name, "Harbor Mod");
        assert!(shell.mod_selected.is_some());
    });
    assert!(
        project
            .entries(Path::new(""))
            .unwrap()
            .iter()
            .all(|entry| entry.relative != Path::new(".vice"))
    );

    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("mod-row-0").is_some());
    view.update(|window, cx| window.click("mods-remove", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(project.root.join("common/replaced.bin")).unwrap(),
        b"old"
    );
    assert_eq!(
        fs::read(project.root.join("common/old.bin")).unwrap(),
        b"remove"
    );
    assert!(!project.root.join("common/new.dat").exists());
    cx.read(|cx| assert!(shell.read(cx).mods.is_empty()));
}

#[gpui_kit::test]
fn mods_review_refuses_to_install_while_edit_mode_is_locked(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    fs::create_dir_all(project.root.join("common")).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let package = write_oiv(
        temp.path(),
        "mod.oiv",
        &[("s", b"data")],
        r#"<add source="s" destination="common/new.dat"/>"#,
    );
    cx.update_window(handle, |_, _window, cx| {
        shell.update(cx, |shell, cx| {
            shell.prefs.edit_locked = true;
            shell.queue_mod_packages(vec![package], cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| shell.read(cx).mod_review.is_some()));
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("mod-review").is_some());
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.start_mod_install(window, cx));
    })
    .unwrap();
    assert!(cx.read(|cx| shell.read(cx).mod_review.is_some()));
    assert!(!project.root.join("common/new.dat").exists());

    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.prefs.edit_locked = false;
            shell.start_mod_install(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        fs::read(project.root.join("common/new.dat")).unwrap(),
        b"data"
    );
}

#[gpui_kit::test]
fn mods_page_accepts_dropped_oiv_files(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent as _};
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    fs::create_dir_all(project.root.join("common")).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    let package = write_oiv(
        temp.path(),
        "drop.oiv",
        &[("s", b"data")],
        r#"<add source="s" destination="common/drop.dat"/>"#,
    );
    let position = point(px(300.), px(300.));
    view.update(|window, cx| {
        window.dispatch_event(
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths([package].into_iter().collect()),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| shell.read(cx).mod_review.is_some()));
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.cancel_mod_review(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    view.update(|window, cx| window.render_frame(cx));

    let invalid = temp.path().join("not-a-package.txt");
    fs::write(&invalid, b"text").unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.dispatch_event(
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths([invalid].into_iter().collect()),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| matches!(shell.read(cx).feedback, Feedback::Error { .. })));
}

#[gpui_kit::test]
fn mods_tab_installs_into_a_chosen_folder_without_a_project(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let target = temp.path().join("game");
    fs::create_dir_all(target.join("common")).unwrap();
    fs::write(target.join("common/replaced.bin"), b"old").unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).page == Page::Mods));
    assert!(view.debug_bounds("mods-page").is_some());
    assert!(view.update(|window, _| window.find("mods-choose-folder").visible()));

    let package = write_oiv(
        temp.path(),
        "folder.oiv",
        &[("content/replaced.bin", b"replacement")],
        r#"<replace source="content/replaced.bin" destination="common/replaced.bin"/>"#,
    );
    cx.update(|cx| {
        shell.update(cx, |shell, cx| shell.queue_mod_packages(vec![package], cx));
    });
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![target.clone()]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.prefs.mods_directory.as_deref(),
            Some(target.as_path())
        );
        assert!(shell.mod_review.is_some());
    });
    assert_eq!(
        SettingsStore(temp.path().join("settings"))
            .preferences()
            .unwrap()
            .mods_directory
            .as_deref(),
        Some(target.as_path())
    );

    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("mod-review").is_some());
    view.update(|window, cx| window.click("mod-review-install", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(target.join("common/replaced.bin")).unwrap(),
        b"replacement"
    );
    assert!(target.join(".vice/mods/state.json").is_file());
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.mods.len(), 1);
        assert!(shell.mod_review.is_none());
    });

    view.update(|window, cx| window.render_frame(cx));
    assert!(view.debug_bounds("mod-row-0").is_some());
    view.update(|window, cx| window.click("mods-remove", cx));
    cx.run_until_parked();
    assert_eq!(
        fs::read(target.join("common/replaced.bin")).unwrap(),
        b"old"
    );
    cx.read(|cx| assert!(shell.read(cx).mods.is_empty()));
}

#[gpui_kit::test]
fn command_palette_opens_mods_without_a_project(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("command-palette-open", cx);
        window.render_frame(cx);
    });
    assert!(cx.read(|cx| shell.read(cx).command_palette.is_some()));
    view.update(|window, cx| {
        window.input("mod", cx);
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.page == Page::Mods);
        assert!(shell.command_palette.is_none());
    });
}

#[gpui_kit::test]
fn dropping_an_oiv_without_a_project_prompts_for_a_folder(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent as _};
    let temp = tempdir().unwrap();
    let target = temp.path().join("game");
    fs::create_dir_all(target.join("common")).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    let package = write_oiv(
        temp.path(),
        "drop.oiv",
        &[("s", b"data")],
        r#"<add source="s" destination="common/drop.dat"/>"#,
    );
    let position = point(px(300.), px(300.));
    view.update(|window, cx| {
        window.dispatch_event(
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths([package].into_iter().collect()),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![target.clone()]));
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert!(shell.mod_review.is_some());
        assert_eq!(
            shell.prefs.mods_directory.as_deref(),
            Some(target.as_path())
        );
    });
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.cancel_mod_review(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!target.join("common/drop.dat").exists());
}

#[gpui_kit::test]
fn reload_mods_is_ignored_while_a_mod_job_is_running(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    fs::create_dir_all(project.root.join("common")).unwrap();
    fs::write(project.root.join("common/replaced.bin"), b"old").unwrap();
    let package = write_oiv(
        temp.path(),
        "mod.oiv",
        &[("s", b"new")],
        r#"<replace source="s" destination="common/replaced.bin"/>"#,
    );
    let parsed = crate::oiv::read_package(&package).unwrap();
    let mut progress = |_done: usize, _total: usize| {};
    crate::mods::install(
        &project,
        &parsed,
        &crate::scheduler::CancelToken::default(),
        &mut progress,
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    assert_eq!(cx.read(|cx| shell.read(cx).mods.len()), 1);
    cx.update(|cx| {
        shell.update(cx, |shell, _| {
            shell.mods_busy = Some(crate::shell::ModsBusy {
                action: crate::shell::ModsBusyKind::Reading,
                name: "in flight".into(),
            });
        });
    });
    fs::remove_file(project.root.join(".vice/mods/state.json")).unwrap();
    cx.update(|cx| shell.update(cx, |shell, cx| shell.reload_mods(cx)));
    assert_eq!(cx.read(|cx| shell.read(cx).mods.len()), 1);
    cx.update(|cx| {
        shell.update(cx, |shell, cx| {
            shell.mods_busy = None;
            shell.reload_mods(cx);
        });
    });
    assert!(cx.read(|cx| shell.read(cx).mods.is_empty()));
}

#[gpui_kit::test]
fn closing_a_project_returns_to_the_persisted_mod_folder(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let target = temp.path().join("game");
    fs::create_dir_all(target.join("common")).unwrap();
    fs::write(target.join("common/replaced.bin"), b"old").unwrap();
    let package = write_oiv(
        temp.path(),
        "mod.oiv",
        &[("s", b"new")],
        r#"<replace source="s" destination="common/replaced.bin"/>"#,
    );
    let folder = crate::mods::ModFolder::new(target.clone()).unwrap();
    let parsed = crate::oiv::read_package(&package).unwrap();
    let mut progress = |_done: usize, _total: usize| {};
    crate::mods::install(
        &folder,
        &parsed,
        &crate::scheduler::CancelToken::default(),
        &mut progress,
    )
    .unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update(|cx| {
        shell.update(cx, |shell, _| {
            shell.prefs.mods_directory = Some(target.clone());
        });
    });
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    assert_eq!(cx.read(|cx| shell.read(cx).mods.len()), 1);

    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.mods_target_root(), Some(project.root.clone()));
        assert!(shell.mods.is_empty());
    });
    cx.update(|cx| shell.update(cx, |shell, cx| shell.close(cx)));
    cx.read(|cx| {
        let shell = shell.read(cx);
        assert_eq!(
            shell.mods_target_root(),
            Some(std::path::absolute(&target).unwrap())
        );
        assert_eq!(shell.mods.len(), 1);
    });
}

#[gpui_kit::test]
fn mods_review_escape_cancels_and_opens_the_next_package(cx: &mut TestAppContext) {
    let temp = tempdir().unwrap();
    let project = Project::create_for_game(&temp.path().join("demo"), Game::GtaIv).unwrap();
    fs::create_dir_all(project.root.join("common")).unwrap();
    let (handle, shell) = open_shell(cx, temp.path());
    cx.update_window(handle, |_, _, cx| {
        shell.update(cx, |shell, cx| {
            shell.load(project.manifest_path.clone(), None, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(handle, cx);
    view.update(|window, cx| {
        window.render_frame(cx);
        window.click("Mods", cx);
        window.render_frame(cx);
    });
    let first = write_oiv(
        temp.path(),
        "first.oiv",
        &[("a", b"one")],
        r#"<add source="a" destination="common/a.dat"/>"#,
    );
    let second = write_oiv(
        temp.path(),
        "second.oiv",
        &[("b", b"two")],
        r#"<add source="b" destination="common/b.dat"/>"#,
    );
    cx.update(|cx| {
        shell.update(cx, |shell, cx| {
            shell.queue_mod_packages(vec![first, second], cx)
        });
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let review = shell.read(cx).mod_review.as_ref().expect("first review");
        assert_eq!(review.preview.operations[0].path, "common/a.dat");
    });
    view.update(|window, cx| {
        window.render_frame(cx);
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let review = shell.read(cx).mod_review.as_ref().expect("second review");
        assert_eq!(review.preview.operations[0].path, "common/b.dat");
    });
    view.update(|window, cx| {
        window.click("mod-review-cancel", cx);
    });
    cx.run_until_parked();
    cx.read(|cx| assert!(shell.read(cx).mod_review.is_none()));
    assert!(!project.root.join("common/a.dat").exists());
    assert!(!project.root.join("common/b.dat").exists());
}
