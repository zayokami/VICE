//! RPF parsing for GTA V (RPF7), GTA IV (RPF2/RPF3), and Red Dead Redemption
//! (RPF6) archives whose table of contents is not encrypted, plus RPF7 binary
//! entry replacement. The browser only needs names, sizes, and offsets; the
//! writer rebuilds the table of contents and copies untouched data verbatim.

use flate2::read::DeflateDecoder;
use gpui_kit::{FocusHandle, RenderImage, UniformListScrollHandle};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vice_core::resource_size_from_flags;

pub const RPF0_MAGIC: u32 = 0x3046_5052;
pub const RPF2_MAGIC: u32 = 0x3246_5052;
pub const RPF3_MAGIC: u32 = 0x3346_5052;
pub const RPF4_MAGIC: u32 = 0x3446_5052;
pub const RPF6_MAGIC: u32 = 0x3646_5052;
pub const RPF7_MAGIC: u32 = 0x5250_4637;
pub const RPF8_MAGIC: u32 = 0x5250_4638;
pub const RPF9_MAGIC: u32 = 0x5250_4639;
/// "IMG3", the GTA IV image archive magic.
pub const IMG3_MAGIC: u32 = 0xA94E_2A52;
pub const IMG3_HEADER_BYTES: usize = 20;
const IMG3_ROW_BYTES: usize = 16;
const IMG3_RESOURCE: u16 = 0x2000;
const IMG3_OLD_RESOURCE: u16 = 0x4000;
const IMG3_PADDING: u16 = 0x7FF;
/// RPF6 keeps its debug names after the file data, so a browser reads that
/// table separately from the TOC prefix.
pub const MAX_RPF6_NAMES: u64 = 8 * 1024 * 1024;
const DIRECTORY_TAG: u32 = 0x7FFF_FF00;
const RSC7_MAGIC: u32 = 0x3743_5352;
pub const MAX_EXTRACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// A resource FileSize of `0xFFFFFF` means the real stored size lives in the
/// entry's 16-byte prefix instead of the table of contents.
const RESOURCE_EXTENDED_SIZE: u32 = 0x00FF_FFFF;
/// Every RPF7 resource begins with a 16-byte prefix; FileSize includes it.
const RESOURCE_PREFIX_BYTES: u32 = 16;
const ENCRYPTION_NONE: u32 = 0;
const ENCRYPTION_OPEN: u32 = 0x4E45_504F;
pub const ENCRYPTION_AES: u32 = 0x0FFF_FFF9;
pub const ENCRYPTION_NG: u32 = 0x0FEF_FFFF;
/// Caps for malformed tables; real archives stay far below these.
const MAX_ENTRIES: u32 = 4_000_000;
const MAX_NAMES: u32 = 256 * 1024 * 1024;
/// The header, entries, and names blob a browser reads at once.
pub const MAX_TOC_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpfHeader {
    pub version: u32,
    pub entries: u32,
    /// RPF7 names blob length; the whole table of contents for RPF2/3.
    pub size: u32,
    pub encryption: u32,
    /// RPF6 byte offset of its debug name table.
    pub debug_offset: u64,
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
    let version = u32_at(head, 0);
    match version {
        RPF2_MAGIC | RPF3_MAGIC => {
            if head.len() < 20 {
                return None;
            }
            Some(RpfHeader {
                version,
                size: u32_at(head, 4),
                entries: u32_at(head, 8),
                encryption: u32_at(head, 16),
                debug_offset: 0,
            })
        }
        RPF6_MAGIC => Some(RpfHeader {
            version,
            entries: u32::from_be_bytes(head[4..8].try_into().ok()?),
            size: 0,
            encryption: u32::from_be_bytes(head[12..16].try_into().ok()?),
            debug_offset: u64::from(u32::from_be_bytes(head[8..12].try_into().ok()?)) * 8,
        }),
        RPF7_MAGIC => Some(RpfHeader {
            version,
            entries: u32_at(head, 4),
            size: u32_at(head, 8),
            encryption: u32_at(head, 12),
            debug_offset: 0,
        }),
        RPF4_MAGIC => {
            if head.len() < 20 {
                return None;
            }
            Some(RpfHeader {
                version,
                size: u32_at(head, 4),
                entries: u32_at(head, 8),
                encryption: u32_at(head, 16),
                debug_offset: 0,
            })
        }
        RPF8_MAGIC => Some(RpfHeader {
            version,
            entries: u32_at(head, 4),
            size: u32_at(head, 8),
            encryption: 0,
            debug_offset: 0,
        }),
        RPF0_MAGIC | RPF9_MAGIC => Some(RpfHeader {
            version,
            entries: 0,
            size: 0,
            encryption: 0,
            debug_offset: 0,
        }),
        _ => None,
    }
}

/// The RPF label for a recognised magic value.
pub fn version_label(version: u32) -> Option<&'static str> {
    match version {
        RPF0_MAGIC => Some("RPF0"),
        RPF2_MAGIC => Some("RPF2"),
        RPF3_MAGIC => Some("RPF3"),
        RPF4_MAGIC => Some("RPF4"),
        RPF6_MAGIC => Some("RPF6"),
        RPF7_MAGIC => Some("RPF7"),
        RPF8_MAGIC => Some("RPF8"),
        RPF9_MAGIC => Some("RPF9"),
        IMG3_MAGIC => Some("IMG3"),
        _ => None,
    }
}

/// The game or titles known to use a recognised RPF magic value.
pub fn version_game(version: u32) -> Option<&'static str> {
    match version {
        RPF0_MAGIC => Some("Table Tennis"),
        RPF2_MAGIC => Some("GTA IV"),
        RPF3_MAGIC => Some("GTA IV audio / Midnight Club: Los Angeles"),
        RPF4_MAGIC => Some("Max Payne 3"),
        RPF6_MAGIC => Some("Red Dead Redemption"),
        RPF7_MAGIC => Some("GTA V"),
        RPF8_MAGIC => Some("Red Dead Redemption 2"),
        RPF9_MAGIC => Some("GTA VI"),
        IMG3_MAGIC => Some("GTA IV"),
        _ => None,
    }
}

/// The number of bytes a browser must read from the archive start to parse the
/// header and its table of contents.
pub fn toc_length(header: &RpfHeader) -> Option<u64> {
    match header.version {
        RPF7_MAGIC => 16u64
            .checked_add(u64::from(header.entries).checked_mul(16)?)?
            .checked_add(u64::from(header.size)),
        RPF2_MAGIC | RPF3_MAGIC => 0x800u64.checked_add(u64::from(header.size)),
        RPF4_MAGIC => 0x800u64.checked_add(u64::from(header.size)),
        RPF6_MAGIC => {
            let toc = u64::from(header.entries).checked_mul(20)?;
            16u64.checked_add(toc.checked_add(15)? & !15)
        }
        _ => None,
    }
}

pub fn encryption_name(encryption: u32) -> String {
    match encryption {
        ENCRYPTION_NONE => "None".into(),
        ENCRYPTION_OPEN => "OPEN".into(),
        ENCRYPTION_AES | 0xFFFF_FFFD | 0xFFFF_FFFC | 0xFFFF_FFFF => "AES".into(),
        ENCRYPTION_NG => "NG".into(),
        _ => format!("0x{encryption:08X}"),
    }
}

pub fn is_readable(header: &RpfHeader) -> bool {
    match header.version {
        RPF7_MAGIC => matches!(header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN),
        RPF2_MAGIC | RPF3_MAGIC | RPF4_MAGIC | RPF6_MAGIC | IMG3_MAGIC => header.encryption == 0,
        _ => false,
    }
}

/// Whether VICE can rewrite this archive's table of contents.
pub fn is_writable(header: &RpfHeader) -> bool {
    matches!(
        header.version,
        RPF2_MAGIC | RPF3_MAGIC | RPF4_MAGIC | RPF6_MAGIC | RPF7_MAGIC | IMG3_MAGIC
    ) && (is_readable(header) || is_decryptable(header))
}

/// Whether a key read from a local game executable can unlock this archive.
pub fn is_decryptable(header: &RpfHeader) -> bool {
    match header.version {
        RPF2_MAGIC | RPF3_MAGIC | RPF6_MAGIC => header.encryption != 0,
        RPF4_MAGIC | IMG3_MAGIC => header.encryption != 0,
        RPF7_MAGIC => header.encryption == ENCRYPTION_AES,
        _ => false,
    }
}

#[derive(Clone)]
pub struct RpfArchive {
    pub header: RpfHeader,
    pub entries: Vec<RpfEntry>,
}

#[derive(Clone)]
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
        /// Archive byte offset, ready for extraction.
        #[allow(dead_code)]
        offset: u64,
        encrypted: bool,
    },
    Resource {
        packed_size: u32,
        size: u32,
        /// Archive byte offset, ready for extraction.
        #[allow(dead_code)]
        offset: u64,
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
            } => {
                if packed_size == RESOURCE_EXTENDED_SIZE {
                    None
                } else if packed_size == 0 {
                    Some(size)
                } else {
                    Some(packed_size)
                }
            }
        }
    }

    pub fn unpacked_size(&self) -> Option<u32> {
        match self.kind {
            RpfEntryKind::Directory { .. } => None,
            RpfEntryKind::Binary { unpacked_size, .. } => Some(unpacked_size),
            RpfEntryKind::Resource { size, .. } => Some(size),
        }
    }

    pub fn extract_spec(&self) -> Option<RpfExtractSpec> {
        match self.kind {
            RpfEntryKind::Directory { .. } => None,
            RpfEntryKind::Binary {
                packed_size,
                unpacked_size,
                offset,
                encrypted,
            } => Some(RpfExtractSpec {
                offset,
                stored_size: if packed_size == 0 {
                    unpacked_size
                } else {
                    packed_size
                },
                extended_size: false,
                output_size: unpacked_size,
                compressed: packed_size > 0,
                encrypted,
                resource: false,
                system_flags: 0,
                graphics_flags: 0,
            }),
            RpfEntryKind::Resource {
                packed_size,
                size,
                offset,
                system_flags,
                graphics_flags,
            } => {
                let extended_size = packed_size == RESOURCE_EXTENDED_SIZE;
                let stored_size = if extended_size {
                    0
                } else if packed_size == 0 {
                    size.saturating_add(RESOURCE_PREFIX_BYTES)
                } else {
                    packed_size
                };
                Some(RpfExtractSpec {
                    offset,
                    stored_size,
                    extended_size,
                    output_size: size,
                    compressed: packed_size != 0,
                    encrypted: false,
                    resource: true,
                    system_flags,
                    graphics_flags,
                })
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RpfExtractSpec {
    /// Byte offset from the start of the archive.
    pub offset: u64,
    /// Bytes stored in the archive. Zero when `extended_size` is true and the
    /// real value must be read from the resource's 16-byte prefix.
    pub stored_size: u32,
    /// The resource's FileSize field is `0xFFFFFF`; resolve it from the prefix.
    pub extended_size: bool,
    /// Bytes after decompression.
    pub output_size: u32,
    pub compressed: bool,
    pub encrypted: bool,
    pub resource: bool,
    pub system_flags: u32,
    pub graphics_flags: u32,
}

/// Turns stored entry bytes into a standalone file. GTA V resources drop the
/// archive's 16-byte prefix and gain the RSC7 header the game expects.
pub fn prepare_extracted(
    spec: &RpfExtractSpec,
    raw: &[u8],
    version: u32,
) -> Result<Vec<u8>, String> {
    let raw = raw
        .get(..spec.stored_size as usize)
        .ok_or_else(|| "the entry data is incomplete".to_owned())?;
    if spec.encrypted {
        return Err("encrypted file data is not supported".into());
    }
    if spec.resource {
        if version != RPF7_MAGIC {
            return Ok(raw.to_vec());
        }
        let body = raw
            .get(16..)
            .ok_or_else(|| "the resource data is too short".to_owned())?;
        let expected = resource_size_from_flags(spec.system_flags)
            .saturating_add(resource_size_from_flags(spec.graphics_flags));
        if expected > MAX_EXTRACT_BYTES {
            return Err("the resource is too large".into());
        }
        let body = if spec.compressed {
            inflate_exact(body, expected as usize)?
        } else {
            if body.len() as u64 != expected {
                return Err("the resource data has an unexpected size".into());
            }
            body.to_vec()
        };
        let resource_version =
            (((spec.system_flags >> 28) & 0xF) << 4) | ((spec.graphics_flags >> 28) & 0xF);
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend_from_slice(&RSC7_MAGIC.to_le_bytes());
        out.extend_from_slice(&resource_version.to_le_bytes());
        out.extend_from_slice(&spec.system_flags.to_le_bytes());
        out.extend_from_slice(&spec.graphics_flags.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    } else if spec.compressed {
        if raw.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
            inflate_zstd(raw, spec.output_size as usize)
        } else {
            inflate_exact(raw, spec.output_size as usize)
        }
    } else {
        Ok(raw.to_vec())
    }
}

/// Reads the real stored size from a resource's 16-byte prefix. The four
/// bytes sit at non-contiguous positions, matching CodeWalker's layout.
pub fn resource_extended_size(prefix: &[u8]) -> Result<u32, String> {
    let prefix = prefix
        .get(..RESOURCE_PREFIX_BYTES as usize)
        .ok_or_else(|| "the resource data is too short".to_owned())?;
    let size = u32::from(prefix[7])
        | u32::from(prefix[14]) << 8
        | u32::from(prefix[5]) << 16
        | u32::from(prefix[2]) << 24;
    if size < RESOURCE_PREFIX_BYTES {
        return Err("the stored resource size is too small".into());
    }
    Ok(size)
}

fn inflate_exact(raw: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if expected == 0 {
        return Ok(Vec::new());
    }
    if expected as u64 > MAX_EXTRACT_BYTES {
        return Err("the entry is too large".into());
    }
    // Do not trust the header for a full-size allocation; grow as needed.
    let mut out = Vec::with_capacity(expected.min(1024 * 1024));
    let mut decoder = DeflateDecoder::new(raw).take(expected as u64 + 1);
    decoder
        .read_to_end(&mut out)
        .map_err(|error| error.to_string())?;
    if out.len() != expected {
        return Err("the compressed data has an unexpected size".into());
    }
    Ok(out)
}

/// RDR1's PC release stores compressed entries as Zstandard frames.
fn inflate_zstd(raw: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    use ruzstd::decoding::StreamingDecoder;

    if expected == 0 {
        return Ok(Vec::new());
    }
    if expected as u64 > MAX_EXTRACT_BYTES {
        return Err("the entry is too large".into());
    }
    let mut out = Vec::with_capacity(expected.min(1024 * 1024));
    let decoder =
        StreamingDecoder::new(raw).map_err(|error| format!("the zstd data is invalid: {error}"))?;
    decoder
        .take(expected as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|error| error.to_string())?;
    if out.len() != expected {
        return Err("the decompressed data has an unexpected size".into());
    }
    Ok(out)
}

/// Parses the header, entries, and names blob. `toc` may contain trailing
/// bytes; only the declared table of contents is read. For RPF6 this requires
/// the debug name table to follow the entries in the same slice.
pub fn parse(toc: &[u8]) -> Result<RpfArchive, RpfError> {
    let header = parse_header(toc).ok_or(RpfError::NotRpf7)?;
    match header.version {
        RPF7_MAGIC => parse_rpf7(toc, header, false),
        RPF2_MAGIC | RPF3_MAGIC => parse_rpf2(toc, header, false),
        RPF4_MAGIC => parse_rpf4(toc, header, false),
        RPF6_MAGIC => parse_rpf6(toc, header),
        _ => Err(RpfError::Unsupported(header.version)),
    }
}

/// Parses an archive whose RPF6 debug name table was read separately from the
/// TOC prefix. Other versions ignore `debug`.
pub fn parse_with_debug(toc: &[u8], debug: Option<&[u8]>) -> Result<RpfArchive, RpfError> {
    let header = parse_header(toc).ok_or(RpfError::NotRpf7)?;
    if header.version == RPF6_MAGIC {
        parse_rpf6_with(toc, header, debug, false)
    } else {
        parse(toc)
    }
}

/// Parses an archive whose table of contents and names were decrypted with a
/// key read from a local game executable. `debug` is the separately read RPF6
/// name table; other versions ignore it.
pub fn parse_decrypted(toc: &[u8], debug: Option<&[u8]>) -> Result<RpfArchive, RpfError> {
    let header = parse_header(toc).ok_or(RpfError::NotRpf7)?;
    match header.version {
        RPF7_MAGIC => parse_rpf7(toc, header, true),
        RPF2_MAGIC | RPF3_MAGIC => parse_rpf2(toc, header, true),
        RPF4_MAGIC => parse_rpf4(toc, header, true),
        RPF6_MAGIC => parse_rpf6_with(toc, header, debug, true),
        _ => Err(RpfError::Unsupported(header.version)),
    }
}

fn parse_rpf7(toc: &[u8], header: RpfHeader, decrypted: bool) -> Result<RpfArchive, RpfError> {
    if !decrypted && !matches!(header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err(RpfError::Encrypted(header.encryption));
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES || header.size > MAX_NAMES {
        return Err(RpfError::Malformed("the table of contents is too large"));
    }
    let entries_len = header.entries as usize * 16;
    let names_start = 16usize
        .checked_add(entries_len)
        .ok_or(RpfError::Incomplete)?;
    let names_end = names_start
        .checked_add(header.size as usize)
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
                offset: u64::from(offset) * 512,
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
                offset: u64::from(offset) * 512,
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
    link_tree(&mut entries)?;
    Ok(RpfArchive { header, entries })
}

fn parse_rpf2(toc: &[u8], header: RpfHeader, decrypted: bool) -> Result<RpfArchive, RpfError> {
    if !decrypted && header.encryption != 0 {
        return Err(RpfError::Encrypted(header.encryption));
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES || header.size > MAX_NAMES {
        return Err(RpfError::Malformed("the table of contents is too large"));
    }
    let toc_start = 0x800usize;
    let entries_size = header.entries as usize * 16;
    let names_size = (header.size as usize)
        .checked_sub(entries_size)
        .ok_or(RpfError::Malformed("the table of contents is too small"))?;
    let names_start = toc_start
        .checked_add(entries_size)
        .ok_or(RpfError::Incomplete)?;
    let names_end = names_start
        .checked_add(names_size)
        .ok_or(RpfError::Incomplete)?;
    let entries_data = toc
        .get(toc_start..names_start)
        .ok_or(RpfError::Incomplete)?;
    let names = toc
        .get(names_start..names_end)
        .ok_or(RpfError::Incomplete)?;
    let mut entries = Vec::with_capacity(header.entries as usize);
    for index in 0..header.entries as usize {
        let raw = &entries_data[index * 16..index * 16 + 16];
        let name_offset = u32_at(raw, 0);
        let size = u32_at(raw, 4);
        let offset_flags = u32_at(raw, 8);
        let flags = u32_at(raw, 12);
        let is_dir = offset_flags & 0x8000_0000 != 0;
        let is_resource = flags & 0xC000_0000 == 0xC000_0000;
        let kind = if is_dir {
            RpfEntryKind::Directory {
                first: (offset_flags & 0x7FFF_FFFF) as usize,
                count: (flags & 0x0FFF_FFFF) as usize,
            }
        } else if is_resource {
            let resource_flags = flags & 0x3FFF_FFFF;
            let system_size = (resource_flags & 0x7FF) << (((resource_flags >> 11) & 0xF) + 8);
            let graphics_size =
                ((resource_flags >> 15) & 0x7FF) << (((resource_flags >> 26) & 0xF) + 8);
            RpfEntryKind::Resource {
                packed_size: size,
                size: system_size.saturating_add(graphics_size),
                offset: u64::from(offset_flags & 0x7FFF_FF00),
                system_flags: system_size,
                graphics_flags: graphics_size,
            }
        } else {
            let compressed = flags & 0x4000_0000 != 0;
            RpfEntryKind::Binary {
                packed_size: if compressed { flags & 0xBFFF_FFFF } else { 0 },
                unpacked_size: size,
                offset: u64::from(offset_flags & 0x7FFF_FFFF),
                encrypted: false,
            }
        };
        let name = if header.version == RPF3_MAGIC {
            format!("{name_offset:08X}")
        } else {
            name_at(names, name_offset as usize)?
        };
        entries.push(RpfEntry {
            name,
            parent: None,
            kind,
        });
    }
    link_tree(&mut entries)?;
    Ok(RpfArchive { header, entries })
}

fn parse_rpf4(toc: &[u8], header: RpfHeader, decrypted: bool) -> Result<RpfArchive, RpfError> {
    if !decrypted && header.encryption != 0 {
        return Err(RpfError::Encrypted(header.encryption));
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES || header.size > MAX_NAMES {
        return Err(RpfError::Malformed("the table of contents is too large"));
    }
    let toc_start = 0x800usize;
    let entries_size = header.entries as usize * 16;
    let names_size = (header.size as usize)
        .checked_sub(entries_size)
        .ok_or(RpfError::Malformed("the table of contents is too small"))?;
    let names_start = toc_start
        .checked_add(entries_size)
        .ok_or(RpfError::Incomplete)?;
    let names_end = names_start
        .checked_add(names_size)
        .ok_or(RpfError::Incomplete)?;
    let entries_data = toc
        .get(toc_start..names_start)
        .ok_or(RpfError::Incomplete)?;
    let names = toc
        .get(names_start..names_end)
        .ok_or(RpfError::Incomplete)?;
    let mut entries = Vec::with_capacity(header.entries as usize);
    for index in 0..header.entries as usize {
        let raw = &entries_data[index * 16..index * 16 + 16];
        let name_offset = u32_at(raw, 0);
        let size = u32_at(raw, 4);
        let offset_flags = u32_at(raw, 8);
        let flags = u32_at(raw, 12);
        let is_dir = offset_flags & 0x8000_0000 != 0;
        let is_resource = flags & 0x8000_0000 != 0;
        let kind = if is_dir {
            RpfEntryKind::Directory {
                first: (offset_flags & 0x7FFF_FFFF) as usize,
                count: (flags & 0x3FFF_FFFF) as usize,
            }
        } else if is_resource {
            let system_size = (u64::from(flags & 0x7FF) << (((flags >> 11) & 0xF) + 8))
                .min(u32::MAX as u64) as u32;
            let graphics_size = (u64::from((flags >> 15) & 0x7FF) << (((flags >> 26) & 0xF) + 8))
                .min(u32::MAX as u64) as u32;
            RpfEntryKind::Resource {
                packed_size: size,
                size: system_size.saturating_add(graphics_size),
                offset: u64::from(offset_flags & 0x7FFF_FF00) << 3,
                system_flags: system_size,
                graphics_flags: graphics_size,
            }
        } else {
            let compressed = flags & 0x4000_0000 != 0;
            RpfEntryKind::Binary {
                packed_size: if compressed { flags & 0x3FFF_FFFF } else { 0 },
                unpacked_size: size,
                offset: u64::from(offset_flags & 0x7FFF_FFFF) << 3,
                encrypted: false,
            }
        };
        // The root name offset is a sentinel in classic tables.
        let name = if index == 0 {
            String::new()
        } else {
            name_at(names, name_offset as usize)?
        };
        entries.push(RpfEntry {
            name,
            parent: None,
            kind,
        });
    }
    link_tree(&mut entries)?;
    Ok(RpfArchive { header, entries })
}

/// Detects a GTA IV IMG3 header. The first sixteen bytes are encrypted in
/// retail images; bytes 16–17 stay clear and hold the 16-byte row width.
pub fn img3_header(head: &[u8]) -> Option<RpfHeader> {
    if head.len() < IMG3_HEADER_BYTES {
        return None;
    }
    if u32_at(head, 0) == IMG3_MAGIC {
        return Some(RpfHeader {
            version: IMG3_MAGIC,
            entries: u32_at(head, 8),
            size: u32_at(head, 12),
            encryption: 0,
            debug_offset: 0,
        });
    }
    (u16_at(head, 16) == IMG3_ROW_BYTES as u16).then_some(RpfHeader {
        version: IMG3_MAGIC,
        entries: 0,
        size: 0,
        encryption: 0xFFFF_FFFF,
        debug_offset: 0,
    })
}

/// Parses a decrypted GTA IV IMG3 table. `toc` starts at file offset 0; data
/// offsets in the rows stay absolute sector offsets. IMG3 has no directories,
/// so VICE adds a synthetic root and keeps the files flat.
pub fn parse_img3(toc: &[u8]) -> Result<RpfArchive, RpfError> {
    if toc.len() < IMG3_HEADER_BYTES {
        return Err(RpfError::Incomplete);
    }
    if u32_at(toc, 0) != IMG3_MAGIC {
        return Err(RpfError::Malformed("not an IMG3 archive"));
    }
    let count = u32_at(toc, 8) as usize;
    let table_len = u32_at(toc, 12) as usize;
    let row_bytes = u16_at(toc, 16) as usize;
    if row_bytes < IMG3_ROW_BYTES {
        return Err(RpfError::Malformed("an IMG3 row is too small"));
    }
    if count == 0 || count > MAX_ENTRIES as usize {
        return Err(RpfError::Malformed("the IMG3 table is too large"));
    }
    let rows_len = count
        .checked_mul(row_bytes)
        .ok_or(RpfError::Malformed("the IMG3 table is too large"))?;
    let names_start = IMG3_HEADER_BYTES
        .checked_add(rows_len)
        .ok_or(RpfError::Incomplete)?;
    let names_end = IMG3_HEADER_BYTES
        .checked_add(table_len)
        .ok_or(RpfError::Incomplete)?;
    if names_end < names_start || names_end > MAX_NAMES as usize + IMG3_HEADER_BYTES {
        return Err(RpfError::Malformed("the IMG3 table is too large"));
    }
    let rows = toc
        .get(IMG3_HEADER_BYTES..names_start)
        .ok_or(RpfError::Incomplete)?;
    let names = toc
        .get(names_start..names_end)
        .ok_or(RpfError::Incomplete)?;
    let mut entries = Vec::with_capacity(count + 1);
    entries.push(RpfEntry {
        name: String::new(),
        parent: None,
        kind: RpfEntryKind::Directory { first: 1, count },
    });
    let mut name_cursor = 0usize;
    for index in 0..count {
        let raw = &rows[index * row_bytes..index * row_bytes + IMG3_ROW_BYTES];
        let size_or_system = u32_at(raw, 0);
        let graphics_or_generic = u32_at(raw, 4);
        let sector = u32_at(raw, 8);
        let sector_count = u16_at(raw, 12);
        let flags = u16_at(raw, 14);
        let offset = u64::from(sector) << 11;
        let stored =
            (u32::from(sector_count) << 11).saturating_sub(u32::from(flags & IMG3_PADDING));
        let resource = flags & IMG3_RESOURCE != 0 && flags & IMG3_OLD_RESOURCE == 0;
        let kind = if resource {
            RpfEntryKind::Resource {
                packed_size: stored,
                size: stored,
                offset,
                system_flags: size_or_system,
                graphics_flags: graphics_or_generic,
            }
        } else {
            RpfEntryKind::Binary {
                packed_size: 0,
                unpacked_size: if stored > 0 { stored } else { size_or_system },
                offset,
                encrypted: false,
            }
        };
        let tail = &names[name_cursor..];
        let length = tail
            .iter()
            .position(|byte| *byte == 0)
            .ok_or(RpfError::Malformed("an IMG3 name is not terminated"))?;
        let name = String::from_utf8_lossy(&tail[..length]).into_owned();
        name_cursor += length + 1;
        entries.push(RpfEntry {
            name,
            parent: None,
            kind,
        });
    }
    link_tree(&mut entries)?;
    Ok(RpfArchive {
        header: RpfHeader {
            version: IMG3_MAGIC,
            entries: count as u32,
            size: table_len as u32,
            encryption: 0,
            debug_offset: 0,
        },
        entries,
    })
}

/// One edit to a GTA IV IMG3 image.
pub enum Img3Edit {
    Add {
        name: String,
        bytes: Vec<u8>,
        resource: bool,
    },
    Replace {
        index: usize,
        bytes: Vec<u8>,
        resource: bool,
    },
    Delete {
        index: usize,
    },
}

enum Img3Data {
    /// Bytes already stored in the source image.
    Original {
        offset: u64,
        stored: u32,
    },
    New(Vec<u8>),
}

impl Img3Data {
    fn len(&self) -> u64 {
        match self {
            Self::Original { stored, .. } => u64::from(*stored),
            Self::New(bytes) => bytes.len() as u64,
        }
    }
}

struct Img3File {
    name: String,
    data: Img3Data,
    resource: bool,
    system: u32,
    graphics: u32,
}

/// Rewrites an IMG3 as a flat table and packed 2048-byte sectors. The
/// destination is written unencrypted; callers encrypt it when needed.
pub fn edit_img3(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    edit: Img3Edit,
) -> Result<(), String> {
    let mut files: Vec<Img3File> = Vec::with_capacity(archive.entries.len());
    let (replace, add, delete) = match edit {
        Img3Edit::Add {
            name,
            bytes,
            resource,
        } => (None, Some((name, bytes, resource)), None),
        Img3Edit::Replace {
            index,
            bytes,
            resource,
        } => (Some((index, bytes, resource)), None, None),
        Img3Edit::Delete { index } => (None, None, Some(index)),
    };
    if let Some(index) = delete
        && (index == 0 || index >= archive.entries.len())
    {
        return Err("the entry index is out of range".into());
    }
    if let Some((index, _, _)) = &replace
        && (*index == 0 || *index >= archive.entries.len())
    {
        return Err("the entry index is out of range".into());
    }

    for (index, entry) in archive.entries.iter().enumerate().skip(1) {
        if delete == Some(index) {
            continue;
        }
        let (data, resource, system, graphics) = if let Some((target, bytes, resource)) = &replace
            && *target == index
        {
            let (bytes, resource, system, mut graphics) = resource_flags(bytes.clone(), *resource)?;
            if resource && let RpfEntryKind::Resource { graphics_flags, .. } = entry.kind {
                graphics = graphics_flags;
            }
            (Img3Data::New(bytes), resource, system, graphics)
        } else {
            let spec = entry
                .extract_spec()
                .ok_or_else(|| "an entry has no extractable data".to_owned())?;
            if spec.stored_size as u64 > MAX_EXTRACT_BYTES {
                return Err("an entry is too large".into());
            }
            let (resource, system, graphics) = if let RpfEntryKind::Resource {
                system_flags,
                graphics_flags,
                ..
            } = entry.kind
            {
                (true, system_flags, graphics_flags)
            } else {
                (false, 0, 0)
            };
            (
                Img3Data::Original {
                    offset: spec.offset,
                    stored: spec.stored_size,
                },
                resource,
                system,
                graphics,
            )
        };
        files.push(Img3File {
            name: entry.name.clone(),
            data,
            resource,
            system,
            graphics,
        });
    }
    if let Some((name, bytes, resource)) = add {
        if name.is_empty()
            || name.len() > 255
            || name
                .chars()
                .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
        {
            return Err("the texture name is invalid".into());
        }
        if archive
            .entries
            .iter()
            .skip(1)
            .any(|entry| entry.name.eq_ignore_ascii_case(&name))
        {
            return Err("a file with this name already exists".into());
        }
        let (bytes, resource, system, graphics) = resource_flags(bytes, resource)?;
        files.push(Img3File {
            name,
            data: Img3Data::New(bytes),
            resource,
            system,
            graphics,
        });
    }
    if files.is_empty() {
        return Err("an IMG3 must keep at least one entry".into());
    }
    if files.len() > u32::MAX as usize {
        return Err("the IMG3 table is too large".into());
    }

    write_img3_files(source, destination, &files)
}

fn write_img3_files(source: &Path, destination: &Path, files: &[Img3File]) -> Result<(), String> {
    use std::io::{BufWriter, Read as _, Seek as _, SeekFrom, Write as _};

    let mut names = Vec::new();
    for file in files {
        names.extend_from_slice(file.name.as_bytes());
        names.push(0);
    }
    let rows_len = files
        .len()
        .checked_mul(IMG3_ROW_BYTES)
        .ok_or_else(|| "the IMG3 table is too large".to_owned())?;
    let table_len = rows_len
        .checked_add(names.len())
        .ok_or_else(|| "the IMG3 table is too large".to_owned())?;
    if table_len > u32::MAX as usize || table_len as u64 > MAX_TOC_BYTES {
        return Err("the IMG3 table is too large".into());
    }
    let data_start = align_2048((IMG3_HEADER_BYTES + table_len) as u64);
    if !data_start.is_multiple_of(2048) {
        return Err("the IMG3 data offset is not sector-aligned".into());
    }
    let first_sector = data_start / 2048;

    let mut rows = vec![0u8; rows_len];
    let mut data_len = 0u64;
    for (index, file) in files.iter().enumerate() {
        let length = file.data.len();
        let sectors = usize::try_from(length.div_ceil(2048))
            .map_err(|_| "a file is too large for IMG3".to_owned())?;
        if sectors > u16::MAX as usize {
            return Err("a file is too large for IMG3".into());
        }
        let padding = sectors * 2048 - length as usize;
        let sector = first_sector + data_len / 2048;
        let row = &mut rows[index * IMG3_ROW_BYTES..(index + 1) * IMG3_ROW_BYTES];
        if file.resource {
            put_u32(row, 0, file.system);
            put_u32(row, 4, file.graphics);
        } else {
            put_u32(
                row,
                0,
                u32::try_from(length).map_err(|_| "a file is too large for IMG3")?,
            );
            put_u32(row, 4, 1);
        }
        put_u32(
            row,
            8,
            u32::try_from(sector).map_err(|_| "the IMG3 is too large")?,
        );
        put_u16(row, 12, sectors as u16);
        let flags = (padding as u16) | if file.resource { IMG3_RESOURCE } else { 0 };
        put_u16(row, 14, flags);
        data_len = data_len.saturating_add(sectors as u64 * 2048);
    }

    let output = std::fs::File::create(destination).map_err(|error| error.to_string())?;
    let mut out = BufWriter::new(output);
    let mut header = [0u8; IMG3_HEADER_BYTES];
    put_u32(&mut header, 0, IMG3_MAGIC);
    put_u32(&mut header, 4, 3);
    put_u32(&mut header, 8, files.len() as u32);
    put_u32(&mut header, 12, table_len as u32);
    put_u16(&mut header, 16, IMG3_ROW_BYTES as u16);
    out.write_all(&header).map_err(|error| error.to_string())?;
    out.write_all(&rows).map_err(|error| error.to_string())?;
    out.write_all(&names).map_err(|error| error.to_string())?;
    let table_end = IMG3_HEADER_BYTES + table_len;
    if data_start > table_end as u64 {
        write_zeros(&mut out, data_start - table_end as u64)?;
    }
    let mut source_file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    let mut buffer = vec![0u8; 64 * 1024];
    let zeros = [0u8; 2048];
    for file in files {
        let length = file.data.len();
        match &file.data {
            Img3Data::New(bytes) => out.write_all(bytes).map_err(|error| error.to_string())?,
            Img3Data::Original { offset, stored } => {
                source_file
                    .seek(SeekFrom::Start(*offset))
                    .map_err(|error| error.to_string())?;
                let mut remaining = u64::from(*stored);
                while remaining > 0 {
                    let chunk = remaining.min(buffer.len() as u64) as usize;
                    source_file
                        .read_exact(&mut buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    out.write_all(&buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    remaining -= chunk as u64;
                }
            }
        }
        let padding = length.div_ceil(2048) * 2048 - length;
        let mut remaining = padding;
        while remaining > 0 {
            let chunk = remaining.min(zeros.len() as u64) as usize;
            out.write_all(&zeros[..chunk])
                .map_err(|error| error.to_string())?;
            remaining -= chunk as u64;
        }
    }
    out.flush().map_err(|error| error.to_string())?;
    let file = out.into_inner().map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())
}

/// Adds and/or replaces many files in one IMG3 rewrite. IMG3 tables are flat,
/// so folder items are refused.
pub fn import_img3_items(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    items: Vec<ImportItem>,
    policy: ImportPolicy,
) -> Result<ImportSummary, String> {
    if !archive.entries.first().is_some_and(|entry| entry.is_dir()) {
        return Err("the IMG3 table is malformed".into());
    }
    validate_import_items(&items)?;
    if items
        .iter()
        .any(|item| item.bytes.is_none() || item.path.contains('/'))
    {
        return Err("IMG3 archives cannot contain folders".into());
    }
    let mut files: Vec<Img3File> = Vec::with_capacity(archive.entries.len() + items.len());
    for entry in archive.entries.iter().skip(1) {
        let spec = entry
            .extract_spec()
            .ok_or_else(|| "an entry has no extractable data".to_owned())?;
        if spec.stored_size as u64 > MAX_EXTRACT_BYTES {
            return Err("an entry is too large".into());
        }
        let (resource, system, graphics) = if let RpfEntryKind::Resource {
            system_flags,
            graphics_flags,
            ..
        } = entry.kind
        {
            (true, system_flags, graphics_flags)
        } else {
            (false, 0, 0)
        };
        files.push(Img3File {
            name: entry.name.clone(),
            data: Img3Data::Original {
                offset: spec.offset,
                stored: spec.stored_size,
            },
            resource,
            system,
            graphics,
        });
    }
    let mut summary = ImportSummary::default();
    for item in items {
        let ImportItem {
            path,
            bytes,
            resource,
        } = item;
        let bytes = bytes.ok_or_else(|| "IMG3 archives cannot contain folders".to_owned())?;
        if let Some(position) = files
            .iter()
            .position(|file| file.name.eq_ignore_ascii_case(&path))
        {
            if policy == ImportPolicy::Skip {
                summary.skipped += 1;
                continue;
            }
            if files[position].resource {
                let old_graphics = files[position].graphics;
                let (bytes, resource, system, _graphics) = resource_flags(bytes, true)?;
                files[position].data = Img3Data::New(bytes);
                files[position].resource = resource;
                files[position].system = system;
                files[position].graphics = old_graphics;
            } else {
                files[position].data = Img3Data::New(bytes);
                files[position].resource = false;
                files[position].system = 0;
                files[position].graphics = 0;
            }
            summary.replaced += 1;
        } else {
            let (bytes, resource, system, graphics) = resource_flags(bytes, resource)?;
            files.push(Img3File {
                name: path,
                data: Img3Data::New(bytes),
                resource,
                system,
                graphics,
            });
            summary.added += 1;
        }
    }
    if files.is_empty() {
        return Err("an IMG3 must keep at least one entry".into());
    }
    write_img3_files(source, destination, &files)?;
    Ok(summary)
}

fn write_zeros(out: &mut impl std::io::Write, mut remaining: u64) -> Result<(), String> {
    let zeros = [0u8; 2048];
    while remaining > 0 {
        let chunk = remaining.min(zeros.len() as u64) as usize;
        out.write_all(&zeros[..chunk])
            .map_err(|error| error.to_string())?;
        remaining -= chunk as u64;
    }
    Ok(())
}

fn resource_flags(bytes: Vec<u8>, resource: bool) -> Result<(Vec<u8>, bool, u32, u32), String> {
    if !resource {
        return Ok((bytes, false, 0, 0));
    }
    let parts = rsc5_parts(&bytes)?;
    Ok((bytes, true, parts.flags, 0))
}

fn align_2048(value: u64) -> u64 {
    value.div_ceil(2048) * 2048
}

fn parse_rpf6(toc: &[u8], header: RpfHeader) -> Result<RpfArchive, RpfError> {
    let count = header.entries as usize;
    let debug = if header.debug_offset != 0 {
        usize::try_from(header.debug_offset)
            .ok()
            .and_then(|start| toc.get(start..))
            .filter(|debug| debug.len() >= count.saturating_mul(8))
    } else {
        None
    };
    parse_rpf6_with(toc, header, debug, false)
}

/// `debug` holds the per-entry 8-byte slots followed by their NUL-terminated
/// names. Without it, entries are named by their hash.
fn parse_rpf6_with(
    toc: &[u8],
    header: RpfHeader,
    debug: Option<&[u8]>,
    decrypted: bool,
) -> Result<RpfArchive, RpfError> {
    if !decrypted && header.encryption != 0 {
        return Err(RpfError::Encrypted(header.encryption));
    }
    if header.entries == 0 || header.entries > MAX_ENTRIES {
        return Err(RpfError::Malformed("the table of contents is too large"));
    }
    let count = header.entries as usize;
    let entries_start = 16usize;
    let entries_end = entries_start
        .checked_add(
            count
                .checked_mul(20)
                .ok_or(RpfError::Malformed("the table of contents is too large"))?,
        )
        .ok_or(RpfError::Incomplete)?;
    let entries_data = toc
        .get(entries_start..entries_end)
        .ok_or(RpfError::Incomplete)?;
    let debug_entries_len = count
        .checked_mul(8)
        .ok_or(RpfError::Malformed("the table of contents is too large"))?;
    let debug = debug.filter(|debug| debug.len() >= debug_entries_len);
    let names = debug.map(|debug| {
        let mut names = HashMap::new();
        for name in debug[debug_entries_len..].split(|byte| *byte == 0) {
            if name.is_empty()
                || name.len() > 260
                || !name.iter().all(|byte| (0x20..=0x7E).contains(byte))
            {
                continue;
            }
            let name = String::from_utf8_lossy(name).into_owned();
            names.entry(joaat(&name)).or_insert(name);
        }
        names
    });
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let raw = &entries_data[index * 20..index * 20 + 20];
        let name_hash = be_u32_at(raw, 0);
        let on_disk_size = be_u32_at(raw, 4) & 0x0FFF_FFFF;
        let offset_flags = be_u32_at(raw, 8);
        let size_flags = be_u32_at(raw, 12);
        let ext_flags = be_u32_at(raw, 16);
        let is_dir = offset_flags & 0x8000_0000 != 0;
        let is_resource = size_flags & 0x8000_0000 != 0;
        let extended = ext_flags & 0x8000_0000 != 0;
        let compressed = !extended && size_flags & 0x4000_0000 != 0;
        let kind = if is_dir {
            RpfEntryKind::Directory {
                first: (offset_flags & 0x7FFF_FFFF) as usize,
                count: (size_flags & 0x0FFF_FFFF) as usize,
            }
        } else if is_resource {
            let has_ext = extended;
            let system_size = if has_ext {
                u64::from(ext_flags & 0x3FFF) << 12
            } else {
                u64::from(size_flags & 0x7FF) << (((size_flags >> 11) & 0xF) + 8)
            };
            let graphics_size = if has_ext {
                u64::from((ext_flags >> 14) & 0x3FFF) << 12
            } else {
                u64::from((size_flags >> 15) & 0x7FF) << (((size_flags >> 26) & 0xF) + 8)
            };
            let system_size = system_size.min(u32::MAX as u64) as u32;
            let graphics_size = graphics_size.min(u32::MAX as u64) as u32;
            RpfEntryKind::Resource {
                packed_size: on_disk_size,
                size: system_size.saturating_add(graphics_size),
                offset: u64::from(offset_flags & 0x7FFF_FF00) << 3,
                system_flags: system_size,
                graphics_flags: graphics_size,
            }
        } else {
            RpfEntryKind::Binary {
                packed_size: if compressed { on_disk_size } else { 0 },
                unpacked_size: if compressed {
                    size_flags & 0x3FFF_FFFF
                } else {
                    on_disk_size
                },
                offset: u64::from(offset_flags & 0x7FFF_FFFF) << 3,
                encrypted: false,
            }
        };
        // RPF6 debug names are a NUL-separated pool matched by name hash, not
        // a table indexed by each entry's stored offset.
        let name = if index == 0 {
            String::new()
        } else {
            names
                .as_ref()
                .and_then(|names| names.get(&name_hash))
                .cloned()
                .unwrap_or_else(|| format!("{name_hash:08X}"))
        };
        entries.push(RpfEntry {
            name,
            parent: None,
            kind,
        });
    }
    link_tree(&mut entries)?;
    Ok(RpfArchive { header, entries })
}

fn link_tree(entries: &mut [RpfEntry]) -> Result<(), RpfError> {
    if !entries[0].is_dir() {
        return Err(RpfError::Malformed("the root entry is not a directory"));
    }
    let mut visited = vec![false; entries.len()];
    visited[0] = true;
    let mut stack = vec![0usize];
    while let Some(directory) = stack.pop() {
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
                if visited[child] {
                    return Err(RpfError::Malformed("the directory tree contains a cycle"));
                }
                visited[child] = true;
                stack.push(child);
            }
        }
    }
    // Validate ranges of unreachable directories too; an unrelated delete
    // would otherwise fail later.
    for entry in entries.iter() {
        if let RpfEntryKind::Directory { first, count } = entry.kind
            && first
                .checked_add(count)
                .is_none_or(|end| end > entries.len())
        {
            return Err(RpfError::Malformed("a directory range is out of bounds"));
        }
    }
    Ok(())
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

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn be_u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// Jenkins one-at-a-time, the 32-bit hash RAGE uses for names. The default
/// form ignores ASCII case, as the game's own lookups do.
/// Checks that every non-directory entry's stored bytes fit in the file. The
/// TOC-only parser cannot catch a truncated payload; this does.
pub fn validate_data_ranges(path: &Path, archive: &RpfArchive) -> Result<(), String> {
    let length = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    for entry in &archive.entries {
        let (offset, stored) = match entry.kind {
            RpfEntryKind::Directory { .. } => continue,
            RpfEntryKind::Binary {
                packed_size,
                unpacked_size,
                offset,
                ..
            } => (
                offset,
                u64::from(if packed_size == 0 {
                    unpacked_size
                } else {
                    packed_size
                }),
            ),
            RpfEntryKind::Resource {
                packed_size,
                size,
                offset,
                ..
            } => {
                let stored = if packed_size == RESOURCE_EXTENDED_SIZE {
                    use std::io::{Read as _, Seek as _, SeekFrom};
                    file.seek(SeekFrom::Start(offset))
                        .map_err(|error| error.to_string())?;
                    let mut prefix = [0u8; RESOURCE_PREFIX_BYTES as usize];
                    file.read_exact(&mut prefix)
                        .map_err(|error| error.to_string())?;
                    u64::from(resource_extended_size(&prefix)?)
                } else if packed_size == 0 {
                    u64::from(size) + u64::from(RESOURCE_PREFIX_BYTES)
                } else {
                    u64::from(packed_size)
                };
                (offset, stored)
            }
        };
        if offset.checked_add(stored).is_none_or(|end| end > length) {
            return Err("an entry's data range is outside the archive".into());
        }
    }
    Ok(())
}

/// Reads an RPF7 header and table of contents from disk and parses it. Used to
/// verify a rewritten archive before it replaces the original.
pub fn parse_file(path: &Path) -> Result<RpfArchive, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut head = [0u8; 16];
    file.read_exact(&mut head)
        .map_err(|error| error.to_string())?;
    let header = parse_header(&head).ok_or_else(|| "not an RPF archive".to_owned())?;
    if header.version != RPF7_MAGIC {
        return Err("only RPF7 archives are supported".into());
    }
    let length = toc_length(&header)
        .filter(|length| *length <= MAX_TOC_BYTES)
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let length =
        usize::try_from(length).map_err(|_| "the table of contents is too large".to_owned())?;
    let mut toc = vec![0u8; length];
    toc[..16].copy_from_slice(&head);
    file.read_exact(&mut toc[16..])
        .map_err(|error| error.to_string())?;
    parse(&toc).map_err(|error| error.to_string())
}

/// Reads any supported archive header and table of contents from disk. RPF6
/// debug names are read from their separate offset.
pub fn parse_any_file(path: &Path) -> Result<RpfArchive, String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut head = [0u8; 20];
    let read = file.read(&mut head).map_err(|error| error.to_string())?;
    let header = parse_header(&head[..read]).ok_or_else(|| "not an RPF archive".to_owned())?;
    if !is_readable(&header) {
        return Err("the archive table of contents is encrypted".into());
    }
    let length = toc_length(&header)
        .filter(|length| *length <= MAX_TOC_BYTES)
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let length =
        usize::try_from(length).map_err(|_| "the table of contents is too large".to_owned())?;
    let mut toc = vec![0u8; length];
    file.seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    let debug = if header.version == RPF6_MAGIC && header.debug_offset != 0 {
        file.seek(SeekFrom::Start(header.debug_offset))
            .map_err(|error| error.to_string())?;
        let mut debug = Vec::new();
        file.take(MAX_RPF6_NAMES + 1)
            .read_to_end(&mut debug)
            .map_err(|error| error.to_string())?;
        if debug.len() as u64 > MAX_RPF6_NAMES {
            return Err("the debug names are too large".into());
        }
        Some(debug)
    } else {
        None
    };
    parse_with_debug(&toc, debug.as_deref()).map_err(|error| error.to_string())
}

/// Adjusts one directory range for a plan inserted at `insert_at`. Only the
/// parent directory grows; every directory whose children start at or after the
/// insertion point shifts. Direct children ranges are disjoint, so a boundary
/// insertion at a sibling directory's start must shift that sibling instead of
/// swallowing the new entry.
fn range_after_insert(first: u32, count: u32, insert_at: usize, is_target: bool) -> (u32, u32) {
    if is_target {
        (first, count.saturating_add(1))
    } else if insert_at <= first as usize {
        (first.saturating_add(1), count)
    } else {
        (first, count)
    }
}

fn align_512(value: u64) -> u64 {
    (value + 511) & !511
}

/// The structured form of one RPF7 entry used while rebuilding an archive.
enum PlanKind {
    Directory {
        first: u32,
        count: u32,
    },
    Binary {
        packed_size: u32,
        unpacked_size: u32,
        encrypted: bool,
    },
    Resource {
        packed_size: u32,
        system_flags: u32,
        graphics_flags: u32,
        offset_flag: bool,
    },
}

enum PlanData {
    None,
    Original { offset: u64, stored: u64 },
    New(Vec<u8>),
}

impl PlanData {
    fn stored(&self) -> u64 {
        match self {
            Self::None => 0,
            Self::Original { stored, .. } => *stored,
            Self::New(bytes) => bytes.len() as u64,
        }
    }
}

struct PlanEntry {
    name_offset: usize,
    kind: PlanKind,
    data: PlanData,
}

impl PlanEntry {
    fn is_dir(&self) -> bool {
        matches!(self.kind, PlanKind::Directory { .. })
    }
}

/// Reads an RPF7 archive's entry table and names into a mutable plan.
fn plan_from_archive(
    source: &Path,
    archive: &RpfArchive,
) -> Result<(Vec<u8>, Vec<PlanEntry>), String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    if archive.header.version != RPF7_MAGIC {
        return Err("only RPF7 archives can be rewritten yet".into());
    }
    let count = usize::try_from(archive.header.entries)
        .map_err(|_| "the entry table is too large".to_owned())?;
    if archive.entries.len() != count {
        return Err("the parsed entry count does not match the header".into());
    }
    let entries_len = count
        .checked_mul(16)
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    let names_start = 16usize
        .checked_add(entries_len)
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    let names_end = names_start
        .checked_add(archive.header.size as usize)
        .ok_or_else(|| "the name table is too large".to_owned())?;
    let mut file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    let mut toc = vec![0u8; names_end];
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    let names = toc[names_start..names_end].to_vec();
    let mut plans = Vec::with_capacity(count);
    for index in 0..count {
        let record = &toc[16 + index * 16..16 + (index + 1) * 16];
        let second = u32_at(record, 4);
        let name_offset = if second == DIRECTORY_TAG {
            u32_at(record, 0) as usize
        } else {
            u16_at(record, 0) as usize
        };
        let (kind, data) = match archive.entries[index].kind {
            RpfEntryKind::Directory { first, count } => (
                PlanKind::Directory {
                    first: first as u32,
                    count: count as u32,
                },
                PlanData::None,
            ),
            RpfEntryKind::Binary {
                packed_size,
                unpacked_size,
                offset,
                encrypted,
            } => {
                let stored = if packed_size == 0 {
                    unpacked_size
                } else {
                    packed_size
                };
                (
                    PlanKind::Binary {
                        packed_size,
                        unpacked_size,
                        encrypted,
                    },
                    PlanData::Original {
                        offset,
                        stored: u64::from(stored),
                    },
                )
            }
            RpfEntryKind::Resource {
                packed_size,
                size,
                offset,
                system_flags,
                graphics_flags,
            } => {
                let stored = match packed_size {
                    RESOURCE_EXTENDED_SIZE => {
                        file.seek(SeekFrom::Start(offset))
                            .map_err(|error| error.to_string())?;
                        let mut prefix = [0u8; RESOURCE_PREFIX_BYTES as usize];
                        file.read_exact(&mut prefix)
                            .map_err(|error| error.to_string())?;
                        u64::from(resource_extended_size(&prefix)?)
                    }
                    0 => u64::from(size) + u64::from(RESOURCE_PREFIX_BYTES),
                    packed => u64::from(packed),
                };
                (
                    PlanKind::Resource {
                        packed_size,
                        system_flags,
                        graphics_flags,
                        offset_flag: record[7] & 0x80 != 0,
                    },
                    PlanData::Original { offset, stored },
                )
            }
        };
        plans.push(PlanEntry {
            name_offset,
            kind,
            data,
        });
    }
    Ok((names, plans))
}

/// Serializes a plan into a new RPF7 archive. Untouched entries are copied
/// byte-for-byte from `source`; new entries are stored uncompressed.
fn write_rpf7_plan(
    source: &Path,
    destination: &Path,
    encryption: u32,
    names: &[u8],
    plans: &[PlanEntry],
) -> Result<(), String> {
    use std::io::{BufWriter, Read as _, Seek as _, SeekFrom, Write as _};

    if source
        .canonicalize()
        .ok()
        .zip(destination.canonicalize().ok())
        .is_some_and(|(source, destination)| source == destination)
    {
        return Err("the destination must differ from the source archive".into());
    }
    if plans.is_empty() || !plans[0].is_dir() {
        return Err("the root entry must be a directory".into());
    }
    let count = u32::try_from(plans.len()).map_err(|_| "too many entries".to_owned())?;
    let names_len =
        u32::try_from(names.len()).map_err(|_| "the name table is too large".to_owned())?;
    let entries_len = plans
        .len()
        .checked_mul(16)
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    let toc_len = 16usize
        .checked_add(entries_len)
        .and_then(|value| value.checked_add(names.len()))
        .ok_or_else(|| "the table of contents is too large".to_owned())?;
    let mut records = vec![0u8; entries_len];
    let mut ranges = Vec::with_capacity(plans.len());
    let mut position = align_512(toc_len as u64);
    for (index, plan) in plans.iter().enumerate() {
        let stored = plan.data.stored();
        let offset = position;
        let blocks = offset / 512;
        let record = &mut records[index * 16..index * 16 + 16];
        match &plan.kind {
            PlanKind::Directory { first, count } => {
                if plan.name_offset > u32::MAX as usize {
                    return Err("a directory name offset is too large".into());
                }
                record[0..4].copy_from_slice(&(plan.name_offset as u32).to_le_bytes());
                record[4..8].copy_from_slice(&DIRECTORY_TAG.to_le_bytes());
                record[8..12].copy_from_slice(&first.to_le_bytes());
                record[12..16].copy_from_slice(&count.to_le_bytes());
            }
            PlanKind::Binary {
                packed_size,
                unpacked_size,
                encrypted,
            } => {
                if plan.name_offset > u16::MAX as usize {
                    return Err("the name table is too large for a binary entry".into());
                }
                if blocks > 0x00FF_FFFF {
                    return Err("the archive is too large for 24-bit entry offsets".into());
                }
                let packed =
                    (plan.name_offset as u64) | ((*packed_size as u64) << 16) | (blocks << 40);
                record[0..8].copy_from_slice(&packed.to_le_bytes());
                record[8..12].copy_from_slice(&unpacked_size.to_le_bytes());
                record[12..16].copy_from_slice(&u32::from(*encrypted).to_le_bytes());
            }
            PlanKind::Resource {
                packed_size,
                system_flags,
                graphics_flags,
                offset_flag,
            } => {
                if plan.name_offset > u16::MAX as usize {
                    return Err("the name table is too large for a resource entry".into());
                }
                if blocks > 0x7F_FFFF {
                    return Err("the archive is too large for 23-bit resource offsets".into());
                }
                record[0..2].copy_from_slice(&(plan.name_offset as u16).to_le_bytes());
                record[2] = *packed_size as u8;
                record[3] = (*packed_size >> 8) as u8;
                record[4] = (*packed_size >> 16) as u8;
                record[5] = blocks as u8;
                record[6] = (blocks >> 8) as u8;
                record[7] = (u8::from(*offset_flag) << 7) | ((blocks >> 16) as u8 & 0x7F);
                record[8..12].copy_from_slice(&system_flags.to_le_bytes());
                record[12..16].copy_from_slice(&graphics_flags.to_le_bytes());
            }
        }
        let old_offset = match &plan.data {
            PlanData::Original { offset, .. } => Some(*offset),
            _ => None,
        };
        ranges.push((offset, stored, old_offset));
        position = align_512(offset.saturating_add(stored));
    }

    let mut header = [0u8; 16];
    header[0..4].copy_from_slice(&RPF7_MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&count.to_le_bytes());
    header[8..12].copy_from_slice(&names_len.to_le_bytes());
    header[12..16].copy_from_slice(&encryption.to_le_bytes());

    let mut source_file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    let source_len = source_file
        .metadata()
        .map_err(|error| error.to_string())?
        .len();
    let file = std::fs::File::create(destination).map_err(|error| error.to_string())?;
    let mut out = BufWriter::new(file);
    out.write_all(&header).map_err(|error| error.to_string())?;
    out.write_all(&records).map_err(|error| error.to_string())?;
    out.write_all(names).map_err(|error| error.to_string())?;
    let data_start = align_512(toc_len as u64);
    let mut written = toc_len as u64;
    let padding = data_start - written;
    if padding > 0 {
        out.write_all(&vec![0u8; padding as usize])
            .map_err(|error| error.to_string())?;
        written = data_start;
    }
    let mut buffer = vec![0u8; 64 * 1024];
    for (index, (offset, stored, old_offset)) in ranges.iter().enumerate() {
        if plans[index].is_dir() {
            continue;
        }
        if *offset > written {
            let padding = *offset - written;
            out.write_all(&vec![0u8; padding as usize])
                .map_err(|error| error.to_string())?;
            written = *offset;
        }
        match &plans[index].data {
            PlanData::New(bytes) => {
                out.write_all(bytes).map_err(|error| error.to_string())?;
            }
            PlanData::Original { stored, .. } => {
                let old_offset =
                    old_offset.ok_or_else(|| "a source range is missing".to_owned())?;
                if old_offset.saturating_add(*stored) > source_len {
                    return Err("an entry points past the end of the archive".into());
                }
                source_file
                    .seek(SeekFrom::Start(old_offset))
                    .map_err(|error| error.to_string())?;
                let mut remaining = *stored;
                while remaining > 0 {
                    let chunk = remaining.min(buffer.len() as u64) as usize;
                    source_file
                        .read_exact(&mut buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    out.write_all(&buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    remaining -= chunk as u64;
                }
            }
            PlanData::None => {}
        }
        written = written.saturating_add(*stored);
    }
    out.flush().map_err(|error| error.to_string())?;
    let file = out.into_inner().map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(())
}

/// Rebuilds an unencrypted RPF7 archive into `destination`, replacing one
/// binary entry with `bytes`. All other entry data is copied byte-for-byte.
/// The new entry is stored uncompressed, so no codec is needed.
pub fn replace_rpf7_entry(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    entry_index: usize,
    bytes: &[u8],
) -> Result<(), String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    if bytes.len() > u32::MAX as usize {
        return Err("the replacement file is too large".into());
    }
    match archive.entries.get(entry_index).map(|entry| entry.kind) {
        Some(RpfEntryKind::Binary { encrypted, .. }) if !encrypted => {}
        Some(RpfEntryKind::Binary { .. }) => {
            return Err("encrypted entries cannot be replaced".into());
        }
        _ => return Err("only binary entries can be replaced yet".into()),
    }
    let (names, mut plans) = plan_from_archive(source, archive)?;
    plans[entry_index].kind = PlanKind::Binary {
        packed_size: 0,
        unpacked_size: bytes.len() as u32,
        encrypted: false,
    };
    plans[entry_index].data = PlanData::New(bytes.to_vec());
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &plans,
    )
}

/// Rebuilds an unencrypted RPF7 archive, replacing one resource entry with a
/// standalone RSC7 file. The file is stored uncompressed with its own header,
/// and the entry's system and graphics flags are taken from that header.
pub fn replace_rpf7_resource(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    entry_index: usize,
    bytes: &[u8],
) -> Result<(), String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    match archive.entries.get(entry_index).map(|entry| entry.kind) {
        Some(RpfEntryKind::Resource { .. }) => {}
        Some(_) => return Err("only resource entries can be replaced this way".into()),
        None => return Err("the entry index is out of range".into()),
    }
    let (system_flags, graphics_flags, body) = rsc7_parts(bytes)?;
    let expected = resource_size_from_flags(system_flags)
        .checked_add(resource_size_from_flags(graphics_flags))
        .ok_or_else(|| "the resource is too large".to_owned())?;
    if body.len() as u64 != expected {
        return Err("the resource body size does not match its header".into());
    }
    let (names, mut plans) = plan_from_archive(source, archive)?;
    plans[entry_index].kind = PlanKind::Resource {
        packed_size: 0,
        system_flags,
        graphics_flags,
        offset_flag: true,
    };
    plans[entry_index].data = PlanData::New(bytes.to_vec());
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &plans,
    )
}

/// Splits a standalone RSC7 file into its flags and body, rejecting headers
/// whose version does not match the page flags.
fn rsc7_parts(bytes: &[u8]) -> Result<(u32, u32, &[u8]), String> {
    if bytes.len() < 16 || &bytes[..4] != b"RSC7" {
        return Err("the replacement is not an RSC7 resource file".into());
    }
    let version = u32_at(bytes, 4);
    let system_flags = u32_at(bytes, 8);
    let graphics_flags = u32_at(bytes, 12);
    let expected_version = ((system_flags >> 28) << 4) | ((graphics_flags >> 28) & 0xF);
    if version != expected_version {
        return Err("the resource version does not match its flags".into());
    }
    Ok((system_flags, graphics_flags, &bytes[16..]))
}

/// Removes one entry, or a directory and its whole subtree, and rebuilds the
/// archive. Names are left in the name pool even when unused.
pub fn delete_rpf7_entry(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    entry_index: usize,
) -> Result<(), String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    let count = archive.entries.len();
    if entry_index == 0 || entry_index >= count {
        return Err("the root entry cannot be deleted".into());
    }
    let mut children = vec![Vec::new(); count];
    for (index, entry) in archive.entries.iter().enumerate() {
        if let Some(parent) = entry.parent
            && parent < count
        {
            children[parent].push(index);
        }
    }
    let mut remove = vec![false; count];
    let mut stack = vec![entry_index];
    while let Some(index) = stack.pop() {
        if remove[index] {
            continue;
        }
        remove[index] = true;
        stack.extend(children[index].iter().copied());
    }
    let mut kept_prefix = vec![0usize; count + 1];
    for index in 0..count {
        kept_prefix[index + 1] = kept_prefix[index] + usize::from(!remove[index]);
    }
    let (names, plans) = plan_from_archive(source, archive)?;
    let mut kept = Vec::with_capacity(kept_prefix[count]);
    for (index, plan) in plans.into_iter().enumerate() {
        if remove[index] {
            continue;
        }
        let PlanEntry {
            name_offset,
            kind,
            data,
        } = plan;
        match kind {
            PlanKind::Directory { first, count } => {
                let start = first as usize;
                let end = start
                    .checked_add(count as usize)
                    .filter(|end| *end <= archive.entries.len())
                    .ok_or_else(|| "a directory range is out of bounds".to_owned())?;
                kept.push(PlanEntry {
                    name_offset,
                    kind: PlanKind::Directory {
                        first: kept_prefix[start] as u32,
                        count: (kept_prefix[end] - kept_prefix[start]) as u32,
                    },
                    data: PlanData::None,
                });
            }
            kind => kept.push(PlanEntry {
                name_offset,
                kind,
                data,
            }),
        }
    }
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &kept,
    )
}

/// Adds one uncompressed binary file to a directory and rebuilds the archive.
/// Returns the new entry's index.
pub fn add_rpf7_file(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    parent: usize,
    name: &str,
    bytes: Vec<u8>,
) -> Result<usize, String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    if bytes.len() > u32::MAX as usize {
        return Err("the file is too large".into());
    }
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name.chars().any(|ch| {
            ch == '/'
                || ch == '\\'
                || ch == '\0'
                || ch.is_control()
                || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return Err("choose a valid entry name".into());
    }
    let (first, count) = match archive.entries.get(parent).map(|entry| entry.kind) {
        Some(RpfEntryKind::Directory { first, count }) => (first, count),
        _ => return Err("the target is not a directory".into()),
    };
    if archive
        .entries
        .iter()
        .any(|entry| entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(name))
    {
        return Err("an entry with that name already exists".into());
    }
    let (mut names, mut plans) = plan_from_archive(source, archive)?;
    let name_offset = names.len();
    if name_offset > u16::MAX as usize {
        return Err("the name table is too large".into());
    }
    names.extend_from_slice(name.as_bytes());
    names.push(0);
    let insert_at = first
        .checked_add(count)
        .filter(|index| *index <= plans.len())
        .ok_or_else(|| "the directory range is out of bounds".to_owned())?;
    for (index, plan) in plans.iter_mut().enumerate() {
        if let PlanKind::Directory { first, count } = &mut plan.kind {
            (*first, *count) = range_after_insert(*first, *count, insert_at, index == parent);
        }
    }
    plans.insert(
        insert_at,
        PlanEntry {
            name_offset,
            kind: PlanKind::Binary {
                packed_size: 0,
                unpacked_size: bytes.len() as u32,
                encrypted: false,
            },
            data: PlanData::New(bytes),
        },
    );
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &plans,
    )?;
    Ok(insert_at)
}

/// Adds one uncompressed resource entry to a directory and rebuilds the
/// archive. `bytes` must be a standalone RSC7 file; the table's flags are
/// taken from its header. Returns the new entry's index.
pub fn add_rpf7_resource(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    parent: usize,
    name: &str,
    bytes: Vec<u8>,
) -> Result<usize, String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name.chars().any(|ch| {
            ch == '/'
                || ch == '\\'
                || ch == '\0'
                || ch.is_control()
                || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return Err("choose a valid entry name".into());
    }
    let (first, count) = match archive.entries.get(parent).map(|entry| entry.kind) {
        Some(RpfEntryKind::Directory { first, count }) => (first, count),
        _ => return Err("the target is not a directory".into()),
    };
    if archive
        .entries
        .iter()
        .any(|entry| entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(name))
    {
        return Err("an entry with that name already exists".into());
    }
    let (system_flags, graphics_flags, body) = rsc7_parts(&bytes)?;
    let expected = resource_size_from_flags(system_flags)
        .checked_add(resource_size_from_flags(graphics_flags))
        .ok_or_else(|| "the resource is too large".to_owned())?;
    if body.len() as u64 != expected {
        return Err("the resource body size does not match its header".into());
    }
    let (mut names, mut plans) = plan_from_archive(source, archive)?;
    let name_offset = names.len();
    if name_offset > u16::MAX as usize {
        return Err("the name table is too large".into());
    }
    names.extend_from_slice(name.as_bytes());
    names.push(0);
    let insert_at = first
        .checked_add(count)
        .filter(|index| *index <= plans.len())
        .ok_or_else(|| "the directory range is out of bounds".to_owned())?;
    for (index, plan) in plans.iter_mut().enumerate() {
        if let PlanKind::Directory { first, count } = &mut plan.kind {
            (*first, *count) = range_after_insert(*first, *count, insert_at, index == parent);
        }
    }
    plans.insert(
        insert_at,
        PlanEntry {
            name_offset,
            kind: PlanKind::Resource {
                packed_size: 0,
                system_flags,
                graphics_flags,
                offset_flag: true,
            },
            data: PlanData::New(bytes),
        },
    );
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &plans,
    )?;
    Ok(insert_at)
}

/// A resource file VICE can store in RSC5-era archives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsc5Parts {
    pub resource_type: u32,
    pub flags: u32,
}

/// Reads the 14-byte RSC5 header that precedes a legacy resource's body.
pub fn rsc5_parts(bytes: &[u8]) -> Result<Rsc5Parts, String> {
    if bytes.len() < 14 || u32_at(bytes, 0) != 0x0543_5352 {
        return Err("the replacement is not an RSC5 resource file".into());
    }
    Ok(Rsc5Parts {
        resource_type: u32_at(bytes, 4),
        flags: u32_at(bytes, 8),
    })
}

/// What a legacy archive edit stores for a new or replacement entry.
pub enum LegacyNew {
    Binary(Vec<u8>),
    /// A complete standalone RSC5 file; its header supplies type and flags.
    Resource(Vec<u8>),
}

enum LegacyKind {
    Directory {
        first: u32,
        count: u32,
    },
    Binary {
        compressed: bool,
        stored: u32,
        unpacked: u32,
    },
    Resource {
        stored: u32,
        resource_type: u32,
        flags: u32,
    },
}

struct LegacyPlan {
    name: String,
    kind: LegacyKind,
    data: PlanData,
}

fn plan_from_legacy(source: &Path, archive: &RpfArchive) -> Result<Vec<LegacyPlan>, String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let version = archive.header.version;
    let count = archive.entries.len();
    let entry_size = if version == RPF6_MAGIC { 20 } else { 16 };
    let start = if version == RPF6_MAGIC { 16 } else { 0x800 };
    let toc_len = count
        .checked_mul(entry_size)
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    let mut file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(start as u64))
        .map_err(|error| error.to_string())?;
    let mut toc = vec![0u8; toc_len];
    file.read_exact(&mut toc)
        .map_err(|error| error.to_string())?;
    let mut plans = Vec::with_capacity(count);
    for (index, entry) in archive.entries.iter().enumerate() {
        let raw = &toc[index * entry_size..(index + 1) * entry_size];
        let (field4, offset_field, flags_field) = if version == RPF6_MAGIC {
            (be_u32_at(raw, 4), be_u32_at(raw, 8), be_u32_at(raw, 12))
        } else {
            (u32_at(raw, 4), u32_at(raw, 8), u32_at(raw, 12))
        };
        let (kind, data) = match entry.kind {
            RpfEntryKind::Directory { first, count } => (
                LegacyKind::Directory {
                    first: first as u32,
                    count: count as u32,
                },
                PlanData::None,
            ),
            RpfEntryKind::Binary { .. } => {
                let (compressed, stored, unpacked) = if version == RPF6_MAGIC {
                    let on_disk = field4 & 0x0FFF_FFFF;
                    let compressed = flags_field & 0x4000_0000 != 0;
                    (
                        compressed,
                        on_disk,
                        if compressed {
                            flags_field & 0x3FFF_FFFF
                        } else {
                            on_disk
                        },
                    )
                } else {
                    let compressed = flags_field & 0x4000_0000 != 0;
                    (
                        compressed,
                        if compressed {
                            flags_field & 0x3FFF_FFFF
                        } else {
                            field4
                        },
                        field4,
                    )
                };
                (
                    LegacyKind::Binary {
                        compressed,
                        stored,
                        unpacked,
                    },
                    PlanData::Original {
                        offset: legacy_entry_offset(version, offset_field, false),
                        stored: u64::from(stored),
                    },
                )
            }
            RpfEntryKind::Resource { .. } => {
                let (stored, resource_type, flags) = if version == RPF6_MAGIC {
                    (field4 & 0x0FFF_FFFF, 0, flags_field & 0x3FFF_FFFF)
                } else {
                    (field4, offset_field & 0xFF, flags_field & 0x3FFF_FFFF)
                };
                (
                    LegacyKind::Resource {
                        stored,
                        resource_type,
                        flags,
                    },
                    PlanData::Original {
                        offset: legacy_entry_offset(version, offset_field, true),
                        stored: u64::from(stored),
                    },
                )
            }
        };
        plans.push(LegacyPlan {
            name: entry.name.clone(),
            kind,
            data,
        });
    }
    Ok(plans)
}

fn legacy_entry_offset(version: u32, offset_field: u32, resource: bool) -> u64 {
    match version {
        RPF6_MAGIC => u64::from(offset_field & 0x7FFF_FFFF) << 3,
        RPF4_MAGIC => {
            let mask = if resource { 0x7FFF_FF00 } else { 0x7FFF_FFFF };
            u64::from(offset_field & mask) << 3
        }
        _ => u64::from(offset_field & 0x7FFF_FF00),
    }
}

fn legacy_max_stored(version: u32) -> u64 {
    if version == RPF6_MAGIC {
        0x0FFF_FFFF
    } else {
        u64::from(u32::MAX)
    }
}

fn legacy_name_hash(name: &str) -> u32 {
    if name.is_empty() {
        0
    } else if name.len() == 8 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        u32::from_str_radix(name, 16).unwrap_or_else(|_| joaat(name))
    } else {
        joaat(name)
    }
}

pub(crate) fn valid_entry_name(name: &str) -> bool {
    !(name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name.chars().any(|ch| {
            ch == '/'
                || ch == '\\'
                || ch == '\0'
                || ch.is_control()
                || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*')
        }))
}

fn new_legacy_plan(version: u32, name: String, entry: LegacyNew) -> Result<LegacyPlan, String> {
    if !valid_entry_name(&name) {
        return Err("choose a valid entry name".into());
    }
    let (kind, data) = match entry {
        LegacyNew::Binary(bytes) => {
            if bytes.len() as u64 > legacy_max_stored(version) {
                return Err("the file is too large".into());
            }
            (
                LegacyKind::Binary {
                    compressed: false,
                    stored: bytes.len() as u32,
                    unpacked: bytes.len() as u32,
                },
                PlanData::New(bytes),
            )
        }
        LegacyNew::Resource(bytes) => {
            let parts = rsc5_parts(&bytes)?;
            if bytes.len() as u64 > legacy_max_stored(version) {
                return Err("the resource is too large".into());
            }
            (
                LegacyKind::Resource {
                    stored: bytes.len() as u32,
                    resource_type: parts.resource_type,
                    flags: parts.flags,
                },
                PlanData::New(bytes),
            )
        }
    };
    Ok(LegacyPlan { name, kind, data })
}

/// Rebuilds an RPF2, RPF3, or RPF6 archive from a legacy plan. Untouched
/// entries keep their stored bytes; new entries are stored uncompressed.
fn write_legacy_plan(
    source: &Path,
    destination: &Path,
    version: u32,
    plans: &[LegacyPlan],
) -> Result<(), String> {
    use std::io::{BufWriter, Read as _, Seek as _, SeekFrom, Write as _};

    if !matches!(version, RPF2_MAGIC | RPF3_MAGIC | RPF4_MAGIC | RPF6_MAGIC) {
        return Err("this archive version cannot be written".into());
    }
    if plans.is_empty() || !matches!(plans[0].kind, LegacyKind::Directory { .. }) {
        return Err("the root entry must be a directory".into());
    }
    let count = u32::try_from(plans.len()).map_err(|_| "too many entries".to_owned())?;
    let entry_size = if version == RPF6_MAGIC { 20 } else { 16 };
    let entries_len = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(entry_size))
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    let mut name_table = vec![0u8];
    let mut name_offsets = vec![0usize; plans.len()];
    if version == RPF2_MAGIC || version == RPF4_MAGIC {
        let mut seen = HashMap::<String, usize>::new();
        for (index, plan) in plans.iter().enumerate() {
            if plan.name.is_empty() {
                continue;
            }
            if let Some(offset) = seen.get(&plan.name) {
                name_offsets[index] = *offset;
                continue;
            }
            let offset = name_table.len();
            name_table.extend_from_slice(plan.name.as_bytes());
            name_table.push(0);
            seen.insert(plan.name.clone(), offset);
            name_offsets[index] = offset;
        }
    }
    let toc_size = entries_len
        .checked_add(if version == RPF2_MAGIC || version == RPF4_MAGIC {
            name_table.len()
        } else {
            0
        })
        .ok_or_else(|| "the entry table is too large".to_owned())?;
    if u64::try_from(toc_size).unwrap_or(u64::MAX) > u64::from(MAX_NAMES) {
        return Err("the entry table is too large".into());
    }
    let toc_end = if version == RPF6_MAGIC {
        16 + entries_len
    } else {
        0x800 + toc_size
    };
    let data_start = align_bytes(toc_end as u64, 0x800);
    let mut offsets = vec![0u64; plans.len()];
    let mut position = data_start;
    for (index, plan) in plans.iter().enumerate() {
        if matches!(plan.kind, LegacyKind::Directory { .. }) {
            continue;
        }
        let stored = plan.data.stored();
        if stored > legacy_max_stored(version) {
            return Err("the file is too large".into());
        }
        offsets[index] = position;
        position = align_bytes(position.saturating_add(stored), 0x800);
    }
    if version != RPF6_MAGIC && position > 0x7FFF_FFFF {
        return Err("the archive is too large for 31-bit entry offsets".into());
    }
    let mut records = vec![0u8; entries_len];
    for (index, plan) in plans.iter().enumerate() {
        let raw = &mut records[index * entry_size..(index + 1) * entry_size];
        let name_value = if version == RPF2_MAGIC {
            name_offsets[index] as u32
        } else {
            legacy_name_hash(&plan.name)
        };
        if version == RPF6_MAGIC {
            let offset_units = u32::try_from(offsets[index] >> 3)
                .map_err(|_| "the archive is too large".to_owned())?;
            match plan.kind {
                LegacyKind::Directory { first, count } => {
                    raw[0..4].copy_from_slice(&name_value.to_be_bytes());
                    raw[8..12].copy_from_slice(&(0x8000_0000 | first).to_be_bytes());
                    raw[12..16].copy_from_slice(&count.to_be_bytes());
                }
                LegacyKind::Binary {
                    compressed,
                    stored,
                    unpacked,
                } => {
                    raw[0..4].copy_from_slice(&name_value.to_be_bytes());
                    raw[4..8].copy_from_slice(&(stored & 0x0FFF_FFFF).to_be_bytes());
                    raw[8..12].copy_from_slice(&offset_units.to_be_bytes());
                    let flags = if compressed {
                        0x4000_0000 | (unpacked & 0x3FFF_FFFF)
                    } else {
                        0
                    };
                    raw[12..16].copy_from_slice(&flags.to_be_bytes());
                }
                LegacyKind::Resource { stored, flags, .. } => {
                    raw[0..4].copy_from_slice(&name_value.to_be_bytes());
                    raw[4..8].copy_from_slice(&(stored & 0x0FFF_FFFF).to_be_bytes());
                    raw[8..12].copy_from_slice(&offset_units.to_be_bytes());
                    raw[12..16]
                        .copy_from_slice(&(0x8000_0000 | (flags & 0x3FFF_FFFF)).to_be_bytes());
                }
            }
            continue;
        }
        if version == RPF4_MAGIC {
            let name_value = name_offsets[index] as u32;
            raw[0..4].copy_from_slice(&name_value.to_le_bytes());
            let offset_units = u32::try_from(offsets[index] >> 3)
                .map_err(|_| "the archive is too large".to_owned())?;
            match plan.kind {
                LegacyKind::Directory { first, count } => {
                    raw[8..12].copy_from_slice(&(0x8000_0000 | first).to_le_bytes());
                    raw[12..16].copy_from_slice(&count.to_le_bytes());
                }
                LegacyKind::Binary {
                    compressed,
                    stored,
                    unpacked,
                } => {
                    raw[4..8].copy_from_slice(&unpacked.to_le_bytes());
                    raw[8..12].copy_from_slice(&offset_units.to_le_bytes());
                    let flags = if compressed {
                        0x4000_0000 | (stored & 0x3FFF_FFFF)
                    } else {
                        0
                    };
                    raw[12..16].copy_from_slice(&flags.to_le_bytes());
                }
                LegacyKind::Resource {
                    stored,
                    resource_type,
                    flags,
                } => {
                    raw[4..8].copy_from_slice(&stored.to_le_bytes());
                    raw[8..12]
                        .copy_from_slice(&(offset_units | (resource_type & 0xFF)).to_le_bytes());
                    raw[12..16]
                        .copy_from_slice(&(0x8000_0000 | (flags & 0x3FFF_FFFF)).to_le_bytes());
                }
            }
            continue;
        }
        raw[0..4].copy_from_slice(&name_value.to_le_bytes());
        match plan.kind {
            LegacyKind::Directory { first, count } => {
                raw[8..12].copy_from_slice(&(0x8000_0000 | first).to_le_bytes());
                raw[12..16].copy_from_slice(&count.to_le_bytes());
            }
            LegacyKind::Binary {
                compressed,
                stored,
                unpacked,
            } => {
                raw[4..8].copy_from_slice(&unpacked.to_le_bytes());
                raw[8..12].copy_from_slice(&(offsets[index] as u32).to_le_bytes());
                let flags = if compressed {
                    0x4000_0000 | (stored & 0x3FFF_FFFF)
                } else {
                    0
                };
                raw[12..16].copy_from_slice(&flags.to_le_bytes());
            }
            LegacyKind::Resource {
                stored,
                resource_type,
                flags,
            } => {
                if offsets[index] > 0x7FFF_FF00 {
                    return Err("the archive is too large for resource offsets".into());
                }
                raw[4..8].copy_from_slice(&stored.to_le_bytes());
                let offset = offsets[index] as u32;
                raw[8..12].copy_from_slice(&(offset | (resource_type & 0xFF)).to_le_bytes());
                raw[12..16].copy_from_slice(&(0xC000_0000 | (flags & 0x3FFF_FFFF)).to_le_bytes());
            }
        }
    }
    let debug = if version == RPF6_MAGIC {
        let mut debug = Vec::new();
        for plan in plans {
            let hash = legacy_name_hash(&plan.name);
            debug.extend_from_slice(&hash.to_be_bytes());
            debug.extend_from_slice(&0u32.to_be_bytes());
        }
        let mut seen = std::collections::HashSet::new();
        for plan in plans.iter().skip(1) {
            if plan.name.is_empty()
                || (plan.name.len() == 8 && plan.name.bytes().all(|byte| byte.is_ascii_hexdigit()))
                || !seen.insert(plan.name.clone())
            {
                continue;
            }
            debug.extend_from_slice(plan.name.as_bytes());
            debug.push(0);
        }
        Some(debug)
    } else {
        None
    };
    let debug_start = if debug.is_some() {
        align_bytes(position, 8)
    } else {
        0
    };

    let mut source_file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    let source_len = source_file
        .metadata()
        .map_err(|error| error.to_string())?
        .len();
    let unknown = if version == RPF6_MAGIC {
        0
    } else {
        let mut head = [0u8; 20];
        source_file
            .seek(SeekFrom::Start(0))
            .map_err(|error| error.to_string())?;
        source_file
            .read_exact(&mut head)
            .map_err(|error| error.to_string())?;
        u32_at(&head, 12)
    };
    let file = std::fs::File::create(destination).map_err(|error| error.to_string())?;
    let mut out = BufWriter::new(file);
    if version == RPF6_MAGIC {
        out.write_all(&RPF6_MAGIC.to_le_bytes())
            .map_err(|error| error.to_string())?;
        out.write_all(&count.to_be_bytes())
            .map_err(|error| error.to_string())?;
        out.write_all(&(u32::try_from(debug_start >> 3).unwrap_or(0)).to_be_bytes())
            .map_err(|error| error.to_string())?;
        out.write_all(&0u32.to_be_bytes())
            .map_err(|error| error.to_string())?;
    } else {
        let header = [
            version.to_le_bytes(),
            u32::try_from(toc_size)
                .map_err(|_| "the entry table is too large".to_owned())?
                .to_le_bytes(),
            count.to_le_bytes(),
            unknown.to_le_bytes(),
            0u32.to_le_bytes(),
        ]
        .concat();
        out.write_all(&header).map_err(|error| error.to_string())?;
        out.write_all(&vec![0u8; 0x800 - header.len()])
            .map_err(|error| error.to_string())?;
    }
    out.write_all(&records).map_err(|error| error.to_string())?;
    if version == RPF2_MAGIC || version == RPF4_MAGIC {
        out.write_all(&name_table)
            .map_err(|error| error.to_string())?;
    }
    let mut written = if version == RPF6_MAGIC {
        16 + entries_len as u64
    } else {
        0x800 + toc_size as u64
    };
    let mut buffer = vec![0u8; 64 * 1024];
    for (index, plan) in plans.iter().enumerate() {
        if matches!(plan.kind, LegacyKind::Directory { .. }) {
            continue;
        }
        let offset = offsets[index];
        if offset < written {
            return Err("entry data overlaps the table of contents".into());
        }
        if offset > written {
            out.write_all(&vec![0u8; (offset - written) as usize])
                .map_err(|error| error.to_string())?;
            written = offset;
        }
        match &plan.data {
            PlanData::New(bytes) => {
                out.write_all(bytes).map_err(|error| error.to_string())?;
                written = written.saturating_add(bytes.len() as u64);
            }
            PlanData::Original { offset, stored } => {
                if offset.saturating_add(*stored) > source_len {
                    return Err("an entry points past the end of the archive".into());
                }
                source_file
                    .seek(SeekFrom::Start(*offset))
                    .map_err(|error| error.to_string())?;
                let mut remaining = *stored;
                while remaining > 0 {
                    let chunk = remaining.min(buffer.len() as u64) as usize;
                    source_file
                        .read_exact(&mut buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    out.write_all(&buffer[..chunk])
                        .map_err(|error| error.to_string())?;
                    remaining -= chunk as u64;
                }
                written = written.saturating_add(*stored);
            }
            PlanData::None => {}
        }
    }
    if let Some(debug) = debug {
        if debug_start > written {
            out.write_all(&vec![0u8; (debug_start - written) as usize])
                .map_err(|error| error.to_string())?;
        }
        out.write_all(&debug).map_err(|error| error.to_string())?;
    }
    out.flush().map_err(|error| error.to_string())?;
    let file = out.into_inner().map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(())
}

fn align_bytes(value: u64, to: u64) -> u64 {
    value.div_ceil(to) * to
}

fn legacy_insert(
    plans: &mut Vec<LegacyPlan>,
    parent: usize,
    plan: LegacyPlan,
) -> Result<usize, String> {
    let (first, count) = match plans.get(parent).map(|plan| &plan.kind) {
        Some(LegacyKind::Directory { first, count }) => (*first, *count),
        _ => return Err("the target is not a directory".into()),
    };
    let insert_at = first
        .checked_add(count)
        .filter(|index| *index as usize <= plans.len())
        .ok_or_else(|| "the directory range is out of bounds".to_owned())?
        as usize;
    for (index, entry) in plans.iter_mut().enumerate() {
        if let LegacyKind::Directory { first, count } = &mut entry.kind {
            (*first, *count) = range_after_insert(*first, *count, insert_at, index == parent);
        }
    }
    plans.insert(insert_at, plan);
    Ok(insert_at)
}

/// Replaces one binary or resource entry in an RPF2/RPF3/RPF6 archive.
pub fn replace_legacy_entry(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    entry_index: usize,
    entry: LegacyNew,
) -> Result<(), String> {
    let version = archive.header.version;
    let mut plans = plan_from_legacy(source, archive)?;
    let plan = plans
        .get_mut(entry_index)
        .ok_or_else(|| "the entry index is out of range".to_owned())?;
    match (&plan.kind, entry) {
        (LegacyKind::Binary { .. }, LegacyNew::Binary(bytes)) => {
            if bytes.len() as u64 > legacy_max_stored(version) {
                return Err("the file is too large".into());
            }
            let len = u32::try_from(bytes.len()).map_err(|_| "the file is too large".to_owned())?;
            plan.kind = LegacyKind::Binary {
                compressed: false,
                stored: len,
                unpacked: len,
            };
            plan.data = PlanData::New(bytes);
        }
        (LegacyKind::Resource { .. }, LegacyNew::Resource(bytes)) => {
            let parts = rsc5_parts(&bytes)?;
            if bytes.len() as u64 > legacy_max_stored(version) {
                return Err("the resource is too large".into());
            }
            plan.kind = LegacyKind::Resource {
                stored: u32::try_from(bytes.len())
                    .map_err(|_| "the resource is too large".to_owned())?,
                resource_type: parts.resource_type,
                flags: parts.flags,
            };
            plan.data = PlanData::New(bytes);
        }
        _ => return Err("the entry type does not match the replacement".into()),
    }
    write_legacy_plan(source, destination, version, &plans)
}

/// Adds one binary or resource entry to an RPF2/RPF3/RPF6 archive.
pub fn add_legacy_entry(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    parent: usize,
    name: &str,
    entry: LegacyNew,
) -> Result<usize, String> {
    if archive
        .entries
        .iter()
        .any(|entry| entry.parent == Some(parent) && entry.name.eq_ignore_ascii_case(name))
    {
        return Err("an entry with that name already exists".into());
    }
    let mut plans = plan_from_legacy(source, archive)?;
    let plan = new_legacy_plan(archive.header.version, name.to_owned(), entry)?;
    let index = legacy_insert(&mut plans, parent, plan)?;
    write_legacy_plan(source, destination, archive.header.version, &plans)?;
    Ok(index)
}

/// Removes one entry or directory subtree from an RPF2/RPF3/RPF6 archive.
pub fn delete_legacy_entry(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    entry_index: usize,
) -> Result<(), String> {
    let count = archive.entries.len();
    if entry_index == 0 || entry_index >= count {
        return Err("the root entry cannot be deleted".into());
    }
    let mut children = vec![Vec::new(); count];
    for (index, entry) in archive.entries.iter().enumerate() {
        if let Some(parent) = entry.parent
            && parent < count
        {
            children[parent].push(index);
        }
    }
    let mut remove = vec![false; count];
    let mut stack = vec![entry_index];
    while let Some(index) = stack.pop() {
        if remove[index] {
            continue;
        }
        remove[index] = true;
        stack.extend(children[index].iter().copied());
    }
    let mut kept_prefix = vec![0usize; count + 1];
    for index in 0..count {
        kept_prefix[index + 1] = kept_prefix[index] + usize::from(!remove[index]);
    }
    let plans = plan_from_legacy(source, archive)?;
    let mut kept = Vec::with_capacity(kept_prefix[count]);
    for (index, plan) in plans.into_iter().enumerate() {
        if remove[index] {
            continue;
        }
        let LegacyPlan { name, kind, data } = plan;
        match kind {
            LegacyKind::Directory { first, count } => {
                let start = first as usize;
                let end = start
                    .checked_add(count as usize)
                    .filter(|end| *end <= archive.entries.len())
                    .ok_or_else(|| "a directory range is out of bounds".to_owned())?;
                kept.push(LegacyPlan {
                    name,
                    kind: LegacyKind::Directory {
                        first: kept_prefix[start] as u32,
                        count: (kept_prefix[end] - kept_prefix[start]) as u32,
                    },
                    data: PlanData::None,
                });
            }
            kind => kept.push(LegacyPlan { name, kind, data }),
        }
    }
    write_legacy_plan(source, destination, archive.header.version, &kept)
}

/// One local file or folder copied into an archive during a batch import.
pub struct ImportItem {
    /// Slash-separated path relative to the archive folder being imported into.
    pub path: String,
    /// `None` creates a folder; `Some` creates or replaces a file.
    pub bytes: Option<Vec<u8>>,
    /// Whether file bytes are a standalone resource (RSC7/RSC5).
    pub resource: bool,
}

/// How a batch import treats an entry name that already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportPolicy {
    Skip,
    Replace,
}

/// Counts reported after a batch import rewrites an archive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub replaced: usize,
    pub skipped: usize,
    pub created_folders: usize,
}

fn validate_import_items(items: &[ImportItem]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let path = item.path.as_str();
        if path.is_empty() || path.len() > 1024 || path.contains('\\') {
            return Err("choose a valid entry path".into());
        }
        if path.split('/').any(|part| !valid_entry_name(part)) {
            return Err("choose a valid entry path".into());
        }
        if !seen.insert(path.to_ascii_lowercase()) {
            return Err(format!("the selection contains duplicate entry: {path}"));
        }
    }
    Ok(())
}

/// Returns the names from the root down to `directory`, excluding the root.
fn archive_dir_components(archive: &RpfArchive, directory: usize) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut current = directory;
    let mut steps = 0usize;
    while current != 0 {
        let entry = archive
            .entries
            .get(current)
            .ok_or_else(|| "the target entry is out of range".to_owned())?;
        if !entry.is_dir() {
            return Err("the target is not a directory".into());
        }
        parts.push(entry.name.clone());
        current = entry
            .parent
            .ok_or_else(|| "the archive contains unreachable entries".to_owned())?;
        steps += 1;
        if steps > archive.entries.len() {
            return Err("the archive contains unreachable entries".to_owned());
        }
    }
    parts.reverse();
    Ok(parts)
}

fn rpf7_plan_name(names: &[u8], offset: usize) -> Result<String, String> {
    let tail = names
        .get(offset..)
        .ok_or_else(|| "a name offset is out of bounds".to_owned())?;
    let end = tail
        .iter()
        .take(256)
        .position(|byte| *byte == 0)
        .ok_or_else(|| "a name is not terminated".to_owned())?;
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

struct Rpf7ImportNode {
    name: String,
    name_offset: Option<usize>,
    kind: Rpf7ImportKind,
}

enum Rpf7ImportKind {
    Directory(Vec<Rpf7ImportNode>),
    File(PlanEntry),
}

#[allow(clippy::too_many_arguments)]
fn build_rpf7_import_node(
    children: &[Vec<usize>],
    names: &[u8],
    plans: &mut [Option<PlanEntry>],
    index: usize,
    depth: usize,
    visited: &mut usize,
) -> Result<Rpf7ImportNode, String> {
    if depth > 256 {
        return Err("the archive directory tree is too deep".into());
    }
    if index >= plans.len() {
        return Err("the archive contains unreachable entries".into());
    }
    *visited += 1;
    let plan = plans[index]
        .take()
        .ok_or_else(|| "the archive contains unreachable entries".to_owned())?;
    let name = rpf7_plan_name(names, plan.name_offset)?;
    match plan.kind {
        PlanKind::Directory { .. } => {
            let mut nodes = Vec::with_capacity(children[index].len());
            for &child in &children[index] {
                nodes.push(build_rpf7_import_node(
                    children,
                    names,
                    plans,
                    child,
                    depth + 1,
                    visited,
                )?);
            }
            Ok(Rpf7ImportNode {
                name,
                name_offset: Some(plan.name_offset),
                kind: Rpf7ImportKind::Directory(nodes),
            })
        }
        _ => {
            if !children[index].is_empty() {
                return Err("a file entry has children".into());
            }
            let offset = plan.name_offset;
            Ok(Rpf7ImportNode {
                name,
                name_offset: Some(offset),
                kind: Rpf7ImportKind::File(plan),
            })
        }
    }
}

fn ensure_rpf7_directory<'a>(
    node: &'a mut Rpf7ImportNode,
    components: &[&str],
    summary: &mut ImportSummary,
    full: &str,
) -> Result<&'a mut Rpf7ImportNode, String> {
    let Some((name, rest)) = components.split_first() else {
        return Ok(node);
    };
    let Rpf7ImportKind::Directory(children) = &mut node.kind else {
        return Err(format!("cannot replace a folder with a file: {full}"));
    };
    let position = match children
        .iter()
        .position(|child| child.name.eq_ignore_ascii_case(name))
    {
        Some(position) => position,
        None => {
            children.push(Rpf7ImportNode {
                name: (*name).to_owned(),
                name_offset: None,
                kind: Rpf7ImportKind::Directory(Vec::new()),
            });
            summary.created_folders += 1;
            children.len() - 1
        }
    };
    if !matches!(children[position].kind, Rpf7ImportKind::Directory(_)) {
        return Err(format!("cannot replace a file with a folder: {full}"));
    }
    ensure_rpf7_directory(&mut children[position], rest, summary, full)
}

fn rpf7_import_file(path: &str, bytes: Vec<u8>, resource: bool) -> Result<PlanEntry, String> {
    let kind = if resource {
        let (system_flags, graphics_flags, body) = rsc7_parts(&bytes)?;
        let expected = resource_size_from_flags(system_flags)
            .checked_add(resource_size_from_flags(graphics_flags))
            .ok_or_else(|| "the resource is too large".to_owned())?;
        if body.len() as u64 != expected {
            return Err(format!(
                "the resource body size does not match its header: {path}"
            ));
        }
        PlanKind::Resource {
            packed_size: 0,
            system_flags,
            graphics_flags,
            offset_flag: true,
        }
    } else {
        if bytes.len() > u32::MAX as usize {
            return Err("the file is too large".into());
        }
        PlanKind::Binary {
            packed_size: 0,
            unpacked_size: bytes.len() as u32,
            encrypted: false,
        }
    };
    Ok(PlanEntry {
        name_offset: 0,
        kind,
        data: PlanData::New(bytes),
    })
}

fn apply_rpf7_import_item(
    base: &mut Rpf7ImportNode,
    item: ImportItem,
    policy: ImportPolicy,
    summary: &mut ImportSummary,
) -> Result<(), String> {
    let ImportItem {
        path,
        bytes,
        resource,
    } = item;
    let components: Vec<&str> = path.split('/').collect();
    if bytes.is_none() {
        ensure_rpf7_directory(base, &components, summary, &path)?;
        return Ok(());
    }
    let Some((name, parents)) = components.split_last() else {
        return Err("choose a valid entry path".into());
    };
    let parent = ensure_rpf7_directory(base, parents, summary, &path)?;
    let Rpf7ImportKind::Directory(children) = &mut parent.kind else {
        return Err(format!("cannot replace a folder with a file: {path}"));
    };
    if let Some(position) = children
        .iter()
        .position(|child| child.name.eq_ignore_ascii_case(name))
    {
        let Rpf7ImportKind::File(existing) = &mut children[position].kind else {
            return Err(format!("cannot replace a folder with a file: {path}"));
        };
        if policy == ImportPolicy::Skip {
            summary.skipped += 1;
            return Ok(());
        }
        let replacement = rpf7_import_file(&path, bytes.expect("file item"), resource)?;
        let compatible = matches!(
            (&existing.kind, &replacement.kind),
            (
                PlanKind::Binary {
                    encrypted: false,
                    ..
                },
                PlanKind::Binary { .. }
            ) | (PlanKind::Resource { .. }, PlanKind::Resource { .. })
        );
        if !compatible {
            return Err(format!(
                "the entry type does not match the replacement: {path}"
            ));
        }
        let name_offset = existing.name_offset;
        existing.kind = replacement.kind;
        existing.data = replacement.data;
        existing.name_offset = name_offset;
        summary.replaced += 1;
    } else {
        let plan = rpf7_import_file(&path, bytes.expect("file item"), resource)?;
        children.push(Rpf7ImportNode {
            name: (*name).to_owned(),
            name_offset: None,
            kind: Rpf7ImportKind::File(plan),
        });
        summary.added += 1;
    }
    Ok(())
}

fn import_name_offset(
    existing: Option<usize>,
    name: &str,
    names: &mut Vec<u8>,
    limit: Option<usize>,
) -> Result<usize, String> {
    if let Some(offset) = existing {
        return Ok(offset);
    }
    let offset = names.len();
    if limit.is_some_and(|limit| offset > limit) {
        return Err("the name table is too large".into());
    }
    names.extend_from_slice(name.as_bytes());
    names.push(0);
    Ok(offset)
}

fn flatten_rpf7_import(
    node: Rpf7ImportNode,
    names: &mut Vec<u8>,
    out: &mut Vec<PlanEntry>,
) -> Result<(), String> {
    let Rpf7ImportKind::Directory(children) = node.kind else {
        return Err("the root entry is not a directory".into());
    };
    let offset = import_name_offset(node.name_offset, &node.name, names, None)?;
    out.push(PlanEntry {
        name_offset: offset,
        kind: PlanKind::Directory { first: 0, count: 0 },
        data: PlanData::None,
    });
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((0usize, children));
    while let Some((directory, children)) = queue.pop_front() {
        let first = out.len();
        let count = children.len();
        for child in children {
            let index = out.len();
            match child.kind {
                Rpf7ImportKind::Directory(grandchildren) => {
                    let offset = import_name_offset(child.name_offset, &child.name, names, None)?;
                    out.push(PlanEntry {
                        name_offset: offset,
                        kind: PlanKind::Directory { first: 0, count: 0 },
                        data: PlanData::None,
                    });
                    queue.push_back((index, grandchildren));
                }
                Rpf7ImportKind::File(mut plan) => {
                    let offset = import_name_offset(
                        child.name_offset,
                        &child.name,
                        names,
                        Some(u16::MAX as usize),
                    )?;
                    plan.name_offset = offset;
                    out.push(plan);
                }
            }
        }
        let first = u32::try_from(first).map_err(|_| "too many entries".to_owned())?;
        let count = u32::try_from(count).map_err(|_| "too many entries".to_owned())?;
        out[directory].kind = PlanKind::Directory { first, count };
    }
    Ok(())
}

/// Adds and/or replaces many files and folders in one RPF7 rewrite. All other
/// entries are copied byte-for-byte, and new/replaced entries are stored
/// uncompressed.
pub fn import_rpf7_items(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    base_dir: usize,
    items: Vec<ImportItem>,
    policy: ImportPolicy,
) -> Result<ImportSummary, String> {
    if !matches!(archive.header.encryption, ENCRYPTION_NONE | ENCRYPTION_OPEN) {
        return Err("the archive table of contents is encrypted".into());
    }
    archive_dir_components(archive, base_dir)?;
    validate_import_items(&items)?;
    let (mut names, plans) = plan_from_archive(source, archive)?;
    let count = plans.len();
    if count == 0 || archive.entries.len() != count || !archive.entries[0].is_dir() {
        return Err("the archive entry table is malformed".into());
    }
    let mut children = vec![Vec::new(); count];
    for (index, entry) in archive.entries.iter().enumerate().skip(1) {
        let parent = entry
            .parent
            .filter(|parent| *parent < count)
            .ok_or_else(|| "the archive contains unreachable entries".to_owned())?;
        children[parent].push(index);
    }
    let mut plans: Vec<Option<PlanEntry>> = plans.into_iter().map(Some).collect();
    let mut visited = 0usize;
    let mut root = build_rpf7_import_node(&children, &names, &mut plans, 0, 0, &mut visited)?;
    if visited != count {
        return Err("the archive contains unreachable entries".into());
    }
    if !matches!(root.kind, Rpf7ImportKind::Directory(_)) {
        return Err("the root entry is not a directory".into());
    }
    let base_parts = archive_dir_components(archive, base_dir)?;
    let base_refs: Vec<&str> = base_parts.iter().map(String::as_str).collect();
    let mut summary = ImportSummary::default();
    let base = ensure_rpf7_directory(&mut root, &base_refs, &mut summary, &base_parts.join("/"))?;
    for item in items {
        apply_rpf7_import_item(base, item, policy, &mut summary)?;
    }
    let mut out_plans = Vec::with_capacity(count);
    flatten_rpf7_import(root, &mut names, &mut out_plans)?;
    write_rpf7_plan(
        source,
        destination,
        archive.header.encryption,
        &names,
        &out_plans,
    )?;
    Ok(summary)
}

struct LegacyImportNode {
    name: String,
    kind: LegacyImportKind,
}

enum LegacyImportKind {
    Directory(Vec<LegacyImportNode>),
    File { kind: LegacyKind, data: PlanData },
}

#[allow(clippy::too_many_arguments)]
fn build_legacy_import_node(
    children: &[Vec<usize>],
    plans: &mut [Option<LegacyPlan>],
    index: usize,
    depth: usize,
    visited: &mut usize,
) -> Result<LegacyImportNode, String> {
    if depth > 256 {
        return Err("the archive directory tree is too deep".into());
    }
    if index >= plans.len() {
        return Err("the archive contains unreachable entries".into());
    }
    *visited += 1;
    let plan = plans[index]
        .take()
        .ok_or_else(|| "the archive contains unreachable entries".to_owned())?;
    match plan.kind {
        LegacyKind::Directory { .. } => {
            let mut nodes = Vec::with_capacity(children[index].len());
            for &child in &children[index] {
                nodes.push(build_legacy_import_node(
                    children,
                    plans,
                    child,
                    depth + 1,
                    visited,
                )?);
            }
            Ok(LegacyImportNode {
                name: plan.name,
                kind: LegacyImportKind::Directory(nodes),
            })
        }
        kind => {
            if !children[index].is_empty() {
                return Err("a file entry has children".into());
            }
            Ok(LegacyImportNode {
                name: plan.name,
                kind: LegacyImportKind::File {
                    kind,
                    data: plan.data,
                },
            })
        }
    }
}

fn ensure_legacy_directory<'a>(
    node: &'a mut LegacyImportNode,
    components: &[&str],
    summary: &mut ImportSummary,
    full: &str,
) -> Result<&'a mut LegacyImportNode, String> {
    let Some((name, rest)) = components.split_first() else {
        return Ok(node);
    };
    let LegacyImportKind::Directory(children) = &mut node.kind else {
        return Err(format!("cannot replace a folder with a file: {full}"));
    };
    let position = match children
        .iter()
        .position(|child| child.name.eq_ignore_ascii_case(name))
    {
        Some(position) => position,
        None => {
            children.push(LegacyImportNode {
                name: (*name).to_owned(),
                kind: LegacyImportKind::Directory(Vec::new()),
            });
            summary.created_folders += 1;
            children.len() - 1
        }
    };
    if !matches!(children[position].kind, LegacyImportKind::Directory(_)) {
        return Err(format!("cannot replace a file with a folder: {full}"));
    }
    ensure_legacy_directory(&mut children[position], rest, summary, full)
}

fn legacy_import_file(
    version: u32,
    name: &str,
    bytes: Vec<u8>,
    resource: bool,
) -> Result<LegacyPlan, String> {
    let entry = if resource {
        LegacyNew::Resource(bytes)
    } else {
        LegacyNew::Binary(bytes)
    };
    new_legacy_plan(version, name.to_owned(), entry)
}

fn apply_legacy_import_item(
    version: u32,
    base: &mut LegacyImportNode,
    item: ImportItem,
    policy: ImportPolicy,
    summary: &mut ImportSummary,
) -> Result<(), String> {
    let ImportItem {
        path,
        bytes,
        resource,
    } = item;
    let components: Vec<&str> = path.split('/').collect();
    if bytes.is_none() {
        ensure_legacy_directory(base, &components, summary, &path)?;
        return Ok(());
    }
    let Some((name, parents)) = components.split_last() else {
        return Err("choose a valid entry path".into());
    };
    let parent = ensure_legacy_directory(base, parents, summary, &path)?;
    let LegacyImportKind::Directory(children) = &mut parent.kind else {
        return Err(format!("cannot replace a folder with a file: {path}"));
    };
    if let Some(position) = children
        .iter()
        .position(|child| child.name.eq_ignore_ascii_case(name))
    {
        let LegacyImportKind::File { kind, data } = &mut children[position].kind else {
            return Err(format!("cannot replace a folder with a file: {path}"));
        };
        if policy == ImportPolicy::Skip {
            summary.skipped += 1;
            return Ok(());
        }
        let replacement = legacy_import_file(version, name, bytes.expect("file item"), resource)?;
        let compatible = matches!(
            (&*kind, &replacement.kind),
            (LegacyKind::Binary { .. }, LegacyKind::Binary { .. })
                | (LegacyKind::Resource { .. }, LegacyKind::Resource { .. })
        );
        if !compatible {
            return Err(format!(
                "the entry type does not match the replacement: {path}"
            ));
        }
        *kind = replacement.kind;
        *data = replacement.data;
        summary.replaced += 1;
    } else {
        let plan = legacy_import_file(version, name, bytes.expect("file item"), resource)?;
        children.push(LegacyImportNode {
            name: (*name).to_owned(),
            kind: LegacyImportKind::File {
                kind: plan.kind,
                data: plan.data,
            },
        });
        summary.added += 1;
    }
    Ok(())
}

fn flatten_legacy_import(node: LegacyImportNode, out: &mut Vec<LegacyPlan>) -> Result<(), String> {
    let LegacyImportKind::Directory(children) = node.kind else {
        return Err("the root entry is not a directory".into());
    };
    out.push(LegacyPlan {
        name: node.name,
        kind: LegacyKind::Directory { first: 0, count: 0 },
        data: PlanData::None,
    });
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((0usize, children));
    while let Some((directory, children)) = queue.pop_front() {
        let first = out.len();
        let count = children.len();
        for child in children {
            let index = out.len();
            match child.kind {
                LegacyImportKind::Directory(grandchildren) => {
                    out.push(LegacyPlan {
                        name: child.name,
                        kind: LegacyKind::Directory { first: 0, count: 0 },
                        data: PlanData::None,
                    });
                    queue.push_back((index, grandchildren));
                }
                LegacyImportKind::File { kind, data } => out.push(LegacyPlan {
                    name: child.name,
                    kind,
                    data,
                }),
            }
        }
        let first = u32::try_from(first).map_err(|_| "too many entries".to_owned())?;
        let count = u32::try_from(count).map_err(|_| "too many entries".to_owned())?;
        out[directory].kind = LegacyKind::Directory { first, count };
    }
    Ok(())
}

/// Adds and/or replaces many files and folders in one legacy RPF rewrite.
/// Untouched entries keep their stored bytes; new/replaced entries are stored
/// uncompressed.
pub fn import_legacy_items(
    source: &Path,
    destination: &Path,
    archive: &RpfArchive,
    base_dir: usize,
    items: Vec<ImportItem>,
    policy: ImportPolicy,
) -> Result<ImportSummary, String> {
    let version = archive.header.version;
    if !matches!(version, RPF2_MAGIC | RPF3_MAGIC | RPF4_MAGIC | RPF6_MAGIC) {
        return Err("this archive version cannot be written".into());
    }
    archive_dir_components(archive, base_dir)?;
    validate_import_items(&items)?;
    let plans = plan_from_legacy(source, archive)?;
    let count = plans.len();
    if count == 0 || archive.entries.len() != count || !archive.entries[0].is_dir() {
        return Err("the archive entry table is malformed".into());
    }
    let mut children = vec![Vec::new(); count];
    for (index, entry) in archive.entries.iter().enumerate().skip(1) {
        let parent = entry
            .parent
            .filter(|parent| *parent < count)
            .ok_or_else(|| "the archive contains unreachable entries".to_owned())?;
        children[parent].push(index);
    }
    let mut plans: Vec<Option<LegacyPlan>> = plans.into_iter().map(Some).collect();
    let mut visited = 0usize;
    let mut root = build_legacy_import_node(&children, &mut plans, 0, 0, &mut visited)?;
    if visited != count {
        return Err("the archive contains unreachable entries".into());
    }
    if !matches!(root.kind, LegacyImportKind::Directory(_)) {
        return Err("the root entry is not a directory".into());
    }
    let base_parts = archive_dir_components(archive, base_dir)?;
    let base_refs: Vec<&str> = base_parts.iter().map(String::as_str).collect();
    let mut summary = ImportSummary::default();
    let base = ensure_legacy_directory(&mut root, &base_refs, &mut summary, &base_parts.join("/"))?;
    for item in items {
        apply_legacy_import_item(version, base, item, policy, &mut summary)?;
    }
    let mut out_plans = Vec::with_capacity(count);
    flatten_legacy_import(root, &mut out_plans)?;
    write_legacy_plan(source, destination, version, &out_plans)?;
    Ok(summary)
}

pub fn joaat(text: &str) -> u32 {
    joaat_with(text, false)
}
/// Archive entries VICE can decode for an inline texture preview.
pub fn texture_preview_extension(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    if extension.eq_ignore_ascii_case("dds") {
        Some("dds")
    } else if extension.eq_ignore_ascii_case("ytd") {
        Some("ytd")
    } else if extension.eq_ignore_ascii_case("wtd") {
        Some("wtd")
    } else {
        None
    }
}

/// Recognises texture content by its leading bytes, for entries whose names
/// were renamed or never had an extension.
pub fn looks_like_texture(head: &[u8]) -> bool {
    head.starts_with(b"DDS ")
        || head.starts_with(b"RSC7")
        || head
            .get(..4)
            .is_some_and(|magic| u32_at(magic, 0) == 0x0543_5352)
}

/// Joaat over the exact bytes, including their case.
pub fn joaat_case_sensitive(text: &str) -> u32 {
    joaat_with(text, true)
}

fn joaat_with(text: &str, case_sensitive: bool) -> u32 {
    let mut hash = 0u32;
    for byte in text.bytes() {
        let byte = if case_sensitive {
            byte
        } else {
            byte.to_ascii_lowercase()
        };
        hash = hash.wrapping_add(u32::from(byte));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

/// A saved outer archive while a nested `.rpf` is open.
pub struct ArchiveLevel {
    pub archive: RpfArchive,
    pub source_bytes: Option<Arc<Vec<u8>>>,
    pub current: usize,
    pub visible: Vec<usize>,
    pub selected: Option<usize>,
    pub selection: Vec<usize>,
    pub anchor: Option<usize>,
    pub query: String,
    pub scroll: UniformListScrollHandle,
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
    /// Lowercase text filter applied to the current folder's names.
    pub query: String,
    /// Child entry indices, folders first then names.
    pub visible: Vec<usize>,
    /// Index into `visible` for the lead row.
    pub selected: Option<usize>,
    /// Archive entry indices selected together, including the lead.
    pub selection: Vec<usize>,
    /// Archive entry index where a Shift range starts.
    pub anchor: Option<usize>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
    /// Decoded texture for the selected entry, without extracting it.
    pub preview: Option<ArchivePreview>,
    /// Drawable or dictionary summary for the selected entry.
    pub model: Option<ArchiveModelPreview>,
    /// Content-sniff results for entries whose names do not say "texture".
    pub texture_candidates: HashMap<usize, bool>,
    /// Bytes of the archive currently shown when it is nested. `None` for the
    /// project file on disk.
    pub source_bytes: Option<Arc<Vec<u8>>>,
    /// Outer archives saved while nested archives are open.
    pub levels: Vec<ArchiveLevel>,
    /// Names of the nested archives from the outermost inward.
    pub nested_labels: Vec<String>,
    /// Entry paths of the nested archives, aligned with `levels`.
    pub nested_paths: Vec<PathBuf>,
}

pub struct ArchivePreview {
    pub entry: usize,
    /// Incremented per request; stale job results are discarded.
    pub generation: u64,
    /// Textures inside the entry, when it is a dictionary. Empty for DDS.
    pub textures: Vec<ArchiveTextureInfo>,
    pub selected_texture: usize,
    pub texture_scroll: UniformListScrollHandle,
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub loading: bool,
}

/// Model metadata read from an archive entry without extracting it.
pub struct ArchiveModelPreview {
    pub entry: usize,
    pub loading: bool,
    pub error: Option<String>,
    pub model: Option<ArchiveModelInfo>,
}

pub enum ArchiveModelInfo {
    Drawable(crate::wdr::WdrMetadata),
    Dictionary(crate::wdr::WddMetadata),
}

#[derive(Clone)]
pub struct ArchiveTextureInfo {
    pub name: String,
    pub width: u16,
    pub height: u16,
}

impl RpfSurface {
    pub fn lead_entry(&self) -> Option<usize> {
        self.selected
            .and_then(|index| self.visible.get(index).copied())
    }

    fn visible_position(&self, entry: usize) -> Option<usize> {
        self.visible.iter().position(|item| *item == entry)
    }

    /// Selects one visible row and clears any extra selection.
    pub fn select(&mut self, index: usize) {
        let Some(&entry) = self.visible.get(index) else {
            return;
        };
        self.selected = Some(index);
        self.selection = vec![entry];
        self.anchor = Some(entry);
    }

    /// Ctrl+click: adds or removes one row from the selection.
    pub fn toggle(&mut self, index: usize) {
        let Some(&entry) = self.visible.get(index) else {
            return;
        };
        if let Some(position) = self.selection.iter().position(|item| *item == entry) {
            if self.selection.len() == 1 {
                return;
            }
            self.selection.remove(position);
            if self.lead_entry() == Some(entry) {
                let lead = *self.selection.last().expect("one row remains");
                self.selected = self.visible_position(lead);
            }
        } else {
            self.selection.push(entry);
            self.selected = Some(index);
        }
        self.anchor = Some(entry);
    }

    /// Shift+click or Shift+Up/Down: selects the visible range from the anchor.
    pub fn extend(&mut self, index: usize) {
        if index >= self.visible.len() {
            return;
        }
        let anchor = self.anchor.or_else(|| self.lead_entry());
        let Some(anchor_position) = anchor.and_then(|anchor| self.visible_position(anchor)) else {
            self.select(index);
            return;
        };
        let (start, end) = if anchor_position <= index {
            (anchor_position, index)
        } else {
            (index, anchor_position)
        };
        self.selection = self.visible[start..=end].to_vec();
        self.selected = Some(index);
    }

    /// Ctrl+A in the archive list: every visible row.
    pub fn select_all(&mut self) {
        if self.visible.is_empty() {
            return;
        }
        if self.selected.is_none() {
            self.selected = Some(0);
        }
        self.selection = self.visible.clone();
        self.anchor = self.lead_entry();
    }

    /// Drops selected rows hidden by a filter or folder change.
    pub fn prune_selection(&mut self) {
        self.selection.retain(|entry| self.visible.contains(entry));
        if let Some(lead) = self.lead_entry()
            && !self.selection.contains(&lead)
        {
            self.selection.push(lead);
        }
        if self
            .anchor
            .is_some_and(|anchor| !self.visible.contains(&anchor))
        {
            self.anchor = self.lead_entry();
        }
    }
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

/// `sorted_children`, keeping only names that contain `query` regardless of
/// case. An empty query keeps everything.
pub fn filtered_children(archive: &RpfArchive, directory: usize, query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    sorted_children(archive, directory)
        .into_iter()
        .filter(|index| {
            query.is_empty() || archive.entries[*index].name.to_lowercase().contains(&query)
        })
        .collect()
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

    fn put_be_u32(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn put_u64(data: &mut [u8], offset: usize, value: u64) {
        data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn sample_rpf4() -> Vec<u8> {
        let names = b"\x00hello.txt\0";
        let mut toc = vec![0u8; 0x800 + 2 * 16 + names.len()];
        put_u32(&mut toc, 0, RPF4_MAGIC);
        put_u32(&mut toc, 4, (2 * 16 + names.len()) as u32);
        put_u32(&mut toc, 8, 2);
        // Root directory: first entry 1, count 1.
        put_u32(&mut toc, 0x800 + 8, 0x8000_0001);
        put_u32(&mut toc, 0x800 + 12, 1);
        // hello.txt at byte offset 0x1000, stored in 8-byte units.
        put_u32(&mut toc, 0x800 + 16, 1);
        put_u32(&mut toc, 0x800 + 20, 5);
        put_u32(&mut toc, 0x800 + 24, (0x1000u32 >> 3) & 0x7FFF_FFFF);
        toc[0x800 + 32..0x800 + 32 + names.len()].copy_from_slice(names);
        let mut file = toc;
        file.resize(0x1000, 0);
        file.extend_from_slice(b"hello");
        file
    }

    #[test]
    fn parses_an_unencrypted_rpf4_archive() {
        let file = sample_rpf4();
        let archive = parse(&file).unwrap();
        assert_eq!(archive.entries.len(), 2);
        assert_eq!(archive.entries[1].name, "hello.txt");
        let RpfEntryKind::Binary {
            unpacked_size,
            offset,
            ..
        } = archive.entries[1].kind
        else {
            panic!("expected a binary entry");
        };
        assert_eq!((unpacked_size, offset), (5, 0x1000));
        assert!(is_readable(&archive.header));
        assert!(is_writable(&archive.header));
    }

    pub(crate) fn sample_img3() -> Vec<u8> {
        let names = b"hello.txt\0";
        let mut file = vec![0u8; IMG3_HEADER_BYTES + IMG3_ROW_BYTES];
        put_u32(&mut file, 0, IMG3_MAGIC);
        put_u32(&mut file, 4, 3);
        put_u32(&mut file, 8, 1);
        put_u32(&mut file, 12, (IMG3_ROW_BYTES + names.len()) as u32);
        put_u16(&mut file, 16, IMG3_ROW_BYTES as u16);
        put_u32(&mut file, 20, 5);
        put_u32(&mut file, 24, 1);
        put_u32(&mut file, 28, 1);
        put_u16(&mut file, 32, 1);
        put_u16(&mut file, 34, 2048 - 5);
        file.extend_from_slice(names);
        file.resize(0x800, 0);
        file.extend_from_slice(b"hello");
        file
    }

    #[test]
    fn parses_an_unencrypted_img3_archive() {
        let file = sample_img3();
        let archive = parse_img3(&file).unwrap();
        assert_eq!(archive.entries.len(), 2);
        assert_eq!(archive.entries[1].name, "hello.txt");
        let spec = archive.entries[1].extract_spec().unwrap();
        assert_eq!(
            (spec.offset, spec.stored_size, spec.output_size),
            (0x800, 5, 5)
        );
        assert!(is_readable(&archive.header));
        assert!(is_writable(&archive.header));
    }

    #[test]
    fn edits_img3_entries() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        std::fs::write(&source, sample_img3()).unwrap();
        let archive = parse_img3(&std::fs::read(&source).unwrap()).unwrap();

        let added = dir.path().join("added.img");
        edit_img3(
            &source,
            &added,
            &archive,
            Img3Edit::Add {
                name: "second.bin".into(),
                bytes: b"second".to_vec(),
                resource: false,
            },
        )
        .unwrap();
        let with_second = parse_img3(&std::fs::read(&added).unwrap()).unwrap();
        assert_eq!(with_second.entries.len(), 3);
        assert_eq!(with_second.entries[2].name, "second.bin");
        assert_eq!(with_second.entries[2].size(), Some(6));

        let replaced = dir.path().join("replaced.img");
        edit_img3(
            &added,
            &replaced,
            &with_second,
            Img3Edit::Replace {
                index: 1,
                bytes: b"replacement".to_vec(),
                resource: false,
            },
        )
        .unwrap();
        let with_replacement = parse_img3(&std::fs::read(&replaced).unwrap()).unwrap();
        assert_eq!(with_replacement.entries[1].size(), Some(11));

        let deleted = dir.path().join("deleted.img");
        edit_img3(
            &replaced,
            &deleted,
            &with_replacement,
            Img3Edit::Delete { index: 2 },
        )
        .unwrap();
        let final_image = parse_img3(&std::fs::read(&deleted).unwrap()).unwrap();
        assert_eq!(final_image.entries.len(), 2);
        assert_eq!(final_image.entries[1].name, "hello.txt");
    }

    #[test]
    fn edits_rpf4_entries() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.rpf");
        std::fs::write(&source, sample_rpf4()).unwrap();
        let archive = parse_any_file(&source).unwrap();

        let added = dir.path().join("added.rpf");
        add_legacy_entry(
            &source,
            &added,
            &archive,
            0,
            "second.bin",
            LegacyNew::Binary(b"second".to_vec()),
        )
        .unwrap();
        let with_second = parse_any_file(&added).unwrap();
        assert_eq!(with_second.entries.len(), 3);
        assert_eq!(with_second.entries[2].name, "second.bin");
        assert_eq!(with_second.entries[2].size(), Some(6));

        let replaced = dir.path().join("replaced.rpf");
        replace_legacy_entry(
            &added,
            &replaced,
            &with_second,
            1,
            LegacyNew::Binary(b"replacement".to_vec()),
        )
        .unwrap();
        let with_replacement = parse_any_file(&replaced).unwrap();
        assert_eq!(with_replacement.entries[1].size(), Some(11));

        let deleted = dir.path().join("deleted.rpf");
        delete_legacy_entry(&replaced, &deleted, &with_replacement, 2).unwrap();
        let final_archive = parse_any_file(&deleted).unwrap();
        assert_eq!(final_archive.entries.len(), 2);
        assert_eq!(final_archive.entries[1].name, "hello.txt");
    }

    #[test]
    fn identifies_rpf4_rpf8_and_rpf9_headers() {
        let mut rpf4 = vec![0u8; 20];
        put_u32(&mut rpf4, 0, RPF4_MAGIC);
        put_u32(&mut rpf4, 4, 0x1234);
        put_u32(&mut rpf4, 8, 7);
        let header = parse_header(&rpf4).expect("RPF4 header");
        assert_eq!((header.size, header.entries), (0x1234, 7));
        assert!(is_readable(&header));
        assert!(is_writable(&header));
        assert_eq!(version_label(RPF4_MAGIC), Some("RPF4"));
        assert_eq!(version_game(RPF4_MAGIC), Some("Max Payne 3"));

        let mut rpf8 = vec![0u8; 272];
        put_u32(&mut rpf8, 0, RPF8_MAGIC);
        put_u32(&mut rpf8, 4, 9);
        put_u32(&mut rpf8, 8, 0x80);
        let header = parse_header(&rpf8).expect("RPF8 header");
        assert_eq!((header.size, header.entries), (0x80, 9));
        assert!(!is_readable(&header));
        assert_eq!(version_label(RPF8_MAGIC), Some("RPF8"));
        assert_eq!(version_game(RPF8_MAGIC), Some("Red Dead Redemption 2"));

        assert_eq!(version_label(RPF9_MAGIC), Some("RPF9"));
        assert_eq!(version_game(RPF9_MAGIC), Some("GTA VI"));
        assert!(parse_header(&[0u8; 16]).is_none());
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

    /// `sample_rpf` with its texture entry stored as an uncompressed GTA V
    /// resource whose bytes are a complete standalone YTD.
    pub(crate) fn sample_rpf_with_resource() -> Vec<u8> {
        let mut file = sample_rpf();
        let ytd = crate::ytd::tests::sample_ytd(false);
        // Entry 3 (tex.ytd): uncompressed resource at block 4. Its record
        // starts after the 16-byte header and three 16-byte entries.
        put_u16(&mut file, 64, 18);
        file[66] = 0;
        file[67] = 0;
        file[68] = 0;
        file[69] = 4;
        file[70] = 0;
        file[71] = 0x80;
        file[72..76].copy_from_slice(&ytd[8..12]);
        file[76..80].copy_from_slice(&ytd[12..16]);
        file.resize(512 * 4, 0);
        file.extend_from_slice(&ytd);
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

    pub(crate) fn sample_rpf2() -> Vec<u8> {
        let names = b"\0hello.txt\0tex.wtd\0";
        let mut entries = vec![0u8; 3 * 16];
        // 0: root directory with entries 1..3.
        put_u32(&mut entries, 0, 0);
        put_u32(&mut entries, 4, 0);
        put_u32(&mut entries, 8, 0x8000_0001);
        put_u32(&mut entries, 12, 2);
        // 1: stored hello.txt at byte offset 0x1000.
        put_u32(&mut entries, 16, 1);
        put_u32(&mut entries, 20, 5);
        put_u32(&mut entries, 24, 0x1000);
        put_u32(&mut entries, 28, 0);
        // 2: tex.wtd resource, 32 packed bytes, 512 + 256 uncompressed.
        put_u32(&mut entries, 32, 11);
        put_u32(&mut entries, 36, 32);
        put_u32(&mut entries, 40, 0x2000);
        put_u32(&mut entries, 44, 0xC000_8002);

        let mut file = Vec::new();
        file.extend_from_slice(&RPF2_MAGIC.to_le_bytes());
        file.extend_from_slice(&((entries.len() + names.len()) as u32).to_le_bytes());
        file.extend_from_slice(&3u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.resize(0x800, 0);
        file.extend_from_slice(&entries);
        file.extend_from_slice(names);
        file
    }

    #[test]
    fn parses_gta_iv_rpf2_names_and_sizes() {
        let file = sample_rpf2();
        let header = parse_header(&file).unwrap();
        assert_eq!(header.version, RPF2_MAGIC);
        assert!(is_readable(&header));
        assert_eq!(toc_length(&header), Some(0x800 + 67));
        let archive = parse(&file).unwrap();
        assert_eq!(archive.entries.len(), 3);
        assert_eq!(archive.entries[0].name, "");
        assert_eq!(archive.entries[1].name, "hello.txt");
        assert_eq!(archive.entries[2].name, "tex.wtd");
        assert_eq!(archive.entries[1].size(), Some(5));
        assert_eq!(archive.entries[1].unpacked_size(), Some(5));
        assert_eq!(archive.entries[2].size(), Some(32));
        assert_eq!(archive.entries[2].unpacked_size(), Some(768));
        assert_eq!(sorted_children(&archive, 0), vec![1, 2]);
    }

    pub(crate) fn sample_rpf2_with_data() -> Vec<u8> {
        let wtd = crate::wtd::tests::sample_wtd();
        let flags = u32::from_le_bytes(wtd[8..12].try_into().unwrap());
        let mut file = sample_rpf2();
        let base = 0x800 + 2 * 16;
        file[base + 4..base + 8].copy_from_slice(&(wtd.len() as u32).to_le_bytes());
        file[base + 8..base + 12].copy_from_slice(&(0x2000u32 | 8).to_le_bytes());
        file[base + 12..base + 16].copy_from_slice(&(0xC000_0000 | flags).to_le_bytes());
        file.resize(0x1005, 0);
        file[0x1000..0x1005].copy_from_slice(b"hello");
        file.resize(0x2000 + wtd.len(), 0);
        file[0x2000..].copy_from_slice(&wtd);
        file
    }

    pub(crate) fn sample_rpf3_with_data() -> Vec<u8> {
        let mut file = sample_rpf2_with_data();
        file[0..4].copy_from_slice(&RPF3_MAGIC.to_le_bytes());
        put_u32(&mut file, 4, 3 * 16);
        put_u32(&mut file, 0x800, 0);
        put_u32(&mut file, 0x800 + 16, joaat("hello.txt"));
        put_u32(&mut file, 0x800 + 32, joaat("tex.wtd"));
        file
    }

    pub(crate) fn sample_rpf6_with_data() -> Vec<u8> {
        let wtd = crate::wtd::tests::sample_wtd();
        let flags = u32::from_le_bytes(wtd[8..12].try_into().unwrap());
        let names = b"\0hello.txt\0folder\0tex.wtd\0";
        let debug_offset = 0x3008u32;
        let mut entries = vec![0u8; 4 * 20];
        put_be_u32(&mut entries, 0, 0);
        put_be_u32(&mut entries, 8, 0x8000_0001);
        put_be_u32(&mut entries, 12, 2);
        put_be_u32(&mut entries, 20, joaat("folder"));
        put_be_u32(&mut entries, 28, 0x8000_0003);
        put_be_u32(&mut entries, 32, 1);
        put_be_u32(&mut entries, 40, joaat("tex.wtd"));
        put_be_u32(&mut entries, 44, wtd.len() as u32);
        put_be_u32(&mut entries, 48, 0x1000 >> 3);
        put_be_u32(&mut entries, 52, 0x8000_0000 | flags);
        put_be_u32(&mut entries, 60, joaat("hello.txt"));
        put_be_u32(&mut entries, 64, 5);
        put_be_u32(&mut entries, 68, 0x3000 >> 3);
        put_be_u32(&mut entries, 72, 0);
        let mut file = Vec::new();
        file.extend_from_slice(&RPF6_MAGIC.to_le_bytes());
        file.extend_from_slice(&4u32.to_be_bytes());
        file.extend_from_slice(&(debug_offset / 8).to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes());
        file.extend_from_slice(&entries);
        file.resize(0x1000, 0);
        file.extend_from_slice(&wtd);
        file.resize(0x3000, 0);
        file.extend_from_slice(b"hello");
        file.resize(debug_offset as usize, 0);
        for _ in 0..4 {
            file.extend_from_slice(&u32::MAX.to_be_bytes());
            file.extend_from_slice(&0u32.to_be_bytes());
        }
        file.extend_from_slice(names);
        file
    }

    fn parse_any(path: &std::path::Path) -> RpfArchive {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mut file = std::fs::File::open(path).unwrap();
        let mut head = [0u8; 20];
        file.read_exact(&mut head).unwrap();
        let header = parse_header(&head).unwrap();
        let length = usize::try_from(toc_length(&header).unwrap()).unwrap();
        let mut toc = vec![0u8; length];
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_exact(&mut toc).unwrap();
        let debug = if header.version == RPF6_MAGIC && header.debug_offset > 0 {
            file.seek(SeekFrom::Start(header.debug_offset)).unwrap();
            let mut debug = Vec::new();
            file.read_to_end(&mut debug).unwrap();
            Some(debug)
        } else {
            None
        };
        parse_with_debug(&toc, debug.as_deref()).unwrap()
    }

    #[test]
    fn rewrites_legacy_archives_and_resources() {
        for version in [RPF2_MAGIC, RPF3_MAGIC, RPF6_MAGIC] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join("pack.rpf");
            let fixture = match version {
                RPF2_MAGIC => sample_rpf2_with_data(),
                RPF3_MAGIC => sample_rpf3_with_data(),
                _ => sample_rpf6_with_data(),
            };
            std::fs::write(&source, &fixture).unwrap();
            let archive = parse_any(&source);
            assert_eq!(
                archive.entries[2].name,
                if version == RPF3_MAGIC {
                    format!("{:08X}", joaat("tex.wtd"))
                } else {
                    "tex.wtd".into()
                }
            );
            let wtd = crate::wtd::tests::sample_wtd();
            let hello = if version == RPF6_MAGIC { 3 } else { 1 };
            assert_eq!(extract_entry(&source, &archive.entries[2]), wtd);
            assert_eq!(extract_entry(&source, &archive.entries[hello]), b"hello");

            let replaced = dir.path().join("replaced.rpf");
            replace_legacy_entry(
                &source,
                &replaced,
                &archive,
                hello,
                LegacyNew::Binary(b"replaced bytes".to_vec()),
            )
            .unwrap();
            let rewritten = parse_any(&replaced);
            assert_eq!(
                extract_entry(&replaced, &rewritten.entries[hello]),
                b"replaced bytes"
            );
            assert_eq!(extract_entry(&replaced, &rewritten.entries[2]), wtd);

            let added = dir.path().join("added.rpf");
            let index = add_legacy_entry(
                &replaced,
                &added,
                &rewritten,
                0,
                "added.wtd",
                LegacyNew::Resource(wtd.clone()),
            )
            .unwrap();
            let with_resource = parse_any(&added);
            let entry = &with_resource.entries[index];
            assert!(matches!(entry.kind, RpfEntryKind::Resource { .. }));
            assert_eq!(extract_entry(&added, entry), wtd);

            // Any standalone RSC5 file is stored as a resource, not only WTDs.
            let mut drawable = Vec::new();
            drawable.extend_from_slice(b"RSC\x05");
            drawable.extend_from_slice(&0x6Eu32.to_le_bytes());
            drawable.extend_from_slice(&0x0001_0002u32.to_le_bytes());
            drawable.extend_from_slice(&0xDA78u16.to_le_bytes());
            drawable.extend_from_slice(b"drawable body");
            let model = dir.path().join("model.rpf");
            let model_index = add_legacy_entry(
                &added,
                &model,
                &with_resource,
                0,
                "model.wdr",
                LegacyNew::Resource(drawable.clone()),
            )
            .unwrap();
            let with_model = parse_any(&model);
            assert_eq!(
                extract_entry(&model, &with_model.entries[model_index]),
                drawable
            );

            let deleted = dir.path().join("deleted.rpf");
            delete_legacy_entry(&added, &deleted, &with_resource, index).unwrap();
            let gone = parse_any(&deleted);
            assert_eq!(gone.entries.len(), with_resource.entries.len() - 1);
            assert!(!gone.entries.iter().any(|entry| entry.name == "added.wtd"));
        }
    }

    #[test]
    fn legacy_adds_keep_directory_ranges_and_binary_entries() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf6_with_data()).unwrap();
        let archive = parse_any(&source);
        assert_eq!(sorted_children(&archive, 1), vec![3]);
        let destination = dir.path().join("out.rpf");
        let index = add_legacy_entry(
            &source,
            &destination,
            &archive,
            1,
            "inner.bin",
            LegacyNew::Binary(b"inner".to_vec()),
        )
        .unwrap();
        let rewritten = parse_any(&destination);
        assert_eq!(sorted_children(&rewritten, 1), vec![3, index]);
        assert_eq!(
            extract_entry(&destination, &rewritten.entries[index]),
            b"inner"
        );
        assert_eq!(
            extract_entry(&destination, &rewritten.entries[2]),
            crate::wtd::tests::sample_wtd()
        );
        assert_eq!(rewritten.entries[2].name, "tex.wtd");
    }

    pub(crate) fn sample_rpf6() -> Vec<u8> {
        // Entry 0 is the root; entry 1 is a folder holding entry 3. The names
        // pool is unordered and the per-entry slots point nowhere: names are
        // matched by their hash, as in real RPF6 archives.
        let names = b"\0hello.txt\0folder\0tex.wtd\0";
        let debug_offset = 0x800u32;
        let mut entries = vec![0u8; 4 * 20];
        put_be_u32(&mut entries, 0, 0);
        put_be_u32(&mut entries, 8, 0x8000_0001);
        put_be_u32(&mut entries, 12, 2);
        put_be_u32(&mut entries, 20, joaat("folder"));
        put_be_u32(&mut entries, 28, 0x8000_0003);
        put_be_u32(&mut entries, 32, 1);
        // 2: tex.wtd resource, 32 packed bytes, 512 + 256 uncompressed.
        put_be_u32(&mut entries, 40, joaat("tex.wtd"));
        put_be_u32(&mut entries, 44, 32);
        put_be_u32(&mut entries, 48, 0x2000 >> 3);
        put_be_u32(&mut entries, 52, 0x8000_8002);
        // 3: stored hello.txt at byte offset 0x3000.
        put_be_u32(&mut entries, 60, joaat("hello.txt"));
        put_be_u32(&mut entries, 64, 5);
        put_be_u32(&mut entries, 68, 0x3000 >> 3);
        put_be_u32(&mut entries, 72, 0);

        let mut file = Vec::new();
        file.extend_from_slice(&RPF6_MAGIC.to_le_bytes());
        file.extend_from_slice(&4u32.to_be_bytes());
        file.extend_from_slice(&(debug_offset / 8).to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes());
        file.extend_from_slice(&entries);
        file.resize(debug_offset as usize, 0);
        for _ in 0..4 {
            file.extend_from_slice(&u32::MAX.to_be_bytes());
            file.extend_from_slice(&0u32.to_be_bytes());
        }
        file.extend_from_slice(names);
        file
    }

    #[test]
    fn joaat_matches_the_game_and_can_ignore_case() {
        // The game's own vehicle hash for "adder".
        assert_eq!(joaat("adder"), 0xB779_A091);
        assert_eq!(joaat("ADDER"), 0xB779_A091);
        assert_eq!(joaat("hello.txt"), 0x714A_3238);
        assert_ne!(joaat_case_sensitive("Adder"), joaat("Adder"));
        assert_ne!(joaat_case_sensitive("Hello.txt"), joaat("Hello.txt"));
    }

    #[test]
    fn texture_previews_accept_only_supported_extensions() {
        assert_eq!(texture_preview_extension("tex.wtd"), Some("wtd"));
        assert_eq!(texture_preview_extension("DECAL.YTD"), Some("ytd"));
        assert_eq!(texture_preview_extension("preview.dds"), Some("dds"));
        assert_eq!(texture_preview_extension("preview.DDS"), Some("dds"));
        assert_eq!(texture_preview_extension("model.ydr"), None);
        assert_eq!(texture_preview_extension("wtd"), None);
        assert_eq!(texture_preview_extension("tex."), None);
        assert_eq!(texture_preview_extension(""), None);
    }

    #[test]
    fn texture_content_is_recognised_from_the_header() {
        assert!(looks_like_texture(b"DDS |"));
        assert!(looks_like_texture(&0x0543_5352u32.to_le_bytes()));
        assert!(looks_like_texture(b"RSC7\x00\x00\x00\x00"));
        assert!(!looks_like_texture(b"RSC8\x00\x00\x00\x00"));
        assert!(!looks_like_texture(b"hello"));
        assert!(!looks_like_texture(b"DDS"));
        assert!(!looks_like_texture(b""));
    }

    #[test]
    fn parses_red_dead_redemption_rpf6_names_and_sizes() {
        assert_eq!(joaat("hello.txt"), 0x714A_3238);
        let file = sample_rpf6();
        assert_eq!(&file[..4], b"RPF6");
        let header = parse_header(&file).unwrap();
        assert_eq!(header.version, RPF6_MAGIC);
        assert_eq!(header.entries, 4);
        assert_eq!(header.debug_offset, 0x800);
        assert!(is_readable(&header));
        assert_eq!(toc_length(&header), Some(16 + 4 * 20));
        // The shell reads the debug names from their own offset, after the data.
        let archive = parse_with_debug(&file[..96], Some(&file[0x800..])).unwrap();
        assert_eq!(parse(&file).unwrap().entries[2].name, "tex.wtd");
        assert_eq!(archive.entries[1].name, "folder");
        assert_eq!(archive.entries[2].name, "tex.wtd");
        assert_eq!(archive.entries[3].name, "hello.txt");
        assert_eq!(archive.entries[2].size(), Some(32));
        assert_eq!(archive.entries[2].unpacked_size(), Some(768));
        assert_eq!(archive.entries[3].size(), Some(5));
        assert!(matches!(
            archive.entries[2].kind,
            RpfEntryKind::Resource { offset: 0x2000, .. }
        ));
        assert!(matches!(
            archive.entries[3].kind,
            RpfEntryKind::Binary { offset: 0x3000, .. }
        ));
        assert_eq!(sorted_children(&archive, 0), vec![1, 2]);
        assert_eq!(sorted_children(&archive, 1), vec![3]);
        assert_eq!(inner_path(&archive, 3), "/folder/hello.txt");
    }

    pub(crate) fn sample_rpf6_encrypted() -> (Vec<u8>, [u8; 32]) {
        let mut file = sample_rpf6();
        let key = crate::game_keys::test_key();
        file[12..16].copy_from_slice(&0xFFFF_FFFDu32.to_be_bytes());
        crate::game_keys::encrypt_aes(&mut file[16..96], &key, 16);
        let debug_start = 0x800;
        let aligned = (file.len() - debug_start) & !15;
        crate::game_keys::encrypt_aes(&mut file[debug_start..debug_start + aligned], &key, 16);
        (file, key)
    }

    #[test]
    fn decrypts_an_rpf6_toc_with_a_key_from_the_executable() {
        let (mut file, key) = sample_rpf6_encrypted();
        assert!(matches!(parse(&file), Err(RpfError::Encrypted(_))));

        let header = parse_header(&file).unwrap();
        let mut exe = vec![0u8; 2048];
        exe[512..512 + 32].copy_from_slice(&key);
        let found = crate::game_keys::find_key(
            &exe,
            &file[16..],
            header.entries,
            crate::game_keys::KeyLayout::Rpf6,
            || false,
        )
        .expect("the key");
        crate::game_keys::decrypt_archive(
            &mut file[16..96],
            &found,
            crate::game_keys::KeyLayout::Rpf6,
        );
        let debug_start = 0x800;
        let aligned = (file.len() - debug_start) & !15;
        crate::game_keys::decrypt_archive(
            &mut file[debug_start..debug_start + aligned],
            &found,
            crate::game_keys::KeyLayout::Rpf6,
        );

        let archive = parse_decrypted(&file, Some(&file[0x800..])).unwrap();
        assert_eq!(archive.entries[1].name, "folder");
        assert_eq!(archive.entries[2].name, "tex.wtd");
        assert_eq!(archive.entries[3].name, "hello.txt");
    }

    pub(crate) fn sample_rpf2_encrypted() -> (Vec<u8>, [u8; 32]) {
        let mut file = sample_rpf2();
        let key = crate::game_keys::test_key();
        file[16..20].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let size = u32_at(&file, 4) as usize;
        let full = size & !15;
        crate::game_keys::encrypt_aes(&mut file[0x800..0x800 + full], &key, 16);
        (file, key)
    }

    #[test]
    fn decrypts_a_gta_iv_toc_with_a_key_from_the_executable() {
        let (mut file, key) = sample_rpf2_encrypted();
        assert!(matches!(parse(&file), Err(RpfError::Encrypted(_))));

        let header = parse_header(&file).unwrap();
        assert!(is_decryptable(&header));
        let mut exe = vec![0u8; 2048];
        exe[512..512 + 32].copy_from_slice(&key);
        let found = crate::game_keys::find_key(
            &exe,
            &file[0x800..],
            header.entries,
            crate::game_keys::KeyLayout::Rpf2,
            || false,
        )
        .expect("the key");
        crate::game_keys::decrypt_archive(
            &mut file[0x800..],
            &found,
            crate::game_keys::KeyLayout::Rpf2,
        );

        let archive = parse_decrypted(&file, None).unwrap();
        assert_eq!(archive.entries[1].name, "hello.txt");
        assert_eq!(archive.entries[2].name, "tex.wtd");
    }

    pub(crate) fn sample_rpf2_with_data_encrypted() -> (Vec<u8>, [u8; 32]) {
        let mut file = sample_rpf2_with_data();
        let key = crate::game_keys::test_key();
        file[16..20].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let size = u32_at(&file, 4) as usize;
        let full = size & !15;
        crate::game_keys::encrypt_aes(&mut file[0x800..0x800 + full], &key, 16);
        (file, key)
    }

    pub(crate) fn sample_rpf6_with_data_encrypted() -> (Vec<u8>, [u8; 32]) {
        let mut file = sample_rpf6_with_data();
        let key = crate::game_keys::test_key();
        file[12..16].copy_from_slice(&0xFFFF_FFFDu32.to_be_bytes());
        crate::game_keys::encrypt_aes(&mut file[16..96], &key, 16);
        let debug_start = 0x3008;
        let aligned = (file.len() - debug_start) & !15;
        crate::game_keys::encrypt_aes(&mut file[debug_start..debug_start + aligned], &key, 16);
        (file, key)
    }

    pub(crate) fn sample_rpf_encrypted() -> (Vec<u8>, [u8; 32]) {
        let mut file = sample_rpf();
        let key = crate::game_keys::test_key();
        file[12..16].copy_from_slice(&ENCRYPTION_AES.to_le_bytes());
        let entries = u32_at(&file, 4) as usize;
        let names = u32_at(&file, 8) as usize;
        let entries_start = 16;
        let names_start = entries_start + entries * 16;
        crate::game_keys::encrypt_aes(&mut file[entries_start..names_start], &key, 1);
        crate::game_keys::encrypt_aes(&mut file[names_start..names_start + names], &key, 1);
        (file, key)
    }

    #[test]
    fn decrypts_a_gta_v_toc_with_a_key_from_the_executable() {
        let (mut file, key) = sample_rpf_encrypted();
        assert!(matches!(parse(&file), Err(RpfError::Encrypted(_))));

        let header = parse_header(&file).unwrap();
        assert!(is_decryptable(&header));
        let entries = header.entries as usize;
        let names = header.size as usize;
        let entries_start = 16;
        let names_start = entries_start + entries * 16;
        let mut exe = vec![0u8; 2048];
        exe[512..512 + 32].copy_from_slice(&key);
        let found = crate::game_keys::find_key(
            &exe,
            &file[entries_start..],
            header.entries,
            crate::game_keys::KeyLayout::Rpf7Aes,
            || false,
        )
        .expect("the key");
        crate::game_keys::decrypt_archive(
            &mut file[entries_start..names_start],
            &found,
            crate::game_keys::KeyLayout::Rpf7Aes,
        );
        crate::game_keys::decrypt_archive(
            &mut file[names_start..names_start + names],
            &found,
            crate::game_keys::KeyLayout::Rpf7Aes,
        );

        let archive = parse_decrypted(&file, None).unwrap();
        assert_eq!(archive.entries[2].name, "hello.txt");
        assert_eq!(archive.entries[3].name, "tex.ytd");
    }

    #[test]
    fn rpf6_without_debug_names_falls_back_to_hashes_and_refuses_encryption() {
        let mut file = sample_rpf6();
        file[8..12].copy_from_slice(&0u32.to_be_bytes());
        let archive = parse(&file).unwrap();
        assert_eq!(archive.entries[2].name, format!("{:08X}", joaat("tex.wtd")));

        let mut encrypted = sample_rpf6();
        encrypted[12..16].copy_from_slice(&1u32.to_be_bytes());
        assert!(matches!(parse(&encrypted), Err(RpfError::Encrypted(1))));
    }

    #[test]
    fn prepares_compressed_files_and_gta_v_resources_for_extraction() {
        let data = b"compressed entry";
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        let compressed = encoder.finish().unwrap();
        let binary = RpfExtractSpec {
            offset: 0,
            stored_size: compressed.len() as u32,
            extended_size: false,
            output_size: data.len() as u32,
            compressed: true,
            encrypted: false,
            resource: false,
            system_flags: 0,
            graphics_flags: 0,
        };
        assert_eq!(
            prepare_extracted(&binary, &compressed, RPF7_MAGIC).unwrap(),
            data
        );

        let system_flags = 0x1800_0000u32;
        let graphics_flags = 0x2800_0000u32;
        let body = vec![0xAB; 1024];
        let mut raw = vec![0u8; 16];
        raw.extend_from_slice(&body);
        let resource = RpfExtractSpec {
            offset: 0,
            stored_size: raw.len() as u32,
            extended_size: false,
            output_size: 1024,
            compressed: false,
            encrypted: false,
            resource: true,
            system_flags,
            graphics_flags,
        };
        let file = prepare_extracted(&resource, &raw, RPF7_MAGIC).unwrap();
        assert_eq!(&file[..4], b"RSC7");
        assert_eq!(u32_at(&file, 4), 0x12);
        assert_eq!(u32_at(&file, 8), system_flags);
        assert_eq!(u32_at(&file, 12), graphics_flags);
        assert_eq!(&file[16..], &body);
    }

    #[test]
    fn decompresses_a_zstd_compressed_entry() {
        // A single-segment zstd frame containing one uncompressed block.
        let data = b"hello world";
        let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, data.len() as u8, 0x59, 0, 0];
        frame.extend_from_slice(data);
        let spec = RpfExtractSpec {
            offset: 0,
            stored_size: frame.len() as u32,
            extended_size: false,
            output_size: data.len() as u32,
            compressed: true,
            encrypted: false,
            resource: false,
            system_flags: 0,
            graphics_flags: 0,
        };
        assert_eq!(prepare_extracted(&spec, &frame, RPF6_MAGIC).unwrap(), data);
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

    #[test]
    fn rewrites_rpf7_replacing_one_binary_entry() {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let original = parse(&sample_rpf()).unwrap();
        let replacement = b"a longer replacement payload".to_vec();
        let destination = dir.path().join("out.rpf");
        replace_rpf7_entry(&source, &destination, &original, 2, &replacement).unwrap();

        let bytes = std::fs::read(&destination).unwrap();
        let rewritten = parse(&bytes).unwrap();
        assert_eq!(rewritten.entries[2].name, "hello.txt");
        assert_eq!(rewritten.entries[2].size(), Some(replacement.len() as u32));
        assert_eq!(sorted_children(&rewritten, 0), vec![1, 2, 3]);
        assert_eq!(sorted_children(&rewritten, 1), vec![4]);

        let mut file = std::fs::File::open(&destination).unwrap();
        let spec = rewritten.entries[2].extract_spec().unwrap();
        let mut stored = vec![0u8; spec.stored_size as usize];
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        file.read_exact(&mut stored).unwrap();
        assert_eq!(
            prepare_extracted(&spec, &stored, rewritten.header.version).unwrap(),
            replacement
        );

        let spec = rewritten.entries[4].extract_spec().unwrap();
        let mut stored = vec![0u8; spec.stored_size as usize];
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        file.read_exact(&mut stored).unwrap();
        assert_eq!(
            prepare_extracted(&spec, &stored, rewritten.header.version).unwrap(),
            b"compressed data"
        );
        for entry in &rewritten.entries {
            if let RpfEntryKind::Binary { offset, .. } | RpfEntryKind::Resource { offset, .. } =
                entry.kind
            {
                assert_eq!(offset % 512, 0);
            }
        }
    }

    #[test]
    fn replaces_a_resource_entry_with_a_standalone_rsc7_file() {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf_with_resource()).unwrap();
        let original = parse_file(&source).unwrap();
        assert!(matches!(
            original.entries[3].kind,
            RpfEntryKind::Resource { packed_size: 0, .. }
        ));
        assert_eq!(original.entries[3].size(), Some(2560));
        let replacement = crate::ytd::tests::sample_ytd_two_textures();
        let destination = dir.path().join("out.rpf");
        replace_rpf7_resource(&source, &destination, &original, 3, &replacement).unwrap();

        let rewritten = parse_file(&destination).unwrap();
        let entry = &rewritten.entries[3];
        assert_eq!(entry.name, "tex.ytd");
        assert!(matches!(
            entry.kind,
            RpfEntryKind::Resource { packed_size: 0, .. }
        ));
        assert_eq!(entry.size(), Some(2560));
        let spec = entry.extract_spec().unwrap();
        let mut file = std::fs::File::open(&destination).unwrap();
        let mut stored = vec![0u8; spec.stored_size as usize];
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        file.read_exact(&mut stored).unwrap();
        assert_eq!(
            prepare_extracted(&spec, &stored, rewritten.header.version).unwrap(),
            replacement
        );
        // The binary and compressed entries are untouched.
        assert_eq!(extract_entry(&destination, &rewritten.entries[2]), b"hello");
        assert_eq!(
            extract_entry(&destination, &rewritten.entries[4]),
            b"compressed data"
        );
    }

    #[test]
    fn replaces_a_resource_larger_than_16_mib() {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf_with_resource()).unwrap();
        let archive = parse_file(&source).unwrap();
        let data = vec![0u8; 8192 / 4 * 4096 / 4 * 8];
        let dds = crate::texture::DdsTexture {
            width: 8192,
            height: 4096,
            levels: 1,
            format: crate::texture::DdsTextureFormat::Dxt1,
            data,
        };
        let ytd = crate::ytd::build_from_dds(&dds, "big").unwrap();
        assert!(ytd.len() > 0x00FF_FFFF);
        let destination = dir.path().join("out.rpf");
        replace_rpf7_resource(&source, &destination, &archive, 3, &ytd).unwrap();
        let rewritten = parse_file(&destination).unwrap();
        let entry = &rewritten.entries[3];
        assert_eq!(entry.size(), Some((ytd.len() - 16) as u32));
        let spec = entry.extract_spec().unwrap();
        let mut file = std::fs::File::open(&destination).unwrap();
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        let mut stored = vec![0u8; spec.stored_size as usize];
        file.read_exact(&mut stored).unwrap();
        assert_eq!(
            prepare_extracted(&spec, &stored, rewritten.header.version).unwrap(),
            ytd
        );
    }

    #[test]
    fn resource_replacement_rejects_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf_with_resource()).unwrap();
        let archive = parse_file(&source).unwrap();
        let destination = dir.path().join("out.rpf");
        assert!(
            replace_rpf7_resource(&source, &destination, &archive, 3, b"not a resource").is_err()
        );

        let mut truncated = crate::ytd::tests::sample_ytd(false);
        truncated.pop();
        assert!(replace_rpf7_resource(&source, &destination, &archive, 3, &truncated).is_err());

        let mut wrong_version = crate::ytd::tests::sample_ytd(false);
        wrong_version[4..8].copy_from_slice(&12u32.to_le_bytes());
        assert!(replace_rpf7_resource(&source, &destination, &archive, 3, &wrong_version).is_err());

        assert!(replace_rpf7_resource(&source, &destination, &archive, 2, b"RSC7").is_err());
    }

    fn extract_entry(path: &std::path::Path, entry: &RpfEntry) -> Vec<u8> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let spec = entry.extract_spec().unwrap();
        let mut file = std::fs::File::open(path).unwrap();
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic).unwrap();
        let version = u32::from_le_bytes(magic);
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        let mut stored = vec![0u8; spec.stored_size as usize];
        file.read_exact(&mut stored).unwrap();
        prepare_extracted(&spec, &stored, version).unwrap()
    }

    #[test]
    fn deletes_files_and_repairs_directory_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        delete_rpf7_entry(&source, &destination, &archive, 2).unwrap();

        let rewritten = parse_file(&destination).unwrap();
        assert_eq!(rewritten.entries.len(), 4);
        assert!(
            rewritten
                .entries
                .iter()
                .all(|entry| entry.name != "hello.txt")
        );
        assert_eq!(sorted_children(&rewritten, 0), vec![1, 2]);
        assert_eq!(sorted_children(&rewritten, 1), vec![3]);
        assert_eq!(
            extract_entry(&destination, &rewritten.entries[3]),
            b"compressed data"
        );

        let destination = dir.path().join("folder-out.rpf");
        delete_rpf7_entry(&source, &destination, &archive, 1).unwrap();
        let rewritten = parse_file(&destination).unwrap();
        assert_eq!(rewritten.entries.len(), 3);
        assert_eq!(sorted_children(&rewritten, 0), vec![1, 2]);
        assert_eq!(extract_entry(&destination, &rewritten.entries[1]), b"hello");
    }

    #[test]
    fn adds_a_binary_file_to_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        let payload = b"added data".to_vec();
        let index = add_rpf7_file(
            &source,
            &destination,
            &archive,
            1,
            "added.bin",
            payload.clone(),
        )
        .unwrap();
        assert_eq!(index, 5);

        let rewritten = parse_file(&destination).unwrap();
        assert_eq!(rewritten.entries.len(), 6);
        assert_eq!(rewritten.entries[5].name, "added.bin");
        assert_eq!(sorted_children(&rewritten, 0), vec![1, 2, 3]);
        assert_eq!(sorted_children(&rewritten, 1), vec![5, 4]);
        assert_eq!(extract_entry(&destination, &rewritten.entries[5]), payload);
        assert_eq!(extract_entry(&destination, &rewritten.entries[2]), b"hello");
        assert_eq!(
            extract_entry(&destination, &rewritten.entries[4]),
            b"compressed data"
        );
    }

    #[test]
    fn adds_a_resource_file_to_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        let resource = crate::ytd::tests::sample_ytd_two_textures();
        let index = add_rpf7_resource(
            &source,
            &destination,
            &archive,
            0,
            "added.ytd",
            resource.clone(),
        )
        .unwrap();

        let rewritten = parse_file(&destination).unwrap();
        let entry = &rewritten.entries[index];
        assert_eq!(entry.name, "added.ytd");
        assert!(matches!(
            entry.kind,
            RpfEntryKind::Resource { packed_size: 0, .. }
        ));
        assert_eq!(entry.size(), Some(2560));
        assert_eq!(extract_entry(&destination, entry), resource);
        assert_eq!(extract_entry(&destination, &rewritten.entries[2]), b"hello");
    }

    #[test]
    fn adding_a_resource_refuses_invalid_and_duplicate_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        assert!(
            add_rpf7_resource(
                &source,
                &destination,
                &archive,
                0,
                "bad.ytd",
                b"not a resource".to_vec(),
            )
            .is_err()
        );
        let mut truncated = crate::ytd::tests::sample_ytd(false);
        truncated.pop();
        assert!(
            add_rpf7_resource(&source, &destination, &archive, 0, "bad.ytd", truncated,).is_err()
        );
        assert!(
            add_rpf7_resource(
                &source,
                &destination,
                &archive,
                0,
                "tex.ytd",
                crate::ytd::tests::sample_ytd(false),
            )
            .is_err()
        );
        assert!(
            add_rpf7_resource(
                &source,
                &destination,
                &archive,
                2,
                "file.ytd",
                crate::ytd::tests::sample_ytd(false),
            )
            .is_err()
        );
    }

    #[test]
    fn adding_refuses_duplicate_names_and_bad_targets() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        assert!(
            add_rpf7_file(
                &source,
                &destination,
                &archive,
                0,
                "hello.txt",
                b"x".to_vec()
            )
            .unwrap_err()
            .contains("already exists")
        );
        assert!(
            add_rpf7_file(&source, &destination, &archive, 0, "a/b", b"x".to_vec())
                .unwrap_err()
                .contains("valid entry name")
        );
        assert!(add_rpf7_file(&source, &destination, &archive, 2, "x", b"x".to_vec()).is_err());
        assert!(delete_rpf7_entry(&source, &destination, &archive, 0).is_err());
    }

    #[test]
    fn rewriting_refuses_resources_encryption_and_bad_indices() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let destination = dir.path().join("out.rpf");
        let mut archive = parse(&sample_rpf()).unwrap();

        assert!(
            replace_rpf7_entry(&source, &destination, &archive, 3, b"x")
                .unwrap_err()
                .contains("binary")
        );
        assert!(replace_rpf7_entry(&source, &destination, &archive, 99, b"x").is_err());
        archive.header.encryption = ENCRYPTION_AES;
        assert!(
            replace_rpf7_entry(&source, &destination, &archive, 2, b"x")
                .unwrap_err()
                .contains("encrypted")
        );
    }

    #[test]
    fn resource_stored_sizes_cover_uncompressed_and_extended_entries() {
        let mut prefix = [0u8; 16];
        prefix[7] = 0x34;
        prefix[14] = 0x12;
        prefix[5] = 0x56;
        prefix[2] = 0x78;
        assert_eq!(resource_extended_size(&prefix), Ok(0x7856_1234));
        assert_eq!(
            resource_extended_size(&prefix[..15]),
            Err("the resource data is too short".into())
        );
        prefix[2] = 0;
        prefix[5] = 0;
        prefix[7] = 0;
        prefix[14] = 0;
        assert!(resource_extended_size(&prefix).is_err());

        let mut entry = RpfEntry {
            name: "texture.ytd".into(),
            parent: Some(0),
            kind: RpfEntryKind::Resource {
                packed_size: 0,
                size: 1000,
                offset: 0x2000,
                system_flags: 0,
                graphics_flags: 0,
            },
        };
        let spec = entry.extract_spec().unwrap();
        assert_eq!(spec.stored_size, 1016);
        assert!(!spec.compressed);
        assert!(!spec.extended_size);

        entry.kind = RpfEntryKind::Resource {
            packed_size: RESOURCE_EXTENDED_SIZE,
            size: 1000,
            offset: 0x2000,
            system_flags: 0,
            graphics_flags: 0,
        };
        let spec = entry.extract_spec().unwrap();
        assert_eq!(spec.stored_size, 0);
        assert!(spec.compressed);
        assert!(spec.extended_size);
    }

    #[test]
    fn overlapping_directory_ranges_are_rejected_before_the_stack_grows() {
        let mut entries = vec![
            RpfEntry {
                name: String::new(),
                parent: None,
                kind: RpfEntryKind::Directory { first: 1, count: 2 },
            },
            RpfEntry {
                name: "a".into(),
                parent: None,
                kind: RpfEntryKind::Directory { first: 1, count: 2 },
            },
            RpfEntry {
                name: "b".into(),
                parent: None,
                kind: RpfEntryKind::Directory { first: 2, count: 0 },
            },
        ];
        assert!(link_tree(&mut entries).is_err());
    }

    #[test]
    fn range_updates_keep_directory_children_disjoint() {
        assert_eq!(range_after_insert(5, 0, 5, true), (5, 1));
        assert_eq!(range_after_insert(5, 2, 7, true), (5, 3));
        // Directories after the insertion point shift, including one that
        // starts exactly at the boundary.
        assert_eq!(range_after_insert(5, 2, 3, false), (6, 2));
        assert_eq!(range_after_insert(5, 2, 9, false), (5, 2));
        assert_eq!(range_after_insert(5, 2, 5, false), (6, 2));
    }

    fn find_child(archive: &RpfArchive, parent: usize, name: &str) -> usize {
        archive
            .entries
            .iter()
            .position(|entry| entry.parent == Some(parent) && entry.name == name)
            .unwrap_or_else(|| panic!("missing entry {name}"))
    }

    fn entry_bytes(path: &Path, archive: &RpfArchive, index: usize) -> Vec<u8> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let spec = archive.entries[index].extract_spec().unwrap();
        let mut file = std::fs::File::open(path).unwrap();
        file.seek(SeekFrom::Start(spec.offset)).unwrap();
        let mut raw = vec![0u8; spec.stored_size as usize];
        file.read_exact(&mut raw).unwrap();
        prepare_extracted(&spec, &raw, archive.header.version).unwrap()
    }

    #[test]
    fn imports_files_and_folders_in_one_rpf7_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse(&std::fs::read(&source).unwrap()).unwrap();
        let destination = dir.path().join("destination.rpf");
        let summary = import_rpf7_items(
            &source,
            &destination,
            &archive,
            0,
            vec![
                ImportItem {
                    path: "newdir".into(),
                    bytes: None,
                    resource: false,
                },
                ImportItem {
                    path: "newdir/empty".into(),
                    bytes: None,
                    resource: false,
                },
                ImportItem {
                    path: "newdir/a.bin".into(),
                    bytes: Some(b"alpha".to_vec()),
                    resource: false,
                },
                ImportItem {
                    path: "newdir/sub/b.bin".into(),
                    bytes: Some(b"beta".to_vec()),
                    resource: false,
                },
                ImportItem {
                    path: "hello.txt".into(),
                    bytes: Some(b"ignored".to_vec()),
                    resource: false,
                },
            ],
            ImportPolicy::Skip,
        )
        .unwrap();
        assert_eq!(
            summary,
            ImportSummary {
                added: 2,
                replaced: 0,
                skipped: 1,
                created_folders: 3,
            }
        );
        let rewritten = parse(&std::fs::read(&destination).unwrap()).unwrap();
        let newdir = find_child(&rewritten, 0, "newdir");
        assert_eq!(
            sorted_children(&rewritten, newdir),
            vec![
                find_child(&rewritten, newdir, "empty"),
                find_child(&rewritten, newdir, "sub"),
                find_child(&rewritten, newdir, "a.bin"),
            ]
        );
        let empty = find_child(&rewritten, newdir, "empty");
        assert!(rewritten.entries[empty].is_dir());
        assert!(sorted_children(&rewritten, empty).is_empty());
        let a = find_child(&rewritten, newdir, "a.bin");
        assert_eq!(entry_bytes(&destination, &rewritten, a), b"alpha");
        let sub = find_child(&rewritten, newdir, "sub");
        let b = find_child(&rewritten, sub, "b.bin");
        assert_eq!(entry_bytes(&destination, &rewritten, b), b"beta");
        let hello = find_child(&rewritten, 0, "hello.txt");
        assert_eq!(entry_bytes(&destination, &rewritten, hello), b"hello");
        let inner = find_child(&rewritten, find_child(&rewritten, 0, "folder"), "inner.bin");
        assert_eq!(
            entry_bytes(&destination, &rewritten, inner),
            b"compressed data"
        );

        let replaced = dir.path().join("replaced.rpf");
        let summary = import_rpf7_items(
            &source,
            &replaced,
            &archive,
            0,
            vec![ImportItem {
                path: "HELLO.TXT".into(),
                bytes: Some(b"new".to_vec()),
                resource: false,
            }],
            ImportPolicy::Replace,
        )
        .unwrap();
        assert_eq!(summary.replaced, 1);
        let rewritten = parse(&std::fs::read(&replaced).unwrap()).unwrap();
        let hello = find_child(&rewritten, 0, "hello.txt");
        assert_eq!(rewritten.entries[hello].name, "hello.txt");
        assert_eq!(entry_bytes(&replaced, &rewritten, hello), b"new");
    }

    #[test]
    fn imports_into_a_legacy_folder_and_rejects_type_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.rpf");
        std::fs::write(&source, sample_rpf4()).unwrap();
        let archive = parse(&std::fs::read(&source).unwrap()).unwrap();
        let destination = dir.path().join("destination.rpf");
        let summary = import_legacy_items(
            &source,
            &destination,
            &archive,
            0,
            vec![
                ImportItem {
                    path: "mod".into(),
                    bytes: None,
                    resource: false,
                },
                ImportItem {
                    path: "mod/data.bin".into(),
                    bytes: Some(b"payload".to_vec()),
                    resource: false,
                },
                ImportItem {
                    path: "mod/empty".into(),
                    bytes: None,
                    resource: false,
                },
            ],
            ImportPolicy::Replace,
        )
        .unwrap();
        assert_eq!(
            summary,
            ImportSummary {
                added: 1,
                replaced: 0,
                skipped: 0,
                created_folders: 2,
            }
        );
        let rewritten = parse(&std::fs::read(&destination).unwrap()).unwrap();
        let folder = find_child(&rewritten, 0, "mod");
        let data = find_child(&rewritten, folder, "data.bin");
        assert_eq!(entry_bytes(&destination, &rewritten, data), b"payload");
        let empty = find_child(&rewritten, folder, "empty");
        assert!(rewritten.entries[empty].is_dir());

        let failed = dir.path().join("failed.rpf");
        let error = import_legacy_items(
            &source,
            &failed,
            &archive,
            0,
            vec![ImportItem {
                path: "hello.txt/child.bin".into(),
                bytes: Some(b"x".to_vec()),
                resource: false,
            }],
            ImportPolicy::Replace,
        )
        .unwrap_err();
        assert!(
            error.contains("cannot replace a file with a folder"),
            "{error}"
        );
        assert!(!failed.exists());
    }

    #[test]
    fn replaces_a_compressed_entry_without_disturbing_other_entries() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse_file(&source).unwrap();
        assert!(matches!(
            archive.entries[4].kind,
            RpfEntryKind::Binary {
                packed_size: 17,
                unpacked_size: 15,
                ..
            }
        ));
        let destination = dir.path().join("destination.rpf");
        replace_rpf7_entry(&source, &destination, &archive, 4, b"plain replacement").unwrap();
        let rewritten = parse_file(&destination).unwrap();
        assert_eq!(
            entry_bytes(&destination, &rewritten, 4),
            b"plain replacement"
        );
        let hello = find_child(&rewritten, 0, "hello.txt");
        assert_eq!(entry_bytes(&destination, &rewritten, hello), b"hello");
        let folder = find_child(&rewritten, 0, "folder");
        let inner = find_child(&rewritten, folder, "inner.bin");
        assert_eq!(
            entry_bytes(&destination, &rewritten, inner),
            b"plain replacement"
        );
    }

    #[test]
    fn adding_a_root_file_does_not_overlap_a_child_directory_range() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.rpf");
        std::fs::write(&source, sample_rpf()).unwrap();
        let archive = parse_file(&source).unwrap();
        let destination = dir.path().join("destination.rpf");
        let added = add_rpf7_file(
            &source,
            &destination,
            &archive,
            0,
            "root.bin",
            b"root".to_vec(),
        )
        .unwrap();
        let rewritten = parse_file(&destination).unwrap();
        let root = find_child(&rewritten, 0, "root.bin");
        assert_eq!(root, added);
        assert_eq!(entry_bytes(&destination, &rewritten, root), b"root");
        let folder = find_child(&rewritten, 0, "folder");
        let inner = find_child(&rewritten, folder, "inner.bin");
        assert_eq!(
            entry_bytes(&destination, &rewritten, inner),
            b"compressed data"
        );
        let children = sorted_children(&rewritten, folder);
        assert_eq!(children, vec![inner]);
    }

    #[test]
    fn imports_many_files_into_img3_and_refuses_folders() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        std::fs::write(&source, sample_img3()).unwrap();
        let archive = parse_img3(&std::fs::read(&source).unwrap()).unwrap();
        let destination = dir.path().join("destination.img");
        let summary = import_img3_items(
            &source,
            &destination,
            &archive,
            vec![
                ImportItem {
                    path: "second.bin".into(),
                    bytes: Some(b"second".to_vec()),
                    resource: false,
                },
                ImportItem {
                    path: "HELLO.TXT".into(),
                    bytes: Some(b"new".to_vec()),
                    resource: false,
                },
            ],
            ImportPolicy::Replace,
        )
        .unwrap();
        assert_eq!(
            summary,
            ImportSummary {
                added: 1,
                replaced: 1,
                ..ImportSummary::default()
            }
        );
        let rewritten = parse_img3(&std::fs::read(&destination).unwrap()).unwrap();
        let hello = find_child(&rewritten, 0, "hello.txt");
        assert_eq!(entry_bytes(&destination, &rewritten, hello), b"new");
        let second = find_child(&rewritten, 0, "second.bin");
        assert_eq!(entry_bytes(&destination, &rewritten, second), b"second");

        let error = import_img3_items(
            &source,
            &dir.path().join("folder.img"),
            &archive,
            vec![ImportItem {
                path: "folder/file.bin".into(),
                bytes: Some(b"x".to_vec()),
                resource: false,
            }],
            ImportPolicy::Skip,
        )
        .unwrap_err();
        assert!(error.contains("cannot contain folders"), "{error}");
    }
}
