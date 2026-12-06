//! Local crash reports for unexpected panics. A report is written beside the
//! settings before the process unwinds; nothing is sent anywhere. The next
//! launch archives it and points the user at the file.

use std::{
    backtrace::Backtrace,
    cell::Cell,
    fs,
    io::{self, Write},
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

thread_local! {
    /// Scheduler jobs catch their own panics; those are not process crashes.
    static SUPPRESS_JOB_PANIC: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn set_job_panic_suppressed(suppressed: bool) {
    SUPPRESS_JOB_PANIC.with(|flag| flag.set(suppressed));
}

/// Backtraces can be huge; keep enough to identify the failing path.
const MAX_REPORT_BYTES: usize = 64 * 1024;
const KEEP_REPORTS: usize = 3;
const LAST_NAME: &str = "last-crash.log";

/// Chain a writer in front of the previous panic hook. Installed once in
/// `main`, after the settings folder is known.
pub fn install(root: PathBuf) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if !SUPPRESS_JOB_PANIC.with(Cell::get) {
            let _ = write_report(&root, info);
        }
        previous(info);
    }));
}

/// Move the report from the previous run aside and return its path so the
/// startup notice points at an archived file, not at the one reused by the
/// next crash.
pub fn take_pending(root: &Path) -> Option<PathBuf> {
    let directory = directory(root);
    let last = directory.join(LAST_NAME);
    if !last.is_file() {
        return None;
    }
    let archive = archive_name(&directory);
    match fs::rename(&last, &archive) {
        Ok(()) => {
            prune(&directory);
            Some(archive)
        }
        // Still point the user at the report even if it could not be renamed.
        Err(_) => Some(last),
    }
}

fn directory(root: &Path) -> PathBuf {
    root.join("crash")
}

fn write_report(root: &Path, info: &PanicHookInfo<'_>) -> io::Result<()> {
    let directory = directory(root);
    fs::create_dir_all(&directory)?;
    let mut report = String::new();
    report.push_str("VICE ");
    report.push_str(env!("CARGO_PKG_VERSION"));
    report.push_str(" crash report\n");
    report.push_str(&format!("time (unix seconds): {}\n", unix_seconds()));
    let thread = std::thread::current();
    report.push_str(&format!(
        "thread: {}\n",
        thread.name().unwrap_or("unnamed thread")
    ));
    if let Some(location) = info.location() {
        report.push_str(&format!(
            "at: {}:{}:{}\n",
            location.file(),
            location.line(),
            location.column()
        ));
    }
    let message = if let Some(message) = info.payload().downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = info.payload().downcast_ref::<String>() {
        message.clone()
    } else {
        "(non-string panic payload)".to_string()
    };
    report.push_str(&format!("message: {message}\n\nbacktrace:\n"));
    report.push_str(&Backtrace::force_capture().to_string());
    report.push('\n');
    truncate(&mut report);

    let mut file = tempfile::NamedTempFile::new_in(&directory)?;
    file.write_all(report.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(directory.join(LAST_NAME))
        .map_err(|error| error.error)?;
    Ok(())
}

fn truncate(report: &mut String) {
    if report.len() <= MAX_REPORT_BYTES {
        return;
    }
    let mut end = MAX_REPORT_BYTES;
    while !report.is_char_boundary(end) {
        end -= 1;
    }
    report.truncate(end);
    report.push_str("\n[report truncated]\n");
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

fn archive_name(directory: &Path) -> PathBuf {
    let seconds = unix_seconds();
    let mut path = directory.join(format!("crash-{seconds}.log"));
    let mut counter = 1;
    while path.exists() {
        path = directory.join(format!("crash-{seconds}-{counter}.log"));
        counter += 1;
    }
    path
}

fn prune(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut reports = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("crash-") && name.ends_with(".log"))
        })
        .collect::<Vec<_>>();
    reports.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH)
    });
    let excess = reports.len().saturating_sub(KEEP_REPORTS);
    for path in &reports[..excess] {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn a_pending_report_is_archived_once_and_then_absent() {
        let temp = tempdir().unwrap();
        let directory = directory(temp.path());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(LAST_NAME), b"report").unwrap();

        let archived = take_pending(temp.path()).unwrap();
        assert!(archived.is_file());
        assert_eq!(fs::read(&archived).unwrap(), b"report");
        assert!(!directory.join(LAST_NAME).exists());
        assert_eq!(take_pending(temp.path()), None);
    }

    #[test]
    fn only_the_newest_reports_are_kept() {
        let temp = tempdir().unwrap();
        let directory = directory(temp.path());
        fs::create_dir_all(&directory).unwrap();
        for index in 0..5 {
            fs::write(directory.join(format!("crash-{index}.log")), b"old").unwrap();
        }
        fs::write(directory.join(LAST_NAME), b"new").unwrap();
        take_pending(temp.path()).unwrap();
        let reports = fs::read_dir(&directory)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        assert_eq!(reports.len(), KEEP_REPORTS);
    }

    #[test]
    fn an_oversized_report_is_cut_on_a_character_boundary() {
        let mut report = "念".repeat(MAX_REPORT_BYTES);
        truncate(&mut report);
        assert!(report.len() <= MAX_REPORT_BYTES + 64);
        assert!(report.ends_with("[report truncated]\n"));
    }
}
