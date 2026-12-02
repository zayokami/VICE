//! A folder-wide SHA-256 report. Hashing runs one file at a time on the
//! background executor and stops when the report is closed.

use gpui_kit::{FocusHandle, UniformListScrollHandle};
use std::{fmt::Write as _, path::PathBuf, sync::Arc};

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
    /// Folders below `root` that could not be listed.
    pub unreadable: usize,
    /// Files whose hash was computed or failed.
    pub done: usize,
    pub failed: usize,
    pub error: Option<String>,
    pub running: Option<Arc<()>>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

impl ChecksumReport {
    pub fn total_bytes(&self) -> u64 {
        self.rows.iter().filter_map(|row| row.bytes).sum()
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
