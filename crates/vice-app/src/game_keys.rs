//! Locates RPF keys in the user's own game executables. A key is used in
//! memory for one archive read; it is never written, logged, shown, or sent.

use aes::Aes256;
use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};

pub(crate) const KEY_BYTES: usize = 32;

/// Each archive family encrypts its table of contents a little differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyLayout {
    /// GTA IV RPF2/RPF3: AES-256-ECB over the TOC at 0x800, sixteen rounds.
    Rpf2,
    /// Max Payne 3 RPF4: AES-256-ECB over the TOC at 0x800, sixteen rounds.
    Rpf4,
    /// GTA IV IMG3: AES-256-ECB over the first header words and table, sixteen rounds.
    Img3,
    /// Red Dead Redemption RPF6: AES-256-ECB over entries and names, sixteen rounds.
    Rpf6,
    /// GTA V RPF7: AES-256-ECB over entries and names separately, one round.
    Rpf7Aes,
}

impl KeyLayout {
    fn rounds(self) -> usize {
        match self {
            Self::Rpf7Aes => 1,
            Self::Rpf2 | Self::Rpf4 | Self::Img3 | Self::Rpf6 => 16,
        }
    }
}

pub(crate) fn decrypt_archive(data: &mut [u8], key: &[u8; KEY_BYTES], layout: KeyLayout) {
    decrypt_aes(data, key, layout.rounds());
}

pub(crate) fn encrypt_archive(data: &mut [u8], key: &[u8; KEY_BYTES], layout: KeyLayout) {
    encrypt_aes(data, key, layout.rounds());
}

fn decrypt_aes(data: &mut [u8], key: &[u8; KEY_BYTES], rounds: usize) {
    if data.len() < 16 {
        return;
    }
    let cipher = Aes256::new(&Array::from(*key));
    let full = data.len() & !15;
    for _ in 0..rounds {
        for block in data[..full].as_chunks_mut::<16>().0 {
            let block = <&mut aes::Block>::try_from(&mut block[..]).expect("a 16-byte AES block");
            cipher.decrypt_block(block);
        }
    }
}

/// Tries every four-byte-aligned 32-byte window in the executable, accepting a
/// key only when it turns the first TOC entry into a plausible root directory.
/// The archive's own header is the oracle, so no key material is built in.
pub(crate) fn find_key(
    exe: &[u8],
    encrypted_probe: &[u8],
    entries: u32,
    layout: KeyLayout,
    cancelled: impl Fn() -> bool,
) -> Option<[u8; KEY_BYTES]> {
    let head: [u8; 32] = encrypted_probe.get(..32)?.try_into().ok()?;
    let mut plain = [0u8; 32];
    for (index, window) in exe.windows(KEY_BYTES).step_by(4).enumerate() {
        if index & 0x3FF == 0 && cancelled() {
            return None;
        }
        if window.iter().all(|byte| *byte == 0) {
            continue;
        }
        let key: [u8; KEY_BYTES] = window.try_into().ok()?;
        plain.copy_from_slice(&head);
        decrypt_aes(&mut plain, &key, layout.rounds());
        if plausible_root(layout, &plain, entries) {
            return Some(key);
        }
    }
    None
}

fn plausible_root(layout: KeyLayout, plain: &[u8; 32], entries: u32) -> bool {
    match layout {
        KeyLayout::Rpf2 => {
            let name = u32::from_le_bytes(plain[0..4].try_into().unwrap());
            let offset_flags = u32::from_le_bytes(plain[8..12].try_into().unwrap());
            let count = u32::from_le_bytes(plain[12..16].try_into().unwrap()) & 0x0FFF_FFFF;
            // RPF3 audio roots use the 0xBAADF00D sentinel instead of an offset.
            if (name != 0 && name != 0xBAAD_F00D) || offset_flags & 0x8000_0000 == 0 {
                return false;
            }
            let first = offset_flags & 0x7FFF_FFFF;
            first > 0 && first <= entries && count <= entries - first
        }
        KeyLayout::Rpf4 => {
            let name = u32::from_le_bytes(plain[0..4].try_into().unwrap());
            let offset_flags = u32::from_le_bytes(plain[8..12].try_into().unwrap());
            let count = u32::from_le_bytes(plain[12..16].try_into().unwrap()) & 0x3FFF_FFFF;
            if (name != 0 && name != 0xBAAD_F00D) || offset_flags & 0x8000_0000 == 0 {
                return false;
            }
            let first = offset_flags & 0x7FFF_FFFF;
            first > 0 && first <= entries && count <= entries - first
        }
        KeyLayout::Img3 => {
            let magic = u32::from_le_bytes(plain[0..4].try_into().unwrap());
            let version = u32::from_le_bytes(plain[4..8].try_into().unwrap());
            magic == 0xA94E_2A52 && version == 3
        }
        KeyLayout::Rpf6 => {
            let name = u32::from_be_bytes(plain[0..4].try_into().unwrap());
            let offset_flags = u32::from_be_bytes(plain[8..12].try_into().unwrap());
            let count = u32::from_be_bytes(plain[12..16].try_into().unwrap()) & 0x0FFF_FFFF;
            let unknown = u32::from_be_bytes(plain[16..20].try_into().unwrap());
            if name != 0 || offset_flags & 0x8000_0000 == 0 || unknown != 0 {
                return false;
            }
            let first = offset_flags & 0x7FFF_FFFF;
            first <= entries && count <= entries - first && (count == 0 || first > 0)
        }
        KeyLayout::Rpf7Aes => {
            let name = u32::from_le_bytes(plain[0..4].try_into().unwrap());
            let tag = u32::from_le_bytes(plain[4..8].try_into().unwrap());
            let first = u32::from_le_bytes(plain[8..12].try_into().unwrap());
            let count = u32::from_le_bytes(plain[12..16].try_into().unwrap());
            name == 0
                && tag == 0x7FFF_FF00
                && first > 0
                && first <= entries
                && count <= entries - first
        }
    }
}

/// Encrypts the way the games do.
pub(crate) fn encrypt_aes(data: &mut [u8], key: &[u8; KEY_BYTES], rounds: usize) {
    let cipher = Aes256::new(&Array::from(*key));
    let full = data.len() & !15;
    for _ in 0..rounds {
        for block in data[..full].as_chunks_mut::<16>().0 {
            let block = <&mut aes::Block>::try_from(&mut block[..]).expect("a 16-byte AES block");
            cipher.encrypt_block(block);
        }
    }
}

#[cfg(test)]
pub(crate) fn test_key() -> [u8; KEY_BYTES] {
    [0x5A; KEY_BYTES]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_head(layout: KeyLayout) -> [u8; 32] {
        let mut head = [0u8; 32];
        match layout {
            KeyLayout::Rpf2 => {
                head[8..12].copy_from_slice(&0x8000_0001u32.to_le_bytes());
                head[12..16].copy_from_slice(&2u32.to_le_bytes());
            }
            KeyLayout::Rpf4 => {
                head[8..12].copy_from_slice(&0x8000_0001u32.to_le_bytes());
                head[12..16].copy_from_slice(&2u32.to_le_bytes());
            }
            KeyLayout::Img3 => {
                head[0..4].copy_from_slice(&0xA94E_2A52u32.to_le_bytes());
                head[4..8].copy_from_slice(&3u32.to_le_bytes());
            }
            KeyLayout::Rpf6 => {
                head[8..12].copy_from_slice(&0x8000_0001u32.to_be_bytes());
                head[12..16].copy_from_slice(&2u32.to_be_bytes());
            }
            KeyLayout::Rpf7Aes => {
                head[4..8].copy_from_slice(&0x7FFF_FF00u32.to_le_bytes());
                head[8..12].copy_from_slice(&1u32.to_le_bytes());
                head[12..16].copy_from_slice(&2u32.to_le_bytes());
            }
        }
        head
    }

    #[test]
    fn accepts_the_rpf3_audio_root_sentinel() {
        let mut head = root_head(KeyLayout::Rpf2);
        head[0..4].copy_from_slice(&0xBAAD_F00Du32.to_le_bytes());
        assert!(plausible_root(KeyLayout::Rpf2, &head, 4));
        head[0..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        assert!(!plausible_root(KeyLayout::Rpf2, &head, 4));
    }

    #[test]
    fn finds_a_key_for_each_archive_layout() {
        for layout in [
            KeyLayout::Rpf2,
            KeyLayout::Rpf4,
            KeyLayout::Img3,
            KeyLayout::Rpf6,
            KeyLayout::Rpf7Aes,
        ] {
            let key = test_key();
            let plain = root_head(layout);
            let mut encrypted = plain;
            encrypt_aes(&mut encrypted, &key, layout.rounds());

            let mut exe = vec![0xA5u8; 2048];
            exe[512..512 + KEY_BYTES].copy_from_slice(&key);

            let found = find_key(&exe, &encrypted, 3, layout, || false).expect("the key");
            assert_eq!(found, key);
            decrypt_archive(&mut encrypted, &found, layout);
            assert_eq!(encrypted, plain);
        }
    }

    #[test]
    fn an_executable_without_the_key_yields_nothing() {
        let exe = vec![0xA5u8; 512];
        for layout in [
            KeyLayout::Rpf2,
            KeyLayout::Rpf4,
            KeyLayout::Img3,
            KeyLayout::Rpf6,
            KeyLayout::Rpf7Aes,
        ] {
            let mut encrypted = root_head(layout);
            encrypt_aes(&mut encrypted, &test_key(), layout.rounds());
            assert_eq!(find_key(&exe, &encrypted, 3, layout, || false), None);
        }
    }

    #[test]
    fn a_cancelled_scan_stops_before_finding_the_key() {
        let key = test_key();
        let mut encrypted = root_head(KeyLayout::Rpf6);
        encrypt_aes(&mut encrypted, &key, 16);
        let mut exe = vec![0xA5u8; 2048];
        exe[512..512 + KEY_BYTES].copy_from_slice(&key);
        assert_eq!(
            find_key(&exe, &encrypted, 3, KeyLayout::Rpf6, || true),
            None
        );
    }
}
