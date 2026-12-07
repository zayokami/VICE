//! GTA IV texture dictionaries (`.wtd`). The standalone file is a GTA IV RSC5
//! resource: a 14-byte header, then a raw-deflate stream holding the system and
//! graphics sections. Only the base mip is decoded for the preview.

use flate2::read::DeflateDecoder;
use gpui_kit::{FocusHandle, RenderImage, UniformListScrollHandle};
use std::{fmt, io::Read as _, path::PathBuf, sync::Arc};

const WTD_MAGIC: u32 = 0x0543_5352;
const TEXTURE_TYPE: u32 = 8;
const CODEC_DEFLATE: u16 = 0xDA78;
#[cfg(test)]
const CODEC_LZX: u16 = 0xF505;
const SYSTEM_BASE: u32 = 0x5000_0000;
const GRAPHICS_BASE: u32 = 0x6000_0000;
const MAX_SYSTEM: u64 = 64 * 1024 * 1024;
const MAX_GRAPHICS: u64 = 512 * 1024 * 1024;
pub const MAX_WTD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WtdHeader {
    pub resource_type: u32,
    pub flags: u32,
    pub codec: u16,
}

impl WtdHeader {
    pub fn system_size(self) -> u64 {
        system_size(self.flags)
    }

    pub fn graphics_size(self) -> u64 {
        graphics_size(self.flags)
    }

    pub fn is_supported(self) -> bool {
        self.resource_type == TEXTURE_TYPE && self.codec == CODEC_DEFLATE
    }
}

#[derive(Debug)]
pub enum WtdError {
    NotWtd,
    Incomplete,
    UnsupportedType(u32),
    UnsupportedCodec(u16),
    TooLarge,
    Deflate(String),
    Malformed(&'static str),
}

impl fmt::Display for WtdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWtd => f.write_str("not a GTA IV texture dictionary"),
            Self::Incomplete => f.write_str("the resource header is incomplete"),
            Self::UnsupportedType(resource_type) => {
                write!(
                    f,
                    "resource type {resource_type}, expected a texture dictionary"
                )
            }
            Self::UnsupportedCodec(codec) => {
                write!(f, "unsupported compression codec 0x{codec:04X}")
            }
            Self::TooLarge => f.write_str("the texture dictionary is too large"),
            Self::Deflate(reason) => write!(f, "corrupt deflate stream: {reason}"),
            Self::Malformed(reason) => f.write_str(reason),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WtdFormat {
    Dxt1,
    Dxt3,
    Dxt5,
    A8R8G8B8,
    L8,
    Unknown(u32),
}

impl WtdFormat {
    fn from_u32(value: u32) -> Self {
        match value {
            0x3154_5844 => Self::Dxt1,
            0x3354_5844 => Self::Dxt3,
            0x3554_5844 => Self::Dxt5,
            21 => Self::A8R8G8B8,
            50 => Self::L8,
            other => Self::Unknown(other),
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::Dxt1 => "DXT1".into(),
            Self::Dxt3 => "DXT3".into(),
            Self::Dxt5 => "DXT5".into(),
            Self::A8R8G8B8 => "A8R8G8B8".into(),
            Self::L8 => "L8".into(),
            Self::Unknown(value) => format!("Unknown (0x{value:08X})"),
        }
    }

    fn block_bytes(self) -> Option<usize> {
        match self {
            Self::Dxt1 => Some(8),
            Self::Dxt3 | Self::Dxt5 => Some(16),
            _ => None,
        }
    }

    fn base_size(self, width: u16, height: u16) -> Option<usize> {
        let (w, h) = (usize::from(width), usize::from(height));
        match self {
            Self::Dxt1 | Self::Dxt3 | Self::Dxt5 => {
                let bytes = self.block_bytes()?;
                Some(w.div_ceil(4).max(1) * h.div_ceil(4).max(1) * bytes)
            }
            Self::A8R8G8B8 => Some(w * h * 4),
            Self::L8 => Some(w * h),
            Self::Unknown(_) => None,
        }
    }
}

#[derive(Clone)]
pub struct WtdTexture {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub format: WtdFormat,
    pub levels: u8,
    /// 0 = 2D, 1 = cube, 3 = volume.
    pub kind: u8,
    pub data_offset: usize,
    pub data_size: usize,
    /// Byte offset of this texture's info structure in the system section.
    pub info_offset: usize,
}

pub struct WtdDictionary {
    system: Vec<u8>,
    graphics: Vec<u8>,
    pub textures: Vec<WtdTexture>,
}

impl WtdDictionary {
    /// Rebuilds this dictionary with one texture replaced by a DDS texture,
    /// keeping every other texture and the system section's unknown fields.
    pub fn replace_with_dds(
        &self,
        index: usize,
        dds: &crate::texture::DdsTexture,
    ) -> Result<Vec<u8>, String> {
        use crate::texture::DdsTextureFormat;
        let texture = self
            .textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
        if texture.kind != 0 {
            return Err("cube and volume textures cannot be replaced yet".into());
        }
        let format = match dds.format {
            DdsTextureFormat::Dxt1 => WtdFormat::Dxt1,
            DdsTextureFormat::Dxt3 => WtdFormat::Dxt3,
            DdsTextureFormat::Dxt5 => WtdFormat::Dxt5,
            DdsTextureFormat::A8R8G8B8 => WtdFormat::A8R8G8B8,
            _ => return Err("this DDS format is not supported in a WTD".into()),
        };
        let expected = mip_chain_size(format, dds.width, dds.height, dds.levels)
            .ok_or_else(|| "the DDS mip data does not match its header".to_owned())?;
        if expected != dds.data.len() {
            return Err("the DDS mip data does not match its header".into());
        }
        let mut system = self.system.clone();
        let mut graphics = Vec::new();
        for (texture_index, texture) in self.textures.iter().enumerate() {
            let payload = if texture_index == index {
                dds.data.as_slice()
            } else {
                let size = mip_chain_size(
                    texture.format,
                    texture.width,
                    texture.height,
                    texture.levels,
                )
                .unwrap_or(texture.data_size);
                self.graphics
                    .get(texture.data_offset..texture.data_offset + size)
                    .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?
            };
            let offset = align_16(graphics.len() as u64) as usize;
            graphics.resize(offset, 0);
            graphics.extend_from_slice(payload);
            if texture.info_offset + 0x64 > system.len() {
                return Err("a texture structure is out of bounds".into());
            }
            put_u32(
                &mut system,
                texture.info_offset + 0x44,
                GRAPHICS_BASE | offset as u32,
            );
        }
        graphics.resize(align_512(graphics.len() as u64) as usize, 0);
        let info = texture.info_offset;
        put_u16(&mut system, info + 0x1C, dds.width);
        put_u16(&mut system, info + 0x1E, dds.height);
        let code = match format {
            WtdFormat::Dxt1 => 0x3154_5844,
            WtdFormat::Dxt3 => 0x3354_5844,
            WtdFormat::Dxt5 => 0x3554_5844,
            _ => 21,
        };
        put_u32(&mut system, info + 0x20, code);
        put_u16(
            &mut system,
            info + 0x24,
            row_pitch(format, dds.width)
                .unwrap_or(0)
                .min(usize::from(u16::MAX)) as u16,
        );
        system[info + 0x26] = 0;
        system[info + 0x27] = dds.levels;
        put_u32(&mut system, info + 0x48, 0);
        encode_wtd(&system, &graphics)
    }
}

impl WtdDictionary {
    /// Rebuilds this dictionary with new textures appended, keeping every
    /// existing texture info block (including unknown fields) and pixel chain.
    pub fn add_textures_from_dds(
        &self,
        additions: &[(String, crate::texture::DdsTexture)],
    ) -> Result<Vec<u8>, String> {
        use crate::texture::DdsTextureFormat;
        if additions.is_empty() {
            return Err("no textures were chosen".into());
        }
        let count = self.textures.len() + additions.len();
        if count > u16::MAX as usize {
            return Err("the dictionary is too large".into());
        }
        let mut names = Vec::with_capacity(count);
        for texture in &self.textures {
            names.push(texture.name.clone());
        }
        let mut formats = Vec::with_capacity(count);
        for (index, (name, dds)) in additions.iter().enumerate() {
            if name.is_empty()
                || name.len() > 255
                || name
                    .chars()
                    .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
            {
                return Err("the texture name is invalid".into());
            }
            if names.iter().enumerate().any(|(existing, other)| {
                existing != self.textures.len() + index && other.eq_ignore_ascii_case(name)
            }) {
                return Err("a texture with that name already exists".into());
            }
            names.push(name.clone());
            formats.push(match dds.format {
                DdsTextureFormat::Dxt1 => WtdFormat::Dxt1,
                DdsTextureFormat::Dxt3 => WtdFormat::Dxt3,
                DdsTextureFormat::Dxt5 => WtdFormat::Dxt5,
                DdsTextureFormat::A8R8G8B8 => WtdFormat::A8R8G8B8,
                _ => return Err("this DDS format is not supported in a WTD".into()),
            });
        }
        let hash_offset = 0x40u64;
        let list_offset = align_4(hash_offset + count as u64 * 4);
        let info_offset = align_4(list_offset + count as u64 * 4);
        let mut name_offset = info_offset + count as u64 * 0x64;
        let mut name_offsets = Vec::with_capacity(count);
        let mut encoded_names = Vec::new();
        for name in &names {
            name_offsets.push(name_offset);
            encoded_names.extend_from_slice(name.as_bytes());
            encoded_names.push(0);
            name_offset += name.len() as u64 + 1;
        }
        let system_size = align_512(name_offset) as usize;
        let mut system = vec![0u8; system_size];
        put_u32(&mut system, 0, 0x1234);
        put_u32(&mut system, 8, 0);
        put_u32(&mut system, 12, 1);
        put_u32(&mut system, 16, (SYSTEM_BASE as u64 + hash_offset) as u32);
        put_u16(&mut system, 20, count as u16);
        put_u32(&mut system, 24, (SYSTEM_BASE as u64 + list_offset) as u32);
        for (index, name) in names.iter().enumerate() {
            put_u32(
                &mut system,
                hash_offset as usize + index * 4,
                crate::rpf::joaat(name),
            );
            put_u32(
                &mut system,
                list_offset as usize + index * 4,
                (SYSTEM_BASE as u64 + info_offset + index as u64 * 0x64) as u32,
            );
        }
        let mut graphics = Vec::new();
        let mut data_pointers = Vec::with_capacity(count);
        for (index, texture) in self.textures.iter().enumerate() {
            let size = mip_chain_size(
                texture.format,
                texture.width,
                texture.height,
                texture.levels,
            )
            .unwrap_or(texture.data_size);
            let payload = self
                .graphics
                .get(texture.data_offset..texture.data_offset + size)
                .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?;
            data_pointers.push(place_wtd_payload(&mut graphics, payload));
            let old = self
                .system
                .get(texture.info_offset..texture.info_offset + 0x64)
                .ok_or_else(|| "a texture structure is out of bounds".to_owned())?;
            let info = info_offset as usize + index * 0x64;
            system[info..info + 0x64].copy_from_slice(old);
            put_u32(
                &mut system,
                info + 0x14,
                (SYSTEM_BASE as u64 + name_offsets[index]) as u32,
            );
        }
        for (offset, (_, dds)) in additions.iter().enumerate() {
            let index = self.textures.len() + offset;
            let format = formats[offset];
            data_pointers.push(place_wtd_payload(&mut graphics, &dds.data));
            let info = info_offset as usize + index * 0x64;
            put_u32(
                &mut system,
                info + 0x14,
                (SYSTEM_BASE as u64 + name_offsets[index]) as u32,
            );
            put_u16(&mut system, info + 0x1C, dds.width);
            put_u16(&mut system, info + 0x1E, dds.height);
            let code = match format {
                WtdFormat::Dxt1 => 0x3154_5844,
                WtdFormat::Dxt3 => 0x3354_5844,
                WtdFormat::Dxt5 => 0x3554_5844,
                _ => 21,
            };
            put_u32(&mut system, info + 0x20, code);
            put_u16(
                &mut system,
                info + 0x24,
                row_pitch(format, dds.width)
                    .unwrap_or(0)
                    .min(usize::from(u16::MAX)) as u16,
            );
            system[info + 0x26] = 0;
            system[info + 0x27] = dds.levels;
        }
        for (index, pointer) in data_pointers.into_iter().enumerate() {
            let info = info_offset as usize + index * 0x64;
            put_u32(&mut system, info + 0x44, GRAPHICS_BASE | pointer as u32);
        }
        let name_start = (info_offset + count as u64 * 0x64) as usize;
        system[name_start..name_start + encoded_names.len()].copy_from_slice(&encoded_names);
        graphics.resize(align_512(graphics.len() as u64) as usize, 0);
        encode_wtd(&system, &graphics)
    }

    /// Rebuilds the dictionary with one texture renamed.
    pub fn rename_texture(&self, index: usize, new_name: &str) -> Result<Vec<u8>, String> {
        self.textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
        if !texture_name_is_valid(new_name) {
            return Err("the texture name is invalid".into());
        }
        if self
            .textures
            .iter()
            .enumerate()
            .any(|(other, texture)| other != index && texture.name.eq_ignore_ascii_case(new_name))
        {
            return Err("a texture with that name already exists".into());
        }
        let names = self
            .textures
            .iter()
            .enumerate()
            .map(|(other, texture)| {
                if other == index {
                    new_name.to_owned()
                } else {
                    texture.name.clone()
                }
            })
            .collect::<Vec<_>>();
        self.rebuild_with_names(&names)
    }

    /// Rebuilds the dictionary without one texture.
    pub fn delete_texture(&self, index: usize) -> Result<Vec<u8>, String> {
        if self.textures.len() <= 1 {
            return Err("a dictionary must keep at least one texture".into());
        }
        if index >= self.textures.len() {
            return Err("texture index out of range".into());
        }
        let filtered = WtdDictionary {
            system: self.system.clone(),
            graphics: self.graphics.clone(),
            textures: self
                .textures
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, texture)| texture.clone())
                .collect(),
        };
        let names = filtered
            .textures
            .iter()
            .map(|texture| texture.name.clone())
            .collect::<Vec<_>>();
        filtered.rebuild_with_names(&names)
    }

    fn rebuild_with_names(&self, names: &[String]) -> Result<Vec<u8>, String> {
        let count = self.textures.len();
        if count == 0 {
            return Err("a dictionary must keep at least one texture".into());
        }
        if names.len() != count {
            return Err("the texture name count does not match".into());
        }
        if count > u16::MAX as usize {
            return Err("the dictionary is too large".into());
        }
        for name in names {
            if !texture_name_is_valid(name) {
                return Err("the texture name is invalid".into());
            }
        }
        let hash_offset = 0x40u64;
        let list_offset = align_4(hash_offset + count as u64 * 4);
        let info_offset = align_4(list_offset + count as u64 * 4);
        let mut name_offset = info_offset + count as u64 * 0x64;
        let mut name_offsets = Vec::with_capacity(count);
        let mut encoded_names = Vec::new();
        for name in names {
            name_offsets.push(name_offset);
            encoded_names.extend_from_slice(name.as_bytes());
            encoded_names.push(0);
            name_offset += name.len() as u64 + 1;
        }
        let system_size = align_512(name_offset) as usize;
        let mut system = vec![0u8; system_size];
        put_u32(&mut system, 0, 0x1234);
        put_u32(&mut system, 8, 0);
        put_u32(&mut system, 12, 1);
        put_u32(&mut system, 16, (SYSTEM_BASE as u64 + hash_offset) as u32);
        put_u16(&mut system, 20, count as u16);
        put_u32(&mut system, 24, (SYSTEM_BASE as u64 + list_offset) as u32);
        for (index, name) in names.iter().enumerate() {
            put_u32(
                &mut system,
                hash_offset as usize + index * 4,
                crate::rpf::joaat(name),
            );
            put_u32(
                &mut system,
                list_offset as usize + index * 4,
                (SYSTEM_BASE as u64 + info_offset + index as u64 * 0x64) as u32,
            );
        }
        let mut graphics = Vec::new();
        let mut data_pointers = Vec::with_capacity(count);
        for (index, texture) in self.textures.iter().enumerate() {
            let size = mip_chain_size(
                texture.format,
                texture.width,
                texture.height,
                texture.levels,
            )
            .unwrap_or(texture.data_size);
            let payload = self
                .graphics
                .get(texture.data_offset..texture.data_offset + size)
                .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?;
            data_pointers.push(place_wtd_payload(&mut graphics, payload));
            let old = self
                .system
                .get(texture.info_offset..texture.info_offset + 0x64)
                .ok_or_else(|| "a texture structure is out of bounds".to_owned())?;
            let info = info_offset as usize + index * 0x64;
            system[info..info + 0x64].copy_from_slice(old);
            put_u32(
                &mut system,
                info + 0x14,
                (SYSTEM_BASE as u64 + name_offsets[index]) as u32,
            );
        }
        for (index, pointer) in data_pointers.into_iter().enumerate() {
            let info = info_offset as usize + index * 0x64;
            put_u32(&mut system, info + 0x44, GRAPHICS_BASE | pointer as u32);
        }
        let name_start = (info_offset + count as u64 * 0x64) as usize;
        system[name_start..name_start + encoded_names.len()].copy_from_slice(&encoded_names);
        graphics.resize(align_512(graphics.len() as u64) as usize, 0);
        encode_wtd(&system, &graphics)
    }
}

fn texture_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name
            .chars()
            .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
}

fn align_4(value: u64) -> u64 {
    value.div_ceil(4) * 4
}

fn place_wtd_payload(graphics: &mut Vec<u8>, payload: &[u8]) -> u64 {
    let offset = align_16(graphics.len() as u64);
    graphics.resize(offset as usize, 0);
    graphics.extend_from_slice(payload);
    offset
}

fn align_16(value: u64) -> u64 {
    value.div_ceil(16) * 16
}

fn row_pitch(format: WtdFormat, width: u16) -> Option<usize> {
    let blocks = usize::from(width).div_ceil(4).max(1);
    match format {
        WtdFormat::Dxt1 => Some(blocks * 8),
        WtdFormat::Dxt3 | WtdFormat::Dxt5 => Some(blocks * 16),
        WtdFormat::A8R8G8B8 => Some(usize::from(width) * 4),
        WtdFormat::L8 => Some(usize::from(width)),
        WtdFormat::Unknown(_) => None,
    }
}

fn mip_chain_size(format: WtdFormat, width: u16, height: u16, levels: u8) -> Option<usize> {
    let mut total = 0usize;
    let (mut width, mut height) = (width, height);
    for _ in 0..levels.max(1) {
        total = total.checked_add(format.base_size(width, height)?)?;
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    Some(total)
}

fn encode_wtd(system: &[u8], graphics: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::write::DeflateEncoder;
    use std::io::Write as _;

    let flags = wtd_flags(system.len() as u64, graphics.len() as u64)?;
    let combined = [system, graphics].concat();
    let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&combined)
        .map_err(|error| error.to_string())?;
    let compressed = encoder.finish().map_err(|error| error.to_string())?;
    let mut file = Vec::with_capacity(14 + compressed.len());
    file.extend_from_slice(&WTD_MAGIC.to_le_bytes());
    file.extend_from_slice(&TEXTURE_TYPE.to_le_bytes());
    file.extend_from_slice(&flags.to_le_bytes());
    file.extend_from_slice(&CODEC_DEFLATE.to_le_bytes());
    file.extend_from_slice(&compressed);
    Ok(file)
}

impl WtdDictionary {
    pub fn to_dds(&self, index: usize) -> Result<Vec<u8>, String> {
        let texture = self
            .textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
        if texture.kind != 0 {
            return Err("cube and volume textures are not previewed yet".into());
        }
        let base = texture
            .format
            .base_size(texture.width, texture.height)
            .ok_or_else(|| "unknown texture format".to_owned())?;
        let end = texture
            .data_offset
            .checked_add(base)
            .ok_or_else(|| "pixel data is out of bounds".to_owned())?;
        let pixels = self
            .graphics
            .get(texture.data_offset..end)
            .ok_or_else(|| "pixel data is out of bounds".to_owned())?;
        Ok(write_dds(texture, pixels))
    }
}

pub fn parse_header(head: &[u8]) -> Option<WtdHeader> {
    if head.len() < 14 || u32_at(head, 0) != WTD_MAGIC {
        return None;
    }
    Some(WtdHeader {
        resource_type: u32_at(head, 4),
        flags: u32_at(head, 8),
        codec: u16_at(head, 12),
    })
}

pub fn parse(bytes: &[u8]) -> Result<WtdDictionary, WtdError> {
    let header = parse_header(bytes).ok_or(WtdError::NotWtd)?;
    if bytes.len() < 14 {
        return Err(WtdError::Incomplete);
    }
    if header.resource_type != TEXTURE_TYPE {
        return Err(WtdError::UnsupportedType(header.resource_type));
    }
    if header.codec != CODEC_DEFLATE {
        return Err(WtdError::UnsupportedCodec(header.codec));
    }
    let system_size = header.system_size();
    let graphics_size = header.graphics_size();
    if system_size > MAX_SYSTEM
        || graphics_size > MAX_GRAPHICS
        || system_size
            .checked_add(graphics_size)
            .is_none_or(|total| total > MAX_GRAPHICS + MAX_SYSTEM)
    {
        return Err(WtdError::TooLarge);
    }
    let expected = system_size + graphics_size;
    let mut decompressed = Vec::new();
    let mut decoder = DeflateDecoder::new(&bytes[14..]).take(expected.saturating_add(1));
    match decoder.read_to_end(&mut decompressed) {
        Ok(_) if !decompressed.is_empty() => {}
        Ok(_) => return Err(WtdError::Deflate("the stream was empty".into())),
        Err(error) => return Err(WtdError::Deflate(error.to_string())),
    }
    if system_size == 0 {
        return Err(WtdError::Malformed("the system section is empty"));
    }
    if decompressed.len() < system_size as usize {
        return Err(WtdError::Malformed(
            "the decompressed data is shorter than the system section",
        ));
    }
    let system = decompressed[..system_size as usize].to_vec();
    let graphics = decompressed
        .get(system_size as usize..)
        .unwrap_or(&[])
        .to_vec();
    if graphics.len() < graphics_size as usize {
        return Err(WtdError::Malformed(
            "the decompressed data is shorter than the graphics section",
        ));
    }
    let textures = parse_dictionary(&system, &graphics)?;
    Ok(WtdDictionary {
        system,
        graphics,
        textures,
    })
}

fn parse_dictionary(system: &[u8], graphics: &[u8]) -> Result<Vec<WtdTexture>, WtdError> {
    if system.len() < 4 {
        return Err(WtdError::Malformed("the system section is too short"));
    }
    let mut cursor = 0usize;
    let _vtable = u32_at(system, cursor);
    cursor += 4;
    system_offset(system, &mut cursor)?;
    let _parent = u32_at(system, cursor);
    cursor += 4;
    let _usage = u32_at(system, cursor);
    cursor += 4;
    let hash_offset = system_offset(system, &mut cursor)?;
    let count = u16_at(system, cursor) as usize;
    cursor += 4;
    let list_offset = system_offset(system, &mut cursor)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let hashes = system_slice(system, hash_offset, count * 4)?;
    let list = system_slice(system, list_offset, count * 4)?;
    let mut textures = Vec::with_capacity(count);
    for index in 0..count {
        let _hash = u32_at(hashes, index * 4);
        let info_offset = read_system_offset(list, index * 4)?;
        let info = system_slice(system, info_offset, 0x64)?;
        let name_offset = read_system_offset(info, 0x14)?;
        let width = u16_at(info, 0x1C);
        let height = u16_at(info, 0x1E);
        let format = WtdFormat::from_u32(u32_at(info, 0x20));
        let kind = info[0x26];
        let levels = info[0x27].max(1);
        let (data_offset, _) = texture_data_offset(info)?;
        let data_size = format
            .base_size(width, height)
            .ok_or(WtdError::Malformed("a texture has an unknown format"))?;
        if width == 0 || height == 0 {
            continue;
        }
        let end = data_offset
            .checked_add(data_size)
            .ok_or(WtdError::Malformed("a texture's pixel data is too large"))?;
        if graphics.get(data_offset..end).is_none() {
            return Err(WtdError::Malformed(
                "a texture's pixel data is out of bounds",
            ));
        }
        let name = string_at(system, name_offset).unwrap_or_default();
        textures.push(WtdTexture {
            name,
            width,
            height,
            format,
            levels,
            kind,
            data_offset,
            data_size,
            info_offset,
        });
    }
    Ok(textures)
}

fn system_offset(system: &[u8], cursor: &mut usize) -> Result<usize, WtdError> {
    let value = u32_at(system, *cursor);
    *cursor += 4;
    if value == 0 {
        Ok(0)
    } else if value & 0xF000_0000 == SYSTEM_BASE {
        Ok((value & 0x0FFF_FFFF) as usize)
    } else {
        Err(WtdError::Malformed("expected a system offset"))
    }
}

fn read_system_offset(data: &[u8], offset: usize) -> Result<usize, WtdError> {
    let value = u32_at(data, offset);
    if value == 0 {
        Ok(0)
    } else if value & 0xF000_0000 == SYSTEM_BASE {
        Ok((value & 0x0FFF_FFFF) as usize)
    } else {
        Err(WtdError::Malformed("expected a system offset"))
    }
}

fn texture_data_offset(info: &[u8]) -> Result<(usize, u32), WtdError> {
    let w1 = u32_at(info, 0x44);
    let w2 = u32_at(info, 0x48);
    if w1 & 0xF000_0000 == GRAPHICS_BASE {
        Ok(((w1 & 0x0FFF_FFFF) as usize, w2))
    } else if w2 & 0xF000_0000 == GRAPHICS_BASE {
        Ok(((w2 & 0x0FFF_FFFF) as usize, 0))
    } else {
        Err(WtdError::Malformed("expected a graphics data offset"))
    }
}

fn system_slice(system: &[u8], offset: usize, len: usize) -> Result<&[u8], WtdError> {
    system
        .get(offset..offset.checked_add(len).ok_or(WtdError::Incomplete)?)
        .ok_or(WtdError::Malformed("a dictionary offset is out of bounds"))
}

fn string_at(system: &[u8], offset: usize) -> Option<String> {
    let tail = system.get(offset..)?;
    let end = tail.iter().take(256).position(|byte| *byte == 0)?;
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

fn system_size(flags: u32) -> u64 {
    (u64::from(flags & 0x7FF)) << (((flags >> 11) & 0xF) + 8)
}

fn graphics_size(flags: u32) -> u64 {
    (u64::from((flags >> 15) & 0x7FF)) << (((flags >> 26) & 0xF) + 8)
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

fn write_dds(texture: &WtdTexture, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let compressed = matches!(
        texture.format,
        WtdFormat::Dxt1 | WtdFormat::Dxt3 | WtdFormat::Dxt5
    );
    let flags: u32 = 0x1 | 0x2 | 0x4 | 0x1000 | if compressed { 0x80000 } else { 0x8 };
    let pitch = if compressed {
        texture.format.base_size(texture.width, texture.height)
    } else {
        texture.format.base_size(texture.width, 1)
    }
    .unwrap_or(texture.data_size) as u32;
    out.extend_from_slice(b"DDS ");
    out.extend_from_slice(&124u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(texture.height as u32).to_le_bytes());
    out.extend_from_slice(&(texture.width as u32).to_le_bytes());
    out.extend_from_slice(&pitch.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 44]);
    write_pixelformat(&mut out, texture.format);
    out.extend_from_slice(&0x1000u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(pixels);
    out
}

fn write_pixelformat(out: &mut Vec<u8>, format: WtdFormat) {
    out.extend_from_slice(&32u32.to_le_bytes());
    match format {
        WtdFormat::Dxt1 | WtdFormat::Dxt3 | WtdFormat::Dxt5 => {
            out.extend_from_slice(&0x4u32.to_le_bytes());
            out.extend_from_slice(match format {
                WtdFormat::Dxt1 => b"DXT1",
                WtdFormat::Dxt3 => b"DXT3",
                WtdFormat::Dxt5 => b"DXT5",
                _ => unreachable!(),
            });
            out.extend_from_slice(&[0u8; 20]);
        }
        WtdFormat::A8R8G8B8 => write_masks(
            out, 0x41, 32, 0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000,
        ),
        WtdFormat::L8 => write_masks(out, 0x20000, 8, 0xFF, 0, 0, 0),
        WtdFormat::Unknown(_) => out.extend_from_slice(&[0u8; 28]),
    }
}

fn write_masks(out: &mut Vec<u8>, flags: u32, bits: u32, r: u32, g: u32, b: u32, a: u32) {
    for value in [flags, 0, bits, r, g, b, a] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// The open GTA IV texture dictionary surface.
pub struct WtdSurface {
    pub id: u64,
    pub path: PathBuf,
    pub dictionary: Option<Arc<WtdDictionary>>,
    pub error: Option<String>,
    pub selected: Option<usize>,
    pub image: Option<Arc<RenderImage>>,
    pub image_error: Option<String>,
    pub focus: FocusHandle,
    pub scroll: UniformListScrollHandle,
}

pub fn decode_texture(
    dictionary: &WtdDictionary,
    index: usize,
) -> Result<crate::texture::DecodedTexture, String> {
    let dds = dictionary.to_dds(index)?;
    crate::texture::decode_dds(&dds, 0)
}

/// Builds a standalone GTA IV `.wtd` from one DXT1/DXT3/DXT5 DDS texture.
/// The dictionary keeps the full mip chain and compresses the sections with
/// Deflate, matching the RSC5 reader.
pub fn build_from_dds(dds: &crate::texture::DdsTexture, name: &str) -> Result<Vec<u8>, String> {
    use crate::texture::DdsTextureFormat;
    use flate2::write::DeflateEncoder;
    use std::io::Write as _;

    let format = match dds.format {
        DdsTextureFormat::Dxt1 => 0x3154_5844,
        DdsTextureFormat::Dxt3 => 0x3354_5844,
        DdsTextureFormat::Dxt5 => 0x3554_5844,
        DdsTextureFormat::A8R8G8B8 => 21,
        _ => return Err("this DDS format is not supported in a WTD".into()),
    };
    if name.is_empty() || name.len() > 255 {
        return Err("the texture name is too long".into());
    }
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.push(0);
    let payload = &dds.data;
    let graphics_size = align_512(usize::max(payload.len(), 1) as u64);
    let mut system = vec![0u8; 0x200];
    put_u32(&mut system, 0, 0x1234);
    put_u32(&mut system, 8, 0);
    put_u32(&mut system, 12, 1);
    put_u32(&mut system, 16, SYSTEM_BASE + 0x40);
    put_u16(&mut system, 20, 1);
    put_u32(&mut system, 24, SYSTEM_BASE + 0x48);
    put_u32(&mut system, 0x40, crate::rpf::joaat(name));
    put_u32(&mut system, 0x48, SYSTEM_BASE + 0x80);
    put_u32(&mut system, 0x80 + 0x14, SYSTEM_BASE + 0x100);
    put_u16(&mut system, 0x80 + 0x1C, dds.width);
    put_u16(&mut system, 0x80 + 0x1E, dds.height);
    put_u32(&mut system, 0x80 + 0x20, format);
    put_u16(
        &mut system,
        0x80 + 0x24,
        dds.row_pitch().min(u64::from(u16::MAX)) as u16,
    );
    system[0x80 + 0x26] = 0;
    system[0x80 + 0x27] = dds.levels;
    put_u32(&mut system, 0x80 + 0x44, GRAPHICS_BASE);
    system[0x100..0x100 + name_bytes.len()].copy_from_slice(&name_bytes);
    let mut graphics = vec![0u8; graphics_size as usize];
    graphics[..payload.len()].copy_from_slice(payload);
    let flags = wtd_flags(system.len() as u64, graphics.len() as u64)?;
    let combined = [system, graphics].concat();
    let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(&combined)
        .map_err(|error| error.to_string())?;
    let compressed = encoder.finish().map_err(|error| error.to_string())?;
    let mut file = Vec::with_capacity(14 + compressed.len());
    file.extend_from_slice(&WTD_MAGIC.to_le_bytes());
    file.extend_from_slice(&TEXTURE_TYPE.to_le_bytes());
    file.extend_from_slice(&flags.to_le_bytes());
    file.extend_from_slice(&CODEC_DEFLATE.to_le_bytes());
    file.extend_from_slice(&compressed);
    Ok(file)
}

fn align_512(value: u64) -> u64 {
    value.div_ceil(0x200) * 0x200
}

/// Packs the two section sizes into the RSC5 flag word.
fn wtd_flags(system: u64, graphics: u64) -> Result<u32, String> {
    let (system_shift, system_count) = wtd_size(system)?;
    let (graphics_shift, graphics_count) = wtd_size(graphics)?;
    Ok((system_count as u32)
        | (system_shift << 11)
        | ((graphics_count as u32) << 15)
        | (graphics_shift << 26))
}

fn wtd_size(size: u64) -> Result<(u32, u64), String> {
    if size == 0 {
        return Err("the texture is too large".into());
    }
    for shift in 0..16u32 {
        let unit = 1u64 << (shift + 8);
        if !size.is_multiple_of(unit) {
            continue;
        }
        let count = size / unit;
        if count > 0x7FF {
            continue;
        }
        return Ok((shift, count));
    }
    Err("the texture is too large".into())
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

    pub(crate) fn sample_wtd() -> Vec<u8> {
        let mut system = vec![0u8; 0x200];
        let mut graphics = vec![0u8; 0x200];
        // pgDictionary header.
        put_u32(&mut system, 0, 0x1234);
        put_u32(&mut system, 8, 0);
        put_u32(&mut system, 12, 1);
        put_u32(&mut system, 16, SYSTEM_BASE + 0x40);
        put_u16(&mut system, 20, 1);
        put_u32(&mut system, 24, SYSTEM_BASE + 0x44);
        put_u32(&mut system, 0x40, 0xABCD_EF01);
        put_u32(&mut system, 0x44, SYSTEM_BASE + 0x80);
        // grcTexturePC.
        put_u32(&mut system, 0x94, SYSTEM_BASE + 0x100);
        put_u16(&mut system, 0x9C, 4);
        put_u16(&mut system, 0x9E, 4);
        put_u32(&mut system, 0xA0, 0x3154_5844);
        put_u16(&mut system, 0xA4, 8);
        system[0xA7] = 1;
        put_u32(&mut system, 0x80 + 0x44, GRAPHICS_BASE);
        system[0x100..0x105].copy_from_slice(b"wall\0");
        // One BC1 block: red.
        graphics[..8].copy_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let combined = [&system[..], &graphics[..]].concat();
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&combined).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut file = Vec::new();
        file.extend_from_slice(&WTD_MAGIC.to_le_bytes());
        file.extend_from_slice(&TEXTURE_TYPE.to_le_bytes());
        file.extend_from_slice(&0x0001_0002u32.to_le_bytes());
        file.extend_from_slice(&CODEC_DEFLATE.to_le_bytes());
        file.extend_from_slice(&compressed);
        file
    }

    #[test]
    fn parses_and_decodes_a_dxt1_texture() {
        let dictionary = parse(&sample_wtd()).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        let texture = &dictionary.textures[0];
        assert_eq!(texture.name, "wall");
        assert_eq!((texture.width, texture.height), (4, 4));
        assert_eq!(texture.format, WtdFormat::Dxt1);
        assert_eq!(texture.levels, 1);
        let dds = dictionary.to_dds(0).unwrap();
        let decoded = crate::texture::decode_dds(&dds, 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn builds_a_wtd_from_a_dds_texture() {
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let file = build_from_dds(&dds, "wall").unwrap();
        let dictionary = parse(&file).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        let texture = &dictionary.textures[0];
        assert_eq!(texture.name, "wall");
        assert_eq!((texture.width, texture.height), (4, 4));
        assert_eq!(texture.format, WtdFormat::Dxt1);
        assert_eq!(texture.levels, 1);
        let decoded = crate::texture::decode_dds(&dictionary.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn replaces_a_wtd_texture() {
        let file = sample_wtd();
        let dictionary = parse(&file).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let rebuilt = dictionary.replace_with_dds(0, &dds).unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 1);
        assert_eq!(rewritten.textures[0].name, "wall");
        assert_eq!(
            (rewritten.textures[0].width, rewritten.textures[0].height),
            (4, 4)
        );
        assert_eq!(rewritten.textures[0].format, WtdFormat::Dxt1);
        let decoded = crate::texture::decode_dds(&rewritten.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn builds_a_wtd_from_an_uncompressed_dds() {
        let dds =
            crate::texture::parse_dds_texture(&crate::texture::sample_uncompressed()).unwrap();
        let file = build_from_dds(&dds, "flat").unwrap();
        let dictionary = parse(&file).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].format, WtdFormat::A8R8G8B8);
        let decoded = crate::texture::decode_dds(&dictionary.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn adds_textures_to_a_wtd_dictionary() {
        let file = sample_wtd();
        let dictionary = parse(&file).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let rebuilt = dictionary
            .add_textures_from_dds(&[("extra".into(), dds)])
            .unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 2);
        assert_eq!(rewritten.textures[0].name, "wall");
        assert_eq!(rewritten.textures[1].name, "extra");
        let first = crate::texture::decode_dds(&rewritten.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&first.pixels[..4], &[0, 0, 255, 255]);
        let added = crate::texture::decode_dds(&rewritten.to_dds(1).unwrap(), 0).unwrap();
        assert_eq!(&added.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn renames_and_deletes_textures() {
        let dictionary = parse(&sample_wtd()).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let with_second = dictionary
            .add_textures_from_dds(&[("extra".into(), dds)])
            .unwrap();
        let dictionary = parse(&with_second).unwrap();
        let renamed = dictionary.rename_texture(1, "brick").unwrap();
        let dictionary = parse(&renamed).unwrap();
        assert_eq!(dictionary.textures.len(), 2);
        assert_eq!(dictionary.textures[0].name, "wall");
        assert_eq!(dictionary.textures[1].name, "brick");
        let added = crate::texture::decode_dds(&dictionary.to_dds(1).unwrap(), 0).unwrap();
        assert_eq!(&added.pixels[..4], &[0, 0, 255, 255]);
        assert!(dictionary.rename_texture(1, "WALL").is_err());

        let deleted = dictionary.delete_texture(0).unwrap();
        let dictionary = parse(&deleted).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].name, "brick");
        let kept = crate::texture::decode_dds(&dictionary.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&kept.pixels[..4], &[0, 0, 255, 255]);
        assert!(dictionary.delete_texture(0).is_err());
    }

    #[test]
    fn rejects_other_codecs() {
        let mut file = sample_wtd();
        file[12..14].copy_from_slice(&CODEC_LZX.to_le_bytes());
        assert!(matches!(
            parse(&file),
            Err(WtdError::UnsupportedCodec(CODEC_LZX))
        ));
    }

    #[test]
    fn rejects_an_empty_system_section() {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&vec![0u8; 512]).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut file = Vec::new();
        file.extend_from_slice(&WTD_MAGIC.to_le_bytes());
        file.extend_from_slice(&TEXTURE_TYPE.to_le_bytes());
        file.extend_from_slice(&0x0001_0000u32.to_le_bytes());
        file.extend_from_slice(&CODEC_DEFLATE.to_le_bytes());
        file.extend_from_slice(&compressed);
        assert!(matches!(
            parse(&file),
            Err(WtdError::Malformed("the system section is empty"))
        ));
    }
}
