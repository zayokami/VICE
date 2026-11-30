//! One project per editor. Pass documents obtained from that project's
//! `open_text`. It accepts ordinary UTF-8 files up to 1 MiB, with an optional
//! BOM and consistent LF or CRLF endings. The caller presents open errors
//! alongside the selected asset. All writes go back through the same project.

mod completion;
mod menu;

use gpui_kit::{
    component::{
        ActiveTheme, Sizable,
        button::{Button, ButtonVariants},
        input::{EditorState, InputEditsEvent, Rope},
        tab::{Tab, TabBar},
    },
    prelude::FluentBuilder as _,
    *,
};
use std::{
    cell::OnceCell,
    collections::HashMap,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use vice_core::{Project, TextDocument};

gpui_kit::actions!(
    vice_editor,
    [SaveDocument, CloseTab, CancelClose, PreviousTab, NextTab]
);

/// Register once after `gpui_kit::init` in the application's startup callback.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveDocument, Some("ViceEditor")),
        KeyBinding::new("ctrl-w", CloseTab, Some("ViceEditor")),
        KeyBinding::new("ctrl-pageup", PreviousTab, Some("ViceEditor")),
        KeyBinding::new("ctrl-pagedown", NextTab, Some("ViceEditor")),
        KeyBinding::new("escape", CancelClose, Some("ViceEditorConfirm")),
    ]);
}

/// The project-relative path, emitted once after a successful `Project::save_text`.
pub struct DocumentSaved(pub PathBuf);

fn save_error_message(path: &Path, error: &io::Error) -> String {
    const IN_USE: &str = "The file is in use. Close it in the other program, then save again.";
    let detail = match error.kind() {
        ErrorKind::NotFound => {
            "The file was moved or deleted. Restore the original file at this path, then save again."
        }
        // Win32 ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
        #[cfg(windows)]
        _ if matches!(error.raw_os_error(), Some(32 | 33)) => IN_USE,
        ErrorKind::WouldBlock | ErrorKind::ResourceBusy => IN_USE,
        ErrorKind::PermissionDenied => {
            "Write access was denied. Check the read-only setting and your write permissions, then save again."
        }
        ErrorKind::ReadOnlyFilesystem => {
            "The drive is read-only. Enable writing on the drive, then save again."
        }
        ErrorKind::StorageFull => "The drive is full. Free up space, then save again.",
        // Core supplies English explanations for content, path and baseline checks.
        _ if error.get_ref().is_some() => &error.to_string(),
        _ => {
            "A disk error interrupted the save. Copy your edits somewhere safe and check the file on disk before trying again."
        }
    };
    format!(
        "Save failed for “{}”. {detail} Your draft is still in this tab.",
        path.display()
    )
}

fn document_language(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default();
    ["json", "toml", "lua"]
        .into_iter()
        .find(|language| extension.eq_ignore_ascii_case(language))
        .unwrap_or("text")
}

struct DocumentTab {
    document: TextDocument,
    buffer: Entity<EditorState>,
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
    tab_titles: OnceCell<Vec<String>>,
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
            tab_titles: OnceCell::new(),
            active: 0,
            tab_scroll: ScrollHandle::new(),
            confirming: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    fn tab_titles(&self) -> &[String] {
        self.tab_titles.get_or_init(|| {
            let mut counts = HashMap::new();
            for tab in &self.tabs {
                for suffix in path_suffixes(&tab.document.relative) {
                    *counts.entry(suffix).or_insert(0usize) += 1;
                }
            }
            self.tabs
                .iter()
                .map(|tab| {
                    let path = tab.document.relative.as_path();
                    let filename = path.file_name().unwrap();
                    if counts[Path::new(filename)] == 1 {
                        return filename.to_string_lossy().into_owned();
                    }
                    let suffix = path_suffixes(path)
                        .take_while(|suffix| counts[suffix] == 1)
                        .last()
                        .unwrap_or(path);
                    let parent = suffix.parent().unwrap();
                    let folder = if parent.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        parent
                    };
                    format!("{} · {}", filename.to_string_lossy(), folder.display())
                })
                .collect()
        })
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
        let language = document_language(&document.relative);
        let buffer = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .default_value(document.text.clone());
            completion::configure(&mut state, language);
            state
        });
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
        self.tab_titles.take();
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count < 2 || self.confirming.is_some() || self.tabs[self.active].composing(window, cx) {
            return;
        }
        let index = if forward {
            (self.active + 1) % count
        } else if self.active == 0 {
            count - 1
        } else {
            self.active - 1
        };
        self.activate(index, window, cx);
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
            tab.error = Some(format!(
                "Save failed for “{}”. Finish or cancel text composition, then save again.",
                tab.document.relative.display()
            ));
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
                tab.error = Some(save_error_message(&tab.document.relative, &error));
                cx.notify();
                false
            }
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close_at(self.active, window, cx);
    }

    fn request_close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.confirming.is_some() {
            self.focus_active(window, cx);
            return;
        }
        if tab.composing(window, cx) {
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
        } else if tab.dirty(cx) {
            self.confirming = Some(tab.buffer.entity_id());
            self.active = index;
            self.tab_scroll.scroll_to_item(index);
            self.focus_active(window, cx);
            cx.notify();
        } else {
            self.close_at(index, window, cx);
        }
    }

    fn close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(index);
        self.tab_titles.take();
        self.confirming = None;
        if self.has_tabs() {
            if index < self.active {
                self.active -= 1;
            }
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
                            this.close_at(this.active, window, cx);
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
                            this.close_at(this.active, window, cx);
                        }
                    })),
            )
    }
}

// Longest to shortest, ending with the filename itself.
fn path_suffixes(path: &Path) -> impl Iterator<Item = &Path> {
    let mut parts = path.components();
    std::iter::from_fn(move || {
        let suffix = parts.as_path();
        parts.next()?;
        Some(suffix)
    })
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .key_context("ViceEditor")
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.cycle_tab(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(true, window, cx)),
            )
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
            .children(self.tabs.iter().zip(self.tab_titles()).map(|(tab, title)| {
                let relative = tab.document.relative.clone();
                let path = relative.display().to_string();
                let (label, accessible) = if tab.committed_dirty {
                    (format!("● {title}"), format!("{path}, unsaved"))
                } else {
                    (title.clone(), path)
                };
                Tab::new()
                    .label(label)
                    .aria_label(accessible)
                    .child(menu::tab_menu(
                        tab,
                        self.confirming.is_none() && !composing,
                        cx,
                    ))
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
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_2()
                    .child(self.text_area(active, &path)),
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
                                .test_support()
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
        AnyWindowHandle, AppContext, Entity, EntityInputHandler, TestAppContext, WindowOptions,
        test::TestWindowExt,
    };
    use std::{cell::RefCell, fs, path::Path, rc::Rc};
    use vice_core::Project;

    fn open_editor(
        cx: &mut TestAppContext,
        project: &Project,
        relative: &Path,
    ) -> (AnyWindowHandle, Entity<Editor>) {
        cx.update(|cx| {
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
        })
    }

    #[test]
    fn supported_extensions_produce_colored_tokens_in_both_themes() {
        use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
        use gpui_kit::component::input::Rope;

        for (filename, source, token) in [
            ("config.JSON", r#"{"distance": 42}"#, "42"),
            ("assets.toml", "atlas = \"harbor\"", "harbor"),
            ("spawn.Lua", "local model = 7", "local"),
        ] {
            let mut parser = SyntaxHighlighter::new(super::document_language(Path::new(filename)));
            assert!(parser.update(None, &Rope::from(source), None));
            let start = source.find(token).unwrap();
            for theme in [
                HighlightTheme::default_dark(),
                HighlightTheme::default_light(),
            ] {
                assert!(
                    parser
                        .styles(&(0..source.len()), &*theme)
                        .iter()
                        .any(|(range, style)| { range.contains(&start) && style.color.is_some() }),
                    "missing color for {token} in {filename}"
                );
            }
        }
        assert_eq!(super::document_language(Path::new("notes.txt")), "text");
    }

    #[gpui_kit::test]
    fn tab_accepts_a_local_suggestion_and_otherwise_indents(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("enabled.JSON");
        let file = project.root.join(relative);
        fs::write(&file, "").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                editor.read(cx).tabs[0]
                    .buffer
                    .read(cx)
                    .language_name()
                    .as_ref(),
                "json"
            );
            window.press("tab", cx);
            window.input("tru", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.press("tab", cx);
            assert_eq!(editor.read(cx).tabs[0].buffer.read(cx).text(), "  true");
            window.press("ctrl-s", cx);
        })
        .unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), "  true");
    }

    #[gpui_kit::test]
    fn cycling_same_named_tabs_keeps_drafts_and_folder_context(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let paths = [
            Path::new("day/maps/scene.ini"),
            Path::new("night/maps/scene.ini"),
            Path::new("scene.ini"),
        ];
        for path in paths {
            let file = project.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "original").unwrap();
        }
        let (handle, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let editor = cx.new(|cx| Editor::new(project.clone(), cx));
                editor.update(cx, |editor, cx| {
                    editor.open(project.open_text(paths[0]).unwrap(), window, cx);
                    assert_eq!(editor.tab_titles(), ["scene.ini"]);
                    for path in &paths[1..] {
                        editor.open(project.open_text(path).unwrap(), window, cx);
                    }
                });
                editor
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                editor.read(cx).tab_titles(),
                [
                    format!("scene.ini · {}", paths[0].parent().unwrap().display()),
                    format!("scene.ini · {}", paths[1].parent().unwrap().display()),
                    "scene.ini · .".to_owned(),
                ]
            );
            window.press("ctrl-pagedown", cx);
            assert_eq!(editor.read(cx).active, 0);
            window.press("end", cx);
            window.input(" draft", cx);
            window.press("ctrl-w", cx);
            window.press("ctrl-pagedown", cx);
            assert_eq!(editor.read(cx).active, 0);
            assert!(editor.read(cx).confirming.is_some());
            window.press("escape", cx);
            window.press("ctrl-pageup", cx);
            assert_eq!(editor.read(cx).active, 2);
            window.press("ctrl-w", cx);
            assert_eq!(editor.read(cx).active, 1);
            window.press("ctrl-w", cx);
            assert_eq!(editor.read(cx).tab_titles(), ["scene.ini"]);
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text(),
                "original draft"
            );
            window.press("ctrl-s", cx);
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(project.root.join(paths[0])).unwrap(),
            "original draft"
        );
        assert_eq!(
            fs::read_to_string(project.root.join(paths[1])).unwrap(),
            "original"
        );
    }

    #[gpui_kit::test]
    fn save_after_file_disappears_keeps_the_draft_for_retry(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("maps").join("café.txt");
        let path = project.root.join(&relative);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, "original").unwrap();
        let (handle, editor) = open_editor(cx, &project, &relative);
        let saved = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let saved = saved.clone();
            cx.subscribe(&editor, move |_, event: &DocumentSaved, _| {
                saved.borrow_mut().push(event.0.clone());
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("end", cx);
            window.input(" draft", cx);
            fs::remove_file(&path).unwrap();
            window.click("editor-save", cx);
            assert!(window.find("editor-error").visible());
            let tab = &editor.read(cx).tabs[0];
            assert_eq!(tab.buffer.read(cx).text(), "original draft");
            assert!(tab.dirty(cx));
            let error = tab.error.as_deref().unwrap();
            assert!(error.contains(relative.to_str().unwrap()));
            assert!(error.contains("moved or deleted"));
            assert!(error.contains("Restore the original file at this path"));
            assert!(!path.try_exists().unwrap());
        })
        .unwrap();
        cx.run_until_parked();
        assert!(saved.borrow().is_empty());

        fs::write(&path, "original").unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.click("editor-save", cx);
            assert!(window.try_find("editor-error").is_none());
            assert!(!editor.read(cx).is_dirty(cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(path).unwrap(), "original draft");
        assert_eq!(saved.borrow().as_slice(), &[relative]);
    }

    #[test]
    fn read_only_and_locked_files_offer_distinct_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("config.ini");
        let path = project.root.join(relative);
        fs::write(&path, "original").unwrap();
        let mut document = project.open_text(relative).unwrap();

        let permissions = fs::metadata(&path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        let denied = project.save_text(&mut document, "draft").unwrap_err();
        fs::set_permissions(&path, permissions).unwrap();
        let message = super::save_error_message(relative, &denied);
        assert!(message.contains("Write access was denied"));
        assert!(message.contains("Check the read-only setting and your write permissions"));

        let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        #[cfg(unix)]
        writer.try_lock().unwrap();
        let locked = project.save_text(&mut document, "draft").unwrap_err();
        let message = super::save_error_message(relative, &locked);
        assert!(message.contains("in use"));
        assert!(message.contains("Close it in the other program"));
        drop(writer);
        assert_eq!(fs::read_to_string(path).unwrap(), "original");
    }

    #[gpui_kit::test]
    fn composition_and_failed_save_keep_the_tab_and_emit_only_on_success(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("résumé.txt");
        let path = project.root.join(relative);
        fs::write(&path, "a\nb").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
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
            let error = editor.read(cx).tabs[0].error.as_deref().unwrap();
            assert!(error.contains("Save failed for “résumé.txt”"));
            assert!(error.contains("changed on disk"));
            assert!(error.contains("Copy your edits somewhere safe before closing"));
            assert!(error.contains("reopen the file and merge your changes"));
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
