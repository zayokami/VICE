//! A read-only hex view of any project file. Rows are 16 bytes. Bytes are read in
//! 64 KiB chunks on demand, and only a bounded number of chunks stay in memory,
//! so files of any size open instantly. Row positions use `u64`, not pixels, so
//! scrolling stays exact even in multi-gigabyte archives.

use gpui_kit::{Entity, FocusHandle, Subscription, component::input::InputState};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

pub const ROW_BYTES: u64 = 16;
pub const CHUNK_BYTES: u64 = 64 * 1024;
/// Chunks kept in memory: 4 MiB in all.
const CACHED_CHUNKS: usize = 64;
/// Rows the viewport could show; more than any screen, so loads never lag the view.
pub const LOOKAHEAD_ROWS: u64 = 256;

/// A file format recognised from its first bytes. Matching a signature does not
/// prove the rest of the file is valid; it only names what the header claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signature {
    Rpf(char),
    Rsc(char),
    Dds,
    Png,
    Jpeg,
    Zip,
    Gzip,
    Ogg,
    Wav,
    Executable,
    Xml,
    Utf8Bom,
}

pub fn signature(head: &[u8]) -> Option<Signature> {
    // RPF7 and RPF8 store the reversed tag ("7FPR"); older RPFs spell it out.
    if let [digit @ b'0'..=b'9', b'F', b'P', b'R', ..] = head {
        return Some(Signature::Rpf(char::from(*digit)));
    }
    if let [b'R', b'P', b'F', digit @ b'0'..=b'9', ..] = head {
        return Some(Signature::Rpf(char::from(*digit)));
    }
    if let [b'R', b'S', b'C', digit @ b'0'..=b'9', ..] = head {
        return Some(Signature::Rsc(char::from(*digit)));
    }
    Some(match head {
        [b'D', b'D', b'S', b' ', ..] => Signature::Dds,
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Signature::Png,
        [0xff, 0xd8, 0xff, ..] => Signature::Jpeg,
        [b'P', b'K', 0x03, 0x04, ..] => Signature::Zip,
        [0x1f, 0x8b, ..] => Signature::Gzip,
        [b'O', b'g', b'g', b'S', ..] => Signature::Ogg,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => Signature::Wav,
        [b'M', b'Z', ..] => Signature::Executable,
        [b'<', b'?', b'x', b'm', b'l', ..] => Signature::Xml,
        [0xef, 0xbb, 0xbf, ..] => Signature::Utf8Bom,
        _ => return None,
    })
}

/// Parses an offset typed by the user: `416`, `0x1A0`, `1A0h`, or `1A0`
/// (letters make it hexadecimal). Spaces and underscores are ignored.
pub fn parse_offset(text: &str) -> Option<u64> {
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '_')
        .collect();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        return u64::from_str_radix(hex, 16).ok();
    }
    if let Some(hex) = lower.strip_suffix('h') {
        return u64::from_str_radix(hex, 16).ok();
    }
    if lower.bytes().all(|byte| byte.is_ascii_digit()) {
        return lower.parse().ok();
    }
    u64::from_str_radix(&lower, 16).ok()
}

/// Hex digits needed for any offset in a file of `len` bytes, at least eight.
pub fn offset_digits(len: u64) -> usize {
    let last = len.saturating_sub(1);
    (64 - last.leading_zeros() as usize).div_ceil(4).max(8)
}

/// The printable ASCII form of a byte, or a middle dot.
pub fn ascii(byte: u8) -> char {
    if (0x20..0x7f).contains(&byte) {
        char::from(byte)
    } else {
        '·'
    }
}

pub fn row_count(len: u64) -> u64 {
    len.div_ceil(ROW_BYTES)
}

pub enum Chunk {
    Loading,
    Ready(Arc<[u8]>),
    Failed,
}

/// Loaded chunks keyed by chunk index, evicting the ones farthest from the view.
#[derive(Default)]
pub struct ChunkCache {
    chunks: HashMap<u64, Chunk>,
}

impl ChunkCache {
    pub fn get(&self, index: u64) -> Option<&Chunk> {
        self.chunks.get(&index)
    }

    pub fn insert(&mut self, index: u64, chunk: Chunk) {
        self.chunks.insert(index, chunk);
    }

    pub fn remove(&mut self, index: u64) {
        self.chunks.remove(&index);
    }

    /// Drops chunks farthest from `near` until at most the cache limit remain.
    pub fn trim(&mut self, near: u64) {
        while self.chunks.len() > CACHED_CHUNKS {
            let Some(far) = self
                .chunks
                .keys()
                .copied()
                .max_by_key(|index| index.abs_diff(near))
            else {
                return;
            };
            self.chunks.remove(&far);
        }
    }

    pub fn clear_failed(&mut self) {
        self.chunks
            .retain(|_, chunk| !matches!(chunk, Chunk::Failed));
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
    }

    /// The byte at `offset`, if its chunk has loaded.
    pub fn byte(&self, offset: u64) -> Option<u8> {
        match self.chunks.get(&(offset / CHUNK_BYTES))? {
            Chunk::Ready(bytes) => bytes.get((offset % CHUNK_BYTES) as usize).copied(),
            _ => None,
        }
    }
}

/// The open hex view of one file.
pub struct HexView {
    pub path: PathBuf,
    /// Distinguishes reads for this view from reads for an earlier one.
    pub id: u64,
    /// The file length from the first read; `None` until it arrives.
    pub len: Option<u64>,
    pub signature: Option<Signature>,
    pub chunks: ChunkCache,
    /// The scroll position and the visible rows, owned by the uniform list.
    pub scroll: gpui_kit::UniformListScrollHandle,
    /// The byte the user picked or jumped to.
    pub mark: Option<u64>,
    /// The file's length changed after it was opened.
    pub changed: bool,
    /// Why the last read failed, already worded for the interface.
    pub error: Option<String>,
    pub focus: FocusHandle,
    pub goto: Entity<InputState>,
    pub goto_error: Option<String>,
    pub _goto_events: Subscription,
}

impl HexView {
    /// The first row the list shows, including a scroll requested this frame.
    pub fn top_row(&self) -> usize {
        let state = self.scroll.0.borrow();
        state
            .deferred_scroll_to_item
            .as_ref()
            .map(|target| target.item_index)
            .unwrap_or_else(|| state.base_handle.logical_scroll_top().0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_name_rage_and_common_formats_from_the_header() {
        assert_eq!(signature(b"7FPR\0\0\0\0"), Some(Signature::Rpf('7')));
        assert_eq!(signature(b"2FPR"), Some(Signature::Rpf('2')));
        assert_eq!(signature(b"RPF2"), Some(Signature::Rpf('2')));
        assert_eq!(signature(b"RPF6"), Some(Signature::Rpf('6')));
        assert_eq!(signature(b"RSC7\x01\0\0\0"), Some(Signature::Rsc('7')));
        assert_eq!(signature(b"DDS |\0\0\0"), Some(Signature::Dds));
        assert_eq!(
            signature(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0]),
            Some(Signature::Png)
        );
        assert_eq!(signature(b"RIFF\x10\0\0\0WAVEfmt "), Some(Signature::Wav));
        assert_eq!(signature(b"RIFF\x10\0\0\0AVI "), None);
        assert_eq!(signature(b"MZ\x90\0"), Some(Signature::Executable));
        assert_eq!(signature(b"FPR7"), None);
        assert_eq!(signature(b""), None);
        assert_eq!(signature(b"D"), None);
    }

    #[test]
    fn offsets_parse_as_decimal_or_hexadecimal() {
        assert_eq!(parse_offset("416"), Some(416));
        assert_eq!(parse_offset("0x1A0"), Some(0x1a0));
        assert_eq!(parse_offset(" 0X1a0 "), Some(0x1a0));
        assert_eq!(parse_offset("1A0h"), Some(0x1a0));
        assert_eq!(parse_offset("1a0"), Some(0x1a0));
        assert_eq!(parse_offset("1_000"), Some(1000));
        assert_eq!(parse_offset("ffff ffff"), Some(0xffff_ffff));
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("0x"), None);
        assert_eq!(parse_offset("12g"), None);
        assert_eq!(parse_offset("-4"), None);
    }

    #[test]
    fn rows_and_offsets_cover_the_whole_file() {
        assert_eq!(row_count(0), 0);
        assert_eq!(row_count(1), 1);
        assert_eq!(row_count(16), 1);
        assert_eq!(row_count(17), 2);
        assert_eq!(offset_digits(0), 8);
        assert_eq!(offset_digits(0xffff_ffff + 1), 8);
        assert_eq!(offset_digits(0x1_0000_0001), 9);
        assert_eq!(offset_digits(u64::MAX), 16);
        assert_eq!(ascii(b'A'), 'A');
        assert_eq!(ascii(b' '), ' ');
        assert_eq!(ascii(0), '·');
        assert_eq!(ascii(0x7f), '·');
        assert_eq!(ascii(0xe4), '·');
    }

    #[test]
    fn the_cache_keeps_chunks_near_the_view_and_reads_bytes_across_chunks() {
        let mut cache = ChunkCache::default();
        for index in 0..100 {
            cache.insert(
                index,
                Chunk::Ready(Arc::from(vec![index as u8; CHUNK_BYTES as usize])),
            );
        }
        cache.trim(90);
        assert!(cache.get(90).is_some() && cache.get(99).is_some());
        assert!(cache.get(0).is_none());
        assert_eq!(cache.chunks.len(), CACHED_CHUNKS);
        assert_eq!(cache.byte(90 * CHUNK_BYTES + 5), Some(90));
        assert_eq!(cache.byte(0), None);
        cache.insert(200, Chunk::Failed);
        cache.clear_failed();
        assert!(cache.get(200).is_none());
    }
}
