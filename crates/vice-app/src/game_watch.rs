//! Detects when a monitored game or multiplayer client is running so VICE can
//! close itself. VICE only ends its own process: it never stops, suspends, or
//! interferes with the game or a server client.
//!
//! GTA Online, Red Dead Online, FiveM, and RedM cannot be told apart from the
//! same game's story mode without reading the game's memory, which VICE never
//! does. Any monitored executable therefore counts as "close now"; the guard is
//! conservative on purpose.

use std::sync::OnceLock;

/// Games and their launchers, matched by full executable name.
const EXACT: &[&str] = &[
    "gta5.exe",
    "gta5_enhanced.exe",
    "gta5_enhanced_be.exe",
    "playgtav.exe",
    "playgtav_enhanced.exe",
    "gtavlauncher.exe",
    "rdr2.exe",
    "playrdr2.exe",
];

/// Multiplayer clients matched by name prefix, covering their per-build helper
/// processes such as `FiveM_b2189_GTAProcess.exe` or `RedM_b1491_RDR2Process.exe`.
const FAMILIES: &[(&str, &str)] = &[
    ("fivem", "FiveM.exe"),
    ("redm", "RedM.exe"),
    ("ragemp", "ragemp_v.exe"),
    ("altv", "altv.exe"),
];

/// The product label shown when a monitored executable is found.
pub fn product_label(exe: &str) -> &'static str {
    let name = exe.to_ascii_lowercase();
    if name.starts_with("rdr") || name.starts_with("playrdr") {
        "Red Dead Redemption 2"
    } else if name.starts_with("redm") {
        "RedM"
    } else if name.starts_with("fivem") {
        "FiveM"
    } else if name.starts_with("ragemp") {
        "RAGE Multiplayer"
    } else if name.starts_with("altv") {
        "alt:V"
    } else {
        "Grand Theft Auto V"
    }
}

/// Whether an executable belongs to the guard.
#[cfg(test)]
pub fn is_monitored(exe: &str) -> bool {
    let name = exe.to_ascii_lowercase();
    EXACT.contains(&name.as_str()) || FAMILIES.iter().any(|(prefix, _)| name.starts_with(prefix))
}

/// The canonical executable name when `name` is monitored, such as
/// `FiveM.exe` for `FiveM_b2189_GTAProcess.exe`. `name` is lowercase ASCII.
fn matched(name: &[u8]) -> Option<&'static str> {
    if let Some(exact) = EXACT.iter().find(|exact| exact.as_bytes() == name) {
        return Some(match *exact {
            "gta5.exe" => "GTA5.exe",
            "gta5_enhanced.exe" => "GTA5_Enhanced.exe",
            "playgtav.exe" => "PlayGTAV.exe",
            "playgtav_enhanced.exe" => "PlayGTAV_Enhanced.exe",
            "gtavlauncher.exe" => "GTAVLauncher.exe",
            "rdr2.exe" => "RDR2.exe",
            "playrdr2.exe" => "PlayRDR2.exe",
            _ => "GTA5.exe",
        });
    }
    FAMILIES
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix.as_bytes()))
        .map(|(_, canonical)| *canonical)
}

/// Copies an executable name into a lowercase ASCII stack buffer. Names longer
/// than the buffer, or with non-ASCII units, are not ours to judge.
fn lowercase_name(units: &[u16]) -> Option<([u8; 64], usize)> {
    const EMPTY: [u8; 64] = [0; 64];
    if units.len() > EMPTY.len() {
        return None;
    }
    let mut name = EMPTY;
    for (index, unit) in units.iter().enumerate() {
        if *unit >= 128 {
            return None;
        }
        name[index] = (*unit as u8).to_ascii_lowercase();
    }
    Some((name, units.len()))
}

static DETECTED: OnceLock<std::sync::Mutex<Option<String>>> = OnceLock::new();

fn detected() -> &'static std::sync::Mutex<Option<String>> {
    DETECTED.get_or_init(|| std::sync::Mutex::new(None))
}

/// Records the first monitored executable that was seen running.
pub fn remember(exe: String) {
    if let Ok(mut slot) = detected().lock()
        && slot.is_none()
    {
        *slot = Some(exe);
    }
}

/// Takes the recorded executable, if any, so the UI acts on it once.
pub fn take_detected() -> Option<String> {
    detected().lock().ok().and_then(|mut slot| slot.take())
}

/// The first monitored executable currently running. One pass over the process
/// snapshot with no per-process allocation: each name is compared in a stack
/// buffer, and only a match allocates the returned name.
#[cfg(windows)]
pub fn running_game() -> Option<String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };

    // SAFETY: the snapshot handle is closed below; the entry buffer is ours.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                if let Some((name, len)) = lowercase_name(&entry.szExeFile[..end])
                    && let Some(canonical) = matched(&name[..len])
                {
                    found = Some(canonical.to_owned());
                    break;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        found
    }
}

#[cfg(not(windows))]
pub fn running_game() -> Option<String> {
    None
}

/// Polls for monitored executables on a background thread and records the first
/// one seen. The UI turns that record into a closing notice.
#[cfg(windows)]
pub fn spawn_watcher() {
    std::thread::spawn(|| {
        loop {
            if let Some(exe) = running_game() {
                remember(exe);
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

#[cfg(not(windows))]
pub fn spawn_watcher() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitored_executable_names_match_ignoring_case() {
        for exe in [
            "GTA5.exe",
            "gta5.EXE",
            "GTA5_Enhanced.exe",
            "GTA5_Enhanced_BE.exe",
            "PlayGTAV.exe",
            "PlayGTAV_Enhanced.exe",
            "GTAVLauncher.exe",
            "RDR2.exe",
            "PlayRDR2.exe",
            "FiveM.exe",
            "redm.exe",
        ] {
            assert!(is_monitored(exe), "{exe}");
        }
        for exe in [
            "explorer.exe",
            "vice-app.exe",
            "GTA5.exe.bak",
            "RDR2.exe.old",
            "GTA5ModsInstaller.exe",
        ] {
            assert!(!is_monitored(exe), "{exe}");
        }
    }

    #[test]
    fn multiplayer_helper_processes_match_their_family() {
        for (name, canonical) in [
            ("fivem_b2189_gtaprocess.exe", "FiveM.exe"),
            ("FiveM_b2372_GTAProcess.exe", "FiveM.exe"),
            ("redm_b1491_rdr2process.exe", "RedM.exe"),
            ("ragemp_v.exe", "ragemp_v.exe"),
            ("altv.exe", "altv.exe"),
            ("altv-crash-handler.exe", "altv.exe"),
        ] {
            let (buffer, len) = lowercase_name(&name.encode_utf16().collect::<Vec<_>>()).unwrap();
            assert_eq!(matched(&buffer[..len]), Some(canonical), "{name}");
        }
        assert_eq!(super::product_label("ragemp_v.exe"), "RAGE Multiplayer");
        assert_eq!(super::product_label("altv.exe"), "alt:V");
        assert_eq!(super::product_label("RedM.exe"), "RedM");
        assert_eq!(
            super::product_label("PlayRDR2.exe"),
            "Red Dead Redemption 2"
        );
        assert_eq!(
            super::product_label("GTA5_Enhanced.exe"),
            "Grand Theft Auto V"
        );
    }

    #[test]
    fn a_sighting_is_taken_once() {
        take_detected();
        assert_eq!(take_detected(), None);
        remember("FiveM.exe".into());
        remember("RedM.exe".into());
        assert_eq!(take_detected().as_deref(), Some("FiveM.exe"));
        assert_eq!(take_detected(), None);
    }

    #[test]
    fn names_that_are_too_long_or_not_ascii_are_skipped() {
        let long = vec![b'a' as u16; 80];
        assert!(lowercase_name(&long).is_none());
        let wide = [0x4E2Du16];
        assert!(lowercase_name(&wide).is_none());
        let (buffer, len) =
            lowercase_name(&b"NotePad.EXE".iter().map(|b| *b as u16).collect::<Vec<_>>()).unwrap();
        assert_eq!(&buffer[..len], b"notepad.exe");
        assert_eq!(matched(&buffer[..len]), None);
    }
}
