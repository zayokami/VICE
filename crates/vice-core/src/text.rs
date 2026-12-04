use crate::{
    Project,
    problem::{problem, problem_with},
    project::is_link,
};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Seek, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

#[cfg(windows)]
#[path = "text/windows.rs"]
pub(crate) mod platform;
#[cfg(unix)]
#[path = "text/unix.rs"]
pub(crate) mod platform;

const MAX_BYTES: usize = 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

/// An editor buffer with LF newlines and its original UTF-8 signature removed.
/// Only a successful save advances the on-disk baseline.
#[derive(Clone, Debug)]
pub struct TextDocument {
    pub relative: PathBuf,
    pub text: String,
    project_id: Uuid,
    root: PathBuf,
    opened_relative: PathBuf,
    baseline: Vec<u8>,
    crlf: bool,
}

fn invalid(code: &'static str, message: &'static str) -> io::Error {
    problem(io::ErrorKind::InvalidData, code, message)
}

fn too_large() -> io::Error {
    invalid(
        "core.text_too_large",
        "The file exceeds the 1 MiB text editing limit.",
    )
}

pub(crate) fn regular_metadata(file: &File) -> io::Result<Metadata> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(invalid(
            "core.not_regular_file",
            "Only regular files inside the project can be opened.",
        ));
    }
    Ok(metadata)
}

fn read_bytes(file: &mut File) -> io::Result<Vec<u8>> {
    let metadata = regular_metadata(file)?;
    if metadata.len() > MAX_BYTES as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn editor_text(text: &str) -> io::Result<(String, bool)> {
    if text.len() > MAX_BYTES {
        return Err(too_large());
    }
    let mut lf = false;
    let mut crlf = false;
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\r' if bytes.next() == Some(b'\n') => crlf = true,
            b'\r' => {
                return Err(invalid(
                    "core.lone_cr",
                    "This file contains a lone CR. Editing would change its line endings.",
                ));
            }
            b'\n' => lf = true,
            b'\t' => (),
            0..=31 | 127 => {
                return Err(invalid(
                    "core.control_bytes",
                    "The file contains binary control bytes.",
                ));
            }
            _ => (),
        }
    }
    if lf && crlf {
        return Err(invalid(
            "core.mixed_endings",
            "This file has mixed LF and CRLF line endings. Editing would change them.",
        ));
    }
    Ok((
        if crlf {
            text.replace("\r\n", "\n")
        } else {
            text.to_owned()
        },
        crlf,
    ))
}

impl TextDocument {
    /// Moves an open document to a renamed project-relative path without
    /// changing its text or baseline.
    pub fn retarget(&mut self, relative: std::path::PathBuf) {
        self.relative = relative.clone();
        self.opened_relative = relative;
    }

    /// Whether the file on disk uses CRLF line endings.
    pub fn crlf(&self) -> bool {
        self.crlf
    }

    /// Choose the line ending used the next time this document is saved.
    pub fn set_crlf(&mut self, crlf: bool) {
        self.crlf = crlf;
    }

    /// Whether the file on disk starts with a UTF-8 byte order mark.
    pub fn has_bom(&self) -> bool {
        self.baseline.starts_with(BOM)
    }

    fn encode(&self, text: &str) -> io::Result<(String, Vec<u8>)> {
        let (text, _) = editor_text(text)?;
        let bom = self.baseline.starts_with(BOM);
        if !bom && text.as_bytes().starts_with(BOM) {
            return Err(invalid(
                "core.leading_bom",
                "Cannot save a leading U+FEFF in a file without a BOM. It would be read as a BOM.",
            ));
        }
        let mut bytes = Vec::new();
        if bom {
            bytes.extend_from_slice(BOM);
        }
        if self.crlf {
            bytes.extend_from_slice(text.replace('\n', "\r\n").as_bytes());
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        if bytes.len() > MAX_BYTES {
            return Err(too_large());
        }
        Ok((text, bytes))
    }
}

fn write_bytes(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.rewind()?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

impl Project {
    pub(crate) fn open_asset_reader(&self, relative: &Path) -> io::Result<(PathBuf, File)> {
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(problem(
                io::ErrorKind::InvalidInput,
                "core.relative_path",
                "Choose a file path relative to the project folder.",
            ));
        }
        let root = self.text_root()?;
        let file = platform::open(&root, relative, false)?;
        Ok((root, file))
    }

    /// Opens at most 1 MiB of ordinary UTF-8 text. A file without line endings
    /// uses LF for newly inserted lines.
    pub fn open_text(&self, relative: &Path) -> io::Result<TextDocument> {
        let (root, mut file) = self.open_asset_reader(relative)?;
        let baseline = read_bytes(&mut file)?;
        let source = std::str::from_utf8(baseline.strip_prefix(BOM).unwrap_or(&baseline))
            .map_err(|_| invalid("core.not_utf8", "The file is not valid UTF-8 text."))?;
        let (text, crlf) = editor_text(source)?;
        Ok(TextDocument {
            relative: relative.to_owned(),
            text,
            project_id: self.id,
            root,
            opened_relative: relative.to_owned(),
            baseline,
            crlf,
        })
    }

    /// Compares disk bytes and writes through the same handle to preserve ACLs.
    /// Windows denies competing writes/deletes; Unix file locks are advisory.
    /// An I/O error triggers best-effort rollback. A crash may leave a partial write.
    /// Only a successful save changes the buffer and baseline.
    pub fn save_text(&self, document: &mut TextDocument, text: &str) -> io::Result<()> {
        if self.id != document.project_id
            || self.text_root()? != document.root
            || document.relative != document.opened_relative
        {
            return Err(problem(
                io::ErrorKind::InvalidInput,
                "core.document_retargeted",
                "The document's project or relative path has changed.",
            ));
        }
        let (text, bytes) = document.encode(text)?;
        let mut file =
            platform::open(&document.root, &document.opened_relative, true).map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    problem(
                        e.kind(),
                        "core.save_missing",
                        "Cannot save the file because it was deleted or moved.",
                    )
                } else {
                    e
                }
            })?;
        #[cfg(unix)]
        let opened_identity = {
            use std::os::unix::fs::MetadataExt;
            let metadata = regular_metadata(&file)?;
            (metadata.dev(), metadata.ino())
        };
        let current = read_bytes(&mut file)?;
        if current != document.baseline {
            return Err(problem(
                io::ErrorKind::Other,
                "core.changed_on_disk",
                "The file has changed on disk. Copy your edits somewhere safe before closing this draft, then reopen the file and merge your changes.",
            ));
        }
        if bytes != current {
            platform::check_writable(&file)?;
            if let Err(write_error) = write_bytes(&mut file, &bytes) {
                if let Err(restore_error) = write_bytes(&mut file, &current) {
                    return Err(problem_with(
                        io::ErrorKind::Other,
                        "core.restore_failed",
                        format!(
                            "Writing failed ({}). Restoring the original file also failed ({}). Copy your edits somewhere safe and check the file on disk.",
                            write_error.kind(),
                            restore_error.kind(),
                        ),
                        vec![
                            ("write", write_error.kind().to_string()),
                            ("restore", restore_error.kind().to_string()),
                        ],
                    ));
                }
                return Err(write_error);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let path = document.root.join(&document.opened_relative);
            let still_ours = std::fs::metadata(&path)
                .map(|metadata| (metadata.dev(), metadata.ino()) == opened_identity)
                .unwrap_or(false);
            if !still_ours {
                return Err(problem(
                    io::ErrorKind::Other,
                    "core.changed_on_disk",
                    "The file has changed on disk. Copy your edits somewhere safe before closing this draft, then reopen the file and merge your changes.",
                ));
            }
        }
        document.baseline = bytes;
        document.text = text;
        Ok(())
    }

    pub(crate) fn text_root(&self) -> io::Result<PathBuf> {
        if self.root.as_os_str().is_empty() {
            std::env::current_dir()
        } else {
            std::path::absolute(&self.root)
        }
    }
}
