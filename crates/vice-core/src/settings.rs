use crate::{Project, problem::problem_with};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, Seek},
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub dark: bool,
    pub compact: bool,
    pub explorer_width: f32,
    #[serde(default = "default_inspector_width")]
    pub inspector_width: f32,
    pub default_directory: Option<PathBuf>,
    /// The last game folder chosen for a game project.
    #[serde(default)]
    pub last_game_directory: Option<PathBuf>,
    /// Titles of the game sections collapsed on Home.
    #[serde(default)]
    pub collapsed_sections: Vec<String>,
    /// The interface language tag, such as `zh-CN`. `None` follows the system.
    #[serde(default)]
    pub language: Option<String>,
    /// Edit Mode is off until the user turns it on.
    #[serde(default = "default_true")]
    pub edit_locked: bool,
    /// Ask before turning Edit Mode on.
    #[serde(default = "default_true")]
    pub edit_lock_prompt: bool,
    /// Wrap long lines in the text editor.
    #[serde(default)]
    pub editor_soft_wrap: bool,
    /// Draw spaces and tabs in the text editor.
    #[serde(default)]
    pub editor_whitespace: bool,
    /// Show the running and queued background job counts in the status line.
    #[serde(default = "default_true")]
    pub show_background_activity: bool,
    /// Open the most recent project when VICE starts.
    #[serde(default)]
    pub reopen_last_project: bool,
    /// Read archive keys from the user's local game executables.
    #[serde(default = "default_true")]
    pub use_local_archive_keys: bool,
    /// Maximum concurrent background jobs. `None` picks 2–4 from the CPU count.
    #[serde(default)]
    pub background_jobs: Option<usize>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: true,
            compact: false,
            explorer_width: 240.,
            inspector_width: default_inspector_width(),
            default_directory: None,
            last_game_directory: None,
            collapsed_sections: Vec::new(),
            edit_locked: true,
            edit_lock_prompt: true,
            language: None,
            editor_soft_wrap: false,
            editor_whitespace: false,
            show_background_activity: true,
            reopen_last_project: false,
            use_local_archive_keys: true,
            background_jobs: None,
        }
    }
}

fn default_inspector_width() -> f32 {
    280.
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recent {
    pub id: Uuid,
    pub name: String,
    pub path: PathBuf,
    pub created: bool,
}

impl Recent {
    pub fn record(history: &mut Vec<Self>, project: &Project, created: bool) {
        history.retain(|item| item.id != project.id);
        history.insert(
            0,
            Self {
                id: project.id,
                name: project.name.clone(),
                path: project.manifest_path.clone(),
                created,
            },
        );
        history.truncate(16);
    }
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    version: u32,
    data: T,
}

pub struct SettingsStore(pub PathBuf);

impl SettingsStore {
    fn read<T: Default + DeserializeOwned>(&self, name: &str) -> io::Result<T> {
        let file = match fs::File::open(self.0.join(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
            other => other?,
        };
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }

        let mut reader = io::BufReader::new(file);
        let record = serde_json::from_reader::<_, Versioned<T>>(&mut reader);
        let version = match &record {
            Ok(record) => Some(record.version),
            // On a payload mismatch, check the version alone on the same file handle.
            Err(error) if error.is_data() && reader.rewind().is_ok() => {
                serde_json::from_reader::<_, Version>(reader)
                    .ok()
                    .map(|header| header.version)
            }
            Err(_) => None,
        };
        if let Some(version) = version
            && version != 1
        {
            return Err(problem_with(
                io::ErrorKind::InvalidData,
                "core.storage_version",
                format!("Unsupported storage format version {version}."),
                vec![("version", version.to_string())],
            ));
        }
        Ok(record?.data)
    }

    fn write<T: Serialize>(&self, name: &str, value: T) -> io::Result<()> {
        fs::create_dir_all(&self.0)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer_pretty(
            &mut file,
            &Versioned {
                version: 1,
                data: value,
            },
        )?;
        file.as_file().sync_all()?;
        file.persist(self.0.join(name))?;
        Ok(())
    }

    pub fn preferences(&self) -> io::Result<Preferences> {
        let mut prefs: Preferences = self.read("settings.json")?;
        prefs.explorer_width = prefs.explorer_width.clamp(180., 480.);
        prefs.inspector_width = prefs.inspector_width.clamp(220., 420.);
        prefs.background_jobs = prefs.background_jobs.map(|jobs| jobs.clamp(2, 4));
        Ok(prefs)
    }
    pub fn save_preferences(&self, value: &Preferences) -> io::Result<()> {
        self.write("settings.json", value)
    }
    pub fn history(&self) -> io::Result<Vec<Recent>> {
        self.read("history.json")
    }
    pub fn save_history(&self, value: &[Recent]) -> io::Result<()> {
        self.write("history.json", value)
    }
}
