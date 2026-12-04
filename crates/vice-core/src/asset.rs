use crate::{Project, problem::problem, text::regular_metadata};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

/// Bytes read from part of a project file, with the file's length at the time.
#[derive(Debug)]
pub struct AssetRange {
    pub bytes: Vec<u8>,
    /// The whole file's length when this range was read.
    pub len: u64,
}

impl Project {
    /// Copies a project file to `destination` without overwriting an existing
    /// file. The bytes go through a synced temporary file in the destination
    /// folder and are moved into place with a no-clobber rename.
    pub fn export_asset(&self, relative: &Path, destination: &Path) -> io::Result<u64> {
        let (_, file) = self.open_asset_reader(relative)?;
        #[cfg(unix)]
        let opened_identity = {
            use std::os::unix::fs::MetadataExt;
            let metadata = regular_metadata(&file)?;
            (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            )
        };
        let len = regular_metadata(&file)?.len();
        let parent = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut out = tempfile::NamedTempFile::new_in(parent)?;
        let copied = io::copy(&mut file.take(len), &mut out)?;
        if copied != len {
            return Err(problem(
                io::ErrorKind::InvalidData,
                "core.asset_changed",
                "The asset changed while exporting.",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let (_, current) = self.open_asset_reader(relative)?;
            let metadata = regular_metadata(&current)?;
            if (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ) != opened_identity
            {
                return Err(problem(
                    io::ErrorKind::InvalidData,
                    "core.asset_changed",
                    "The asset changed while exporting.",
                ));
            }
        }
        out.as_file().sync_all()?;
        out.persist_noclobber(destination)
            .map_err(|error| error.error)?;
        Ok(copied)
    }

    /// Reads up to `max` bytes of a regular project file starting at `offset`,
    /// through the same checks as hashing. A range past the end comes back empty.
    pub fn read_asset_range(
        &self,
        relative: &Path,
        offset: u64,
        max: usize,
    ) -> io::Result<AssetRange> {
        let (_, mut file) = self.open_asset_reader(relative)?;
        let len = regular_metadata(&file)?.len();
        let start = offset.min(len);
        file.seek(SeekFrom::Start(start))?;
        let available = usize::try_from(len - start).unwrap_or(usize::MAX);
        let mut bytes = Vec::with_capacity(max.min(available));
        file.take(max as u64).read_to_end(&mut bytes)?;
        Ok(AssetRange { bytes, len })
    }

    /// Hashes the raw bytes of a regular project file, returning lowercase hex.
    /// Cancellation returns `Interrupted`. Windows denies competing writes and deletes.
    /// Unix checks identity and timestamps at completion, subject to filesystem precision.
    pub fn asset_sha256(
        &self,
        relative: &Path,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<String> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let check_cancelled = || {
            if cancelled() {
                Err(problem(
                    io::ErrorKind::Interrupted,
                    "core.hash_cancelled",
                    "Hashing cancelled.",
                ))
            } else {
                Ok(())
            }
        };
        check_cancelled()?;
        let (_, mut file) = self.open_asset_reader(relative)?;
        let before = regular_metadata(&file)?;

        let changed = || {
            problem(
                io::ErrorKind::InvalidData,
                "core.asset_changed",
                "The asset changed while hashing.",
            )
        };
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut total = 0u64;
        loop {
            check_cancelled()?;
            let count = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            total += count as u64;
            if total > before.len() {
                return Err(changed());
            }
            hash.update(&buffer[..count]);
        }

        check_cancelled()?;
        // Unix writers can ignore the advisory lock or replace a parent directory.
        #[cfg(unix)]
        let (_, current_file) = self.open_asset_reader(relative).map_err(|_| changed())?;
        #[cfg(unix)]
        let after = regular_metadata(&current_file)?;
        #[cfg(unix)]
        if before.dev() != after.dev()
            || before.ino() != after.ino()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
        {
            return Err(changed());
        }
        #[cfg(windows)]
        let after = file.metadata()?;
        if before.len() != total
            || after.len() != total
            || before.modified()? != after.modified()?
        {
            return Err(changed());
        }
        let mut hex = String::with_capacity(64);
        for byte in hash.finalize() {
            write!(hex, "{byte:02x}").expect("writing to a String is infallible");
        }
        Ok(hex)
    }
}
