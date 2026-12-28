//! Reads OpenIV `.oiv` packages without extracting them.
//!
//! An `.oiv` is a ZIP with an `assembly.xml` manifest. Only declarative file
//! operations inside the project are accepted; script-like or archive-targeted
//! operations are refused until they can be validated safely.

use crate::scheduler::CancelToken;
use roxmltree::{Document, ParsingOptions};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read as _, Seek as _, SeekFrom, Write},
    path::{Path, PathBuf},
};
use vice_core::Game;
use zip::ZipArchive;

pub(crate) const MAX_OIV_ENTRIES: usize = 8_192;
pub(crate) const MAX_OIV_OPERATIONS: usize = 4_096;
pub(crate) const MAX_OIV_XML_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_OIV_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(crate) const MAX_OIV_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OivTarget {
    GtaIv,
    GtaV,
    Rdr,
    Rdr2,
    MaxPayne3,
}

impl OivTarget {
    fn parse(raw: &str) -> Option<Self> {
        let normalized: String = raw
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "gtaiv" | "iv" | "gta4" | "eflc" => Some(Self::GtaIv),
            "five" | "gtav" | "gta5" => Some(Self::GtaV),
            "rdr" | "rdr1" | "reddeadredemption" => Some(Self::Rdr),
            "rdr2" | "reddeadredemption2" => Some(Self::Rdr2),
            "mp3" | "maxpayne3" => Some(Self::MaxPayne3),
            _ => None,
        }
    }

    pub(crate) fn matches(self, game: Game) -> bool {
        match self {
            Self::GtaIv => game == Game::GtaIv,
            Self::GtaV => matches!(game, Game::GtaVLegacy | Game::GtaVEnhanced),
            Self::Rdr => game == Game::Rdr,
            Self::Rdr2 => game == Game::Rdr2,
            Self::MaxPayne3 => game == Game::MaxPayne3,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::GtaIv => "GTA IV",
            Self::GtaV => "GTA V",
            Self::Rdr => "Red Dead Redemption",
            Self::Rdr2 => "Red Dead Redemption 2",
            Self::MaxPayne3 => "Max Payne 3",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OivOperationKind {
    Add,
    Replace,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OivSource {
    pub(crate) entry_index: usize,
    pub(crate) entry_name: String,
    pub(crate) size: u64,
    pub(crate) crc32: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct OivOperation {
    pub(crate) kind: OivOperationKind,
    /// Normalized project-relative destination with `/` separators.
    pub(crate) destination: String,
    pub(crate) source: Option<OivSource>,
}

impl OivOperation {
    pub(crate) fn destination_path(&self) -> PathBuf {
        self.destination.split('/').collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OivMetadata {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) author: String,
    pub(crate) description: String,
}

#[derive(Clone, Debug)]
pub(crate) struct OivPackage {
    pub(crate) path: PathBuf,
    pub(crate) file_name: String,
    pub(crate) sha256: String,
    pub(crate) target: OivTarget,
    pub(crate) metadata: OivMetadata,
    pub(crate) operations: Vec<OivOperation>,
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| format!("could not open package: {error}"))?;
    sha256_reader(&mut file)
}

fn sha256_reader(reader: &mut impl std::io::Read) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| format!("could not read package: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(crate) fn read_package(path: &Path) -> Result<OivPackage, String> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "the package path has no file name".to_owned())?;
    let mut file = File::open(path).map_err(|error| format!("could not open package: {error}"))?;
    let sha256 = sha256_reader(&mut file)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|error| format!("could not read package: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("not a valid .oiv archive: {error}"))?;
    if archive.len() > MAX_OIV_ENTRIES {
        return Err("the package has too many files".to_owned());
    }
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut assembly_index = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_data(index)
            .map_err(|error| format!("could not read package entry: {error}"))?;
        if entry.is_symlink() {
            return Err("the package contains a symbolic link".to_owned());
        }
        let name = entry
            .name()
            .map_err(|error| format!("could not read package entry name: {error}"))?;
        let normalized = name.replace('\\', "/");
        if normalized.is_empty() || normalized.starts_with('/') {
            return Err("the package contains an invalid entry name".to_owned());
        }
        if entry.encrypted() {
            return Err(if normalized.eq_ignore_ascii_case("assembly.xml") {
                "the package assembly.xml is encrypted".to_owned()
            } else {
                "the package contains an encrypted entry".to_owned()
            });
        }
        if normalized.eq_ignore_ascii_case("assembly.xml") && entry.is_file() {
            if assembly_index.is_some() {
                return Err("the package contains more than one assembly.xml".to_owned());
            }
            assembly_index = Some(index);
        }
        let key = normalized.to_ascii_lowercase();
        if names.insert(key, index).is_some() {
            return Err(format!("the package contains duplicate entry: {name}"));
        }
    }
    let assembly_index =
        assembly_index.ok_or_else(|| "the package has no assembly.xml".to_owned())?;
    let xml = {
        let mut entry = archive
            .by_index(assembly_index)
            .map_err(|error| format!("could not read assembly.xml: {error}"))?;
        if entry.encrypted() {
            return Err("the package assembly.xml is encrypted".to_owned());
        }
        if entry.size() > MAX_OIV_XML_BYTES {
            return Err("the package assembly.xml is too large".to_owned());
        }
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_OIV_XML_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("could not read assembly.xml: {error}"))?;
        if bytes.len() as u64 > MAX_OIV_XML_BYTES {
            return Err("the package assembly.xml is too large".to_owned());
        }
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        String::from_utf8(bytes.to_vec())
            .map_err(|_| "the package assembly.xml is not valid UTF-8".to_owned())?
    };
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 100_000,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(&xml, options)
        .map_err(|error| format!("invalid assembly.xml: {error}"))?;
    let root = document.root_element();
    if root.tag_name().name() != "package" {
        return Err("assembly.xml does not start with <package>".to_owned());
    }

    let version = root
        .attribute("version")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "assembly.xml is missing the package version".to_owned())?;
    let major = version
        .split('.')
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| format!("unsupported package version: {version}"))?;
    if !(1..=4).contains(&major) {
        return Err(format!("unsupported package version: {version}"));
    }
    let target_raw = root
        .attribute("target")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "assembly.xml is missing the package target".to_owned())?;
    let target = OivTarget::parse(target_raw)
        .ok_or_else(|| format!("unsupported package target: {target_raw}"))?;

    let mut metadata = OivMetadata::default();
    let mut operations = Vec::new();
    let mut destinations: HashMap<String, ()> = HashMap::new();
    let mut total_bytes = 0u64;
    for child in root.children().filter(|node| node.is_element()) {
        match child.tag_name().name() {
            "metadata" => {
                for field in child.children().filter(|node| node.is_element()) {
                    let value = field.text().unwrap_or_default().trim();
                    if value.is_empty() {
                        continue;
                    }
                    let value = value.chars().take(512).collect::<String>();
                    match field.tag_name().name() {
                        "name" => metadata.name = value,
                        "version" => metadata.version = value,
                        "author" => metadata.author = value,
                        "description" => metadata.description = value,
                        _ => {}
                    }
                }
            }
            "content" => {
                for node in child.children().filter(|node| node.is_element()) {
                    if node.children().any(|child| child.is_element()) {
                        return Err(format!(
                            "unsupported package operation <{}>",
                            node.tag_name().name()
                        ));
                    }
                    let tag = node.tag_name().name().to_ascii_lowercase();
                    let kind = match tag.as_str() {
                        "add" => OivOperationKind::Add,
                        "replace" => OivOperationKind::Replace,
                        "delete" => OivOperationKind::Delete,
                        _ => return Err(format!("unsupported package operation <{tag}>")),
                    };
                    let destination = node
                        .attribute("destination")
                        .ok_or_else(|| format!("<{tag}> is missing destination"))?;
                    let destination = normalize_destination(destination)?;
                    let key = destination.to_ascii_lowercase();
                    if destinations.insert(key, ()).is_some() {
                        return Err(format!("duplicate destination in package: {destination}"));
                    }
                    let source = if kind == OivOperationKind::Delete {
                        None
                    } else {
                        let raw = node
                            .attribute("source")
                            .ok_or_else(|| format!("<{tag}> is missing source"))?;
                        let source_name = normalize_source(raw)?;
                        let index = *names
                            .get(&source_name.to_ascii_lowercase())
                            .ok_or_else(|| format!("package is missing source file: {raw}"))?;
                        let entry = archive
                            .by_index_data(index)
                            .map_err(|error| format!("could not read package entry: {error}"))?;
                        if !entry.is_file() {
                            return Err(format!("package source is not a file: {raw}"));
                        }
                        if entry.encrypted() {
                            return Err(format!("package source is encrypted: {raw}"));
                        }
                        let size = entry.size();
                        if size > MAX_OIV_FILE_BYTES {
                            return Err(format!("package source is too large: {raw}"));
                        }
                        total_bytes = total_bytes
                            .checked_add(size)
                            .filter(|total| *total <= MAX_OIV_TOTAL_BYTES)
                            .ok_or_else(|| "the package is too large to install".to_owned())?;
                        let entry_name = entry
                            .name()
                            .map_err(|error| format!("could not read package entry name: {error}"))?
                            .replace('\\', "/");
                        Some(OivSource {
                            entry_index: index,
                            entry_name,
                            size,
                            crc32: entry.crc32(),
                        })
                    };
                    operations.push(OivOperation {
                        kind,
                        destination,
                        source,
                    });
                    if operations.len() > MAX_OIV_OPERATIONS {
                        return Err("the package has too many operations".to_owned());
                    }
                }
            }
            other => {
                return Err(format!("unsupported package element <{other}>"));
            }
        }
    }
    if operations.is_empty() {
        return Err("the package contains no operations".to_owned());
    }
    if metadata.name.is_empty() {
        metadata.name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name.clone());
    }
    Ok(OivPackage {
        path: path.to_owned(),
        file_name,
        sha256,
        target,
        metadata,
        operations,
    })
}

/// Reads one packaged source file into `writer`, enforcing its recorded size
/// and returning its SHA-256.
pub(crate) fn extract_source(
    package: &OivPackage,
    source: &OivSource,
    writer: &mut impl Write,
    cancel: &CancelToken,
) -> Result<String, String> {
    let file =
        File::open(&package.path).map_err(|error| format!("could not open package: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("not a valid .oiv archive: {error}"))?;
    let mut entry = archive
        .by_index(source.entry_index)
        .map_err(|error| format!("could not read package entry: {error}"))?;
    if entry.is_symlink() || !entry.is_file() {
        return Err(format!(
            "package source is not a file: {}",
            source.entry_name
        ));
    }
    let entry_name = entry
        .name()
        .map_err(|error| format!("could not read package entry name: {error}"))?
        .replace('\\', "/");
    if entry_name != source.entry_name {
        return Err("the package changed while installing".to_owned());
    }
    if entry.encrypted() {
        return Err(format!(
            "package source is encrypted: {}",
            source.entry_name
        ));
    }
    if entry.size() != source.size || entry.crc32() != source.crc32 {
        return Err("the package changed while installing".to_owned());
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err("cancelled".to_owned());
        }
        let read = entry
            .read(&mut buffer)
            .map_err(|error| format!("could not read package entry: {error}"))?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if written > source.size {
            return Err("the package entry is larger than declared".to_owned());
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|error| format!("could not write staged file: {error}"))?;
        hasher.update(&buffer[..read]);
    }
    if written != source.size {
        return Err("the package entry is incomplete".to_owned());
    }
    Ok(hex(&hasher.finalize()))
}

fn normalize_source(raw: &str) -> Result<String, String> {
    let value = raw.replace('\\', "/");
    let trimmed = value.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err("package source path is empty".to_owned());
    }
    if value.starts_with('/')
        || trimmed
            .split('/')
            .next()
            .is_some_and(|part| part.contains(':'))
    {
        return Err(format!("package source path is invalid: {raw}"));
    }
    if trimmed
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!("package source path is invalid: {raw}"));
    }
    Ok(trimmed.to_owned())
}

fn normalize_destination(raw: &str) -> Result<String, String> {
    let value = raw.trim().replace('\\', "/");
    if value.is_empty() {
        return Err("package destination is empty".to_owned());
    }
    if value.starts_with('/') {
        return Err(format!("package destination must be relative: {raw}"));
    }
    let mut parts = Vec::new();
    for part in value.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("package destination is invalid: {raw}"));
        }
        if part
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err(format!("package destination is invalid: {raw}"));
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Err(format!("package destination is invalid: {raw}"));
        }
        let base = part
            .split('.')
            .next()
            .unwrap_or(part)
            .trim()
            .to_ascii_uppercase();
        let reserved = matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|port| {
                (port.len() == 1 && port.as_bytes()[0].is_ascii_digit())
                    || matches!(port, "¹" | "²" | "³")
            });
        if reserved {
            return Err(format!("package destination uses a reserved name: {raw}"));
        }
        if !vice_core::is_valid_entry_name(std::ffi::OsStr::new(part)) {
            return Err(format!("package destination is invalid: {raw}"));
        }
        parts.push(part);
    }
    let result = parts.join("/");
    if result.len() > 1024 {
        return Err("package destination is too long".to_owned());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package_zip(files: &[(&str, &[u8])], assembly: &str) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.start_file("assembly.xml", options).unwrap();
        writer.write_all(assembly.as_bytes()).unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn temp_package(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("example.oiv");
        std::fs::write(&path, bytes).unwrap();
        (directory, path)
    }

    fn valid_assembly() -> String {
        r#"<?xml version="1.0" encoding="utf-8"?>
<package version="4.0" id="{123}" target="GTAIV">
  <metadata>
    <name>Harbor Mod</name>
    <version>1.2</version>
    <author>tester</author>
    <description>Demo package</description>
  </metadata>
  <content>
    <add source="content/new.dat" destination="common/new.dat"/>
    <replace source="content/replaced.bin" destination="common/data/replaced.bin"/>
    <delete destination="common/old.bin"/>
  </content>
</package>"#
            .to_owned()
    }

    #[test]
    fn reads_metadata_and_operations() {
        let bytes = package_zip(
            &[
                ("content/new.dat", b"hello"),
                ("content/replaced.bin", b"new bytes"),
            ],
            &valid_assembly(),
        );
        let (_directory, path) = temp_package(&bytes);
        let package = read_package(&path).unwrap();
        assert_eq!(package.target, OivTarget::GtaIv);
        assert_eq!(package.metadata.name, "Harbor Mod");
        assert_eq!(package.metadata.version, "1.2");
        assert_eq!(package.metadata.author, "tester");
        assert_eq!(package.metadata.description, "Demo package");
        assert_eq!(package.operations.len(), 3);
        assert_eq!(package.operations[0].kind, OivOperationKind::Add);
        assert_eq!(package.operations[0].destination, "common/new.dat");
        assert_eq!(package.operations[0].source.as_ref().unwrap().size, 5);
        assert_eq!(package.operations[1].kind, OivOperationKind::Replace);
        assert_eq!(package.operations[2].kind, OivOperationKind::Delete);
        assert_eq!(package.file_name, "example.oiv");
    }

    #[test]
    fn source_lookup_is_case_insensitive_and_operation_kinds_work() {
        let assembly = r#"<package version="4.0" target="Five"><content>
            <add source="Content\New.DAT" destination="common\new.dat"/>
        </content></package>"#;
        let bytes = package_zip(&[("content/new.dat", b"hello")], assembly);
        let (_directory, path) = temp_package(&bytes);
        let package = read_package(&path).unwrap();
        assert_eq!(package.target, OivTarget::GtaV);
        assert_eq!(package.operations[0].destination, "common/new.dat");
    }

    #[test]
    fn rejects_unsafe_or_unsupported_packages() {
        let cases = [
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="../escape"/>
                </content></package>"#,
                "destination is invalid",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/CON"/>
                </content></package>"#,
                "reserved name",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/CONIN$"/>
                </content></package>"#,
                "reserved name",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/COM0"/>
                </content></package>"#,
                "reserved name",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/LPT¹"/>
                </content></package>"#,
                "reserved name",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/a."/>
                </content></package>"#,
                "destination is invalid",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="missing" destination="common/a"/>
                </content></package>"#,
                "missing source file",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <script destination="x"/>
                </content></package>"#,
                "unsupported package operation",
            ),
            (
                r#"<package version="9.0" target="Five"><content>
                    <add source="a" destination="common/a"/>
                </content></package>"#,
                "unsupported package version",
            ),
            (
                r#"<package version="4.0" target="Unknown"><content>
                    <add source="a" destination="common/a"/>
                </content></package>"#,
                "unsupported package target",
            ),
            (
                r#"<package version="4.0" target="Five"><content>
                    <add source="a" destination="common/a"/>
                    <replace source="a" destination="COMMON/A"/>
                </content></package>"#,
                "duplicate destination",
            ),
            (
                r#"<!DOCTYPE package [<!ENTITY x "y">]>
                <package version="4.0" target="Five"><content>
                    <add source="a" destination="common/a"/>
                </content></package>"#,
                "invalid assembly.xml",
            ),
        ];
        for (assembly, expected) in cases {
            let bytes = package_zip(&[("a", b"content")], assembly);
            let (_directory, path) = temp_package(&bytes);
            let error = read_package(&path).unwrap_err();
            assert!(
                error.contains(expected),
                "expected {expected:?}, got {error:?}"
            );
        }
    }

    #[test]
    fn extracts_sources_with_a_digest() {
        let bytes = package_zip(
            &[
                ("content/new.dat", b"payload"),
                ("content/replaced.bin", b"old"),
            ],
            &valid_assembly(),
        );
        let (_directory, path) = temp_package(&bytes);
        let package = read_package(&path).unwrap();
        let source = package.operations[0].source.as_ref().unwrap();
        let mut out = Vec::new();
        let digest = extract_source(&package, source, &mut out, &CancelToken::default()).unwrap();
        assert_eq!(out, b"payload");
        assert_eq!(digest, hex(&Sha256::digest(b"payload")));
    }

    #[test]
    fn extraction_refuses_an_archive_swapped_after_parsing() {
        let assembly = r#"<package version="4.0" target="Five"><content>
            <add source="content/source.dat" destination="common/a.dat"/>
        </content></package>"#;
        let original = package_zip(&[("content/source.dat", b"payload")], assembly);
        let (_directory, path) = temp_package(&original);
        let package = read_package(&path).unwrap();
        let source = package.operations[0].source.as_ref().unwrap();
        let replacement = package_zip(&[("content/other.dat", b"payload")], assembly);
        std::fs::write(&path, replacement).unwrap();
        let error =
            extract_source(&package, source, &mut Vec::new(), &CancelToken::default()).unwrap_err();
        assert!(error.contains("changed while installing"), "{error}");
    }
}
