//! Red Dead Redemption resources: a 12-byte RSC5 header followed by a
//! Zstandard frame. VICE decompresses the body and reads the ActionTree
//! (`.wat`) root node; other resource types remain opaque.

use ruzstd::decoding::StreamingDecoder;
use std::io::Read;

/// Stored RDR resources larger than this are not opened.
pub const MAX_RDR_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// A decompressed body is bounded separately from its stored size.
pub const MAX_RDR_BODY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// ActionTree fields are read from this much of the body; larger bodies still
/// report their decompressed size.
const ACTION_TREE_WINDOW: usize = 64 * 1024 * 1024;

const ACTION_TREE_VFT: u32 = 0x049F_FF38;
const ACTION_NODE_VFT: u32 = 0x04C9_E138;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdrBody {
    pub decompressed_size: u64,
    /// Present for the `.wat` ActionTree resource.
    pub action_tree: Option<ActionTree>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionTree {
    pub root_type: u8,
    pub root_name: Option<u32>,
    pub children: usize,
    pub conditions: usize,
    pub tracks: usize,
}

/// Decompresses an RDR resource body. `bytes` includes the 12-byte header.
#[cfg(test)]
pub fn parse(bytes: &[u8]) -> Result<RdrBody, String> {
    if bytes.len() < 12 || bytes[..4] != *b"RSC\x05" {
        return Err("the file is not an RDR resource".into());
    }
    decode_body(&bytes[12..])
}

/// Decompresses an RDR resource from disk without loading the stored file.
pub fn parse_file(path: &std::path::Path) -> Result<RdrBody, String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)
        .map_err(|error| error.to_string())?;
    if header[..4] != *b"RSC\x05" {
        return Err("the file is not an RDR resource".into());
    }
    file.seek(SeekFrom::Start(12))
        .map_err(|error| error.to_string())?;
    decode_body(file)
}

fn decode_body(reader: impl Read) -> Result<RdrBody, String> {
    let decoder = StreamingDecoder::new(reader)
        .map_err(|error| format!("the zstd data is invalid: {error}"))?;
    let mut body = Vec::with_capacity(ACTION_TREE_WINDOW.min(1024 * 1024));
    let mut buffer = [0u8; 64 * 1024];
    let mut reader = decoder;
    let mut total = 0u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_RDR_BODY_BYTES {
            return Err("the decompressed body is too large".into());
        }
        if body.len() < ACTION_TREE_WINDOW {
            let take = read.min(ACTION_TREE_WINDOW - body.len());
            body.extend_from_slice(&buffer[..take]);
        }
    }
    if total == 0 {
        return Err("the decompressed body is empty".into());
    }
    Ok(RdrBody {
        decompressed_size: total,
        action_tree: parse_action_tree(&body),
    })
}

fn parse_action_tree(body: &[u8]) -> Option<ActionTree> {
    if u32_at(body, 0)? != ACTION_TREE_VFT {
        return None;
    }
    let root = system_pointer(body, 8)?;
    if u32_at(body, root)? != ACTION_NODE_VFT {
        return None;
    }
    let root_type = *body.get(root + 27)?;
    let children = usize::from(u16_at(body, root + 12)?);
    let (root_name, conditions, tracks) = if matches!(root_type, 3 | 4) {
        (
            u32_at(body, root + 32),
            usize::from(u16_at(body, root + 44)?),
            usize::from(u16_at(body, root + 52)?),
        )
    } else {
        (None, 0, 0)
    };
    Some(ActionTree {
        root_type,
        root_name,
        children,
        conditions,
        tracks,
    })
}

fn system_pointer(body: &[u8], offset: usize) -> Option<usize> {
    let word = u32_at(body, offset)?;
    if word >> 28 != 5 {
        return None;
    }
    let offset = (word & 0x0FFF_FFFF) as usize;
    (offset < body.len()).then_some(offset)
}

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|bytes| u16::from_le_bytes(bytes.try_into().unwrap()))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One uncompressed Zstandard block, valid for bodies under 128 KiB.
    pub(crate) fn zstd_frame(body: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20];
        frame.push(body.len() as u8);
        let header = ((body.len() as u32) << 3) | 1;
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(body);
        frame
    }

    pub(crate) fn sample_action_tree_body() -> Vec<u8> {
        let mut body = vec![0u8; 0x60];
        body[0..4].copy_from_slice(&ACTION_TREE_VFT.to_le_bytes());
        body[8..12].copy_from_slice(&(0x5000_0020u32).to_le_bytes());
        body[0x20..0x24].copy_from_slice(&ACTION_NODE_VFT.to_le_bytes());
        body[0x20 + 12..0x20 + 14].copy_from_slice(&2u16.to_le_bytes());
        body[0x20 + 27] = 3;
        body[0x20 + 32..0x20 + 36].copy_from_slice(&0x5362_2F77u32.to_le_bytes());
        body[0x20 + 44..0x20 + 46].copy_from_slice(&3u16.to_le_bytes());
        body[0x20 + 52..0x20 + 54].copy_from_slice(&4u16.to_le_bytes());
        body
    }

    #[test]
    fn reads_an_action_tree_body() {
        let body = sample_action_tree_body();
        let mut file = Vec::new();
        file.extend_from_slice(b"RSC\x05");
        file.extend_from_slice(&0x1FB7_D21Eu32.to_le_bytes());
        file.extend_from_slice(&0xC000_0818u32.to_le_bytes());
        file.extend_from_slice(&zstd_frame(&body));
        let parsed = parse(&file).unwrap();
        assert_eq!(parsed.decompressed_size, body.len() as u64);
        assert_eq!(
            parsed.action_tree,
            Some(ActionTree {
                root_type: 3,
                root_name: Some(0x5362_2F77),
                children: 2,
                conditions: 3,
                tracks: 4,
            })
        );
    }
}
