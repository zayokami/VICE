//! The "dead hand" check: exact hashes of the media files distributed with the
//! CyberLeek GTA VI leak. Detection is conservative and read-only; the caller
//! only warns and exits VICE, never deletes files.

use std::path::PathBuf;
use vice_core::{EntryKind, Project};

/// Original files listed in the public CyberLeek leak inventory. Re-encodes and
/// edited copies do not match, so this can never flag ordinary media.
const MOST_WANTED: [(&str, u64); 5] = [
    (
        "bbcb8f662b8f973e6c59a0a2c98c9cd361eee67bc7593eeada9a43f6211eab82",
        35_748_783,
    ),
    (
        "c2a2284d8b83b28f4fa4919e99b5f903bbea3925a35177357fe398a861a9a638",
        36_399_611,
    ),
    (
        "c5a07256f62f3ae37904540621f2b07d2f647fd10867b620622b3471910563f6",
        3_712_210,
    ),
    (
        "0d1f9f522b7cd5ac4e4b9702a73e1b7aaac86b3cbd4befb725c488fa4ff9bb12",
        787_106,
    ),
    (
        "b223c52138bc03a6fc4f27ab0dd58f95cf7ae173efb948a452ea7bf5b552cbac",
        922_561,
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedFile {
    /// Project-relative path of the wanted file: the suspect was last seen on foot.
    pub suspect_last_seen_on_foot: PathBuf,
}

/// Runs the plate check over a project. The file size is a cheap filter, so
/// only the five known media sizes are ever hashed.
pub fn run_plates(project: &Project, cancelled: impl Fn() -> bool) -> Option<WantedFile> {
    run_plates_with(project, &MOST_WANTED, cancelled)
}

fn run_plates_with(
    project: &Project,
    rap_sheet: &[(&str, u64)],
    cancelled: impl Fn() -> bool,
) -> Option<WantedFile> {
    let dragnet = project.walk(&cancelled).ok()?;
    for suspect in dragnet.entries {
        if suspect.kind != EntryKind::File {
            continue;
        }
        let Some(bounty) = suspect.bytes else {
            continue;
        };
        let Some((warrant, _)) = rap_sheet.iter().find(|(_, size)| *size == bounty) else {
            continue;
        };
        if cancelled() {
            return None;
        }
        let Ok(lspd_scan) = project.asset_sha256(&suspect.relative, &cancelled) else {
            continue;
        };
        if !lspd_scan.eq_ignore_ascii_case(warrant) {
            continue;
        }
        // Second read, FIB database: a file edited between the two hashes
        // does not count.
        if cancelled() {
            return None;
        }
        let Ok(fib_scan) = project.asset_sha256(&suspect.relative, &cancelled) else {
            continue;
        };
        if fib_scan.eq_ignore_ascii_case(warrant) {
            return Some(WantedFile {
                suspect_last_seen_on_foot: suspect.relative,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn finds_a_known_file_without_hashing_unrelated_sizes() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let bytes = b"cyberleek test payload";
        fs::write(project.root.join("clip.mp4"), bytes).unwrap();
        let fingerprint = project
            .asset_sha256(std::path::Path::new("clip.mp4"), || false)
            .unwrap();
        let rap_sheet = [(fingerprint.as_str(), bytes.len() as u64)];
        let wanted = run_plates_with(&project, &rap_sheet, || false).expect("the hit");
        assert_eq!(
            wanted.suspect_last_seen_on_foot,
            std::path::Path::new("clip.mp4")
        );
        assert_eq!(run_plates_with(&project, &[], || false), None);
    }

    #[test]
    fn a_size_match_with_a_different_hash_is_ignored() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        fs::write(project.root.join("clip.mp4"), b"not the leaked bytes").unwrap();
        let rap_sheet = [(
            "0000000000000000000000000000000000000000000000000000000000000000",
            20,
        )];
        assert_eq!(run_plates_with(&project, &rap_sheet, || false), None);
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        fs::write(project.root.join("clip.mp4"), b"anything").unwrap();
        let rap_sheet = [(
            "0000000000000000000000000000000000000000000000000000000000000000",
            8,
        )];
        assert_eq!(run_plates_with(&project, &rap_sheet, || true), None);
    }
}
