use crate::browser::{Browser, Directory};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use vice_core::{Preferences, Project, Recent, SettingsStore};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Home,
    Workspace,
    Projects,
    Settings,
}

pub struct Shell {
    pub page: Page,
    pub focus: FocusHandle,
    pub project: Option<Project>,
    pub browser: Browser,
    pub list_focus: FocusHandle,
    pub inspector_focus: FocusHandle,
    pub list_scroll: UniformListScrollHandle,
    pub narrow_inspector: bool,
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
                Ok(()) => "记录已移除，项目文件未更改".into(),
                Err(err) => format!("最近记录未保存：{err}"),
            }
        } else {
            "历史记录仅在本次会话更改".into()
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
            error.map(|err| format!("{file}：{err}；原文件已保留，请修复后重启。"))
        })
        .collect::<Vec<_>>();
        Self {
            page: Page::Home,
            focus: cx.focus_handle(),
            project: None,
            browser: Browser::default(),
            list_focus: cx.focus_handle().tab_stop(true),
            inspector_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            narrow_inspector: false,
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
                Ok(()) => "偏好已保存".into(),
                Err(err) => format!("无法保存偏好：{err}"),
            }
        } else {
            "本次更改仅对当前会话有效，请修复 settings.json 后重启。".into()
        };
        cx.notify();
    }

    pub fn pick(&mut self, create: bool, cx: &mut Context<Self>) {
        if create {
            let parent = self
                .prefs
                .default_directory
                .clone()
                .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                .unwrap_or_default();
            let dialog = cx.prompt_for_new_path(&parent, Some("Untitled"));
            cx.spawn(async move |this, cx| {
                let result = dialog.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(Ok(Some(path))) => this.load(path, true, cx),
                    Ok(Ok(None)) => (),
                    other => {
                        this.notice = format!("无法选择项目位置：{other:?}");
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            self.pick_existing(false, cx);
        }
    }

    pub fn pick_existing(&mut self, directory: bool, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(
                if directory {
                    "选择默认项目目录"
                } else {
                    "打开 vice.project.json"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let result = dialog.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        if directory {
                            this.prefs.default_directory = Some(path);
                            this.save_prefs(cx);
                        } else {
                            this.load(path, false, cx);
                        }
                    }
                }
                Ok(Ok(None)) => (),
                other => {
                    this.notice = format!("无法打开选择器：{other:?}");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load(&mut self, path: PathBuf, create: bool, cx: &mut Context<Self>) {
        self.open_request += 1;
        let request = self.open_request;
        let navigation_epoch = self.navigation_epoch;
        let task = cx.background_executor().spawn(async move {
            if create {
                Project::create(&path)
            } else {
                Project::open(&path)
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
                        Recent::record(&mut this.history, &project, create);
                        this.notice = if this.history_writable {
                            this.store
                                .save_history(&this.history)
                                .err()
                                .map(|err| format!("最近记录未保存：{err}"))
                                .unwrap_or_default()
                        } else {
                            "历史记录仅保留在本次会话".into()
                        };
                        this.project = Some(project);
                        this.reset_browser();
                        this.browser.set_expanded(Path::new(""), true);
                        if this.navigation_epoch == navigation_epoch {
                            this.page = Page::Workspace;
                        }
                        this.expand(PathBuf::new(), cx);
                    }
                    Err(err) => this.notice = format!("项目未切换：{err}"),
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
                let is_current = path == this.browser.current;
                this.browser.set_directory(path, listing);
                if is_current && let Some(index) = this.browser.restore_selection() {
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
        let selected_index = self.browser.navigate(path.clone());
        self.list_scroll = UniformListScrollHandle::new();
        self.expand(path, cx);
        if let Some(index) = selected_index {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.narrow_inspector = false;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn reset_browser(&mut self) {
        self.generation += 1;
        self.browser = Browser::default();
        self.list_scroll = UniformListScrollHandle::new();
        self.narrow_inspector = false;
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open_request += 1;
        self.reset_browser();
        self.project = None;
        self.notice.clear();
        cx.notify();
    }
}
