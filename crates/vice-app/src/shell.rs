use gpui_kit::*;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use vice_core::{Entry, Preferences, Project, Recent, SettingsStore};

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
    pub tree: BTreeMap<PathBuf, Vec<Entry>>,
    pub selected: Option<PathBuf>,
    pub prefs: Preferences,
    pub history: Vec<Recent>,
    pub notice: String,
    pub store: SettingsStore,
    pub prefs_writable: bool,
    history_writable: bool,
    generation: u64,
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
            tree: BTreeMap::new(),
            selected: None,
            prefs_writable: prefs.is_ok(),
            history_writable: history.is_ok(),
            prefs: prefs.unwrap_or_default(),
            history: history.unwrap_or_default(),
            store,
            notice: errors.join("  "),
            generation: 0,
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
        self.generation += 1;
        let generation = self.generation;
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
                if this.generation != generation {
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
                        this.selected = None;
                        this.tree.clear();
                        this.page = Page::Workspace;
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
                match result {
                    Ok(entries) => {
                        this.tree.insert(path, entries);
                    }
                    Err(err) => this.notice = format!("无法读取目录，请检查权限并刷新：{err}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.tree.clear();
        self.selected = None;
        self.expand(Path::new("").into(), cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.project = None;
        self.selected = None;
        self.tree.clear();
        self.notice.clear();
        cx.notify();
    }
}
