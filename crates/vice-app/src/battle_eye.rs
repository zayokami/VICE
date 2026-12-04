//! Reads the Rockstar Games Launcher logs to tell whether GTA V Enhanced was
//! last launched with BattlEye. Read-only: VICE never touches the game, its
//! process, or BattlEye itself.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Logs can grow to several megabytes; the last launch record is near the end.
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattlEyeState {
    /// No launch record for this game folder, or the launcher folder is absent.
    Unknown,
    Enabled,
    Disabled,
}

/// Checks the last launch of `game_root`, using the current user's Documents.
pub fn check(game_root: &Path) -> BattlEyeState {
    let Some(documents) = documents_dir() else {
        return BattlEyeState::Unknown;
    };
    check_with_documents(game_root, &documents.join("Rockstar Games"))
}

/// Checks against a specific `Documents/Rockstar Games` folder. Used by tests.
pub fn check_with_documents(game_root: &Path, rockstar_documents: &Path) -> BattlEyeState {
    let launcher = rockstar_documents.join("Launcher");
    let Ok(entries) = std::fs::read_dir(&launcher) else {
        return BattlEyeState::Unknown;
    };
    let mut logs: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !is_launcher_log(&name) {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, entry.path()))
        })
        .collect();
    logs.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));

    for (_, path) in logs {
        let Some(text) = read_log_tail(&path) else {
            continue;
        };
        let state = from_log(text.lines(), game_root);
        if state != BattlEyeState::Unknown {
            return state;
        }
    }
    BattlEyeState::Unknown
}

/// Reads the tail of a log so a long launcher.log still yields its latest
/// launch record.
fn read_log_tail(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    if length > MAX_LOG_BYTES {
        file.seek(SeekFrom::Start(length - MAX_LOG_BYTES)).ok()?;
    }
    let mut bytes = Vec::new();
    file.take(MAX_LOG_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn is_launcher_log(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "launcher.log"
        || lower
            .strip_prefix("launcher.")
            .and_then(|rest| rest.strip_suffix(".log"))
            .is_some_and(|number| {
                !number.is_empty()
                    && number.len() <= 2
                    && number.bytes().all(|byte| byte.is_ascii_digit())
            })
}

/// The last launch record for this game folder. `GTA5_Enhanced_BE.exe` means
/// BattlEye on; `GTA5_Enhanced.exe` means off. Records for other installs are
/// ignored.
pub fn from_log<'a>(lines: impl IntoIterator<Item = &'a str>, game_root: &Path) -> BattlEyeState {
    let root = normalize(game_root);
    let mut state = BattlEyeState::Unknown;
    for line in lines {
        let Some(index) = line.find("Launch Path:") else {
            continue;
        };
        let path = line[index + "Launch Path:".len()..]
            .trim()
            .trim_matches('"');
        let path = Path::new(path);
        let Some(parent) = path.parent() else {
            continue;
        };
        if normalize(parent) != root {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let stem = stem.to_ascii_lowercase();
        if stem == "gta5_enhanced_be" {
            state = BattlEyeState::Enabled;
        } else if stem == "gta5_enhanced" {
            state = BattlEyeState::Disabled;
        }
    }
    state
}

fn normalize(path: &Path) -> String {
    let mut text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    while text.ends_with('\\') {
        text.pop();
    }
    text
}

#[cfg(windows)]
fn documents_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};

    let mut path = std::ptr::null_mut();
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut path) };
    if result < 0 || path.is_null() {
        return None;
    }
    let mut length = 0usize;
    unsafe {
        while *path.add(length) != 0 {
            length += 1;
        }
    }
    let value = OsString::from_wide(unsafe { std::slice::from_raw_parts(path, length) });
    unsafe { CoTaskMemFree(path.cast()) };
    Some(PathBuf::from(value))
}

#[cfg(not(windows))]
fn documents_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn reads_the_last_enhanced_launch_for_the_matching_folder() {
        let lines = [
            r"[x] [gamelaunch] Launch Path: D:\Games\GTA V Enhanced\GTA5_Enhanced_BE.exe",
            r"[x] [gamelaunch] Launch Path: D:\Games\GTA V Legacy\GTA5.exe",
            r"[x] [gamelaunch] Launch Path: d:\games\gta v enhanced\GTA5_Enhanced.exe",
        ];
        assert_eq!(
            from_log(lines, Path::new(r"D:\Games\GTA V Enhanced")),
            BattlEyeState::Disabled
        );
        assert_eq!(
            from_log(
                lines[..2].iter().copied(),
                Path::new(r"D:\Games\GTA V Enhanced")
            ),
            BattlEyeState::Enabled
        );
        assert_eq!(
            from_log(lines, Path::new(r"D:\Games\Another")),
            BattlEyeState::Unknown
        );
    }

    #[test]
    fn reads_the_newest_launcher_log_first() {
        let home = tempdir().unwrap();
        let docs = home.path().join("Rockstar Games");
        let launcher = docs.join("Launcher");
        fs::create_dir_all(&launcher).unwrap();
        let old = launcher.join("launcher.01.log");
        fs::write(
            &old,
            "[x] [gamelaunch] Launch Path: D:\\GTAV\\GTA5_Enhanced_BE.exe\n",
        )
        .unwrap();
        let current = launcher.join("launcher.log");
        fs::write(&current, "[x] [launcher] nothing about games\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(
            &current,
            "[x] [gamelaunch] Launch Path: D:\\GTAV\\GTA5_Enhanced.exe\n",
        )
        .unwrap();
        assert_eq!(
            check_with_documents(Path::new(r"D:\GTAV"), &docs),
            BattlEyeState::Disabled
        );
        fs::write(&current, "[x] [launcher] no record\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(&current, "[x] [launcher] still no record\n").unwrap();
        assert_eq!(
            check_with_documents(Path::new(r"D:\GTAV"), &docs),
            BattlEyeState::Enabled
        );
    }

    #[test]
    fn a_missing_launcher_folder_is_unknown() {
        let home = tempdir().unwrap();
        assert_eq!(
            check_with_documents(Path::new(r"D:\GTAV"), home.path()),
            BattlEyeState::Unknown
        );
    }
}
