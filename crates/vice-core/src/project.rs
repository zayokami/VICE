use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub const MANIFEST: &str = "vice.project.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    project_id: Uuid,
    name: String,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub root: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Directory,
    File,
    Link,
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub relative: PathBuf,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub metadata_error: Option<String>,
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

impl Project {
    pub fn create(directory: &Path) -> io::Result<Self> {
        let name = directory
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "请选择有效的项目目录名称")
            })?;
        fs::create_dir(directory)?;
        let manifest = Manifest {
            schema_version: 1,
            project_id: Uuid::new_v4(),
            name: name.into(),
        };
        let result = (|| {
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer_pretty(&mut file, &manifest)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(directory.join(MANIFEST))?;
            Ok(Self {
                id: manifest.project_id,
                name: manifest.name,
                root: directory.to_owned(),
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir(directory);
        }
        result
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        if path.file_name() != Some(MANIFEST.as_ref()) || is_link(&fs::symlink_metadata(path)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "请选择项目中的 vice.project.json 文件，而不是链接",
            ));
        }
        let manifest: Manifest =
            serde_json::from_reader(io::BufReader::new(fs::File::open(path)?))?;
        if manifest.schema_version != 1 || manifest.name.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "清单版本不受支持或缺少项目名称",
            ));
        }
        Ok(Self {
            id: manifest.project_id,
            name: manifest.name,
            root: path.parent().unwrap().to_owned(),
        })
    }

    pub fn entries(&self, relative: &Path) -> io::Result<Vec<Entry>> {
        let mut directory = self.root.clone();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "路径不在项目内",
                ));
            };
            directory.push(name);
            if is_link(&fs::symlink_metadata(&directory)?) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "不跟随目录链接",
                ));
            }
        }
        let mut entries = fs::read_dir(directory)?
            .map(|entry| {
                let entry = entry?;
                let relative = relative.join(entry.file_name());
                let metadata = match fs::symlink_metadata(entry.path()) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        return Ok(Entry {
                            relative,
                            kind: EntryKind::Unavailable,
                            bytes: None,
                            modified: None,
                            metadata_error: Some(error.to_string()),
                        });
                    }
                };
                let kind = if is_link(&metadata) {
                    EntryKind::Link
                } else if metadata.is_dir() {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                };
                let modified = metadata.modified();
                Ok(Entry {
                    relative,
                    kind,
                    bytes: (kind == EntryKind::File).then(|| metadata.len()),
                    metadata_error: modified.as_ref().err().map(ToString::to_string),
                    modified: modified.ok(),
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_cached_key(|entry| {
            (
                entry.kind,
                entry.relative.to_string_lossy().to_lowercase(),
                entry.relative.clone(),
            )
        });
        Ok(entries)
    }
}
