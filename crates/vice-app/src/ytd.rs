//! GTA V Legacy texture dictionaries (`.ytd`, RSC7 version 13). The parser
//! follows the documented system/graphics section layout; textures are exposed
//! as DDS files and decoded by the existing texture preview.

use flate2::read::DeflateDecoder;
use gpui_kit::{FocusHandle, RenderImage, UniformListScrollHandle};
use std::{fmt, io::Read as _, path::PathBuf, sync::Arc};
use vice_core::{RSC7_MAGIC, resource_size_from_flags};

const SYSTEM_BASE: u64 = 0x5000_0000;
const GRAPHICS_BASE: u64 = 0x6000_0000;
pub const YTD_VERSION: u32 = 13;
const DICTIONARY_SIZE: usize = 0x40;
const TEXTURE_SIZE: usize = 0x90;
/// A decompressed dictionary larger than this is refused.
pub const MAX_DECOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
/// A `.ytd` larger than this is not read for the dictionary view.
pub const MAX_YTD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum YtdError {
    NotResource,
    Incomplete,
    UnsupportedVersion(u32),
    TooLarge,
    Deflate(String),
    Malformed(&'static str),
}

impl fmt::Display for YtdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotResource => f.write_str("not an RSC7 resource"),
            Self::Incomplete => f.write_str("the file is shorter than the RSC7 header"),
            Self::UnsupportedVersion(version) => {
                write!(f, "resource version {version}, expected {YTD_VERSION}")
            }
            Self::TooLarge => f.write_str("the decompressed dictionary is too large"),
            Self::Deflate(reason) => write!(f, "corrupt deflate stream: {reason}"),
            Self::Malformed(reason) => f.write_str(reason),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YtdFormat {
    A8R8G8B8,
    X8R8G8B8,
    A1R5G5B5,
    A8,
    A8B8G8R8,
    L8,
    Dxt1,
    Dxt3,
    Dxt5,
    Ati1,
    Ati2,
    Bc7,
    Unknown(u32),
}

impl YtdFormat {
    fn from_u32(value: u32) -> Self {
        match value {
            21 => Self::A8R8G8B8,
            22 => Self::X8R8G8B8,
            25 => Self::A1R5G5B5,
            28 => Self::A8,
            32 => Self::A8B8G8R8,
            50 => Self::L8,
            0x3154_5844 => Self::Dxt1,
            0x3354_5844 => Self::Dxt3,
            0x3554_5844 => Self::Dxt5,
            0x3149_5441 => Self::Ati1,
            0x3249_5441 => Self::Ati2,
            0x2037_4342 => Self::Bc7,
            other => Self::Unknown(other),
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::A8R8G8B8 => "A8R8G8B8".into(),
            Self::X8R8G8B8 => "X8R8G8B8".into(),
            Self::A1R5G5B5 => "A1R5G5B5".into(),
            Self::A8 => "A8".into(),
            Self::A8B8G8R8 => "A8B8G8R8".into(),
            Self::L8 => "L8".into(),
            Self::Dxt1 => "DXT1".into(),
            Self::Dxt3 => "DXT3".into(),
            Self::Dxt5 => "DXT5".into(),
            Self::Ati1 => "ATI1".into(),
            Self::Ati2 => "ATI2".into(),
            Self::Bc7 => "BC7".into(),
            Self::Unknown(value) => format!("Unknown (0x{value:08X})"),
        }
    }

    fn is_compressed(self) -> bool {
        matches!(
            self,
            Self::Dxt1 | Self::Dxt3 | Self::Dxt5 | Self::Ati1 | Self::Ati2 | Self::Bc7
        )
    }

    fn density(self) -> (bool, usize) {
        match self {
            Self::Dxt1 | Self::Ati1 => (true, 8),
            Self::Dxt3 | Self::Dxt5 | Self::Ati2 | Self::Bc7 => (true, 16),
            Self::A8R8G8B8 | Self::X8R8G8B8 | Self::A8B8G8R8 => (false, 32),
            Self::A1R5G5B5 => (false, 16),
            Self::A8 | Self::L8 => (false, 8),
            Self::Unknown(_) => (false, 0),
        }
    }

    fn level_size(self, width: u16, height: u16) -> usize {
        let (blocks, density) = self.density();
        if blocks {
            (width as usize).div_ceil(4).max(1) * (height as usize).div_ceil(4).max(1) * density
        } else {
            width as usize * density.div_ceil(8) * height as usize
        }
    }
}

#[derive(Clone)]
pub struct YtdTexture {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub depth: u16,
    pub format: YtdFormat,
    pub levels: u8,
    pub stride: u16,
    pub pixel_offset: usize,
    pub pixel_size: usize,
    /// Byte offset of this texture's 0x90-byte structure in the system section.
    pub info_offset: usize,
}

pub struct YtdDictionary {
    system: Vec<u8>,
    graphics: Vec<u8>,
    version: u32,
    system_flags: u32,
    graphics_flags: u32,
    pub textures: Vec<YtdTexture>,
}

/// The open texture dictionary surface. `dictionary` and `error` are both
/// empty while the file is read and parsed.
pub struct YtdSurface {
    pub id: u64,
    pub path: PathBuf,
    pub dictionary: Option<Arc<YtdDictionary>>,
    pub error: Option<String>,
    pub selected: Option<usize>,
    pub image: Option<Arc<RenderImage>>,
    pub image_error: Option<String>,
    pub focus: FocusHandle,
    pub list_scroll: UniformListScrollHandle,
}

/// Builds the DDS for one texture and decodes its base mip. Runs on the
/// background executor; the returned pixels are BGRA for `RenderImage`.
pub fn decode_texture(
    dictionary: &YtdDictionary,
    index: usize,
) -> Result<crate::texture::DecodedTexture, String> {
    let dds = dictionary.to_dds(index)?;
    crate::texture::decode_dds(&dds, 0)
}

impl YtdDictionary {
    /// Rebuilds this dictionary with new textures appended, keeping every
    /// existing texture struct (including unknown fields) and pixel chain.
    pub fn add_textures_from_dds(
        &self,
        additions: &[(String, crate::texture::DdsTexture)],
    ) -> Result<Vec<u8>, String> {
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
        for (index, (name, _)) in additions.iter().enumerate() {
            if name.is_empty()
                || name.len() > 255
                || name
                    .chars()
                    .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
            {
                return Err("the texture name is invalid".into());
            }
            let duplicate = names.iter().enumerate().any(|(existing, other)| {
                existing != self.textures.len() + index && other.eq_ignore_ascii_case(name)
            });
            if duplicate {
                return Err("a texture with that name already exists".into());
            }
            names.push(name.clone());
        }
        let hash_bytes = count
            .checked_mul(4)
            .ok_or_else(|| "the dictionary is too large".to_owned())?;
        let hash_offset = 0x40u64;
        let pointer_offset = align(hash_offset + hash_bytes as u64, 8);
        let struct_offset = align(pointer_offset + count as u64 * 8, 16);
        let mut name_offset = struct_offset + count as u64 * TEXTURE_SIZE as u64;
        let mut name_offsets = Vec::with_capacity(count);
        let mut encoded_names = Vec::new();
        for name in &names {
            name_offsets.push(name_offset);
            encoded_names.extend_from_slice(name.as_bytes());
            encoded_names.push(0);
            name_offset += name.len() as u64 + 1;
        }
        let system_size = align(name_offset, 0x200);
        let system_size =
            usize::try_from(system_size).map_err(|_| "the dictionary is too large".to_owned())?;
        let mut system = vec![0u8; system_size];
        put_u64(&mut system, 0x20, SYSTEM_BASE + hash_offset);
        put_u16(&mut system, 0x28, count as u16);
        put_u64(&mut system, 0x30, SYSTEM_BASE + pointer_offset);
        put_u16(&mut system, 0x38, count as u16);
        for (index, name) in names.iter().enumerate() {
            put_u32(
                &mut system,
                hash_offset as usize + index * 4,
                crate::rpf::joaat(name),
            );
            put_u64(
                &mut system,
                pointer_offset as usize + index * 8,
                SYSTEM_BASE + struct_offset + index as u64 * TEXTURE_SIZE as u64,
            );
        }
        let mut graphics = Vec::new();
        let mut data_pointers = Vec::with_capacity(count);
        for (index, texture) in self.textures.iter().enumerate() {
            let payload = self
                .graphics
                .get(texture.pixel_offset..texture.pixel_offset + texture.pixel_size)
                .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?;
            data_pointers.push(place_texture(&mut graphics, payload));
            let old = self
                .system
                .get(texture.info_offset..texture.info_offset + TEXTURE_SIZE)
                .ok_or_else(|| "a texture structure is out of bounds".to_owned())?;
            let info = struct_offset as usize + index * TEXTURE_SIZE;
            system[info..info + TEXTURE_SIZE].copy_from_slice(old);
            put_u64(&mut system, info + 0x28, SYSTEM_BASE + name_offsets[index]);
        }
        for (offset, (_, dds)) in additions.iter().enumerate() {
            let index = self.textures.len() + offset;
            data_pointers.push(place_texture(&mut graphics, &dds.data));
            let info = struct_offset as usize + index * TEXTURE_SIZE;
            put_u64(&mut system, info + 0x28, SYSTEM_BASE + name_offsets[index]);
            put_u16(&mut system, info + 0x50, dds.width);
            put_u16(&mut system, info + 0x52, dds.height);
            put_u16(&mut system, info + 0x54, 1);
            put_u16(&mut system, info + 0x56, dds.stride());
            put_u32(&mut system, info + 0x58, dds.format.fourcc());
            system[info + 0x5D] = dds.levels;
        }
        for (index, pointer) in data_pointers.into_iter().enumerate() {
            let info = struct_offset as usize + index * TEXTURE_SIZE;
            put_u64(&mut system, info + 0x70, GRAPHICS_BASE + pointer);
        }
        let name_start = (struct_offset + count as u64 * TEXTURE_SIZE as u64) as usize;
        system[name_start..name_start + encoded_names.len()].copy_from_slice(&encoded_names);
        graphics.resize(align(graphics.len() as u64, 0x200) as usize, 0);
        let system_flags = size_flags(system.len() as u64, (self.system_flags >> 28) & 0xF)?;
        let graphics_flags = size_flags(graphics.len() as u64, (self.graphics_flags >> 28) & 0xF)?;
        let mut file = Vec::with_capacity(16 + system.len() + graphics.len());
        file.extend_from_slice(b"RSC7");
        file.extend_from_slice(&self.version.to_le_bytes());
        file.extend_from_slice(&system_flags.to_le_bytes());
        file.extend_from_slice(&graphics_flags.to_le_bytes());
        file.extend_from_slice(&system);
        file.extend_from_slice(&graphics);
        Ok(file)
    }

    /// Rebuilds the dictionary with the given names, keeping every texture
    /// struct and pixel chain. Used by rename and delete.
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
        for (index, name) in names.iter().enumerate() {
            if name.is_empty()
                || name.len() > 255
                || name
                    .chars()
                    .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
            {
                return Err("the texture name is invalid".into());
            }
            if names[..index]
                .iter()
                .any(|other| other.eq_ignore_ascii_case(name))
            {
                return Err("a texture with that name already exists".into());
            }
        }
        let hash_offset = 0x40u64;
        let hash_bytes = count
            .checked_mul(4)
            .ok_or_else(|| "the dictionary is too large".to_owned())?;
        let pointer_offset = align(hash_offset + hash_bytes as u64, 8);
        let struct_offset = align(pointer_offset + count as u64 * 8, 16);
        let mut name_offset = struct_offset + count as u64 * TEXTURE_SIZE as u64;
        let mut name_offsets = Vec::with_capacity(count);
        let mut encoded_names = Vec::new();
        for name in names {
            name_offsets.push(name_offset);
            encoded_names.extend_from_slice(name.as_bytes());
            encoded_names.push(0);
            name_offset += name.len() as u64 + 1;
        }
        let system_size = align(name_offset, 0x200);
        let system_size =
            usize::try_from(system_size).map_err(|_| "the dictionary is too large".to_owned())?;
        let mut system = vec![0u8; system_size];
        put_u64(&mut system, 0x20, SYSTEM_BASE + hash_offset);
        put_u16(&mut system, 0x28, count as u16);
        put_u64(&mut system, 0x30, SYSTEM_BASE + pointer_offset);
        put_u16(&mut system, 0x38, count as u16);
        for (index, name) in names.iter().enumerate() {
            put_u32(
                &mut system,
                hash_offset as usize + index * 4,
                crate::rpf::joaat(name),
            );
            put_u64(
                &mut system,
                pointer_offset as usize + index * 8,
                SYSTEM_BASE + struct_offset + index as u64 * TEXTURE_SIZE as u64,
            );
        }
        let mut graphics = Vec::new();
        let mut data_pointers = Vec::with_capacity(count);
        for (index, texture) in self.textures.iter().enumerate() {
            let payload = self
                .graphics
                .get(texture.pixel_offset..texture.pixel_offset + texture.pixel_size)
                .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?;
            data_pointers.push(place_texture(&mut graphics, payload));
            let old = self
                .system
                .get(texture.info_offset..texture.info_offset + TEXTURE_SIZE)
                .ok_or_else(|| "a texture structure is out of bounds".to_owned())?;
            let info = struct_offset as usize + index * TEXTURE_SIZE;
            system[info..info + TEXTURE_SIZE].copy_from_slice(old);
            put_u64(&mut system, info + 0x28, SYSTEM_BASE + name_offsets[index]);
        }
        for (index, pointer) in data_pointers.into_iter().enumerate() {
            let info = struct_offset as usize + index * TEXTURE_SIZE;
            put_u64(&mut system, info + 0x70, GRAPHICS_BASE + pointer);
        }
        let name_start = (struct_offset + count as u64 * TEXTURE_SIZE as u64) as usize;
        system[name_start..name_start + encoded_names.len()].copy_from_slice(&encoded_names);
        graphics.resize(align(graphics.len() as u64, 0x200) as usize, 0);
        let system_flags = size_flags(system.len() as u64, (self.system_flags >> 28) & 0xF)?;
        let graphics_flags = size_flags(graphics.len() as u64, (self.graphics_flags >> 28) & 0xF)?;
        let mut file = Vec::with_capacity(16 + system.len() + graphics.len());
        file.extend_from_slice(b"RSC7");
        file.extend_from_slice(&self.version.to_le_bytes());
        file.extend_from_slice(&system_flags.to_le_bytes());
        file.extend_from_slice(&graphics_flags.to_le_bytes());
        file.extend_from_slice(&system);
        file.extend_from_slice(&graphics);
        Ok(file)
    }

    /// Rebuilds the dictionary with one texture renamed.
    pub fn rename_texture(&self, index: usize, new_name: &str) -> Result<Vec<u8>, String> {
        self.textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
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
        let filtered = YtdDictionary {
            system: self.system.clone(),
            graphics: self.graphics.clone(),
            version: self.version,
            system_flags: self.system_flags,
            graphics_flags: self.graphics_flags,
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
}

fn place_texture(graphics: &mut Vec<u8>, payload: &[u8]) -> u64 {
    let offset = align(graphics.len() as u64, 16);
    graphics.resize(offset as usize, 0);
    graphics.extend_from_slice(payload);
    offset
}

impl YtdDictionary {
    /// Rebuilds this dictionary with one texture replaced by a DDS textures,
    /// keeping every other texture and the system section's unknown fields.
    pub fn replace_with_dds(
        &self,
        index: usize,
        dds: &crate::texture::DdsTexture,
    ) -> Result<Vec<u8>, String> {
        let texture = self
            .textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
        if texture.depth > 1 {
            return Err("cube and volume textures cannot be replaced yet".into());
        }
        let expected = pixel_data_size(
            YtdFormat::from_u32(dds.format.fourcc()),
            dds.width,
            dds.height,
            dds.levels,
        )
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
                self.graphics
                    .get(texture.pixel_offset..texture.pixel_offset + texture.pixel_size)
                    .ok_or_else(|| "a texture's pixel data is out of bounds".to_owned())?
            };
            let offset = align(graphics.len() as u64, 16) as usize;
            graphics.resize(offset, 0);
            graphics.extend_from_slice(payload);
            if texture.info_offset + TEXTURE_SIZE > system.len() {
                return Err("a texture structure is out of bounds".into());
            }
            put_u64(
                &mut system,
                texture.info_offset + 0x70,
                GRAPHICS_BASE + offset as u64,
            );
        }
        graphics.resize(align(graphics.len() as u64, 0x200) as usize, 0);
        if texture.info_offset + TEXTURE_SIZE > system.len() {
            return Err("a texture structure is out of bounds".into());
        }
        let info = texture.info_offset;
        put_u16(&mut system, info + 0x50, dds.width);
        put_u16(&mut system, info + 0x52, dds.height);
        put_u16(&mut system, info + 0x54, 1);
        put_u16(&mut system, info + 0x56, dds.stride());
        put_u32(&mut system, info + 0x58, dds.format.fourcc());
        system[info + 0x5D] = dds.levels;
        let system_flags = size_flags(system.len() as u64, (self.system_flags >> 28) & 0xF)?;
        let graphics_flags = size_flags(graphics.len() as u64, (self.graphics_flags >> 28) & 0xF)?;
        let mut file = Vec::with_capacity(16 + system.len() + graphics.len());
        file.extend_from_slice(b"RSC7");
        file.extend_from_slice(&self.version.to_le_bytes());
        file.extend_from_slice(&system_flags.to_le_bytes());
        file.extend_from_slice(&graphics_flags.to_le_bytes());
        file.extend_from_slice(&system);
        file.extend_from_slice(&graphics);
        Ok(file)
    }
}

impl YtdDictionary {
    /// Converts one texture to a DDS file for the existing decoder.
    pub fn to_dds(&self, index: usize) -> Result<Vec<u8>, String> {
        let texture = self
            .textures
            .get(index)
            .ok_or_else(|| "texture index out of range".to_owned())?;
        if texture.depth > 1 {
            return Err("3D textures are not previewed yet".into());
        }
        if matches!(texture.format, YtdFormat::Unknown(_)) {
            return Err("unknown texture format".into());
        }
        let end = texture
            .pixel_offset
            .checked_add(texture.pixel_size)
            .ok_or_else(|| "pixel data is out of bounds".to_owned())?;
        let pixels = self
            .graphics
            .get(texture.pixel_offset..end)
            .ok_or_else(|| "pixel data is out of bounds".to_owned())?;
        Ok(write_dds(texture, pixels))
    }
}

/// Parses a standalone GTA V Legacy `.ytd`.
pub fn parse(bytes: &[u8]) -> Result<YtdDictionary, YtdError> {
    if bytes.len() < 16 {
        return Err(YtdError::Incomplete);
    }
    if u32::from_le_bytes(bytes[..4].try_into().unwrap()) != RSC7_MAGIC {
        return Err(YtdError::NotResource);
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != YTD_VERSION {
        return Err(YtdError::UnsupportedVersion(version));
    }
    let system_flags = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let graphics_flags = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let system_size = resource_size_from_flags(system_flags);
    let graphics_size = resource_size_from_flags(graphics_flags);
    if system_size
        .checked_add(graphics_size)
        .is_none_or(|total| total > MAX_DECOMPRESSED_BYTES)
    {
        return Err(YtdError::TooLarge);
    }
    let (system, graphics) = sections(&bytes[16..], system_size, graphics_size)?;
    let textures = parse_dictionary(&system, &graphics)?;
    Ok(YtdDictionary {
        system,
        graphics,
        version,
        system_flags,
        graphics_flags,
        textures,
    })
}

fn sections(
    body: &[u8],
    system_size: u64,
    graphics_size: u64,
) -> Result<(Vec<u8>, Vec<u8>), YtdError> {
    let expected = system_size + graphics_size;
    let mut decompressed = Vec::new();
    let mut decoder = DeflateDecoder::new(body).take(expected.saturating_add(1));
    match decoder.read_to_end(&mut decompressed) {
        Ok(_) if !decompressed.is_empty() => {}
        Ok(_) => decompressed = body.to_vec(),
        Err(_) if decompressed.is_empty() => decompressed = body.to_vec(),
        Err(error) => return Err(YtdError::Deflate(error.to_string())),
    }
    if decompressed.len() < system_size as usize {
        return Err(YtdError::Malformed(
            "the decompressed data is shorter than the system section",
        ));
    }
    let system = decompressed[..system_size as usize].to_vec();
    let graphics = decompressed
        .get(system_size as usize..)
        .unwrap_or(&[])
        .to_vec();
    if graphics.len() < graphics_size as usize {
        return Err(YtdError::Malformed(
            "the decompressed data is shorter than the graphics section",
        ));
    }
    Ok((system, graphics))
}

fn parse_dictionary(system: &[u8], graphics: &[u8]) -> Result<Vec<YtdTexture>, YtdError> {
    let dict = resolve(system, graphics, SYSTEM_BASE, DICTIONARY_SIZE).ok_or(
        YtdError::Malformed("the texture dictionary is out of bounds"),
    )?;
    let pointer_array = u64_at(dict, 0x30);
    let count = u16_at(dict, 0x38) as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let pointers = resolve(system, graphics, pointer_array, count * 8).ok_or(
        YtdError::Malformed("the texture pointer array is out of bounds"),
    )?;
    let mut textures = Vec::with_capacity(count);
    for index in 0..count {
        let texture_pointer = u64_at(pointers, index * 8);
        if texture_pointer == 0 {
            continue;
        }
        let texture = resolve(system, graphics, texture_pointer, TEXTURE_SIZE)
            .ok_or(YtdError::Malformed("a texture structure is out of bounds"))?;
        let name_pointer = u64_at(texture, 0x28);
        let width = u16_at(texture, 0x50);
        let height = u16_at(texture, 0x52);
        let depth = u16_at(texture, 0x54).max(1);
        let stride = u16_at(texture, 0x56);
        let format = YtdFormat::from_u32(u32_at(texture, 0x58));
        let levels = texture[0x5D].max(1);
        let data_pointer = u64_at(texture, 0x70);
        if width == 0 || height == 0 || stride == 0 {
            continue;
        }
        let pixel_size = pixel_data_size(format, width, height, levels)
            .and_then(|size| size.checked_mul(depth as usize))
            .ok_or(YtdError::Malformed("a texture's pixel data is too large"))?;
        let pixel_offset = graphics_offset(graphics, data_pointer, pixel_size).ok_or(
            YtdError::Malformed("a texture's pixel data is out of bounds"),
        )?;
        let name = string_at(system, name_pointer).unwrap_or_default();
        let info_offset = texture_pointer
            .checked_sub(SYSTEM_BASE)
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or(YtdError::Malformed("a texture structure is out of bounds"))?;
        textures.push(YtdTexture {
            name,
            width,
            height,
            depth,
            format,
            levels,
            stride,
            pixel_offset,
            pixel_size,
            info_offset,
        });
    }
    Ok(textures)
}

fn graphics_offset(graphics: &[u8], pointer: u64, len: usize) -> Option<usize> {
    if pointer & GRAPHICS_BASE != GRAPHICS_BASE {
        return None;
    }
    let offset = pointer.checked_sub(GRAPHICS_BASE)? as usize;
    graphics.get(offset..offset.checked_add(len)?)?;
    Some(offset)
}

fn resolve<'a>(system: &'a [u8], graphics: &'a [u8], pointer: u64, len: usize) -> Option<&'a [u8]> {
    if pointer & GRAPHICS_BASE == GRAPHICS_BASE {
        let offset = pointer.checked_sub(GRAPHICS_BASE)? as usize;
        graphics.get(offset..offset.checked_add(len)?)
    } else if pointer & SYSTEM_BASE == SYSTEM_BASE {
        let offset = pointer.checked_sub(SYSTEM_BASE)? as usize;
        system.get(offset..offset.checked_add(len)?)
    } else {
        None
    }
}

fn string_at(system: &[u8], pointer: u64) -> Option<String> {
    if pointer & GRAPHICS_BASE == GRAPHICS_BASE {
        return None;
    }
    let offset = pointer.checked_sub(SYSTEM_BASE)? as usize;
    let rest = system.get(offset..)?;
    let end = rest.iter().take(256).position(|byte| *byte == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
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

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(data: &mut [u8], offset: usize, value: u64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn pixel_data_size(format: YtdFormat, width: u16, height: u16, levels: u8) -> Option<usize> {
    let mut total = 0usize;
    let (mut width, mut height) = (width, height);
    for _ in 0..levels {
        total = total.checked_add(format.level_size(width, height))?;
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    Some(total)
}

fn level_sizes(
    format: YtdFormat,
    width: u16,
    height: u16,
    stride: u16,
    levels: u8,
) -> Vec<(usize, usize)> {
    let mut sizes = Vec::with_capacity(levels as usize);
    let (mut width, mut height) = (width, height);
    let mut stored = stride as usize * height as usize;
    for _ in 0..levels {
        sizes.push((stored, format.level_size(width, height)));
        width = (width / 2).max(1);
        height = (height / 2).max(1);
        // DXT levels never shrink below one 4×4 block.
        stored = format.level_size(width, height);
    }
    sizes
}

fn write_dds(texture: &YtdTexture, pixels: &[u8]) -> Vec<u8> {
    let levels = texture.levels.max(1);
    let compressed = texture.format.is_compressed();
    let mut out = Vec::new();
    out.extend_from_slice(b"DDS ");
    let mut flags: u32 = 0x1 | 0x2 | 0x4 | 0x1000;
    if levels > 1 {
        flags |= 0x20000;
    }
    if compressed {
        flags |= 0x80000;
    } else {
        flags |= 0x8;
    }
    out.extend_from_slice(&124u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(texture.height as u32).to_le_bytes());
    out.extend_from_slice(&(texture.width as u32).to_le_bytes());
    let pitch = if compressed {
        texture.format.level_size(texture.width, texture.height) as u32
    } else {
        texture.stride as u32
    };
    out.extend_from_slice(&pitch.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(levels as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 44]);
    write_pixelformat(&mut out, texture.format);
    let mut caps: u32 = 0x1000;
    if levels > 1 {
        caps |= 0x8 | 0x400000;
    }
    out.extend_from_slice(&caps.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    if texture.format == YtdFormat::Bc7 {
        out.extend_from_slice(&98u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    let mut at = 0;
    for (stored, dds) in level_sizes(
        texture.format,
        texture.width,
        texture.height,
        texture.stride,
        levels,
    ) {
        let have = pixels
            .get(at..(at + stored).min(pixels.len()))
            .unwrap_or(&[]);
        let copy = have.len().min(dds);
        out.extend_from_slice(&have[..copy]);
        out.resize(out.len() + dds - copy, 0);
        at += stored;
    }
    out
}

fn write_pixelformat(out: &mut Vec<u8>, format: YtdFormat) {
    out.extend_from_slice(&32u32.to_le_bytes());
    match format {
        YtdFormat::Dxt1 | YtdFormat::Dxt3 | YtdFormat::Dxt5 | YtdFormat::Ati1 | YtdFormat::Ati2 => {
            out.extend_from_slice(&0x4u32.to_le_bytes());
            out.extend_from_slice(&format_fourcc(format));
            out.extend_from_slice(&[0u8; 20]);
        }
        YtdFormat::Bc7 => {
            out.extend_from_slice(&0x4u32.to_le_bytes());
            out.extend_from_slice(b"DX10");
            out.extend_from_slice(&[0u8; 20]);
        }
        YtdFormat::A8R8G8B8 => write_masks(
            out, 0x41, 32, 0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000,
        ),
        YtdFormat::X8R8G8B8 => write_masks(out, 0x40, 32, 0x00FF0000, 0x0000FF00, 0x000000FF, 0),
        YtdFormat::A8B8G8R8 => write_masks(
            out, 0x41, 32, 0x000000FF, 0x0000FF00, 0x00FF0000, 0xFF000000,
        ),
        YtdFormat::A1R5G5B5 => write_masks(out, 0x41, 16, 0x7C00, 0x03E0, 0x001F, 0x8000),
        YtdFormat::A8 => write_masks(out, 0x2, 8, 0, 0, 0, 0xFF),
        YtdFormat::L8 => write_masks(out, 0x20000, 8, 0xFF, 0, 0, 0),
        YtdFormat::Unknown(_) => out.extend_from_slice(&[0u8; 28]),
    }
}

fn write_masks(out: &mut Vec<u8>, flags: u32, bits: u32, r: u32, g: u32, b: u32, a: u32) {
    for value in [flags, 0, bits, r, g, b, a] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn format_fourcc(format: YtdFormat) -> [u8; 4] {
    match format {
        YtdFormat::Dxt1 => *b"DXT1",
        YtdFormat::Dxt3 => *b"DXT3",
        YtdFormat::Dxt5 => *b"DXT5",
        YtdFormat::Ati1 => *b"ATI1",
        YtdFormat::Ati2 => *b"ATI2",
        _ => [0; 4],
    }
}

/// Builds a standalone GTA V Legacy `.ytd` from one DDS texture. The texture
/// keeps its block-compressed format and full mip chain, and is stored as an
/// uncompressed RSC7 resource.
pub fn build_from_dds(dds: &crate::texture::DdsTexture, name: &str) -> Result<Vec<u8>, String> {
    if name.is_empty() || name.len() > 255 {
        return Err("the texture name is too long".into());
    }
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.push(0);
    let payload = &dds.data;
    let graphics_size = align(usize::max(payload.len(), 1) as u64, 0x200);
    let name_offset = 0x200u64;
    let system_size = align(name_offset + name_bytes.len() as u64, 0x200);
    let mut system = vec![0u8; system_size as usize];
    // TextureDictionary: name hashes, then the texture list.
    put_u64(&mut system, 0x20, SYSTEM_BASE + 0x40);
    put_u16(&mut system, 0x28, 1);
    put_u64(&mut system, 0x30, SYSTEM_BASE + 0x48);
    put_u16(&mut system, 0x38, 1);
    put_u32(&mut system, 0x40, crate::rpf::joaat(name));
    put_u64(&mut system, 0x48, SYSTEM_BASE + 0x100);
    // grcTexture at 0x100.
    put_u64(&mut system, 0x100 + 0x28, SYSTEM_BASE + name_offset);
    put_u16(&mut system, 0x100 + 0x50, dds.width);
    put_u16(&mut system, 0x100 + 0x52, dds.height);
    put_u16(&mut system, 0x100 + 0x54, 1);
    put_u16(&mut system, 0x100 + 0x56, dds.stride());
    put_u32(&mut system, 0x100 + 0x58, dds.format.fourcc());
    system[0x100 + 0x5D] = dds.levels;
    put_u64(&mut system, 0x100 + 0x70, GRAPHICS_BASE);
    system[name_offset as usize..name_offset as usize + name_bytes.len()]
        .copy_from_slice(&name_bytes);
    let mut graphics = vec![0u8; graphics_size as usize];
    graphics[..payload.len()].copy_from_slice(payload);
    let system_flags = size_flags(system_size, 0)?;
    let graphics_flags = size_flags(graphics_size, 0xD)?;
    let mut file = Vec::with_capacity(16 + system.len() + graphics.len());
    file.extend_from_slice(b"RSC7");
    file.extend_from_slice(&YTD_VERSION.to_le_bytes());
    file.extend_from_slice(&system_flags.to_le_bytes());
    file.extend_from_slice(&graphics_flags.to_le_bytes());
    file.extend_from_slice(&system);
    file.extend_from_slice(&graphics);
    Ok(file)
}

fn align(value: u64, to: u64) -> u64 {
    value.div_ceil(to) * to
}

/// Encodes a page-aligned section size into an RSC7 size word.
fn size_flags(size: u64, version_nibble: u32) -> Result<u32, String> {
    if size == 0 {
        return Err("the texture is too large".into());
    }
    for shift in 0..16u32 {
        let unit = 0x200u64 << shift;
        if !size.is_multiple_of(unit) {
            continue;
        }
        let count = size / unit;
        if count == 0 || count > 511 {
            continue;
        }
        let mut flags = shift;
        flags |= ((count & 0x1) as u32) << 27;
        flags |= (((count >> 1) & 0x1) as u32) << 26;
        flags |= (((count >> 2) & 0x1) as u32) << 25;
        flags |= (((count >> 3) & 0x1) as u32) << 24;
        flags |= (((count >> 4) & 0x7F) as u32) << 17;
        flags |= (((count >> 11) & 0x3F) as u32) << 11;
        flags |= (((count >> 17) & 0xF) as u32) << 7;
        flags |= (((count >> 21) & 0x3) as u32) << 5;
        flags |= (((count >> 23) & 0x1) as u32) << 4;
        return Ok(flags | (version_nibble << 28));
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

    fn put_u64(data: &mut [u8], offset: usize, value: u64) {
        data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn sample_ytd(compress: bool) -> Vec<u8> {
        let mut system = vec![0u8; 0x800];
        let mut graphics = vec![0u8; 0x200];
        put_u64(&mut system, 0x20, SYSTEM_BASE + 0x100);
        put_u16(&mut system, 0x28, 1);
        put_u64(&mut system, 0x30, SYSTEM_BASE + 0x200);
        put_u16(&mut system, 0x38, 1);
        put_u32(&mut system, 0x100, 0x1234_5678);
        put_u64(&mut system, 0x200, SYSTEM_BASE + 0x300);
        put_u64(&mut system, 0x300 + 0x28, SYSTEM_BASE + 0x400);
        put_u16(&mut system, 0x300 + 0x50, 4);
        put_u16(&mut system, 0x300 + 0x52, 4);
        put_u16(&mut system, 0x300 + 0x54, 1);
        put_u16(&mut system, 0x300 + 0x56, 2);
        put_u32(&mut system, 0x300 + 0x58, 0x3154_5844);
        system[0x300 + 0x5D] = 1;
        put_u64(&mut system, 0x300 + 0x70, GRAPHICS_BASE);
        system[0x400..0x405].copy_from_slice(b"wall\0");
        // One BC1 block: red.
        graphics[..8].copy_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let body = [system.clone(), graphics.clone()].concat();
        let body = if compress {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&body).unwrap();
            encoder.finish().unwrap()
        } else {
            body
        };
        let mut file = Vec::new();
        file.extend_from_slice(b"RSC7");
        file.extend_from_slice(&YTD_VERSION.to_le_bytes());
        file.extend_from_slice(&0x0200_0000u32.to_le_bytes());
        file.extend_from_slice(&0xD800_0000u32.to_le_bytes());
        file.extend_from_slice(&body);
        file
    }

    pub(crate) fn sample_ytd_two_textures() -> Vec<u8> {
        let mut system = vec![0u8; 0x800];
        let mut graphics = vec![0u8; 0x200];
        put_u64(&mut system, 0x20, SYSTEM_BASE + 0x100);
        put_u16(&mut system, 0x28, 1);
        put_u64(&mut system, 0x30, SYSTEM_BASE + 0x200);
        put_u16(&mut system, 0x38, 2);
        put_u32(&mut system, 0x100, 0x1234_5678);
        put_u64(&mut system, 0x200, SYSTEM_BASE + 0x300);
        put_u64(&mut system, 0x208, SYSTEM_BASE + 0x390);
        for (base, name_pointer, data_pointer) in [
            (0x300, SYSTEM_BASE + 0x440, GRAPHICS_BASE),
            (0x390, SYSTEM_BASE + 0x450, GRAPHICS_BASE + 8),
        ] {
            put_u64(&mut system, base + 0x28, name_pointer);
            put_u16(&mut system, base + 0x50, 4);
            put_u16(&mut system, base + 0x52, 4);
            put_u16(&mut system, base + 0x54, 1);
            put_u16(&mut system, base + 0x56, 2);
            put_u32(&mut system, base + 0x58, 0x3154_5844);
            system[base + 0x5D] = 1;
            put_u64(&mut system, base + 0x70, data_pointer);
        }
        system[0x440..0x445].copy_from_slice(b"wall\0");
        system[0x450..0x456].copy_from_slice(b"floor\0");
        graphics[..8].copy_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        graphics[8..16].copy_from_slice(&[0xE0, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let body = [system, graphics].concat();
        let mut file = Vec::new();
        file.extend_from_slice(b"RSC7");
        file.extend_from_slice(&YTD_VERSION.to_le_bytes());
        file.extend_from_slice(&0x0200_0000u32.to_le_bytes());
        file.extend_from_slice(&0xD800_0000u32.to_le_bytes());
        file.extend_from_slice(&body);
        file
    }

    #[test]
    fn parses_stored_and_deflated_dictionaries() {
        for compressed in [false, true] {
            let dictionary = parse(&sample_ytd(compressed)).unwrap();
            assert_eq!(dictionary.textures.len(), 1);
            let texture = &dictionary.textures[0];
            assert_eq!(texture.name, "wall");
            assert_eq!((texture.width, texture.height), (4, 4));
            assert_eq!(texture.format, YtdFormat::Dxt1);
            assert_eq!((texture.levels, texture.stride), (1, 2));
        }
    }

    #[test]
    fn builds_a_ytd_from_a_dds_texture() {
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let file = build_from_dds(&dds, "wall").unwrap();
        let dictionary = parse(&file).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        let texture = &dictionary.textures[0];
        assert_eq!(texture.name, "wall");
        assert_eq!((texture.width, texture.height), (4, 4));
        assert_eq!(texture.format, YtdFormat::Dxt1);
        assert_eq!((texture.levels, texture.stride), (1, 2));
        let decoded = crate::texture::decode_dds(&dictionary.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn replaces_one_texture_and_keeps_the_others() {
        let file = sample_ytd_two_textures();
        let dictionary = parse(&file).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let rebuilt = dictionary.replace_with_dds(1, &dds).unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 2);
        assert_eq!(rewritten.textures[0].name, "wall");
        assert_eq!(rewritten.textures[1].name, "floor");
        assert_eq!(
            (rewritten.textures[1].width, rewritten.textures[1].height),
            (4, 4)
        );
        assert_eq!(rewritten.textures[1].format, YtdFormat::Dxt1);
        let first = crate::texture::decode_dds(&rewritten.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&first.pixels[..4], &[0, 0, 255, 255]);
        let second = crate::texture::decode_dds(&rewritten.to_dds(1).unwrap(), 0).unwrap();
        assert_eq!(&second.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn builds_a_ytd_from_an_uncompressed_dds() {
        let dds =
            crate::texture::parse_dds_texture(&crate::texture::sample_uncompressed()).unwrap();
        let file = build_from_dds(&dds, "flat").unwrap();
        let dictionary = parse(&file).unwrap();
        assert_eq!(dictionary.textures.len(), 1);
        assert_eq!(dictionary.textures[0].format, YtdFormat::A8R8G8B8);
        let decoded = crate::texture::decode_dds(&dictionary.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn adds_textures_to_a_dictionary() {
        let file = sample_ytd_two_textures();
        let dictionary = parse(&file).unwrap();
        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        let rebuilt = dictionary
            .add_textures_from_dds(&[("extra".into(), dds)])
            .unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 3);
        assert_eq!(rewritten.textures[0].name, "wall");
        assert_eq!(rewritten.textures[1].name, "floor");
        assert_eq!(rewritten.textures[2].name, "extra");
        assert_eq!(
            (rewritten.textures[2].width, rewritten.textures[2].height),
            (4, 4)
        );
        assert_eq!(rewritten.textures[2].format, YtdFormat::Dxt1);
        let first = crate::texture::decode_dds(&rewritten.to_dds(0).unwrap(), 0).unwrap();
        assert_eq!(&first.pixels[..4], &[0, 0, 255, 255]);
        let second = crate::texture::decode_dds(&rewritten.to_dds(1).unwrap(), 0).unwrap();
        assert_eq!(&second.pixels[..4], &[0, 255, 0, 255]);
        let added = crate::texture::decode_dds(&rewritten.to_dds(2).unwrap(), 0).unwrap();
        assert_eq!(&added.pixels[..4], &[0, 0, 255, 255]);

        let dds = crate::texture::parse_dds_texture(&crate::texture::sample_dxt1()).unwrap();
        assert!(
            dictionary
                .add_textures_from_dds(&[("wall".into(), dds)])
                .is_err()
        );
    }

    #[test]
    fn renames_and_deletes_textures() {
        let dictionary = parse(&sample_ytd_two_textures()).unwrap();
        let rebuilt = dictionary.rename_texture(0, "wall2").unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 2);
        assert_eq!(rewritten.textures[0].name, "wall2");
        assert_eq!(rewritten.textures[1].name, "floor");
        assert_eq!(rewritten.to_dds(0).unwrap(), dictionary.to_dds(0).unwrap());
        assert_eq!(rewritten.to_dds(1).unwrap(), dictionary.to_dds(1).unwrap());
        assert!(dictionary.rename_texture(0, "floor").is_err());
        assert!(dictionary.rename_texture(0, "").is_err());
        assert!(dictionary.rename_texture(5, "x").is_err());

        let rebuilt = dictionary.delete_texture(0).unwrap();
        let rewritten = parse(&rebuilt).unwrap();
        assert_eq!(rewritten.textures.len(), 1);
        assert_eq!(rewritten.textures[0].name, "floor");
        assert_eq!(rewritten.to_dds(0).unwrap(), dictionary.to_dds(1).unwrap());
        assert!(dictionary.delete_texture(5).is_err());

        let single = parse(&sample_ytd(false)).unwrap();
        assert!(single.delete_texture(0).is_err());
    }

    #[test]
    fn converts_a_texture_to_a_decodable_dds() {
        let dictionary = parse(&sample_ytd(true)).unwrap();
        let dds = dictionary.to_dds(0).unwrap();
        let decoded = crate::texture::decode_dds(&dds, 0).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 4));
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn rejects_other_resource_versions() {
        let mut file = sample_ytd(false);
        file[4..8].copy_from_slice(&12u32.to_le_bytes());
        assert!(matches!(
            parse(&file),
            Err(YtdError::UnsupportedVersion(12))
        ));
    }
}
