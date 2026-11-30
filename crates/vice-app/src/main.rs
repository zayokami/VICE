mod browser;
mod shell;
mod views;
mod workspace;
#[cfg(test)]
mod workspace_test;

use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use shell::Shell;
use std::path::PathBuf;
use vice_core::SettingsStore;

gpui_kit::actions!(vice, [NewProject, OpenProject]);

fn main() {
    let data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .expect("VICE requires a Windows user profile with LOCALAPPDATA");
    application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-n", NewProject, Some("Vice")),
            KeyBinding::new("ctrl-o", OpenProject, Some("Vice")),
        ]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("VICE — VI Command and Edit".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1050.), px(680.)),
                cx,
            ))),
            window_min_size: Some(size(px(660.), px(440.))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let shell = Shell::new(SettingsStore(data.join("VICE")), cx);
                let mode = if shell.prefs.dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                };
                Theme::change(mode, Some(window), cx);
                window.focus(&shell.focus, cx);
                shell
            })
        })
        .expect("Could not open the VICE desktop window");
        cx.activate(true);
    });
}
