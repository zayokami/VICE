use super::{
    AddCursorAbove, AddCursorBelow, DeleteLine, DocumentTab, DuplicateLine, Editor,
    ExpandSelection, FindNext, FindPrevious, FoldAll, GoToEnclosingBracket, GoToLine,
    GoToMatchingBracket, JoinLines, MoveLineDown, MoveLineUp, SaveAllDocuments, SelectLine,
    SelectNextOccurrence, ShowCompletions, ShrinkSelection, ToggleComment, ToggleFold,
    ToggleLineEndings, ToggleSoftWrap, ToggleWhitespace, UnfoldAll, lines,
};
use crate::i18n::{t, tf};
use gpui_kit::{
    component::{
        input::{Copy, Cut, Editor as CodeEditor, Paste, Redo, SelectAll, Undo},
        menu::{ContextMenuExt, PopupMenuItem},
    },
    *,
};

impl Editor {
    pub(super) fn text_area(
        &self,
        tab: &DocumentTab,
        path: &str,
        _cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let buffer = tab.buffer.clone();
        let commentable = lines::comment_style(&tab.document.relative).is_some();
        let options = self.options;
        let read_only = self.read_only;
        div()
            .id(("editor-surface", buffer.entity_id()))
            .size_full()
            .child(
                CodeEditor::new(&buffer)
                    .h(relative(1.))
                    .w_full()
                    .aria_label(tf("editor.edit_label", &[("path", path)]))
                    .readonly(self.read_only || self.confirming.is_some())
                    // Keep Kit's right-click caret placement. The surrounding
                    // themed popup supplies the commands in place of its native menu.
                    .context_menu(|menu, _, _| menu),
            )
            .context_menu(move |menu, window, cx| {
                let capabilities = buffer.read(cx).context_menu_capabilities();
                let copyable = capabilities.is_copyable();
                let editable = !read_only
                    && capabilities.is_editable()
                    && buffer.update(cx, |state, cx| {
                        state.marked_text_range(window, cx).is_none()
                    });
                let has_text = buffer.read(cx).text().len() > 0;
                let can_paste = editable
                    && cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .is_some_and(|text| !text.is_empty());
                menu.action_context(buffer.focus_handle(cx))
                    .menu_with_enable(t("editor.undo"), Box::new(Undo), editable)
                    .menu_with_enable(t("editor.redo"), Box::new(Redo), editable)
                    .separator()
                    .menu_with_enable(t("editor.cut"), Box::new(Cut), editable && copyable)
                    .menu_with_enable(t("editor.copy"), Box::new(Copy), copyable)
                    .menu_with_enable(t("editor.paste"), Box::new(Paste), can_paste)
                    .menu_with_enable(t("editor.save_all"), Box::new(SaveAllDocuments), editable)
                    .separator()
                    .menu_with_enable(t("editor.select_all"), Box::new(SelectAll), has_text)
                    .menu_with_enable(
                        t("editor.select_next_occurrence"),
                        Box::new(SelectNextOccurrence),
                        has_text,
                    )
                    .menu_with_enable(
                        t("editor.add_cursor_above"),
                        Box::new(AddCursorAbove),
                        editable && has_text,
                    )
                    .menu_with_enable(
                        t("editor.add_cursor_below"),
                        Box::new(AddCursorBelow),
                        editable && has_text,
                    )
                    .menu_with_enable(
                        t("editor.show_completions"),
                        Box::new(ShowCompletions),
                        editable,
                    )
                    .menu_with_enable(t("editor.select_line"), Box::new(SelectLine), has_text)
                    .menu_with_enable(
                        t("editor.matching_bracket"),
                        Box::new(GoToMatchingBracket),
                        has_text,
                    )
                    .menu_with_enable(
                        t("editor.enclosing_bracket"),
                        Box::new(GoToEnclosingBracket),
                        has_text,
                    )
                    .menu_with_enable(t("editor.join_lines"), Box::new(JoinLines), editable)
                    .menu_with_enable(
                        t("editor.expand_selection"),
                        Box::new(ExpandSelection),
                        has_text,
                    )
                    .menu_with_enable(
                        t("editor.shrink_selection"),
                        Box::new(ShrinkSelection),
                        has_text,
                    )
                    .menu_with_enable(t("editor.find_next"), Box::new(FindNext), has_text)
                    .menu_with_enable(t("editor.find_prev"), Box::new(FindPrevious), has_text)
                    .separator()
                    .menu_with_enable(t("editor.go_to_line"), Box::new(GoToLine), has_text)
                    .menu_with_enable(
                        t("editor.toggle_line_endings"),
                        Box::new(ToggleLineEndings),
                        editable,
                    )
                    .menu_with_enable(
                        t("editor.toggle_comment"),
                        Box::new(ToggleComment),
                        editable && commentable,
                    )
                    .menu_with_enable(t("editor.move_up"), Box::new(MoveLineUp), editable)
                    .menu_with_enable(t("editor.move_down"), Box::new(MoveLineDown), editable)
                    .menu_with_enable(t("editor.duplicate"), Box::new(DuplicateLine), editable)
                    .menu_with_enable(t("editor.delete_line"), Box::new(DeleteLine), editable)
                    .separator()
                    .menu_with_check(
                        t("editor.soft_wrap"),
                        options.soft_wrap,
                        Box::new(ToggleSoftWrap),
                    )
                    .menu_with_check(
                        t("editor.whitespace"),
                        options.whitespace,
                        Box::new(ToggleWhitespace),
                    )
                    .separator()
                    .menu_with_enable(t("editor.fold_all"), Box::new(FoldAll), has_text)
                    .menu_with_enable(t("editor.unfold_all"), Box::new(UnfoldAll), has_text)
                    .menu_with_enable(t("editor.toggle_fold"), Box::new(ToggleFold), has_text)
            })
    }
}

pub(super) fn tab_menu(
    tab: &DocumentTab,
    can_close: bool,
    cx: &Context<Editor>,
) -> impl IntoElement + use<> {
    let id = tab.buffer.entity_id();
    let path = tab.document.relative.display().to_string();
    let owner = cx.weak_entity();
    div()
        .id(("tab-options", id))
        .absolute()
        .inset_0()
        .context_menu(move |menu, _, _| {
            let path = path.clone();
            let owner = owner.clone();
            menu.item(
                PopupMenuItem::new(t("assets.copy_path")).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(t("editor.close_tab"))
                    .disabled(!can_close)
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |editor, cx| {
                            if let Some(index) = editor
                                .tabs
                                .iter()
                                .position(|tab| tab.buffer.entity_id() == id)
                            {
                                editor.request_close_at(index, window, cx);
                            }
                        });
                    }),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::Editor;
    use gpui_kit::{
        AnyWindowHandle, AppContext, ElementId, Entity, MouseButton, TestAppContext, WindowOptions,
        point, px,
        test::{ClickOptions, TestWindowExt},
    };
    use std::{fs, path::Path};
    use vice_core::Project;

    fn open_files(
        cx: &mut TestAppContext,
        names: &[&str],
    ) -> (AnyWindowHandle, Entity<Editor>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let project = Project::create(&dir.path().join("mod")).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::editor::init(cx);
        });
        let (handle, editor) =
            crate::test_window::open_test_window(cx, WindowOptions::default(), |window, cx| {
                let view = cx.new(|cx| Editor::new(project.clone(), Default::default(), cx));
                view.update(cx, |editor, cx| {
                    for name in names {
                        fs::write(project.root.join(name), "draft").unwrap();
                        editor.open(project.open_text(Path::new(name)).unwrap(), window, cx);
                    }
                });
                view
            });
        (handle, editor, dir)
    }

    fn choose(cx: &mut TestAppContext, handle: AnyWindowHandle, trigger: ElementId, label: &str) {
        cx.update_window(handle, |_, window, cx| {
            // Inside the first line, so a right-click on selected text keeps the selection.
            let click = ClickOptions::new()
                .with_button(MouseButton::Right)
                .with_offset(point(px(50.), px(12.)));
            window.click_with_options(trigger, click, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let mut menu = window.within("popup-menu");
            let item = menu.find_by_label(label);
            assert_ne!(item.disabled(), Some(true), "{label}");
            menu.click(item.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn text_menu_edits_selection_with_clipboard_and_history(cx: &mut TestAppContext) {
        let (handle, editor, _dir) = open_files(cx, &["config.txt"]);
        let buffer = editor.read_with(cx, |editor, _| editor.tabs[0].buffer.clone());
        let input: ElementId = ("input", buffer.entity_id()).into();
        choose(cx, handle, input.clone(), "Select All");
        choose(cx, handle, input.clone(), "Copy");
        assert_eq!(
            cx.read(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some("draft")
        );
        for (label, expected) in [
            ("Cut", ""),
            ("Undo", "draft"),
            ("Redo", ""),
            ("Paste", "draft"),
        ] {
            choose(cx, handle, input.clone(), label);
            buffer.read_with(cx, |state, _| assert_eq!(state.text(), expected, "{label}"));
        }
        cx.update_window(handle, |_, window, cx| {
            window.right_click(input, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            for name in ["Cut", "Copy"] {
                let mut menu = window.within("popup-menu");
                let item = menu.find_by_label(name);
                menu.click(item.path().last().unwrap().clone(), cx);
                assert!(window.find("popup-menu").visible());
            }
            assert_eq!(buffer.read(cx).text(), "draft");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn tab_menu_targets_background_file_and_prompts_for_its_draft(cx: &mut TestAppContext) {
        let (handle, editor, dir) = open_files(cx, &["clean.lua", "draft.lua", "active.lua"]);
        let tabs = editor.read_with(cx, |editor, _| {
            editor
                .tabs
                .iter()
                .map(|tab| tab.buffer.entity_id())
                .collect::<Vec<_>>()
        });
        cx.update_window(handle, |_, window, cx| {
            window.press("ctrl-pageup", cx);
            window.press("end", cx);
            window.input("!", cx);
            window.press("ctrl-pagedown", cx);
        })
        .unwrap();
        choose(cx, handle, 0usize.into(), "Close Tab");
        editor.read_with(cx, |editor, _| {
            assert_eq!(editor.tabs.len(), 2);
            assert_eq!(editor.tabs[editor.active].buffer.entity_id(), tabs[2]);
        });
        choose(cx, handle, 0usize.into(), "Copy Relative Path");
        assert_eq!(
            cx.read(|cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some("draft.lua")
        );
        choose(cx, handle, 0usize.into(), "Close Tab");
        editor.read_with(cx, |editor, _| assert_eq!(editor.confirming, Some(tabs[1])));
        cx.update_window(handle, |_, window, cx| {
            window.click("editor-save-close", cx)
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("mod/draft.lua")).unwrap(),
            "draft!"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("mod/active.lua")).unwrap(),
            "draft"
        );
    }
}
