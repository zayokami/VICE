#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod browser;
mod editor;
mod shell;
mod style;
mod views;
mod workspace;
#[cfg(test)]
mod workspace_test;

use gpui_kit::{component::TitleBar, *};
use shell::Shell;
use std::path::PathBuf;
use vice_core::SettingsStore;

gpui_kit::actions!(vice, [NewProject, OpenProject, FilterAssets]);

fn bind_project_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-n", NewProject, Some("Vice")),
        KeyBinding::new("ctrl-o", OpenProject, Some("Vice")),
        KeyBinding::new("ctrl-f", FilterAssets, Some("AssetBrowser")),
    ]);
}

fn main() {
    let data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .expect("VICE requires a Windows user profile with LOCALAPPDATA");
    application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::component::set_locale("en");
        editor::init(cx);
        bind_project_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("VICE — VI Command and Edit".into()),
                ..TitleBar::title_bar_options()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1050.), px(680.)),
                cx,
            ))),
            window_min_size: Some(size(px(660.), px(440.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let shell = Shell::new(SettingsStore(data.join("VICE")), cx);
                let owner = cx.weak_entity();
                window.on_window_should_close(cx, move |window, cx| {
                    owner
                        .update(cx, |shell, cx| shell.confirm_window_close(window, cx))
                        .unwrap_or(true)
                });
                style::apply_theme(shell.prefs.dark, window, cx);
                window.focus(&shell.focus, cx);
                shell
            })
        })
        .expect("Could not open the VICE desktop window");
        cx.activate(true);
    });
}
