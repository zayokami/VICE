use crate::shell::Shell;
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, Entity, MouseButton, Point, TestAppContext, WindowBounds,
    WindowOptions, point, px, size,
    test::{TestEventExt, TestWindowExt},
};
use std::{fs, path::Path};
use tempfile::tempdir;
use vice_core::{MANIFEST, Project, SettingsStore};

fn open_assets(
    cx: &mut TestAppContext,
    directory: &Path,
    count: usize,
) -> (AnyWindowHandle, Entity<Shell>) {
    let project = Project::create(&directory.join("demo")).unwrap();
    let assets = project.root.join("assets");
    fs::create_dir(&assets).unwrap();
    for i in 0..count {
        fs::write(assets.join(format!("shot-{i:02}.dat")), b"asset").unwrap();
    }

    cx.update(gpui_kit::init);
    let (handle, shell) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Point::default(),
                size(px(1100.), px(480.)),
            ))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let shell = Shell::new(SettingsStore(directory.join("settings")), cx);
                window.focus(&shell.focus, cx);
                shell
            })
        })
        .unwrap()
    });
    cx.update_window(handle, |_, window, cx| window.click("open", cx))
        .unwrap();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![project.root.join(MANIFEST)]));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.click("dir:assets", cx))
        .unwrap();
    cx.run_until_parked();
    (handle, shell)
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
