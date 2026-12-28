//! Synchronous test windows mounting the same Base Root wrapper as
//! `gpui_kit::open_window`, whose production entry point is now asynchronous.

use gpui_kit::{
    AnyWindowHandle, App, Entity, Render, TestAppContext, Window, WindowBounds, WindowOptions,
    base::Root,
};

pub(crate) fn open_test_window<V: Render>(
    cx: &mut TestAppContext,
    options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (AnyWindowHandle, Entity<V>) {
    let mut content = None;
    let build_root = |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
        let view = build(window, cx);
        content = Some(view.clone());
        Root::new(view, window, cx)
    };
    let handle = match options.window_bounds {
        Some(WindowBounds::Windowed(bounds)) => cx.open_window(bounds.size, build_root),
        _ => cx.add_window(build_root),
    };
    (
        handle.into(),
        content.expect("the test window ran its builder"),
    )
}
