#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod battle_eye;
mod browser;
mod checksum;
mod conflicts;
mod crash;
mod dead_hand;
mod editor;
mod eight_ball;
mod game_keys;
mod game_watch;
mod hashgen;
mod heat;
mod hex;
mod i18n;
mod ijm;
mod model_view;
mod mods;
mod motion;
mod new_project;
mod oiv;
mod rdr;
mod recovery;
mod report;
mod rpf;
mod scheduler;
mod search;
mod shell;
mod sponsor;
mod style;
#[cfg(test)]
mod test_window;
mod texture;
mod views;
mod wdr;
mod worker_pool;
mod workspace;
#[cfg(test)]
mod workspace_test;
mod wtd;
mod ytd;

use gpui_kit::{component::TitleBar, *};
use shell::Shell;
use std::cell::Cell;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use vice_core::SettingsStore;

gpui_kit::actions!(
    vice,
    [
        NewProject,
        OpenProject,
        FilterAssets,
        SearchProject,
        HashGenerator,
        CommandPalette,
        ToggleUiDebug,
        ToggleDebugMenu
    ]
);

fn bind_project_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-n", NewProject, Some("Vice")),
        KeyBinding::new("ctrl-o", OpenProject, Some("Vice")),
        KeyBinding::new("ctrl-f", FilterAssets, Some("AssetBrowser")),
        KeyBinding::new("ctrl-shift-f", SearchProject, Some("Vice")),
        KeyBinding::new("ctrl-shift-h", HashGenerator, Some("Vice")),
        KeyBinding::new("ctrl-shift-p", CommandPalette, Some("Vice")),
        KeyBinding::new("ctrl-shift-d", ToggleUiDebug, Some("Vice")),
        KeyBinding::new("ctrl-shift-m", ToggleDebugMenu, Some("Vice")),
    ]);
}

fn startup_error(message: &str) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "{message}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        // SAFETY: Both strings are null-terminated and live until the dialog closes.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("VICE startup error"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    ExitCode::FAILURE
}

/// Keeps one VICE window open per desktop session. A second launch brings the
/// running window forward and exits; the mutex lives for the whole process.
#[cfg(windows)]
fn single_instance() -> Option<ExitCode> {
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow},
    };

    let name: Vec<u16> = "Local\\VICE.VI Command and Edit\u{0}"
        .encode_utf16()
        .collect();
    // SAFETY: the name is a null-terminated UTF-16 buffer that outlives the call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: reading the calling thread's last error right after the call.
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        // The handle is intentionally never closed; the OS releases the mutex
        // when the process exits.
        return None;
    }
    let title: Vec<u16> = "VICE — VI Command and Edit\u{0}".encode_utf16().collect();
    // SAFETY: the title is a null-terminated UTF-16 buffer; a null class matches any.
    let window = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if !window.is_null() {
        // SAFETY: the handle belongs to another window of this desktop; both calls
        // only request activation and restoration.
        unsafe {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
    }
    Some(ExitCode::SUCCESS)
}

#[cfg(not(windows))]
fn single_instance() -> Option<ExitCode> {
    None
}

fn main() -> ExitCode {
    if let Some(exit) = single_instance() {
        return exit;
    }
    // A game that is already running is reported by the in-app notice, so VICE
    // opens first and tells the user there instead of failing before the window.
    game_watch::spawn_watcher();
    let Some(data) = std::env::var_os("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
    else {
        return startup_error(
            "VICE could not find your local app data folder. Check that LOCALAPPDATA is set, then reopen VICE.",
        );
    };
    let startup_failure = Rc::new(Cell::new(None));
    let ui_debug = std::env::args().any(|argument| argument == "--ui-debug");
    crash::install(data.join("VICE"));
    let window_failure = Rc::clone(&startup_failure);
    application().with_assets(assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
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
        let opening = gpui_kit::open_window(options, cx, move |window, cx| {
            let shell = cx.new(|cx| {
                let mut shell = Shell::new(SettingsStore(data.join("VICE")), cx);
                shell.ui_debug = ui_debug;
                let owner = cx.weak_entity();
                window.on_window_should_close(cx, move |window, cx| {
                    owner
                        .update(cx, |shell, cx| shell.confirm_window_close(window, cx))
                        .unwrap_or(true)
                });
                style::apply_theme(shell.prefs.dark, window, cx);
                window.focus(&shell.focus, cx);
                shell
            });
            // Game guard: the watcher runs on its own thread; this task turns a
            // sighting into the closing notice on the UI thread.
            let owner = shell.downgrade();
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    if let Some(exe) = game_watch::take_detected() {
                        let _ = owner.update(cx, |shell, cx| shell.block_for_game(exe, cx));
                        break;
                    }
                }
            })
            .detach();
            shell
        });
        cx.spawn(async move |cx| match opening.await {
            Ok(_) => {
                cx.update(|cx| cx.activate(true));
            }
            Err(error) => {
                window_failure.set(Some(format!(
                    "VICE could not open its main window.\n\n{error:#}"
                )));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    match startup_failure.take() {
        Some(message) => startup_error(&message),
        None => ExitCode::SUCCESS,
    }
}
