//! Read-only RPF7 parsing for GTA V archives whose table of contents is not
//! encrypted (NONE/OPEN). Entry data is not read here; the browser only needs
//! names, sizes, and offsets.

use gpui_kit::{FocusHandle, UniformListScrollHandle};
use std::path::PathBuf;
use vice_core::resource_size_from_flags;

pub const RPF7_MAGIC: u32 = 0x5250_4637;
const DIRECTORY_TAG: u32 = 0x7FFF_FF00;
const ENCRYPTION_NONE: u32 = 0;
const ENCRYPTION_OPEN: u32 = 0x4E45_504F;
/// Caps for malformed tables; real archives stay far below these.
const MAX_ENTRIES: u32 = 1_000_000;
const MAX_NAMES: u32 = 64 * 1024 * 1024;
/// The header, entries, and names blob a browser reads at once.
pub const MAX_TOC_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpfHeader {
    pub version: u32,
    pub entries: u32,
    pub names_length: u32,
    pub encryption: u32,
}

#[derive(Debug)]
pub enum RpfError {
    NotRpf7,
    Incomplete,
    Encrypted(u32),
    Unsupported(u32),
    Malformed(&'static str),
}

impl std::fmt::Display for RpfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRpf7 => f.write_str("not an RPF archive"),
            Self::Incomplete => f.write_str("the table of contents is incomplete"),
            Self::Encrypted(encryption) => {
                write!(
                    f,
                    "encrypted table of contents ({})",
                    encryption_name(*encryption)
                )
            }
            Self::Unsupported(version) => write!(f, "unsupported RPF version 0x{version:08X}"),
            Self::Malformed(reason) => f.write_str(reason),
        }
    }
}

pub fn parse_header(head: &[u8]) -> Option<RpfHeader> {
    if head.len() < 16 {
        return None;
    }
    let version = u32::from_le_bytes(head[..4].try_into().ok()?);
    if !(0x5250_4630..=0x5250_4639).contains(&version) {
        return None;
    }
    Some(RpfHeader {
        version,
        entries: u32_at(head, 4),
        names_length: u32_at(head, 8),
        encryption: u32_at(head, 12),
    })
}

pub fn encryption_name(encryption: u32) -> &'static str {
    match encryption {
        ENCRYPTION_NONE => "None",
        ENCRYPTION_OPEN => "OPEN",
        0x0FFF_FFF9 => "AES",
        0x0FEF_FFFF => "NG",
        _ => "Unknown",
    }
}

pub fn is_readable(header: &RpfHeader) -> bool {
    header.version == RPF7_MAGIC && matches!(header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN)
}

pub struct RpfArchive {
    pub header: RpfHeader,
    pub entries: Vec<RpfEntry>,
}

pub struct RpfEntry {
    pub name: String,
    pub parent: Option<usize>,
    pub kind: RpfEntryKind,
}

#[derive(Clone, Copy, Debug)]
pub enum RpfEntryKind {
    Directory {
        first: usize,
        count: usize,
    },
    Binary {
        packed_size: u32,
        unpacked_size: u32,
        /// Archive block offset, ready for extraction.
        #[allow(dead_code)]
        offset: u32,
        encrypted: bool,
    },
    Resource {
        packed_size: u32,
        size: u32,
        /// Archive block offset, ready for extraction.
        #[allow(dead_code)]
        offset: u32,
        system_flags: u32,
        graphics_flags: u32,
    },
}

impl RpfEntry {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, RpfEntryKind::Directory { .. })
    }

    pub fn size(&self) -> Option<u32> {
        match self.kind {
            RpfEntryKind::Directory { .. } => None,
            RpfEntryKind::Binary {
                packed_size,
                unpacked_size,
                ..
            } => Some(if packed_size == 0 {
                unpacked_size
            } else {
                packed_size
            }),
            RpfEntryKind::Resource {
                packed_size, size, ..
            } => Some(if packed_size == 0 { size } else { packed_size }),
        }
    }

    pub fn unpacked_size(&self) -> Option<u32> {
        match self.kind {
            RpfEntryKind::Directory { .. } => None,
            RpfEntryKind::Binary { unpacked_size, .. } => Some(unpacked_size),
            RpfEntryKind::Resource { size, .. } => Some(size),
        }
    }
}

/// Parses the header, entries, and names blob. `toc` may contain trailing
/// bytes; only the declared table of contents is read.
pub fn parse(toc: &[u8]) -> Result<RpfArchive, RpfError> {
    let header = parse_header(toc).ok_or(RpfError::NotRpf7)?;
    if header.version != RPF7_MAGIC {
        return Err(RpfError::Unsupported(header.version));
    }
    if !matches!(header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err(RpfError::Encrypted(header.encryption));
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES || header.names_length > MAX_NAMES {
        return Err(RpfError::Malformed("the table of contents is too large"));
    }
    let entries_len = header.entries as usize * 16;
    let names_start = 16usize
        .checked_add(entries_len)
        .ok_or(RpfError::Incomplete)?;
    let names_end = names_start
        .checked_add(header.names_length as usize)
        .ok_or(RpfError::Incomplete)?;
    let entries_data = toc.get(16..names_start).ok_or(RpfError::Incomplete)?;
    let names = toc
        .get(names_start..names_end)
        .ok_or(RpfError::Incomplete)?;
    let mut entries = Vec::with_capacity(header.entries as usize);
    for index in 0..header.entries as usize {
        let raw = &entries_data[index * 16..index * 16 + 16];
        let second = u32_at(raw, 4);
        let name_offset;
        let kind = if second == DIRECTORY_TAG {
            name_offset = u32_at(raw, 0) as usize;
            let first = u32_at(raw, 8) as usize;
            let count = u32_at(raw, 12) as usize;
            RpfEntryKind::Directory { first, count }
        } else if second & 0x8000_0000 == 0 {
            let packed = u64_at(raw, 0);
            name_offset = (packed & 0xFFFF) as usize;
            let packed_size = ((packed >> 16) & 0x00FF_FFFF) as u32;
            let offset = ((packed >> 40) & 0x00FF_FFFF) as u32;
            let unpacked_size = u32_at(raw, 8);
            let encryption = u32_at(raw, 12);
            if encryption > 1 {
                return Err(RpfError::Malformed(
                    "a binary entry has an invalid encryption type",
                ));
            }
            RpfEntryKind::Binary {
                packed_size,
                unpacked_size,
                offset,
                encrypted: encryption == 1,
            }
        } else {
            name_offset = u16_at(raw, 0) as usize;
            let packed_size = raw[2] as u32 | (raw[3] as u32) << 8 | (raw[4] as u32) << 16;
            let offset = (raw[5] as u32 | (raw[6] as u32) << 8 | (raw[7] as u32) << 16) & 0x7F_FFFF;
            let system_flags = u32_at(raw, 8);
            let graphics_flags = u32_at(raw, 12);
            let size = resource_size_from_flags(system_flags)
                .saturating_add(resource_size_from_flags(graphics_flags))
                .min(u32::MAX as u64) as u32;
            RpfEntryKind::Resource {
                packed_size,
                size,
                offset,
                system_flags,
                graphics_flags,
            }
        };
        entries.push(RpfEntry {
            name: name_at(names, name_offset)?,
            parent: None,
            kind,
        });
    }
    if !entries[0].is_dir() {
        return Err(RpfError::Malformed("the root entry is not a directory"));
    }
    let mut visited = vec![false; entries.len()];
    let mut stack = vec![0usize];
    while let Some(directory) = stack.pop() {
        if visited[directory] {
            return Err(RpfError::Malformed("the directory tree contains a cycle"));
        }
        visited[directory] = true;
        let RpfEntryKind::Directory { first, count } = entries[directory].kind else {
            return Err(RpfError::Malformed("a directory range points at a file"));
        };
        let end = first
            .checked_add(count)
            .filter(|end| *end <= entries.len())
            .ok_or(RpfError::Malformed("a directory range is out of bounds"))?;
        for (child, entry) in entries.iter_mut().enumerate().take(end).skip(first) {
            entry.parent = Some(directory);
            if entry.is_dir() {
                stack.push(child);
            }
        }
    }
    Ok(RpfArchive { header, entries })
}

fn name_at(names: &[u8], offset: usize) -> Result<String, RpfError> {
    let tail = names
        .get(offset..)
        .ok_or(RpfError::Malformed("a name offset is out of bounds"))?;
    let end = tail
        .iter()
        .take(256)
        .position(|byte| *byte == 0)
        .ok_or(RpfError::Malformed("a name is not terminated"))?;
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

/// The open archive surface. `archive` and `error` are both empty while the
/// table of contents is read.
pub struct RpfSurface {
    pub id: u64,
    pub path: PathBuf,
    pub archive: Option<RpfArchive>,
    pub error: Option<String>,
    /// Entry index of the directory being shown.
    pub current: usize,
    /// Child entry indices, folders first then names.
    pub visible: Vec<usize>,
    /// Index into `visible`.
    pub selected: Option<usize>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

/// The children of a directory, folders first and then by name.
pub fn sorted_children(archive: &RpfArchive, directory: usize) -> Vec<usize> {
    let Some(RpfEntryKind::Directory { first, count }) = archive
        .entries
        .get(directory)
        .map(|entry| &entry.kind)
        .copied()
    else {
        return Vec::new();
    };
    let mut children: Vec<usize> = (first..first + count).collect();
    children.sort_by_cached_key(|index| {
        let entry = &archive.entries[*index];
        (!entry.is_dir(), entry.name.to_lowercase())
    });
    children
}

/// The path inside the archive from the root to `directory`, with `/`.
pub fn inner_path(archive: &RpfArchive, directory: usize) -> String {
    let mut parts = Vec::new();
    let mut current = Some(directory);
    while let Some(index) = current {
        let entry = &archive.entries[index];
        if !entry.name.is_empty() {
            parts.push(entry.name.clone());
        }
        current = entry.parent;
    }
    parts.reverse();
    format!("/{}", parts.join("/"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;

    fn put_u16(data: &mut [u8], offset: usize, value: u16) {
        data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(data: &mut [u8], offset: usize, value: u64) {
        data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn sample_rpf() -> Vec<u8> {
        let names = b"\0folder\0hello.txt\0tex.ytd\0inner.bin\0";
        let mut entries = vec![0u8; 5 * 16];
        // 0: root directory with entries 1..4.
        put_u32(&mut entries, 0, 0);
        put_u32(&mut entries, 4, DIRECTORY_TAG);
        put_u32(&mut entries, 8, 1);
        put_u32(&mut entries, 12, 3);
        // 1: folder directory with entry 4.
        put_u32(&mut entries, 16, 1);
        put_u32(&mut entries, 20, DIRECTORY_TAG);
        put_u32(&mut entries, 24, 4);
        put_u32(&mut entries, 28, 1);
        // 2: stored hello.txt at block 1.
        let packed = 8u64 | (1u64 << 40);
        put_u64(&mut entries, 32, packed);
        put_u32(&mut entries, 40, 5);
        put_u32(&mut entries, 44, 0);
        // 3: tex.ytd resource at block 2.
        put_u16(&mut entries, 48, 18);
        entries[50] = 32;
        entries[53] = 2;
        entries[55] = 0x80;
        put_u32(&mut entries, 56, 0x0200_0000);
        put_u32(&mut entries, 60, 0x0800_0000);
        // 4: compressed inner.bin at block 3.
        let inner = b"compressed data";
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(inner).unwrap();
        let compressed = encoder.finish().unwrap();
        let packed = 26u64 | ((compressed.len() as u64) << 16) | (3u64 << 40);
        put_u64(&mut entries, 64, packed);
        put_u32(&mut entries, 72, inner.len() as u32);
        put_u32(&mut entries, 76, 0);

        let mut toc = Vec::new();
        toc.extend_from_slice(&RPF7_MAGIC.to_le_bytes());
        toc.extend_from_slice(&5u32.to_le_bytes());
        toc.extend_from_slice(&(names.len() as u32).to_le_bytes());
        toc.extend_from_slice(&ENCRYPTION_OPEN.to_le_bytes());
        toc.extend_from_slice(&entries);
        toc.extend_from_slice(names);
        toc.resize(512, 0);
        let mut file = toc;
        file.resize(512 * 2, 0);
        file[512..517].copy_from_slice(b"hello");
        file.resize(512 * 3, 0);
        file[1024..1056].copy_from_slice(&[0u8; 32]);
        file.resize(512 * 3 + compressed.len(), 0);
        file[1536..1536 + compressed.len()].copy_from_slice(&compressed);
        file
    }

    #[test]
    fn parses_names_sizes_and_the_directory_tree() {
        let archive = parse(&sample_rpf()).unwrap();
        assert_eq!(archive.entries.len(), 5);
        assert_eq!(archive.entries[0].name, "");
        assert_eq!(archive.entries[1].name, "folder");
        assert_eq!(archive.entries[2].name, "hello.txt");
        assert_eq!(archive.entries[3].name, "tex.ytd");
        assert_eq!(archive.entries[4].name, "inner.bin");
        assert_eq!(archive.entries[2].size(), Some(5));
        assert_eq!(archive.entries[3].size(), Some(32));
        assert_eq!(archive.entries[3].unpacked_size(), Some(2560));
        assert_eq!(archive.entries[4].unpacked_size(), Some(15));
        let children = sorted_children(&archive, 0);
        assert_eq!(children, vec![1, 2, 3]);
        assert_eq!(sorted_children(&archive, 1), vec![4]);
        assert_eq!(inner_path(&archive, 1), "/folder");
        assert_eq!(inner_path(&archive, 4), "/folder/inner.bin");
    }

    #[test]
    fn rejects_encrypted_and_other_versions() {
        let mut file = sample_rpf();
        file[12..16].copy_from_slice(&0x0FFF_FFF9u32.to_le_bytes());
        assert!(matches!(
            parse(&file),
            Err(RpfError::Encrypted(0x0FFF_FFF9))
        ));

        let mut file = sample_rpf();
        file[0..4].copy_from_slice(&0x5250_4638u32.to_le_bytes());
        assert!(matches!(parse(&file), Err(RpfError::Unsupported(_))));
    }

    #[test]
    fn rejects_a_truncated_table() {
        let file = sample_rpf();
        assert!(matches!(parse(&file[..40]), Err(RpfError::Incomplete)));
    }
}
