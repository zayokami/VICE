mod feedback;
use crate::browser::{Browser, Checksum, Directory};
use crate::editor::Editor;
pub(crate) use feedback::{Feedback, Recovery};
use feedback::{read_reason, storage_write_error};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vice_core::{Game, Preferences, Project, Recent, SettingsStore};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Home,
    Workspace,
    Projects,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompactPane {
    Content,
    Tree,
    Inspector,
}

pub struct AssetFilterInput {
    pub input: Entity<InputState>,
    _events: Subscription,
}

pub struct Shell {
    pub page: Page,
    pub focus: FocusHandle,
    pub selected_game: Option<Game>,
    pub project: Option<Project>,
    pub browser: Browser,
    pub asset_filter: Option<AssetFilterInput>,
    pub editor: Option<Entity<Editor>>,
    pub show_editor: bool,
    close_prompt_pending: bool,
    text_request: u64,
    pub list_focus: FocusHandle,
    pub inspector_focus: FocusHandle,
    pub list_scroll: UniformListScrollHandle,
    pub compact_pane: CompactPane,
    pub hide_inspector: bool,
    pub hide_tree: bool,
    pub prefs: Preferences,
    pub history: Vec<Recent>,
    pub feedback: Feedback,
    pub store: SettingsStore,
    pub prefs_writable: bool,
    history_writable: bool,
    generation: u64,
    open_request: u64,
    pub navigation_epoch: u64,
}

impl Shell {
    pub fn forget(&mut self, index: usize, cx: &mut Context<Self>) {
        self.history.remove(index);
        self.feedback = self.persist_history(Feedback::Status("Removed from recent projects"));
        cx.notify();
    }

    fn persist_history(&self, success: Feedback) -> Feedback {
        if !self.history_writable {
            return Feedback::error(format!(
                "Project history applies to this session only. Check {} and restart VICE.",
                self.store.0.join("history.json").display()
            ));
        }
        match self.store.save_history(&self.history) {
            Ok(()) => success,
            Err(err) => storage_write_error(&self.store.0.join("history.json"), &err),
        }
    }

    pub fn new(store: SettingsStore, cx: &mut Context<Self>) -> Self {
        let prefs = store.preferences();
        let history = store.history();
        let errors = [
            ("settings.json", prefs.as_ref().err()),
            ("history.json", history.as_ref().err()),
        ]
        .into_iter()
        .filter_map(|(file, error)| {
            error.map(|err| {
                format!("Could not load {}. {} Check the file and restart VICE. Changes to it apply to this session only.", store.0.join(file).display(), read_reason(err))
            })
        })
        .collect::<Vec<_>>();
        Self {
            page: Page::Home,
            focus: cx.focus_handle(),
            selected_game: None,
            project: None,
            browser: Browser::default(),
            asset_filter: None,
            editor: None,
            show_editor: false,
            close_prompt_pending: false,
            text_request: 0,
            list_focus: cx.focus_handle().tab_stop(true),
            inspector_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            compact_pane: CompactPane::Content,
            hide_inspector: false,
            hide_tree: false,
            prefs_writable: prefs.is_ok(),
            history_writable: history.is_ok(),
            prefs: prefs.unwrap_or_default(),
            history: history.unwrap_or_default(),
            store,
            feedback: if errors.is_empty() {
                Feedback::Idle
            } else {
                Feedback::error(errors.join("\n"))
            },
            generation: 0,
            open_request: 0,
            navigation_epoch: 0,
        }
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        self.feedback = if self.prefs_writable {
            match self.store.save_preferences(&self.prefs) {
                Ok(()) => Feedback::Status("Preferences saved"),
                Err(err) => storage_write_error(&self.store.0.join("settings.json"), &err),
            }
        } else {
            Feedback::error(format!(
                "Preferences apply to this session only. Check {} and restart VICE.",
                self.store.0.join("settings.json").display()
            ))
        };
        cx.notify();
    }

    pub fn select_game(&mut self, game: Game, cx: &mut Context<Self>) {
        if self.selected_game != Some(game) {
            if self.keep_unsaved_project(cx) {
                return;
            }
            self.reset_browser();
            self.project = None;
            self.selected_game = Some(game);
        }
        self.open_request += 1;
        self.navigation_epoch += 1;
        self.page = Page::Workspace;
        self.feedback = Feedback::Idle;
        cx.notify();
    }

    pub fn pick(&mut self, create: bool, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        if create {
            let Some(game) = self.selected_game else {
                self.page = Page::Home;
                self.navigation_epoch += 1;
                self.feedback = Feedback::Status("Select a game to start a new project.");
                cx.notify();
                return;
            };
            self.open_request += 1;
            let request = self.open_request;
            let parent = self
                .prefs
                .default_directory
                .clone()
                .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                .unwrap_or_default();
            let dialog = cx.prompt_for_new_path(&parent, Some("Untitled"));
            cx.spawn(async move |this, cx| {
                let result = dialog.await;
                let _ = this.update(cx, |this, cx| {
                    if this.open_request != request {
                        return;
                    }
                    match result {
                        Ok(Ok(Some(path))) => this.load(path, Some(game), cx),
                        Ok(Ok(None)) => (),
                        Ok(Err(err)) => {
                            this.feedback = Feedback::error(format!(
                                "Could not select a project location. {err}"
                            ));
                            cx.notify();
                        }
                        Err(_) => {
                            this.feedback = Feedback::error(
                                "The location picker closed unexpectedly. Try New Project again."
                                    .into(),
                            );
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            self.pick_existing(false, cx);
        }
    }

    pub fn pick_existing(&mut self, directory: bool, cx: &mut Context<Self>) {
        if !directory {
            self.open_request += 1;
        }
        let request = self.open_request;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(
                if directory {
                    "Choose default project folder"
                } else {
                    "Open a .VICEPF project"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |this, cx| match result {
                _ if !directory && request != this.open_request => (),
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        if directory {
                            this.prefs.default_directory = Some(path);
                            this.save_prefs(cx);
                        } else {
                            this.load(path, None, cx);
                        }
                    }
                }
                Ok(Ok(None)) => (),
                Ok(Err(err)) => {
                    this.feedback =
                        Feedback::error(format!("Could not open the file picker. {err}"));
                    cx.notify();
                }
                Err(_) => {
                    this.feedback = Feedback::error(
                        "The file picker closed unexpectedly. Open it again to choose a location."
                            .into(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load(&mut self, path: PathBuf, new_game: Option<Game>, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        self.open_request += 1;
        let request = self.open_request;
        let navigation_epoch = self.navigation_epoch;
        let task = cx.background_executor().spawn(async move {
            let result = match new_game {
                Some(game) => Project::create_for_game(&path, game),
                None => Project::open(&path),
            };
            result.map_err(|err| Feedback::project(&path, new_game.is_some(), &err))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.open_request != request {
                    return;
                }
                match result {
                    Ok(project) => {
                        if this.keep_unsaved_project(cx) {
                            return;
                        }
                        Recent::record(&mut this.history, &project, new_game.is_some());
                        this.feedback = this.persist_history(Feedback::Idle);
                        this.selected_game = Some(project.game);
                        this.project = Some(project);
                        this.reset_browser();
                        this.browser.set_expanded(Path::new(""), true);
                        if this.navigation_epoch == navigation_epoch {
                            this.page = Page::Workspace;
                        }
                        this.expand(PathBuf::new(), cx);
                    }
                    Err(problem) => this.feedback = problem,
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn expand(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        if self.browser.folders.contains_key(&path) {
            return;
        }
        self.browser.set_directory(path.clone(), Directory::Loading);
        cx.notify();
        let generation = self.generation;
        let folder = path.clone();
        let task = cx.background_executor().spawn(async move {
            project.entries(&folder).map_err(|err| {
                format!(
                    "Could not read {}. {}",
                    project.root.join(&folder).display(),
                    read_reason(&err)
                )
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let listing = match result {
                    Ok(entries) => Directory::Ready(entries),
                    Err(message) => Directory::Failed(message),
                };
                if let Some(index) = this.browser.set_directory(path, listing) {
                    this.list_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.clear_asset_error();
        self.generation += 1;
        self.browser.clear_directories();
        let mut paths = self.browser.expanded.clone();
        paths.insert(self.browser.current.clone());
        for path in paths {
            self.expand(path, cx);
        }
        cx.notify();
    }

    pub fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_asset_error();
        self.show_editor = false;
        self.text_request += 1;
        if self.browser.current != path {
            self.asset_filter = None;
        }
        let selected_index = self.browser.navigate(path.clone());
        self.list_scroll = UniformListScrollHandle::new();
        self.expand(path, cx);
        if let Some(index) = selected_index {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.compact_pane = CompactPane::Content;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn reset_browser(&mut self) {
        self.text_request += 1;
        self.editor = None;
        self.show_editor = false;
        self.generation += 1;
        self.browser = Browser::default();
        self.asset_filter = None;
        self.list_scroll = UniformListScrollHandle::new();
        self.compact_pane = CompactPane::Content;
    }

    pub fn focus_asset_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_pane = CompactPane::Content;
        let filter = self.asset_filter.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by filename…"));
            let events =
                cx.subscribe_in(
                    &input,
                    window,
                    |shell, input, event, window, cx| match event {
                        InputEvent::Change => shell.apply_asset_filter(&input.read(cx).value(), cx),
                        InputEvent::PressEnter { .. } => window.focus(&shell.list_focus, cx),
                        _ => {}
                    },
                );
            AssetFilterInput {
                input,
                _events: events,
            }
        });
        window.focus(&filter.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn apply_asset_filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let selected = self.browser.set_filter(query);
        if self.browser.visible_len() > 0 {
            self.list_scroll
                .scroll_to_item(selected.unwrap_or(0), ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    pub fn close_asset_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asset_filter = None;
        self.apply_asset_filter("", cx);
        window.focus(&self.list_focus, cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.keep_unsaved_project(cx) {
            return;
        }
        self.open_request += 1;
        self.reset_browser();
        self.project = None;
        self.feedback = Feedback::Idle;
        cx.notify();
    }

    fn has_unsaved(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).is_dirty(cx))
    }

    fn keep_unsaved_project(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.has_unsaved(cx) {
            return false;
        }
        self.page = Page::Workspace;
        self.show_editor = true;
        self.compact_pane = CompactPane::Content;
        self.feedback =
            Feedback::Status("Save or discard your changes before closing or switching projects.");
        cx.notify();
        true
    }

    pub fn confirm_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.has_unsaved(cx) {
            return true;
        }
        if self.close_prompt_pending {
            return false;
        }
        self.close_prompt_pending = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard unsaved changes and quit?",
            Some("Return to the workspace to save your changes."),
            &[
                PromptButton::cancel("Return to Workspace"),
                PromptButton::new("Discard and Quit"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |owner, cx| {
            let discard = matches!(answer.await, Ok(1));
            let _ = owner.update_in(cx, |shell, window, cx| {
                shell.close_prompt_pending = false;
                if discard {
                    window.remove_window();
                } else {
                    shell.page = Page::Workspace;
                    shell.show_editor = true;
                    shell.compact_pane = CompactPane::Content;
                    if let Some(editor) = &shell.editor {
                        editor.update(cx, |editor, cx| editor.focus_active(window, cx));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        false
    }

    pub fn open_selected_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.browser.selection() else {
            return;
        };
        if entry.kind == vice_core::EntryKind::File {
            self.open_text(entry.relative.clone(), window, cx);
        }
    }

    pub fn calculate_sha256(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self
            .browser
            .selection()
            .filter(|e| e.kind == vice_core::EntryKind::File)
        else {
            return;
        };
        let path = entry.relative.clone();
        let project = self.project.as_ref().unwrap().clone();
        let request = Arc::new(());
        // The selected file owns the only strong reference for the lifetime of this read.
        let ticket = Arc::downgrade(&request);
        self.browser.checksum = Checksum::Calculating(request);
        cx.notify();
        let worker_ticket = ticket.clone();
        let read = cx.background_executor().spawn(async move {
            project.asset_sha256(&path, || worker_ticket.strong_count() == 0)
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |shell, cx| {
                if let Checksum::Calculating(current) = &shell.browser.checksum
                    && Arc::as_ptr(current) == ticket.as_ptr()
                {
                    shell.browser.checksum = match result {
                        Ok(value) => Checksum::Ready(value),
                        Err(err) => Checksum::Failed(read_reason(&err)),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_text(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        self.text_request += 1;
        let request = self.text_request;
        if let Some(editor) = &self.editor
            && editor.update(cx, |editor, cx| editor.activate_existing(&path, window, cx))
        {
            self.show_editor = true;
            self.compact_pane = CompactPane::Content;
            self.feedback = Feedback::Idle;
            cx.notify();
            return;
        }
        let epoch = self.navigation_epoch;
        let read = cx.background_executor().spawn(async move {
            match project.open_text(&path) {
                Ok(document) => Ok((project, document)),
                Err(err) => Err(Feedback::Error {
                    message: format!(
                        "Could not open {} as text. {}",
                        project.root.join(&path).display(),
                        read_reason(&err)
                    ),
                    recovery: Recovery::RefreshAssets,
                }),
            }
        });
        cx.spawn_in(window, async move |owner, cx| {
            let result = read.await;
            let _ = owner.update_in(cx, |shell, window, cx| {
                if shell.text_request != request || shell.navigation_epoch != epoch {
                    return;
                }
                match result {
                    Ok((project, document)) => {
                        let editor = shell.editor.get_or_insert_with(|| {
                            let editor = cx.new(|cx| Editor::new(project, cx));
                            cx.subscribe(
                                &editor,
                                |shell, _, event: &crate::editor::DocumentSaved, cx| {
                                    if let Some(dir) = event.0.parent()
                                        && shell.browser.folders.contains_key(dir)
                                    {
                                        shell.refresh(cx);
                                    }
                                },
                            )
                            .detach();
                            cx.observe_in(&editor, window, |shell, editor, window, cx| {
                                if !editor.read(cx).has_tabs() && shell.show_editor {
                                    shell.show_editor = false;
                                    if shell.page == Page::Workspace {
                                        window.focus(&shell.list_focus, cx);
                                    }
                                }
                                cx.notify();
                            })
                            .detach();
                            editor
                        });
                        editor.update(cx, |editor, cx| editor.open(document, window, cx));
                        shell.show_editor = true;
                        shell.compact_pane = CompactPane::Content;
                        shell.feedback = Feedback::Idle;
                    }
                    Err(problem) => shell.feedback = problem,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_asset_error(&mut self) {
        if matches!(
            self.feedback,
            Feedback::Error {
                recovery: Recovery::RefreshAssets,
                ..
            }
        ) {
            self.feedback = Feedback::Idle;
        }
    }

    pub fn toggle_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text_request += 1;
        self.show_editor = !self.show_editor
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).has_tabs());
        self.compact_pane = CompactPane::Content;
        if self.show_editor {
            self.editor
                .as_ref()
                .unwrap()
                .update(cx, |editor, cx| editor.focus_active(window, cx));
        } else {
            window.focus(&self.list_focus, cx);
        }
        cx.notify();
    }
}
