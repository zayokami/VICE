use crate::browser::{Browser, Directory};
use crate::editor::Editor;
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::path::{Path, PathBuf};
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
    pub prefs: Preferences,
    pub history: Vec<Recent>,
    pub notice: String,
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
        self.notice = if self.history_writable {
            match self.store.save_history(&self.history) {
                Ok(()) => "Removed from recent projects".into(),
                Err(err) => format!("Could not save recent projects: {err}"),
            }
        } else {
            "Project history updated for this session only".into()
        };
        cx.notify();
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
                format!("Could not load {file}: {err}. Repair the file and restart VICE.")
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
            prefs_writable: prefs.is_ok(),
            history_writable: history.is_ok(),
            prefs: prefs.unwrap_or_default(),
            history: history.unwrap_or_default(),
            store,
            notice: errors.join("  "),
            generation: 0,
            open_request: 0,
            navigation_epoch: 0,
        }
    }

    pub fn save_prefs(&mut self, cx: &mut Context<Self>) {
        self.notice = if self.prefs_writable {
            match self.store.save_preferences(&self.prefs) {
                Ok(()) => "Preferences saved".into(),
                Err(err) => format!("Could not save preferences: {err}"),
            }
        } else {
            "Preferences apply to this session only. Repair settings.json and restart VICE.".into()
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
        self.notice.clear();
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
                self.notice = "Select a game to start a new project.".into();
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
                        other => {
                            this.notice = format!("Could not select a project location: {other:?}");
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
                other => {
                    this.notice = format!("Could not open the file picker: {other:?}");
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
            match new_game {
                Some(game) => Project::create_for_game(&path, game),
                None => Project::open(&path),
            }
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
                        this.notice = if this.history_writable {
                            this.store
                                .save_history(&this.history)
                                .err()
                                .map(|err| format!("Could not save recent projects: {err}"))
                                .unwrap_or_default()
                        } else {
                            "Recent projects are available for this session only".into()
                        };
                        this.selected_game = Some(project.game);
                        this.project = Some(project);
                        this.reset_browser();
                        this.browser.set_expanded(Path::new(""), true);
                        if this.navigation_epoch == navigation_epoch {
                            this.page = Page::Workspace;
                        }
                        this.expand(PathBuf::new(), cx);
                    }
                    Err(err) => {
                        let action = if new_game.is_some() { "create" } else { "open" };
                        this.notice = format!("Could not {action} project: {err}");
                    }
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
        let task = cx
            .background_executor()
            .spawn(async move { project.entries(&folder) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let listing = match result {
                    Ok(entries) => Directory::Ready(entries),
                    Err(err) => Directory::Failed(err.to_string()),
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
        self.notice.clear();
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
        self.notice = "Save or discard your changes before closing or switching projects.".into();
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
            self.notice.clear();
            cx.notify();
            return;
        }
        let epoch = self.navigation_epoch;
        let label = path.display().to_string();
        let read = cx.background_executor().spawn(async move {
            let document = project.open_text(&path)?;
            Ok::<_, std::io::Error>((project, document))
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
                        shell.notice.clear();
                    }
                    Err(error) => shell.notice = format!("Could not edit {label}: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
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
