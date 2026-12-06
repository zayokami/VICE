//! A folder-wide SHA-256 report. Hashing runs one file at a time on the
//! background executor and stops when the report is closed.

use gpui_kit::{Entity, FocusHandle, UniformListScrollHandle, component::input::TextareaState};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Manifests larger than this are not loaded.
pub const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

/// One file in a checksum report.
pub struct ReportRow {
    pub path: PathBuf,
    pub bytes: Option<u64>,
    /// The digest, or the translated reason hashing failed.
    pub digest: Option<Result<String, String>>,
}

/// The open report. `running` owns the cancellation ticket: dropping it stops
/// the current file and the remaining ones.
pub struct ChecksumReport {
    pub id: u64,
    pub root: PathBuf,
    pub rows: Vec<ReportRow>,
    /// Sum of `rows[].bytes`, cached because the list re-renders per digest.
    pub total_bytes: u64,
    /// Folders below `root` that could not be listed.
    pub unreadable: usize,
    /// Files whose hash was computed or failed.
    pub done: usize,
    pub failed: usize,
    pub error: Option<String>,
    pub running: Option<Arc<()>>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    pub comparison: Option<ManifestComparison>,
    /// This report covers the selected files, not the whole folder.
    pub selected_only: bool,
    /// The manifest panel is open below the summary.
    pub compare_open: bool,
    /// Kept between openings so the pasted manifest is not lost.
    pub manifest_input: Option<Entity<TextareaState>>,
    pub manifest_error: Option<String>,
}

impl ChecksumReport {
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// A report can be copied once at least one file has a digest.
    pub fn copyable(&self) -> bool {
        self.rows
            .iter()
            .any(|row| matches!(&row.digest, Some(Ok(_))))
    }

    /// Standard checksum lines, one per hashed file, in listing order.
    pub fn copy_text(&self) -> String {
        let mut text = String::new();
        for row in &self.rows {
            if let Some(Ok(digest)) = &row.digest {
                let _ = writeln!(text, "{digest}  {}", row.path.display());
            }
        }
        text
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareStatus {
    Match,
    Mismatch,
    Missing,
    Extra,
    Unreadable,
}

/// One line of a manifest comparison: a manifest entry, or a report file the
/// manifest does not list.
pub struct CompareRow {
    /// The manifest's path, or the project-relative path for extra files.
    pub path: String,
    pub expected: Option<String>,
    /// The report's digest, or its hashing error.
    pub actual: Option<Result<String, String>>,
    pub status: CompareStatus,
}

#[derive(Default)]
pub struct ManifestComparison {
    pub rows: Vec<CompareRow>,
    pub matched: usize,
    pub mismatched: usize,
    pub missing: usize,
    pub extra: usize,
    pub unreadable: usize,
    /// Malformed or duplicate manifest lines.
    pub skipped: usize,
}

pub struct ManifestEntry {
    pub path: String,
    /// Lowercase path with forward slashes, used for matching.
    pub key: String,
    pub digest: String,
}

pub struct Manifest {
    pub entries: Vec<ManifestEntry>,
    pub skipped: usize,
}

/// Parses standard checksum lines: `hash  path` or `hash *path`. Empty lines,
/// comments, malformed hashes, missing paths, and duplicates are skipped.
pub fn parse_manifest(text: &str) -> Manifest {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries = Vec::new();
    let mut skipped = 0;
    let mut seen = HashSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((hash, path)) = split_hash_path(line) else {
            skipped += 1;
            continue;
        };
        let hash = hash.to_ascii_lowercase();
        let hash = hash.strip_prefix("sha256:").unwrap_or(&hash);
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            skipped += 1;
            continue;
        }
        let path = path.strip_prefix('*').unwrap_or(path).trim();
        if path.is_empty() {
            skipped += 1;
            continue;
        }
        let key = normalize_path(path);
        if !seen.insert(key.clone()) {
            skipped += 1;
            continue;
        }
        entries.push(ManifestEntry {
            path: path.replace('\\', "/"),
            key,
            digest: hash.to_owned(),
        });
    }
    Manifest { entries, skipped }
}

fn split_hash_path(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let hash = parts.next()?;
    let path = parts.next()?.trim_start();
    (!path.is_empty()).then_some((hash, path))
}

fn normalize_path(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
        .to_lowercase()
}

/// Compares a finished report with a manifest. Manifest paths are matched
/// project-relative first, then relative to the report's folder.
pub fn compare(rows: &[ReportRow], root: &Path, manifest: &Manifest) -> ManifestComparison {
    let mut actual = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        actual
            .entry(normalize_path(&row.path.to_string_lossy()))
            .or_insert(index);
    }
    let mut used = vec![false; rows.len()];
    let mut comparison = ManifestComparison {
        rows: Vec::with_capacity(manifest.entries.len() + rows.len()),
        skipped: manifest.skipped,
        ..Default::default()
    };
    for entry in &manifest.entries {
        let mut index = actual.get(&entry.key).copied();
        if index.is_none() && !root.as_os_str().is_empty() {
            let joined = root.join(&entry.path);
            index = actual
                .get(&normalize_path(&joined.to_string_lossy()))
                .copied();
        }
        let Some(index) = index else {
            comparison.missing += 1;
            comparison.rows.push(CompareRow {
                path: entry.path.clone(),
                expected: Some(entry.digest.clone()),
                actual: None,
                status: CompareStatus::Missing,
            });
            continue;
        };
        if used[index] {
            comparison.skipped += 1;
            continue;
        }
        used[index] = true;
        let row = &rows[index];
        let (status, actual) = match &row.digest {
            Some(Ok(digest)) if digest.eq_ignore_ascii_case(&entry.digest) => {
                (CompareStatus::Match, Some(Ok(digest.clone())))
            }
            Some(Ok(digest)) => (CompareStatus::Mismatch, Some(Ok(digest.clone()))),
            Some(Err(reason)) => (CompareStatus::Unreadable, Some(Err(reason.clone()))),
            None => (CompareStatus::Unreadable, Some(Err("Not hashed".into()))),
        };
        match status {
            CompareStatus::Match => comparison.matched += 1,
            CompareStatus::Mismatch => comparison.mismatched += 1,
            CompareStatus::Unreadable => comparison.unreadable += 1,
            _ => {}
        }
        comparison.rows.push(CompareRow {
            path: entry.path.clone(),
            expected: Some(entry.digest.clone()),
            actual,
            status,
        });
    }
    for (index, row) in rows.iter().enumerate() {
        if used[index] {
            continue;
        }
        comparison.extra += 1;
        comparison.rows.push(CompareRow {
            path: row.path.to_string_lossy().replace('\\', "/"),
            expected: None,
            actual: row.digest.clone(),
            status: CompareStatus::Extra,
        });
    }
    comparison
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: char) -> String {
        byte.to_string().repeat(64)
    }

    #[test]
    fn a_utf8_bom_does_not_hide_the_first_manifest_line() {
        let manifest = parse_manifest(&format!("\u{feff}{}  *file.txt", digest('a')));
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.skipped, 0);
    }

    fn rows() -> Vec<ReportRow> {
        vec![
            ReportRow {
                path: "assets/a.dds".into(),
                bytes: Some(1),
                digest: Some(Ok(digest('a'))),
            },
            ReportRow {
                path: "assets/b.dds".into(),
                bytes: Some(1),
                digest: Some(Ok(digest('b'))),
            },
            ReportRow {
                path: "assets/extra.dds".into(),
                bytes: Some(1),
                digest: Some(Ok(digest('e'))),
            },
            ReportRow {
                path: "assets/broken.dds".into(),
                bytes: Some(1),
                digest: Some(Err("locked".into())),
            },
        ]
    }

    #[test]
    fn parses_standard_lines_and_skips_the_rest() {
        let text = format!(
            "# comment\n{}  a.dds\n{} *b.dds\nnot a line\n{}  c.dds\n{}  a.dds\n",
            digest('a'),
            digest('b'),
            digest('c'),
            digest('a')
        );
        let manifest = parse_manifest(&text);
        assert_eq!(manifest.entries.len(), 3);
        assert_eq!(manifest.skipped, 2);
        assert_eq!(manifest.entries[0].path, "a.dds");
        assert_eq!(manifest.entries[1].path, "b.dds");
        assert_eq!(manifest.entries[2].key, "c.dds");
    }

    #[test]
    fn compares_matches_mismatches_missing_unreadable_and_extra() {
        let manifest = parse_manifest(&format!(
            "{}  a.dds\n{}  b.dds\n{}  missing.dds\n{}  broken.dds\n",
            digest('a'),
            digest('c'),
            digest('1'),
            digest('2')
        ));
        let comparison = compare(&rows(), Path::new("assets"), &manifest);
        assert_eq!(
            (
                comparison.matched,
                comparison.mismatched,
                comparison.missing,
                comparison.extra,
                comparison.unreadable,
            ),
            (1, 1, 1, 1, 1)
        );
        let statuses: Vec<_> = comparison.rows.iter().map(|row| row.status).collect();
        assert_eq!(
            statuses,
            [
                CompareStatus::Match,
                CompareStatus::Mismatch,
                CompareStatus::Missing,
                CompareStatus::Unreadable,
                CompareStatus::Extra,
            ]
        );
        assert_eq!(comparison.rows[4].path, "assets/extra.dds");
    }

    #[test]
    fn matches_a_manifest_path_that_includes_the_report_folder() {
        let manifest = parse_manifest(&format!("{}  assets/a.dds\n", digest('a')));
        let comparison = compare(&rows(), Path::new("assets"), &manifest);
        assert_eq!(comparison.matched, 1);
        assert_eq!(comparison.missing, 0);
    }
}
