//! The header of a RAGE resource file. RSC7 files start with a 16-byte header;
//! RSC5 is the GTA IV-era 14-byte header; RSC8 is the newer Gen9 header, of
//! which only the version byte is documented here. This module reads the
//! header only: the body is left alone.

/// "RSC7", stored little-endian.
pub const RSC7_MAGIC: u32 = 0x3743_5352;
/// "RSC8", the Gen9 resource header used by newer titles.
pub const RSC8_MAGIC: u32 = 0x3843_5352;
/// "RSC" followed by the version byte `0x05`.
pub const RSC5_MAGIC: u32 = 0x0543_5352;
/// Bytes in an RSC7 header.
pub const RSC7_HEADER_BYTES: usize = 16;
/// Bytes in an RSC5 header.
pub const RSC5_HEADER_BYTES: usize = 14;
/// "RSC" followed by `0x05`, with a Zstandard body. Red Dead Redemption's PC
/// resource header is twelve bytes and omits the codec word.
pub const RDR5_HEADER_BYTES: usize = 12;
/// Zstandard frame magic, stored little-endian.
pub const ZSTD_MAGIC: u32 = 0xFD2F_B528;

/// A Red Dead Redemption resource header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource5Rdr {
    pub resource_type: u32,
    pub flags: u32,
    /// Bytes after the 12-byte header, as stored in this file.
    pub body_size: u64,
}

/// The decoded RSC5 header and the file's stored body length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource5 {
    /// The resource kind, such as 8 for a texture dictionary or 0x6E for a
    /// drawable.
    pub resource_type: u32,
    pub flags: u32,
    /// The compression codec id at offset 12, such as Deflate `0xDA78`.
    pub codec: u16,
    /// The uncompressed system section size.
    pub system_size: u64,
    /// The uncompressed graphics section size.
    pub graphics_size: u64,
    /// Bytes after the 14-byte header, as stored in this file.
    pub body_size: u64,
}

/// The decoded RSC7 header and the file's stored body length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource7 {
    /// The resource type version, such as 165 for a GTA V `.ydr`.
    pub version: u32,
    pub system_flags: u32,
    pub graphics_flags: u32,
    /// The uncompressed system section size, page-aligned.
    pub system_size: u64,
    /// The uncompressed graphics section size, page-aligned.
    pub graphics_size: u64,
    /// Bytes after the 16-byte header, as stored in this file.
    pub body_size: u64,
}

/// What the first bytes claim the file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceHeader {
    Rsc7(Resource7),
    Rsc5(Resource5),
    /// Red Dead Redemption's 12-byte RSC5 header with a Zstandard body.
    Rdr5(Resource5Rdr),
    /// RSC8 is the Gen9 header. Only the version byte is interpreted; its
    /// size words are not documented here, so they are not shown.
    Rsc8 {
        version: u8,
    },
    /// The magic is RSC7 but the file is shorter than the header.
    IncompleteRsc7,
    /// The magic is RSC5 but the file is shorter than the header.
    IncompleteRsc5,
    /// The magic is RSC8 but the version byte is missing.
    IncompleteRsc8,
}

/// Decodes one RSC7 size word into the uncompressed byte size of its section.
pub fn resource_size_from_flags(flags: u32) -> u64 {
    let s0 = u64::from((flags >> 27) & 0x1);
    let s1 = u64::from((flags >> 26) & 0x1) << 1;
    let s2 = u64::from((flags >> 25) & 0x1) << 2;
    let s3 = u64::from((flags >> 24) & 0x1) << 3;
    let s4 = u64::from((flags >> 17) & 0x7F) << 4;
    let s5 = u64::from((flags >> 11) & 0x3F) << 5;
    let s6 = u64::from((flags >> 7) & 0xF) << 6;
    let s7 = u64::from((flags >> 5) & 0x3) << 7;
    let s8 = u64::from((flags >> 4) & 0x1) << 8;
    let shift = flags & 0xF;
    (0x200u64 << shift) * (s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8)
}

/// Decodes the RSC5 flag word's system and graphics section sizes.
pub fn rsc5_section_sizes(flags: u32) -> (u64, u64) {
    let system = u64::from(flags & 0x7FF) << (((flags >> 11) & 0xF) + 8);
    let graphics = u64::from((flags >> 15) & 0x7FF) << (((flags >> 26) & 0xF) + 8);
    (system, graphics)
}

/// The GTA IV resource kind value as a readable label.
pub fn resource5_type_name(resource_type: u32) -> Option<&'static str> {
    match resource_type {
        0x01 => Some("Generic"),
        0x07 => Some("Xbox 360 texture dictionary"),
        0x08 => Some("Texture dictionary"),
        0x1B => Some("Particles 2"),
        0x20 => Some("Bounds"),
        0x24 => Some("Particles"),
        0x6D => Some("Xbox 360 drawable"),
        0x6E => Some("Drawable"),
        0x70 => Some("Fragment"),
        _ => None,
    }
}

/// The RSC5 compression codec id as a readable label.
pub fn resource5_codec_name(codec: u16) -> Option<&'static str> {
    match codec {
        0xDA78 => Some("Deflate"),
        0xF505 => Some("LZX"),
        _ => None,
    }
}

/// Reads a resource header from the first bytes of a file. `file_len` is the
/// whole file's length and supplies the stored body size. `None` means these
/// bytes are not a recognised resource header.
pub fn parse_resource_header(head: &[u8], file_len: u64) -> Option<ResourceHeader> {
    let magic = u32::from_le_bytes(head.get(..4)?.try_into().ok()?);
    match magic {
        RSC7_MAGIC => {
            if head.len() < RSC7_HEADER_BYTES {
                return Some(ResourceHeader::IncompleteRsc7);
            }
            let version = u32::from_le_bytes(head[4..8].try_into().ok()?);
            let system_flags = u32::from_le_bytes(head[8..12].try_into().ok()?);
            let graphics_flags = u32::from_le_bytes(head[12..16].try_into().ok()?);
            Some(ResourceHeader::Rsc7(Resource7 {
                version,
                system_flags,
                graphics_flags,
                system_size: resource_size_from_flags(system_flags),
                graphics_size: resource_size_from_flags(graphics_flags),
                body_size: file_len.saturating_sub(RSC7_HEADER_BYTES as u64),
            }))
        }
        RSC8_MAGIC => Some(
            head.get(4)
                .map(|version| ResourceHeader::Rsc8 { version: *version })
                .unwrap_or(ResourceHeader::IncompleteRsc8),
        ),
        RSC5_MAGIC => {
            if head.len() < RSC5_HEADER_BYTES {
                return Some(ResourceHeader::IncompleteRsc5);
            }
            let resource_type = u32::from_le_bytes(head[4..8].try_into().ok()?);
            let flags = u32::from_le_bytes(head[8..12].try_into().ok()?);
            if head.len() >= 16 && u32::from_le_bytes(head[12..16].try_into().ok()?) == ZSTD_MAGIC {
                return Some(ResourceHeader::Rdr5(Resource5Rdr {
                    resource_type,
                    flags,
                    body_size: file_len.saturating_sub(RDR5_HEADER_BYTES as u64),
                }));
            }
            let codec = u16::from_le_bytes(head[12..14].try_into().ok()?);
            let (system_size, graphics_size) = rsc5_section_sizes(flags);
            Some(ResourceHeader::Rsc5(Resource5 {
                resource_type,
                flags,
                codec,
                system_size,
                graphics_size,
                body_size: file_len.saturating_sub(RSC5_HEADER_BYTES as u64),
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rsc7(version: u32, system_flags: u32, graphics_flags: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RSC7");
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&system_flags.to_le_bytes());
        bytes.extend_from_slice(&graphics_flags.to_le_bytes());
        bytes
    }

    #[test]
    fn page_flag_sizes_match_the_documented_examples() {
        assert_eq!(resource_size_from_flags(0), 0);
        assert_eq!(resource_size_from_flags(1 << 17), 8192);
        assert_eq!(resource_size_from_flags(1 << 11), 16384);
        assert_eq!(resource_size_from_flags(0x11), 262_144);
    }

    #[test]
    fn every_size_bit_contributes_its_documented_page_count() {
        // One page is 0x200 bytes; each flag bit selects how many pages.
        for (flags, expected) in [
            (1 << 27, 512),
            (1 << 26, 1024),
            (1 << 25, 2048),
            (1 << 24, 4096),
            (1 << 17, 8192),
            (1 << 11, 16_384),
            (1 << 7, 32_768),
            (1 << 5, 65_536),
            (1 << 4, 131_072),
        ] {
            assert_eq!(resource_size_from_flags(flags), expected, "{flags:#x}");
        }
        let every_bit: u32 = [
            1 << 27,
            1 << 26,
            1 << 25,
            1 << 24,
            1 << 17,
            1 << 11,
            1 << 7,
            1 << 5,
            1 << 4,
        ]
        .into_iter()
        .fold(0, |flags, bit| flags | bit);
        // 1 + 2 + 4 + 8 + 16 + 32 + 64 + 128 + 256 pages of 0x200 bytes.
        assert_eq!(resource_size_from_flags(every_bit), 512 * 511);
    }

    #[test]
    fn an_rsc7_header_reports_version_sections_and_stored_body() {
        let head = rsc7(165, (0xA << 28) | (1 << 17), 0x5000_0000);
        let Some(ResourceHeader::Rsc7(info)) = parse_resource_header(&head, 116) else {
            panic!("expected an RSC7 header");
        };
        assert_eq!(info.version, 165);
        assert_eq!((info.system_size, info.graphics_size), (8192, 0));
        assert_eq!(info.body_size, 100);
        assert_eq!(
            (info.system_flags, info.graphics_flags),
            (0xA002_0000, 0x5000_0000)
        );
    }

    #[test]
    fn an_rdr_resource_header_reports_type_flags_and_zstd_body() {
        let mut head = Vec::new();
        head.extend_from_slice(b"RSC\x05");
        head.extend_from_slice(&0x1FB7_D21Eu32.to_le_bytes());
        head.extend_from_slice(&0xC000_0818u32.to_le_bytes());
        head.extend_from_slice(&ZSTD_MAGIC.to_le_bytes());
        let Some(ResourceHeader::Rdr5(info)) = parse_resource_header(&head, 112) else {
            panic!("expected an RDR resource header");
        };
        assert_eq!(info.resource_type, 0x1FB7_D21E);
        assert_eq!(info.flags, 0xC000_0818);
        assert_eq!(info.body_size, 100);
    }

    #[test]
    fn shorter_and_newer_headers_stay_honest() {
        assert_eq!(
            parse_resource_header(b"RSC7", 4),
            Some(ResourceHeader::IncompleteRsc7)
        );
        assert_eq!(
            parse_resource_header(b"RSC8", 4),
            Some(ResourceHeader::IncompleteRsc8)
        );
        assert_eq!(
            parse_resource_header(b"RSC\x05", 4),
            Some(ResourceHeader::IncompleteRsc5)
        );
        let mut rsc8 = b"RSC8".to_vec();
        rsc8.push(0xA2);
        assert_eq!(
            parse_resource_header(&rsc8, 16),
            Some(ResourceHeader::Rsc8 { version: 0xA2 })
        );
        assert_eq!(parse_resource_header(b"RPF7", 16), None);
        assert_eq!(parse_resource_header(b"RSC", 16), None);
    }

    #[test]
    fn an_rsc5_header_reports_type_codec_sections_and_stored_body() {
        let mut head = Vec::new();
        head.extend_from_slice(b"RSC\x05");
        head.extend_from_slice(&0x6Eu32.to_le_bytes());
        head.extend_from_slice(&(0x1u32 | (1 << 15)).to_le_bytes());
        head.extend_from_slice(&0xDA78u16.to_le_bytes());
        let Some(ResourceHeader::Rsc5(info)) = parse_resource_header(&head, 114) else {
            panic!("expected an RSC5 header");
        };
        assert_eq!(info.resource_type, 0x6E);
        assert_eq!(info.codec, 0xDA78);
        assert_eq!((info.system_size, info.graphics_size), (256, 256));
        assert_eq!(info.body_size, 100);
        assert_eq!(resource5_type_name(0x6E), Some("Drawable"));
        assert_eq!(resource5_type_name(0x08), Some("Texture dictionary"));
        assert_eq!(resource5_codec_name(0xDA78), Some("Deflate"));
        assert_eq!(resource5_codec_name(0xF505), Some("LZX"));
        assert_eq!(resource5_type_name(0x9999), None);
    }
}
