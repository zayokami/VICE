//! One project per editor. Pass documents obtained from that project's
//! `open_text`. It accepts ordinary UTF-8 files up to 1 MiB, with an optional
//! BOM and consistent LF or CRLF endings. The caller presents open errors
//! alongside the selected asset. All writes go back through the same project.

use gpui_kit::{
    component::{
        ActiveTheme, Sizable,
        button::{Button, ButtonVariants},
        input::{InputEditsEvent, Rope, Textarea, TextareaState},
        tab::{Tab, TabBar},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::path::{Path, PathBuf};
use vice_core::{Project, TextDocument};

gpui_kit::actions!(vice_editor, [SaveDocument, CloseTab, CancelClose]);

/// Register once after `gpui_kit::init` in the application's startup callback.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveDocument, Some("ViceEditor")),
        KeyBinding::new("ctrl-w", CloseTab, Some("ViceEditor")),
        KeyBinding::new("escape", CancelClose, Some("ViceEditorConfirm")),
    ]);
}

/// The project-relative path, emitted once after a successful `Project::save_text`.
pub struct DocumentSaved(pub PathBuf);

struct DocumentTab {
    document: TextDocument,
    buffer: Entity<TextareaState>,
    saved: Rope,
    committed_dirty: bool,
    error: Option<String>,
    _edits: Subscription,
}

impl DocumentTab {
    fn dirty(&self, cx: &App) -> bool {
        self.committed_dirty || self.buffer.read(cx).text() != &self.saved
    }

    fn composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.buffer.update(cx, |state, cx| {
            state.marked_text_range(window, cx).is_some()
        })
    }
}

pub struct Editor {
    project: Project,
    tabs: Vec<DocumentTab>,
    active: usize,
    tab_scroll: ScrollHandle,
    confirming: Option<EntityId>,
    cancel_focus: FocusHandle,
}

impl EventEmitter<DocumentSaved> for Editor {}

impl Editor {
    pub fn new(project: Project, cx: &mut Context<Self>) -> Self {
        Self {
            project,
            tabs: Vec::new(),
            active: 0,
            tab_scroll: ScrollHandle::new(),
            confirming: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.dirty(cx))
    }

    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if self.confirming.is_some() {
            window.focus(&self.cancel_focus, cx);
        } else if let Some(tab) = self.tabs.get(self.active) {
            window.focus(&tab.buffer.focus_handle(cx), cx);
        }
    }

    pub fn activate_existing(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.document.relative == path)
        else {
            return false;
        };
        self.activate(index, window, cx);
        true
    }

    pub fn open(&mut self, document: TextDocument, window: &mut Window, cx: &mut Context<Self>) {
        if self.activate_existing(&document.relative, window, cx) {
            return;
        }
        let buffer =
            cx.new(|cx| TextareaState::new(window, cx).default_value(document.text.clone()));
        let edits = cx.subscribe(&buffer, |this, buffer, event: &InputEditsEvent, cx| {
            if let Some((_, text)) = event.edits().last()
                && let Some(tab) = this.tabs.iter_mut().find(|tab| tab.buffer == buffer)
            {
                let dirty = text != &tab.saved;
                if dirty != tab.committed_dirty {
                    tab.committed_dirty = dirty;
                    cx.notify();
                }
            }
        });
        self.tabs.push(DocumentTab {
            document,
            saved: buffer.read(cx).text().clone(),
            buffer,
            committed_dirty: false,
            error: None,
            _edits: edits,
        });
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.confirming = None;
        self.tab_scroll.scroll_to_item(index);
        self.focus_active(window, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.composing(window, cx) {
            tab.error =
                Some("Not saved. Finish or cancel text composition, then save again.".into());
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
            return false;
        }
        let text = tab.buffer.read(cx).text().clone();
        match self.project.save_text(&mut tab.document, &text.to_string()) {
            Ok(()) => {
                tab.saved = text;
                tab.committed_dirty = false;
                tab.error = None;
                cx.emit(DocumentSaved(tab.document.relative.clone()));
                cx.notify();
                true
            }
            Err(error) => {
                tab.error = Some(format!("Save failed: {error}"));
                cx.notify();
                false
            }
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.composing(window, cx) {
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
        } else if tab.dirty(cx) {
            self.confirming = Some(tab.buffer.entity_id());
            self.focus_active(window, cx);
            cx.notify();
        } else {
            self.close_active(window, cx);
        }
    }

    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(self.active);
        self.confirming = None;
        if self.has_tabs() {
            self.activate(self.active.min(self.tabs.len() - 1), window, cx);
        } else {
            self.active = 0;
            cx.notify();
        }
    }

    fn cancel_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn close_prompt(&self, id: EntityId, cx: &Context<Self>) -> Div {
        div()
            .key_context("ViceEditorConfirm")
            .on_action(
                cx.listener(|this, _: &CancelClose, window, cx| this.cancel_close(window, cx)),
            )
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child("Save changes before closing?")
            .child(
                Button::new("editor-cancel")
                    .compact()
                    .label("Cancel")
                    .track_focus(&self.cancel_focus)
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_close(window, cx))),
            )
            .child(
                Button::new("editor-discard")
                    .compact()
                    .label("Discard")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.confirming == Some(id) {
                            this.close_active(window, cx);
                        }
                    })),
            )
            .child(
                Button::new("editor-save-close")
                    .compact()
                    .primary()
                    .label("Save and Close")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.confirming == Some(id) && this.save(window, cx) {
                            this.close_active(window, cx);
                        }
                    })),
            )
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .key_context("ViceEditor")
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| {
                if this.save(window, cx) && this.confirming.is_some() {
                    this.cancel_close(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.request_close(window, cx)))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground);
        let Some(active) = self.tabs.get(self.active) else {
            return root.child(
                div()
                    .p_3()
                    .child("Choose Open as Text in Assets to edit a regular UTF-8 project file up to 1 MiB. A BOM is optional. Use consistent LF or CRLF line endings."),
            );
        };
        let path = active.document.relative.display().to_string();
        let composing = active.composing(window, cx);
        let status = if composing {
            "Finish or cancel text composition before saving or closing."
        } else if active.dirty(cx) {
            "Unsaved"
        } else {
            "Saved"
        };
        let tabs = TabBar::new("editor-tabs")
            .flex_none()
            .min_w_0()
            .small()
            .menu(true)
            .max_width(px(220.))
            .track_scroll(&self.tab_scroll)
            .selected_index(self.active)
            .children(self.tabs.iter().map(|tab| {
                let relative = tab.document.relative.clone();
                let path = relative.display().to_string();
                let (label, accessible) = if tab.committed_dirty {
                    (format!("● {path}"), format!("{path}, unsaved"))
                } else {
                    (path.clone(), path)
                };
                Tab::new()
                    .label(label)
                    .aria_label(accessible)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_existing(&relative, window, cx);
                    }))
            }));
        let controls = if let Some(id) = self.confirming {
            self.close_prompt(id, cx)
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("editor-save")
                        .compact()
                        .label("Save")
                        .tooltip("Save (Ctrl+S)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save(window, cx);
                        })),
                )
                .child(
                    Button::new("editor-close")
                        .compact()
                        .label("Close Tab")
                        .tooltip("Close Tab (Ctrl+W)")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.request_close(window, cx)),
                        ),
                )
        };
        root.child(tabs)
            .child(
                div().flex_1().min_h_0().min_w_0().p_2().child(
                    Textarea::new(&active.buffer)
                        .h(relative(1.))
                        .w_full()
                        .aria_label(format!("Edit {path}"))
                        .readonly(self.confirming.is_some()),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_sm()
                    .child(
                        div()
                            .id("editor-status")
                            .role(Role::Status)
                            .child(format!("{path}  ·  UTF-8  ·  {status}")),
                    )
                    .when_some(active.error.as_ref(), |bar, error| {
                        bar.child(
                            div()
                                .id("editor-error")
                                .role(Role::Alert)
                                .text_color(cx.theme().danger)
                                .child(error.clone()),
                        )
                    })
                    .child(controls),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{DocumentSaved, Editor};
    use gpui_kit::{
        AppContext, EntityInputHandler, TestAppContext, WindowOptions, test::TestWindowExt,
    };
    use std::{cell::RefCell, fs, path::Path, rc::Rc};
    use vice_core::Project;

    #[gpui_kit::test]
    fn composition_and_failed_save_keep_the_tab_and_emit_only_on_success(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("résumé.txt");
        let path = project.root.join(relative);
        fs::write(&path, "a\nb").unwrap();
        let (handle, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let view = cx.new(|cx| Editor::new(project.clone(), cx));
                view.update(cx, |editor, cx| {
                    editor.open(project.open_text(relative).unwrap(), window, cx);
                });
                view
            })
            .unwrap()
        });
        let saved = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let saved = saved.clone();
            cx.subscribe(&editor, move |_, event: &DocumentSaved, _| {
                saved.borrow_mut().push(event.0.clone());
            })
        });
        let buffer = cx.read(|cx| editor.read(cx).tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            buffer.update(cx, |state, cx| {
                state.replace_text_in_range(Some(0..1), "café", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            buffer.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(Some(0..4), "a", None, window, cx);
            });
            assert!(editor.read(cx).is_dirty(cx));
            buffer.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "resume", None, window, cx);
            });
            window.click("editor-save", cx);
            assert!(
                editor.read(cx).tabs[0]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("text composition")
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb");
            buffer.update(cx, |state, cx| {
                state.replace_text_in_range(None, "résumé", window, cx)
            });
            editor.update(cx, |editor, cx| {
                editor.open(project.open_text(relative).unwrap(), window, cx);
                assert_eq!(editor.tabs.len(), 1);
                assert_eq!(editor.tabs[0].buffer, buffer);
            });
            window.press("ctrl-w", cx);
            window.click("editor-cancel", cx);
            assert!(editor.read(cx).is_dirty(cx));
            fs::write(&path, "external edit").unwrap();
            window.press("ctrl-w", cx);
            window.click("editor-save-close", cx);
            assert_eq!(buffer.read(cx).text(), "résumé\nb");
            assert!(editor.read(cx).confirming.is_some());
            assert!(
                editor.read(cx).tabs[0]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("Save failed")
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "external edit");
        })
        .unwrap();
        cx.run_until_parked();
        assert!(saved.borrow().is_empty());
        fs::write(&path, "a\nb").unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.click("editor-save-close", cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(path).unwrap(), "résumé\nb");
        assert_eq!(saved.borrow().as_slice(), &[relative.to_owned()]);
        assert!(!cx.read(|cx| editor.read(cx).has_tabs()));
    }
}
